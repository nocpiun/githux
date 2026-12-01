use super::*;
use crate::domain::repository_commits::CommitQuery;

#[tokio::test]
async fn commit_history_persists_ref_and_pinned_page_under_only_the_reading_account() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Arc::new(Fixture::default());
    let service = service(&temp, fixture.clone()).await;
    login(&service, &fixture, 1).await;
    let repository = repository();
    let reference = DynamicRef::new("feature/a+b").unwrap();
    let branch = CommitQuery::First(Some(reference.clone()));
    let summary = CommitQuery::Summary(Some(reference));
    let pinned = CommitQuery::Anchored {
        tip: ObjectSha::new(A).unwrap(),
        page: 2,
    };
    let limits = RepositoryLimits::default();
    let row = |sha| json!([{"sha":sha,"commit":{"message":"Full message\n\nDetails","author":null},"parents":[]}]);
    let session = cached(&service, cache(&temp), 1);
    fixture.headers(
        200,
        row(A),
        &[("link", "<https://api.github.com/repositories/42/commits?sha=refs%2Fheads%2Ffeature%2Fa%2Bb&per_page=30&page=2>; rel=\"next\"")],
    );
    fixture.push(200, row(B));
    for (query, sha) in [(&branch, A), (&pinned, B)] {
        let read = session
            .commit_history(
                &repository,
                query,
                &limits,
                RepositoryCacheMode::OnlinePreferred,
                CancellationToken::default(),
            )
            .await
            .unwrap();
        assert_eq!(read.value.value.entries[0].sha, sha);
    }
    fixture.headers(200, row(A), &[("link", "<?sha=refs%2Fheads%2Ffeature%2Fa%2Bb&per_page=1&page=2>; rel=\"next\", <?sha=refs%2Fheads%2Ffeature%2Fa%2Bb&per_page=1&page=51>; rel=\"last\"")]);
    let read = session
        .commit_history(
            &repository,
            &summary,
            &limits,
            RepositoryCacheMode::OnlinePreferred,
            CancellationToken::default(),
        )
        .await
        .unwrap();
    assert_eq!(read.value.value.total_count, Some(51));
    drop(session);

    let store = cache(&temp);
    let session = cached(&service, store.clone(), 1);
    let count = fixture.count();
    for (query, sha) in [(&branch, A), (&pinned, B)] {
        let read = session
            .commit_history(
                &repository,
                query,
                &limits,
                RepositoryCacheMode::OfflineOnly,
                CancellationToken::default(),
            )
            .await
            .unwrap();
        assert_eq!(
            read.value.provenance.origin,
            RepositoryCacheOrigin::Snapshot
        );
        assert_eq!(read.value.value.entries[0].sha, sha);
    }
    let read = session
        .commit_history(
            &repository,
            &summary,
            &limits,
            RepositoryCacheMode::OfflineOnly,
            CancellationToken::default(),
        )
        .await
        .unwrap();
    assert_eq!(read.value.value.total_count, Some(51));
    assert_eq!(
        read.value.provenance.origin,
        RepositoryCacheOrigin::Snapshot
    );
    assert_eq!(fixture.count(), count);
    fixture.fail(TransportError::Network {
        message: "offline".into(),
    });
    let read = session
        .commit_history(
            &repository,
            &branch,
            &limits,
            RepositoryCacheMode::OnlinePreferred,
            CancellationToken::default(),
        )
        .await
        .unwrap();
    assert!(read.value.provenance.revalidation_failed);
    assert!(read.value.value.has_next);
    let read_first = |mode| {
        session.commit_history(
            &repository,
            &branch,
            &limits,
            mode,
            CancellationToken::default(),
        )
    };
    for (status, headers) in [(403, &[][..]), (503, &[("cache-control", "no-store")][..])] {
        fixture.headers(status, json!({}), headers);
        let failure = read_first(RepositoryCacheMode::OnlinePreferred)
            .await
            .unwrap_err();
        assert!(failure.discard_snapshot);
        assert!(matches!(
            failure.error,
            RepositoryCacheError::Online(RepositoryError::GitHub(
                GitHubError::Forbidden | GitHubError::UnexpectedStatus { status: 503 }
            ))
        ));
        let miss = read_first(RepositoryCacheMode::OfflineOnly)
            .await
            .unwrap_err();
        assert!(matches!(
            miss.error,
            RepositoryCacheError::Miss(CacheMiss::NotCached)
        ));
        fixture.push(200, row(A));
        read_first(RepositoryCacheMode::OnlinePreferred)
            .await
            .unwrap();
    }

    login(&service, &fixture, 2).await;
    let other = cached(&service, store, 2);
    for query in [
        &pinned,
        &summary,
        &CommitQuery::Summary(Some(DynamicRef::new("different-ref").unwrap())),
    ] {
        assert!(matches!(
            other.commit_history(&repository, query, &limits, RepositoryCacheMode::OfflineOnly, CancellationToken::default()).await,
            Err(failure) if matches!(failure.error, RepositoryCacheError::Miss(CacheMiss::NotCached))
        ));
    }
    assert!(!session.verify());
}
