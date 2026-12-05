//! Repository-scoped release reads and in-page navigation.

mod view;

#[cfg(test)]
mod tests;

use super::{
    PageError, RepositoryPage, RepositorySummaryFailure, RepositoryTab, Work, format_sync_age,
};
use crate::data::page_cache::{
    CachedPageReadSession, CollectionGeneration, PageCacheError, PageOrigin, PageReadMode,
    PageValue, metadata_feed_collection, new_collection_generation,
};
use crate::data::{PageReadSession, RepositoryReadContext, Scoped};
use crate::domain::error::GitHubError;
use crate::domain::repository::{RepositoryError, RepositoryIdentity};
use crate::domain::repository_extras::{
    ExtrasCompleteness, ExtrasIncompleteReason, Release, ReleasePage, RepositoryExtrasError,
};
use crate::github::RepositoryExtrasLimits;
use crate::network::cancel::CancellationToken;
use crate::storage::cache::CacheAuthorization;
use gpui::{Context, FocusHandle, Window};
use std::sync::{Arc, Mutex};

// Release bodies and asset lists are embedded in each REST item. Smaller pages leave
// room for substantial notes within the existing per-response byte budget.
fn list_limits() -> RepositoryExtrasLimits {
    RepositoryExtrasLimits {
        per_page: 10,
        ..Default::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    List(u32),
    Detail(u64),
    Featured(u64),
}

struct Observation<T> {
    value: T,
    cached: Option<String>,
    /// A retryable read failed and this value is the retained cache. The publication step moves
    /// it into the visible failure state so the row shows `Cached` *and* a real Retry.
    failure: Option<Failure>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FailureKind {
    Retryable,
    Denied,
    Offline,
    Unavailable,
}

#[derive(Clone)]
struct Failure {
    kind: FailureKind,
    message: String,
    /// The failure came from the repository's own refresh, not this Releases read. Its Retry
    /// must revalidate the parent online instead of only re-requesting the child.
    parent: bool,
}

impl Failure {
    fn new(kind: FailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            parent: false,
        }
    }

    fn github(error: &GitHubError) -> Self {
        use FailureKind::*;
        match error {
            GitHubError::Unauthorized => Self::new(Denied, "Sign in again to read releases."),
            GitHubError::SsoRequired { .. } => Self::new(
                Denied,
                "Authorize this account for the organization’s single sign-on to read releases.",
            ),
            GitHubError::Forbidden => Self::new(
                Denied,
                "This account does not have permission to read releases.",
            ),
            GitHubError::NotFound => Self::new(
                Denied,
                "Releases or this version could not be found or are not visible to this account.",
            ),
            GitHubError::Network { .. } | GitHubError::Timeout { .. } => {
                Self::new(Retryable, "Could not connect to GitHub to read releases.")
            }
            GitHubError::RateLimited { .. } => {
                Self::new(Retryable, "GitHub rate limited this read. Try again later.")
            }
            GitHubError::UnexpectedStatus { status } if *status >= 500 => Self::new(
                Retryable,
                "GitHub could not serve releases. Try again later.",
            ),
            _ => Self::new(Unavailable, "GitHub’s release response could not be read."),
        }
    }

    fn read(error: &RepositoryExtrasError) -> Self {
        match error {
            RepositoryExtrasError::GitHub(error) => Self::github(error),
            RepositoryExtrasError::Repository(RepositoryError::SsoPartial { .. }) => Self::new(
                FailureKind::Denied,
                "Authorize this account for the organization’s single sign-on to read this version.",
            ),
            error if crate::github::repository_extras::is_response_limit(error) => Self::new(
                FailureKind::Unavailable,
                "The response exceeds the release read limit. You can view releases on GitHub.",
            ),
            _ => Self::new(
                FailureKind::Unavailable,
                "GitHub’s release response could not be read.",
            ),
        }
    }

    fn cache(error: PageCacheError<RepositoryExtrasError>) -> Self {
        match error {
            PageCacheError::Read(error) => Self::read(&error),
            PageCacheError::Context(error) => Self::github(&error),
            PageCacheError::Cache(
                crate::storage::cache::CacheError::AccessDenied
                | crate::storage::cache::CacheError::Stale,
            ) => Self::new(
                FailureKind::Denied,
                "Cached releases are unavailable under the current authorization.",
            ),
            PageCacheError::Cache(_) => Self::new(
                FailureKind::Retryable,
                "Could not read the local release cache.",
            ),
        }
    }

    fn offline() -> Self {
        Self::new(
            FailureKind::Offline,
            "No release data is available in the local cache.",
        )
    }

    /// The repository itself failed. The Retry must revalidate the repository online, not only
    /// re-request the Releases child, which could otherwise clear the local feedback while the
    /// repository error remains.
    fn parent(message: impl Into<String>) -> Self {
        let mut failure = Self::new(FailureKind::Retryable, message);
        failure.parent = true;
        failure
    }

    /// The repository summary itself could not revalidate, so a retained observation is a
    /// confirmed failed refresh with a readable value. The message is the summary's own settled
    /// failure, never the shared page error that Code also writes.
    fn parent_refresh(failure: &RepositorySummaryFailure) -> Self {
        Self::parent(failure.title.clone())
    }

    fn retryable(&self) -> bool {
        matches!(self.kind, FailureKind::Retryable | FailureKind::Offline)
    }
}

struct Listing {
    releases: Vec<Arc<Release>>,
    completeness: ExtrasCompleteness,
    next: Option<u32>,
    collection: Option<CollectionGeneration>,
    /// True when this page came from the cache snapshot rather than the network. Continuation
    /// pages follow the same mode, so a first-page failure can still replay saved later pages.
    historical: bool,
}

impl Listing {
    fn new(page: ReleasePage, collection: Option<CollectionGeneration>) -> Self {
        let mut value = Self {
            releases: Vec::new(),
            completeness: ExtrasCompleteness::Complete,
            next: None,
            collection,
            historical: false,
        };
        value.append(
            page.releases.into_iter().map(Arc::new),
            page.next,
            page.completeness,
        );
        value
    }

    fn append(
        &mut self,
        releases: impl IntoIterator<Item = Arc<Release>>,
        next: Option<u32>,
        completeness: ExtrasCompleteness,
    ) {
        let mut ids: std::collections::HashSet<_> =
            self.releases.iter().map(|release| release.id).collect();
        self.releases.extend(
            releases
                .into_iter()
                .filter(|release| ids.insert(release.id)),
        );
        self.completeness = completeness;
        self.next = next;
        let limit = list_limits().max_entries;
        if self.releases.len() > limit || self.releases.len() == limit && self.next.is_some() {
            self.releases.truncate(limit);
            self.next = None;
            let reason = ExtrasIncompleteReason::EntryLimit { limit };
            match &mut self.completeness {
                ExtrasCompleteness::Complete => {
                    self.completeness = ExtrasCompleteness::Partial {
                        reasons: vec![reason],
                    }
                }
                ExtrasCompleteness::Partial { reasons } => reasons.push(reason),
            }
        }
    }
}

struct Selection {
    id: u64,
    return_focus: Option<FocusHandle>,
}

#[derive(Default)]
enum DefaultRelease {
    #[default]
    Pending,
    Skipped,
    Featured {
        id: u64,
        detail: Option<Result<Observation<Arc<Release>>, Failure>>,
        detail_needs_refresh: bool,
        /// A failed by-ID refresh that kept the cached release on screen.
        failure: Option<Failure>,
    },
}

enum ResultValue {
    List(Result<Observation<Listing>, Failure>),
    ListPreview(Observation<Listing>),
    Detail(Result<Observation<Arc<Release>>, Failure>),
}

struct Reply {
    serial: u64,
    context: RepositoryReadContext,
    repository: RepositoryIdentity,
    preliminary: bool,
    result: ResultValue,
}

#[derive(Default)]
pub(super) struct State {
    requested: bool,
    awaiting_repository: bool,
    serial: u64,
    work: Option<(Request, Work)>,
    inbox: Arc<Mutex<Vec<Reply>>>,
    authorization: Option<CacheAuthorization>,
    list: Option<Observation<Listing>>,
    list_error: Option<Failure>,
    continuation_error: Option<Failure>,
    selection: Option<Selection>,
    default_release: DefaultRelease,
    /// Every row can disclose inline; Latest only chooses the initial entry.
    expanded_releases: std::collections::HashSet<u64>,
    /// Releases the user explicitly expanded or collapsed. A late Latest must not override these.
    disclosure_chosen: std::collections::HashSet<u64>,
    expanded_assets: std::collections::HashSet<u64>,
    /// A first-page failure from a cache-only preliminary read is not a confirmed refresh failure.
    list_failure_provisional: bool,
    /// The list on screen is a retained cache after a *confirmed* failed refresh. A cache-first
    /// preview or a pending parent read never sets it, so `Cached` cannot appear before failure.
    list_failure_confirmed: bool,
    /// Same confirmed-failure fact for the standalone by-ID detail observation.
    detail_failure_confirmed: bool,
    /// A parent refresh invalidated the selected by-ID detail; it must be re-read once the parent
    /// settles, even though its cache provenance is still what is on screen meanwhile.
    detail_needs_refresh: bool,
    /// The first page was missing only because the summary had not verified the identity yet, so a
    /// later verified identity must reload it instead of leaving the miss on screen.
    list_miss_from_unverified: bool,
    /// A repository-level authoritative refusal cleared Releases. A late snapshot or tab entry
    /// must not restart a cache read until the network re-confirms access for this account.
    denied: bool,
    /// The user asked to retry a denied repository. One foreground online read may proceed, but
    /// the refusal stays in force and no old cache/preview may display until it succeeds.
    denied_retry: bool,
    detail: Option<Observation<Arc<Release>>>,
    detail_error: Option<Failure>,
    readers:
        std::collections::HashMap<u64, (Arc<Release>, gpui::Entity<crate::ui::reader::ReaderView>)>,
    row_focus: std::collections::HashMap<u64, FocusHandle>,
    title_focus: std::collections::HashMap<u64, FocusHandle>,
    back_focus: Option<FocusHandle>,
    focus_detail: bool,
    list_viewport: view::Viewport,
    detail_viewport: view::Viewport,
}

impl State {
    pub(super) fn current(&self) -> bool {
        RepositoryPage::authorization_current(&self.authorization)
    }

    pub(super) fn busy(&self) -> bool {
        self.work.is_some()
    }

    fn selected_release(&self) -> Option<(&Arc<Release>, Option<&str>)> {
        let id = self.selection.as_ref()?.id;
        if let Some(detail) = &self.detail
            && detail.value.id == id
        {
            return Some((&detail.value, detail.cached.as_deref()));
        }
        self.release_in_list(id)
    }

    fn release_in_list(&self, id: u64) -> Option<(&Arc<Release>, Option<&str>)> {
        let list = self.list.as_ref()?;
        let release = list
            .value
            .releases
            .iter()
            .find(|release| release.id == id)?;
        Some((release, list.cached.as_deref()))
    }

    fn featured_release(&self, id: u64) -> Option<(&Arc<Release>, Option<&str>)> {
        let (release, cached) = self.release_in_list(id).or(match &self.default_release {
            DefaultRelease::Featured {
                id: featured,
                detail: Some(Ok(detail)),
                ..
            } if *featured == id => Some((&detail.value, detail.cached.as_deref())),
            _ => None,
        })?;
        (!release.draft && !release.prerelease).then_some((release, cached))
    }

    fn invalidate_featured_detail(&mut self) {
        if let DefaultRelease::Featured {
            detail_needs_refresh,
            failure,
            ..
        } = &mut self.default_release
        {
            *detail_needs_refresh = true;
            // A pending revalidation must not keep an earlier `Cached` mark. Only a confirmed
            // failed refresh (with a retained value and Retry) may set it again.
            *failure = None;
        }
    }

    fn cancel_read(&mut self) {
        if let Some((_, work)) = self.work.take() {
            work.source.cancel();
        }
        self.serial = self.serial.wrapping_add(1);
    }

    pub(super) fn clear(&mut self) {
        self.cancel_read();
        *self = Self::default();
    }

    /// Diagnostic snapshot for shell/offline integration tests.
    /// Read-only feedback snapshot for shell/offline integration tests:
    /// `(cached label, confirmed, provisional, pending)`.
    #[cfg(test)]
    pub(super) fn feedback(&self) -> (Option<String>, bool, bool, bool) {
        (
            self.list.as_ref().and_then(|list| list.cached.clone()),
            self.list_failure_confirmed,
            self.list_failure_provisional,
            self.awaiting_repository || self.busy(),
        )
    }

    /// Whether Releases' current read (or first preview) is waiting for the repository summary.
    pub(super) fn awaiting_parent(&self) -> bool {
        self.awaiting_repository
    }

    /// Whether the displayed list came from a retained snapshot rather than a live read.
    #[cfg(test)]
    pub(super) fn list_is_retained(&self) -> Option<bool> {
        self.list
            .as_ref()
            .map(|list| list.cached.is_some() || list.value.historical)
    }

    #[cfg(test)]
    pub(super) fn selection_is_in_list(&self) -> Option<bool> {
        self.selection
            .as_ref()
            .map(|selection| self.release_in_list(selection.id).is_some())
    }

    #[cfg(test)]
    pub(super) fn has_list(&self) -> bool {
        self.list.is_some()
    }

    #[cfg(test)]
    pub(super) fn has_selection(&self) -> bool {
        self.selection.is_some()
    }

    /// `(cached label, confirmed, pending)` for the standalone detail observation.
    #[cfg(test)]
    pub(super) fn detail_feedback(&self) -> (Option<String>, bool, bool) {
        (
            self.detail
                .as_ref()
                .and_then(|detail| detail.cached.clone()),
            self.detail_failure_confirmed,
            matches!(self.work, Some((Request::Detail(_), _))),
        )
    }

    fn expanded(&self, id: u64) -> bool {
        self.expanded_releases.contains(&id)
    }

    /// Drops readers whose release is not rendered any more. Disclosure IDs survive pagination
    /// resets, but the parsed Markdown behind a row that left the loaded list must not: it is
    /// rebuilt when the row returns.
    fn prune_readers(&mut self, selection: Option<u64>, cx: &mut Context<RepositoryPage>) {
        let listed: std::collections::HashSet<u64> = self
            .list
            .as_ref()
            .map(|list| {
                list.value
                    .releases
                    .iter()
                    .map(|release| release.id)
                    .collect()
            })
            .unwrap_or_default();
        let featured = match &self.default_release {
            DefaultRelease::Featured { id, .. } => Some(*id),
            _ => None,
        };
        let expanded = &self.expanded_releases;
        let stale: Vec<u64> = self
            .readers
            .keys()
            .copied()
            .filter(|id| {
                selection != Some(*id)
                    && !(expanded.contains(id) && (listed.contains(id) || featured == Some(*id)))
            })
            .collect();
        for id in stale {
            if let Some((_, reader)) = self.readers.remove(&id) {
                reader.update(cx, |reader, cx| reader.cancel_interactions(cx));
            }
        }
    }

    pub(super) fn cancel_interactions(&mut self, cx: &mut Context<RepositoryPage>) {
        self.list_viewport.cancel();
        self.detail_viewport.cancel();
        for (_, reader) in self.readers.values() {
            reader.update(cx, |reader, cx| reader.cancel_interactions(cx));
        }
    }
}

impl RepositoryPage {
    pub(super) fn sync_releases(&mut self, preliminary: bool, cx: &mut Context<Self>) {
        let force_online = self.releases.denied_retry;
        if self.releases.denied && (preliminary || !force_online) {
            // A late snapshot or a plain tab entry is not new permission. Only the user's retry
            // may issue the one foreground read that can re-confirm access.
            return;
        }
        if self.tab == RepositoryTab::Releases || self.releases.requested {
            // The retry is single-shot: later snapshot/summary notifications must not cancel and
            // restart the read while it is in flight.
            self.releases.denied_retry = false;
            self.request_releases(Request::List(1), preliminary, force_online, cx);
        }
    }

    pub(super) fn enter_releases(&mut self, cx: &mut Context<Self>) {
        if self.tab == RepositoryTab::Releases
            && !self.releases.requested
            && !self.releases.awaiting_repository
        {
            // A first visit while the summary read is still in flight may only preview the saved
            // observation: a cache miss, an empty snapshot or an error is not a settled outcome
            // yet, and the real child revalidation starts once the parent settles.
            self.sync_releases(self.repository_summary_pending(), cx);
        }
    }

    /// Hide previous local failure feedback as soon as a refresh/retry starts; the settled reads
    /// publish new feedback if they fail again.
    pub(super) fn clear_release_feedback(&mut self) {
        self.releases.list_error = None;
        self.releases.detail_error = None;
        self.releases.list_failure_confirmed = false;
        self.releases.detail_failure_confirmed = false;
        self.releases.list_failure_provisional = false;
    }

    pub(super) fn invalidate_release_refresh(&mut self) {
        // Starting a retry does not restore access. Keep `denied` until the network confirms it;
        // meanwhile the old cache must stay hidden.
        self.releases.denied_retry = self.releases.denied;
        self.releases.awaiting_repository = self.releases.requested;
        self.releases.invalidate_featured_detail();
        // The selected standalone detail revalidates after the parent settles. Provenance stays
        // intact while the read is pending; the flag below is what issues the by-ID request.
        self.releases.detail_needs_refresh = self.releases.detail.is_some();
        self.releases.cancel_read();
    }

    /// Resumes the Releases read a refresh/retry started and something else interrupted.
    ///
    /// `revalidate_online` is set when the interrupted request was the repository summary read
    /// itself: its preview is therefore not a settled observation, and the resumed child must ask
    /// the network under the same authorization/denial guards rather than replay the cache again.
    pub(super) fn resume_interrupted_release_refresh(
        &mut self,
        revalidate_online: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.releases.awaiting_parent() {
            return;
        }
        if !revalidate_online {
            self.sync_releases(false, cx);
            return;
        }
        if self.releases.denied || !self.can_refresh() || !self.cache_allowed() {
            // The read cannot run under the current authorization. Stop waiting so the settled
            // denial/failure (not a spinner) is what the tab shows.
            self.releases.awaiting_repository = false;
            return;
        }
        self.request_releases(Request::List(1), false, true, cx);
    }

    /// A verified repository identity invalidates retained feedback that blamed the summary.
    /// Re-entering the tab would otherwise keep showing that obsolete error, `Cached` and Retry.
    pub(super) fn refresh_release_feedback_after_verification(&mut self, cx: &mut Context<Self>) {
        let parent_feedback = self
            .releases
            .list_error
            .as_ref()
            .is_some_and(|failure| failure.parent)
            || self
                .releases
                .detail_error
                .as_ref()
                .is_some_and(|failure| failure.parent)
            || self.releases.list_miss_from_unverified;
        if !parent_feedback {
            return;
        }
        self.clear_release_feedback();
        if self.releases.requested || self.tab == RepositoryTab::Releases {
            self.releases.awaiting_repository = false;
            self.request_releases(Request::List(1), false, true, cx);
        }
    }

    pub(super) fn settle_releases_after_repository_error(&mut self, error: &PageError) {
        self.releases.awaiting_repository = false;
        self.releases.list_failure_provisional = false;
        self.releases.denied_retry = false;
        if !self.releases.requested && !error.denied && !self.releases.denied {
            // Nothing of Releases' own is on screen. A later first visit derives its parent Retry
            // from the repository's live error state instead of a second copy of this failure.
            return;
        }
        if !error.retryable || error.denied {
            // Cancel the in-flight cache/revalidation read by clearing: the serial advances, so
            // a late preliminary hit can never publish over the settled denial. SSO is listed as
            // retryable at page level but still replaces this account's cached release content.
            self.releases.clear();
            self.releases.denied = true;
            return;
        }
        if self.releases.denied {
            // A retry of a denied repository failed again: keep the refusal and show nothing from
            // the old cache while the user can retry once more.
            self.releases.cancel_read();
            self.releases.list = None;
            self.releases.detail = None;
            self.releases.list_error = None;
            return;
        }
        self.releases.cancel_read();
        self.releases.mark_historical();
        // The supplied title is the repository's own failure and owns the online parent Retry.
        let failure = Failure::parent(error.title.clone());
        self.releases.list_failure_confirmed = true;
        self.releases.list_error = Some(failure.clone());
        // A by-ID detail that was fetched outside the list keeps its notes only as a retained
        // cache; the same confirmed failure owns its badge and its own local Retry.
        if self.releases.detail.is_some() {
            self.releases.detail_failure_confirmed = true;
            self.releases.detail_error = Some(failure);
        }
    }

    /// Whether a resumed Releases read would replay its snapshot instead of going online. The
    /// read mode follows the displayed summary provenance, so this is the only truthful test.
    pub(super) fn release_read_is_snapshot_only(&self) -> bool {
        self.release_offline() && !self.releases.denied_retry
    }

    fn release_offline(&self) -> bool {
        self.details_provenance
            .as_ref()
            .is_some_and(|value| value.origin == crate::data::RepositoryCacheOrigin::Snapshot)
    }

    fn request_releases(
        &mut self,
        request: Request,
        preliminary: bool,
        force_online: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.can_refresh() || !self.cache_allowed() {
            return;
        }
        if let Request::Featured(id) = request
            && (self.tab != RepositoryTab::Releases
                || self.releases.selection.is_some()
                || self.live_latest(cx) != Some(id))
        {
            return;
        }
        let Some(repository) = self
            .details
            .as_ref()
            .map(|details| details.identity.clone())
        else {
            return;
        };
        let Ok(session) = self.services.accounts.page_session() else {
            return;
        };
        if Some(session.context()) != self.context.as_ref() || !session.verify() {
            return;
        }
        let context = session.context().clone();
        let cached = self.cache_binding.as_ref().and_then(|binding| {
            let (store, scope) = binding.clone().into_parts();
            CachedPageReadSession::new(session.clone(), store, scope).ok()
        });
        let continuation = match request {
            Request::List(page) if page > 1 => {
                let Some(list) = self
                    .releases
                    .list
                    .as_ref()
                    .filter(|list| list.value.next == Some(page))
                else {
                    return;
                };
                if self.releases.busy() || self.releases.awaiting_repository {
                    return;
                }
                Some((list.value.collection, list.value.historical))
            }
            _ => None,
        };
        let offline = continuation.map_or_else(
            || !force_online && (preliminary || self.release_offline()),
            |(_, historical)| historical,
        );
        let collection = continuation.and_then(|(collection, _)| collection);
        if self.releases.authorization.is_none() {
            self.releases.authorization = self.current_authorization(repository.id());
        }
        // A provisional first preview is waiting for the summary read: record that, so a
        // cancellation resumes a settled read instead of leaving the tab on a stale preview.
        let waiting_for_parent = preliminary && self.repository_summary_pending();
        let state = &mut self.releases;
        let preview = matches!(request, Request::List(1)) && !offline && state.list.is_none();
        state.cancel_read();
        state.requested = true;
        match request {
            Request::List(1) => {
                state.list_error = None;
                state.list_failure_confirmed = false;
                state.awaiting_repository = waiting_for_parent;
                state.invalidate_featured_detail();
            }
            Request::List(_) => state.continuation_error = None,
            Request::Detail(_) => {
                state.detail_error = None;
                state.detail_failure_confirmed = false;
                // A provisional detail read only previews the saved observation; the settled
                // parent read then revalidates it once.
                state.detail_needs_refresh = preliminary;
            }
            Request::Featured(_) => {
                if let DefaultRelease::Featured {
                    detail,
                    detail_needs_refresh,
                    failure,
                    ..
                } = &mut state.default_release
                {
                    *detail_needs_refresh = false;
                    *failure = None;
                    if detail.as_ref().is_some_and(Result::is_err) {
                        *detail = None;
                    }
                }
            }
        }
        let work = Work::new();
        let cancel = work.token();
        let serial = state.serial;
        let inbox = state.inbox.clone();
        state.work = Some((request, work));
        if self
            .services
            .executor
            .handle()
            .spawn(async move {
                if preview
                    && let Some(cached) = &cached
                    && let Ok(value) = read_list(
                        &session,
                        Some(cached),
                        &repository,
                        1,
                        None,
                        true,
                        cancel.clone(),
                    )
                    .await
                {
                    inbox.lock().expect("release inbox").push(Reply {
                        serial,
                        context: context.clone(),
                        repository: repository.clone(),
                        preliminary: true,
                        result: ResultValue::ListPreview(value),
                    });
                }
                let result = match request {
                    Request::List(page) => ResultValue::List(
                        read_list(
                            &session,
                            cached.as_ref(),
                            &repository,
                            page,
                            collection,
                            offline,
                            cancel,
                        )
                        .await,
                    ),
                    Request::Detail(id) | Request::Featured(id) => ResultValue::Detail(
                        read_detail(&session, cached.as_ref(), &repository, id, offline, cancel)
                            .await,
                    ),
                };
                inbox.lock().expect("release inbox").push(Reply {
                    serial,
                    context,
                    repository,
                    preliminary,
                    result,
                });
            })
            .is_err()
        {
            state.work = None;
            let error = Failure::new(FailureKind::Retryable, "Background services are closing.");
            match request {
                Request::List(1) => state.list_error = Some(error),
                Request::List(_) => state.continuation_error = Some(error),
                Request::Detail(_) => state.detail_error = Some(error),
                Request::Featured(_) => {
                    if let DefaultRelease::Featured {
                        detail, failure, ..
                    } = &mut state.default_release
                    {
                        *failure = None;
                        *detail = Some(Err(error));
                    }
                }
            }
        }
        cx.notify();
    }

    pub(super) fn drain_releases(&mut self, cx: &mut Context<Self>) {
        let replies = std::mem::take(&mut *self.releases.inbox.lock().expect("release inbox"));
        for reply in replies {
            if self.releases.serial != reply.serial
                || !self.can_refresh()
                || !self.cache_allowed()
                || self.context.as_ref() != Some(&reply.context)
                || !self
                    .details
                    .as_ref()
                    .is_some_and(|details| details.identity == reply.repository)
            {
                continue;
            }
            if let ResultValue::ListPreview(value) = reply.result {
                if self.releases.list.is_none() && !self.releases.denied {
                    self.releases.list = Some(value);
                    cx.notify();
                }
                continue;
            }
            let Some((request, _)) = self.releases.work.take() else {
                continue;
            };
            match reply.result {
                ResultValue::ListPreview(_) => unreachable!(),
                ResultValue::List(result) if matches!(request, Request::List(page) if page > 1) => {
                    self.apply_release_continuation(result);
                    self.ensure_release_detail(cx);
                }
                ResultValue::List(result) => {
                    if reply.preliminary
                        && result
                            .as_ref()
                            .is_err_and(|error| error.kind == FailureKind::Offline)
                    {
                        if let Some(error) = self.error.clone() {
                            self.settle_releases_after_repository_error(&error);
                        }
                        // A provisional first-page miss is not an outcome. The selected release
                        // may still have its own saved by-ID observation, and the settled parent
                        // read issues the real lookup either way.
                        self.ensure_release_detail(cx);
                        cx.notify();
                        continue;
                    }
                    self.releases.detail_error = None;
                    self.releases.list_failure_provisional = reply.preliminary;
                    match result {
                        Ok(mut value) => {
                            self.releases.continuation_error = None;
                            self.releases.list_miss_from_unverified = false;
                            let failure = value.failure.take();
                            // Only a network read that is current, uncached and without a retained
                            // failure re-confirms access. Until then the denial keeps the old
                            // cache/preview hidden.
                            let confirmed =
                                !reply.preliminary && value.cached.is_none() && failure.is_none();
                            if self.releases.denied && !confirmed {
                                self.releases.denied_retry = false;
                                self.releases.list = None;
                                self.releases.detail = None;
                                self.releases.detail_error = None;
                                self.releases.list_error = None;
                                cx.notify();
                                continue;
                            }
                            if confirmed {
                                self.releases.denied = false;
                                self.releases.denied_retry = false;
                            }
                            let featured_id = match self.releases.default_release {
                                DefaultRelease::Featured { id, .. } => Some(id),
                                _ => None,
                            };
                            let listed: std::collections::HashSet<u64> = value
                                .value
                                .releases
                                .iter()
                                .map(|release| release.id)
                                .collect();
                            let retained =
                                |id: &u64| featured_id == Some(*id) || listed.contains(id);
                            self.releases.row_focus.retain(|id, _| retained(id));
                            self.releases.title_focus.retain(|id, _| retained(id));
                            // Disclosure choices are kept for releases that only return on a
                            // later page; a refresh must not silently close them.
                            // Parent details can succeed only as a historical snapshot with
                            // `revalidation_failed`; that is already a confirmed failed refresh.
                            // Keep the parent evidence when the child itself replayed the cache.
                            let retained = value.cached.is_some() || value.value.historical;
                            let parent_failed = self.retained_parent_failure(retained);
                            self.releases.list_failure_confirmed =
                                failure.is_some() || parent_failed.is_some();
                            // A cache replay while the settled parent summary failure stands is a
                            // confirmed failed refresh that still has a readable value. The child
                            // read itself succeeded, so the parent evidence supplies the message
                            // that makes the local Retry render.
                            let failure = failure
                                .or_else(|| parent_failed.as_ref().map(Failure::parent_refresh));
                            self.releases.list = Some(value);
                            self.releases.list_error = failure;
                        }
                        Err(error) => {
                            // A completed error reply is a confirmed outcome, not a preview. The
                            // provisional flag above still hides cache-only reads.
                            self.releases.list_failure_confirmed = true;
                            if self.releases.denied {
                                self.releases.denied_retry = false;
                                self.releases.list = None;
                                self.releases.detail = None;
                                // Keep the refusal and expose a local retry instead of a spinner
                                // with no way forward.
                                self.releases.list_error = Some(error);
                                cx.notify();
                                continue;
                            }
                            if error.retryable() {
                                self.releases.mark_historical();
                                self.releases.list_failure_confirmed = true;
                                // A miss that only exists because the summary never verified the
                                // identity is recovered by a later verified identity instead of
                                // waiting for a manual Retry. The child's own message and its
                                // summary-owned Retry stay exactly as they were.
                                self.releases.list_miss_from_unverified =
                                    self.repository_reads_snapshot_only;
                            } else {
                                // The error reply is still a confirmed outcome; keep the local
                                // message (and Retry for offline/retryable kinds).
                                self.releases.list = None;
                            }
                            if error.kind == FailureKind::Denied {
                                self.releases.detail = None;
                                self.releases.default_release = DefaultRelease::Skipped;
                            }
                            self.releases.list_error = Some(error);
                        }
                    }
                    if self.releases.selection.as_ref().is_some_and(|selection| {
                        self.releases.release_in_list(selection.id).is_some()
                    }) {
                        self.releases.detail = None;
                    } else if let Some(detail) = &mut self.releases.detail {
                        detail
                            .cached
                            .get_or_insert_with(|| "Earlier in this session".into());
                    }
                    self.ensure_release_detail(cx);
                }
                ResultValue::Detail(result) if matches!(request, Request::Featured(_)) => {
                    let shown = matches!(
                        self.releases.default_release,
                        DefaultRelease::Featured {
                            detail: Some(Ok(_)),
                            ..
                        }
                    );
                    if !shown && self.releases.list_viewport.handle.offset().y < gpui::px(-1.0) {
                        // The first lookup must not insert content above the reader's position.
                        self.releases.default_release = DefaultRelease::Skipped;
                    } else if let DefaultRelease::Featured {
                        detail, failure, ..
                    } = &mut self.releases.default_release
                    {
                        match result {
                            Ok(mut value) => {
                                *failure = value.failure.take();
                                *detail = Some(Ok(value));
                            }
                            Err(error) => {
                                // Keep a same-authorized by-ID value for a transient failure and
                                // expose the retry beside it. Denial replaces the content.
                                let retained = error.kind == FailureKind::Retryable
                                    && matches!(detail, Some(Ok(_)));
                                if retained {
                                    if let Some(Ok(detail)) = detail {
                                        detail.cached.get_or_insert_with(|| {
                                            "Earlier in this session".into()
                                        });
                                    }
                                    *failure = Some(error);
                                } else {
                                    *failure = None;
                                    *detail = Some(Err(error));
                                }
                            }
                        }
                    }
                }
                ResultValue::Detail(result) => match result {
                    Ok(mut value) => {
                        let mut failure = value.failure.take();
                        let retained = value.cached.is_some();
                        let parent_failed = self.retained_parent_failure(retained);
                        if failure.is_none()
                            && let Some(parent) = &parent_failed
                        {
                            // The retained replay succeeded only because the settled parent
                            // summary failure says the refresh never recovered. Own that fact
                            // locally so the detail shows Cached with its own parent Retry.
                            failure = Some(Failure::parent_refresh(parent));
                        }
                        self.releases.detail_failure_confirmed =
                            failure.is_some() || parent_failed.is_some();
                        self.releases.detail_error = failure;
                        self.releases.detail = Some(value);
                    }
                    Err(error)
                        if reply.preliminary
                            && error.kind != FailureKind::Denied
                            && self.releases_parent_pending() =>
                    {
                        // A preview miss says nothing about the release yet: keep the detail
                        // empty (loading) and let the settled parent read re-issue the lookup.
                        self.releases.detail = None;
                        self.releases.detail_error = None;
                        self.releases.detail_failure_confirmed = false;
                        self.releases.detail_needs_refresh = true;
                        cx.notify();
                    }
                    Err(error) => {
                        if error.kind != FailureKind::Retryable {
                            self.releases.detail = None;
                        } else if let Some(detail) = &mut self.releases.detail {
                            // The standalone detail also retains the value it already showed
                            // and states the confirmed failure next to a Retry.
                            detail
                                .cached
                                .get_or_insert_with(|| "Earlier in this session".into());
                        }
                        self.releases.detail_failure_confirmed =
                            error.kind == FailureKind::Retryable;
                        self.releases.detail_error = Some(error);
                    }
                },
            }
            let selected = self
                .releases
                .selection
                .as_ref()
                .map(|selection| selection.id);
            self.releases.prune_readers(selected, cx);
            cx.notify();
        }
        self.ensure_inline_latest(cx);
    }

    fn verified_latest(&self, cx: &Context<Self>) -> Option<u64> {
        self.repository_binding()?;
        self.overview()?.read(cx).verified_latest_summary_id()
    }

    fn live_latest(&self, cx: &Context<Self>) -> Option<u64> {
        let list = self.releases.list.as_ref()?;
        if list.cached.is_some() || self.release_offline() {
            return None;
        }
        self.verified_latest(cx)
    }

    fn ensure_inline_latest(&mut self, cx: &mut Context<Self>) {
        if self.tab != RepositoryTab::Releases
            || self.releases.selection.is_some()
            || self.releases.busy()
            || self.releases.awaiting_repository
            || !self.can_refresh()
            || !self.cache_allowed()
        {
            return;
        }
        let Some(latest) = self.live_latest(cx) else {
            return;
        };
        if matches!(self.releases.default_release, DefaultRelease::Pending) {
            if self.releases.list_viewport.handle.offset().y < gpui::px(-1.0) {
                self.releases.default_release = DefaultRelease::Skipped;
                return;
            }
            self.releases.default_release = DefaultRelease::Featured {
                id: latest,
                detail: None,
                detail_needs_refresh: true,
                failure: None,
            };
            if !self.releases.disclosure_chosen.contains(&latest) {
                self.releases.expanded_releases.insert(latest);
            }
            cx.notify();
        }
        if matches!(&self.releases.default_release,
            DefaultRelease::Featured { id, detail_needs_refresh, detail, .. }
                if *id == latest && (*detail_needs_refresh || detail.is_none()))
            && self.releases.release_in_list(latest).is_none()
        {
            self.request_releases(Request::Featured(latest), false, false, cx);
        }
    }

    fn apply_release_continuation(&mut self, result: Result<Observation<Listing>, Failure>) {
        match result {
            Ok(page) => {
                if let Some(list) = &mut self.releases.list {
                    list.value.append(
                        page.value.releases,
                        page.value.next,
                        page.value.completeness,
                    );
                }
            }
            Err(error) if error.kind == FailureKind::Denied => {
                self.releases.list = None;
                self.releases.detail = None;
                self.releases.default_release = DefaultRelease::Skipped;
                self.releases.list_error = Some(error);
            }
            Err(error) => self.releases.continuation_error = Some(error),
        }
    }

    fn ensure_release_detail(&mut self, cx: &mut Context<Self>) {
        if self.releases.busy()
            || self.releases.detail_error.is_some()
            || self
                .releases
                .list_error
                .as_ref()
                .is_some_and(|error| error.kind == FailureKind::Denied)
        {
            return;
        }
        if let Some(selection) = &self.releases.selection
            && self.releases.release_in_list(selection.id).is_none()
            && (self.releases.detail_needs_refresh
                || !self
                    .releases
                    .detail
                    .as_ref()
                    .is_some_and(|detail| detail.cached.is_none()))
        {
            let preliminary = self.repository_summary_pending();
            self.request_releases(Request::Detail(selection.id), preliminary, false, cx);
        }
    }

    pub(super) fn open_summary_release(&mut self, id: u64, cx: &mut Context<Self>) {
        self.open_release(id, true, None, cx);
    }

    fn open_release(
        &mut self,
        id: u64,
        summary: bool,
        return_focus: Option<FocusHandle>,
        cx: &mut Context<Self>,
    ) {
        if !self.can_refresh() || !self.cache_allowed() {
            return;
        }
        if self.releases.denied {
            // The repository already refused this account; an overview entry must not revive
            // cached notes or asset metadata before the network confirms access again.
            return;
        }
        let featured = (self.live_latest(cx) == Some(id))
            .then(|| self.releases.featured_release(id))
            .flatten()
            .map(|(release, cached)| Observation {
                value: release.clone(),
                cached: cached.map(str::to_owned),
                failure: None,
            });
        if !summary
            && (self.tab != RepositoryTab::Releases
                || self.releases.release_in_list(id).is_none() && featured.is_none())
        {
            return;
        }
        if let Some(selection) = &mut self.releases.selection
            && selection.id == id
        {
            // A new entry point owns the Back destination. The overview has no source handle, so
            // Back falls back to the Releases tab instead of an old list-title handle.
            selection.return_focus = return_focus;
            self.select_tab(RepositoryTab::Releases, cx);
            return;
        }
        let reading_featured = matches!(self.releases.work, Some((Request::Featured(_), _)));
        if reading_featured
            && matches!(
                &self.releases.default_release,
                DefaultRelease::Featured {
                    detail: Some(Ok(_)),
                    ..
                }
            )
        {
            self.releases.invalidate_featured_detail();
        } else if reading_featured
            || matches!(self.releases.default_release, DefaultRelease::Pending)
        {
            self.releases.default_release = DefaultRelease::Skipped;
        }
        if matches!(
            self.releases.work,
            Some((Request::Detail(_) | Request::Featured(_), _))
        ) {
            self.releases.cancel_read();
        }
        self.releases.list_viewport.cancel();
        self.releases.detail_viewport = view::Viewport::default();
        self.releases.detail = featured.filter(|_| self.releases.release_in_list(id).is_none());
        self.releases.detail_error = None;
        self.releases.selection = Some(Selection { id, return_focus });
        self.releases.focus_detail = true;
        self.select_tab(RepositoryTab::Releases, cx);
        self.ensure_release_detail(cx);
        cx.notify();
    }

    fn back_to_releases(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.releases.work, Some((Request::Detail(_), _))) {
            self.releases.cancel_read();
        }
        self.releases.cancel_interactions(cx);
        self.releases.detail = None;
        self.releases.detail_error = None;
        if let Some(selection) = self.releases.selection.take() {
            let tab = self.tab_focus[RepositoryTab::ALL
                .iter()
                .position(|tab| *tab == RepositoryTab::Releases)
                .unwrap()]
            .clone();
            let origin = selection.return_focus.filter(|_| {
                self.releases.release_in_list(selection.id).is_some()
                    || self.live_latest(cx) == Some(selection.id)
                        && self.releases.featured_release(selection.id).is_some()
            });
            window.focus(&origin.unwrap_or(tab), cx);
        }
        self.releases.prune_readers(None, cx);
        cx.notify();
    }

    /// Discloses any displayed release in place. Latest only picked the initial entry; after that
    /// every card has the same header affordance and keeps its own state through refreshes.
    fn toggle_release(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.tab != RepositoryTab::Releases || self.releases.selection.is_some() {
            return;
        }
        let displayed = self.releases.release_in_list(id).is_some()
            || (self.live_latest(cx) == Some(id) && self.releases.featured_release(id).is_some());
        if !displayed {
            return;
        }
        self.releases.disclosure_chosen.insert(id);
        if self.releases.expanded_releases.remove(&id) {
            if let Some((_, reader)) = self.releases.readers.remove(&id) {
                reader.update(cx, |reader, cx| reader.cancel_interactions(cx));
            }
        } else {
            self.releases.expanded_releases.insert(id);
        }
        cx.notify();
    }
}

