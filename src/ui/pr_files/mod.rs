//! Read-only Files changed pane. Its host activates it only on demand.
mod context;
mod diff;
mod navigator;
mod selection;
#[cfg(test)]
#[path = "../../bin_support/pr_files_tests.rs"]
pub(crate) mod tests;
mod words;
use crate::data::{Scoped, pr_files::FilesSession};
use crate::domain::{error::GitHubError, repository::RepositoryError};
use crate::github::pr_files::{FILE_LIMIT, File, Page, PageEnd, Patch, Status, patch::RowKind};
use crate::network::{
    cancel::{CancellationToken, CancellationTokenSource},
    executor::BackgroundExecutor,
    page_prefetch::PagePrefetch,
};
use crate::ui::{
    scroll::{self, Bar, BarId, Motion, OnDragging, Placement, ScrollTarget, Style, WheelAxes},
    work_list_pager::range_pager,
};
use diff::Diff;
use ely_core::{
    buttons::{Button, ButtonVariant},
    motion::Spinner,
    primitives::{Icon, IconName, Tooltip},
    theme::{ActiveTheme, ControlSize, IconSize, TextSize},
};
use gpui::{
    Context, IntoElement, Pixels, Render, ScrollHandle, Task, UniformListScrollHandle, Window, div,
    prelude::*, px,
};
use navigator::Navigator;
use std::{
    rc::Rc,
    sync::{Arc, Mutex},
    time::Instant,
};

type PageResult = Result<Scoped<Page>, RepositoryError>;

struct PageRequest {
    number: u32,
    source: CancellationTokenSource,
    foreground: bool,
    refresh: bool,
    completed: Arc<Mutex<Option<PageResult>>>,
}

pub struct FilesView {
    session: FilesSession,
    executor: Arc<BackgroundExecutor>,
    active: bool,
    page: Option<Page>,
    reopen_page: u32,
    reachable_through: u32,
    /// Lowest page number at which a confirmed reply ended the list. Numbers past
    /// it stay unselectable even if the visible page's older reply said `More`.
    ended: Option<u32>,
    selected: usize,
    widest_row: Option<usize>,
    widest_text: gpui::Pixels,
    request: Option<PageRequest>,
    prefetch: PagePrefetch<Page>,
    receiver: Option<Task<()>>,
    rejection_watch: Option<Task<()>>,
    failure: Option<(u32, RepositoryError)>,
    /// The current failure came from an explicit Refresh rather than page navigation.
    refresh_failed: bool,
    diff_scroll: UniformListScrollHandle,
    file_scroll: ScrollHandle,
    diff_motion: Motion<ScrollHandle>,
    file_motion: Motion<ScrollHandle>,
    file_bars: scroll::Bars,
    diff_bars: scroll::Bars,
    clock_origin: Instant,
    #[cfg(test)]
    clock_pinned: std::cell::Cell<Option<u64>>,
    diff: Diff,
    navigator: Navigator,
    body_width: Pixels,
}

impl FilesView {
    pub fn new(session: FilesSession, executor: Arc<BackgroundExecutor>) -> Self {
        let diff_scroll = UniformListScrollHandle::new();
        let file_scroll = ScrollHandle::new();
        let diff_motion = Motion::new(diff_scroll.0.borrow().base_handle.clone());
        let file_motion = Motion::new(file_scroll.clone());
        Self {
            session,
            executor,
            active: false,
            page: None,
            reopen_page: 1,
            reachable_through: 1,
            ended: None,
            selected: 0,
            widest_row: None,
            widest_text: gpui::Pixels::ZERO,
            request: None,
            prefetch: PagePrefetch::default(),
            receiver: None,
            rejection_watch: None,
            failure: None,
            refresh_failed: false,
            diff_scroll,
            file_scroll,
            diff_motion,
            file_motion,
            file_bars: scroll::Bars::new(),
            diff_bars: scroll::Bars::new(),
            clock_origin: Instant::now(),
            #[cfg(test)]
            clock_pinned: std::cell::Cell::new(None),
            diff: Diff::new(),
            navigator: Navigator::new(),
            body_width: px(560.),
        }
    }

    pub(super) fn now_ms(&self) -> u64 {
        #[cfg(test)]
        if let Some(pinned) = self.clock_pinned.get() {
            return pinned;
        }
        self.clock_origin.elapsed().as_millis() as u64
    }

    /// Pins this view's motion clock so tests can step an animation without sleeping.
    #[cfg(test)]
    pub(super) fn pin_clock(&self, milliseconds: Option<u64>) {
        self.clock_pinned.set(milliseconds);
    }

    // The offline preview reuses one entity while the Shell mounts one per PR.
    #[allow(dead_code)]
    pub fn rebind(&mut self, session: FilesSession, cx: &mut Context<Self>) {
        self.cancel();
        self.session = session;
        self.page = None;
        self.reopen_page = 1;
        self.prefetch = PagePrefetch::default();
        self.reachable_through = 1;
        self.ended = None;
        self.failure = None;
        self.refresh_failed = false;
        self.reset_filter(cx);
        self.reset_selection(cx);
        if self.active {
            self.load(1, cx);
        }
        cx.notify();
    }

