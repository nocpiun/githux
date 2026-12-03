use gpui::{Entity, TestAppContext, VisualTestContext, point, px};

use crate::{
    content::{PreparedBody, PreparedContent},
    domain::{
        AccountKey, AuthEpoch, ContributionCalendar, ContributionDay, ContributionRange,
        ContributionWeek, HostId, ProfileBasic, ProfileGraphqlError, ProfilePinned, ProfileRepo,
        Showcase,
        repository::{
            ObjectSha, ReadmeDescriptor, RepositoryIdentity, RepositoryLocator, RepositoryPath,
        },
    },
    ui::reader::{LinkTarget, ReaderAction},
};

use super::{
    CellLevel, PresentationError, ProfileActionKind, ProfileBinding, ProfileProvenance,
    ProfileTarget, ProfileView, SectionState, render::initials, repository_presentation,
};

fn target(id: u64) -> ProfileTarget {
    ProfileTarget::new(HostId::github(), id)
}

fn binding(id: u64, epoch: u64) -> ProfileBinding {
    ProfileBinding::new(AccountKey::new(id, HostId::github()), AuthEpoch(epoch))
}

fn range() -> ContributionRange {
    ContributionRange::new("2024-02-27", "2024-03-04").unwrap()
}

fn basic(login: &str) -> ProfileBasic {
    ProfileBasic {
        id: 42,
        login: login.into(),
        name: Some("Long Example Name".into()),
        bio: Some("Public bio".into()),
        avatar_url: Some("https://avatars.invalid/not-fetched.png".into()),
        profile_url: Some("https://example.invalid/profile".into()),
        company: Some("Public company".into()),
        location: Some("Public location".into()),
        website_url: Some("https://example.invalid".into()),
        followers: Some(10),
        following: Some(20),
        public_repos: Some(30),
        public_gists: Some(40),
        created_at: Some("2024-01-01T00:00:00Z".into()),
    }
}

fn repo(id: u64, name: &str) -> ProfileRepo {
    ProfileRepo {
        id: Some(id),
        name: name.into(),
        name_with_owner: Some(format!("owner/{name}")),
        description: Some(format!("description {name}")),
        url: Some(format!("https://example.invalid/{name}")),
        is_private: Some(false),
        is_fork: Some(false),
        stargazer_count: Some(id),
        fork_count: Some(0),
        primary_language: Some("Rust".into()),
        owner_login: Some("owner".into()),
    }
}

fn pinned(showcase: Showcase) -> ProfilePinned {
    ProfilePinned {
        repos: vec![],
        total_repos: 0,
        pinned_truncated: false,
        has_pinned_items: !matches!(showcase, Showcase::PopularRepositories(_)),
        showcase_truncated: false,
        showcase,
        errors: vec![],
    }
}

fn day(date: &str, count: u64, level: &str) -> ContributionDay {
    ContributionDay {
        date: date.into(),
        count,
        level: level.into(),
        color: "not-a-css-value".into(),
    }
}

fn calendar(days: Vec<ContributionDay>) -> ContributionCalendar {
    ContributionCalendar {
        weeks: vec![ContributionWeek { days }],
        months: vec![],
        total_contributions: 42,
        errors: vec![],
    }
}

fn long_range_days() -> Vec<ContributionDay> {
    let mut result = Vec::new();
    let (mut year, mut month, mut date) = (2023, 3, 1);
    for index in 0..366 {
        result.push(day(
            &format!("{year:04}-{month:02}-{date:02}"),
            index,
            "FIRST_QUARTILE",
        ));
        date += 1;
        let days = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if year == 2024 => 29,
            2 => 28,
            _ => unreachable!(),
        };
        if date > days {
            date = 1;
            month += 1;
            if month > 12 {
                month = 1;
                year += 1;
            }
        }
    }
    result
}

fn readme(login: &str, text: &str) -> PreparedContent {
    let locator = RepositoryLocator::new(login, login).unwrap();
    let repository = RepositoryIdentity { id: 42, locator };
    let sha = ObjectSha::new("a".repeat(40)).unwrap();
    PreparedContent {
        identity: crate::domain::blob::BlobIdentity::from_readme(&ReadmeDescriptor {
            repository,
            commit: sha.clone(),
            path: RepositoryPath::new("README.md").unwrap(),
            blob: sha,
            size: text.len() as u64,
        }),
        body: PreparedBody::Utf8 {
            text: text.into(),
            has_bom: false,
        },
    }
}

#[test]
fn repository_pin_policy_preserves_order_and_uncertainty() {
    let ordered = pinned(Showcase::PinnedRepositories(vec![
        repo(3, "third"),
        repo(1, "first"),
    ]));
    let ordered = ProfilePinned {
        repos: vec![repo(8, "z-first"), repo(2, "a-second")],
        total_repos: 2,
        ..ordered
    };
    let view = repository_presentation(&ordered);
    assert_eq!(view.title, "Pinned repositories");
    assert_eq!(
        view.repositories
            .iter()
            .map(|repo| repo.id)
            .collect::<Vec<_>>(),
        vec![Some(8), Some(2)]
    );

    let popular = repository_presentation(&pinned(Showcase::PopularRepositories(vec![
        repo(2, "popular-b"),
        repo(99, "popular-a"),
    ])));
    assert_eq!(popular.title, "Popular repositories");
    assert_eq!(popular.repositories[0].name, "popular-b");

    for showcase in [
        Showcase::PinnedGistsOnly { gists: 3 },
        Showcase::Truncated {
            repositories: vec![repo(1, "prefix")],
            gists: 2,
        },
        Showcase::Unclassified,
    ] {
        let view = repository_presentation(&pinned(showcase));
        assert_eq!(view.title, "Pinned repositories");
        assert!(view.note.is_some());
    }
}

#[test]
fn mixed_and_gist_only_show_repository_pins_and_an_explicit_hint() {
    let mixed = ProfilePinned {
        repos: vec![repo(1, "one")],
        total_repos: 1,
        ..pinned(Showcase::PinnedWithGists {
            repositories: vec![repo(2, "showcase-order")],
            gists: 2,
        })
    };
    let view = repository_presentation(&mixed);
    assert_eq!(view.repositories[0].name, "one");
    assert!(view.note.unwrap().contains("2 gist pins"));

    let gist_only = repository_presentation(&pinned(Showcase::PinnedGistsOnly { gists: 1 }));
    assert!(gist_only.repositories.is_empty());
    let note = gist_only.note.unwrap();
    assert!(note.contains("gist pin"));
    assert!(gist_only.empty.unwrap().contains("not proof"));
}

