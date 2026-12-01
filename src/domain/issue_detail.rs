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

/// Single read-only GitHub Issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueDetail {
    pub id: u64,
    pub number: u64,
    pub repository: RepositoryLocator,
    pub title: String,
    pub state: IssueState,
    pub state_reason: Option<IssueStateReason>,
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
}
