//! Domain types for reading a single GitHub Issue and its paginated activity.
//!
//! No I/O, no credentials and no UI state live here. Pull-request responses from GitHub's
//! `/repos/{owner}/{repo}/issues/{number}` endpoint are rejected explicitly as [`IssueDetailError::NotAnIssue`]
//! so an Issue view never silently renders a Pull Request.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::{error::GitHubError, reactions::Reactions, repository::RepositoryLocator};

/// Validated identity of a single Issue inside a repository.
///
/// Normalized equality uses ASCII-lowercased `owner` and `name` plus `number`, matching GitHub's
/// case-insensitive repository identity and workspace routing rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueLocator {
    repository: RepositoryLocator,
    number: u64,
}

impl IssueLocator {
    pub fn new(
        owner: impl Into<String>,
        name: impl Into<String>,
        number: u64,
    ) -> Result<Self, IssueDetailError> {
        if number == 0 {
            return Err(IssueDetailError::InvalidInput {
                field: "issue number",
            });
        }
        let repository =
            RepositoryLocator::new(owner, name).map_err(|_| IssueDetailError::InvalidInput {
                field: "repository locator",
            })?;
        Ok(Self { repository, number })
    }

    pub fn from_repository(
        repository: RepositoryLocator,
        number: u64,
    ) -> Result<Self, IssueDetailError> {
        if number == 0 {
            return Err(IssueDetailError::InvalidInput {
                field: "issue number",
            });
        }
        Ok(Self { repository, number })
    }

    pub fn repository(&self) -> &RepositoryLocator {
        &self.repository
    }

    pub fn owner(&self) -> &str {
        self.repository.owner()
    }

    pub fn name(&self) -> &str {
        self.repository.name()
    }

    pub fn number(&self) -> u64 {
        self.number
    }

    /// Normalized `(owner_lower, name_lower, number)` identity for cache keys and deduplication.
    pub fn normalized_key(&self) -> (String, String, u64) {
        (
            self.owner().to_ascii_lowercase(),
            self.name().to_ascii_lowercase(),
            self.number,
        )
    }

    pub fn same_resource(&self, other: &Self) -> bool {
        self.number == other.number
            && self.owner().eq_ignore_ascii_case(other.owner())
            && self.name().eq_ignore_ascii_case(other.name())
    }

    pub fn display_slug(&self) -> String {
        format!("{}/{} #{}", self.owner(), self.name(), self.number)
    }
}

/// Issue open/closed status. Unrecognized API strings stay `Unknown` instead of silently
/// becoming `Open` or `Closed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IssueState {
    Open,
    Closed,
    Unknown(String),
}

impl IssueState {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "open" => Self::Open,
            "closed" => Self::Closed,
            other => Self::Unknown(other.to_string()),
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Open => "Open",
            Self::Closed => "Closed",
            Self::Unknown(_) => "Unknown",
        }
    }
}

/// GitHub's `state_reason` field on an issue (`completed`, `not_planned`, `reopened`, `duplicate`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IssueStateReason {
    Completed,
    NotPlanned,
    Reopened,
    Duplicate,
    Other(String),
}

impl IssueStateReason {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "completed" => Self::Completed,
            "not_planned" => Self::NotPlanned,
            "reopened" => Self::Reopened,
            "duplicate" => Self::Duplicate,
            other => Self::Other(other.to_string()),
        }
    }

    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Completed => Some("Completed"),
            Self::NotPlanned => Some("Not planned"),
            Self::Reopened => Some("Reopened"),
            Self::Duplicate => Some("Duplicate"),
            Self::Other(_) => None,
        }
    }
}

/// Author metadata attached to an issue or comment.
///
/// GitHub may return `user: null` (deleted/ghost user); callers represent that as `Option<IssueAuthor>`
/// rather than fabricating an id or login.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueAuthor {
    pub id: Option<u64>,
    pub login: String,
    pub avatar_url: Option<String>,
    /// Upstream GitHub account classification (`REST user.type == "Bot"` or GraphQL
    /// `Actor.__typename == "Bot"`). `None` for older snapshots or payloads without a type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_bot: Option<bool>,
}

