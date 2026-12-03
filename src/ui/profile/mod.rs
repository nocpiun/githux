//! Reusable Profile Overview presentation.
//!
//! The host supplies already-read public profile data, prepared same-name
//! repository README content and an explicit validated contribution interval.
//! This module performs no I/O, authorization inference, avatar fetching,
//! README discovery or date defaulting. Fixture scenarios live only in the
//! standalone example/test assembly.

#![allow(dead_code)] // The future Shell adapter owns mounting this component.

mod header;
mod heatmap;
mod model;
mod owned_repositories;
mod render;
mod view;

#[cfg(test)]
mod tests;

// These presentation helpers are consumed by the standalone Profile assembly and its tests. The
// Shell mounts the same `ProfileView`; this allowance does not cover page or loading logic.
#[allow(unused_imports)]
pub use heatmap::{CellLevel, DayPresentation, HeatmapPresentation, heatmap_presentation};
#[allow(unused_imports)]
pub use model::{
    PresentationError, ProfileBinding, ProfileProvenance, ProfileRequest, ProfileTarget,
    RepositoryPresentation, RepositoryTarget, SectionState, repository_presentation,
};

pub use view::ProfileView;

#[allow(unused_imports)]
pub(crate) use owned_repositories::OwnedRepositoriesContent;

use crate::ui::reader::ReaderAction;

/// User intent only. The host decides whether and how to navigate/open a URL.
/// The request key identifies the binding that produced the action, allowing a
/// host to reject an event from a stale page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileAction {
    pub request: ProfileRequest,
    pub kind: ProfileActionKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileActionKind {
    Profile,
    Repository(RepositoryTarget),
    ExternalLink { url: String },
    Readme(ReaderAction),
    RetryBasic,
    RetryRepositories,
    RetryContributions,
    RetryReadme,
    ShowOwnedRepositories,
    LoadMoreOwnedRepositories,
    RefreshOwnedRepositories,
    OpenOwnedRepository(RepositoryTarget),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProfileSection {
    Basic,
    Repositories,
    Contributions,
    Readme,
}

impl ProfileSection {
    pub(crate) fn retry_action(self) -> ProfileActionKind {
        match self {
            Self::Basic => ProfileActionKind::RetryBasic,
            Self::Repositories => ProfileActionKind::RetryRepositories,
            Self::Contributions => ProfileActionKind::RetryContributions,
            Self::Readme => ProfileActionKind::RetryReadme,
        }
    }

    pub(crate) fn index(self) -> usize {
        match self {
            Self::Basic => 0,
            Self::Repositories => 1,
            Self::Contributions => 2,
            Self::Readme => 3,
        }
    }
}
