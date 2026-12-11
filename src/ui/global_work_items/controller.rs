//! Request lifecycle shared by native preview, product view and deterministic tests.
use crate::data::work_items::WorkItemSession;
use crate::domain::work_item::*;
use crate::github::work_items::WorkItemLimits;
use crate::network::cancel::{CancellationToken, CancellationTokenSource};
use crate::ui::work_list_pager::PageHistory;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestMode {
    Replace,
    Append,
}
#[derive(Clone)]
pub struct Request {
    pub generation: u64,
    /// Confirmed range when this read started; a reused ready page carries its own.
    pub range_revision: u64,
    pub query: WorkItemQuery,
    pub cursor: Option<WorkItemCursor>,
    pub mode: RequestMode,
    pub session: WorkItemSession,
    pub cancel: CancellationToken,
    completed_no_store: Arc<AtomicBool>,
    source: CancellationTokenSource,
}
impl Request {
    pub fn page(&self) -> usize {
        self.cursor.as_ref().map_or(1, WorkItemCursor::page) as usize
    }

    pub fn abort(&self) {
        self.source.cancel();
    }

    pub fn complete_no_store(&self) -> bool {
        self.completed_no_store.load(Ordering::Acquire)
    }

    pub async fn execute(&self, limits: &WorkItemLimits) -> Result<WorkItemPage, WorkItemError> {
        let result = self
            .session
            .page(
                &self.query,
                self.cursor.as_ref(),
                limits,
                self.cancel.clone(),
            )
            .await
            .map(|scoped| scoped.value);
        if result.as_ref().is_ok_and(|page| !page.reusable) {
            self.completed_no_store.store(true, Ordering::Release);
        }
        result
    }
}
pub struct Controller {
    pub query: WorkItemQuery,
    pub rows: Vec<WorkItem>,
    pub(crate) history: PageHistory,
    pub next: Option<WorkItemCursor>,
    pub(crate) last: Option<WorkItemCursor>,
    continuations: std::collections::HashMap<usize, WorkItemCursor>,
    eligible_continuations: std::collections::HashSet<usize>,
    transient_cursors: std::collections::HashMap<usize, WorkItemCursor>,
    failed_cursor: Option<WorkItemCursor>,
    pub partial: Vec<PartialReason>,
    pub error: Option<WorkItemError>,
    pub failed_mode: Option<RequestMode>,
    pub loaded: bool,
    pub total_count: Option<u64>,
    pub busy: Option<RequestMode>,
    session: WorkItemSession,
    generation: u64,
    /// Advances whenever a current reply contributes confirmed range evidence. A reply read under
    /// an older revision may still supply rows, but never pagination.
    range_revision: u64,
    flight: Option<Request>,
}
impl Controller {
    pub fn new(session: WorkItemSession, kind: WorkItemKind) -> Self {
        Self {
            query: session.query(kind, Relation::Assigned, StateFilter::Open),
            rows: Vec::new(),
            history: PageHistory::default(),
            next: None,
            last: None,
            continuations: Default::default(),
            eligible_continuations: Default::default(),
            transient_cursors: Default::default(),
            failed_cursor: None,
            partial: Vec::new(),
            error: None,
            failed_mode: None,
            loaded: false,
            total_count: None,
            busy: None,
            session,
            generation: 0,
            range_revision: 0,
            flight: None,
        }
    }
    pub fn context(&self) -> &crate::data::RepositoryReadContext {
        self.session.context()
    }
    pub fn current(&self) -> bool {
        self.session.verify()
    }

    /// Rows stay publishable only while the credential generation captured by this session is
    /// still authorized. A 401 observed by this list or any other reader retires them.
    pub fn can_publish(&self) -> bool {
        self.session.can_publish()
    }

    /// Revision of the confirmed range. A ready page stores the one it was read under.
    pub fn range_revision(&self) -> u64 {
        self.range_revision
    }

