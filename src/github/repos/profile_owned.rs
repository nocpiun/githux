//! Single-page REST reads for the Profile repository collection.

use super::{GitHubClient, GitHubError, RepoResponse, classify_status, classify_transport};
use crate::{
    auth::token::Pat,
    domain::profile::ProfileRepo,
    github::headers::{parse_link_next, parse_sso_header},
    network::cancel::CancellationToken,
};
use reqwest::Url;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OwnedRepoQuery {
    pub id: u64,
    pub login: String,
    pub own_account: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct OwnedRepoCursor {
    url: String,
    page: u32,
}

impl OwnedRepoCursor {
    pub fn url(&self) -> &str {
        &self.url
    }
}

#[derive(Debug)]
pub(crate) struct OwnedRepoPage {
    pub rows: Vec<ProfileRepo>,
    pub next: Option<OwnedRepoCursor>,
    pub partial: bool,
}

impl OwnedRepoQuery {
    fn filters(&self) -> &[(&str, &str)] {
        if self.own_account {
            &[("affiliation", "owner"), ("visibility", "all")]
        } else {
            &[("type", "owner")]
        }
    }

    fn parameters(&self) -> impl Iterator<Item = (&str, &str)> {
        self.filters().iter().copied().chain([
            ("sort", "full_name"),
            ("direction", "asc"),
            ("per_page", "30"),
        ])
    }

    fn first_url(&self, client: &GitHubClient) -> Result<Url, GitHubError> {
        let mut url = Url::parse(&client.config().base_url).map_err(invalid_url)?;
        let mut path = url.path_segments_mut().map_err(invalid_url)?;
        path.pop_if_empty();
        if self.own_account {
            path.extend(["user", "repos"]);
        } else {
            path.extend(["users", &self.login, "repos"]);
        }
        drop(path);
        url.query_pairs_mut().extend_pairs(self.parameters());
        Ok(url)
    }

    fn next_cursor(
        &self,
        client: &GitHubClient,
        first: &Url,
        link: String,
        page: u32,
    ) -> Result<OwnedRepoCursor, GitHubError> {
        let url = Url::parse(&link).map_err(invalid_url)?;
        let base = Url::parse(&client.config().base_url).map_err(invalid_url)?;
        let numeric_path = format!(
            "{}/user/{}/repos",
            base.path().trim_end_matches('/'),
            self.id
        );
        let valid_path =
            url.path() == first.path() || (!self.own_account && url.path() == numeric_path);
        let pairs = url.query_pairs();
        let query = pairs.clone().collect::<HashMap<_, _>>();
        let next = query
            .get("page")
            .and_then(|value| value.parse::<u32>().ok());
        if !client.url_is_trusted(&link)
            || !valid_path
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || next.is_none()
            || next != page.checked_add(1)
            || query.len() != self.parameters().count() + 1
            || pairs.count() != query.len()
            || !self
                .parameters()
                .all(|(key, value)| query.get(key).is_some_and(|part| part == value))
        {
            return Err(invalid_url(()));
        }
        Ok(OwnedRepoCursor {
            url: link,
            page: next.expect("validated next page"),
        })
    }
}

fn invalid_url(_: impl Sized) -> GitHubError {
    GitHubError::Parse {
        message: "invalid Profile repository page URL".into(),
    }
}

pub(crate) async fn fetch_owned_repo_page(
    client: &GitHubClient,
    token: &Pat,
    query: &OwnedRepoQuery,
    cursor: Option<&OwnedRepoCursor>,
    cancel: CancellationToken,
) -> Result<OwnedRepoPage, GitHubError> {
    let first = query.first_url(client)?;
    let request = client.build_get(cursor.map_or(first.as_str(), OwnedRepoCursor::url), token);
    let response = client
        .transport()
        .execute(request, cancel)
        .await
        .map_err(classify_transport)?;
    if let Some(error) = classify_status(&response) {
        return Err(error);
    }
    let source: Vec<RepoResponse> =
        serde_json::from_str(&response.body).map_err(|error| GitHubError::Parse {
            message: error.to_string(),
        })?;
    let mut partial = parse_sso_header(response.header("x-github-sso")).is_some();
    let mut rows = Vec::new();
    for repo in source {
        if repo.owner.id != query.id {
            continue;
        }
        let private = match repo.visibility.as_deref() {
            Some("public") => false,
            Some("private" | "internal") if query.own_account => true,
            Some("private" | "internal") => continue,
            _ => {
                partial = true;
                continue;
            }
        };
        // Construct the route from the validated owner's login and the repository name.
        if repo.id == 0
            || repo.name.is_empty()
            || repo.name.contains('/')
            || repo.owner.login.is_empty()
            || repo.owner.login.contains('/')
        {
            partial = true;
            continue;
        }
        rows.push(ProfileRepo {
            id: Some(repo.id),
            name: repo.name,
            name_with_owner: None,
            description: repo.description,
            url: None,
            is_private: Some(private),
            is_fork: Some(repo.fork),
            stargazer_count: None,
            fork_count: None,
            primary_language: None,
            owner_login: Some(repo.owner.login),
        });
    }
    let next = parse_link_next(response.header("link")).and_then(|link| {
        match query.next_cursor(client, &first, link, cursor.map_or(1, |cursor| cursor.page)) {
            Ok(next) => Some(next),
            Err(_) => {
                partial = true;
                None
            }
        }
    });
    Ok(OwnedRepoPage {
        rows,
        next,
        partial,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::transport::{HttpResponse, MockTransport};
    use std::sync::Arc;

    #[tokio::test]
    async fn owned_repositories_follow_only_the_confirmed_numeric_public_cursor() {
        const FILTERS: &str = "type=owner&sort=full_name&direction=asc&per_page=30";
        let transport = Arc::new(MockTransport::new());
        let client = GitHubClient::new(Default::default(), transport.clone());
        let token = Pat::from_str("fixture-query");
        let query = OwnedRepoQuery {
            id: 42,
            login: "some-user".into(),
            own_account: false,
        };
        let first = query.first_url(&client).unwrap();
        let next = format!("https://api.github.com/user/42/repos?{FILTERS}&page=2");
        transport
            .enqueue(Ok(HttpResponse {
                status: 200,
                headers: vec![("link".into(), format!("<{next}>; rel=\"next\""))],
                body: "[]".into(),
            }))
            .await;
        transport
            .enqueue(Ok(HttpResponse {
                status: 200,
                headers: vec![(
                    "x-github-sso".into(),
                    "partial-results; organizations=1".into(),
                )],
                body: "[]".into(),
            }))
            .await;
        let first_page = fetch_owned_repo_page(&client, &token, &query, None, Default::default())
            .await
            .unwrap();
        assert_eq!(first_page.next.as_ref().unwrap().url(), next);
        assert!(!first_page.partial);
        let second_page = fetch_owned_repo_page(
            &client,
            &token,
            &query,
            first_page.next.as_ref(),
            Default::default(),
        )
        .await
        .unwrap();
        assert!(second_page.partial);
        assert!(second_page.next.is_none());

        let invalid = [
            next.replace("user/42/", "user/43/"),
            next.replace("user/42/", "user/"),
            next.replace("api.github.com/", "other.example/"),
            next.replace("type=owner", "type=all"),
            next.replace("page=2", "page=1"),
            format!("{next}&type=owner"),
        ];
        for link in invalid {
            assert!(
                query.next_cursor(&client, &first, link.clone(), 1).is_err(),
                "{link}"
            );
        }
    }
}