#[test]
fn real_empty_partial_denied_and_truncated_are_not_complete_empty() {
    let empty = repository_presentation(&pinned(Showcase::PopularRepositories(vec![])));
    assert_eq!(empty.title, "Popular repositories");
    assert!(empty.repositories.is_empty());
    assert!(empty.note.is_none());

    let partial = ProfilePinned {
        errors: vec![ProfileGraphqlError {
            kind: crate::domain::GraphqlErrorKind::Forbidden,
            path: vec!["user".into()],
        }],
        ..pinned(Showcase::PopularRepositories(vec![]))
    };
    assert!(
        repository_presentation(&partial)
            .note
            .unwrap()
            .contains("GitHub could not load parts of this showcase")
    );

    let truncated = ProfilePinned {
        repos: vec![repo(1, "first")],
        total_repos: 7,
        pinned_truncated: true,
        showcase_truncated: true,
        ..pinned(Showcase::Truncated {
            repositories: vec![repo(1, "first")],
            gists: 0,
        })
    };
    assert!(
        repository_presentation(&truncated)
            .note
            .unwrap()
            .contains("prefix")
    );
    assert!(
        PresentationError::Forbidden
            .message()
            .contains("authorization")
    );
}

#[test]
fn missing_basic_fields_have_initials_and_no_private_inference() {
    let sparse = ProfileBasic {
        name: None,
        bio: None,
        avatar_url: None,
        company: None,
        location: None,
        website_url: None,
        followers: None,
        following: None,
        public_repos: None,
        public_gists: None,
        created_at: None,
        ..basic("single-login")
    };
    assert_eq!(initials(&sparse), "S");
    assert_eq!(initials(&basic("irrelevant")), "LE");
    let unicode = ProfileBasic {
        name: Some("李 小明".into()),
        ..basic("x")
    };
    assert_eq!(initials(&unicode), "李小");
}

fn setup(cx: &mut TestAppContext) {
    cx.update(ely_core::init_for_tests);
    cx.update(|cx| {
        ely_core::theme::Theme::update(cx, |theme| {
            theme.font_family = "Noto Sans".into();
            theme.mono_family = "Google Sans Code".into();
        })
    });
}

fn open(cx: &mut TestAppContext) -> (Entity<ProfileView>, &mut VisualTestContext) {
    setup(cx);
    let (view, cx) = cx.add_window_view(|window, cx| {
        ProfileView::new(target(42), binding(7, 1), range(), window, cx)
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (view, cx)
}

fn publish_ready(view: &Entity<ProfileView>, cx: &mut VisualTestContext) {
    let request = view.read_with(cx, |view, _| view.request());
    view.update_in(cx, |view, window, cx| {
        assert!(view.update_basic(&request, SectionState::Ready(basic("person")), cx));
        assert!(view.update_repositories(
            &request,
            SectionState::Ready(ProfilePinned {
                repos: vec![repo(1, "one"), repo(2, "two")],
                total_repos: 2,
                ..pinned(Showcase::PinnedRepositories(vec![]))
            }),
            cx
        ));
        assert!(view.update_contributions(
            &request,
            &range(),
            SectionState::Ready(calendar(vec![
                day("2024-02-27", 0, "NONE"),
                day("2024-02-28", 1, "FIRST_QUARTILE"),
                day("2024-02-29", 2, "SECOND_QUARTILE"),
                day("2024-03-04", 3, "FUTURE_LEVEL"),
            ])),
            cx
        ));
        assert!(view.update_readme(
            &request,
            SectionState::Ready(readme(
                "person",
                "# Public README\n\n[external](https://example.com)"
            )),
            window,
            cx
        ));
    });
    cx.run_until_parked();
}

#[gpui::test]
fn binding_changes_invalidate_all_sections_and_stale_updates(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let old = view.read_with(cx, |view, _| view.request());
    publish_ready(&view, cx);
    view.update_in(cx, |view, window, cx| {
        view.emit(ProfileActionKind::Profile, window, cx)
    });
    let new = view.update_in(cx, |view, _, cx| {
        view.bind(target(99), binding(8, 2), range(), cx)
    });
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| {
        matches!(view.basic(), SectionState::Loading)
            && matches!(view.repositories(), SectionState::Loading)
            && matches!(view.contributions(), SectionState::Loading)
            && matches!(view.readme_state(), SectionState::Loading)
            && view.reader().is_none()
            && view.last_action().is_none()
    }));
    let rejected = view.update_in(cx, |view, window, cx| {
        !view.update_basic(&old, SectionState::Ready(basic("old")), cx)
            && !view.update_repositories(
                &old,
                SectionState::Ready(pinned(Showcase::PopularRepositories(vec![]))),
                cx,
            )
            && !view.update_contributions(&old, &range(), SectionState::Ready(calendar(vec![])), cx)
            && !view.update_readme(
                &old,
                SectionState::Error(PresentationError::Offline),
                window,
                cx,
            )
    });
    assert!(rejected);
    assert!(view.read_with(cx, |view, _| view.accepts(&new)));
    assert!(cx.debug_bounds("profile-basic").is_none());
}

