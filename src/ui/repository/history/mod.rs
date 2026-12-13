//! Commit history is an in-page section of the mounted repository. Leaving it keeps Code and
//! the other tabs mounted, and cancels any unfinished history request.
//!
//! Page 1 reads the selected ref. Numbered pages use its tip SHA so upstream pushes
//! cannot shift rows between requests. Only the visible page contributes list rows.

mod overview;
#[cfg(test)]
mod tests;
mod view;

pub(super) use overview::CommitOverview;

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use chrono::{DateTime, NaiveDate};
use gpui::{ClipboardItem, FocusHandle, ImageSource, ListAlignment, ListState, ScrollHandle, px};

use super::*;
use crate::data::repository_cache::commits::CommitHistoryFailure;
use crate::domain::cache::CacheMiss;
use crate::domain::error::GitHubError;
use crate::domain::repository_commits::{CommitEntry, CommitPage, CommitQuery};
use crate::ui::scroll;

/// Duration of the temporary "Copied" confirmation on a SHA control.
const COPY_FEEDBACK_MS: u64 = 1_600;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum CommitDay {
    Date(NaiveDate),
    Unknown,
}

impl CommitDay {
    pub(super) fn from_rfc3339(date: Option<&str>) -> Self {
        date.and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .map(|dt| Self::Date(dt.naive_utc().date()))
            .unwrap_or(Self::Unknown)
    }

    pub(super) fn heading(self) -> String {
        match self {
            Self::Date(date) => format!("Commits on {}", date.format("%b %-d, %Y")),
            Self::Unknown => "Date unavailable".to_string(),
        }
    }

