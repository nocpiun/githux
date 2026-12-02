use super::*;
use crate::{
    domain::{
        blob::BlobLimits, home::*, profile::*, repository::RepositoryIdentity,
        repository_counts::RepositoryCounts, repository_extras::*,
    },
    github::{
        RepositoryLimits,
        home::{FeedLimits, FollowingLimits, HomeSearchLimits, PullRequestDetailLimits},
        profile::ProfileLimits,
        repository_extras::RepositoryExtrasLimits,
    },
};

fn home_parameters(
    updated: Option<&UpdatedWindow>,
    limits: &HomeSearchLimits,
) -> serde_json::Value {
    serde_json::json!([format!("{updated:?}"), format!("{limits:?}")])
}

/// Fixed-size identity for the complete ordered batch and lookup budget.
/// Order affects which coordinates receive lookups; even unresolved coordinates
/// appear in the returned map. Keep both in the identity, and preserve exact
/// spelling because replay matches the original request URL.
fn description_batch_identity(repositories: &[(String, String)], max_lookups: usize) -> String {
    digest128(&serde_json::json!([repositories, max_lookups]).to_string())
}

/// Deterministic pair of 64-bit FNV-1a hashes with distinct seeds. Used only to
/// bound a cache identity, never for authorization or integrity verification.
fn digest128(input: &str) -> String {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut low: u64 = 0xcbf2_9ce4_8422_2325;
    let mut high: u64 = 0x8422_2325_cbf2_9ce4;
    for byte in input.as_bytes() {
        let byte = u64::from(*byte);
        low = (low ^ byte).wrapping_mul(PRIME);
        high = (high ^ byte.wrapping_add(0x9e37_79b9_7f4a_7c15)).wrapping_mul(PRIME);
    }
    format!("{low:016x}{high:016x}")
}

impl CachedPageReadSession {
    /// Complete/Partial keys for the Home aggregate, so tests can hold a lease
    /// or inspect slots without duplicating the request identity.
    #[cfg(test)]
    pub(super) fn home_keys(
        &self,
        updated: Option<&UpdatedWindow>,
        limits: &HomeSearchLimits,
    ) -> Result<(CacheKey, CacheKey), CacheError> {
        let parameters = home_parameters(updated, limits);
        Ok((
            self.key(None, "home-open-involves", parameters.clone(), false)?,
            self.key(None, "home-open-involves", parameters, true)?,
        ))
    }