#[gpui::test]
fn partial_failures_do_not_blank_successful_sections(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    let request = view.read_with(cx, |view, _| view.request());
    view.update(cx, |view, cx| {
        assert!(view.update_repositories(
            &request,
            SectionState::Error(PresentationError::Forbidden),
            cx
        ));
        assert!(!view.update_contributions(
            &request,
            &ContributionRange::new("2023-01-01", "2023-12-31").unwrap(),
            SectionState::Error(PresentationError::Unavailable),
            cx
        ));
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("profile-basic").is_some());
    assert!(cx.debug_bounds("profile-readme-reader").is_some());
    assert!(cx.debug_bounds("profile-section-error").is_some());
    assert!(cx.debug_bounds("profile-contribution-day-0").is_some());
}

#[gpui::test]
fn flow_readme_reports_its_whole_document_and_outer_scroll_reaches_later_sections(
    cx: &mut TestAppContext,
) {
    let text = "# Profile README

"
        .to_string()
        + &(0..18)
            .map(|index| {
                format!(
                    "Paragraph {index}: 中文介绍、long English prose and a little more detail for wrapping.

"
                )
            })
            .collect::<String>()
        + "## End marker

The final sentence is still inside the document.
";
    let (view, cx) = open(cx);
    let request = view.read_with(cx, |view, _| view.request());
    view.update_in(cx, |view, window, cx| {
        assert!(view.update_basic(&request, SectionState::Ready(basic("person")), cx));
        assert!(view.update_repositories(
            &request,
            SectionState::Ready(ProfilePinned {
                repos: vec![repo(1, "one"), repo(2, "two")],
                total_repos: 2,
                ..pinned(Showcase::PinnedRepositories(vec![]))
            }),
            cx
        ));
        assert!(view.update_contributions(
            &request,
            &range(),
            SectionState::Ready(calendar(vec![
                day("2024-02-27", 0, "NONE"),
                day("2024-02-28", 1, "FIRST_QUARTILE"),
            ])),
            cx
        ));
        assert!(view.update_readme(
            &request,
            SectionState::Ready(readme("person", &text)),
            window,
            cx
        ));
    });
    cx.simulate_resize(gpui::size(px(880.0), px(560.0)));
    frames(cx);
    frames(cx);

    let reader = view.read_with(cx, |view, _| view.reader().unwrap().clone());
    assert!(reader.read_with(cx, |reader, _| reader.is_flow()));
    let wrapper = cx.debug_bounds("profile-readme-reader").unwrap();
    let document = cx
        .debug_bounds("reader-markdown")
        .expect("Flow document is laid out");
    assert!(
        document.size.height > px(400.0),
        "the README must expose real document height, got {document:?}"
    );
    assert!(
        wrapper.size.height >= document.size.height - px(2.0),
        "the Profile wrapper must not shrink the Flow document: {wrapper:?} vs {document:?}"
    );
    // The title, a middle paragraph and the end marker are all inside the document bounds.
    let heading = cx.debug_bounds("markdown-heading-0").unwrap();
    let middle = cx.debug_bounds("markdown-block-10").unwrap();
    let end = cx.debug_bounds("markdown-heading-19").unwrap();
    assert!(heading.top() >= document.top() && middle.top() > heading.bottom());
    assert!(
        end.bottom() <= document.bottom() + px(1.0),
        "{end:?} vs {document:?}"
    );
    assert!(
        end.top() > middle.bottom(),
        "the last section lies below the middle of the document"
    );
    // Only the Profile page scrolls: moving it brings the later sections into view.
    let page_before = view.read_with(cx, |view, _| view.page_scroll.offset().y);
    view.update(cx, |view, _| {
        let max = view.page_scroll.max_offset().y;
        view.page_motion.set_offset(point(px(0.0), -max));
    });
    frames(cx);
    assert!(view.read_with(cx, |view, _| view.page_scroll.offset().y) < page_before);
    let repositories = cx.debug_bounds("profile-repositories-section").unwrap();
    assert!(
        repositories.top() < px(560.0),
        "outer scrolling reaches Pinned repositories: {repositories:?}"
    );
    assert!(cx.debug_bounds("profile-contribution-day-0").is_some());
    // All contribution cells are reachable and not clipped
    let last_day = cx.debug_bounds("profile-contribution-day-3").unwrap();
    assert!(
        last_day.bottom() <= px(560.0),
        "last contribution cell remains visible/reachable when scrolled to bottom: {last_day:?}"
    );
}

#[gpui::test]
fn readme_uses_reader_and_actions_keep_the_current_target(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    assert!(cx.debug_bounds("reader-markdown").is_some());
    let reader_bounds = cx.debug_bounds("profile-readme-reader").unwrap();
    // No profile-owned fixed viewport: the wrapper is sized by its parent flow and the reader
    // itself owns no vertical scrollbar here (the shared Reader Flow API is still external).
    assert!(reader_bounds.size.height > px(0.0));
    assert!(
        cx.debug_bounds("profile-readme-scrollbar-y").is_none(),
        "Profile must not add a second vertical scroll owner"
    );
    let reader = view.read_with(cx, |view, _| view.reader().unwrap().clone());
    reader.update_in(cx, |reader, window, cx| {
        reader.handle_link("https://example.com/docs", window, cx)
    });
    let action = view.read_with(cx, |view, _| view.last_action().cloned().unwrap());
    assert_eq!(action.request.target, target(42));
    assert!(matches!(
        action.kind,
        ProfileActionKind::Readme(ReaderAction::Link(LinkTarget::External { .. }))
    ));
}

#[gpui::test]
fn confirmed_readme_absence_omits_the_whole_optional_section(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    cx.simulate_resize(gpui::size(px(880.0), px(700.0)));
    frames(cx);
    assert!(cx.debug_bounds("profile-readme-section").is_some());
    let with_readme = cx
        .debug_bounds("profile-repositories-section")
        .unwrap()
        .top();

    let request = view.read_with(cx, |view, _| view.request());
    view.update(cx, |view, cx| {
        assert!(view.set_readme_unavailable(&request, "No root README.", cx));
    });
    frames(cx);

    assert!(
        cx.debug_bounds("profile-readme-section").is_none(),
        "the entire optional README section, including its border and header, is omitted"
    );
    assert!(cx.debug_bounds("profile-readme-reader").is_none());
    assert!(cx.debug_bounds("profile-readme-unavailable").is_none());
    assert!(cx.debug_bounds("profile-readme-error").is_none());
    assert!(
        cx.debug_bounds("profile-section-error").is_none(),
        "a confirmed absence is not an error panel"
    );
    assert!(view.read_with(cx, |view, _| view.reader().is_none()));
    // No leftover gap: the following section rises to the normal inter-section spacing.
    let without_readme = cx
        .debug_bounds("profile-repositories-section")
        .unwrap()
        .top();
    assert!(
        without_readme < with_readme,
        "removing the section must not leave an empty gap: {without_readme:?} vs {with_readme:?}"
    );
    // Unrelated sections stay usable.
    assert!(cx.debug_bounds("profile-repository-0").is_some());
    assert!(cx.debug_bounds("profile-contribution-day-0").is_some());
}

#[gpui::test]
fn actionable_readme_failure_keeps_a_compact_mark_not_absence(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    let request = view.read_with(cx, |view, _| view.request());
    view.update_in(cx, |view, window, cx| {
        assert!(view.update_readme(
            &request,
            SectionState::Error(PresentationError::RateLimited),
            window,
            cx
        ));
    });
    cx.run_until_parked();

    assert!(
        cx.debug_bounds("profile-readme-error").is_some(),
        "a real failure keeps one compact warning mark"
    );
    assert!(cx.debug_bounds("profile-readme-unavailable").is_none());
    assert!(
        cx.debug_bounds("profile-section-error").is_none(),
        "the README does not use the large shared error panel"
    );
    assert!(cx.debug_bounds("profile-readme-reader").is_none());
    assert!(view.read_with(cx, |view, _| view.reader().is_none()));
    // The internal state still distinguishes a failure from a confirmed absence.
    assert!(view.read_with(cx, |view, _| matches!(
        view.readme_state(),
        SectionState::Error(PresentationError::RateLimited)
    )));
}

#[gpui::test]
fn ready_to_absent_to_another_account_never_reuses_the_old_reader(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    let old_reader = view.read_with(cx, |view, _| view.reader().unwrap().clone());
    let request = view.read_with(cx, |view, _| view.request());
    view.update(cx, |view, cx| {
        assert!(view.set_readme_unavailable(&request, "absent", cx));
    });
    assert!(view.read_with(cx, |view, _| view.reader().is_none()));
    // The detached reader cannot emit into the page any more.
    old_reader.update_in(cx, |reader, window, cx| {
        reader.handle_link("https://example.invalid/old", window, cx)
    });
    assert!(view.read_with(cx, |view, _| view.last_action().is_none()));

    // A new account gets a new binding and only its own README is mounted.
    view.update_in(cx, |view, window, cx| {
        let request = view.bind(target(99), binding(8, 2), range(), cx);
        assert!(view.update_readme(
            &request,
            SectionState::Ready(readme("other", "# Other account")),
            window,
            cx
        ));
    });
    let owner = view.read_with(cx, |view, cx| {
        view.reader()
            .expect("the new README mounts a reader")
            .read(cx)
            .context()
            .owner()
            .to_string()
    });
    assert_eq!(
        owner, "other",
        "the page shows the new account's README only"
    );
}

#[gpui::test]
fn replaced_readme_cannot_emit_and_rebind_drops_focused_actions(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    let old_reader = view.read_with(cx, |view, _| view.reader().unwrap().clone());
    view.update_in(cx, |view, window, cx| {
        let request = view.request();
        view.update_readme(
            &request,
            SectionState::Ready(readme("person", "new body")),
            window,
            cx,
        );
        view.repository_focus_for_test().focus(window, cx);
    });
    old_reader.update_in(cx, |reader, window, cx| {
        reader.handle_link("https://example.invalid/old", window, cx);
    });
    assert!(view.read_with(cx, |view, _| view.last_action().is_none()));
    view.update_in(cx, |view, _, cx| {
        view.bind(target(42), binding(9, 5), range(), cx);
    });
    publish_ready(&view, cx);
    cx.simulate_keystrokes("enter");
    assert!(view.read_with(cx, |view, _| view.last_action().is_none()));
}

#[gpui::test]
fn repository_actions_use_typed_stable_resource_and_keyboard(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    cx.simulate_resize(gpui::size(px(880.0), px(560.0)));
    frames(cx);
    view.update_in(cx, |view, window, cx| {
        view.repository_focus_for_test().focus(window, cx);
    });
    cx.simulate_keystrokes("right enter");
    let action = view.read_with(cx, |view, _| view.last_action().cloned().unwrap());
    let ProfileActionKind::Repository(repository) = action.kind else {
        panic!("expected repository action");
    };
    assert_eq!(repository.id, Some(2));
    assert_eq!(repository.name_with_owner, "owner/two");
    assert_eq!(action.request.binding, binding(7, 1));
    view.update(cx, |view, cx| {
        let request = view.request();
        view.update_repositories(
            &request,
            SectionState::Ready(ProfilePinned {
                repos: vec![
                    repo(1, "one"),
                    repo(2, "two"),
                    repo(3, "three"),
                    repo(4, "four"),
                ],
                total_repos: 4,
                ..pinned(Showcase::PinnedRepositories(vec![]))
            }),
            cx,
        );
    });
    cx.simulate_keystrokes("home down enter");
    let action = view.read_with(cx, |view, _| view.last_action().cloned().unwrap());
    assert!(
        matches!(action.kind, ProfileActionKind::Repository(repository) if repository.id == Some(3))
    );
    cx.simulate_keystrokes("right up enter");
    let action = view.read_with(cx, |view, _| view.last_action().cloned().unwrap());
    assert!(
        matches!(action.kind, ProfileActionKind::Repository(repository) if repository.id == Some(2))
    );
    cx.simulate_keystrokes("right enter");
    let action = view.read_with(cx, |view, _| view.last_action().cloned().unwrap());
    assert!(
        matches!(action.kind, ProfileActionKind::Repository(repository) if repository.id == Some(2)),
        "Right at a row edge stays in that row"
    );
}

#[gpui::test]
fn normal_cards_reflow_and_keyboard_follow_the_actual_columns(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    view.update(cx, |view, cx| {
        let request = view.request();
        view.update_repositories(
            &request,
            SectionState::Ready(ProfilePinned {
                repos: vec![
                    repo(1, "one"),
                    repo(2, "two"),
                    repo(3, "three"),
                    repo(4, "four"),
                ],
                total_repos: 4,
                ..pinned(Showcase::PinnedRepositories(vec![]))
            }),
            cx,
        );
    });
    cx.simulate_resize(gpui::size(px(1100.0), px(800.0)));
    frames(cx);
    let first = cx.debug_bounds("profile-repository-0").unwrap();
    let second = cx.debug_bounds("profile-repository-1").unwrap();
    let third = cx.debug_bounds("profile-repository-2").unwrap();
    assert_eq!(first.top(), second.top());
    assert!(third.top() >= first.bottom());
    assert!(
        second.right() <= px(1100.0),
        "first={first:?} second={second:?}"
    );
    cx.simulate_resize(gpui::size(px(600.0), px(560.0)));
    frames(cx);
    let first = cx.debug_bounds("profile-repository-0").unwrap();
    let second = cx.debug_bounds("profile-repository-1").unwrap();
    assert!(second.top() >= first.bottom());
    assert!(second.right() <= px(600.0));
    view.update_in(cx, |view, window, cx| {
        view.repository_focus_for_test().focus(window, cx)
    });
    cx.simulate_keystrokes("home down enter");
    assert!(
        matches!(view.read_with(cx, |view, _| view.last_action().cloned()),
        Some(action) if matches!(&action.kind, ProfileActionKind::Repository(repo) if repo.id == Some(2)))
    );
}

#[gpui::test]
fn public_metadata_stays_inside_the_minimum_window(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    cx.simulate_resize(gpui::size(px(880.0), px(560.0)));
    frames(cx);
    let header = cx.debug_bounds("profile-basic").unwrap();
    let metadata = cx.debug_bounds("profile-public-metadata").unwrap();
    assert!(
        metadata.right() <= header.right() + px(1.0),
        "{metadata:?} vs {header:?}"
    );
    let name = cx.debug_bounds("profile-name").unwrap();
    let login = cx.debug_bounds("profile-login").unwrap();
    assert!(login.top() >= name.bottom(), "login belongs below the name");
    assert!(metadata.top() >= login.bottom());
    assert!(
        header.size.height < px(180.0),
        "short identity does not become a hero card"
    );
}

#[gpui::test]
fn long_metadata_and_website_wrap_and_truncate_inside_bounds(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let request = view.read_with(cx, |view, _| view.request());
    let mut custom_basic = basic("person");
    custom_basic.website_url = Some(
        "https://very-long-subdomain-that-exceeds-the-width-of-a-narrow-window.example.com/a/very/long/path/name"
            .into(),
    );
    custom_basic.location = Some(
        "An extremely long location description that should also be safely bounded within the header column"
            .into(),
    );
    view.update_in(cx, |view, _, cx| {
        assert!(view.update_basic(&request, SectionState::Ready(custom_basic), cx));
    });
    cx.simulate_resize(gpui::size(px(600.0), px(560.0)));
    frames(cx);
    let header = cx.debug_bounds("profile-basic").unwrap();
    let website = cx.debug_bounds("profile-website").unwrap();
    let metadata = cx.debug_bounds("profile-public-metadata").unwrap();
    assert!(
        website.right() <= header.right() + px(1.0),
        "long website link {website:?} must stay within header bounds {header:?}"
    );
    assert!(
        metadata.right() <= header.right() + px(1.0),
        "metadata row {metadata:?} must stay within header bounds {header:?}"
    );
}

#[gpui::test]
fn header_links_and_account_rebind_do_not_infer_authorization(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    cx.simulate_resize(gpui::size(px(880.0), px(560.0)));
    frames(cx);
    let website = cx.debug_bounds("profile-website").unwrap();
    let header = cx.debug_bounds("profile-basic").unwrap();
    // Website link must not stretch to cover blank flex space in the column
    assert!(
        website.right() < header.right() - px(50.0),
        "website hit area must not span full container width: {website:?} vs {header:?}"
    );
    // Clicking past the link hit area must not trigger external navigation
    cx.simulate_click(
        point(website.right() + px(20.0), website.center().y),
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
    assert!(
        view.read_with(cx, |view, _| view.last_action().is_none()),
        "clicking blank space past website link must not emit an action"
    );
    cx.simulate_click(website.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(matches!(
        view.read_with(cx, |view, _| view.last_action().cloned()),
        Some(action) if matches!(action.kind, ProfileActionKind::ExternalLink { .. })
    ));
    let rebound = view.update_in(cx, |view, _, cx| {
        view.bind(target(42), binding(8, 4), range(), cx)
    });
    assert_eq!(rebound.target, target(42));
    assert_eq!(rebound.binding, binding(8, 4));
    assert!(rebound.generation > 0);
    assert!(view.read_with(cx, |view, _| view.last_action().is_none()));
}

#[gpui::test]
fn heatmap_hover_focus_and_keyboard_expose_real_day_data(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    view.update_in(cx, |view, window, cx| {
        view.heatmap_focus_for_test().focus(window, cx);
    });
    cx.simulate_keystrokes("down down");
    assert_eq!(
        view.read_with(cx, |view, _| view.selected_day_detail()),
        Some("2024-02-29: 2 contributions".into())
    );
    cx.simulate_keystrokes("home right");
    assert_eq!(
        view.read_with(cx, |view, _| view.selected_day_detail()),
        Some("2024-03-04: 3 contributions; level unavailable".into())
    );
    cx.simulate_keystrokes("home down down");
    assert!(cx.debug_bounds("profile-day-detail").is_some());
    let leap = cx.debug_bounds("profile-contribution-day-2").unwrap();
    cx.simulate_mouse_move(leap.center(), None, gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view.selected_day_detail()),
        Some("2024-02-29: 2 contributions".into())
    );
    cx.simulate_keystrokes("end");
    assert_eq!(
        view.read_with(cx, |view, _| view.selected_day_detail()),
        Some("2024-03-04: 3 contributions; level unavailable".into())
    );
    let model = view.read_with(cx, |view, _| view.heatmap_model().unwrap());
    assert_eq!(model.missing_days, 3);
    assert_eq!(model.observed_days, 4);
    assert!(matches!(
        model.weeks[0].days[6].level(),
        Some(CellLevel::Unknown)
    ));
}

#[gpui::test]
fn page_wheel_reaches_sections_below_the_viewport(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    cx.simulate_resize(gpui::size(px(880.0), px(560.0)));
    frames(cx);
    let before = cx.debug_bounds("profile-repositories-section").unwrap();
    let header = cx.debug_bounds("profile-basic").unwrap();
    cx.simulate_mouse_move(header.center(), None, gpui::Modifiers::none());
    cx.simulate_event(gpui::ScrollEvent {
        position: header.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-300.0))),
        modifiers: gpui::Modifiers::none(),
        touch_phase: Default::default(),
        source: gpui::ScrollSource::Pointer,
    });
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.page_scroll.offset().y < px(0.0)));
    let after = cx.debug_bounds("profile-repositories-section").unwrap();
    assert!(after.top() < before.top());

    view.update(cx, |view, _| view.show_page_scrollbar_for_test());
    cx.run_until_parked();
    let thumb = cx.debug_bounds("profile-page-scrollbar-thumb").unwrap();
    let start = thumb.center();
    cx.simulate_mouse_move(start, None, gpui::Modifiers::none());
    cx.simulate_mouse_down(start, gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.run_until_parked();
    for step in 1..=3 {
        cx.simulate_mouse_move(
            start + point(px(0.0), px(5.0 * step as f32)),
            gpui::MouseButton::Left,
            gpui::Modifiers::none(),
        );
        cx.run_until_parked();
    }
    cx.simulate_mouse_up(
        start + point(px(0.0), px(15.0)),
        gpui::MouseButton::Left,
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view.page_dragging_for_test()),
        None
    );
    let before_wheel = view.read_with(cx, |view, _| view.page_scroll.offset().y);
    // Drive the page's real scroll target the same way its wheel overlay does. With the README
    // still owning a Reader viewport, pointer input over the inner document belongs to the reader;
    // the page's own target is asserted here without claiming the shared Reader Flow is present.
    view.update(cx, |view, _| {
        view.page_motion
            .set_offset(point(px(0.0), before_wheel - px(30.0)));
    });
    cx.run_until_parked();
    assert!(
        view.read_with(cx, |view, _| view.page_scroll.offset().y < before_wheel),
        "the Profile page still owns its own scroll target"
    );
}