    fn watch_rejection(&mut self, cx: &mut Context<Self>) {
        if self.rejection_watch.is_some() {
            return;
        }
        self.rejection_watch = Some(cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(50))
                    .await;
                let Ok(keep_watching) = view.update(cx, |view, cx| {
                    if !view.active {
                        return false;
                    }
                    if view.withdraw_rejected_pages(cx) {
                        cx.notify();
                    }
                    true
                }) else {
                    break;
                };
                if !keep_watching {
                    break;
                }
            }
        }));
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if active {
            self.watch_rejection(cx);
        } else {
            self.rejection_watch = None;
        }
        let opened = active && !self.active;
        self.active = active;
        if !active {
            self.cancel_transition_read(cx);
            self.settle_context_denial(cx);
            self.cancel();
            if self.page.as_ref().is_some_and(|page| !page.reusable) {
                self.reopen_page = self.page.take().unwrap().number;
                if self.failure.as_ref().is_some_and(|(failed, error)| {
                    *failed != self.reopen_page
                        && !(self.refresh_failed && *failed == 1)
                        && !error.denies_read()
                }) {
                    self.failure = None;
                }
                self.reset_selection(cx);
            }
        } else if !self.can_publish_pages() {
            // Reentry must retire a reusable page denied by a sibling and recapture
            // the account authorization before any prefetch planning can run.
            self.recover_rejected_pages(cx);
        } else if self.page.is_none() && self.failure.is_none() {
            self.load(self.reopen_page, cx);
        } else if opened {
            self.plan_prefetch(cx);
        }
        cx.notify();
    }

    pub fn is_current(&self) -> bool {
        self.session.verify()
    }

    pub fn is_loading(&self) -> bool {
        self.request
            .as_ref()
            .is_some_and(|request| request.foreground)
            && self.is_current()
    }

    /// True only for an explicit Refresh. Page navigation shows its own pager
    /// spinner, so the Shell must not spin its refresh control for it.
    pub fn is_refreshing(&self) -> bool {
        self.request
            .as_ref()
            .is_some_and(|request| request.foreground && request.refresh)
            && self.is_current()
    }

    /// True when the captured authorization is still the active one. A confirmed
    /// credential rejection changes this without changing [`Self::is_current`].
    fn can_publish_pages(&self) -> bool {
        self.session.can_publish_pages()
    }

    /// Drops buffered and visible pages after a confirmed credential rejection so a
    /// page that was never opened cannot be shown from memory. Returns whether
    /// anything was retired.
    fn withdraw_rejected_pages(&mut self, cx: &mut Context<Self>) -> bool {
        if self.can_publish_pages() {
            return false;
        }
        let retired = self.page.is_some()
            || self.request.is_some()
            || self.prefetch.values().next().is_some();
        if !retired {
            return false;
        }
        self.cancel_read();
        self.prefetch = PagePrefetch::default();
        self.page = None;
        self.reopen_page = 1;
        self.reachable_through = 1;
        self.ended = None;
        self.refresh_failed = false;
        if !self
            .failure
            .as_ref()
            .is_some_and(|(_, error)| error.denies_read())
        {
            self.failure = None;
        }
        self.reset_selection(cx);
        cx.notify();
        true
    }

    /// One recovery path for a same-account rejection: retire everything read
    /// under the refused authorization, adopt the account's fresh authorization
    /// for this PR, and read page one again. A retired private patch is dropped
    /// before the fresh session can make it publishable again.
    fn recover_rejected_pages(&mut self, cx: &mut Context<Self>) -> bool {
        if self.can_publish_pages() {
            return false;
        }
        self.cancel_read();
        self.prefetch = PagePrefetch::default();
        self.page = None;
        self.reopen_page = 1;
        self.reachable_through = 1;
        self.ended = None;
        self.refresh_failed = false;
        if !self
            .failure
            .as_ref()
            .is_some_and(|(_, error)| error.denies_read())
        {
            self.failure = None;
        }
        self.diff.context.cancel();
        self.reset_selection(cx);
        let Ok(session) = self.session.recapture() else {
            cx.notify();
            return true;
        };
        self.session = session;
        self.failure = None;
        self.start_page_read(1, true, true, cx);
        cx.notify();
        true
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.active || self.is_loading() || !self.is_current() {
            return false;
        }
        if self.cancel_transition_read(cx) {
            return false;
        }
        if self.settle_context_denial(cx) {
            return false;
        }
        self.prefetch = PagePrefetch::default();
        self.failure = None;
        self.refresh_failed = false;
        self.diff.context.cancel();
        if self.recover_rejected_pages(cx) {
            return true;
        }
        self.start_page_read(1, true, true, cx);
        cx.notify();
        true
    }

    fn load(&mut self, number: u32, cx: &mut Context<Self>) -> bool {
        if !self.active || self.is_loading() || !self.is_current() {
            return false;
        }
        if self.settle_page_denial(cx) || self.settle_context_denial(cx) {
            return false;
        }
        // A same-account credential rejection retires every page read before it,
        // including warmed replies and the page already on screen. Recovery reads
        // page one under the account's fresh authorization, never the old number.
        if self.recover_rejected_pages(cx) {
            return true;
        }
        // The pager always navigates. Only the failure banner's Retry replays the
        // operation that failed, so a Previous click never inherits refresh intent.
        if self.page.as_ref().is_some_and(|page| page.number == number) {
            return false;
        }
        self.failure = None;
        self.refresh_failed = false;
        if let Some(page) = self.prefetch.take(number as usize) {
            self.show_page(page, true, cx);
            self.prefetch_next(cx);
        } else {
            self.diff.context.cancel();
            self.select_ready_or_read(number, cx);
        }
        cx.notify();
        true
    }

    /// The failure banner's Retry replays the stored failed operation: an explicit
    /// Refresh reissues the refresh, a failed navigation stays a page read.
    fn retry_failed(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.active || self.is_loading() || !self.is_current() {
            return false;
        }
        let Some((number, _)) = self.failure.as_ref() else {
            return false;
        };
        let number = *number;
        if self.refresh_failed {
            return self.refresh(cx);
        }
        if self.cancel_transition_read(cx) || self.settle_context_denial(cx) {
            return false;
        }
        if self.recover_rejected_pages(cx) {
            return true;
        }
        self.failure = None;
        self.diff.context.cancel();
        self.start_page_read(number, true, false, cx);
        cx.notify();
        true
    }

    /// Selects a reply the worker already queued, promotes a live request to
    /// foreground, or starts a fresh read. A completed background failure is not
    /// promoted: it would surface as a Retry banner for a page nobody reread.
    fn select_ready_or_read(&mut self, number: u32, cx: &mut Context<Self>) {
        let queued = self
            .request
            .as_ref()
            .filter(|request| request.number == number)
            .and_then(|request| request.completed.lock().unwrap().take());
        if let Some(result) = queued {
            self.cancel_transition_read(cx);
            match result {
                Ok(scoped)
                    if &scoped.context == self.session.context()
                        && scoped.value.number == number
                        && scoped.value.reusable =>
                {
                    self.show_page(scoped.value, true, cx);
                    self.prefetch_next(cx);
                }
                // The refusal arrived after the first check, so honour it here
                // instead of retrying a page this token may no longer read.
                Err(error) if error.denies_read() => {
                    self.apply_queued_denial(Some(error), cx);
                }
                _ => self.start_page_read(number, true, false, cx),
            }
        } else if let Some(request) = self
            .request
            .as_mut()
            .filter(|request| request.number == number)
        {
            request.foreground = true;
        } else if !self.cancel_transition_read(cx) {
            self.start_page_read(number, true, false, cx);
        }
    }

    fn start_page_read(
        &mut self,
        number: u32,
        foreground: bool,
        refresh: bool,
        cx: &mut Context<Self>,
    ) {
        let session = self.session.clone();
        let (token, source) = CancellationToken::new();
        let worker_token = token.clone();
        let worker_session = session.clone();
        let completed = Arc::new(Mutex::new(None));
        let delivery = completed.clone();
        let worker = self.executor.handle().spawn(async move {
            let result = worker_session.page(number, worker_token.clone()).await;
            let mut delivery = delivery.lock().unwrap();
            if !worker_token.is_cancelled() {
                *delivery = Some(result);
            }
        });
        match worker {
            Ok(worker) => {
                self.request = Some(PageRequest {
                    number,
                    source,
                    foreground,
                    refresh,
                    completed: completed.clone(),
                });
                self.receiver = Some(cx.spawn(async move |view, cx| {
                    let result = match worker.await {
                        Ok(()) => completed.lock().unwrap().take(),
                        Err(_) => Some(Err(worker_closed())),
                    };
                    if let Some(result) = result {
                        let _ = view.update(cx, |view, cx| {
                            view.finish_read(&session, &token, number, result, cx);
                        });
                    }
                }));
            }
            Err(_) if foreground => {
                self.failure = Some((number, worker_closed()));
                self.refresh_failed = refresh;
            }
            Err(_) => self.prefetch.stop(),
        }
    }

    fn accepts_reply(&self, session: &FilesSession, token: &CancellationToken) -> bool {
        self.active
            && !token.is_cancelled()
            && self.is_current()
            && session.target() == self.session.target()
            && session.context() == self.session.context()
    }

    fn finish_read(
        &mut self,
        session: &FilesSession,
        token: &CancellationToken,
        number: u32,
        result: Result<Scoped<Page>, RepositoryError>,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_reply(session, token) {
            return;
        }
        let Some(request) = self.request.take() else {
            return;
        };
        // A reply read before a confirmed rejection is never published: the
        // classified denial still settles the request, everything else retires it.
        if !self.can_publish_pages() {
            match result {
                Err(error) if error.denies_read() => self.fail_page(1, error, cx),
                _ => {
                    self.withdraw_rejected_pages(cx);
                }
            }
            cx.notify();
            return;
        }
        if !request.foreground {
            match result {
                Ok(scoped)
                    if &scoped.context == self.session.context()
                        && scoped.value.number == number
                        && scoped.value.reusable
                        && !scoped.value.files.is_empty() =>
                {
                    let changed = self.observe_page_bounds(number, &scoped.value.end, false);
                    self.prefetch
                        .observe(number as usize, scoped.value.end == PageEnd::More);
                    self.prefetch.insert(number as usize, scoped.value);
                    self.prefetch_next(cx);
                    // A warmed neighbor can reveal or retire destinations without
                    // any interaction, so the pager must repaint on its own.
                    if changed {
                        cx.notify();
                    }
                }
                Ok(scoped)
                    if &scoped.context == self.session.context()
                        && scoped.value.number == number
                        && scoped.value.files.is_empty() =>
                {
                    // A speculative read past the end is a fact about the range, and
                    // the narrowed pager must repaint without another interaction.
                    let narrowed = self.observe_page_bounds(number, &scoped.value.end, true);
                    self.prefetch
                        .observe(number as usize, scoped.value.end == PageEnd::More);
                    self.prefetch.stop();
                    if narrowed {
                        cx.notify();
                    }
                }
                Err(error) if error.denies_read() => {
                    self.fail_page(1, error, cx);
                    cx.notify();
                }
                _ => self.prefetch.stop(),
            }
            return;
        }
        let refresh_failed = request.refresh && result.is_err();
        self.apply_page(number, result, !request.refresh, cx);
        self.refresh_failed = refresh_failed;
        self.prefetch_next(cx);
    }

    // Existing layout tests supply a verified reply without running a request worker.
    #[cfg(test)]
    fn finish(
        &mut self,
        session: &FilesSession,
        token: &CancellationToken,
        number: u32,
        result: Result<Scoped<Page>, RepositoryError>,
        cx: &mut Context<Self>,
    ) {
        if self.accepts_reply(session, token) {
            self.apply_page(number, result, true, cx);
        }
    }

    fn apply_page(
        &mut self,
        number: u32,
        result: Result<Scoped<Page>, RepositoryError>,
        remember_previous: bool,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(scoped)
                if &scoped.context == self.session.context() && scoped.value.number == number =>
            {
                self.show_page(scoped.value, remember_previous, cx);
            }
            Ok(_) => {
                self.failure = Some((
                    number,
                    RepositoryError::InvalidResponse {
                        message: "unexpected pull request files page identity".into(),
                    },
                ));
                self.refresh_failed = false;
            }
            Err(error) => self.fail_page(number, error, cx),
        }
        cx.notify();
    }

    /// Reconcile the selectable page range with a reply. A terminal reply (or an
    /// empty page, which ends the list one page earlier) narrows the range for
    /// good, so a destination derived from an older `More` stops being offered.
    fn observe_page_bounds(&mut self, number: u32, end: &PageEnd, empty: bool) -> bool {
        let number = number.max(1);
        let before = (self.reachable_through, self.ended);
        match end {
            PageEnd::More if !empty => {
                let next = self
                    .ended
                    .map_or(number + 1, |ended| (number + 1).min(ended));
                self.reachable_through = self
                    .reachable_through
                    .max(next)
                    .min(self.ended.unwrap_or(u32::MAX))
                    .max(1);
            }
            _ if empty => {
                let last = number.saturating_sub(1).max(1);
                self.ended = Some(self.ended.map_or(last, |ended| ended.min(last)));
                self.reachable_through = self.reachable_through.min(last).max(1);
            }
            _ => {
                // A nonempty terminal reply proves the list runs through its own
                // page, so a range that an earlier denial reset does not hide the
                // intermediate pages; a tighter end still wins.
                self.ended = Some(self.ended.map_or(number, |ended| ended.min(number)));
                self.reachable_through = number.min(self.ended.unwrap_or(number)).max(1);
            }
        }
        before != (self.reachable_through, self.ended)
    }

    fn show_page(&mut self, page: Page, remember_previous: bool, cx: &mut Context<Self>) {
        // A retired page must never become visible, even when its reply was
        // already buffered when the credential rejection was confirmed.
        if self.withdraw_rejected_pages(cx) || !self.can_publish_pages() {
            return;
        }
        // A denied expansion may have completed before this page replaced its view.
        if self.settle_context_denial(cx) {
            return;
        }
        self.refresh_failed = false;
        // An explicit Refresh re-reads the list from the first page, so its accepted
        // reply replaces the previously confirmed bounds instead of being clamped
        // by them. The bounds stay untouched while the request runs or fails.
        if !remember_previous {
            self.ended = None;
            self.reachable_through = 1;
        }
        // A stale destination answers with an empty page: keep the current patch,
        // narrow the selectable range and stop prefetching into the void.
        if page.files.is_empty() && page.number > 1 && self.page.is_some() {
            let _ = self.observe_page_bounds(page.number, &page.end, true);
            self.prefetch.stop();
            cx.notify();
            return;
        }
        let _ = self.observe_page_bounds(page.number, &page.end, page.files.is_empty());
        self.prefetch
            .observe(page.number as usize, page.end == PageEnd::More);
        let previous = self.page.replace(page);
        self.reset_selection(cx);
        self.plan_prefetch_window(cx);
        if self.page.is_none() {
            return;
        }
        if let Some(previous) = previous.filter(|page| {
            remember_previous && page.reusable && self.prefetch.wants(page.number as usize)
        }) {
            self.prefetch.insert(previous.number as usize, previous);
        }
    }

    fn plan_prefetch_window(&mut self, cx: &mut Context<Self>) {
        let current = self.page.as_ref().map_or(0, |page| page.number as usize);
        self.prefetch
            .plan(current, self.ended.map(|end| end as usize));
        if self.request.as_ref().is_some_and(|request| {
            !request.foreground && !self.prefetch.wants(request.number as usize)
        }) {
            self.cancel_transition_read(cx);
        }
    }

    fn plan_prefetch(&mut self, cx: &mut Context<Self>) {
        self.plan_prefetch_window(cx);
        self.prefetch_next(cx);
    }

    fn prefetch_next(&mut self, cx: &mut Context<Self>) {
        let Some(active) = &self.page else {
            return;
        };
        if self.request.is_some()
            || self.failure.is_some()
            || !self.is_current()
            || !self.can_publish_pages()
        {
            return;
        }
        let current = active.number as usize;
        if let Some((_, number)) = self.prefetch.next(|pages, target| {
            let available = target < current
                || if target == current + 1 {
                    active.end == PageEnd::More
                } else {
                    pages
                        .get(target - 1)
                        .is_some_and(|page| page.end == PageEnd::More)
                };
            available.then(|| u32::try_from(target).ok()).flatten()
        }) {
            self.start_page_read(number, false, false, cx);
        }
    }

    fn fail_page(&mut self, number: u32, error: RepositoryError, cx: &mut Context<Self>) {
        if error.denies_read() {
            self.cancel_read();
            self.prefetch = PagePrefetch::default();
            self.page = None;
            self.reopen_page = 1;
            self.refresh_failed = false;
            self.reachable_through = 1;
            self.ended = None;
            self.reset_selection(cx);
        }
        self.failure = Some((number, error));
    }

    fn settle_page_denial(&mut self, cx: &mut Context<Self>) -> bool {
        let error = self.request.as_ref().and_then(|request| {
            let mut completed = request.completed.lock().unwrap();
            if completed
                .as_ref()
                .is_some_and(|result| result.as_ref().is_err_and(RepositoryError::denies_read))
            {
                return completed.take().and_then(Result::err);
            }
            None
        });
        self.apply_queued_denial(error, cx)
    }

    fn cancel_transition_read(&mut self, cx: &mut Context<Self>) -> bool {
        let error = self.request.take().and_then(|request| {
            let mut completed = request.completed.lock().unwrap();
            request.source.cancel();
            completed
                .take()
                .and_then(Result::err)
                .filter(RepositoryError::denies_read)
        });
        self.receiver = None;
        self.apply_queued_denial(error, cx)
    }

    fn apply_queued_denial(
        &mut self,
        error: Option<RepositoryError>,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(error) = error
            && self.is_current()
        {
            self.fail_page(1, error, cx);
            cx.notify();
            return true;
        }
        false
    }

    /// An expansion refusal refuses this list too. Settle it before the reply that
    /// carries it is dropped by a page or file transition.
    fn settle_context_denial(&mut self, cx: &mut Context<Self>) -> bool {
        let error = self.diff.context.settle();
        if let Some(error) = error
            && self.is_current()
        {
            let page = self.page.as_ref().map_or(1, |page| page.number);
            self.fail_page(page, error, cx);
            cx.notify();
            return true;
        }
        false
    }

    fn cancel_read(&mut self) {
        if let Some(request) = self.request.take() {
            request.source.cancel();
        }
        self.receiver = None;
    }

    fn cancel(&mut self) {
        self.cancel_read();
        self.prefetch.stop();
        self.diff.context.cancel();
        self.diff.cancel();
        scroll::cancel_region(&mut self.diff_bars, &self.diff_motion);
        scroll::cancel_region(&mut self.file_bars, &self.file_motion);
    }

    fn reset_selection(&mut self, cx: &mut Context<Self>) {
        self.select_file(0, cx);
        self.reset_navigator(cx);
    }

    fn select_file(&mut self, index: usize, cx: &mut Context<Self>) {
        // Choosing a file replaces the expansion view without a page transition.
        if self.settle_context_denial(cx) {
            return;
        }
        self.selected = index;
        self.reset_diff();
    }

    fn file(&self) -> Option<&File> {
        self.page.as_ref()?.files.get(self.selected)
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn load_test_files(&mut self, files: Vec<File>, cx: &mut Context<Self>) {
        self.active = true;
        self.page = Some(Page {
            number: 1,
            files,
            reusable: true,
            end: crate::github::pr_files::PageEnd::Complete,
        });
        self.reset_selection(cx);
        cx.notify();
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn select_all_for_test(&mut self) {
        self.select_all();
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn selected_text_for_test(&self) -> Option<String> {
        self.selected_text()
    }
}

impl Drop for FilesView {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Render for FilesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let text_sm = theme.text_size(TextSize::Sm);
        let text_xs = theme.text_size(TextSize::Xs);
        let toolbar_height = theme.control_height(ControlSize::Sm) + gpui::rems(0.5);
        let root = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(colors.surface)
            .text_color(colors.fg)
            .text_size(text_sm)
            .font_family(theme.font_family.clone());
        if !self.active {
            return root;
        }
        if !self.session.verify() {
            return root.child(
                div()
                    .p_4()
                    .text_size(text_sm)
                    .text_color(colors.fg_muted)
                    .child("Files are unavailable for the current account."),
            );
        }
        // A retired page must not paint between the rejection and the next read.
        if !self.can_publish_pages() && self.page.is_some() {
            return root;
        }
        let now = cx.background_executor().now();
        let now_ms = self.now_ms();
        let reduced = cx.reduce_motion() || cx.theme().reduced_motion;
        let navigation = self.navigator.sample(now_ms, reduced);
        if navigation.structural {
            // A collapse settled at zero height; its rows can leave the list without moving the
            // rows that follow, and the keyboard cursor stays on the folder it left from.
            self.navigator
                .rebuild_preserving_cursor(self.page.as_ref(), cx);
        }
        let files_moving = self.file_motion.tick(now, reduced);
        let diff_moving = self.diff_motion.tick(now, reduced);
        let wrapped_moving = self.diff.wrapped_motion.tick(now, reduced);
        if self.file_bars.dragging().is_some() && !cx.has_active_drag() {
            let motion = self.file_motion.clone();
            self.file_bars.settle(&motion, now_ms, reduced);
        }
        if self.diff_bars.dragging().is_some() && !cx.has_active_drag() {
            if self.diff.is_wrapped() {
                let motion = self.diff.wrapped_motion.clone();
                self.diff_bars.settle(&motion, now_ms, reduced);
            } else {
                let motion = self.diff_motion.clone();
                self.diff_bars.settle(&motion, now_ms, reduced);
            }
        }
        if self.navigator.sash_dragging && !cx.has_active_drag() {
            let hovered = self
                .navigator
                .sash_bounds
                .is_some_and(|band| band.contains(&window.mouse_position()));
            self.navigator.end_sash_drag(hovered, now_ms, reduced);
        }
        // Advance both scrollbar fades unconditionally so hidden panes, empty
        // filter states, or unavailable patches never strand `is_animating()`.
        let _ = self.file_bars.opacity(now_ms);
        let _ = self.diff_bars.opacity(now_ms);
        if files_moving
            || diff_moving
            || wrapped_moving
            || navigation.moving
            || navigation.structural
            || self.file_bars.is_animating()
            || self.diff_bars.is_animating()
        {
            window.request_animation_frame();
        }

        let mut left_group = div().flex().items_center().gap_2().min_w_0();
        let mut right_group = div().flex().items_center().flex_wrap().gap_2().min_w_0();
        let mut pager = None;

        if let Some(page) = &self.page {
            if !page.files.is_empty() {
                left_group = left_group.child(
                    div().debug_selector(|| "pr-toggle-navigator".into()).child(
                        Button::new(
                            "pr-toggle-navigator",
                            if self.navigator.shown {
                                "Hide files"
                            } else {
                                "Show files"
                            },
                        )
                        .icon(IconName::PanelLeft)
                        .size(ControlSize::Sm)
                        .variant(ButtonVariant::Ghost)
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.toggle_navigator(window, cx);
                        })),
                    ),
                );
            }

            // An older `More` on the visible page cannot reopen a destination a
            // newer reply already ruled out, and a displayed page beyond the
            // confirmed end stays addressable only as a visited page.
            let last = self
                .reachable_through
                .min(self.ended.unwrap_or(u32::MAX))
                .max(1);
            let beyond_end = (page.number > last).then_some(page.number as usize);
            let multi_page = last > 1 || beyond_end.is_some() || page.end == PageEnd::FileLimit;
            let mut page_selector = format!("Page {}", page.number);
            if !page.files.is_empty() {
                page_selector.push_str(&format!(
                    " · Files {}–{}",
                    page.offset() + 1,
                    page.offset() + page.files.len() as u32
                ));
            }

            if multi_page {
                let weak = cx.weak_entity();
                let current = page.number;
                pager = range_pager(
                    page.number as usize,
                    last as usize,
                    beyond_end.into_iter().collect(),
                    self.is_loading(),
                    // An explicit Refresh is indicated by the Shell control; a page
                    // navigation is indicated here, never both.
                    self.is_loading() && !self.is_refreshing(),
                    cx,
                    move |page, _, cx| {
                        // Activating the current number may only take focus; it must
                        // not cancel an in-flight context expansion.
                        if page as u32 == current {
                            return;
                        }
                        let _ = weak.update(cx, |view, cx| view.load(page as u32, cx));
                    },
                );
                let range_label = if page.files.is_empty() {
                    "0 files".into()
                } else {
                    format!(
                        "Files {}–{}",
                        page.offset() + 1,
                        page.offset() + page.files.len() as u32
                    )
                };
                if page.end == PageEnd::FileLimit {
                    right_group = right_group.child(
                        div()
                            .id("pr-files-limit-note")
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(text_xs)
                            .text_color(colors.warning)
                            .tooltip(Tooltip::text(format!(
                                "GitHub lists at most {FILE_LIMIT} changed files per pull request."
                            )))
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .size(IconSize::Xs)
                                    .color(colors.warning),
                            )
                            .child(format!("Limit: {FILE_LIMIT} files")),
                    );
                }
                right_group = right_group.child(
                    div()
                        .debug_selector(move || page_selector.clone())
                        .text_size(text_xs)
                        .text_color(colors.fg_muted)
                        .child(range_label),
                );
            } else if !page.files.is_empty() {
                let count_label = if page.files.len() == 1 {
                    "1 file on this page".to_string()
                } else {
                    format!("{} files", page.files.len())
                };
                right_group = right_group.child(
                    div()
                        .debug_selector(move || page_selector.clone())
                        .text_size(text_xs)
                        .text_color(colors.fg_muted)
                        .child(count_label),
                );
            } else {
                right_group = right_group.child(
                    div()
                        .debug_selector(move || page_selector.clone())
                        .text_size(text_xs)
                        .text_color(colors.fg_subtle)
                        .child("0 files"),
                );
            }
        }
        // Single-page panes keep local feedback for their own reads, but an
        // explicit Refresh is reported once, by the Shell control.
        if self.is_loading() && !self.is_refreshing() && pager.is_none() {
            left_group = left_group.child(Spinner::new("pr-files-loading"));
        }

        let toolbar = div()
            .debug_selector(|| "pr-files-toolbar".into())
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap_2()
            .min_h(toolbar_height)
            .px_3()
            .py_1()
            .flex_shrink_0()
            .bg(colors.surface)
            .border_b_1()
            .border_color(colors.border)
            .child(left_group)
            .children(pager.map(|pager| div().flex_1().min_w(px(60.0)).child(pager)))
            .child(right_group);

        let failure_banner = self.failure.as_ref().map(|(_, error)| {
            div()
                .debug_selector(|| "pr-files-failure-banner".into())
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap_2()
                .px_3()
                .py_1p5()
                .flex_shrink_0()
                .bg(colors.danger_subtle)
                .border_b_1()
                .border_color(colors.border)
                .text_size(text_xs)
                .text_color(colors.fg)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .size(IconSize::Xs)
                                .color(colors.danger),
                        )
                        .child(error_message(error)),
                )
                .child(
                    div().debug_selector(|| "pr-files-retry".into()).child(
                        Button::new("pr-files-retry", "Retry")
                            .size(ControlSize::Sm)
                            .variant(ButtonVariant::Outline)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.retry_failed(cx);
                            })),
                    ),
                )
        });

        let root = root.child(toolbar).children(failure_banner);
        let Some(page) = &self.page else {
            return root;
        };
        if page.files.is_empty() {
            return root.child(
                div()
                    .debug_selector(|| "pr-files-empty".into())
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_6()
                    .text_size(text_sm)
                    .text_color(colors.fg_muted)
                    .child(if page.number == 1 && page.end == PageEnd::Complete {
                        "No changed files."
                    } else {
                        "No changed files on this page."
                    }),
            );
        }
        let width = self.body_width.min(window.viewport_size().width);
        let maximum = width * 0.42;
        let stacked = width < px(560.);
        let navigator_width = if stacked {
            width
        } else {
            self.navigator.width.min(maximum)
        };
        let openness = self.navigator.pane_openness();
        let pane_visible = self.navigator.shown || openness > 0.0;
        let stacked_height = if stacked && pane_visible {
            Some(self.navigator.stacked_height(page))
        } else {
            None
        };
        let mut body = div()
            .w_full()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .relative()
            .overflow_hidden()
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|view, event: &gpui::MouseUpEvent, _, cx| {
                    let now = view.now_ms();
                    let reduced = cx.reduce_motion() || cx.theme().reduced_motion;
                    let hovered = view
                        .navigator
                        .sash_bounds
                        .is_some_and(|band| band.contains(&event.position));
                    view.navigator.end_sash_drag(hovered, now, reduced);
                    cx.notify();
                }),
            )
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|view, _, _, cx| {
                    let now = view.now_ms();
                    let reduced = cx.reduce_motion() || cx.theme().reduced_motion;
                    view.navigator.end_sash_drag(false, now, reduced);
                    cx.notify();
                }),
            )
            .when(stacked, |el| el.flex_col());
        if pane_visible {
            let navigator = self.navigator(navigator_width, window, cx);
            if stacked {
                let content_height = stacked_height.unwrap_or_default();
                let frame_height = px(f32::from(content_height) * openness);
                let pane = div()
                    .debug_selector(|| "pr-files-navigator".into())
                    .w_full()
                    .h(frame_height)
                    .max_h(gpui::relative(0.38))
                    .flex_none()
                    .overflow_hidden()
                    .bg(colors.surface)
                    .border_b_1()
                    .border_color(colors.border)
                    // The inner navigator fills the capped frame so its list scrolls within the
                    // visible pane instead of an oversized viewport clipped below it.
                    .child(navigator.w(navigator_width).h_full());
                body = body.child(pane);
            } else {
                let frame_width = px(f32::from(navigator_width) * openness);
                let pane = div()
                    .debug_selector(|| "pr-files-navigator".into())
                    .h_full()
                    .w(frame_width)
                    .flex_none()
                    .overflow_hidden()
                    .bg(colors.surface)
                    .border_r_1()
                    .border_color(colors.border)
                    .child(navigator.w(navigator_width).h_full());
                body = body.child(pane);
            }
        }
        body = body.child(self.render_diff(window, cx));
        if self.navigator.shown && !stacked {
            let frame_width = px(f32::from(navigator_width) * openness);
            body = body.child(self.sash(frame_width, cx));
        }
        let entity = cx.entity().downgrade();
        root.child(body)
            .on_children_prepainted(move |bounds, window, cx| {
                if let Some(body) = bounds.last() {
                    let changed = entity
                        .update(cx, |view, _| {
                            if view.body_width == body.size.width {
                                return false;
                            }
                            view.body_width = body.size.width;
                            true
                        })
                        .unwrap_or(false);
                    if changed {
                        window.request_animation_frame();
                    }
                }
            })
    }
}

