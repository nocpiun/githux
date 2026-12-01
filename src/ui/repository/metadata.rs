//! Repository metadata links, derived from the current authorized summary.

use ely_core::{
    data_display::Avatar,
    primitives::{Icon, IconName},
    theme::{ActiveTheme, AvatarSize, IconSize, TextSize},
    typography::Ellipsis,
};
use gpui::{AnyElement, App, KeyDownEvent, WeakEntity, div, prelude::*};
use reqwest::Url;

use super::{PageAction, RepositoryPage, dependents::Observation};
use crate::domain::repo::RepoVisibility;
use crate::github::dependents::dependents_url;
use crate::ui::{repository_overview::RepositoryOverview, tooltip::ui_tooltip};

#[derive(Clone)]
enum MetadataLink {
    Website,
    Topic(String),
    License,
    UsedBy,
    Downstream { owner: String, repository: String },
}

impl MetadataLink {
    fn target(&self, page: &RepositoryPage) -> Option<Url> {
        let details = page.details()?;
        match self {
            Self::Website => web_url(details.metadata.as_ref()?.homepage.as_deref()?),
            Self::Topic(topic) => {
                let metadata = details.metadata.as_ref()?;
                if !metadata.topics.contains(topic)
                    || topic.is_empty()
                    || !topic.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
                {
                    return None;
                }
                Some(github_url(&["topics", topic]))
            }
            Self::License => {
                let license = details.metadata.as_ref()?.license.as_ref()?;
                let url = web_url(&license.html_url)?;
                let locator = details.identity.locator();
                let mut path = url.path_segments()?;
                (url.scheme() == "https"
                    && url.host_str() == Some("github.com")
                    && url.port().is_none()
                    && url.query().is_none()
                    && path.next()?.eq_ignore_ascii_case(locator.owner())
                    && path.next()?.eq_ignore_ascii_case(locator.name())
                    && path.next()? == "blob"
                    && path.next().is_some_and(|reference| !reference.is_empty())
                    && path.next().is_some_and(|file| !file.is_empty()))
                .then_some(url)
            }
            Self::UsedBy if details.visibility == RepoVisibility::Public => {
                Some(dependents_url(details.identity.locator()))
            }
            Self::Downstream { owner, repository }
                if details.visibility == RepoVisibility::Public =>
            {
                let Observation::Owners(owners) = &page.extras.dependents.value else {
                    return None;
                };
                owners
                    .iter()
                    .any(|item| &item.owner == owner && &item.repository == repository)
                    .then(|| github_url(&[owner, repository]))
            }
            Self::UsedBy | Self::Downstream { .. } => None,
        }
    }
}