#[gpui::test]
fn repository_descriptions_use_up_to_three_real_lines_and_grow_the_card(cx: &mut TestAppContext) {
    // Four cards in one real grid: one-, two-, three- and more-than-three-line descriptions.
    let (view, cx) = open(cx);
    let request = view.read_with(cx, |view, _| view.request());
    let descriptions = [
        "Short one-line description.",
        "A two-line description that keeps wrapping once when the card is narrow enough for two lines.",
        "A three-line description that wraps across three lines on a narrow card, still fitting exactly without any character guessing or truncation.",
        "A deliberately long description that keeps going well past three full lines, forcing the third line to end with an ellipsis while the card still keeps only the height of three lines. This tail must never expand the card to its full text height.",
    ];
    view.update_in(cx, |view, window, cx| {
        let mut repos = Vec::new();
        for (index, description) in descriptions.iter().enumerate() {
            let mut item = repo(index as u64 + 1, &format!("card-{index}"));
            item.description = Some(description.to_string());
            repos.push(item);
        }
        assert!(view.update_basic(&request, SectionState::Ready(basic("person")), cx));
        assert!(view.update_repositories(
            &request,
            SectionState::Ready(ProfilePinned {
                repos,
                total_repos: 4,
                ..pinned(Showcase::PinnedRepositories(vec![]))
            }),
            cx
        ));
        assert!(view.update_contributions(
            &request,
            &range(),
            SectionState::Ready(calendar(vec![])),
            cx
        ));
        assert!(view.update_readme(
            &request,
            SectionState::Unavailable("No README".into()),
            window,
            cx
        ));
    });
    cx.simulate_resize(gpui::size(px(680.0), px(900.0)));
    frames(cx);
    frames(cx);
    let card = |index: usize, cx: &mut VisualTestContext| {
        cx.debug_bounds(Box::leak(
            format!("profile-repository-{index}").into_boxed_str(),
        ))
        .unwrap_or_else(|| panic!("card {index}"))
    };
    let description = |index: usize, cx: &mut VisualTestContext| {
        cx.debug_bounds(Box::leak(
            format!("profile-repository-description-{index}").into_boxed_str(),
        ))
        .unwrap_or_else(|| panic!("description {index}"))
    };
    let one = card(0, cx);
    let two = card(1, cx);
    let longer = card(3, cx);
    let one_line = description(0, cx).size.height;
    let two_lines = description(1, cx).size.height;
    // 1 → 2 lines: both the text box and the whole card really grow.
    assert!(
        two_lines > one_line * 1.5,
        "a two-line description occupies two real lines: {two_lines:?} vs {one_line:?}"
    );
    assert!(
        two.size.height > one.size.height,
        "a two-line card ({:?}) is taller than a one-line card ({:?})",
        two.size,
        one.size
    );
    // The >3-line description is clamped by real line layout to exactly three line boxes: it
    // never grows to the full overflowing paragraph and never expands the card past three lines.
    let clamped = description(3, cx).size.height;
    assert!(
        clamped <= one_line * 3.05,
        "more than three lines render as three lines: {clamped:?} vs one line {one_line:?}"
    );
    let three_line_card_growth = (clamped - one_line) + px(1.0);
    assert!(
        longer.size.height <= one.size.height + three_line_card_growth + px(1.0),
        "the card only grows by the three-line description: {:?} vs {:?}",
        longer.size,
        one.size
    );
    // The card is no longer pinned to a fixed 94px viewport: a taller description yields a
    // taller card than a short one.
    assert!(
        longer.size.height > one.size.height,
        "cards grow with their descriptions"
    );
    // A wider window wraps the same text into fewer lines, and the card shrinks with it.
    let narrow_two = card(1, cx).size.height;
    cx.simulate_resize(gpui::size(px(1200.0), px(900.0)));
    frames(cx);
    frames(cx);
    let wide_two = card(1, cx);
    assert!(
        wide_two.size.height <= narrow_two,
        "a wide layout does not add wrapped lines: {:?} vs {narrow_two:?}",
        wide_two.size
    );
}