fn scroll_region<T: ScrollTarget + Clone + 'static>(
    list: impl IntoElement,
    motion: &Motion<T>,
    name: &'static str,
    axes: WheelAxes,
    opacity: f32,
    is_file_tree: bool,
    cx: &Context<FilesView>,
) -> gpui::Div {
    use gpui::Axis::{Horizontal, Vertical};
    let horizontal = matches!(axes, WheelAxes::Both);
    let metrics = |target: &Motion<T>| {
        (
            target.viewport_bounds(),
            target.max_offset(),
            target.offset(),
        )
    };
    let before = metrics(motion);
    let after_layout = motion.clone();
    let entity = cx.entity().downgrade();
    let drag_motion = motion.clone();
    let on_drag: OnDragging = Rc::new(move |axis, dragging, _, cx| {
        let _ = entity.update(cx, |view, cx| {
            let now_ms = view.now_ms();
            let reduced = cx.reduce_motion() || cx.theme().reduced_motion;
            let bars = if is_file_tree {
                &mut view.file_bars
            } else {
                &mut view.diff_bars
            };
            if bars.drag(&drag_motion, axis, dragging, now_ms, reduced) {
                cx.notify();
            }
        });
    });
    let placement = if is_file_tree {
        Placement::overlay(2.5, 8.0)
    } else {
        Placement::overlay(1.5, 8.0)
    };
    let bar = |axis, id, placement| {
        Bar {
            target: motion,
            id: BarId {
                owner: cx.entity_id(),
                name: id,
                axis,
            },
            placement,
            style: Style::DEFAULT,
            opacity,
            on_drag: on_drag.clone(),
        }
        .render(cx)
    };
    let entity = cx.entity().downgrade();
    let hover_entity = cx.entity().downgrade();
    let clock = cx.background_executor().clone();
    div()
        .size_full()
        .min_h_0()
        .child(
            div()
                .id(gpui::SharedString::from(format!("{name}-viewport")))
                .size_full()
                .min_h_0()
                .debug_selector(move || format!("{name}-viewport"))
                .relative()
                .overflow_hidden()
                .on_hover(move |hovered, _, cx| {
                    let _ = hover_entity.update(cx, |view, cx| {
                        let now_ms = view.now_ms();
                        let reduced = cx.reduce_motion() || cx.theme().reduced_motion;
                        let bars = if is_file_tree {
                            &mut view.file_bars
                        } else {
                            &mut view.diff_bars
                        };
                        if bars.hover(*hovered, now_ms, reduced) {
                            cx.notify();
                        }
                    });
                })
                .child(list)
                .child(scroll::wheel_overlay_with(
                    name,
                    axes,
                    motion.clone(),
                    move || clock.now(),
                ))
                .child(bar(
                    Vertical,
                    name,
                    if horizontal {
                        placement.clear_of(&placement, 0.0)
                    } else {
                        placement
                    },
                ))
                .when(horizontal, |el| {
                    el.child(bar(Horizontal, "pr-diff-horizontal", placement))
                }),
        )
        .on_children_prepainted(move |_, _, cx| {
            if before != metrics(&after_layout) {
                let _ = entity.update(cx, |_, cx| cx.notify());
            }
        })
}