    pub async fn home(
        &self,
        mode: PageReadMode,
        updated: Option<UpdatedWindow>,
        limits: &HomeSearchLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<PageValue<HomeSearchOutcome>>, PageCacheError<HomeError>> {
        let parameters = home_parameters(updated.as_ref(), limits);
        let request_cancel = cancel.clone();
        self.read(
            mode,
            None,
            "home-open-involves",
            parameters,
            cancel,
            |session| async move { session.home(updated, limits, request_cancel).await },
            |value| partial(value.readiness.is_complete(), "Home query incomplete"),
            None,
        )
        .await
    }
    pub async fn profile(
        &self,
        mode: PageReadMode,
        login: &str,
        cancel: CancellationToken,
    ) -> Result<Scoped<PageValue<ProfileBasic>>, PageCacheError<ProfileError>> {
        let request_cancel = cancel.clone();
        self.read(
            mode,
            None,
            "profile-basic",
            serde_json::json!(login),
            cancel,
            |session| async move { session.profile(login, request_cancel).await },
            |_| CacheCompleteness::Complete,
            None,
        )
        .await
    }
    pub async fn profile_pinned(
        &self,
        mode: PageReadMode,
        login: &str,
        limits: &ProfileLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<PageValue<ProfilePinned>>, PageCacheError<ProfileError>> {
        let parameters = serde_json::json!([login, format!("{limits:?}")]);
        let request_cancel = cancel.clone();
        self.read(
            mode,
            None,
            "profile-showcase-query-v1",
            parameters,
            cancel,
            |session| async move { session.profile_pinned(login, limits, request_cancel).await },
            |v| {
                partial(
                    v.errors.is_empty()
                        && !v.pinned_truncated
                        && !v.showcase_truncated
                        && !matches!(
                            v.showcase,
                            Showcase::Unclassified | Showcase::Truncated { .. }
                        ),
                    "Profile showcase incomplete",
                )
            },
            None,
        )
        .await
    }
    pub async fn contribution_calendar(
        &self,
        mode: PageReadMode,
        login: &str,
        range: &ContributionRange,
        limits: &ProfileLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<PageValue<ContributionCalendar>>, PageCacheError<ProfileError>> {
        let parameters = serde_json::json!([
            login,
            range.from().to_string(),
            range.to().to_string(),
            format!("{limits:?}")
        ]);
        let request_cancel = cancel.clone();
        self.read(
            mode,
            None,
            "profile-calendar-query-v1",
            parameters,
            cancel,
            |session| async move {
                session
                    .contribution_calendar(login, range, limits, request_cancel)
                    .await
            },
            |v| partial(v.errors.is_empty(), "Contribution calendar incomplete"),
            None,
        )
        .await
    }
    #[allow(clippy::too_many_arguments)]
    pub async fn feed(
        &self,
        mode: PageReadMode,
        limits: &FeedLimits,
        following: &FollowingLimits,
        authors: &PullRequestDetailLimits,
        max_authors: usize,
        cancel: CancellationToken,
    ) -> Result<Scoped<PageValue<FeedOutcome>>, PageCacheError<HomeError>> {
        let parameters = serde_json::json!([
            format!("{limits:?}"),
            format!("{following:?}"),
            format!("{authors:?}"),
            max_authors.to_string()
        ]);
        let request_cancel = cancel.clone();
        // Every first-page read starts a collection generation. Offline replays
        // must keep the generation stored with the snapshot, so the same cached
        // first page and its continuations stay coherent across restarts.
        let generation = match mode {
            PageReadMode::Offline => None,
            PageReadMode::Online => Some(new_collection_generation()),
        };
        self.read(
            mode,
            None,
            "feed-first-policy-v1",
            parameters,
            cancel,
            |session| async move {
                session
                    .feed(limits, following, authors, max_authors, request_cancel)
                    .await
            },
            |v| partial(v.readiness.is_complete(), "Feed dependencies incomplete"),
            generation,
        )
        .await
    }
    /// One source cursor per snapshot. Seen IDs are committed only after the
    /// cached read and publication checks succeed.
    #[allow(clippy::too_many_arguments)]
    pub async fn feed_page(
        &self,
        mode: PageReadMode,
        cursor: FeedSourceCursor,
        collection: Option<CollectionGeneration>,
        limits: &FeedLimits,
        following: &FollowingLimits,
        authors: &PullRequestDetailLimits,
        max_authors: usize,
        seen: &mut std::collections::HashSet<String>,
        cancel: CancellationToken,
    ) -> Result<Scoped<PageValue<FeedPage>>, PageCacheError<HomeError>> {
        let parameters = serde_json::json!([cursor.page, limits.per_page]);
        // Continuations belong to the collection of the first page currently
        // displayed by this session. Without one there is nothing safe to append.
        if mode == PageReadMode::Offline && collection.is_none() {
            return Ok(Scoped {
                context: self.context().clone(),
                value: PageValue::Miss(CacheMiss::NotCached),
            });
        }
        let collection_suffix = collection.map(|c| c.suffix()).unwrap_or_default();
        let parameters = serde_json::json!([
            parameters,
            collection_suffix,
            format!("{limits:?}"),
            format!("{following:?}"),
            format!("{authors:?}"),
            max_authors
        ]);
        let local = std::sync::Arc::new(std::sync::Mutex::new(seen.clone()));
        let published = local.clone();
        let request_cancel = cancel.clone();
        let value = self
            .read(
                mode,
                None,
                "feed-older-policy-v1",
                parameters,
                cancel,
                |session| async move {
                    let mut seen_ids = local.lock().unwrap().clone();
                    let value = session
                        .feed_page(
                            cursor,
                            limits,
                            following,
                            authors,
                            max_authors,
                            &mut seen_ids,
                            request_cancel,
                        )
                        .await?;
                    *local.lock().unwrap() = seen_ids;
                    Ok::<_, HomeError>(value)
                },
                |v| partial(v.reasons.is_empty(), "Feed page incomplete"),
                collection,
            )
            .await?;
        if matches!(value.value, PageValue::Value { .. }) {
            *seen = published.lock().unwrap().clone();
        }
        Ok(value)
    }
    /// Optional star-card descriptions keep the existing bounded lookup path.
    /// A failed lookup remains None with Partial provenance, never proof that a
    /// repository has no description.
    pub async fn repository_descriptions(
        &self,
        mode: PageReadMode,
        repositories: Vec<(String, String)>,
        max_lookups: usize,
        cancel: CancellationToken,
    ) -> Result<
        Scoped<PageValue<std::collections::HashMap<String, Option<String>>>>,
        PageCacheError<HomeError>,
    > {
        let parameters =
            serde_json::Value::String(description_batch_identity(&repositories, max_lookups));
        let request_cancel = cancel.clone();
        self.read(
            mode,
            None,
            "feed-repository-descriptions",
            parameters,
            cancel,
            |session| async move {
                session
                    .repository_descriptions(repositories, max_lookups, request_cancel)
                    .await
            },
            |v| {
                partial(
                    v.values().all(Option::is_some),
                    "Optional repository descriptions unavailable",
                )
            },
            None,
        )
        .await
    }
    pub async fn releases(
        &self,
        mode: PageReadMode,
        repository: &RepositoryIdentity,
        limits: &RepositoryExtrasLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<PageValue<ReleasesOutcome>>, PageCacheError<RepositoryExtrasError>> {
        let parameters = serde_json::json!([format!("{repository:?}"), format!("{limits:?}")]);
        let request_cancel = cancel.clone();
        self.read(
            mode,
            Some(repository.id()),
            "repository-releases",
            parameters,
            cancel,
            |session| async move { session.releases(repository, limits, request_cancel).await },
            |v| {
                partial(
                    v.completeness == ExtrasCompleteness::Complete,
                    "Release pages incomplete",
                )
            },
            None,
        )
        .await
    }
    /// Read or replay one release page tied to its first-page generation.
    pub async fn release_page(
        &self,
        mode: PageReadMode,
        repository: &RepositoryIdentity,
        page: u32,
        limits: &RepositoryExtrasLimits,
        collection: Option<CollectionGeneration>,
        cancel: CancellationToken,
    ) -> Result<
        Scoped<PageValue<crate::domain::repository_extras::ReleasePage>>,
        PageCacheError<RepositoryExtrasError>,
    > {
        let continuation = (page > 1)
            .then_some(collection)
            .flatten()
            .map(CollectionGeneration::suffix);
        let parameters = serde_json::json!([
            format!("{repository:?}"),
            limits.per_page,
            limits.max_response_bytes,
            page,
            continuation
        ]);
        let request_cancel = cancel.clone();
        self.read(
            mode,
            Some(repository.id()),
            "repository-release-page",
            parameters,
            cancel,
            |session| async move {
                session
                    .release_page(repository, page, limits, request_cancel)
                    .await
            },
            |value| {
                partial(
                    value.completeness == ExtrasCompleteness::Complete,
                    "Release page incomplete",
                )
            },
            collection,
        )
        .await
    }

    /// Cache a specific release separately from its bounded list observation.
    pub async fn release(
        &self,
        mode: PageReadMode,
        repository: &RepositoryIdentity,
        id: u64,
        limits: &RepositoryExtrasLimits,
        cancel: CancellationToken,
    ) -> Result<
        Scoped<PageValue<crate::domain::repository_extras::Release>>,
        PageCacheError<RepositoryExtrasError>,
    > {
        let parameters = serde_json::json!([format!("{repository:?}"), id, format!("{limits:?}")]);
        let request_cancel = cancel.clone();
        self.read(
            mode,
            Some(repository.id()),
            "repository-release-detail",
            parameters,
            cancel,
            |session| async move {
                session
                    .release(repository, id, limits, request_cancel)
                    .await
            },
            |_| CacheCompleteness::Complete,
            None,
        )
        .await
    }

    /// Bounded metadata-only release summary. Its own snapshot key keeps a
    /// full-body release failure from discarding the count/latest observation,
    /// and lets an offline replay answer the overview from that same summary.
    pub async fn release_summary(
        &self,
        mode: PageReadMode,
        repository: &RepositoryIdentity,
        cancel: CancellationToken,
    ) -> Result<Scoped<PageValue<ReleaseSummaryOutcome>>, PageCacheError<RepositoryExtrasError>>
    {
        let parameters = serde_json::json!(format!("{repository:?}"));
        let request_cancel = cancel.clone();
        self.read(
            mode,
            Some(repository.id()),
            "repository-release-summary-v1",
            parameters,
            cancel,
            |session| async move { session.release_summary(repository, request_cancel).await },
            |_| CacheCompleteness::Complete,
            None,
        )
        .await
    }
    pub async fn contributors(
        &self,
        mode: PageReadMode,
        repository: &RepositoryIdentity,
        limits: &RepositoryExtrasLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<PageValue<ContributorsOutcome>>, PageCacheError<RepositoryExtrasError>> {
        let parameters = serde_json::json!([format!("{repository:?}"), format!("{limits:?}")]);
        let request_cancel = cancel.clone();
        self.read(
            mode,
            Some(repository.id()),
            "repository-contributors",
            parameters,
            cancel,
            |session| async move {
                session
                    .contributors(repository, limits, request_cancel)
                    .await
            },
            |v| {
                partial(
                    v.completeness == ExtrasCompleteness::Complete,
                    "Contributor pages incomplete",
                )
            },
            None,
        )
        .await
    }
    pub async fn latest_release(
        &self,
        mode: PageReadMode,
        repository: &RepositoryIdentity,
        limits: &RepositoryExtrasLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<PageValue<LatestReleaseOutcome>>, PageCacheError<RepositoryExtrasError>>
    {
        let parameters = serde_json::json!([format!("{repository:?}"), format!("{limits:?}")]);
        let request_cancel = cancel.clone();
        self.read(
            mode,
            Some(repository.id()),
            "repository-latest-release",
            parameters,
            cancel,
            |session| async move {
                session
                    .latest_release(repository, limits, request_cancel)
                    .await
            },
            |v| {
                partial(
                    v.release.is_some(),
                    "Latest release not found or inaccessible",
                )
            },
            None,
        )
        .await
    }
    pub async fn languages(
        &self,
        mode: PageReadMode,
        repository: &RepositoryIdentity,
        limits: &RepositoryExtrasLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<PageValue<LanguagesOutcome>>, PageCacheError<RepositoryExtrasError>> {
        let parameters = serde_json::json!([format!("{repository:?}"), format!("{limits:?}")]);
        let request_cancel = cancel.clone();
        self.read(
            mode,
            Some(repository.id()),
            "repository-languages",
            parameters,
            cancel,
            |session| async move { session.languages(repository, limits, request_cancel).await },
            |_| CacheCompleteness::Complete,
            None,
        )
        .await
    }
    pub async fn repository_counts(
        &self,
        mode: PageReadMode,
        repository: &RepositoryIdentity,
        cancel: CancellationToken,
    ) -> Result<
        Scoped<PageValue<RepositoryCounts>>,
        PageCacheError<crate::domain::repository_counts::CountsError>,
    > {
        let parameters = serde_json::json!(format!("{repository:?}"));
        let request_cancel = cancel.clone();
        self.read(
            mode,
            Some(repository.id()),
            "repository-counts-query-v1",
            parameters,
            cancel,
            |session| async move { session.repository_counts(repository, request_cancel).await },
            |v| {
                partial(
                    v.issues.is_ok() && v.pull_requests.is_ok(),
                    "Repository counts incomplete",
                )
            },
            None,
        )
        .await
    }
    pub async fn profile_readme(
        &self,
        mode: PageReadMode,
        profile: &ProfileBasic,
        repository_limits: &RepositoryLimits,
        blob_limits: &BlobLimits,
        cancel: CancellationToken,
    ) -> Result<
        Scoped<PageValue<ProfileReadme>>,
        PageCacheError<crate::domain::repository::RepositoryError>,
    > {
        // The repository ID is not known until discovery. Keep this whole
        // composite under the account aggregate gate, including its public bytes.
        let parameters = serde_json::json!([
            profile.id.to_string(),
            profile.login,
            format!("{repository_limits:?}"),
            format!("{blob_limits:?}")
        ]);
        let request_cancel = cancel.clone();
        self.read(
            mode,
            None,
            "profile-root-readme-v1",
            parameters,
            cancel,
            |session| async move {
                session
                    .profile_readme(profile, repository_limits, blob_limits, request_cancel)
                    .await
            },
            |v| {
                partial(
                    !matches!(v, ProfileReadme::Unavailable { .. }),
                    "Profile root tree incomplete",
                )
            },
            None,
        )
        .await
    }
}
