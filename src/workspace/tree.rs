//! Pure two-level tree projection of the active workspace's open sessions.
//!
//! Level 0 holds standalone pages (`Home`, `Profile`, `UserProfile`, `Settings`, `Notifications`,
//! global `Issues`, global `PullRequests`) alongside repository groups (`owner/repo`). Distinct
//! repositories from the same owner are sibling groups — there is no owner grouping level and no
//! directory level. Level 1 holds only the repository's actual open child tabs (`Issue` and
//! `PullRequest`), flat and in their exact relative order from the top tab strip.
//!
//! Root items are ordered by the earliest member's position in `workspace.sessions()`. File
//! selection inside a repository page does not create a tab and never appears here.

use std::collections::HashMap;

use super::{Route, Session, TabId};

/// Canonical case-insensitive identity of a repository group in the workspace tree.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepoGroupKey {
    pub namespace: String,
    pub name: String,
}

impl RepoGroupKey {
    pub fn new(namespace: &str, name: &str) -> Self {
        Self {
            namespace: namespace.to_ascii_lowercase(),
            name: name.to_ascii_lowercase(),
        }
    }

    /// Returns the parent repository group key when `route` is a child tab (`Issue` or
    /// `PullRequest`) nested under a repository group.
    pub fn parent_of_child(route: &Route) -> Option<Self> {
        match route {
            Route::Issue {
                namespace, name, ..
            }
            | Route::PullRequest {
                namespace, name, ..
            } => Some(Self::new(namespace, name)),
            _ => None,
        }
    }
}

/// One repository group in the root level of the workspace tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoGroup {
    pub key: RepoGroupKey,
    /// Full `owner/repo` label preserving the casing of its earliest member.
    pub label: String,
    /// The real repository tab, when open. Clicking the repository name selects this tab; when
    /// `None`, the row acts only as a collapsible group for its open Issue/PR children.
    pub repo_tab: Option<TabId>,
    /// Open Issue/PR child tabs belonging to this repository, in top-strip relative order.
    pub children: Vec<TabId>,
}

/// One root-level entry in the two-level workspace tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeNode {
    Standalone(TabId),
    RepoGroup(RepoGroup),
}