impl IssueAuthor {
    /// Whether this author is a GitHub Bot account.
    ///
    /// Prefers the recorded upstream REST/GraphQL classification and falls back to GitHub's
    /// `[bot]` login suffix only when the payload or legacy cache omitted it.
    pub fn is_bot(&self) -> bool {
        self.is_bot.unwrap_or_else(|| self.login.ends_with("[bot]"))
    }
}

/// Label attached to an issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueLabel {
    pub name: String,
    pub color: Option<String>,
    pub description: Option<String>,
}

/// Category key of a GitHub Issue planning status (`backlog`, `planned`, `started`, `completed`,
/// `not_planned`, `duplicate`). Unknown future keys stay `Other` instead of being forced into
/// an unrelated bucket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanningStatusCategory {
    Backlog,
    Planned,
    Started,
    Completed,
    NotPlanned,
    Duplicate,
    Other(String),
}

impl PlanningStatusCategory {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "backlog" => Self::Backlog,
            "planned" => Self::Planned,
            "started" => Self::Started,
            "completed" => Self::Completed,
            "not_planned" | "not-planned" => Self::NotPlanned,
            "duplicate" => Self::Duplicate,
            other => Self::Other(other.to_string()),
        }
    }

    pub fn key(&self) -> &str {
        match self {
            Self::Backlog => "backlog",
            Self::Planned => "planned",
            Self::Started => "started",
            Self::Completed => "completed",
            Self::NotPlanned => "not_planned",
            Self::Duplicate => "duplicate",
            Self::Other(raw) => raw.as_str(),
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(self, Self::Backlog | Self::Planned | Self::Started)
    }

    pub fn is_closed(&self) -> bool {
        matches!(self, Self::Completed | Self::NotPlanned | Self::Duplicate)
    }

    pub fn is_active(&self) -> bool {
        matches!(self, Self::Planned | Self::Started)
    }
}

/// Visual classification of a GitHub Issue planning status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanningStatusKind {
    Backlog,
    Todo,
    InProgress,
    InReview,
    Done,
    NotPlanned,
    Duplicate,
    Other,
}

/// A GitHub Issue planning status (distinct from Projects v2 fields and Issue types).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanningStatus {
    /// GraphQL node ID (`PlanningStatus.id`) used by `setIssueStatus`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Numeric REST ID (`status.id`) when parsed from REST issue payloads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_id: Option<u64>,
    /// Exact display name returned by GitHub (e.g. `Todo`, `In progress`, `In review`).
    pub name: String,
    pub category: PlanningStatusCategory,
}

impl PlanningStatus {
    pub fn kind(&self) -> PlanningStatusKind {
        match &self.category {
            PlanningStatusCategory::Backlog => PlanningStatusKind::Backlog,
            PlanningStatusCategory::Planned => PlanningStatusKind::Todo,
            PlanningStatusCategory::Started => {
                if self.name.trim().eq_ignore_ascii_case("in review") {
                    PlanningStatusKind::InReview
                } else {
                    PlanningStatusKind::InProgress
                }
            }
            PlanningStatusCategory::Completed => PlanningStatusKind::Done,
            PlanningStatusCategory::NotPlanned => PlanningStatusKind::NotPlanned,
            PlanningStatusCategory::Duplicate => PlanningStatusKind::Duplicate,
            PlanningStatusCategory::Other(_) => PlanningStatusKind::Other,
        }
    }

    pub fn is_open(&self) -> bool {
        self.category.is_open()
    }

    pub fn is_closed(&self) -> bool {
        self.category.is_closed()
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self.kind(),
            PlanningStatusKind::Todo
                | PlanningStatusKind::InProgress
                | PlanningStatusKind::InReview
        )
    }

    pub fn requires_duplicate_target(&self) -> bool {
        matches!(self.category, PlanningStatusCategory::Duplicate)
    }

    pub fn matches_current(&self, current: Option<&Self>) -> bool {
        let Some(current) = current else {
            return false;
        };
        if let (Some(a), Some(b)) = (self.id.as_deref(), current.id.as_deref()) {
            return a == b;
        }
        if let (Some(a), Some(b)) = (self.rest_id, current.rest_id) {
            return a == b;
        }
        self.category == current.category
            && self.name.trim().eq_ignore_ascii_case(current.name.trim())
    }
}

