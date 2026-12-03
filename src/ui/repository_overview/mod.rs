//! Reusable repository TOP information component for Releases, Contributors and Languages.
//!
//! The component renders only supplied observations. It never reads credentials, calls HTTP,
//! downloads assets, opens URLs or persists a cache. The host binds account, repository and
//! request generation in [`OverviewBinding`], applies each section's typed outcome through
//! [`RepositoryOverview::apply`], and handles the typed [`OverviewAction`]s.
//!
//! This module is not declared by the product `ui::mod` yet; the standalone example and test
//! target include it through `src/bin_support/repository_overview_modules.rs`. The module-level
//! `dead_code` allowance is scoped to that not-yet-wired boundary, as in `ui::reader`.

#![allow(dead_code)]

#[cfg(test)]
pub mod fixtures;
mod view;

#[cfg(test)]
mod tests;

pub use view::RepositoryOverview;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CommitSummary {
    Loading,
    Empty {
        cached: bool,
    },
    Unknown,
    Failed,
    Tip {
        count: Option<u32>,
        subject: String,
        cached: bool,
    },
}

impl CommitSummary {
    pub(crate) fn verified_count(&self) -> Option<u32> {
        match self {
            Self::Tip {
                count,
                cached: false,
                ..
            } => *count,
            _ => None,
        }
    }
}

use std::rc::Rc;

use crate::domain::account::AccountKey;
use crate::domain::repository::RepositoryIdentity;
use crate::domain::repository_extras::{
    ContributorsOutcome, ExtrasIncompleteReason, LanguagesOutcome, LatestReleaseOutcome,
    ReleaseSummaryOutcome, ReleasesOutcome,
};
use gpui::{App, Window};

/// One independently refreshing section of the TOP panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverviewSection {
    Releases,
    Contributors,
    Languages,
}

impl OverviewSection {
    pub fn id(self) -> &'static str {
        match self {
            Self::Releases => "releases",
            Self::Contributors => "contributors",
            Self::Languages => "languages",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Releases => "Releases",
            Self::Contributors => "Contributors",
            Self::Languages => "Languages",
        }
    }
}

/// Stable host binding for one repository overview request scope.
///
/// `generation` is the host's own request/page generation. The component rejects an update whose
/// binding does not exactly match the binding it is showing, so a response for another repository,
/// account or request generation cannot overwrite the current panel. The host must still verify
/// the service authorization context (`RepoService::is_current`) before applying a success or
/// error; this binding is not an authorization proof.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverviewBinding {
    pub account: AccountKey,
    pub repository: RepositoryIdentity,
    pub generation: u64,
}

impl OverviewBinding {
    pub fn new(account: AccountKey, repository: RepositoryIdentity, generation: u64) -> Self {
        Self {
            account,
            repository,
            generation,
        }
    }

    pub fn matches(&self, other: &Self) -> bool {
        self == other
    }
}

/// The Releases observations, kept separate because a 404 latest result is not a list result.
///
/// Exactly one of `list` and `summary` describes where the count came from: the full REST list
/// (which also carries every raw release) or the bounded metadata-only summary used when a full
/// release body exceeds the REST response bound. The summary names the authoritative count that
/// GitHub reports, so it is never rendered as `Partial` or as zero unless GitHub says zero.
///
/// `latest` is the exact GitHub latest response supplied by the host. The component never infers
/// latest by sorting the list. `latest_error` is set when the latest request failed while the list
/// observation is still usable; it does not erase the list. When a summary is present its own
/// `latest` wins: the summary answered the same question through one bounded request.
#[derive(Clone, Debug, PartialEq)]
pub struct ReleasesData {
    pub list: Option<ReleasesOutcome>,
    pub summary: Option<ReleaseSummaryOutcome>,
    pub latest: Option<LatestReleaseOutcome>,
    pub latest_error: Option<String>,
    pub historical: bool,
    pub latest_historical: bool,
    pub sync_label: Option<String>,
}

