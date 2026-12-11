//! Account-bound state machine for a single Issue and its paginated plain comments.
//!
//! Issue detail and comments own independent generations and error slots so a comment page
//! failure never erases the issue body, and a background refresh keeps the currently displayed
//! body and comments visible until the new response settles.

use std::sync::mpsc::{self, Receiver, TryRecvError};

use crate::data::issue_detail::{
    CachedReading, IssueDetailSession, LiveComments, LiveIssue, ReadingScope, Refresh,
};
use crate::data::{RepositoryReadContext, Scoped};
use crate::domain::error::GitHubError;
use crate::domain::issue_detail::{
    IssueCommentsCursor, IssueCommentsPage, IssueDetail, IssueDetailError, IssueLocator,
    IssueStatusCapabilities, IssueStatusMetadata, IssueStatusUpdate, PlanningStatus, TimelineEntry,
    extend_timeline,
};
use crate::github::issue_detail::{
    IssueDetailLimits,
    commit_authors::{CommitAuthors, CommitIdentity},
};
use crate::network::cancel::{CancellationToken, CancellationTokenSource};
use crate::network::executor::BackgroundExecutorHandle;
use crate::storage::cache::CacheAuthorization;

/// Provenance of the currently displayed issue snapshot.
#[derive(Clone, Debug)]
pub enum IssueOrigin {
    Network,
    Cached {
        verified_at_ms: i64,
        revalidation_failed: bool,
        authorization: CacheAuthorization,
    },
}

impl IssueOrigin {
    pub fn is_authorized(&self) -> bool {
        match self {
            Self::Network => true,
            Self::Cached { authorization, .. } => authorization.is_current(),
        }
    }

    pub fn revalidation_failed(&self) -> bool {
        matches!(
            self,
            Self::Cached {
                revalidation_failed: true,
                ..
            }
        )
    }