/// Target issue referenced by `Issue.duplicateOf` when closed as a duplicate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateIssueRef {
    pub owner: String,
    pub repository: String,
    pub number: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl DuplicateIssueRef {
    pub fn display_slug(&self, current_repository: &RepositoryLocator) -> String {
        if self.owner.eq_ignore_ascii_case(current_repository.owner())
            && self
                .repository
                .eq_ignore_ascii_case(current_repository.name())
        {
            format!("#{}", self.number)
        } else {
            format!("{}/{}#{}", self.owner, self.repository, self.number)
        }
    }
}

/// Validation errors when parsing a user-entered duplicate target issue reference.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DuplicateTargetError {
    #[error("Enter a target issue such as #123 or owner/repo#123.")]
    Empty,
    #[error("Enter a valid issue reference such as #123 or owner/repo#123.")]
    InvalidFormat,
    #[error("An issue cannot be marked as a duplicate of itself.")]
    SelfDuplicate,
}

/// Parse `#123`, `123`, `owner/repo#123`, or `https://github.com/owner/repo/issues/123`
/// into a validated [`IssueLocator`], rejecting self-references against `current`.
pub fn parse_duplicate_target(
    raw: &str,
    current: &IssueLocator,
) -> Result<IssueLocator, DuplicateTargetError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(DuplicateTargetError::Empty);
    }

    let locator = if let Some(rest) = trimmed.strip_prefix('#') {
        let number = rest
            .parse::<u64>()
            .map_err(|_| DuplicateTargetError::InvalidFormat)?;
        IssueLocator::from_repository(current.repository().clone(), number)
            .map_err(|_| DuplicateTargetError::InvalidFormat)?
    } else if trimmed.chars().all(|ch| ch.is_ascii_digit()) {
        let number = trimmed
            .parse::<u64>()
            .map_err(|_| DuplicateTargetError::InvalidFormat)?;
        IssueLocator::from_repository(current.repository().clone(), number)
            .map_err(|_| DuplicateTargetError::InvalidFormat)?
    } else if let Some((repo_part, num_part)) = trimmed.split_once('#') {
        let (owner, name) = repo_part
            .split_once('/')
            .ok_or(DuplicateTargetError::InvalidFormat)?;
        if name.contains('/') {
            return Err(DuplicateTargetError::InvalidFormat);
        }
        let number = num_part
            .parse::<u64>()
            .map_err(|_| DuplicateTargetError::InvalidFormat)?;
        IssueLocator::new(owner, name, number).map_err(|_| DuplicateTargetError::InvalidFormat)?
    } else if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        let url = reqwest::Url::parse(trimmed).map_err(|_| DuplicateTargetError::InvalidFormat)?;
        let host = url.host_str().unwrap_or_default();
        if !host.eq_ignore_ascii_case("github.com") {
            return Err(DuplicateTargetError::InvalidFormat);
        }
        let segments: Vec<_> = url
            .path_segments()
            .ok_or(DuplicateTargetError::InvalidFormat)?
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.len() != 4 || segments[2] != "issues" {
            return Err(DuplicateTargetError::InvalidFormat);
        }
        let number = segments[3]
            .parse::<u64>()
            .map_err(|_| DuplicateTargetError::InvalidFormat)?;
        IssueLocator::new(segments[0], segments[1], number)
            .map_err(|_| DuplicateTargetError::InvalidFormat)?
    } else {
        return Err(DuplicateTargetError::InvalidFormat);
    };

    if locator.same_resource(current) {
        return Err(DuplicateTargetError::SelfDuplicate);
    }
    Ok(locator)
}