impl ReleasesData {
    pub fn new(list: ReleasesOutcome, latest: Option<LatestReleaseOutcome>) -> Self {
        Self {
            list: Some(list),
            summary: None,
            latest,
            latest_error: None,
            historical: false,
            latest_historical: false,
            sync_label: None,
        }
    }

    /// A metadata-only observation, used when the full list body exceeded the response bound.
    pub fn from_summary(summary: ReleaseSummaryOutcome) -> Self {
        Self {
            list: None,
            summary: Some(summary),
            latest: None,
            latest_error: None,
            historical: false,
            latest_historical: false,
            sync_label: None,
        }
    }

    pub fn with_latest_error(list: ReleasesOutcome, latest_error: impl Into<String>) -> Self {
        Self {
            list: Some(list),
            summary: None,
            latest: None,
            latest_error: Some(latest_error.into()),
            historical: false,
            latest_historical: false,
            sync_label: None,
        }
    }

    /// The repository these observations belong to, whichever source produced them.
    pub fn repository(&self) -> Option<&RepositoryIdentity> {
        self.summary
            .as_ref()
            .map(|summary| &summary.repository)
            .or_else(|| self.list.as_ref().map(|list| &list.repository))
            .or_else(|| self.latest.as_ref().map(|latest| &latest.repository))
    }

    /// The authoritative release count, or `None` when this observation cannot claim one.
    ///
    /// A summary count is GitHub's own total for the visible set. A REST list count is only the
    /// number of entries actually read, so it is reported only for a complete observation.
    pub fn release_count(&self) -> Option<u64> {
        if let Some(summary) = &self.summary {
            return Some(summary.total_count);
        }
        self.list
            .as_ref()
            .filter(|list| {
                list.completeness == crate::domain::repository_extras::ExtrasCompleteness::Complete
            })
            .map(|list| list.releases.len() as u64)
    }

    pub fn with_provenance(
        mut self,
        historical: bool,
        latest_historical: bool,
        sync_label: Option<String>,
    ) -> Self {
        self.historical = historical;
        self.latest_historical = latest_historical;
        self.sync_label = sync_label;
        self
    }
}

/// One section's independent state.
///
/// `T` is the typed domain observation (`ReleasesData`, `ContributorsOutcome`,
/// `LanguagesOutcome`). `P` is the typed partial reason carried alongside the still-usable value.
#[derive(Clone, Debug, PartialEq)]
pub enum SectionState<T, P> {
    Idle,
    Loading,
    Ready(T),
    Historical {
        value: T,
        sync_label: Option<String>,
        reason: Option<P>,
    },
    Partial {
        value: T,
        reason: P,
    },
    Error {
        message: String,
    },
    /// A read that cannot succeed by repeating the same request: a response larger
    /// than the fixed safety bound, or an answer the client could not read. It is an
    /// unknown observation, never a zero or an empty result, and it offers no retry.
    /// The message explains what happened and the useful next step instead of
    /// exposing implementation limits.
    Unavailable {
        message: String,
    },
    /// An authoritative refusal: rejected credential, missing permission or a
    /// repository this account cannot see. Unlike a transient failure this must
    /// replace any previously retained value, because that value describes content
    /// the account was just denied.
    Denied {
        message: String,
    },
}

