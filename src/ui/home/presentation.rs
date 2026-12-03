use crate::domain::error::GitHubError;
use crate::domain::home::{
    FeedOutcome, FeedPartialReason, HomeError, HomePartialReason, HomeReadiness, HomeSearchOutcome,
};

pub(super) struct Summary {
    pub notice: Option<String>,
    pub retry: bool,
}

pub(super) fn home_summary(outcome: &HomeSearchOutcome) -> Summary {
    use HomePartialReason::*;

    let reasons = match &outcome.readiness {
        HomeReadiness::Complete => &[][..],
        HomeReadiness::Partial { reasons } => reasons.as_slice(),
    };
    let mut messages = Vec::new();
    let capped = outcome.total_count > 1000 || reasons.contains(&ResultLimit);
    let incomplete = outcome.incomplete_results || reasons.contains(&IncompleteResults);
    let retry = (incomplete && !capped)
        || reasons
            .iter()
            .any(|reason| matches!(reason, PageFailed { .. } | ParseFailed { .. }));
    if capped {
        messages.push(
            "GitHub Search shows up to 1,000 matches. Use a narrower search to find more."
                .to_string(),
        );
    }
    if incomplete {
        messages.push("Some matches may be missing.".to_string());
    }
    for reason in reasons {
        let message = match reason {
            PageFailed { .. } | ParseFailed { .. } => "A later page could not be read.".into(),
            PageLimit | EntryLimit | ResponseLimit => {
                "Open GitHub Search to see more matches.".into()
            }
            UntrustedPagination | InvalidPagination | PaginationCycle => {
                "The next page could not be read. Open GitHub Search to continue.".into()
            }
            SsoPartial { organizations } => sso_notice(organizations),
            ResultLimit | IncompleteResults => continue,
        };
        if !messages.contains(&message) {
            messages.push(message);
        }
    }
    Summary {
        notice: (!messages.is_empty()).then(|| messages.join(" ")),
        retry,
    }
}

pub(super) fn feed_summary(outcome: &FeedOutcome) -> Summary {
    use FeedPartialReason::*;

    let mut messages = Vec::new();
    let mut retry = false;
    for reason in outcome.readiness.reasons() {
        let message = match reason {
            PageFailed { .. } | ParseFailed { .. } => {
                retry = true;
                "Older activity could not be read.".into()
            }
            PageLimit | EntryLimit => {
                "GitHub Events covers up to 300 events from the last 30 days.".into()
            }
            ResponseLimit | UntrustedPagination | InvalidPagination | PaginationCycle => {
                "Older activity could not be loaded here. Check your feed on GitHub.".into()
            }
            SsoPartial { organizations } => sso_notice(organizations),
            FollowingIncomplete { .. } => {
                retry = true;
                "Some followed accounts could not be checked, so their activity may be missing."
                    .into()
            }
            AuthorUnresolved { .. } => {
                "Some contributions are missing because their authors could not be verified.".into()
            }
        };
        if !messages.contains(&message) {
            messages.push(message);
        }
    }
    Summary {
        notice: (!messages.is_empty()).then(|| messages.join(" ")),
        retry,
    }
}

fn sso_notice(organizations: &[String]) -> String {
    let names = organizations
        .iter()
        .take(5)
        .map(String::as_str)
        .collect::<Vec<_>>();
    if names.is_empty() {
        "Authorize your token for your organizations on GitHub, then refresh.".into()
    } else {
        format!(
            "Authorize your token for {} on GitHub, then refresh.",
            names.join(", ")
        )
    }
}

pub(super) fn error_message(error: &HomeError) -> String {
    match error {
        HomeError::GitHub(GitHubError::Unauthorized) => {
            "Authentication failed. The host should verify or replace this account's authorization."
                .to_string()
        }
        HomeError::GitHub(GitHubError::RateLimited { retry }) => match retry.seconds {
            Some(seconds) => format!(
                "GitHub rate limit reached. Retry after the host's cooldown (server hint: {seconds}s)."
            ),
            None => {
                "GitHub rate limit reached. Refresh when the host makes it available.".to_string()
            }
        },
        HomeError::GitHub(GitHubError::SsoRequired { .. }) => {
            "Organization SSO authorization is required.".to_string()
        }
        HomeError::GitHub(GitHubError::Forbidden) => {
            "The current authorization cannot access this resource.".to_string()
        }
        HomeError::GitHub(GitHubError::NotFound) => {
            "The resource was not found or is not visible to this account.".to_string()
        }
        HomeError::GitHub(GitHubError::Network { .. }) => {
            "The network request failed. This is not an empty activity result.".to_string()
        }
        HomeError::GitHub(GitHubError::Timeout { .. }) => {
            "The request timed out. No new result was verified.".to_string()
        }
        HomeError::GitHub(GitHubError::Cancelled) => "The request was cancelled.".to_string(),
        HomeError::GitHub(GitHubError::StaleContext) => {
            "The account authorization changed; this result was discarded.".to_string()
        }
        HomeError::GitHub(GitHubError::UnexpectedStatus { status }) => {
            format!("GitHub returned unexpected HTTP status {status}.")
        }
        HomeError::GitHub(GitHubError::Parse { .. }) | HomeError::InvalidResponse { .. } => {
            "The response could not be understood.".to_string()
        }
        HomeError::GitHub(GitHubError::ResponseTooLarge { .. })
        | HomeError::LimitExceeded { .. } => {
            "The response exceeded its configured limit.".to_string()
        }
        HomeError::GitHub(GitHubError::CredentialStore { .. }) => {
            "The host could not access the account credential.".to_string()
        }
        HomeError::InvalidInput { .. } => "The host supplied an invalid query.".to_string(),
    }
}
