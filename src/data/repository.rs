//! Account-bound repository reads. Sessions pin authorization across steps;
//! Git object handles continue to enforce the snapshot relationships from PR19.
use super::RepoService;
use crate::auth::{AuthContext, token::Pat};
use crate::content::{PreparedContent, prepare_content};
use crate::domain::blob::{BlobIdentity, BlobLimits, BlobRead};
use crate::domain::error::GitHubError;
use crate::domain::repository::{
    BranchesOutcome, DirectoryTree, ReadmeDiscovery, RepoSnapshot, RepositoryDetails,
    RepositoryError, RepositoryIdentity, RepositoryLocator, RepositoryResponseMetadata,
    RevisionSpec, SnapshotDirectory,
};
use crate::github::{self, GitHubClient, RepositoryLimits, home::cache::PageTransport};
use crate::network::cancel::CancellationToken;
use std::sync::{Arc, Mutex, Weak, atomic::Ordering};

/// Opaque service-instance and authorization ownership, without credentials.
/// Keep this with successful data and with errors until the UI publication
/// check. AuthContext alone must not be compared across service instances.
#[derive(Clone, Debug)]
pub struct RepositoryReadContext {
    auth: AuthContext,
    active_login: String,
    // Used for list publication only. The read context still identifies the same credential
    // after rejection so its classified error can settle the request.
    credential_rejection_generation: u64,
    registry: Weak<Mutex<crate::auth::AccountRegistry>>,
}

impl RepositoryReadContext {
    pub fn auth(&self) -> &AuthContext {
        &self.auth
    }

    pub(crate) fn active_login(&self) -> &str {
        &self.active_login
    }
}

impl PartialEq for RepositoryReadContext {
    fn eq(&self, other: &Self) -> bool {
        self.registry.ptr_eq(&other.registry) && self.auth == other.auth
    }
}
impl Eq for RepositoryReadContext {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scoped<T> {
    pub context: RepositoryReadContext,
    pub value: T,
}

impl RepoService {
    /// Begin a browse. Every subsequent step uses this original context, even
    /// if the caller switches accounts before starting the next method.
    pub fn session(&self) -> Result<RepositorySession, RepositoryError> {
        let context = self.capture_read_context()?;
        Ok(RepositorySession {
            service: self.clone(),
            context,
            local: false,
            #[cfg(test)]
            preparation: Arc::new(Mutex::new(None)),
        })
    }

