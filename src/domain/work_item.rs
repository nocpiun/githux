//! Read-only global work lists. Query/cursor identities contain no credentials.
pub use crate::domain::home::HomePartialReason as PartialReason;
use crate::domain::home::{HomeError, Login};
pub type WorkItemError = HomeError;

/// Optional list metadata shared by Search, repository issues and repository pulls.
/// Missing fields in old snapshots remain unknown, including the comment count.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
pub struct RowMetadata {
    #[serde(default, rename = "user")]
    pub author: Option<RowAuthor>,
    #[serde(default)]
    pub labels: Option<Vec<RowLabel>>,
    #[serde(skip)]
    pub label_count: Option<u64>,
    #[serde(default)]
    pub comments: Option<u64>,
}

impl RowMetadata {
    pub fn author_login(&self) -> Option<&str> {
        self.author
            .as_ref()
            .map(|author| author.login.trim())
            .filter(|login| !login.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct RowAuthor {
    pub login: String,
}

/// Issue Type assigned by GitHub, independent of labels and planning status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IssueType {
    pub name: String,
    pub color: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct RowLabel {
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WorkItemKind {
    Issue,
    PullRequest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Relation {
    Assigned,
    Created,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StateFilter {
    Open,
    Closed,
    All,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemState {
    Open,
    Closed,
    Merged,
    Unknown,
}
impl ItemState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Closed => "Closed",
            Self::Merged => "Merged",
            Self::Unknown => "Unknown",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkItemQuery {
    pub kind: WorkItemKind,
    pub relation: Relation,
    pub state: StateFilter,
    login: Login,
}
impl WorkItemQuery {
    pub fn new(kind: WorkItemKind, login: Login) -> Self {
        Self {
            kind,
            relation: Relation::Assigned,
            state: StateFilter::Open,
            login,
        }
    }
    pub fn login(&self) -> &Login {
        &self.login
    }
    pub fn expression(&self) -> String {
        let kind = match self.kind {
            WorkItemKind::Issue => "issue",
            WorkItemKind::PullRequest => "pr",
        };
        let relation = match self.relation {
            Relation::Assigned => "assignee",
            Relation::Created => "author",
        };
        let state = match self.state {
            StateFilter::Open => " is:open",
            StateFilter::Closed => " is:closed",
            StateFilter::All => "",
        };
        format!("is:{kind} {relation}:{}{state}", self.login.as_str())
    }
}
/// A stable host + canonical locator, since Search does not return repo ids.
/// Never use a repository-local item number as a repository id.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WorkRepository {
    pub host: String,
    pub owner: String,
    pub name: String,
}
impl WorkRepository {
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkItem {
    pub id: u64,
    pub kind: WorkItemKind,
    pub number: u64,
    pub title: String,
    pub repository: WorkRepository,
    pub state: ItemState,
    pub updated_at: String,
    pub draft: bool,
    pub state_reason: Option<String>,
    pub merged_at: Option<String>,
    pub metadata: RowMetadata,
}
/// Constructed only by the adapter after validating a next link. Contains the
/// complete query identity; a subsequent page cannot adopt a different filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkItemCursor {
    pub(crate) query: WorkItemQuery,
    pub(crate) page: u32,
    pub(crate) per_page: u32,
    pub(crate) origin: String,
}
impl WorkItemCursor {
    pub(crate) fn for_page(&self, page: u32) -> Self {
        Self {
            page,
            ..self.clone()
        }
    }

    pub fn query(&self) -> &WorkItemQuery {
        &self.query
    }
    pub fn page(&self) -> u32 {
        self.page
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkItemPage {
    pub query: WorkItemQuery,
    pub page: u32,
    pub items: Vec<WorkItem>,
    pub total_count: u64,
    pub next: Option<WorkItemCursor>,
    pub last: Option<WorkItemCursor>,
    pub partial: Vec<PartialReason>,
    pub(crate) reusable: bool,
}
