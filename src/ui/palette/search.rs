use std::time::{Duration, Instant};

use gpui::{Context, Task};

use crate::app::accounts::AccountServices;
use crate::data::PageReadSession;
use crate::domain::error::GitHubError;
use crate::github::search::{Category, Hit, Page};
use crate::network::cancel::{CancellationToken, CancellationTokenSource};

const DEBOUNCE: Duration = Duration::from_millis(450);

pub(in crate::ui) struct Search {
    pub category: Option<Category>,
    pub hits: Vec<Hit>,
    pub next: Option<u32>,
    pub incomplete: bool,
    pub capped: bool,
    pending: Option<Pending>,
    failure: Option<(Option<u32>, String)>,
    cooldowns: [Option<Instant>; 3],
    services: Option<AccountServices>,
    binding: Option<PageReadSession>,
}

struct Pending {
    page: u32,
    cancel: CancellationTokenSource,
    _task: Task<()>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Search {
    pub fn new(services: Option<AccountServices>) -> Self {
        let binding = services.as_ref().and_then(|services| {
            let binding = services.accounts().page_session().ok()?;
            (services.account() == Some(&binding.context().auth().account)).then_some(binding)
        });
        Self {
            category: None,
            hits: Vec::new(),
            next: None,
            incomplete: false,
            capped: false,
            pending: None,
            failure: None,
            cooldowns: [None; 3],
            services,
            binding,
        }
    }

    pub fn authorized(&self) -> bool {
        self.binding.as_ref().is_some_and(PageReadSession::verify)
    }

    /// True when the authorization the palette captured may still offer a repository to open.
    ///
    /// `authorized` only proves the account context is current. A confirmed credential rejection
    /// keeps that context and retires what it captured instead, so the typed `owner/repo`
    /// fallback must also require that no rejection advanced the credential generation since this
    /// session was built. A palette opened after the rejection captures the new generation: it is
    /// a fresh attempt, and its own classified result is what the app shows.
    pub fn can_offer_repository(&self) -> bool {
        let (Some(services), Some(binding)) = (self.services.as_ref(), self.binding.as_ref())
        else {
            return false;
        };
        binding.verify()
            && services
                .repositories()
                .can_publish_repository_list(binding.context())
    }

    pub fn retired(&self) -> bool {
        self.binding.is_some() && !self.authorized()
    }

    pub fn reset(&mut self) {
        self.pending = None;
        self.hits.clear();
        self.next = None;
        self.incomplete = false;
        self.capped = false;
        self.failure = None;
    }

    pub fn next_page(&self) -> Option<u32> {
        if self.pending.is_some() || self.failure.is_some() || !self.authorized() {
            return None;
        }
        self.next
    }

    pub fn retry_page(&self) -> Option<u32> {
        if !self.authorized() || self.pending.is_some() {
            return None;
        }
        self.failure.as_ref().and_then(|(page, _)| *page)
    }

    pub fn searching(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.page == 1)
    }