/// Live authorization and repository status options returned by GraphQL.
///
/// Never restored from an offline cache snapshot: write capability is always bound to a live
/// response for the current account session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueStatusCapabilities {
    pub issue_node_id: Option<String>,
    pub viewer_can_set_status: bool,
    pub viewer_can_close: bool,
    pub viewer_can_reopen: bool,
    pub available_statuses: Vec<PlanningStatus>,
}

impl IssueStatusCapabilities {
    pub fn can_edit(&self) -> bool {
        self.viewer_can_set_status
            && self.issue_node_id.is_some()
            && self
                .available_statuses
                .iter()
                .any(|status| status.id.is_some())
    }

    /// Whether the viewer is permitted to choose `target` given the issue's current state.
    ///
    /// Matches GitHub's official rules:
    /// - Closing an open issue requires `viewerCanClose`.
    /// - Reopening a closed issue requires `viewerCanReopen`.
    /// - Changing why a closed issue is closed requires both `viewerCanClose` and `viewerCanReopen`.
    pub fn can_select(
        &self,
        current_state: &IssueState,
        current_status: Option<&PlanningStatus>,
        target: &PlanningStatus,
    ) -> bool {
        if !self.viewer_can_set_status || self.issue_node_id.is_none() || target.id.is_none() {
            return false;
        }
        if target.matches_current(current_status) {
            return true;
        }
        match current_state {
            IssueState::Open if target.is_closed() => self.viewer_can_close,
            IssueState::Closed if target.is_open() => self.viewer_can_reopen,
            IssueState::Closed if target.is_closed() => {
                self.viewer_can_close && self.viewer_can_reopen
            }
            _ => true,
        }
    }
}

/// Live GraphQL status metadata for an Issue detail view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueStatusMetadata {
    pub status: Option<PlanningStatus>,
    pub duplicate_of: Option<DuplicateIssueRef>,
    pub capabilities: IssueStatusCapabilities,
}

/// Server-confirmed Issue state returned by the `setIssueStatus` mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueStatusUpdate {
    pub state: IssueState,
    pub state_reason: Option<IssueStateReason>,
    pub status: Option<PlanningStatus>,
    pub duplicate_of: Option<DuplicateIssueRef>,
    pub updated_at: Option<String>,
    pub closed_at: Option<String>,
    pub viewer_can_set_status: Option<bool>,
    pub viewer_can_close: Option<bool>,
    pub viewer_can_reopen: Option<bool>,
}

/// Single GitHub Issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueDetail {
    pub id: u64,
    pub number: u64,
    pub repository: RepositoryLocator,
    pub title: String,
    pub state: IssueState,
    pub state_reason: Option<IssueStateReason>,
    pub status: Option<PlanningStatus>,
    pub duplicate_of: Option<DuplicateIssueRef>,
    pub author: Option<IssueAuthor>,
    /// Raw Markdown body, or `None` when GitHub returned `null` or whitespace-only text.
    pub body: Option<String>,
    pub reactions: Reactions,
    pub comments_count: u64,
    pub labels: Vec<IssueLabel>,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
    pub html_url: Option<String>,
}

impl IssueDetail {
    pub fn has_body(&self) -> bool {
        self.body
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
    }
}

/// One plain issue comment from `GET /repos/{owner}/{repo}/issues/{number}/comments`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueComment {
    pub id: u64,
    pub author: Option<IssueAuthor>,
    /// Raw Markdown body, or `None` when GitHub returned `null` or whitespace-only text.
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Reactions::is_empty")]
    pub reactions: Reactions,
    pub created_at: String,
    pub updated_at: String,
    pub author_association: Option<String>,
    pub html_url: Option<String>,
}

impl IssueComment {
    pub fn has_body(&self) -> bool {
        self.body
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
    }
}

/// An activity record other than an ordinary comment, as reported by GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineEvent {
    pub identity: TimelineEventIdentity,
    pub kind: String,
    pub actor: Option<IssueAuthor>,
    pub actor_name: Option<String>,
    pub occurred_at: Option<String>,
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) object: Option<Box<TimelineEventObject>>,
    pub review_state: Option<String>,
    pub state_reason: Option<IssueStateReason>,
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Reactions::is_empty")]
    pub reactions: Reactions,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<TimelineCommit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cross_reference: Option<Box<TimelineCrossReference>>,
}