#[gpui::test]
fn repository_card_stats_align_with_the_card_content_edge(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    let card = cx.debug_bounds("profile-repository-0").unwrap();
    let stats = cx.debug_bounds("profile-repository-stats-0").unwrap();
    let description = cx.debug_bounds("profile-repository-description-0").unwrap();
    assert!(
        (stats.left() - card.left() - px(12.0)).abs() <= px(1.0),
        "stats start at {stats:?}, card content edge is {:?}",
        card.left() + px(12.0)
    );
    assert!(
        (description.left() - stats.left()).abs() <= px(1.0),
        "description keeps the same content edge: {description:?} vs {stats:?}"
    );
    assert!(
        stats.left() >= card.left(),
        "the footer never escapes the card's content box"
    );
}

#[gpui::test]
fn long_content_and_long_ranges_stay_bounded(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let request = view.read_with(cx, |view, _| view.request());
    view.update_in(cx, |view, window, cx| {
        let long_range = ContributionRange::new("2023-03-01", "2024-02-29").unwrap();
        let new_request = view.bind(target(42), binding(7, 1), long_range.clone(), cx);
        assert!(view.update_basic(
            &new_request,
            SectionState::Ready(ProfileBasic {
                bio: Some("long public bio ".repeat(100)),
                company: Some("long-public-company-".repeat(30)),
                ..basic("person")
            }),
            cx
        ));
        assert!(view.update_repositories(
            &new_request,
            SectionState::Ready(ProfilePinned {
                repos: vec![ProfileRepo {
                    description: Some("long repository description ".repeat(100)),
                    ..repo(1, "long")
                }],
                total_repos: 1,
                ..pinned(Showcase::PinnedRepositories(vec![]))
            }),
            cx
        ));
        assert!(view.update_contributions(
            &new_request,
            &long_range,
            SectionState::Ready(calendar(long_range_days())),
            cx
        ));
        assert!(view.update_readme(
            &new_request,
            SectionState::Ready(readme(
                "person",
                &("# Long\n\n".to_string() + &"word ".repeat(5000))
            )),
            window,
            cx
        ));
        let _ = request;
    });
    cx.simulate_resize(gpui::size(px(880.0), px(560.0)));
    frames(cx);
    assert!(cx.debug_bounds("profile-basic").is_some());
    assert!(cx.debug_bounds("profile-repositories-section").is_some());
    assert!(cx.debug_bounds("profile-readme-reader").is_some());
    let graph = cx.debug_bounds("profile-heatmap-grid").unwrap();
    let wide_reach = view.read_with(cx, |view, _| view.heatmap_scroll.max_offset().x);
    cx.simulate_resize(gpui::size(px(600.0), px(560.0)));
    frames(cx);
    assert!(
        view.read_with(cx, |view, _| view.heatmap_scroll.max_offset().x
            > wide_reach)
    );
    let max = view.read_with(cx, |view, _| view.heatmap_scroll.max_offset().x);
    view.update(cx, |view, _| {
        view.heatmap_motion
            .set_axis_offset(gpui::Axis::Horizontal, -max)
    });
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.heatmap_scroll.offset().x < px(0.0)));
    assert!(view.read_with(cx, |view, _| view.heatmap_scroll.offset().x
        >= -view.heatmap_scroll.max_offset().x));
    view.update_in(cx, |view, window, cx| {
        view.heatmap_focus_for_test().focus(window, cx);
    });
    cx.simulate_keystrokes("home end");
    let max = view.read_with(cx, |view, _| view.heatmap_scroll.max_offset().x);
    assert!(view.read_with(cx, |view, _| {
        (view.heatmap_scroll.offset().x + max).abs() <= px(1.0)
    }));
    assert_eq!(
        view.read_with(cx, |view, _| view.selected_day_detail()),
        Some("2024-02-29: 365 contributions".into())
    );
    cx.simulate_keystrokes("home");
    assert_eq!(
        view.read_with(cx, |view, _| view.heatmap_scroll.offset().x),
        px(0.0)
    );
    assert_eq!(
        view.read_with(cx, |view, _| view.selected_day_detail()),
        Some("2023-03-01: 0 contributions".into())
    );
    view.update_in(cx, |view, _, _| {
        let started = std::time::Instant::now() - std::time::Duration::from_millis(60);
        assert!(
            view.page_motion
                .wheel(started, -50.0, gpui::Axis::Vertical, false, false)
        );
        assert!(
            view.heatmap_motion
                .wheel(started, -50.0, gpui::Axis::Horizontal, false, false)
        );
        view.advance_scroll(started + std::time::Duration::from_millis(60), false);
        assert!(view.page_motion.is_animating());
        assert!(view.page_scroll.offset().y < px(0.0));
        assert!(
            view.heatmap_scroll.offset().x < px(0.0),
            "both regions advance in the same frame"
        );
    });
    let day = cx.debug_bounds("profile-contribution-day-0").unwrap();
    assert!(
        day.top() > graph.top(),
        "months have their own row above days"
    );
    assert!(day.size.height < graph.size.height / 7.0);
}

