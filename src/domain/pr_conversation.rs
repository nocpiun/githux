//! PR Conversation read models. The base repository and number identify the resource.

use crate::domain::{
    error::GitHubError,
    issue_detail::{
        IssueAuthor, IssueLabel, TimelineEntry, TimelineEvent, TimelineEventIdentity,
        TimelineEventObject,
    },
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_commit_oid: Option<String>,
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
    /// Project the PR lifecycle in REST source order across assembled pages.
    /// A reopen or the first close after a merge ends that merge's pending close.
    pub(crate) fn visible_activity<'a>(
        &'a self,
        activity: &'a [TimelineEntry],
    ) -> impl Iterator<Item = &'a TimelineEntry> {
        let mut pending_merge = None;
        activity.iter().filter(move |entry| {
            let TimelineEntry::Event(event) = entry else {
                return true;
            };
            if self.state != State::Merged {
                return true;
            }
            match event.kind.as_str() {
                "merged" => {
                    pending_merge = self.matches_merge_identity(event).then_some(event);
                }
                "opened" | "reopened" => pending_merge = None,
                "closed" => {
                    return !pending_merge
                        .take()
                        .is_some_and(|merge| is_implicit_merge_close(event, merge));
                }
                _ => {}
            }
            true
        })
    }

    fn matches_merge_identity(&self, event: &TimelineEvent) -> bool {
        match (self.merge_commit_oid.as_deref(), event.object.as_deref()) {
            (Some(expected), Some(TimelineEventObject::CommitReference { oid, .. })) => {
                expected.eq_ignore_ascii_case(oid)
            }
            (_, Some(TimelineEventObject::CommitReference { .. })) => true,
            _ => matches!(event.identity, TimelineEventIdentity::Upstream(_)),
        }
    }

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

fn is_implicit_merge_close(close: &TimelineEvent, merge: &TimelineEvent) -> bool {
    if close.state_reason.is_some() || close.object.is_some() {
        return false;
    }
    let (Some(close_actor), Some(merge_actor)) = (&close.actor, &merge.actor) else {
        return false;
    };
    match (close_actor.id, merge_actor.id) {
        (Some(close_id), Some(merge_id)) => close_id == merge_id,
        (None, None) => close_actor.login.eq_ignore_ascii_case(&merge_actor.login),
        _ => false,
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

    use crate::domain::issue_detail::IssueStateReason;

    const MERGE_OID: &str = "72e861d50eee5b205bd2a4a10da2dc621e3422e4";

    fn legacy_reading() -> ConversationReading {
        serde_json::from_value(serde_json::json!({
            "title": "Old cached PR",
            "state": "MERGED",
            "draft": false,
            "author": "alice",
            "body": "Hello",
            "base_branch": "main",
            "head_branch": "feat",
            "source_branch": { "Present": { "repository": "alice/demo" } }
        }))
        .unwrap()
    }

    #[test]
    fn legacy_cached_reading_deserializes_with_defaults() {
        let reading = legacy_reading();
        assert!(reading.reactions.is_empty());
        assert_eq!(reading.title, "Old cached PR");
        assert_eq!(reading.state, State::Merged);
        assert_eq!(reading.merge_commit_oid, None);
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

    fn event(id: &str, kind: &str, occurred_at: &str) -> TimelineEvent {
        TimelineEvent {
            identity: TimelineEventIdentity::Upstream(id.into()),
            kind: kind.into(),
            actor: Some(IssueAuthor {
                id: Some(42),
                login: "alex".into(),
                avatar_url: None,
                is_bot: None,
            }),
            actor_name: None,
            occurred_at: Some(occurred_at.into()),
            detail: None,
            object: None,
            review_state: None,
            state_reason: None,
            body: None,
            reactions: Default::default(),
            commit: None,
            cross_reference: None,
        }
    }

    fn commit_reference(oid: &str) -> Box<TimelineEventObject> {
        Box::new(TimelineEventObject::CommitReference {
            oid: oid.into(),
            url: None,
        })
    }

    #[test]
    fn timeline_matches_delayed_implicit_close_across_other_activity() {
        let mut reading = legacy_reading();
        let mut merge = event("merge", "merged", "2026-12-01T23:23:56Z");
        merge.object = Some(commit_reference(MERGE_OID));
        let activity = [
            TimelineEntry::Event(merge),
            TimelineEntry::Event(event("branch", "head_ref_deleted", "2026-12-01T23:24:37Z")),
            TimelineEntry::Event(event("implicit", "closed", "2026-12-01T23:25:07Z")),
            TimelineEntry::Event(event("separate", "closed", "2026-12-01T23:25:08Z")),
        ];
        let expected = [&activity[0], &activity[1], &activity[3]];
        // A legacy cached summary has no merge OID, but the timeline still identifies the merge.
        assert_eq!(
            reading.visible_activity(&activity).collect::<Vec<_>>(),
            expected
        );
        reading.merge_commit_oid = Some(MERGE_OID.into());
        assert_eq!(
            reading.visible_activity(&activity).collect::<Vec<_>>(),
            expected
        );
        reading.merge_commit_oid = Some("1".repeat(40));
        assert!(reading.visible_activity(&activity).eq(&activity));
        reading.merge_commit_oid = Some(MERGE_OID.into());
        reading.state = State::Closed;
        assert!(reading.visible_activity(&activity).eq(&activity));
    }

    #[test]
    fn timeline_keeps_manual_closes_after_reopening_and_independent_closes() {
        let reading = legacy_reading();
        let merge = TimelineEntry::Event(event("merge", "merged", "2026-12-01T23:23:56Z"));
        let reopen = TimelineEntry::Event(event("reopen", "reopened", "2026-12-01T23:23:57Z"));
        let close = event("close", "closed", "2026-12-01T23:25:07Z");
        let activity = [merge.clone(), reopen, TimelineEntry::Event(close.clone())];
        assert!(reading.visible_activity(&activity).eq(&activity));

        let mut another_actor = close.clone();
        another_actor.actor.as_mut().unwrap().id = Some(43);
        let mut reason = close.clone();
        reason.state_reason = Some(IssueStateReason::Completed);
        let mut referenced = close;
        referenced.object = Some(commit_reference(&"1".repeat(40)));
        for close in [another_actor, reason, referenced] {
            let activity = [merge.clone(), TimelineEntry::Event(close)];
            assert!(reading.visible_activity(&activity).eq(&activity));
        }
    }

    #[test]
    fn unknown_state_stays_unknown() {
        let state: State = serde_json::from_value(serde_json::json!("FUTURE_STATE")).unwrap();
        assert_eq!(state, State::Unknown);
    }
}