fn worker_closed() -> RepositoryError {
    GitHubError::Network {
        message: "files request worker unavailable".into(),
    }
    .into()
}

fn status(status: &Status) -> &'static str {
    match status {
        Status::Added => "Added",
        Status::Removed => "Deleted",
        Status::Renamed => "Renamed",
        Status::Modified => "Modified",
        Status::Copied => "Copied",
        Status::Unchanged => "Unchanged",
        Status::Changed | Status::Other => "Changed",
    }
}

fn error_message(error: &RepositoryError) -> &'static str {
    match error {
        RepositoryError::GitHub(GitHubError::Unauthorized) => {
            "Authentication expired. Replace the account token and retry."
        }
        RepositoryError::GitHub(GitHubError::Forbidden | GitHubError::NotFound) => {
            "This pull request could not be accessed."
        }
        RepositoryError::GitHub(GitHubError::RateLimited { .. }) => {
            "GitHub rate limit reached. Wait before retrying."
        }
        RepositoryError::GitHub(GitHubError::SsoRequired { .. })
        | RepositoryError::SsoPartial { .. } => {
            "Organization authorization is required to read these files."
        }
        RepositoryError::GitHub(GitHubError::ResponseTooLarge { .. }) => {
            "This page of changed files is too large to load."
        }
        _ => "Could not load this page of changed files.",
    }
}

fn visible_text(text: &str) -> String {
    let mut display = String::with_capacity(text.len());
    for character in text.chars() {
        append_visible_char(&mut display, character);
    }
    display
}

fn append_visible_char(display: &mut String, character: char) {
    match character {
        '\t' => display.push_str("    "),
        '\u{061c}'
        | '\u{200e}'
        | '\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}' => display.extend(character.escape_unicode()),
        character if character.is_control() => display.extend(character.escape_default()),
        character => display.push(character),
    }
}