#[gpui::test]
fn historical_and_partial_provenance_badges_and_section_retries_work(cx: &mut TestAppContext) {
    use crate::domain::cache::{CacheCompleteness, CacheMetadata};
    let (view, cx) = open(cx);
    let request = view.read_with(cx, |view, _| view.request());
    let actions = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = actions.clone();
    view.update_in(cx, |view, window, cx| {
        view.on_action(std::rc::Rc::new(move |action, _, _| {
            sink.borrow_mut().push(action);
        }));
        let now = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_760_000_000);
        view.set_now(now, cx);
        let meta_hist = CacheMetadata {
            representation_version: 1,
            fetched_at_ms: 1_759_999_700_000, // 5 minutes ago
            verified_at_ms: 1_759_999_700_000,
            completeness: CacheCompleteness::Complete,
            etag: None,
            last_modified: None,
            cache_control: None,
        };
        let meta_partial = CacheMetadata {
            representation_version: 1,
            fetched_at_ms: 1_759_999_700_000,
            verified_at_ms: 1_759_999_700_000,
            completeness: CacheCompleteness::Partial {
                reason: "Profile showcase incomplete".into(),
            },
            etag: None,
            last_modified: None,
            cache_control: None,
        };
        assert!(view.update_basic_with_provenance(
            &request,
            SectionState::Ready(basic("person")),
            Some(ProfileProvenance::from_cache(true, &meta_hist).after_revalidation_failure()),
            cx,
        ));
        assert!(view.update_repositories_with_provenance(
            &request,
            SectionState::Ready(ProfilePinned {
                repos: vec![repo(1, "one")],
                total_repos: 1,
                ..pinned(Showcase::PinnedRepositories(vec![]))
            }),
            Some(ProfileProvenance::from_cache(true, &meta_partial).after_revalidation_failure()),
            cx,
        ));
        assert!(view.update_contributions(
            &request,
            &range(),
            SectionState::Error(PresentationError::NotCached),
            cx,
        ));
        assert!(view.update_readme_with_provider(
            &request,
            SectionState::Ready(readme("person", "# Cached README")),
            None,
            Some(ProfileProvenance::from_cache(true, &meta_hist).after_revalidation_failure()),
            window,
            cx,
        ));
    });
    cx.simulate_resize(gpui::size(px(880.0), px(700.0)));
    frames(cx);

    assert!(
        cx.debug_bounds("profile-basic-provenance-historical")
            .is_some()
    );
    assert!(
        cx.debug_bounds("profile-repositories-provenance-historical")
            .is_some()
    );
    assert!(
        cx.debug_bounds("profile-repositories-provenance-partial")
            .is_some()
    );
    assert!(
        cx.debug_bounds("profile-readme-provenance-historical")
            .is_some()
    );
    assert!(cx.debug_bounds("profile-section-error-mark").is_some());

    let retry_mark = cx.debug_bounds("profile-section-error-mark").unwrap();
    cx.simulate_click(retry_mark.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(
        actions
            .borrow()
            .iter()
            .any(|a| a.kind == ProfileActionKind::RetryContributions),
        "clicking the failed contributions section mark emits RetryContributions"
    );
}