impl State {
    fn mark_historical(&mut self) {
        for cached in [
            self.list.as_mut().map(|list| &mut list.cached),
            self.detail.as_mut().map(|detail| &mut detail.cached),
        ]
        .into_iter()
        .flatten()
        {
            cached.get_or_insert_with(|| "Earlier in this session".into());
        }
        // A retained page may no longer match the remote order or collection. Continuation must
        // replay the same saved generation instead of appending a live page to an older page one.
        if let Some(list) = &mut self.list {
            list.value.historical = true;
        }
    }
}

type CachedRead<T> = Result<Scoped<PageValue<T>>, PageCacheError<RepositoryExtrasError>>;

fn observation<T>(result: CachedRead<T>) -> Result<Observation<T>, Failure> {
    match result.map_err(Failure::cache)?.value {
        PageValue::Value {
            value,
            origin,
            metadata,
        } => Ok(Observation {
            value,
            cached: (origin == PageOrigin::HistoricalSnapshot)
                .then(|| format_sync_age(metadata.verified_at_ms)),
            failure: None,
        }),
        PageValue::Miss(_) => Err(Failure::offline()),
    }
}

async fn read_list(
    session: &PageReadSession,
    cached: Option<&CachedPageReadSession>,
    repository: &RepositoryIdentity,
    page: u32,
    collection: Option<CollectionGeneration>,
    offline: bool,
    cancel: CancellationToken,
) -> Result<Observation<Listing>, Failure> {
    let limits = list_limits();
    let mode = if offline {
        PageReadMode::Offline
    } else {
        PageReadMode::Online
    };
    let generation = if page == 1 && !offline {
        Some(new_collection_generation())
    } else {
        collection
    };
    let Some(cached) = cached.filter(|_| page == 1 || generation.is_some()) else {
        if offline {
            return Err(Failure::offline());
        }
        return session
            .release_page(repository, page, &limits, cancel)
            .await
            .map(|scoped| Observation {
                value: Listing::new(scoped.value, None),
                cached: None,
                failure: None,
            })
            .map_err(|error| Failure::read(&error));
    };
    let result = list_observation(
        cached
            .release_page(mode, repository, page, &limits, generation, cancel.clone())
            .await,
        offline,
    );
    match result {
        Err(error) if page == 1 && !offline && error.kind == FailureKind::Retryable => {
            match list_observation(
                cached
                    .release_page(PageReadMode::Offline, repository, 1, &limits, None, cancel)
                    .await,
                true,
            ) {
                Err(miss) if miss.kind == FailureKind::Offline => Err(error),
                Err(other) => Err(other),
                Ok(mut stored) => {
                    stored.failure = Some(error);
                    Ok(stored)
                }
            }
        }
        Err(error) if page == 1 && offline && error.kind == FailureKind::Offline => {
            // Older builds saved a bounded aggregate without continuation identity.
            let legacy = observation(
                cached
                    .releases(
                        PageReadMode::Offline,
                        repository,
                        &RepositoryExtrasLimits::default(),
                        cancel,
                    )
                    .await,
            )?;
            if let ExtrasCompleteness::Partial { reasons } = &legacy.value.completeness {
                for reason in reasons {
                    if let ExtrasIncompleteReason::Failed(error) = reason {
                        let failure = Failure::read(error);
                        if failure.kind == FailureKind::Denied {
                            return Err(failure);
                        }
                    }
                }
            }
            Ok(Observation {
                value: Listing {
                    historical: true,
                    ..Listing::new(
                        ReleasePage {
                            releases: legacy.value.releases,
                            completeness: legacy.value.completeness,
                            next: None,
                        },
                        None,
                    )
                },
                cached: legacy.cached,
                failure: None,
            })
        }
        other => other,
    }
}

