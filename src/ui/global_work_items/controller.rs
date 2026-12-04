//! Request lifecycle shared by native preview, product view and deterministic tests.
use crate::data::work_items::WorkItemSession;
use crate::domain::work_item::*;
use crate::github::work_items::WorkItemLimits;
use crate::network::cancel::{CancellationToken, CancellationTokenSource};
use crate::ui::work_list_pager::PageHistory;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestMode {
    Replace,
    Append,
}
#[derive(Clone)]
pub struct Request {
    pub generation: u64,
    pub query: WorkItemQuery,
    pub cursor: Option<WorkItemCursor>,
    pub mode: RequestMode,
    pub session: WorkItemSession,
    pub cancel: CancellationToken,
    source: CancellationTokenSource,
}
impl Request {
    pub async fn execute(&self, limits: &WorkItemLimits) -> Result<WorkItemPage, WorkItemError> {
        self.session
            .page(
                &self.query,
                self.cursor.as_ref(),
                limits,
                self.cancel.clone(),
            )
            .await
            .map(|scoped| scoped.value)
    }
}
pub struct Controller {
    pub query: WorkItemQuery,
    pub rows: Vec<WorkItem>,
    pub(crate) history: PageHistory,
    pub next: Option<WorkItemCursor>,
    pub(crate) last: Option<WorkItemCursor>,
    continuations: std::collections::HashMap<usize, WorkItemCursor>,
    failed_cursor: Option<WorkItemCursor>,
    pub partial: Vec<PartialReason>,
    pub error: Option<WorkItemError>,
    pub failed_mode: Option<RequestMode>,
    pub loaded: bool,
    pub total_count: Option<u64>,
    pub busy: Option<RequestMode>,
    session: WorkItemSession,
    generation: u64,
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
            failed_cursor: None,
            partial: Vec::new(),
            error: None,
            failed_mode: None,
            loaded: false,
            total_count: None,
            busy: None,
            session,
            generation: 0,
            flight: None,
        }
    }
    pub fn context(&self) -> &crate::data::RepositoryReadContext {
        self.session.context()
    }
    pub fn current(&self) -> bool {
        self.session.verify()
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
        self.failed_cursor = None;
    }

    pub fn select_known(&mut self, page: usize) -> bool {
        if !self.history.select(page) {
            return false;
        }
        self.next = self.continuations.get(&page).cloned();
        true
    }

    pub fn begin_page(&mut self, page: usize) -> Option<Request> {
        if self.history.contains(page) {
            return None;
        }
        let number = u32::try_from(page).ok()?;
        let cursor = self
            .next
            .as_ref()
            .filter(|cursor| cursor.page() == number)
            .cloned()
            .or_else(|| {
                self.last
                    .as_ref()
                    .filter(|last| (2..=last.page()).contains(&number))
                    .map(|last| last.for_page(number))
            })?;
        self.begin_read(RequestMode::Append, Some(cursor))
    }

    /// Refresh can supersede a page request. Retry reuses the exact failed cursor.
    pub fn begin(&mut self, mode: RequestMode) -> Option<Request> {
        let cursor = match mode {
            RequestMode::Replace => None,
            RequestMode::Append => Some(self.failed_cursor.clone().or_else(|| self.next.clone())?),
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
        let (cancel, source) = CancellationToken::new();
        let request = Request {
            generation: self.generation,
            query: self.query.clone(),
            cursor,
            mode,
            session: self.session.clone(),
            cancel,
            source,
        };
        self.busy = Some(mode);
        self.error = None;
        self.failed_mode = None;
        self.failed_cursor = None;
        self.flight = Some(request.clone());
        Some(request)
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
        match result {
            Err(error) => {
                self.failed_mode = Some(request.mode);
                self.failed_cursor = request.cursor.clone();
                self.error = Some(error);
            }
            Ok(page) => {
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
                let mut seen: std::collections::HashSet<_> =
                    self.rows.iter().map(|row| row.id).collect();
                self.rows
                    .extend(page.items.into_iter().filter(|item| seen.insert(item.id)));
                for reason in page.partial {
                    if !self.partial.contains(&reason) {
                        self.partial.push(reason);
                    }
                }
                let number = page.page as usize;
                self.history.insert(number, self.rows.len());
                if let Some(next) = &page.next {
                    self.continuations.insert(number, next.clone());
                }
                if self
                    .partial
                    .iter()
                    .any(|reason| *reason != PartialReason::ResultLimit)
                {
                    self.last = None;
                } else if let Some(last) = page.last {
                    self.last = Some(last);
                } else if page.next.is_none() {
                    self.last = self
                        .last
                        .take()
                        .filter(|_| has_rows)
                        .map(|last| last.for_page(page.page));
                }
                self.next = page.next;
                self.total_count = Some(page.total_count);
                self.loaded = true;
                self.error = None;
                self.failed_mode = None;
            }
        }
        true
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
