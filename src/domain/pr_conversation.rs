//! PR Conversation read models. The base repository and number identify the resource.

use crate::domain::{
    error::GitHubError,
    issue_detail::{IssueAuthor, IssueLabel},
    repository::RepositoryLocator,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub repository: RepositoryLocator,
    number: i32,
}

impl Target {
    pub fn new(repository: RepositoryLocator, number: u64) -> Option<Self> {
        let number = i32::try_from(number).ok().filter(|number| *number > 0)?;
        Some(Self { repository, number })
    }

    pub fn number(&self) -> i32 {
        self.number
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum State {
    Open,
    Closed,
    Merged,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) enum SourceBranch {
    Present { repository: String },
    Deleted { repository: String },
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Conversation {
    pub target: Target,
    pub reading: ConversationReading,
}

impl std::ops::Deref for Conversation {
    type Target = ConversationReading;

    fn deref(&self) -> &Self::Target {
        &self.reading
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub(crate) struct ConversationReading {
    pub title: String,
    pub state: State,
    pub draft: bool,
    pub author: Option<String>,
    #[serde(default)]
    pub author_id: Option<u64>,
    #[serde(default)]
    pub author_avatar_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_is_bot: Option<bool>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub labels: Vec<IssueLabel>,
    #[serde(default)]
    pub comments_count: Option<u64>,
    #[serde(default)]
    pub changed_files: Option<u64>,
    #[serde(default)]
    pub additions: Option<u64>,
    #[serde(default)]
    pub deletions: Option<u64>,
    pub body: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "crate::domain::reactions::Reactions::is_empty"
    )]
    pub reactions: crate::domain::reactions::Reactions,
    pub base_branch: String,
    pub head_branch: String,
    pub source_branch: SourceBranch,
}

impl ConversationReading {
    pub fn issue_author(&self) -> Option<IssueAuthor> {
        let login = self.author.as_deref()?.trim();
        if login.is_empty() {
            return None;
        }
        Some(IssueAuthor {
            id: self.author_id,
            login: login.to_string(),
            avatar_url: self.author_avatar_url.clone(),
            is_bot: self.author_is_bot,
        })
    }
}

pub(crate) fn access_denied(error: &GitHubError) -> bool {
    matches!(
        error,
        GitHubError::Unauthorized
            | GitHubError::Forbidden
            | GitHubError::NotFound
            | GitHubError::SsoRequired { .. }
            | GitHubError::StaleContext
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_cached_reading_deserializes_with_defaults() {
        let legacy = serde_json::json!({
            "title": "Old cached PR",
            "state": "MERGED",
            "draft": false,
            "author": "alice",
            "body": "Hello",
            "base_branch": "main",
            "head_branch": "feat",
            "source_branch": { "Present": { "repository": "alice/demo" } }
        });
        let reading: ConversationReading = serde_json::from_value(legacy).unwrap();
        assert!(reading.reactions.is_empty());
        assert_eq!(reading.title, "Old cached PR");
        assert_eq!(reading.state, State::Merged);
        assert_eq!(reading.author_id, None);
        assert_eq!(reading.author_avatar_url, None);
        assert_eq!(reading.author_is_bot, None);
        assert_eq!(reading.created_at, None);
        assert!(reading.labels.is_empty());
        assert_eq!(reading.comments_count, None);
        assert_eq!(reading.changed_files, None);
        assert_eq!(reading.additions, None);
        assert_eq!(reading.deletions, None);
    }

    #[test]
    fn unknown_state_stays_unknown() {
        let state: State = serde_json::from_value(serde_json::json!("FUTURE_STATE")).unwrap();
        assert_eq!(state, State::Unknown);
    }
}