    pub fn rebind(&mut self, session: WorkItemSession) {
        self.cancel();
        let kind = self.query.kind;
        let generation = self.generation;
        *self = Self::new(session, kind);
        self.generation = generation;
    }
    pub fn filter(
        &mut self,
        kind: WorkItemKind,
        relation: Relation,
        state: StateFilter,
    ) -> Option<Request> {
        let query = self.session.query(kind, relation, state);
        if self.query == query {
            return None;
        }
        self.cancel();
        self.query = query;
        self.rows.clear();
        self.clear_pages();
        self.partial.clear();
        self.error = None;
        self.failed_mode = None;
        self.loaded = false;
        self.total_count = None;
        self.begin(RequestMode::Replace)
    }
    pub fn clear_pages(&mut self) {
        self.history = PageHistory::default();
        self.next = None;
        self.last = None;
        self.continuations.clear();
        self.eligible_continuations.clear();
        self.transient_cursors.clear();
        self.failed_cursor = None;
    }

    /// Recheck stored links against a fresh first page, keeping them for a later reread.
    fn update_continuation_eligibility(&mut self, first: &WorkItemPage) {
        if first
            .partial
            .iter()
            .any(|reason| *reason != PartialReason::ResultLimit)
        {
            // Partial evidence cannot change the confirmed range. Retain links that still point
            // into that range, including the Next used to reopen a visited page.
            self.eligible_continuations.retain(|page| {
                self.history.contains(*page)
                    && self
                        .continuations
                        .get(page)
                        .is_some_and(|next| self.history.allows(next.page() as usize))
            });
            return;
        }
        self.eligible_continuations.clear();
        self.history.set_page_limit(None);
        if let Some(last) = &first.last {
            self.eligible_continuations
                .extend(self.continuations.iter().filter_map(|(&page, next)| {
                    (page > 1 && self.history.contains(page) && next.page() <= last.page())
                        .then_some(page)
                }));
        } else if let Some(first_next) = &first.next {
            let max_page = first.total_count.div_ceil(u64::from(first_next.per_page));
            self.history.set_page_limit(usize::try_from(max_page).ok());
            let mut cursor = Some(first_next);
            while let Some(next) = cursor {
                let page = next.page() as usize;
                if !self.history.contains(page) {
                    break;
                }
                cursor = self.continuations.get(&page).filter(|candidate| {
                    candidate.per_page == first_next.per_page
                        && u64::from(candidate.page()) <= max_page
                });
                if cursor.is_none() || !self.eligible_continuations.insert(page) {
                    break;
                }
            }
        } else {
            self.history.set_page_limit(Some(1));
        }
    }

    pub fn select_known(&mut self, page: usize) -> bool {
        if !self.history.select(page) {
            return false;
        }
        self.expire_transient();
        self.next = self
            .continuations
            .get(&page)
            .filter(|next| {
                self.eligible_continuations.contains(&page)
                    && self.history.allows(next.page() as usize)
            })
            .cloned();
        true
    }

    pub fn expire_transient(&mut self) -> bool {
        self.history.expire_transient(&mut self.rows)
    }

    pub fn begin_page(&mut self, page: usize) -> Option<Request> {
        if page == 1 && self.history.is_expired(page) {
            return self.begin_read(RequestMode::Append, None);
        }
        let cursor = self.page_cursor(page)?;
        self.begin_read(RequestMode::Append, Some(cursor))
    }

    pub fn prefetch_end(&self) -> Option<usize> {
        self.last
            .as_ref()
            .map(|cursor| cursor.page() as usize)
            .or(self.history.page_limit())
    }

    pub fn page_cursor(&self, page: usize) -> Option<WorkItemCursor> {
        if self.history.contains(page) || !self.history.allows(page) {
            return None;
        }
        if let Some(cursor) = self.transient_cursors.get(&page) {
            return Some(cursor.clone());
        }
        let number = u32::try_from(page).ok()?;
        self.next
            .as_ref()
            .filter(|cursor| cursor.page() == number)
            .cloned()
            .or_else(|| {
                self.last
                    .as_ref()
                    .filter(|last| (2..=last.page()).contains(&number))
                    .map(|last| last.for_page(number))
            })
    }

    pub fn begin_cursor(&mut self, cursor: WorkItemCursor) -> Option<Request> {
        self.begin_read(RequestMode::Append, Some(cursor))
    }

    pub fn prefetch(&self, cursor: WorkItemCursor) -> Option<Request> {
        self.session
            .reserve_prefetch()
            .then(|| self.read_request(RequestMode::Append, Some(cursor)))
    }