/// Projects the active workspace's open sessions into the two-level tree.
///
/// Never performs I/O, never mutates the workspace, and preserves exact top-strip relative order
/// both for root entries (ordered by earliest member) and for children within each repository.
pub fn project_workspace_tree(sessions: &[Session]) -> Vec<TreeNode> {
    let mut nodes: Vec<TreeNode> = Vec::new();
    let mut group_indices: HashMap<RepoGroupKey, usize> = HashMap::new();

    for session in sessions {
        let id = session.id();
        match session.route() {
            Route::Repository { namespace, name } => {
                let key = RepoGroupKey::new(namespace, name);
                if let Some(&index) = group_indices.get(&key) {
                    if let TreeNode::RepoGroup(group) = &mut nodes[index] {
                        group.repo_tab = Some(id);
                    }
                } else {
                    let index = nodes.len();
                    group_indices.insert(key.clone(), index);
                    nodes.push(TreeNode::RepoGroup(RepoGroup {
                        key,
                        label: format!("{namespace}/{name}"),
                        repo_tab: Some(id),
                        children: Vec::new(),
                    }));
                }
            }
            Route::Issue {
                namespace, name, ..
            }
            | Route::PullRequest {
                namespace, name, ..
            } => {
                let key = RepoGroupKey::new(namespace, name);
                if let Some(&index) = group_indices.get(&key) {
                    if let TreeNode::RepoGroup(group) = &mut nodes[index] {
                        group.children.push(id);
                    }
                } else {
                    let index = nodes.len();
                    group_indices.insert(key.clone(), index);
                    nodes.push(TreeNode::RepoGroup(RepoGroup {
                        key,
                        label: format!("{namespace}/{name}"),
                        repo_tab: None,
                        children: vec![id],
                    }));
                }
            }
            Route::Home
            | Route::Settings
            | Route::Profile
            | Route::UserProfile { .. }
            | Route::Notifications
            | Route::Issues
            | Route::PullRequests => {
                nodes.push(TreeNode::Standalone(id));
            }
        }
    }

    nodes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{AccountKey, HostId};
    use crate::workspace::{OpenResult, Sessions};

    fn open_id(result: OpenResult) -> TabId {
        match result {
            OpenResult::Opened(id) | OpenResult::Activated(id) => id,
        }
    }

    #[gpui::test]
    fn groups_two_repos_from_same_owner_as_siblings_with_flat_children_and_standalone_pages(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            let mut sessions = Sessions::new(cx);
            let home = sessions.active_id();
            let atlas_repo = open_id(sessions.open(
                Route::Repository {
                    namespace: "studio".into(),
                    name: "atlas".into(),
                },
                cx,
            ));
            let atlas_pr = open_id(sessions.open(
                Route::PullRequest {
                    namespace: "studio".into(),
                    name: "atlas".into(),
                    number: 24,
                },
                cx,
            ));
            let profile = open_id(sessions.open(Route::Profile, cx));
            let desk_issue = open_id(sessions.open(
                Route::Issue {
                    namespace: "studio".into(),
                    name: "desk".into(),
                    number: 8,
                },
                cx,
            ));
            let atlas_issue = open_id(sessions.open(
                Route::Issue {
                    namespace: "Studio".into(),
                    name: "Atlas".into(),
                    number: 12,
                },
                cx,
            ));
            let desk_repo = open_id(sessions.open(
                Route::Repository {
                    namespace: "studio".into(),
                    name: "desk".into(),
                },
                cx,
            ));

            // Selecting a file inside a repository session must not create a file node.
            if let Some(repo_state) = sessions.session_mut(atlas_repo)
                && let Some(repo_session) = repo_state.state_mut().repository.as_mut()
            {
                repo_session.file = Some("docs/README.md".into());
            }

            let tree = project_workspace_tree(sessions.sessions());
            assert_eq!(
                tree,
                vec![
                    TreeNode::Standalone(home),
                    TreeNode::RepoGroup(RepoGroup {
                        key: RepoGroupKey::new("studio", "atlas"),
                        label: "studio/atlas".into(),
                        repo_tab: Some(atlas_repo),
                        children: vec![atlas_pr, atlas_issue],
                    }),
                    TreeNode::Standalone(profile),
                    TreeNode::RepoGroup(RepoGroup {
                        key: RepoGroupKey::new("studio", "desk"),
                        label: "studio/desk".into(),
                        repo_tab: Some(desk_repo),
                        children: vec![desk_issue],
                    }),
                ]
            );
        });
    }

    #[gpui::test]
    fn preserves_relative_order_on_reorder_and_handles_group_without_repo_tab(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            let mut sessions = Sessions::new(cx);
            let home = sessions.active_id();
            let issue_1 = open_id(sessions.open(
                Route::Issue {
                    namespace: "team".into(),
                    name: "desk".into(),
                    number: 1,
                },
                cx,
            ));
            let pr_2 = open_id(sessions.open(
                Route::PullRequest {
                    namespace: "team".into(),
                    name: "desk".into(),
                    number: 2,
                },
                cx,
            ));
            let settings = open_id(sessions.open(Route::Settings, cx));

            // Group has no repo tab, only children.
            let tree = project_workspace_tree(sessions.sessions());
            assert_eq!(
                tree,
                vec![
                    TreeNode::Standalone(home),
                    TreeNode::RepoGroup(RepoGroup {
                        key: RepoGroupKey::new("team", "desk"),
                        label: "team/desk".into(),
                        repo_tab: None,
                        children: vec![issue_1, pr_2],
                    }),
                    TreeNode::Standalone(settings),
                ]
            );

            // Reorder pr_2 before issue_1 in top strip: child order updates to match.
            assert!(sessions.reorder(pr_2, 1));
            let tree = project_workspace_tree(sessions.sessions());
            assert_eq!(
                tree,
                vec![
                    TreeNode::Standalone(home),
                    TreeNode::RepoGroup(RepoGroup {
                        key: RepoGroupKey::new("team", "desk"),
                        label: "team/desk".into(),
                        repo_tab: None,
                        children: vec![pr_2, issue_1],
                    }),
                    TreeNode::Standalone(settings),
                ]
            );

            // Move settings before everything: group stays ordered by earliest member.
            assert!(sessions.reorder(settings, 0));
            let tree = project_workspace_tree(sessions.sessions());
            assert_eq!(
                tree,
                vec![
                    TreeNode::Standalone(settings),
                    TreeNode::Standalone(home),
                    TreeNode::RepoGroup(RepoGroup {
                        key: RepoGroupKey::new("team", "desk"),
                        label: "team/desk".into(),
                        repo_tab: None,
                        children: vec![pr_2, issue_1],
                    }),
                ]
            );

            // Close both children: group disappears completely.
            sessions.close(pr_2, cx);
            sessions.close(issue_1, cx);
            let tree = project_workspace_tree(sessions.sessions());
            assert_eq!(
                tree,
                vec![TreeNode::Standalone(settings), TreeNode::Standalone(home)]
            );
        });
    }

    #[gpui::test]
    fn switching_accounts_projects_only_active_workspace_with_distinct_ids(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            let mut sessions = Sessions::new(cx);
            let a = AccountKey::new(101, HostId::github());
            let b = AccountKey::new(202, HostId::github());

            sessions.show(Some(a.clone()), cx);
            let a_home = sessions.active_id();
            let a_repo = open_id(sessions.open(
                Route::Repository {
                    namespace: "org".into(),
                    name: "shared".into(),
                },
                cx,
            ));

            sessions.show(Some(b.clone()), cx);
            let b_home = sessions.active_id();
            let b_issue = open_id(sessions.open(
                Route::Issue {
                    namespace: "org".into(),
                    name: "shared".into(),
                    number: 7,
                },
                cx,
            ));

            assert_ne!(a_home, b_home);
            assert_ne!(a_repo, b_issue);

            let tree_b = project_workspace_tree(sessions.sessions());
            assert_eq!(
                tree_b,
                vec![
                    TreeNode::Standalone(b_home),
                    TreeNode::RepoGroup(RepoGroup {
                        key: RepoGroupKey::new("org", "shared"),
                        label: "org/shared".into(),
                        repo_tab: None,
                        children: vec![b_issue],
                    }),
                ]
            );

            sessions.show(Some(a), cx);
            let tree_a = project_workspace_tree(sessions.sessions());
            assert_eq!(
                tree_a,
                vec![
                    TreeNode::Standalone(a_home),
                    TreeNode::RepoGroup(RepoGroup {
                        key: RepoGroupKey::new("org", "shared"),
                        label: "org/shared".into(),
                        repo_tab: Some(a_repo),
                        children: vec![],
                    }),
                ]
            );
        });
    }
}
