use super::*;
use crate::domain::repository_extras::{
    LatestReleaseOutcome, Release, ReleasePage, ReleasesOutcome,
};

fn parse_page(raw: Vec<serde_json::Value>) -> Result<Vec<Release>, RepositoryExtrasError> {
    raw.into_iter().map(Release::from_json).collect()
}

/// Observe all visible releases within the configured page/entry/body limits.
/// Draft/prerelease values and visibility are supplied by GitHub; no local
/// filtering or asset download occurs.
pub async fn fetch_releases(
    client: &GitHubClient,
    token: &Pat,
    repository: &RepositoryIdentity,
    limits: &RepositoryExtrasLimits,
    cancel: CancellationToken,
) -> Result<ReleasesOutcome, RepositoryExtrasError> {
    limits.validate()?;
    let mut url = endpoint(client, repository.locator(), &["releases"])?;
    url.query_pairs_mut()
        .append_pair("per_page", &limits.per_page.to_string());
    // Only Releases adopts GitHub's canonical `/repositories/{id}/releases`
    // continuation; Contributors/Packages keep their current path rule.
    let continuation_paths = canonical_continuation_path(client, repository.id(), &["releases"])
        .into_iter()
        .collect();
    let outcome = paginated(
        client,
        token,
        Pagination {
            url,
            limits,
            cancel,
            allow_no_content: false,
            continuation_paths,
        },
        parse_page,
        |items, page| items.append(page),
    )
    .await?;
    let PageOutcome::Content(releases, completeness, page_metadata) = outcome else {
        return Err(RepositoryExtrasError::InvalidResponse {
            message: "unexpected no-content releases response",
        });
    };
    Ok(ReleasesOutcome {
        repository: repository.clone(),
        releases,
        completeness,
        page_metadata,
    })
}

/// Read one page. A next link can advance only this repository's release list by one page.
pub async fn fetch_release_page(
    client: &GitHubClient,
    token: &Pat,
    repository: &RepositoryIdentity,
    page: u32,
    limits: &RepositoryExtrasLimits,
    cancel: CancellationToken,
) -> Result<ReleasePage, RepositoryExtrasError> {
    limits.validate()?;
    let mut url = endpoint(client, repository.locator(), &["releases"])?;
    let named_path = url.path().to_string();
    let canonical_path = canonical_continuation_path(client, repository.id(), &["releases"]);
    if page > 1
        && let Some(path) = &canonical_path
    {
        url.set_path(path);
    }
    url.query_pairs_mut()
        .append_pair("per_page", &limits.per_page.to_string());
    if page > 1 {
        url.query_pairs_mut().append_pair("page", &page.to_string());
    }
    let request = request(client, token, &url, None)?;
    let response = execute(client, request, limits, cancel).await?;
    if let Some(error) = classify_status(&response) {
        return Err(error.into());
    }
    if response.status != 200 {
        return Err(GitHubError::UnexpectedStatus {
            status: response.status,
        }
        .into());
    }
    let mut releases = parse_page(serde_json::from_str(&response.body).map_err(|_| {
        RepositoryExtrasError::InvalidResponse {
            message: "expected a JSON release array",
        }
    })?)?;
    let mut reasons = Vec::new();
    if let Some(organizations) = parse_sso_header(response.header("x-github-sso")) {
        reasons.push(ExtrasIncompleteReason::SsoPartial { organizations });
    }
    let mut next = None;
    let link = response.header("link");
    if let Some(target) = parse_link_next(link) {
        let parsed = Url::parse(&target).ok();
        if !client.url_is_trusted(&target) {
            reasons.push(ExtrasIncompleteReason::UntrustedPagination);
        } else if let Some(parsed) = parsed
            && (parsed.path() == named_path || canonical_path.as_deref() == Some(parsed.path()))
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.fragment().is_none()
            && let Some(number) = release_page_number(&parsed, limits.per_page)
            && page.checked_add(1) == Some(number)
        {
            next = Some(number);
        } else {
            reasons.push(ExtrasIncompleteReason::InvalidPagination);
        }
    } else if link.is_some_and(|value| !value.trim().is_empty() && !valid_terminal_links(value)) {
        reasons.push(ExtrasIncompleteReason::InvalidPagination);
    }
    if releases.len() > limits.per_page {
        releases.truncate(limits.per_page);
        reasons.push(ExtrasIncompleteReason::EntryLimit {
            limit: limits.per_page,
        });
    }
    if !reasons.is_empty() {
        next = None;
    }
    Ok(ReleasePage {
        releases,
        next,
        completeness: ExtrasCompleteness::from_reasons(reasons),
    })
}