    /// Refresh can supersede a page request. Retry reuses the exact failed cursor.
    pub fn begin(&mut self, mode: RequestMode) -> Option<Request> {
        let cursor = match mode {
            RequestMode::Replace => None,
            RequestMode::Append if self.failed_mode == Some(mode) => self.failed_cursor.clone(),
            RequestMode::Append => Some(self.next.clone()?),
        };
        self.begin_read(mode, cursor)
    }

    fn begin_read(&mut self, mode: RequestMode, cursor: Option<WorkItemCursor>) -> Option<Request> {
        if !self.current()
            || self.busy == Some(mode)
            || (mode == RequestMode::Append && self.busy.is_some())
        {
            return None;
        }
        self.cancel();
        let request = self.read_request(mode, cursor);
        self.busy = Some(mode);
        self.error = None;
        self.failed_mode = None;
        self.failed_cursor = None;
        self.flight = Some(request.clone());
        Some(request)
    }

    fn read_request(&self, mode: RequestMode, cursor: Option<WorkItemCursor>) -> Request {
        let (cancel, source) = CancellationToken::new();
        Request {
            generation: self.generation,
            range_revision: self.range_revision,
            query: self.query.clone(),
            cursor,
            mode,
            session: self.session.clone(),
            cancel,
            completed_no_store: Arc::new(AtomicBool::new(false)),
            source,
        }
    }
    pub fn cancel_request(&mut self, request: &Request) {
        if self
            .flight
            .as_ref()
            .is_some_and(|flight| flight.generation == request.generation)
        {
            self.cancel();
        }
    }