    pub(super) fn capture_read_context(&self) -> Result<RepositoryReadContext, GitHubError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(GitHubError::StaleContext);
        }
        let registry = self.registry.lock().expect("registry lock");
        let auth = registry.active_context().ok_or(GitHubError::StaleContext)?;
        let active_login = registry
            .active_summary()
            .map(|summary| summary.identity.login)
            .ok_or(GitHubError::StaleContext)?;
        Ok(RepositoryReadContext {
            auth,
            active_login,
            credential_rejection_generation: registry.credential_rejection_generation(),
            registry: Arc::downgrade(&self.registry),
        })
    }

    /// Recheck on the receiving/UI side immediately before applying either a
    /// success or an error. The UI must additionally verify TabId, selected
    /// resource and its own request generation.
    pub fn is_current(&self, context: &RepositoryReadContext) -> bool {
        self.context_matches(context, false)
    }

    /// A confirmed credential rejection retires lists from earlier reads, even without a cache.
    /// New reads can still recover, and ordinary context checks can still deliver the 401 itself.
    pub(crate) fn can_publish_repository_list(&self, context: &RepositoryReadContext) -> bool {
        self.context_matches(context, true)
    }

    fn context_matches(&self, context: &RepositoryReadContext, check_rejections: bool) -> bool {
        if !context.registry.ptr_eq(&Arc::downgrade(&self.registry))
            || self.closed.load(Ordering::Acquire)
        {
            return false;
        }
        let registry = self.registry.lock().expect("registry lock");
        registry.active_context().as_ref() == Some(&context.auth)
            && (!check_rejections
                || registry.credential_rejection_generation()
                    == context.credential_rejection_generation)
    }

    /// Shared authentication path for list_repos and all snapshot adapters.
    /// Every exit after an await (including cancellation, worker failure and
    /// scheduler failure) passes through the final context check.
    pub(in crate::data) async fn read_authenticated<T, E, F, Fut>(
        &self,
        context: &RepositoryReadContext,
        cancel: CancellationToken,
        read: F,
    ) -> Result<T, E>
    where
        E: From<GitHubError>,
        F: FnOnce(Pat, CancellationToken) -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        self.read_authenticated_with(context, cancel, false, None, read)
            .await
    }

    /// The same authenticated path for a replay whose transport answers from persistent storage.
    /// No HTTP request is issued, so the bounded network permit is skipped; every credential,
    /// epoch, context and cancellation check still runs.
    pub(in crate::data) async fn read_authenticated_local<T, E, F, Fut>(
        &self,
        context: &RepositoryReadContext,
        cancel: CancellationToken,
        read: F,
    ) -> Result<T, E>
    where
        E: From<GitHubError>,
        F: FnOnce(Pat, CancellationToken) -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        self.read_authenticated_with(context, cancel, true, None, read)
            .await
    }

    async fn read_authenticated_with<T, E, F, Fut>(
        &self,
        context: &RepositoryReadContext,
        cancel: CancellationToken,
        local: bool,
        observed: Option<&PageTransport>,
        read: F,
    ) -> Result<T, E>
    where
        E: From<GitHubError>,
        F: FnOnce(Pat, CancellationToken) -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        if !self.is_current(context) {
            return Err(GitHubError::StaleContext.into());
        }
        let result = async {
            if cancel.is_cancelled() {
                return Err(GitHubError::Cancelled.into());
            }
            // Capture the slot and check the context under the same short lock.
            let credential = {
                let registry = self.registry.lock().expect("registry lock");
                if registry.active_context().as_ref() != Some(&context.auth) {
                    return Err(GitHubError::StaleContext.into());
                }
                registry
                    .credential_ref(context.auth.account.clone())
                    .ok_or(GitHubError::StaleContext)?
            };
            let store = self.store.clone();
            let worker = tokio::task::spawn_blocking(move || store.load(&credential));
            let loaded = tokio::select! {
                biased;
                _ = cancel.clone().cancelled() => return Err(GitHubError::Cancelled.into()),
                loaded = worker => loaded,
            };
            // Retired credentials can be cleaned while load blocks. Never map
            // missing/load-error/JoinError until ownership is revalidated.
            if !self.is_current(context) {
                return Err(GitHubError::StaleContext.into());
            }
            let token = loaded
                .map_err(|_| GitHubError::CredentialStore {
                    message: "credential worker closed".into(),
                })?
                .map_err(|error| GitHubError::CredentialStore {
                    message: error.to_string(),
                })?
                .ok_or(GitHubError::CredentialStore {
                    message: "credential missing".into(),
                })?;
            // A local (cache replay) read sends nothing, so it must not wait for a network slot.
            let permit = if local {
                None
            } else {
                Some(tokio::select! {
                    biased;
                    _ = cancel.clone().cancelled() => return Err(GitHubError::Cancelled.into()),
                    permit = self.executor.semaphore().acquire_owned() => {
                        permit.map_err(|_| GitHubError::CredentialStore {
                            message: "request scheduler closed".into(),
                        })?
                    }
                })
            };
            // A queued task must not send after losing its original context.
            if !self.is_current(context) {
                return Err(GitHubError::StaleContext.into());
            }
            let reply = tokio::select! {
                biased;
                _ = cancel.clone().cancelled() => Err(GitHubError::Cancelled.into()),
                result = read(token, cancel.clone()) => result,
            };
            // Recording belongs to the completed wire observation. Keep the slot until it
            // is published, even when cancellation has already stopped reply delivery.
            if observed.is_some_and(PageTransport::rejected) {
                let _ = self.credential_rejected(context).await;
            }
            drop(permit);
            reply
        }
        .await;
        // Staleness wins over old success, Unauthorized, missing credentials,
        // cancellation and scheduler/worker errors. No lock crosses an await.
        if !self.is_current(context) {
            return Err(GitHubError::StaleContext.into());
        }
        result
    }
}

/// Per-session test instrumentation, absent from production. Pauses after
/// classification and reports that worker's thread, without global state.
#[cfg(test)]
pub(in crate::data) struct PreparationProbe {
    entered: tokio::sync::oneshot::Sender<std::thread::ThreadId>,
    resume: std::sync::mpsc::Receiver<()>,
    fail: bool,
}

#[cfg(test)]
impl PreparationProbe {
    pub(in crate::data) fn new(
        entered: tokio::sync::oneshot::Sender<std::thread::ThreadId>,
        resume: std::sync::mpsc::Receiver<()>,
        fail: bool,
    ) -> Self {
        Self {
            entered,
            resume,
            fail,
        }
    }

    pub(in crate::data) fn finish(self) {
        self.entered.send(std::thread::current().id()).unwrap();
        self.resume
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("release preparation worker");
        assert!(!self.fail, "synthetic preparation worker failure");
    }
}

/// A constrained browse, never a PAT holder. Clone/start separate sessions for
/// independent reads; cancellation belongs to each method call, not a session.
#[derive(Clone)]
pub struct RepositorySession {
    service: RepoService,
    context: RepositoryReadContext,
    /// Set for a replay session whose transport answers from the persistent cache instead of the
    /// network. Such a read issues no HTTP request, so it must not hold (or wait for) one of the
    /// bounded network permits: a cache-first paint has to stay available while every request slot
    /// is busy with the revalidation it runs beside.
    local: bool,
    #[cfg(test)]
    preparation: Arc<Mutex<Option<PreparationProbe>>>,
}