fn web_url(raw: &str) -> Option<Url> {
    let raw = raw.trim();
    if raw
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
        || raw.contains('\\')
        || !(raw
            .get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
            || raw
                .get(..7)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://")))
    {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    (url.has_host() && url.username().is_empty() && url.password().is_none()).then_some(url)
}

fn github_url(segments: &[&str]) -> Url {
    let mut url = Url::parse("https://github.com/").expect("GitHub web origin");
    url.path_segments_mut()
        .expect("hierarchical GitHub URL")
        .pop_if_empty()
        .extend(segments.iter().copied());
    url
}

pub(super) fn title_links(
    page: &RepositoryPage,
    owner: WeakEntity<RepositoryPage>,
    cx: &App,
) -> Option<AnyElement> {
    let details = page.details()?;
    let metadata = details.metadata.as_ref()?;
    let website = MetadataLink::Website.target(page).and_then(|url| {
        let label = url
            .as_str()
            .split_once("://")
            .map_or(url.as_str(), |(_, tail)| tail);
        link(
            page,
            &owner,
            MetadataLink::Website,
            "repository-website",
            label.trim_end_matches('/'),
            cx,
        )
    });
    let topics: Vec<_> = metadata
        .topics
        .iter()
        .filter_map(|topic| {
            link(
                page,
                &owner,
                MetadataLink::Topic(topic.clone()),
                "repository-topic",
                topic,
                cx,
            )
        })
        .collect();
    (website.is_some() || !topics.is_empty()).then(|| {
        div()
            .debug_selector(|| "repository-title-links".into())
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .w_full()
            .flex_none()
            .px_5()
            .children(website.map(|link| {
                div()
                    .debug_selector(|| "repository-website-row".into())
                    .flex()
                    .min_w_0()
                    .child(link)
            }))
            .children((!topics.is_empty()).then(|| {
                div()
                    .debug_selector(|| "repository-topics-row".into())
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .min_w_0()
                    .gap_x_2()
                    .gap_y_1()
                    .children(topics)
            }))
            .into_any_element()
    })
}

pub(super) fn summary_groups(
    page: &RepositoryPage,
    owner: &WeakEntity<RepositoryPage>,
    cx: &App,
) -> Vec<AnyElement> {
    let Some(details) = page.details() else {
        return Vec::new();
    };
    let mut groups = Vec::new();
    if let Some(license) = details
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.license.as_ref())
        && let Some(link) = link(
            page,
            owner,
            MetadataLink::License,
            "overview-license-link",
            &license.name,
            cx,
        )
    {
        groups.push(RepositoryOverview::summary_group(
            "overview-license",
            "License".into(),
            link,
            cx,
        ));
    }
    let dependents = &page.extras.dependents.value;
    let label = match dependents {
        Observation::Owners(_) => "View",
        Observation::Empty => "No dependents",
        Observation::Unavailable => "Dependents",
    };
    if let Some(destination) = link(
        page,
        owner,
        MetadataLink::UsedBy,
        "overview-used-by-link",
        label,
        cx,
    ) {
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .min_w_0()
            .debug_selector(|| "overview-dependents-row".into());
        if let Observation::Owners(owners) = dependents {
            row = row.children(owners.iter().filter_map(|person| {
                let label = format!("{}/{}", person.owner, person.repository);
                let id = format!("overview-dependent-{}", person.owner);
                let selector = if person.avatar.is_some() {
                    "avatar"
                } else {
                    "initials"
                };
                let selector = format!("overview-dependent-{selector}-{}", person.owner);
                let mut face = Avatar::new(id.clone(), person.owner.clone()).size(AvatarSize::Xs);
                if let Some(image) = &person.avatar {
                    face = face.image(image.clone());
                }
                let face = div()
                    .debug_selector(move || selector.clone())
                    .child(face)
                    .into_any_element();
                let target = MetadataLink::Downstream {
                    owner: person.owner.clone(),
                    repository: person.repository.clone(),
                };
                link_element(page, owner, target, id, &label, face, cx)
            }));
        }
        groups.push(RepositoryOverview::summary_group(
            "overview-used-by",
            "Used by".into(),
            row.child(destination).into_any_element(),
            cx,
        ));
    }
    groups
}

fn link(
    page: &RepositoryPage,
    owner: &WeakEntity<RepositoryPage>,
    link: MetadataLink,
    selector: &'static str,
    label: &str,
    cx: &App,
) -> Option<AnyElement> {
    let icon = match &link {
        MetadataLink::Website => Some(IconName::Link),
        MetadataLink::License => Some(IconName::FileText),
        MetadataLink::UsedBy => Some(IconName::ExternalLink),
        MetadataLink::Topic(_) | MetadataLink::Downstream { .. } => None,
    };
    let id = if matches!(link, MetadataLink::Topic(_)) {
        format!("{selector}-{label}")
    } else {
        selector.to_owned()
    };
    let content = div()
        .flex()
        .items_center()
        .gap_1p5()
        .min_w_0()
        .children(icon.map(|icon| {
            Icon::new(icon)
                .size(IconSize::Xs)
                .color(cx.theme().colors.fg_muted)
        }))
        .child(div().min_w_0().child(Ellipsis::new(label.to_owned())))
        .into_any_element();
    link_element(page, owner, link, id, label, content, cx)
}

fn link_element(
    page: &RepositoryPage,
    owner: &WeakEntity<RepositoryPage>,
    link: MetadataLink,
    debug_id: String,
    label: &str,
    content: AnyElement,
    cx: &App,
) -> Option<AnyElement> {
    let url = link.target(page)?;
    let binding = page.star_binding()?;
    let colors = cx.theme().colors.clone();
    let chip = matches!(link, MetadataLink::Topic(_));
    let avatar = matches!(link, MetadataLink::Downstream { .. });
    let tooltip = match &link {
        MetadataLink::UsedBy => "View dependents on GitHub".to_owned(),
        MetadataLink::Downstream { .. } => label.to_owned(),
        _ => url.to_string(),
    };
    let aria_label = if matches!(link, MetadataLink::UsedBy) {
        tooltip.clone()
    } else {
        label.to_owned()
    };
    let owner = owner.clone();
    let activate = move |window: &mut gpui::Window, cx: &mut App| {
        let _ = owner.update(cx, |page, cx| {
            if page.cache_allowed()
                && page.star_binding().as_ref() == Some(&binding)
                && link.target(page).as_ref() == Some(&url)
            {
                page.emit(PageAction::OpenExternal(url.to_string()), window, cx);
            }
        });
    };
    let click = activate.clone();
    Some(
        div()
            .id(debug_id.clone())
            .debug_selector(move || debug_id.clone())
            .role(gpui::Role::Link)
            .aria_label(aria_label)
            .focusable()
            .tab_stop(true)
            .cursor_pointer()
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .min_w_0()
            .max_w_full()
            .text_color(colors.link)
            .text_size(cx.theme().text_size(TextSize::Sm))
            .when(chip, |element| {
                element.rounded_full().px_2().py_0p5().bg(colors.hover)
            })
            .when(avatar, |element| {
                element
                    .rounded_full()
                    .border_1()
                    .border_color(colors.surface)
            })
            .hover(|style| {
                if avatar {
                    style.border_color(colors.link)
                } else {
                    style.underline()
                }
            })
            .focus_visible(|style| {
                if avatar {
                    style.border_color(colors.focus)
                } else {
                    style.underline()
                }
            })
            .tooltip(ui_tooltip(tooltip))
            .on_click(move |_, window, cx| click(window, cx))
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if !event.is_held
                    && !event.keystroke.modifiers.modified()
                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                {
                    cx.stop_propagation();
                    activate(window, cx);
                }
            })
            .child(content)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::web_url;

    #[test]
    fn repository_metadata_website_requires_an_absolute_http_url_without_userinfo() {
        for raw in [
            "",
            "//example.org",
            "https:example.org",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https://user@example.org",
            concat!("https://user", ":", "fixture", "@example.org"),
            "https://example.org\\@other.org/",
            "https://exam\nple.org",
        ] {
            assert!(web_url(raw).is_none(), "{raw:?}");
        }
        for raw in [
            " http://example.org/a ",
            "HTTPS://example.org/a%20b?x=1#section",
        ] {
            assert!(web_url(raw).is_some(), "{raw:?}");
        }
    }
}