    pub fn appending(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|pending| pending.page > 1)
    }

    pub fn coverage(&self) -> Option<&'static str> {
        if self.pending.is_some() || self.failure.is_some() || !self.authorized() {
            return None;
        }
        match (self.capped, self.incomplete) {
            (true, true) => Some(
                "GitHub Search shows up to 1,000 matches. Some matches may be missing. Refine your query to find more.",
            ),
            (true, false) => {
                Some("GitHub Search shows up to 1,000 matches. Refine your query to find more.")
            }
            (false, true) => Some("Some matches may be missing. Try a more specific search."),
            (false, false) => None,
        }
    }

    pub fn status(&self, query: &str) -> Option<&str> {
        let category = self.category?;
        if !self.authorized() {
            return Some("Sign in with a valid GitHub account to search.");
        }
        if query.trim().is_empty() {
            return Some("Enter a GitHub search query.");
        }
        if self.pending.is_some() {
            return None;
        }
        if let Some((_, message)) = &self.failure {
            return Some(message);
        }
        if !self.hits.is_empty() || self.next.is_some() || self.incomplete || self.capped {
            None
        } else if category == Category::Code {
            Some("No results in GitHub’s code index.")
        } else {
            Some("No matching GitHub results.")
        }
    }

    pub fn start(
        &mut self,
        query: &str,
        page: u32,
        debounce: bool,
        cx: &mut Context<super::super::Shell>,
    ) {
        let (Some(category), Some(services), Some(binding)) = (
            self.category,
            self.services.as_ref(),
            self.binding.as_ref().filter(|binding| binding.verify()),
        ) else {
            return;
        };
        let query = query.trim();
        if query.is_empty() || self.pending.is_some() {
            return;
        }
        if let Some(remaining) = self.cooldowns[category.rate_bucket()]
            .and_then(|until| until.checked_duration_since(Instant::now()))
            .filter(|remaining| !remaining.is_zero())
        {
            self.failure = Some((Some(page), rate_message(remaining.as_secs() + 1)));
            return;
        }

        self.failure = None;
        let query = query.to_owned();
        let binding = binding.clone();
        let executor = services.executor().handle();
        let (token, cancel) = CancellationToken::new();
        let task = cx.spawn(async move |weak, cx| {
            if debounce {
                cx.background_executor().timer(DEBOUNCE).await;
            }
            if token.is_cancelled() || !binding.verify() {
                return;
            }
            let read = binding.clone();
            let network_token = token.clone();
            let submitted = executor.spawn(async move {
                read.search(category, &query, page, network_token)
                    .await
                    .map(|reply| reply.value)
            });
            let result = match submitted {
                Ok(job) => job.await.unwrap_or_else(|_| unavailable()),
                Err(_) => unavailable(),
            };
            if token.is_cancelled() || !binding.verify() {
                return;
            }
            let _ = weak.update(cx, |shell, cx| {
                if let Some(session) = shell.palette.as_mut()
                    && session.search.authorized()
                {
                    session.search.finish(category, page, result);
                    cx.notify();
                }
            });
        });
        self.pending = Some(Pending {
            page,
            cancel,
            _task: task,
        });
    }

    fn finish(&mut self, category: Category, number: u32, result: Result<Page, GitHubError>) {
        self.pending = None;
        match result {
            Ok(page) => {
                for hit in page.hits {
                    if !self.hits.iter().any(|seen| seen.target == hit.target) {
                        self.hits.push(hit);
                    }
                }
                self.next = page.next;
                self.incomplete |= page.incomplete;
                self.capped |= page.capped;
            }
            Err(error) => {
                let access_denied = matches!(
                    error,
                    GitHubError::Unauthorized
                        | GitHubError::Forbidden
                        | GitHubError::SsoRequired { .. }
                );
                if access_denied {
                    self.reset();
                }
                let retry_page = (!access_denied
                    && !matches!(
                        error,
                        GitHubError::CredentialStore { .. }
                            | GitHubError::ResponseTooLarge { .. }
                            | GitHubError::UnexpectedStatus { status: 422 }
                    ))
                .then_some(number);
                let message = match error {
                    GitHubError::RateLimited { retry } => {
                        let seconds = u64::from(retry.seconds.unwrap_or(60).max(1));
                        self.cooldowns[category.rate_bucket()] =
                            Some(Instant::now() + Duration::from_secs(seconds));
                        rate_message(seconds)
                    }
                    GitHubError::Unauthorized | GitHubError::CredentialStore { .. } => {
                        "GitHub sign-in needs attention.".into()
                    }
                    GitHubError::SsoRequired { .. } => {
                        "Authorize this token for your organization’s GitHub SSO.".into()
                    }
                    GitHubError::Forbidden => "GitHub denied access to this search.".into(),
                    GitHubError::Network { .. } | GitHubError::Timeout { .. } => {
                        "Couldn’t reach GitHub. Check your connection and retry.".into()
                    }
                    GitHubError::UnexpectedStatus { status: 422 } => {
                        "GitHub rejected this search. Check its terms, qualifiers, and repository access.".into()
                    }
                    GitHubError::ResponseTooLarge { .. } => "GitHub returned too much data. Narrow your search.".into(),
                    _ => "Couldn’t load GitHub search results.".into(),
                };
                self.failure = Some((retry_page, message));
            }
        }
    }
}

fn rate_message(seconds: u64) -> String {
    format!("GitHub search rate limit reached. Retry in {seconds}s.")
}

fn unavailable() -> Result<Page, GitHubError> {
    Err(GitHubError::UnexpectedStatus { status: 503 })
}