    pub(super) fn selector_suffix(self) -> String {
        match self {
            Self::Date(date) => date.format("%Y-%m-%d").to_string(),
            Self::Unknown => "unknown".to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ListItem {
    DayHeader {
        day: CommitDay,
        first_group: bool,
    },
    Commit {
        entry_index: usize,
        is_first_in_group: bool,
        is_last_in_group: bool,
    },
}

struct LoadedPage {
    query: CommitQuery,
    page: CommitPage,
    cached_at: Option<i64>,
    revalidation_error: Option<PageError>,
}

pub(in super::super) struct AppendError {
    pub(super) query: CommitQuery,
    pub(super) error: PageError,
    pub(super) offline_missing: bool,
}

struct CopiedFeedback {
    sha: String,
    generation: u64,
}

type Reply = Result<Scoped<(CommitPage, Option<RepositoryCacheProvenance>)>, CommitHistoryFailure>;

enum Update {
    Cached(Scoped<(CommitPage, Option<RepositoryCacheProvenance>)>),
    Finished(Reply),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CommitReadKind {
    Read,
    RetryAppend,
    RefreshCachedPage,
}

struct Pending {
    query: CommitQuery,
    kind: CommitReadKind,
    receiver: Receiver<Update>,
    source: CancellationTokenSource,
}

impl Pending {
    fn drain(self, mut apply: impl FnMut(Update)) -> Option<Self> {
        loop {
            match self.receiver.try_recv() {
                Ok(update @ Update::Cached(_)) => apply(update),
                Ok(update @ Update::Finished(_)) => {
                    apply(update);
                    return None;
                }
                Err(TryRecvError::Empty) => return Some(self),
                Err(TryRecvError::Disconnected) => {
                    apply(Update::Finished(Err(RepositoryError::from(
                        GitHubError::Network {
                            message: "commit history worker closed".into(),
                        },
                    )
                    .into())));
                    return None;
                }
            }
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.source.cancel();
    }
}

pub(super) struct History {
    pub(super) open: bool,
    scope: Option<(RepositoryIdentity, CommitQuery)>,
    authorization: Option<CacheAuthorization>,
    pending: Option<Pending>,
    pages: Vec<LoadedPage>,
    current_page: u32,
    pub(in super::super) entries: Vec<CommitEntry>,
    items: Vec<ListItem>,
    loaded: bool,
    has_next: bool,
    error: Option<(CommitQuery, PageError)>,
    pub(in super::super) append_error: Option<AppendError>,
    detail: Option<String>,
    selected: Option<usize>,
    list_state: ListState,
    list_insets: scroll::ListInsets,
    list_motion: scroll::Motion<scroll::InsetListTarget>,
    list_bars: scroll::Bars,
    pub(in super::super) list_focus: Option<FocusHandle>,
    detail_scroll: ScrollHandle,
    detail_motion: scroll::Motion<ScrollHandle>,
    detail_bars: scroll::Bars,
    back_focus: Option<FocusHandle>,
    detail_back_focus: Option<FocusHandle>,
    focus_list: bool,
    focus_detail: bool,
    copied: Option<CopiedFeedback>,
    copy_generation: u64,
    avatar_images: HashMap<u64, ImageSource>,
}

impl Default for History {
    fn default() -> Self {
        let list_state = ListState::new(0, ListAlignment::Top, px(240.0));
        let list_insets = scroll::ListInsets::default();
        let list_motion = scroll::Motion::new(scroll::InsetListTarget::new(
            list_state.clone(),
            list_insets.clone(),
        ));
        let detail_scroll = ScrollHandle::new();
        let detail_motion = scroll::Motion::new(detail_scroll.clone());
        Self {
            open: false,
            scope: None,
            authorization: None,
            pending: None,
            pages: Vec::new(),
            current_page: 1,
            entries: Vec::new(),
            items: Vec::new(),
            loaded: false,
            has_next: false,
            error: None,
            append_error: None,
            detail: None,
            selected: None,
            list_state,
            list_insets,
            list_motion,
            list_bars: scroll::Bars::new(),
            list_focus: None,
            detail_scroll,
            detail_motion,
            detail_bars: scroll::Bars::new(),
            back_focus: None,
            detail_back_focus: None,
            focus_list: false,
            focus_detail: false,
            copied: None,
            copy_generation: 0,
            avatar_images: HashMap::new(),
        }
    }
}

impl History {
    pub(super) fn clear(&mut self) {
        self.cancel_interactions();
        let open = self.open;
        let list_focus = self.list_focus.take();
        let back_focus = self.back_focus.take();
        let detail_back_focus = self.detail_back_focus.take();
        *self = Self {
            open,
            list_focus,
            back_focus,
            detail_back_focus,
            ..Self::default()
        };
    }

    pub(super) fn cancel_interactions(&mut self) {
        scroll::cancel_region(&mut self.list_bars, &self.list_motion);
        scroll::cancel_region(&mut self.detail_bars, &self.detail_motion);
    }

    pub(super) fn current(&self) -> bool {
        RepositoryPage::authorization_current(&self.authorization)
    }

    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn is_appending(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.query.page() > 1)
    }

    pub(super) fn is_refreshing(&self) -> bool {
        self.loaded
            && self
                .pending
                .as_ref()
                .is_some_and(|pending| pending.query.page() == 1)
    }

    fn page_index(&self, page: u32) -> Option<usize> {
        self.pages
            .iter()
            .position(|loaded| loaded.query.page() == page)
    }

    fn page(&self, page: u32) -> Option<&LoadedPage> {
        self.page_index(page)
            .and_then(|index| self.pages.get(index))
    }

    fn page_mut(&mut self, page: u32) -> Option<&mut LoadedPage> {
        let index = self.page_index(page)?;
        self.pages.get_mut(index)
    }

    fn page_query(&self, page: u32) -> Option<CommitQuery> {
        self.page(page)
            .map(|loaded| loaded.query.clone())
            .or_else(|| self.continuation(page))
    }

    fn has_cached_pages(&self) -> bool {
        self.pages.iter().any(|page| page.cached_at.is_some())
    }

    fn cached_fallbacks(&self) -> impl Iterator<Item = (&CommitQuery, i64, &PageError)> {
        self.pages.iter().filter_map(|page| {
            Some((
                &page.query,
                page.cached_at?,
                page.revalidation_error.as_ref()?,
            ))
        })
    }

    pub(super) fn is_copied(&self, sha: &str) -> bool {
        self.copied
            .as_ref()
            .is_some_and(|feedback| feedback.sha == sha)
    }

    pub(super) fn entry(&self, index: usize) -> Option<&CommitEntry> {
        self.entries.get(index)
    }

    pub(super) fn entry_by_sha(&self, sha: &str) -> Option<&CommitEntry> {
        self.entries.iter().find(|entry| entry.sha == sha)
    }

    pub(super) fn list_item_index_for_entry(&self, entry_index: usize) -> Option<usize> {
        self.items.iter().position(|item| {
            matches!(
                item,
                ListItem::Commit {
                    entry_index: idx,
                    ..
                } if *idx == entry_index
            )
        })
    }

    pub(super) fn continuation(&self, page: u32) -> Option<CommitQuery> {
        let first = self.page(1)?.page.entries.first()?;
        Some(CommitQuery::Anchored {
            tip: ObjectSha::new(first.sha.as_str()).ok()?,
            page,
        })
    }

    fn show_page(&mut self, page: u32) {
        let Some(loaded) = self.page(page) else {
            return;
        };
        let (entries, has_next) = (loaded.page.entries.clone(), loaded.page.has_next);
        self.current_page = page;
        self.entries = entries;
        self.items = build_grouped_items(&self.entries);
        self.has_next = has_next;
        self.selected = None;
        if self
            .detail
            .as_ref()
            .is_some_and(|sha| self.entry_by_sha(sha).is_none())
        {
            self.detail = None;
        }
        self.list_motion.cancel();
        self.list_state.reset(self.items.len());
        self.list_insets.invalidate_hint();
    }

    fn apply_page(&mut self, loaded: LoadedPage) {
        let page_num = loaded.query.page();
        // An empty first page also invalidates the previous anchor.
        let new_tip = page_num == 1
            && self.page(1).is_some_and(|old| {
                old.page.entries.first().map(|e| &e.sha)
                    != loaded.page.entries.first().map(|e| &e.sha)
            });
        if new_tip {
            self.pages.clear();
            self.append_error = None;
        }
        let display = match self.page_mut(page_num) {
            Some(previous) => {
                let changed = previous.page != loaded.page;
                *previous = loaded;
                changed && self.current_page == page_num
            }
            None => {
                self.pages.push(loaded);
                self.pages.sort_by_key(|page| page.query.page());
                true
            }
        };
        self.loaded = true;
        if display {
            self.show_page(page_num);
        }
    }

    fn discard_tail_page(&mut self, query: &CommitQuery) {
        if query.page() == 1 {
            self.pages.clear();
            self.current_page = 1;
            self.append_error = None;
            self.entries.clear();
            self.items.clear();
            self.loaded = false;
            self.has_next = false;
            self.detail = None;
            self.selected = None;
            self.list_motion.cancel();
            self.list_state.reset(0);
            self.list_insets.invalidate_hint();
            return;
        }
        self.pages.retain(|page| page.query != *query);
        if query.page() == self.current_page {
            self.show_page(1);
        }
    }
}

/// Build the flat virtualized item list: consecutive commits on the same UTC calendar day share
/// one `DayHeader` and one contiguous bordered card group, within this page.
fn build_grouped_items(entries: &[CommitEntry]) -> Vec<ListItem> {
    let mut items = Vec::with_capacity(entries.len() + 8);
    let mut current_day: Option<CommitDay> = None;
    let mut group_count: usize = 0;

    for (entry_index, entry) in entries.iter().enumerate() {
        let day = CommitDay::from_rfc3339(entry.date.as_deref());
        let starts_new_group = current_day != Some(day);
        if starts_new_group {
            items.push(ListItem::DayHeader {
                day,
                first_group: group_count == 0,
            });
            current_day = Some(day);
            group_count += 1;
        } else if let Some(ListItem::Commit {
            is_last_in_group, ..
        }) = items.last_mut()
        {
            *is_last_in_group = false;
        }
        items.push(ListItem::Commit {
            entry_index,
            is_first_in_group: starts_new_group,
            is_last_in_group: true,
        });
    }
    items
}

impl RepositoryPage {
    pub fn commit_avatar_targets(&self) -> Vec<(u64, String)> {
        if !self.history.open {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut targets = Vec::new();
        for entry in &self.history.entries {
            if let (Some(id), Some(url)) = (entry.author_id, entry.author_avatar_url.as_ref())
                && !self.history.avatar_images.contains_key(&id)
                && seen.insert(id)
            {
                targets.push((id, url.clone()));
            }
        }
        targets
    }

    pub fn set_commit_avatar_image(
        &mut self,
        user_id: u64,
        image: ImageSource,
        cx: &mut Context<Self>,
    ) {
        if !self.history.open || self.history.avatar_images.contains_key(&user_id) {
            return;
        }
        self.history.avatar_images.insert(user_id, image);
        cx.notify();
    }

    pub fn open_commit_history(&mut self, cx: &mut Context<Self>) {
        self.check_authorization(cx);
        if !self.can_refresh() || self.details.is_none() {
            return;
        }
        self.suspend_interactions(cx);
        self.history.open = true;
        self.history.focus_list = true;
        self.sync_history(cx);
        cx.notify();
    }

    pub fn first_commit_sha(&self) -> Option<String> {
        self.history.entries.first().map(|entry| entry.sha.clone())
    }

    pub fn open_commit_detail(&mut self, sha: &str, cx: &mut Context<Self>) {
        self.show_commit(sha, cx);
    }

    pub(super) fn refresh_commit_history(&mut self, cx: &mut Context<Self>) {
        self.sync_history(cx);
        if self.history.open
            && let Some((_, query)) = &self.history.scope
        {
            self.request_history(query.clone(), cx);
        }
    }

    pub(super) fn sync_history(&mut self, cx: &mut Context<Self>) {
        if !self.history.open || !self.active {
            return;
        }
        let Some(details) = self.details.as_ref() else {
            return;
        };
        let scope = (
            details.identity.clone(),
            CommitQuery::First(self.commit_history_reference()),
        );
        if self.history.scope.as_ref() != Some(&scope) {
            self.history.clear();
            self.history.scope = Some(scope);
        }
        if !self.history.busy()
            && !self.history.loaded
            && self.history.error.is_none()
            && let Some((_, query)) = &self.history.scope
        {
            self.request_history(query.clone(), cx);
        }
    }

    fn commit_history_reference(&self) -> Option<DynamicRef> {
        self.intent
            .branch
            .as_deref()
            .and_then(|name| DynamicRef::new(name).ok())
            .or_else(|| self.details.as_ref()?.default_branch.clone())
    }

    pub(super) fn go_to_history_page(&mut self, page: usize, cx: &mut Context<Self>) {
        self.check_authorization(cx);
        if !self.history.open
            || self.history.detail.is_some()
            || !self.can_refresh()
            || !self.cache_allowed()
        {
            return;
        }
        let Ok(page) = u32::try_from(page) else {
            return;
        };
        if page == 0 || page == self.history.current_page || self.history.busy() {
            return;
        }
        let Some(query) = self.history.page_query(page) else {
            return;
        };
        if self.history.page(page).is_some() {
            self.history.append_error = None;
            self.history.show_page(page);
            cx.notify();
            return;
        }
        self.history.append_error = None;
        self.request_history(query, cx);
    }

    pub(super) fn retry_history_append(&mut self, cx: &mut Context<Self>) {
        self.check_authorization(cx);
        if !self.history.open || self.history.busy() {
            return;
        }
        let Some(query) = self
            .history
            .append_error
            .as_ref()
            .map(|err| err.query.clone())
        else {
            return;
        };
        self.request_history(query, cx);
    }

    pub(super) fn copy_commit_sha(&mut self, sha: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(sha.clone()));
        self.history.copy_generation = self.history.copy_generation.wrapping_add(1);
        let generation = self.history.copy_generation;
        self.history.copied = Some(CopiedFeedback { sha, generation });
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(COPY_FEEDBACK_MS))
                .await;
            let _ = this.update(cx, |page, cx| {
                if page
                    .history
                    .copied
                    .as_ref()
                    .is_some_and(|feedback| feedback.generation == generation)
                {
                    page.history.copied = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn request_history(&mut self, query: CommitQuery, cx: &mut Context<Self>) {
        if !self.history.open || self.history.busy() || !self.can_refresh() || !self.cache_allowed()
        {
            return;
        }
        let Some((repository, first)) = &self.history.scope else {
            return;
        };
        let matches_scope = match &query {
            CommitQuery::Summary(_) => false,
            CommitQuery::First(_) => &query == first,
            CommitQuery::Anchored { page, .. } => {
                if *page <= 1 {
                    return;
                }
                let reachable = *page
                    <= self
                        .history
                        .current_page
                        .saturating_add(u32::from(self.history.has_next))
                    || self
                        .history_page_total()
                        .is_some_and(|last| *page as usize <= last);
                let is_retained = self
                    .history
                    .page(*page)
                    .is_some_and(|loaded| loaded.query == query);
                (reachable
                    || is_retained
                    || self
                        .history
                        .append_error
                        .as_ref()
                        .is_some_and(|err| err.query == query))
                    && self.history.continuation(*page).as_ref() == Some(&query)
            }
        };
        if !matches_scope {
            return;
        }
        let authorization = self.current_authorization(repository.id());
        if !Self::authorization_current(&authorization) {
            return;
        }
        if self.history.authorization.is_none() {
            self.history.authorization = authorization;
        }
        // Keep the failed continuation until a final response settles its retry. Back can cancel
        // the request while retaining the already displayed pages for this ref.
        let retrying_append = self
            .history
            .append_error
            .as_ref()
            .is_some_and(|failure| failure.query == query);
        if query.page() == 1 {
            self.history.error = None;
        }
        let display_cached = !self.history.loaded || self.history.page(query.page()).is_none();
        let kind = if retrying_append {
            CommitReadKind::RetryAppend
        } else if query.page() > 1 && !display_cached {
            CommitReadKind::RefreshCachedPage
        } else {
            CommitReadKind::Read
        };
        self.history.pending =
            self.spawn_commit_read(repository.clone(), query, display_cached, kind);
        cx.notify();
    }

    fn spawn_commit_read(
        &self,
        repository: RepositoryIdentity,
        query: CommitQuery,
        display_cached: bool,
        kind: CommitReadKind,
    ) -> Option<Pending> {
        let session = self.session.clone()?;
        let (cancel, source) = CancellationToken::new();
        let cached = self.cached_session.clone();
        let limits = self.services.limits.repository.clone();
        let job_query = query.clone();
        let (sender, receiver) = mpsc::channel();
        let _ = self.services.executor.handle().spawn(async move {
            if let Some(cached) = &cached {
                let load = |mode| {
                    let read = cached.commit_history(
                        &repository,
                        &job_query,
                        &limits,
                        mode,
                        cancel.clone(),
                    );
                    async move {
                        read.await.map(|read| Scoped {
                            context: read.context,
                            value: (read.value.value, Some(read.value.provenance)),
                        })
                    }
                };
                let preview = async {
                    if display_cached && let Ok(read) = load(RepositoryCacheMode::OfflineOnly).await
                    {
                        let _ = sender.send(Update::Cached(read));
                    }
                };
                let online = async {
                    let result = load(RepositoryCacheMode::OnlinePreferred).await;
                    let _ = sender.send(Update::Finished(result));
                };
                tokio::join!(preview, online);
            } else {
                let result = session
                    .commit_history(&repository, &job_query, &limits, cancel)
                    .await
                    .and_then(|read| {
                        read.value.page.map(|page| Scoped {
                            context: read.context,
                            value: (page, None),
                        })
                    })
                    .map_err(CommitHistoryFailure::from);
                let _ = sender.send(Update::Finished(result));
            }
        });
        Some(Pending {
            query,
            kind,
            receiver,
            source,
        })
    }

    pub(super) fn drain_history(&mut self, cx: &mut Context<Self>) {
        self.sync_history(cx);
        let Some(pending) = self.history.pending.take() else {
            return;
        };
        let query = pending.query.clone();
        let kind = pending.kind;
        let next = pending.drain(|update| self.apply_history(&query, kind, update, cx));
        self.history.pending = next;
    }

    fn apply_history(
        &mut self,
        query: &CommitQuery,
        kind: CommitReadKind,
        update: Update,
        cx: &mut Context<Self>,
    ) {
        if !self.history.open || !self.can_refresh() || !self.cache_allowed() {
            return;
        }
        let (result, preliminary) = match update {
            Update::Cached(read) => (Ok(read), true),
            Update::Finished(result) => (result, false),
        };
        match result {
            Ok(read) if self.context.as_ref() == Some(&read.context) => {
                let (page, provenance) = read.value;
                let cached_at = provenance
                    .as_ref()
                    .filter(|p| p.origin == RepositoryCacheOrigin::Snapshot)
                    .map(|p| p.verified_at_ms);
                let revalidation_error = provenance
                    .is_some_and(|p| p.revalidation_failed)
                    .then(|| PageError::new("Could not refresh commits.", None, true));
                if query.page() == 1
                    && let Some(error) = &revalidation_error
                {
                    self.history.error = Some((query.clone(), error.clone()));
                    if self.history.loaded {
                        if let Some(first) = self.history.pages.first_mut() {
                            first.cached_at = cached_at.or(first.cached_at);
                            first.revalidation_error = revalidation_error;
                        }
                        cx.notify();
                        return;
                    }
                }
                if kind == CommitReadKind::RetryAppend && !preliminary {
                    self.history.append_error =
                        revalidation_error.clone().map(|error| AppendError {
                            query: query.clone(),
                            error,
                            offline_missing: false,
                        });
                }
                self.history.apply_page(LoadedPage {
                    query: query.clone(),
                    page,
                    cached_at,
                    revalidation_error,
                });
            }
            Ok(_) => return,
            Err(failure) => {
                if failure.access_denied() {
                    self.history.discard_tail_page(&CommitQuery::First(None));
                    let retry = self
                        .history
                        .scope
                        .as_ref()
                        .map(|(_, first)| first.clone())
                        .unwrap_or_else(|| query.clone());
                    self.history.error = Some((retry, PageError::from(failure.error)));
                } else if query.page() == 1 {
                    let error = PageError::from_cache(&failure.error);
                    if failure.discard_snapshot || !history_failure_can_retain(&failure.error) {
                        self.history.discard_tail_page(query);
                    } else if let Some(first) = self.history.pages.first_mut() {
                        first.revalidation_error = Some(error.clone());
                    }
                    let retry = self
                        .history
                        .scope
                        .as_ref()
                        .map(|(_, first)| first.clone())
                        .unwrap_or_else(|| query.clone());
                    self.history.error = Some((retry, error));
                } else {
                    let error = PageError::from_cache(&failure.error);
                    let retained = if failure.discard_snapshot {
                        self.history.discard_tail_page(query);
                        if self
                            .history
                            .append_error
                            .as_ref()
                            .is_some_and(|other| other.query.page() >= query.page())
                        {
                            self.history.append_error = None;
                        }
                        false
                    } else if let Some(loaded) = self
                        .history
                        .pages
                        .iter_mut()
                        .find(|page| &page.query == query)
                    {
                        loaded.revalidation_error = Some(error.clone());
                        true
                    } else {
                        false
                    };
                    // Refreshing an already displayed page has its own outcome. An append that
                    // painted a preliminary snapshot still reports its failure at the list tail.
                    if (kind != CommitReadKind::RefreshCachedPage || !retained)
                        && self
                            .history
                            .append_error
                            .as_ref()
                            .is_none_or(|failure| &failure.query == query)
                    {
                        let offline_missing = matches!(
                            failure.error,
                            RepositoryCacheError::Miss(CacheMiss::NotCached)
                        ) || (self.history.has_cached_pages()
                            && matches!(
                                failure.error,
                                RepositoryCacheError::Online(RepositoryError::GitHub(
                                    GitHubError::Network { .. } | GitHubError::Timeout { .. }
                                ))
                            ));
                        self.history.append_error = Some(AppendError {
                            query: query.clone(),
                            error,
                            offline_missing,
                        });
                    }
                }
            }
        }
        cx.notify();
    }
}

fn history_failure_can_retain(error: &RepositoryCacheError) -> bool {
    matches!(
        error,
        RepositoryCacheError::Storage
            | RepositoryCacheError::Online(RepositoryError::GitHub(
                GitHubError::Network { .. }
                    | GitHubError::Timeout { .. }
                    | GitHubError::RateLimited { .. }
            ))
    ) || matches!(error, RepositoryCacheError::Online(RepositoryError::GitHub(GitHubError::UnexpectedStatus { status })) if *status >= 500)
}