fn frames(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
}

/// The Overview strip is the same shared band as the repository and Settings tabs: it covers the
/// tab's own measured box (including the 2px room the previous bottom border occupied).
#[gpui::test]
fn overview_tab_band_covers_the_measured_tab_box(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    frames(cx);
    let tab = cx
        .debug_bounds("profile-overview-tab")
        .expect("the overview tab is measured");
    let band = view
        .read_with(cx, |view, _| view.overview_underline_rect())
        .expect("the strip paints its band");
    assert_eq!(band.size.height, px(2.0));
    assert_eq!(band.left(), tab.left());
    assert_eq!(band.size.width, tab.size.width);
    assert_eq!(band.bottom(), tab.bottom());
    assert!(
        !view.read_with(cx, |view, _| view
            .overview_underline_is_animating(view.now_ms())),
        "one tab never moves, so the strip never asks for frames"
    );
}

/// The Profile strip is the shared in-page `content_tabs` control, not a local imitation: a pointer
/// hover changes only the label, keyboard focus fills the tab's own box, and the shared accent band
/// moves/resizes between the two tabs without changing either tab's measured box.
#[gpui::test]
fn profile_tabs_share_hover_focus_and_the_animated_band(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    cx.simulate_resize(gpui::size(px(900.0), px(700.0)));
    frames(cx);
    let overview = cx
        .debug_bounds("profile-overview-tab")
        .expect("the overview tab is measured");
    let repositories = cx
        .debug_bounds("profile-owned-tab")
        .expect("the repositories tab is measured");
    let hover_color = cx.update(|_, cx| {
        use ely_core::theme::ActiveTheme;
        cx.theme().colors.hover
    });
    let scale = cx.update(|window, _| window.scale_factor());

    // Pointer hover is the shared text hover. The old Profile-only wash painted a background quad
    // on the tab box; the shared strip must not.
    cx.simulate_mouse_move(repositories.center(), None, gpui::Modifiers::none());
    frames(cx);
    let target = repositories.scale(scale);
    let hover_washes = cx.update(|window, _| {
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.bounds == target && quad.background.as_solid() == Some(hover_color))
            .count()
    });
    assert_eq!(
        hover_washes, 0,
        "pointer hover must not paint a Profile-only background wash"
    );

    // Keyboard navigation reaches the same strip and paints its focus fill on the tab's own box.
    view.update(cx, |view, _| view.pin_clock(1_000_000));
    frames(cx);
    let band = view
        .read_with(cx, |view, _| view.overview_underline_rect())
        .expect("the strip paints its band");
    assert_eq!(
        (band.left(), band.size.width),
        (overview.left(), overview.size.width)
    );
    view.update_in(cx, |view, window, cx| {
        window.focus(&view.owned_repositories.tab_focus[0], cx);
    });
    cx.simulate_keystrokes("right");
    frames(cx);
    assert!(
        view.read_with(cx, |view, _| view.showing_owned_repositories()),
        "Right moves the keyboard selection to Repositories"
    );
    let moved_overview = cx
        .debug_bounds("profile-overview-tab")
        .expect("the overview tab stays measured");
    let moved_repositories = cx
        .debug_bounds("profile-owned-tab")
        .expect("the repositories tab stays measured");
    // The shared active-weight sizer keeps both boxes identical when the selection changes.
    assert!((moved_overview.size.width - overview.size.width).abs() <= px(0.01));
    assert!((moved_repositories.size.width - repositories.size.width).abs() <= px(0.01));
    let focus_fills = cx.update(|window, _| {
        let focused = moved_repositories.scale(scale);
        window
            .painted_quads()
            .into_iter()
            .filter(|quad| {
                quad.bounds == focused && quad.background.as_solid() == Some(hover_color)
            })
            .count()
    });
    assert!(
        focus_fills >= 1,
        "keyboard focus fills the tab's own box, not a row-wide ring"
    );
    // The band leaves from the tab it was under; the pinned clock steps the same shared move.
    let start = view
        .read_with(cx, |view, _| view.overview_underline_rect())
        .expect("band");
    assert_eq!(
        (start.left(), start.size.width),
        (moved_overview.left(), moved_overview.size.width),
        "the band starts on the tab it belonged to, not on the new one"
    );
    view.update(cx, |view, _| {
        view.pin_clock(1_000_000 + crate::ui::tab_underline::TAB_UNDERLINE_DURATION_MS / 2)
    });
    frames(cx);
    let midway = view
        .read_with(cx, |view, _| view.overview_underline_rect())
        .expect("band");
    assert!(
        midway.left() > moved_overview.left() && midway.left() < moved_repositories.left(),
        "the band interpolates left between the two tabs"
    );
    assert!(
        view.read_with(cx, |view, _| view.overview_underline_is_animating(
            1_000_000 + crate::ui::tab_underline::TAB_UNDERLINE_DURATION_MS / 2
        )),
        "a moving band asks for the next frame"
    );
    view.update(cx, |view, _| {
        view.pin_clock(1_000_000 + crate::ui::tab_underline::TAB_UNDERLINE_DURATION_MS)
    });
    frames(cx);
    let landed = view
        .read_with(cx, |view, _| view.overview_underline_rect())
        .expect("band");
    assert_eq!(landed.left(), moved_repositories.left());
    assert_eq!(landed.size.width, moved_repositories.size.width);
    assert_eq!(landed.bottom(), moved_repositories.bottom());
    assert!(
        !view.read_with(cx, |view, _| view.overview_underline_is_animating(
            1_000_000 + crate::ui::tab_underline::TAB_UNDERLINE_DURATION_MS
        ))
    );
    let accent = cx.update(|_, cx| {
        use ely_core::theme::ActiveTheme;
        cx.theme().colors.accent
    });
    cx.update(|window, _| {
        let painted = window
            .painted_quads()
            .into_iter()
            .find(|quad| quad.bounds == landed.scale(scale) && !quad.background.is_transparent())
            .expect("the shared band submits a background quad");
        assert_eq!(painted.background.as_solid(), Some(accent));
    });
}