fn list_observation(
    result: CachedRead<ReleasePage>,
    historical: bool,
) -> Result<Observation<Listing>, Failure> {
    let result = result.map_err(Failure::cache)?;
    let PageValue::Value {
        value,
        origin,
        metadata,
    } = result.value
    else {
        return Err(Failure::offline());
    };
    let mut listing = Listing::new(value, metadata_feed_collection(&metadata));
    listing.historical = historical || origin == PageOrigin::HistoricalSnapshot;
    Ok(Observation {
        value: listing,
        cached: (origin == PageOrigin::HistoricalSnapshot)
            .then(|| format_sync_age(metadata.verified_at_ms)),
        failure: None,
    })
}

async fn read_detail(
    session: &PageReadSession,
    cached: Option<&CachedPageReadSession>,
    repository: &RepositoryIdentity,
    id: u64,
    offline: bool,
    cancel: CancellationToken,
) -> Result<Observation<Arc<Release>>, Failure> {
    let limits = RepositoryExtrasLimits::default();
    let read = match (cached, offline) {
        (Some(cached), offline) => {
            let mode = if offline {
                PageReadMode::Offline
            } else {
                PageReadMode::Online
            };
            let result = observation(
                cached
                    .release(mode, repository, id, &limits, cancel.clone())
                    .await,
            );
            match result {
                Err(error) if !offline && error.kind == FailureKind::Retryable => {
                    match observation(
                        cached
                            .release(
                                PageReadMode::Offline,
                                repository,
                                id,
                                &limits,
                                cancel.clone(),
                            )
                            .await,
                    ) {
                        Err(miss) if miss.kind == FailureKind::Offline => Err(error),
                        Err(other) => Err(other),
                        Ok(mut stored) => {
                            stored.failure = Some(error);
                            Ok(stored)
                        }
                    }
                }
                other => other,
            }
        }
        (None, true) => Err(Failure::offline()),
        (None, false) => session
            .release(repository, id, &limits, cancel.clone())
            .await
            .map(|scoped| Observation {
                value: scoped.value,
                cached: None,
                failure: None,
            })
            .map_err(|error| Failure::read(&error)),
    };
    let read = if offline
        && read
            .as_ref()
            .is_err_and(|error| error.kind == FailureKind::Offline)
        && let Some(cached) = cached
    {
        let legacy = observation(
            cached
                .latest_release(PageReadMode::Offline, repository, &limits, cancel)
                .await,
        )?;
        match legacy.value.release.filter(|release| release.id == id) {
            Some(value) => Observation {
                value,
                cached: legacy.cached,
                failure: None,
            },
            None => return Err(Failure::offline()),
        }
    } else {
        read?
    };
    Ok(Observation {
        value: Arc::new(read.value),
        cached: read.cached,
        failure: read.failure,
    })
}