impl<T, P> SectionState<T, P> {
    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Ready(value) | Self::Historical { value, .. } | Self::Partial { value, .. } => {
                Some(value)
            }
            _ => None,
        }
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Error { message } => Some(message),
            _ => None,
        }
    }

    /// Any failed read, whether or not repeating it could help.
    pub fn failure(&self) -> Option<&str> {
        match self {
            Self::Error { message } | Self::Unavailable { message } | Self::Denied { message } => {
                Some(message)
            }
            _ => None,
        }
    }

    /// A failure that a retry cannot resolve.
    pub fn is_unavailable(&self) -> bool {
        matches!(self, Self::Unavailable { .. })
    }

    /// An authoritative refusal that must not keep an older value on screen.
    pub fn is_denied(&self) -> bool {
        matches!(self, Self::Denied { .. })
    }

    pub fn is_loading(&self) -> bool {
        matches!(self, Self::Loading)
    }

    pub fn is_partial(&self) -> bool {
        matches!(
            self,
            Self::Partial { .. }
                | Self::Historical {
                    reason: Some(_),
                    ..
                }
        )
    }

    pub fn is_historical(&self) -> bool {
        matches!(self, Self::Historical { .. })
    }

    pub fn sync_label(&self) -> Option<&str> {
        match self {
            Self::Historical { sync_label, .. } => sync_label.as_deref(),
            _ => None,
        }
    }
}

pub type ReleasesState = SectionState<ReleasesData, Vec<ExtrasIncompleteReason>>;
pub type LatestReleaseState = SectionState<LatestReleaseOutcome, String>;
pub type ContributorsState = SectionState<ContributorsOutcome, Vec<ExtrasIncompleteReason>>;
pub type LanguagesState = SectionState<LanguagesOutcome, String>;

/// A typed section update. The host applies it with the captured request binding.
///
/// The Releases variant is naturally the largest because it carries both the list and the latest
/// observation. Boxing it would make the common host call noisier, so the size difference is
/// allowed here rather than hidden in the call sites.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum OverviewUpdate {
    Releases(ReleasesState),
    LatestRelease(LatestReleaseState),
    Contributors(ContributorsState),
    Languages(LanguagesState),
}

impl OverviewUpdate {
    pub(crate) fn index(&self) -> usize {
        match self {
            Self::Releases(_) => 0,
            Self::LatestRelease(_) => 1,
            Self::Contributors(_) => 2,
            Self::Languages(_) => 3,
        }
    }
    pub(crate) fn has_error(&self) -> bool {
        match self {
            Self::Releases(s) => s.failure().is_some(),
            Self::LatestRelease(s) => s.failure().is_some(),
            Self::Contributors(s) => s.failure().is_some(),
            Self::Languages(s) => s.failure().is_some(),
        }
    }
    /// A failure that repeating the same request cannot resolve.
    pub(crate) fn is_unavailable(&self) -> bool {
        match self {
            Self::Releases(s) => s.is_unavailable(),
            Self::LatestRelease(s) => s.is_unavailable(),
            Self::Contributors(s) => s.is_unavailable(),
            Self::Languages(s) => s.is_unavailable(),
        }
    }
    pub(crate) fn is_denied(&self) -> bool {
        match self {
            Self::Releases(s) => s.is_denied(),
            Self::LatestRelease(s) => s.is_denied(),
            Self::Contributors(s) => s.is_denied(),
            Self::Languages(s) => s.is_denied(),
        }
    }
    pub(crate) fn is_historical(&self) -> bool {
        match self {
            Self::Releases(s) => s.is_historical(),
            Self::LatestRelease(s) => s.is_historical(),
            Self::Contributors(s) => s.is_historical(),
            Self::Languages(s) => s.is_historical(),
        }
    }
}

/// A typed user action. The component never opens a URL, downloads an asset or refreshes by itself.
#[derive(Clone, Debug, PartialEq)]
pub enum OverviewAction {
    OpenCommits {
        binding: OverviewBinding,
    },
    Refresh {
        binding: OverviewBinding,
        section: OverviewSection,
    },
    OpenRelease {
        binding: OverviewBinding,
        release_id: u64,
        tag_name: String,
        html_url: Option<String>,
    },
    OpenContributor {
        binding: OverviewBinding,
        login: Option<String>,
        html_url: Option<String>,
    },
}

/// The component's action sink. The host decides whether a refresh is allowed and what an
/// external URL means.
pub type OnAction = Rc<dyn Fn(OverviewAction, &mut Window, &mut App) + 'static>;