impl std::fmt::Debug for RepositorySession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RepositorySession")
            .field("context", &self.context)
            .finish_non_exhaustive()
    }
}

impl RepositorySession {
    /// Marks this session as answering from local storage only (cache replay).
    ///
    /// The credential, account epoch and context checks are unchanged; only the bounded network
    /// permit is skipped, because no request will be sent.
    pub(in crate::data) fn local(mut self) -> Self {
        self.local = true;
        self
    }

    pub fn context(&self) -> &RepositoryReadContext {
        &self.context
    }

    pub fn verify(&self) -> bool {
        self.service.is_current(&self.context)
    }

    #[cfg(test)]
    pub(super) fn pause_preparation(
        &self,
        fail: bool,
    ) -> (
        tokio::sync::oneshot::Receiver<std::thread::ThreadId>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (entered, ready) = tokio::sync::oneshot::channel();
        let (release, resume) = std::sync::mpsc::channel();
        *self.preparation.lock().unwrap() = Some(PreparationProbe {
            entered,
            resume,
            fail,
        });
        (ready, release)
    }

    pub(in crate::data) async fn read<T, E, F, Fut>(
        &self,
        cancel: CancellationToken,
        read: F,
    ) -> Result<Scoped<T>, E>
    where
        E: From<GitHubError>,
        F: FnOnce(Pat, CancellationToken) -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let value = if self.local {
            self.service
                .read_authenticated_local(&self.context, cancel, read)
                .await?
        } else {
            self.service
                .read_authenticated(&self.context, cancel, read)
                .await?
        };
        Ok(Scoped {
            context: self.context.clone(),
            value,
        })
    }

    /// Network-only read whose transport records completed credential refusals.
    pub(in crate::data) async fn read_recording_rejection<T, E, F, Fut>(
        &self,
        cancel: CancellationToken,
        observed: &PageTransport,
        read: F,
    ) -> Result<T, E>
    where
        E: From<GitHubError>,
        F: FnOnce(Pat, CancellationToken) -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        self.read_recording_rejection_with(cancel, observed, read)
            .await
    }

    /// The same network-only read for any error type the shared path can build from
    /// [`GitHubError`]. A refusal the transport completed is recorded even when the caller
    /// cancelled delivery, and the permit is retained until that record settles.
    pub(in crate::data) async fn read_recording_rejection_with<T, E, F, Fut>(
        &self,
        cancel: CancellationToken,
        observed: &PageTransport,
        read: F,
    ) -> Result<T, E>
    where
        E: From<GitHubError>,
        F: FnOnce(Pat, CancellationToken) -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        self.service
            .read_authenticated_with(&self.context, cancel, false, Some(observed), read)
            .await
    }

    /// Companion response-metadata path used by the explicit cache adapter.
    /// It does not alter the behavior of the original network-only methods.
    pub(in crate::data) async fn read_with_metadata<T, F, Fut>(
        &self,
        cancel: CancellationToken,
        validator: Option<RepositoryResponseMetadata>,
        read: F,
    ) -> Result<Scoped<(Option<T>, RepositoryResponseMetadata)>, RepositoryError>
    where
        F: FnOnce(Pat, Option<RepositoryResponseMetadata>, CancellationToken) -> Fut,
        Fut: Future<Output = Result<(Option<T>, RepositoryResponseMetadata), RepositoryError>>,
    {
        self.read(cancel, async move |pat, cancel| {
            read(pat, validator, cancel).await
        })
        .await
    }

    pub(in crate::data) fn client(&self) -> &Arc<GitHubClient> {
        &self.service.client
    }

    pub(in crate::data) fn service(&self) -> &RepoService {
        &self.service
    }

    pub async fn work_item_kind(
        &self,
        locator: &crate::domain::issue_detail::IssueLocator,
        cancel: CancellationToken,
    ) -> Result<
        crate::github::issue_detail::IssueResponse<crate::domain::work_item::WorkItemKind>,
        crate::domain::issue_detail::IssueDetailError,
    > {
        let result = self
            .read(cancel, async move |pat, cancel| {
                github::issue_detail::fetch_work_item_kind(self.client(), &pat, locator, cancel)
                    .await
            })
            .await?;
        Ok(result.value)
    }

    pub async fn repository(
        &self,
        locator: RepositoryLocator,
        limits: &RepositoryLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<RepositoryDetails>, RepositoryError> {
        self.read(cancel, async move |pat, cancel| {
            github::fetch_repository(&self.service.client, &pat, &locator, limits, cancel).await
        })
        .await
    }

    /// Full repository overview metadata, including the actual license file URL.
    pub async fn repository_summary(
        &self,
        locator: RepositoryLocator,
        limits: &RepositoryLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<RepositoryDetails>, RepositoryError> {
        self.read(cancel, async move |pat, cancel| {
            github::repository::fetch_repository_with_metadata(
                &self.service.client,
                &pat,
                &locator,
                limits,
                None,
                cancel,
            )
            .await
            .and_then(|(details, _)| {
                details.ok_or_else(|| {
                    github::repository::invalid_response(
                        "unexpected conditional repository response",
                    )
                })
            })
        })
        .await
    }

    /// The public web read uses the session's transport without requesting a credential.
    pub(crate) async fn public_dependents(
        &self,
        locator: &RepositoryLocator,
        cancel: CancellationToken,
    ) -> github::dependents::Dependents {
        if !self.verify() {
            return github::dependents::Dependents::Unavailable;
        }
        github::dependents::read(&self.service.client, locator, cancel).await
    }

    pub async fn branches(
        &self,
        repository: &RepositoryIdentity,
        limits: &RepositoryLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<BranchesOutcome>, RepositoryError> {
        self.read(cancel, async move |pat, cancel| {
            github::fetch_branches(&self.service.client, &pat, repository, limits, cancel).await
        })
        .await
    }

    pub async fn revision(
        &self,
        repository: &RepositoryIdentity,
        revision: RevisionSpec,
        limits: &RepositoryLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<RepoSnapshot>, RepositoryError> {
        self.read(cancel, async move |pat, cancel| {
            github::resolve_revision(
                &self.service.client,
                &pat,
                repository,
                revision,
                limits,
                cancel,
            )
            .await
        })
        .await
    }

    pub async fn directory(
        &self,
        directory: &SnapshotDirectory,
        limits: &RepositoryLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<DirectoryTree>, RepositoryError> {
        self.read(cancel, async move |pat, cancel| {
            github::fetch_directory(&self.service.client, &pat, directory, limits, cancel).await
        })
        .await
    }

    pub async fn readme(
        &self,
        snapshot: &RepoSnapshot,
        limits: &RepositoryLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<ReadmeDiscovery>, RepositoryError> {
        self.read(cancel, async move |pat, cancel| {
            github::discover_readme(&self.service.client, &pat, snapshot, limits, cancel).await
        })
        .await
    }

    /// Raw fixed-SHA bytes. An already-known oversized blob is a local
    /// `BlobBody::TooLarge` result, but it still passes every context gate.
    pub async fn blob(
        &self,
        identity: &BlobIdentity,
        limits: &BlobLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<BlobRead>, RepositoryError> {
        self.read(cancel, async move |pat, cancel| {
            github::blob::fetch_blob(&self.service.client, &pat, identity, limits, cancel).await
        })
        .await
    }

    /// Image-only raw media; uses the same captured credential/context gates.
    pub async fn image_blob(
        &self,
        identity: &BlobIdentity,
        limits: &BlobLimits,
        cancel: CancellationToken,
    ) -> Result<
        Scoped<(
            BlobRead,
            crate::domain::repository::RepositoryResponseMetadata,
        )>,
        RepositoryError,
    > {
        self.read(cancel, async move |pat, cancel| {
            github::blob::fetch_image_blob(&self.service.client, &pat, identity, limits, cancel)
                .await
        })
        .await
    }

    /// Read and prepare in one call, on the caller-provided Tokio runtime.
    /// Classification runs on its blocking pool, outside the async/GUI thread.
    pub async fn content(
        &self,
        identity: &BlobIdentity,
        limits: &BlobLimits,
        cancel: CancellationToken,
    ) -> Result<Scoped<PreparedContent>, RepositoryError> {
        let budget = limits.decoded_bytes;
        let blob = self.blob(identity, limits, cancel.clone()).await?;
        let service = self.service.clone();
        let context = self.context.clone();
        #[cfg(test)]
        let probe = self.preparation.lock().unwrap().take();
        let prepared = tokio::task::spawn_blocking(move || {
            let content = prepare_content(blob.value, budget);
            #[cfg(test)]
            if let Some(probe) = probe {
                probe.finish();
            }
            content
        });
        let outcome = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(GitHubError::Cancelled.into()),
            prepared = prepared => prepared.map_err(|_| RepositoryError::GitHub(
                GitHubError::CredentialStore { message: "content preparation worker closed".into() },
            )),
        };
        // Preparation is another await boundary: staleness outranks the
        // prepared text, cancellation and worker failure, exactly as in
        // read_authenticated. Check before propagating any of them.
        if !service.is_current(&context) {
            return Err(GitHubError::StaleContext.into());
        }
        Ok(Scoped {
            context,
            value: outcome?,
        })
    }
}