#[gpui::test]
fn in_place_refresh_preserves_repository_selection_day_selection_and_heatmap_scroll(
    cx: &mut TestAppContext,
) {
    let (view, cx) = open(cx);
    publish_ready(&view, cx);
    frames(cx);

    let (request, range, pinned, calendar) = view.read_with(cx, |view, _| {
        let pinned = match view.repositories() {
            SectionState::Ready(pinned) => pinned.clone(),
            _ => panic!("expected ready repositories"),
        };
        let calendar = match view.contributions() {
            SectionState::Ready(calendar) => calendar.clone(),
            _ => panic!("expected ready contributions"),
        };
        (view.request(), view.range().clone(), pinned, calendar)
    });
    assert!(
        pinned.repos.len() >= 2,
        "fixture must have at least two repositories to test selection preservation"
    );

    // Move repository selection, day selection, and horizontal heatmap scroll away from 0.
    view.update(cx, |view, cx| {
        view.selected_repository = 1;
        view.selected_day = Some(5);
        view.heatmap_motion
            .set_offset(gpui::point(px(-48.0), px(0.0)));
        cx.notify();
    });
    frames(cx);
    let offset_before = view.read_with(cx, |view, _| view.heatmap_scroll.offset().x);

    // Publish an in-place Ready -> Ready refresh for repositories and contributions.
    view.update(cx, |view, cx| {
        assert!(view.update_repositories_with_provenance(
            &request,
            SectionState::Ready(pinned.clone()),
            None,
            cx,
        ));
        assert!(view.update_contributions_with_provenance(
            &request,
            &range,
            SectionState::Ready(calendar.clone()),
            None,
            cx,
        ));
    });
    frames(cx);

    view.read_with(cx, |view, _| {
        assert_eq!(
            view.selected_repository, 1,
            "in-place refresh must preserve selected repository"
        );
        assert_eq!(
            view.selected_day,
            Some(5),
            "in-place refresh must preserve selected contribution day"
        );
        assert_eq!(
            view.heatmap_scroll.offset().x,
            offset_before,
            "in-place refresh must preserve horizontal heatmap scroll offset"
        );
    });

    // Unchanged README refresh reuses the existing ReaderView entity (preserving selection and
    // loaded image state) while updating provenance; changed README builds a new ReaderView.
    let reader_before = view
        .read_with(cx, |view, _| view.reader().map(|r| r.entity_id()))
        .expect("mounted README reader");
    view.update_in(cx, |view, window, cx| {
        assert!(view.update_readme_with_provider(
            &request,
            SectionState::Ready(readme(
                "person",
                "# Public README\n\n[external](https://example.com)",
            )),
            None,
            Some(ProfileProvenance {
                historical: true,
                revalidation_failed: false,
                fetched_at_ms: 1_700_000_000_000,
                verified_at_ms: 1_700_000_000_000,
                completeness: crate::domain::cache::CacheCompleteness::Complete,
            }),
            window,
            cx,
        ));
    });
    assert_eq!(
        view.read_with(cx, |view, _| view.reader().map(|r| r.entity_id())),
        Some(reader_before),
        "unchanged README refresh must reuse the mounted ReaderView entity"
    );
    assert!(
        view.read_with(cx, |view, _| view
            .readme_provenance
            .as_ref()
            .is_some_and(ProfileProvenance::is_historical)),
        "unchanged README refresh must still update provenance"
    );

    view.update_in(cx, |view, window, cx| {
        assert!(view.update_readme_with_provider(
            &request,
            SectionState::Ready(readme("person", "# Updated README")),
            None,
            None,
            window,
            cx,
        ));
    });
    assert_ne!(
        view.read_with(cx, |view, _| view.reader().map(|r| r.entity_id())),
        Some(reader_before),
        "changed README content must replace the ReaderView entity"
    );
}