/// The target supplied by a timeline event, separate from its actor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum TimelineEventObject {
    Label(IssueLabel),
    User(IssueAuthor),
    Team { slug: String, url: Option<String> },
    Milestone { title: String, url: Option<String> },
    Rename { from: Option<String>, to: String },
    CommitReference { oid: String, url: Option<String> },
}

/// A visible source work item from GitHub's cross-reference payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TimelineCrossReference {
    pub target: TimelineReferenceTarget,
    pub title: String,
    pub state: TimelineReferenceState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineReferenceTarget {
    pub owner: String,
    pub repository: String,
    pub number: u64,
    pub pull_request: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum TimelineReferenceState {
    Issue(IssueState, Option<IssueStateReason>),
    PullRequest(super::pr_conversation::State, bool),
    Unknown,
}

/// Verification reported by the REST timeline for this exact Git commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineCommit {
    pub oid: Option<String>,
    pub verified: Option<bool>,
}

/// GitHub supplies stable IDs for most events. Anonymous records retain their source
/// positions, since matching their contents cannot prove they are the same occurrence.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TimelineEventIdentity {
    Upstream(String),
    Position { page: u32, index: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TimelineKey {
    Comment(u64),
    Event(TimelineEventIdentity),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimelineEntry {
    Comment(IssueComment),
    Event(TimelineEvent),
}

impl TimelineEntry {
    pub(crate) fn is_visible(&self) -> bool {
        !matches!(self, Self::Event(event) if matches!(event.kind.as_str(), "mentioned" | "subscribed" | "unsubscribed"))
    }

    pub fn key(&self) -> TimelineKey {
        match self {
            Self::Comment(comment) => TimelineKey::Comment(comment.id),
            Self::Event(event) => TimelineKey::Event(event.identity.clone()),
        }
    }

    pub fn body(&self) -> Option<&str> {
        match self {
            Self::Comment(comment) => comment.body.as_deref(),
            Self::Event(event) => event.body.as_deref(),
        }
    }
}

/// Append visible entries in GitHub's source order, retaining the first occurrence of each ID.
pub fn extend_timeline(entries: &mut Vec<TimelineEntry>, next: Vec<TimelineEntry>) {
    let mut seen: std::collections::HashSet<_> = entries.iter().map(TimelineEntry::key).collect();
    entries.extend(
        next.into_iter()
            .filter(|entry| entry.is_visible() && seen.insert(entry.key())),
    );
}

/// Validated pagination cursor for one issue or PR's timeline endpoint.
///
/// Bound to the exact issue locator, `per_page`, and endpoint origin so a cursor from one issue
/// or service configuration can never be replayed against another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueCommentsCursor {
    pub(crate) locator: IssueLocator,
    pub(crate) page: u32,
    pub(crate) per_page: u32,
    pub(crate) origin: String,
}

impl IssueCommentsCursor {
    pub fn page(&self) -> u32 {
        self.page
    }

    pub fn per_page(&self) -> u32 {
        self.per_page
    }
}

/// One bounded page of Issue or PR activity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueCommentsPage {
    pub entries: Vec<TimelineEntry>,
    pub next: Option<IssueCommentsCursor>,
    pub page: u32,
}