    pub fn cancel(&mut self) {
        if let Some(request) = self.flight.take() {
            request.source.cancel();
        }
        self.generation = self
            .generation
            .checked_add(1)
            .expect("request generation overflow");
        self.busy = None;
    }
    pub fn finish(
        &mut self,
        request: &Request,
        result: Result<WorkItemPage, WorkItemError>,
    ) -> bool {
        if !request.session.verify()
            || !self.current()
            || request.cancel.is_cancelled()
            || request.session.context() != self.session.context()
            || request.generation != self.generation
            || request.query != self.query
            || self.flight.as_ref().is_none_or(|flight| {
                flight.generation != request.generation
                    || flight.cursor != request.cursor
                    || flight.mode != request.mode
            })
        {
            return false;
        }
        self.flight = None;
        self.busy = None;
        let previous_limit = self.history.page_limit();
        let publishable = self.can_publish();
        match result {
            Err(error) => {
                if !publishable {
                    // The credential was rejected while this reply was in flight.
                    self.withdraw();
                }
                self.failed_mode = Some(request.mode);
                self.failed_cursor = request.cursor.clone();
                self.error = Some(error);
            }
            Ok(page) => {
                if !publishable {
                    // Never publish rows read under a credential that has since been rejected.
                    self.withdraw();
                    self.failed_mode = Some(request.mode);
                    self.failed_cursor = request.cursor.clone();
                    self.error = Some(crate::domain::error::GitHubError::Unauthorized.into());
                    return true;
                }
                let expected = request.cursor.as_ref().map_or(1, WorkItemCursor::page);
                if page.query != request.query || page.page != expected {
                    self.failed_mode = Some(request.mode);
                    self.failed_cursor = request.cursor.clone();
                    self.error = Some(WorkItemError::InvalidResponse {
                        message: "page identity differs from request".into(),
                    });
                    return true;
                }
                if request.mode == RequestMode::Replace {
                    self.rows.clear();
                    self.clear_pages();
                    self.partial.clear();
                }
                let has_rows = !page.items.is_empty();
                // Only a reply with complete pagination evidence may change the confirmed range,
                // and only while it belongs to the range the list currently has. A warmed page read
                // under an older revision keeps contributing rows but never pagination.
                let range_current = request.range_revision == self.range_revision;
                let complete_reply = page
                    .partial
                    .iter()
                    .all(|reason| *reason == PartialReason::ResultLimit);
                let definitive = range_current && complete_reply;
                let number = page.page as usize;
                let rereading_first = range_current && number == 1 && self.history.is_expired(1);
                self.expire_transient();
                if rereading_first {
                    // Replace addresses and bounds while keeping the visited rows.
                    self.last = None;
                    self.partial.clear();
                    self.update_continuation_eligibility(&page);
                    // An active-only page keeps only the address this reread still permits. Pages
                    // outside the confirmed range stop appearing in the pager, while their retained
                    // rows keep their ranges so a later complete reread can recover them.
                    let history = &self.history;
                    let transient_cursors = &mut self.transient_cursors;
                    transient_cursors.retain(|page, _| history.allows(*page));
                }
                if page.reusable {
                    self.transient_cursors.remove(&number);
                    let mut seen: std::collections::HashSet<_> =
                        self.rows.iter().map(|row| row.id).collect();
                    self.rows
                        .extend(page.items.into_iter().filter(|item| seen.insert(item.id)));
                    self.history.insert(number, self.rows.len());
                } else {
                    if let Some(cursor) = &request.cursor {
                        self.transient_cursors.insert(number, cursor.clone());
                    }
                    self.rows.extend(page.items);
                    self.history.insert_transient(number, self.rows.len());
                }
                for reason in page.partial {
                    if !self.partial.contains(&reason) {
                        self.partial.push(reason);
                    }
                }
                if let Some(next) = &page.next {
                    self.continuations.insert(number, next.clone());
                    self.eligible_continuations.insert(number);
                } else {
                    self.eligible_continuations.remove(&number);
                }
                if !range_current {
                    // Rows and the links this page validated stay usable, but a reply read before
                    // the confirmed range changed never moves the limit, Last, the count or the
                    // warnings, so it cannot reinstate an older range.
                    self.next = page
                        .next
                        .filter(|next| self.history.allows(next.page() as usize));
                    self.loaded = true;
                    self.error = None;
                    self.failed_mode = None;
                    return true;
                }
                let had_last = self.last.is_some();
                let previous_last_page = self.last.as_ref().map(WorkItemCursor::page);
                let next_only = page.last.is_none() && page.next.is_some();
                if !complete_reply {
                    // This reply carries no usable end evidence. Keep the Last confirmed by an
                    // earlier complete reply so its direct pages stay reachable.
                } else if let Some(last) = page.last {
                    self.last = Some(last);
                } else if page.next.is_some() {
                    // A complete Next-only reply supersedes an older Last: the stale cursor is
                    // replaced by the range this reply's own result count supports.
                    self.last = self.last.take().filter(|_| !definitive);
                } else {
                    self.last = self
                        .last
                        .take()
                        .filter(|_| has_rows)
                        .map(|last| last.for_page(page.page));
                }
                if definitive && next_only {
                    let pages = page
                        .next
                        .as_ref()
                        .map(|next| page.total_count.div_ceil(u64::from(next.per_page)));
                    self.history
                        .set_page_limit(pages.and_then(|pages| usize::try_from(pages).ok()));
                } else if definitive && page.next.is_none() {
                    // A terminal reply confirms the list ends here; an earlier Next-only bound
                    // must not keep offering retained pages beyond it.
                    self.history.set_page_limit(Some(number));
                } else if definitive
                    && (had_last
                        || self.last.is_some()
                        || page
                            .next
                            .as_ref()
                            .is_some_and(|next| !self.history.allows(next.page() as usize)))
                {
                    self.history
                        .set_page_limit(self.last.as_ref().map(|last| last.page() as usize));
                }
                self.next = page.next;
                self.total_count = Some(page.total_count);
                self.loaded = true;
                self.error = None;
                self.failed_mode = None;
                // Only a complete reply that actually changed the confirmed range advances the
                // revision, so pages warmed under the same range stay usable.
                if definitive
                    && (self.history.page_limit() != previous_limit
                        || self.last.as_ref().map(WorkItemCursor::page) != previous_last_page)
                {
                    self.range_revision = self
                        .range_revision
                        .checked_add(1)
                        .expect("range revision overflow");
                }
            }
        }
        true
    }
    /// Discard every row and pagination address read under a credential that has been rejected.
    pub fn withdraw(&mut self) -> bool {
        let had_content =
            self.loaded || !self.rows.is_empty() || self.next.is_some() || self.last.is_some();
        self.rows.clear();
        self.clear_pages();
        self.partial.clear();
        self.next = None;
        self.loaded = false;
        self.total_count = None;
        had_content
    }
    pub fn is_empty(&self) -> bool {
        self.current()
            && self.loaded
            && self.history.current() == 1
            && self.rows.is_empty()
            && self.partial.is_empty()
            && self.next.is_none()
            && self.error.is_none()
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.cancel();
    }
}