    pub fn verified_at_ms(&self) -> Option<i64> {
        match self {
            Self::Network => None,
            Self::Cached { verified_at_ms, .. } => Some(*verified_at_ms),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentsRequestMode {
    Replace,
    Append,
}

#[derive(Clone)]
pub struct IssueRequest {
    pub generation: u64,
    pub reading_generation: u64,
    pub write_generation: u64,
    pub locator: IssueLocator,
    pub session: IssueDetailSession,
    pub cancel: CancellationToken,
}

impl IssueRequest {
    pub async fn execute_online(&self, limits: &IssueDetailLimits) -> Refresh<LiveIssue> {
        let mut refresh = self
            .session
            .refresh_issue(&self.locator, limits, self.cancel.clone())
            .await;
        if refresh.retired {
            refresh.retired_generation = Some(self.reading_generation);
        }
        refresh
    }

    pub async fn execute_cache(&self, limits: &IssueDetailLimits) -> Option<CachedReading> {
        self.session
            .cached(&self.locator, limits, &self.cancel)
            .await
    }
}

#[derive(Clone)]
pub struct StatusMetadataRequest {
    pub generation: u64,
    pub write_generation: u64,
    pub locator: IssueLocator,
    pub session: IssueDetailSession,
    pub cancel: CancellationToken,
}

impl StatusMetadataRequest {
    pub async fn execute(&self) -> Result<IssueStatusMetadata, IssueDetailError> {
        self.session
            .fetch_status_metadata(&self.locator, self.cancel.clone())
            .await
    }
}

#[derive(Clone)]
pub struct StatusMutationRequest {
    pub write_generation: u64,
    pub locator: IssueLocator,
    repository_id: Option<u64>,
    scope: Option<ReadingScope>,
    issue_node_id: String,
    status_id: String,
    duplicate_target: Option<IssueLocator>,
    pub session: IssueDetailSession,
    pub cancel: CancellationToken,
}

impl StatusMutationRequest {
    pub async fn execute(&self) -> Result<IssueStatusUpdate, IssueDetailError> {
        self.session
            .set_status(
                &self.locator,
                self.repository_id,
                self.scope.as_ref(),
                &self.issue_node_id,
                &self.status_id,
                self.duplicate_target.as_ref(),
                self.cancel.clone(),
            )
            .await
    }
}

#[derive(Clone)]
pub struct CommentsRequest {
    pub generation: u64,
    pub reading_generation: u64,
    pub write_generation: u64,
    pub mode: CommentsRequestMode,
    pub locator: IssueLocator,
    pub cursor: Option<IssueCommentsCursor>,
    scope: Option<ReadingScope>,
    collection: Option<[u8; 16]>,
    persist: bool,
    pub session: IssueDetailSession,
    pub cancel: CancellationToken,
}

impl CommentsRequest {
    pub async fn execute_online(&self, limits: &IssueDetailLimits) -> Refresh<LiveComments> {
        let mut refresh = self
            .session
            .refresh_comments(
                &self.locator,
                self.scope.as_ref(),
                self.collection,
                self.cursor.as_ref(),
                limits,
                self.cancel.clone(),
                self.persist,
            )
            .await;
        if refresh.retired {
            refresh.retired_generation = Some(self.reading_generation);
        }
        refresh
    }
}

struct CommitAuthorRead {
    cancel: CancellationTokenSource,
    reply: Receiver<Option<Scoped<CommitAuthors>>>,
}

impl Drop for CommitAuthorRead {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub struct Controller {
    session: IssueDetailSession,
    pub locator: IssueLocator,

    pub issue: Option<IssueDetail>,
    pub issue_origin: IssueOrigin,
    pub issue_loaded: bool,
    pub issue_busy: bool,
    pub issue_error: Option<IssueDetailError>,
    /// A read that this view superseded while a reading was displayed can still be classified by
    /// the data layer (PR #204 persists denials and `no-store` discards independently of the
    /// read token). Its reply carries `Refresh::retired`; once that is observed the retained
    /// body is no longer known to be the settled result.
    read_retired: bool,
    reading_generation: u64,
    issue_generation: u64,
    issue_cancel: Option<CancellationTokenSource>,

    pub status_capabilities: Option<IssueStatusCapabilities>,
    pub status_metadata_loaded: bool,
    status_metadata_generation: u64,
    status_metadata_cancel: Option<CancellationTokenSource>,
    pub status_metadata_busy: bool,
    status_write_generation: u64,
    pub status_mutation_busy: bool,
    pub status_mutation_error: Option<String>,
    status_mutation_cancel: Option<CancellationTokenSource>,

    pub activity: Vec<TimelineEntry>,
    commit_author_reads: Vec<CommitAuthorRead>,
    pub comments_origin: IssueOrigin,
    pub comments_loaded: bool,
    pub comments_next: Option<IssueCommentsCursor>,
    pub comments_busy: Option<CommentsRequestMode>,
    pub comments_error: Option<IssueDetailError>,
    pub comments_failed_mode: Option<CommentsRequestMode>,
    comments_generation: u64,
    comments_cancel: Option<CancellationTokenSource>,
    pub cached_comments_partial: Option<bool>,
    repository: Option<u64>,
    scope: Option<ReadingScope>,
    authorization: Option<CacheAuthorization>,
    collection: Option<[u8; 16]>,
}

impl Controller {
    pub fn new(session: IssueDetailSession, locator: IssueLocator) -> Self {
        Self {
            session,
            locator,
            issue: None,
            issue_origin: IssueOrigin::Network,
            issue_loaded: false,
            issue_busy: false,
            issue_error: None,
            read_retired: false,
            reading_generation: 0,
            issue_generation: 0,
            issue_cancel: None,
            status_capabilities: None,
            status_metadata_loaded: false,
            status_metadata_generation: 0,
            status_metadata_cancel: None,
            status_metadata_busy: false,
            status_write_generation: 0,
            status_mutation_busy: false,
            status_mutation_error: None,
            status_mutation_cancel: None,
            activity: Vec::new(),
            commit_author_reads: Vec::new(),
            comments_origin: IssueOrigin::Network,
            comments_loaded: false,
            comments_next: None,
            comments_busy: None,
            comments_error: None,
            comments_failed_mode: None,
            comments_generation: 0,
            comments_cancel: None,
            cached_comments_partial: None,
            repository: None,
            scope: None,
            authorization: None,
            collection: None,
        }
    }

    pub fn context(&self) -> &RepositoryReadContext {
        self.session.context()
    }

    pub fn current(&self) -> bool {
        self.session.verify()
    }

    pub fn is_busy(&self) -> bool {
        self.current() && (self.issue_busy || self.comments_busy.is_some())
    }

    pub fn has_status_work(&self) -> bool {
        self.current() && (self.status_metadata_busy || self.status_mutation_busy)
    }

    /// Revoked stamps can never authorize a reply or a retained reader again.
    pub fn enforce_cache_authorization(&mut self) -> bool {
        if !self.reading_is_authorized() {
            self.clear_reading(GitHubError::StaleContext.into());
            return true;
        }
        false
    }

    pub(super) fn reading_is_authorized(&self) -> bool {
        self.authorization
            .as_ref()
            .is_none_or(CacheAuthorization::is_current)
            && self.issue_origin.is_authorized()
            && self.comments_origin.is_authorized()
    }

    fn clear_reading(&mut self, error: IssueDetailError) {
        self.cancel_all();
        self.issue = None;
        self.reading_generation = 0;
        self.issue_loaded = false;
        self.issue_origin = IssueOrigin::Network;
        self.issue_error = Some(error);
        self.repository = None;
        self.scope = None;
        self.authorization = None;
        self.status_capabilities = None;
        self.status_metadata_loaded = false;
        self.status_mutation_error = None;
        self.clear_comments();
        self.read_retired = false;
    }

    fn clear_comments(&mut self) {
        self.cancel_commit_authors();
        self.activity.clear();
        self.comments_loaded = false;
        self.comments_next = None;
        self.comments_error = None;
        self.comments_failed_mode = None;
        self.comments_origin = IssueOrigin::Network;
        self.cached_comments_partial = None;
        self.collection = None;
    }

    /// True while a retired reading still needs a read this view owns. It stays set until such a
    /// read actually starts, so a reload blocked by a pending write is retried afterwards.
    pub fn needs_revalidation(&self) -> bool {
        self.read_retired
    }

    /// Retire the currently displayed reading, returning whether content was dropped.
    ///
    /// A settled reading keeps its place. A reading retired by a reply this view could no longer
    /// apply drops back to the revalidating view: no stale body or activity is shown, and the
    /// resume shows loading until the current read settles. The retirement itself stays pending
    /// until [`Self::begin_issue`] accepts a request, so a status write that blocks the reload
    /// cannot swallow it.
    pub fn prepare_resume(&mut self) -> bool {
        if !self.read_retired {
            return false;
        }
        let dropped = self.issue.is_some()
            || !self.activity.is_empty()
            || self.issue_error.is_some()
            || self.comments_error.is_some()
            || self.status_capabilities.is_some();
        self.issue = None;
        self.issue_origin = IssueOrigin::Network;
        self.issue_error = None;
        self.issue_loaded = false;
        self.repository = None;
        self.scope = None;
        self.authorization = None;
        self.status_capabilities = None;
        self.status_metadata_loaded = false;
        self.clear_comments();
        dropped
    }

    pub fn cancel_all(&mut self) {
        self.issue_generation = self.issue_generation.wrapping_add(1);
        if let Some(cancel) = self.issue_cancel.take() {
            cancel.cancel();
        }
        self.issue_busy = false;

        self.comments_generation = self.comments_generation.wrapping_add(1);
        if let Some(cancel) = self.comments_cancel.take() {
            cancel.cancel();
        }
        self.comments_busy = None;

        self.status_metadata_generation = self.status_metadata_generation.wrapping_add(1);
        if let Some(cancel) = self.status_metadata_cancel.take() {
            cancel.cancel();
        }
        self.status_metadata_busy = false;

        self.status_write_generation = self.status_write_generation.wrapping_add(1);
        if let Some(cancel) = self.status_mutation_cancel.take() {
            cancel.cancel();
        }
        if self.status_mutation_busy {
            // A write may have already reached GitHub before the tab was deactivated; mark the
            // issue for revalidation on reactivation so the displayed status reconciles cleanly.
            self.issue_loaded = false;
            self.status_metadata_loaded = false;
        }
        self.status_mutation_busy = false;
    }

    /// Whether [`Self::begin_issue`] would accept a request right now. A reload guarded by this
    /// does not start a read the controller would reject.
    pub fn can_begin_issue(&self) -> bool {
        self.current() && !self.issue_busy && !self.status_mutation_busy
    }

    pub fn begin_issue(&mut self) -> Option<IssueRequest> {
        if !self.can_begin_issue() {
            return None;
        }
        if self.comments_busy.is_some() {
            self.cancel_all();
        }
        self.issue_generation = self.issue_generation.wrapping_add(1);
        if let Some(previous) = self.issue_cancel.take() {
            previous.cancel();
        }
        let (token, source) = CancellationToken::new();
        self.issue_cancel = Some(source);
        self.issue_busy = true;
        self.issue_error = None;
        self.comments_error = None;
        // A read this view starts now owns the revalidation of a retired reading.
        self.read_retired = false;
        self.status_metadata_loaded = false;
        if let IssueOrigin::Cached {
            revalidation_failed,
            ..
        } = &mut self.comments_origin
        {
            *revalidation_failed = false;
        }
        // Hide stale retry badge while an explicit refresh/retry is in flight.
        if let IssueOrigin::Cached {
            revalidation_failed,
            ..
        } = &mut self.issue_origin
        {
            *revalidation_failed = false;
        }
        Some(IssueRequest {
            generation: self.issue_generation,
            reading_generation: self.reading_generation,
            write_generation: self.status_write_generation,
            locator: self.locator.clone(),
            session: self.session.clone(),
            cancel: token,
        })
    }

    pub fn begin_status_metadata(&mut self) -> Option<StatusMetadataRequest> {
        if !self.current() || !self.reading_is_authorized() || self.issue.is_none() {
            return None;
        }
        self.status_metadata_generation = self.status_metadata_generation.wrapping_add(1);
        if let Some(previous) = self.status_metadata_cancel.take() {
            previous.cancel();
        }
        let (token, source) = CancellationToken::new();
        self.status_metadata_cancel = Some(source);
        self.status_metadata_busy = true;
        Some(StatusMetadataRequest {
            generation: self.status_metadata_generation,
            write_generation: self.status_write_generation,
            locator: self.locator.clone(),
            session: self.session.clone(),
            cancel: token,
        })
    }

    pub fn finish_status_metadata(
        &mut self,
        request: &StatusMetadataRequest,
        result: Result<IssueStatusMetadata, IssueDetailError>,
    ) -> bool {
        if request.generation != self.status_metadata_generation
            || request.write_generation != self.status_write_generation
            || !self.current()
            || !self.reading_is_authorized()
            || !request.locator.same_resource(&self.locator)
        {
            return false;
        }
        self.status_metadata_busy = false;
        self.status_metadata_cancel = None;
        match result {
            Ok(metadata) => {
                if let Some(issue) = &mut self.issue {
                    if metadata.status.is_some() {
                        issue.status = metadata.status;
                    }
                    issue.duplicate_of = metadata.duplicate_of;
                }
                self.status_capabilities = Some(metadata.capabilities);
                self.status_metadata_loaded = true;
            }
            Err(error) if error.is_cancelled() => {}
            Err(_) => {
                // Keep the issue readable with whatever REST returned; never expose fake write
                // controls when live capabilities could not be verified.
                self.status_capabilities = None;
                self.status_metadata_loaded = true;
            }
        }
        true
    }

    pub fn begin_status_mutation(
        &mut self,
        target: &PlanningStatus,
        duplicate_target: Option<IssueLocator>,
    ) -> Result<StatusMutationRequest, String> {
        if !self.current() || !self.reading_is_authorized() {
            return Err("Sign in again to change the issue status.".into());
        }
        if self.status_mutation_busy {
            return Err("A status update is already in progress.".into());
        }
        let Some(issue) = self.issue.as_ref() else {
            return Err("Issue details are not loaded yet.".into());
        };
        let Some(capabilities) = self.status_capabilities.as_ref() else {
            return Err("Issue status permissions have not been verified.".into());
        };
        if !capabilities.can_select(&issue.state, issue.status.as_ref(), target) {
            return Err("You don't have permission to set that status on this issue.".into());
        }
        let Some(issue_node_id) = capabilities.issue_node_id.clone() else {
            return Err("Issue identifier is unavailable for status updates.".into());
        };
        let Some(status_id) = target.id.clone() else {
            return Err("Selected status is unavailable for updates.".into());
        };
        if target.requires_duplicate_target() && duplicate_target.is_none() {
            return Err("Choose the issue this issue duplicates.".into());
        }
        let duplicate_target = if target.requires_duplicate_target() {
            duplicate_target
        } else {
            None
        };
        // Advance write-intent generation and cancel any superseded in-flight issue, metadata,
        // or timeline reads so older pre-write payloads cannot overwrite post-write state or leave
        // `issue_busy`/`comments_busy` stuck (L019).
        self.status_write_generation = self.status_write_generation.wrapping_add(1);
        self.issue_generation = self.issue_generation.wrapping_add(1);
        if let Some(cancel) = self.issue_cancel.take() {
            cancel.cancel();
        }
        self.issue_busy = false;
        self.status_metadata_generation = self.status_metadata_generation.wrapping_add(1);
        if let Some(cancel) = self.status_metadata_cancel.take() {
            cancel.cancel();
        }
        self.status_metadata_busy = false;
        self.comments_generation = self.comments_generation.wrapping_add(1);
        if let Some(cancel) = self.comments_cancel.take() {
            cancel.cancel();
        }
        self.comments_busy = None;
        let (token, source) = CancellationToken::new();
        self.status_mutation_cancel = Some(source);
        self.status_mutation_busy = true;
        self.status_mutation_error = None;
        Ok(StatusMutationRequest {
            write_generation: self.status_write_generation,
            locator: self.locator.clone(),
            repository_id: self.repository,
            scope: self.scope.clone(),
            issue_node_id,
            status_id,
            duplicate_target,
            session: self.session.clone(),
            cancel: token,
        })
    }

    pub fn finish_status_mutation(
        &mut self,
        request: &StatusMutationRequest,
        result: Result<IssueStatusUpdate, IssueDetailError>,
    ) -> (bool, bool) {
        if request.write_generation != self.status_write_generation
            || !self.current()
            || !self.reading_is_authorized()
            || !request.locator.same_resource(&self.locator)
        {
            return (false, false);
        }
        self.status_mutation_busy = false;
        self.status_mutation_cancel = None;
        match result {
            Ok(update) => {
                self.status_write_generation = self.status_write_generation.wrapping_add(1);
                // Cancel any issue or timeline read that started before the mutation settled so
                // neither `issue_busy` nor `comments_busy` can strand or block post-write refresh.
                self.issue_generation = self.issue_generation.wrapping_add(1);
                if let Some(cancel) = self.issue_cancel.take() {
                    cancel.cancel();
                }
                self.issue_busy = false;
                self.comments_generation = self.comments_generation.wrapping_add(1);
                if let Some(cancel) = self.comments_cancel.take() {
                    cancel.cancel();
                }
                self.comments_busy = None;
                if let Some(issue) = &mut self.issue {
                    issue.state = update.state;
                    issue.state_reason = update.state_reason;
                    issue.status = update.status;
                    issue.duplicate_of = update.duplicate_of;
                    if let Some(updated_at) = update.updated_at {
                        issue.updated_at = updated_at;
                    }
                    issue.closed_at = update.closed_at;
                }
                if let Some(caps) = &mut self.status_capabilities {
                    if let Some(can_set) = update.viewer_can_set_status {
                        caps.viewer_can_set_status = can_set;
                    }
                    if let Some(can_close) = update.viewer_can_close {
                        caps.viewer_can_close = can_close;
                    }
                    if let Some(can_reopen) = update.viewer_can_reopen {
                        caps.viewer_can_reopen = can_reopen;
                    }
                }
                self.status_mutation_error = None;
                (true, true)
            }
            Err(error) if error.is_cancelled() => (true, false),
            Err(error) => {
                if matches!(error, IssueDetailError::GitHub(GitHubError::Forbidden)) {
                    self.status_capabilities = None;
                }
                self.status_mutation_error = Some(safe_status_mutation_error(&error));
                (true, false)
            }
        }
    }

    pub(crate) fn can_continue_activity(&self) -> bool {
        self.comments_next.is_some()
            && self.comments_busy.is_none()
            && self.comments_failed_mode.is_none()
            && !matches!(self.comments_origin, IssueOrigin::Cached { .. })
    }

    pub fn begin_comments(&mut self, mode: CommentsRequestMode) -> Option<CommentsRequest> {
        if !self.current() || !self.reading_is_authorized() {
            return None;
        }
        if self.comments_busy == Some(mode) {
            return None;
        }
        if mode == CommentsRequestMode::Append
            && (self.comments_busy.is_some()
                || self.status_mutation_busy
                || matches!(self.comments_origin, IssueOrigin::Cached { .. }))
        {
            return None;
        }
        let cursor = match mode {
            CommentsRequestMode::Replace => None,
            CommentsRequestMode::Append => Some(self.comments_next.clone()?),
        };
        self.comments_generation = self.comments_generation.wrapping_add(1);
        if let Some(previous) = self.comments_cancel.take() {
            previous.cancel();
        }
        let (token, source) = CancellationToken::new();
        self.comments_cancel = Some(source);
        self.comments_busy = Some(mode);
        Some(CommentsRequest {
            generation: self.comments_generation,
            reading_generation: self.reading_generation,
            write_generation: self.status_write_generation,
            mode,
            locator: self.locator.clone(),
            cursor,
            scope: self.scope.clone(),
            collection: self.collection,
            persist: self.issue_loaded && self.issue_error.is_none(),
            session: self.session.clone(),
            cancel: token,
        })
    }

    pub fn apply_cached_reading(
        &mut self,
        request: &IssueRequest,
        snapshot: CachedReading,
    ) -> bool {
        if !self.matches_issue(request)
            || self.issue.is_some()
            || !snapshot.authorization.is_current()
        {
            return false;
        }
        let origin = IssueOrigin::Cached {
            verified_at_ms: snapshot.verified_at_ms,
            revalidation_failed: false,
            authorization: snapshot.authorization,
        };
        self.repository = Some(snapshot.scope.repository);
        self.scope = Some(snapshot.scope);
        self.issue = Some(snapshot.issue);
        self.issue_origin = origin.clone();
        if let Some(comments) = snapshot.comments {
            self.cached_comments_partial = Some(comments.partial || comments.timeline.is_legacy());
            self.activity = comments.timeline.into_entries();
            self.comments_loaded = true;
            self.comments_origin = origin;
        }
        true
    }

    pub fn finish_issue(&mut self, request: &IssueRequest, refresh: Refresh<LiveIssue>) -> bool {
        if !self.matches_issue(request) {
            self.note_superseded_retirement(&refresh);
            return false;
        }
        self.issue_busy = false;
        self.issue_cancel = None;
        let retired = refresh.retired;
        match refresh.result {
            Ok(live) => {
                if live
                    .authorization
                    .as_ref()
                    .is_some_and(|auth| !auth.is_current())
                {
                    self.clear_reading(GitHubError::StaleContext.into());
                    return true;
                }
                if self.repository != live.repository || refresh.no_store {
                    self.clear_comments();
                }
                self.repository = live.repository;
                self.scope = live.scope;
                self.authorization = live.authorization;
                self.issue = Some(live.issue);
                self.reading_generation = request.generation;
                self.issue_origin = IssueOrigin::Network;
                self.issue_loaded = true;
                self.read_retired = false;
            }
            Err(ref error) if error.is_cancelled() => {
                // The read was cancelled after the data layer had already retired the reading it
                // refers to (PR #204 persists the discard), so the retained body is no longer the
                // settled result even though this reply matched.
                if retired {
                    self.read_retired = true;
                }
            }
            Err(error)
                if error.invalidates_reading()
                    || (matches!(self.issue_origin, IssueOrigin::Cached { .. })
                        && (refresh.no_store || !error.is_transient())) =>
            {
                self.clear_reading(error)
            }
            Err(error) => {
                if let IssueOrigin::Cached {
                    revalidation_failed,
                    ..
                } = &mut self.issue_origin
                {
                    *revalidation_failed = error.is_transient();
                }
                self.issue_error = Some(error);
            }
        }
        true
    }

    fn matches_issue(&self, request: &IssueRequest) -> bool {
        request.generation == self.issue_generation
            && request.write_generation == self.status_write_generation
            && self.current()
            && request.locator.same_resource(&self.locator)
    }

    /// A reply this view superseded by leaving the tab cannot be applied, but the data layer may
    /// still have retired the reading it refers to (PR #204 only lets the account context veto a
    /// denial or `no-store` discard). Record that so the retained body is not replayed as if it
    /// were still the settled result.
    fn retirement_applies(&self, refresh: &Refresh<impl Sized>) -> bool {
        refresh.retired
            && refresh.retired_binding.is_some_and(|binding| {
                self.scope
                    .as_ref()
                    .is_some_and(|scope| scope.binding == binding)
            })
            || (refresh.retired
                && refresh.retired_binding.is_none()
                && refresh.retired_generation == Some(self.reading_generation))
    }

    fn note_superseded_retirement(&mut self, refresh: &Refresh<LiveIssue>) {
        if self.retirement_applies(refresh) {
            self.read_retired = true;
        }
    }

    pub fn finish_issue_comments(
        &mut self,
        request: &CommentsRequest,
        refresh: Refresh<LiveComments>,
    ) -> bool {
        if !self.matches_comments(request) {
            if self.retirement_applies(&refresh) {
                self.read_retired = true;
            }
            return false;
        }
        match refresh.result {
            Err(ref error) if error.is_cancelled() => {
                if self.retirement_applies(&refresh) {
                    self.read_retired = true;
                }
            }
            Err(error) if error.invalidates_reading() => self.clear_reading(error),
            Err(error) => {
                if request.mode == CommentsRequestMode::Replace && !error.is_cancelled() {
                    self.comments_next = None;
                }
                if let IssueOrigin::Cached {
                    revalidation_failed,
                    ..
                } = &mut self.comments_origin
                {
                    if refresh.no_store || (!error.is_transient() && !error.is_cancelled()) {
                        self.clear_comments();
                    } else {
                        *revalidation_failed = error.is_transient();
                    }
                }
                self.finish_comments(request, Err(error));
            }
            Ok(live) => {
                self.collection = live.collection;
                self.cached_comments_partial = None;
                self.finish_comments(request, Ok(live.page));
            }
        }
        true
    }

    pub(super) fn prepare_comment_display(&mut self) {
        self.comments_error = None;
        if let IssueOrigin::Cached {
            revalidation_failed,
            ..
        } = &mut self.comments_origin
        {
            *revalidation_failed = false;
        }
    }

    pub(crate) fn matches_comments(&self, request: &CommentsRequest) -> bool {
        request.generation == self.comments_generation
            && request.write_generation == self.status_write_generation
            && self.current()
            && request.locator.same_resource(&self.locator)
    }

    pub fn finish_comments(
        &mut self,
        request: &CommentsRequest,
        result: Result<Scoped<IssueCommentsPage>, IssueDetailError>,
    ) -> bool {
        if !self.matches_comments(request) {
            return false;
        }
        self.comments_busy = None;
        self.comments_cancel = None;
        match result {
            Ok(scoped) => {
                if &scoped.context != self.context() {
                    return false;
                }
                let page = scoped.value;
                match request.mode {
                    CommentsRequestMode::Replace => self.activity = page.entries,
                    CommentsRequestMode::Append => {
                        extend_timeline(&mut self.activity, page.entries)
                    }
                }
                self.comments_next = page.next;
                self.comments_loaded = true;
                self.comments_origin = IssueOrigin::Network;
                self.comments_error = None;
                self.comments_failed_mode = None;
            }
            Err(error) => {
                if error.is_cancelled() {
                    // Keep the cursor and the visible prefix, but wait for revalidation before
                    // auto-continuing a request that ended in cancellation.
                    self.comments_failed_mode = Some(request.mode);
                    return true;
                }
                let cleared = error.is_missing() || error.is_auth_or_permission();
                if cleared {
                    self.activity.clear();
                    self.comments_next = None;
                    self.comments_loaded = false;
                    self.comments_origin = IssueOrigin::Network;
                }
                self.comments_error = Some(error);
                self.comments_failed_mode = Some(if cleared {
                    CommentsRequestMode::Replace
                } else {
                    request.mode
                });
            }
        }
        true
    }

    pub(crate) fn load_commit_authors(
        &mut self,
        request: &CommentsRequest,
        page: &Scoped<IssueCommentsPage>,
        executor: &BackgroundExecutorHandle,
    ) {
        if !self.matches_comments(request) || &page.context != self.context() {
            return;
        }
        if request.mode == CommentsRequestMode::Replace {
            self.cancel_commit_authors();
        }
        let commits: Vec<_> = page
            .value
            .entries
            .iter()
            .filter_map(|entry| match entry {
                TimelineEntry::Event(event) => CommitIdentity::from_event(event),
                TimelineEntry::Comment(_) => None,
            })
            .collect();
        if commits.is_empty() {
            return;
        }
        let (token, cancel) = CancellationToken::new();
        let (send, reply) = mpsc::channel();
        let session = self.session.clone();
        if executor
            .spawn(async move {
                let _ = send.send(session.read_commit_authors(commits, token).await);
            })
            .is_ok()
        {
            self.commit_author_reads
                .push(CommitAuthorRead { cancel, reply });
        }
    }

    pub(crate) fn has_commit_author_reads(&self) -> bool {
        !self.commit_author_reads.is_empty()
    }

    pub(crate) fn cancel_commit_authors(&mut self) {
        self.commit_author_reads.clear();
    }

    pub(crate) fn drain_commit_authors(&mut self) -> bool {
        if !self.current() || !self.reading_is_authorized() {
            self.cancel_commit_authors();
            return false;
        }
        let mut authors = CommitAuthors::new();
        let context = self.context().clone();
        self.commit_author_reads
            .retain(|read| match read.reply.try_recv() {
                Err(TryRecvError::Empty) => true,
                Ok(Some(reply)) if reply.context == context => {
                    authors.extend(reply.value);
                    false
                }
                _ => false,
            });
        if authors.is_empty() {
            return false;
        }
        let mut changed = false;
        for entry in &mut self.activity {
            if let TimelineEntry::Event(event) = entry
                && let Some(identity) = CommitIdentity::from_event(event)
                && let Some(author) = authors.get(&identity)
                && event.actor.as_ref() != Some(author)
            {
                event.actor = Some(author.clone());
                changed = true;
            }
        }
        changed
    }

    /// True only after the activity endpoint confirms an empty timeline.
    pub fn activity_confirmed_empty(&self) -> bool {
        self.comments_loaded
            && self.activity.is_empty()
            && self.cached_comments_partial != Some(true)
            && self.comments_next.is_none()
            && self.comments_error.is_none()
            && self.comments_busy.is_none()
    }
}

fn safe_status_mutation_error(error: &IssueDetailError) -> String {
    match error {
        IssueDetailError::GitHub(GitHubError::Unauthorized) => {
            "Your GitHub token was rejected. Re-authenticate to change the issue status.".into()
        }
        IssueDetailError::GitHub(GitHubError::Forbidden) => {
            "You don't have permission to change this issue's status.".into()
        }
        IssueDetailError::GitHub(GitHubError::SsoRequired { .. }) => {
            "Organization SSO authorization is required before updating this issue's status.".into()
        }
        IssueDetailError::GitHub(GitHubError::NotFound) => {
            "The issue or duplicate target could not be found or is not accessible.".into()
        }
        IssueDetailError::GitHub(GitHubError::RateLimited { .. }) => {
            "GitHub rate limit reached. Try updating the status again later.".into()
        }
        IssueDetailError::GitHub(GitHubError::Timeout { .. }) => {
            "Updating the issue status timed out. Try again.".into()
        }
        IssueDetailError::GitHub(GitHubError::Network { .. }) => {
            "Could not reach GitHub to update the issue status.".into()
        }
        IssueDetailError::GitHub(GitHubError::StaleContext) => {
            "The active account changed. Status update was not applied.".into()
        }
        IssueDetailError::InvalidInput { field } => {
            format!("Invalid {field}. Check your selection and try again.")
        }
        _ => "Could not update the issue status. Try again.".into(),
    }
}