/// Typed errors for Issue detail and comment reads.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum IssueDetailError {
    #[error(transparent)]
    GitHub(#[from] GitHubError),
    #[error("item is a pull request, not an issue")]
    NotAnIssue,
    #[error("issue was deleted or issues are disabled in this repository")]
    Gone,
    #[error("invalid {field}")]
    InvalidInput { field: &'static str },
    #[error("unexpected GitHub issue response: {message}")]
    InvalidResponse { message: String },
}

impl IssueDetailError {
    /// Confirmed resource absence (404 or 410 Gone).
    pub fn is_missing(&self) -> bool {
        matches!(self, Self::GitHub(GitHubError::NotFound) | Self::Gone)
    }

    /// Authorization, permission or stale-context loss: cached private data must not be retained.
    pub fn is_auth_or_permission(&self) -> bool {
        matches!(
            self,
            Self::GitHub(
                GitHubError::Unauthorized
                    | GitHubError::Forbidden
                    | GitHubError::SsoRequired { .. }
                    | GitHubError::StaleContext
            )
        )
    }

    /// A denial or changed resource identity invalidates the entire reading.
    pub(crate) fn invalidates_reading(&self) -> bool {
        self.is_missing() || self.is_auth_or_permission() || matches!(self, Self::NotAnIssue)
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::GitHub(GitHubError::Cancelled))
    }

    /// Errors where retaining an authorized cached snapshot with a retryable indicator is valid.
    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::GitHub(
                GitHubError::Network { .. }
                    | GitHubError::Timeout { .. }
                    | GitHubError::RateLimited { .. }
                    | GitHubError::UnexpectedStatus { .. }
            )
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locator_rejects_zero_and_normalizes_case() {
        assert!(matches!(
            IssueLocator::new("owner", "repo", 0),
            Err(IssueDetailError::InvalidInput {
                field: "issue number"
            })
        ));
        let a = IssueLocator::new("Owner", "Repo", 42).unwrap();
        let b = IssueLocator::new("owner", "repo", 42).unwrap();
        let c = IssueLocator::new("owner", "other", 42).unwrap();
        assert!(a.same_resource(&b));
        assert_eq!(a.normalized_key(), b.normalized_key());
        assert!(!a.same_resource(&c));
        assert_ne!(a.normalized_key(), c.normalized_key());
    }

    #[test]
    fn state_and_reason_preserve_unknown_honestly() {
        assert_eq!(IssueState::parse("open"), IssueState::Open);
        assert_eq!(IssueState::parse("CLOSED"), IssueState::Closed);
        assert_eq!(
            IssueState::parse("archived"),
            IssueState::Unknown("archived".into())
        );
        assert_eq!(IssueState::Unknown("x".into()).label(), "Unknown");
        assert_eq!(
            IssueStateReason::parse("not_planned"),
            IssueStateReason::NotPlanned
        );
        assert_eq!(IssueStateReason::NotPlanned.label(), Some("Not planned"));
        assert_eq!(IssueStateReason::Other("custom".into()).label(), None);
    }

    #[test]
    fn issue_author_bot_classification_prefers_upstream_type_and_keeps_legacy_fallback() {
        let graphql_bot = IssueAuthor {
            id: Some(199175422),
            login: "chatgpt-codex-connector".into(),
            avatar_url: None,
            is_bot: Some(true),
        };
        assert!(graphql_bot.is_bot());

        let human = IssueAuthor {
            id: Some(7),
            login: "octocat".into(),
            avatar_url: None,
            is_bot: Some(false),
        };
        assert!(!human.is_bot());

        let legacy_bot: IssueAuthor = serde_json::from_value(serde_json::json!({
            "id": 167837488,
            "login": "pkg-pr-new[bot]",
            "avatar_url": null
        }))
        .unwrap();
        assert_eq!(legacy_bot.is_bot, None);
        assert!(legacy_bot.is_bot());

        let legacy_human: IssueAuthor = serde_json::from_value(serde_json::json!({
            "id": 8,
            "login": "alice",
            "avatar_url": null
        }))
        .unwrap();
        assert_eq!(legacy_human.is_bot, None);
        assert!(!legacy_human.is_bot());
    }

    #[test]
    fn planning_status_classifies_all_seven_github_statuses_and_unknown() {
        let cases = [
            (
                "Backlog",
                "backlog",
                PlanningStatusKind::Backlog,
                false,
                true,
            ),
            ("Todo", "planned", PlanningStatusKind::Todo, true, true),
            (
                "In progress",
                "started",
                PlanningStatusKind::InProgress,
                true,
                true,
            ),
            (
                "In review",
                "started",
                PlanningStatusKind::InReview,
                true,
                true,
            ),
            ("Done", "completed", PlanningStatusKind::Done, false, false),
            (
                "Not planned",
                "not_planned",
                PlanningStatusKind::NotPlanned,
                false,
                false,
            ),
            (
                "Duplicate",
                "duplicate",
                PlanningStatusKind::Duplicate,
                false,
                false,
            ),
            (
                "Custom",
                "future_cat",
                PlanningStatusKind::Other,
                false,
                false,
            ),
        ];
        for (name, category, expected_kind, expected_active, expected_open) in cases {
            let status = PlanningStatus {
                id: Some(format!("IS_{name}")),
                rest_id: None,
                name: name.into(),
                category: PlanningStatusCategory::parse(category),
            };
            assert_eq!(status.kind(), expected_kind, "status {name}");
            assert_eq!(status.is_active(), expected_active, "active {name}");
            assert_eq!(status.is_open(), expected_open, "open {name}");
        }
    }

    #[test]
    fn duplicate_target_parser_handles_local_cross_repo_url_and_rejects_self() {
        let current = IssueLocator::new("octo", "app", 42).unwrap();
        assert_eq!(
            parse_duplicate_target("#10", &current).unwrap(),
            IssueLocator::new("octo", "app", 10).unwrap()
        );
        assert_eq!(
            parse_duplicate_target("15", &current).unwrap(),
            IssueLocator::new("octo", "app", 15).unwrap()
        );
        assert_eq!(
            parse_duplicate_target("other/repo#9", &current).unwrap(),
            IssueLocator::new("other", "repo", 9).unwrap()
        );
        assert_eq!(
            parse_duplicate_target("https://github.com/other/repo/issues/7", &current).unwrap(),
            IssueLocator::new("other", "repo", 7).unwrap()
        );
        assert_eq!(
            parse_duplicate_target("#42", &current),
            Err(DuplicateTargetError::SelfDuplicate)
        );
        assert_eq!(
            parse_duplicate_target("OCTO/APP#42", &current),
            Err(DuplicateTargetError::SelfDuplicate)
        );
        assert_eq!(
            parse_duplicate_target("   ", &current),
            Err(DuplicateTargetError::Empty)
        );
        assert_eq!(
            parse_duplicate_target("not-a-ref", &current),
            Err(DuplicateTargetError::InvalidFormat)
        );
        assert_eq!(
            parse_duplicate_target("https://github.com/other/repo/pull/7", &current),
            Err(DuplicateTargetError::InvalidFormat)
        );
    }

    #[test]
    fn status_capabilities_enforce_close_and_reopen_permissions() {
        let todo = PlanningStatus {
            id: Some("IS_todo".into()),
            rest_id: Some(3),
            name: "Todo".into(),
            category: PlanningStatusCategory::Planned,
        };
        let done = PlanningStatus {
            id: Some("IS_done".into()),
            rest_id: Some(5),
            name: "Done".into(),
            category: PlanningStatusCategory::Completed,
        };
        let not_planned = PlanningStatus {
            id: Some("IS_np".into()),
            rest_id: Some(6),
            name: "Not planned".into(),
            category: PlanningStatusCategory::NotPlanned,
        };
        let caps = IssueStatusCapabilities {
            issue_node_id: Some("I_1".into()),
            viewer_can_set_status: true,
            viewer_can_close: false,
            viewer_can_reopen: false,
            available_statuses: vec![todo.clone(), done.clone(), not_planned.clone()],
        };
        assert!(caps.can_edit());
        assert!(caps.can_select(&IssueState::Open, None, &todo));
        assert!(!caps.can_select(&IssueState::Open, None, &done));
        assert!(!caps.can_select(&IssueState::Closed, Some(&done), &todo));
        assert!(!caps.can_select(&IssueState::Closed, Some(&done), &not_planned));
        assert!(caps.can_select(&IssueState::Closed, Some(&done), &done));

        let read_only = IssueStatusCapabilities {
            viewer_can_set_status: false,
            ..caps
        };
        assert!(!read_only.can_edit());
        assert!(!read_only.can_select(&IssueState::Open, None, &todo));
    }
}