fn release_page_number(url: &Url, per_page: usize) -> Option<u32> {
    let mut page = None;
    let mut has_size = false;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "page" if page.is_none() => page = Some(value.parse().ok()?),
            "per_page" if !has_size && value.parse::<usize>().ok() == Some(per_page) => {
                has_size = true
            }
            _ => return None,
        }
    }
    page
}

/// Read GitHub's latest published full release. A 404 is deliberately ambiguous
/// between no qualifying visible release and an invisible release/repository.
pub async fn fetch_latest_release(
    client: &GitHubClient,
    token: &Pat,
    repository: &RepositoryIdentity,
    limits: &RepositoryExtrasLimits,
    conditional: Option<&ResponseMetadata>,
    cancel: CancellationToken,
) -> Result<LatestReleaseOutcome, RepositoryExtrasError> {
    limits.validate()?;
    let url = endpoint(client, repository.locator(), &["releases", "latest"])?;
    let (release, metadata) =
        read_release(client, token, url, limits, conditional, cancel, None).await?;
    Ok(LatestReleaseOutcome {
        repository: repository.clone(),
        release,
        metadata,
    })
}

/// Reads one specific version when it falls outside the bounded list observation.
pub async fn fetch_release(
    client: &GitHubClient,
    token: &Pat,
    repository: &RepositoryIdentity,
    id: u64,
    limits: &RepositoryExtrasLimits,
    cancel: CancellationToken,
) -> Result<Release, RepositoryExtrasError> {
    limits.validate()?;
    let url = endpoint(client, repository.locator(), &["releases", &id.to_string()])?;
    let (release, _) = read_release(client, token, url, limits, None, cancel, Some(id)).await?;
    release.ok_or(RepositoryExtrasError::GitHub(GitHubError::NotFound))
}

async fn read_release(
    client: &GitHubClient,
    token: &Pat,
    url: Url,
    limits: &RepositoryExtrasLimits,
    conditional: Option<&ResponseMetadata>,
    cancel: CancellationToken,
    expected_id: Option<u64>,
) -> Result<(Option<Release>, ResponseMetadata), RepositoryExtrasError> {
    let request = request(client, token, &url, conditional)?;
    let response = execute(client, request, limits, cancel.clone()).await?;
    let metadata = metadata(&response);
    if response.status == 404 && expected_id.is_none() {
        return Ok((None, metadata));
    }
    if response.status == 304 && conditional.is_some() {
        return Err(RepositoryExtrasError::InvalidResponse {
            message: "not-modified latest release requires a data-layer cached value",
        });
    }
    if let Some(error) = classify_status(&response) {
        return Err(error.into());
    }
    if response.status != 200 {
        return Err(GitHubError::UnexpectedStatus {
            status: response.status,
        }
        .into());
    }
    if parse_sso_header(response.header("x-github-sso")).is_some() {
        return Err(RepositoryExtrasError::Repository(
            RepositoryError::SsoPartial {
                organizations: parse_sso_header(response.header("x-github-sso"))
                    .unwrap_or_default(),
            },
        ));
    }
    let release: Release = serde_json::from_str::<serde_json::Value>(&response.body)
        .map_err(|_| RepositoryExtrasError::InvalidResponse {
            message: "invalid latest release JSON",
        })
        .and_then(Release::from_json)?;
    if cancel.is_cancelled() {
        return Err(GitHubError::Cancelled.into());
    }
    if expected_id.is_some_and(|id| id != release.id) {
        return Err(RepositoryExtrasError::InvalidResponse {
            message: "release identity does not match the request",
        });
    }
    Ok((Some(release), metadata))
}
