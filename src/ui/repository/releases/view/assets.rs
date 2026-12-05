use super::{RepositoryPage, web_url};
use crate::content::human_size;
use crate::domain::repository::RepositoryLocator;
use crate::domain::repository_extras::{Release, ReleaseAsset};
use crate::ui::{
    relative_time::relative, repository::PageAction, tooltip::ui_tooltip,
    work_item_chips::render_text_link,
};
use ely_core::{
    buttons::{Button, ButtonVariant, IconButton},
    primitives::{Icon, IconName},
    theme::{ActiveTheme, ControlSize, IconSize, Radius, TextSize},
};
use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use std::{rc::Rc, time::SystemTime};

const ASSET_PREVIEW_LEN: usize = 10;

#[derive(Clone, Copy)]
enum SourceArchive {
    Zip,
    Tar,
}

impl SourceArchive {
    fn fields(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::Zip => (
                "zipball_url",
                "zipball",
                "release-source-zip",
                "Source code (zip)",
            ),
            Self::Tar => (
                "tarball_url",
                "tarball",
                "release-source-tar",
                "Source code (tar.gz)",
            ),
        }
    }

    fn url(self, release: &Release, locator: &RepositoryLocator) -> Option<String> {
        let (field, kind, _, _) = self.fields();
        let url = github_url(release.raw[field].as_str()?, "api.github.com")?;
        let mut path = url.path_segments()?;
        if path.next()? != "repos"
            || !path.next()?.eq_ignore_ascii_case(locator.owner())
            || !path.next()?.eq_ignore_ascii_case(locator.name())
            || path.next()? != kind
            || path.next()?.is_empty()
        {
            return None;
        }
        Some(url.to_string())
    }
}

#[derive(Clone, Copy)]
enum Download {
    Asset(u64),
    Source(SourceArchive),
}

impl Download {
    fn url(self, release: &Release, locator: &RepositoryLocator) -> Option<String> {
        match self {
            Self::Asset(id) => asset_url(&release.assets().find(|asset| asset.id == id)?, locator),
            Self::Source(archive) => archive.url(release, locator),
        }
    }
}

impl RepositoryPage {
    pub(super) fn release_assets(
        &self,
        release: &Release,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let locator = self.details.as_ref()?.identity.locator();
        let assets: Vec<_> = release.assets().collect();
        let archives: Vec<_> = [SourceArchive::Zip, SourceArchive::Tar]
            .into_iter()
            .filter(|archive| archive.url(release, locator).is_some())
            .collect();
        let total = assets.len() + archives.len();
        if total == 0 {
            return None;
        }
        let id = release.id;
        let expanded = self.releases.expanded_assets.contains(&id);
        let toggle = (assets.len() > ASSET_PREVIEW_LEN).then(|| {
            div()
                .debug_selector(move || format!("release-assets-toggle-{id}"))
                .child(
                    Button::new(
                        ("release-assets-toggle", id),
                        if expanded {
                            "Show fewer assets"
                        } else {
                            "Show all assets"
                        },
                    )
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Sm)
                    .on_click(
                        cx.listener(move |page, _, _, cx| page.toggle_release_assets(id, cx)),
                    ),
                )
        });
        let visible = if expanded {
            assets.len()
        } else {
            ASSET_PREVIEW_LEN
        };
        let mut rows = Vec::new();
        for asset in assets.into_iter().take(visible) {
            let id = asset.id;
            let name = self.download_name(
                release.id,
                Download::Asset(id),
                format!("release-asset-{id}"),
                asset.name,
                asset_url(&asset, locator).is_some(),
                cx,
            );
            rows.push(asset_row(
                format!("release-asset-row-{id}"),
                IconName::Package,
                name,
                self.asset_metadata(release.id, &asset, cx),
                !rows.is_empty(),
                cx,
            ));
        }
        for archive in archives {
            let (_, _, selector, label) = archive.fields();
            let name = self.download_name(
                release.id,
                Download::Source(archive),
                selector.into(),
                label,
                true,
                cx,
            );
            rows.push(asset_row(
                format!("{selector}-row"),
                IconName::FileArchive,
                name,
                None,
                !rows.is_empty(),
                cx,
            ));
        }
        Some(
            div()
                .debug_selector({
                    let id = release.id;
                    move || format!("release-assets-{id}")
                })
                .flex()
                .flex_col()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("Assets ({total})")),
                        )
                        .children(toggle),
                )
                .child(
                    div()
                        .id(("release-assets", release.id))
                        .min_w_0()
                        .rounded(cx.theme().radius(Radius::Sm))
                        .border_1()
                        .border_color(cx.theme().colors.border)
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    fn toggle_release_assets(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.visible_release(id, cx).is_some_and(|release| {
            release.id == id && release.assets().nth(ASSET_PREVIEW_LEN).is_some()
        }) {
            return;
        }
        if !self.releases.expanded_assets.remove(&id) {
            self.releases.expanded_assets.insert(id);
        }
        cx.notify();
    }

    fn download_name(
        &self,
        release: u64,
        download: Download,
        selector: String,
        label: &str,
        enabled: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let owner = cx.weak_entity();
        let link = cx.theme().colors.link;
        let name = if enabled {
            render_text_link(
                selector.clone(),
                selector.clone(),
                label.to_string(),
                format!("Open {label} in browser"),
                link,
                link,
                FontWeight::NORMAL,
                Rc::new(move |window, cx| {
                    let _ = owner.update(cx, |page, cx| {
                        page.open_release_download(release, download, window, cx)
                    });
                }),
                cx,
            )
        } else {
            let debug_selector = selector.clone();
            div()
                .debug_selector(move || debug_selector.clone())
                .child(label.to_string())
                .into_any_element()
        };
        div()
            .id(gpui::SharedString::from(format!("{selector}-filename")))
            .min_w_0()
            .truncate()
            .tooltip(ui_tooltip(label.to_string()))
            .child(name)
            .into_any_element()
    }

    fn asset_metadata(
        &self,
        release_id: u64,
        asset: &ReleaseAsset<'_>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let id = asset.id;
        let mut fields = Vec::new();
        if let Some(digest) = asset.digest {
            let copy = div()
                .debug_selector(move || format!("release-asset-copy-{id}"))
                .child(
                    IconButton::new(("copy-release-digest", id), IconName::Copy)
                        .size(ControlSize::Sm)
                        .tooltip("Copy digest")
                        .on_click(cx.listener(move |page, _, _, cx| {
                            page.copy_release_digest(release_id, id, cx)
                        })),
                );
            let mut chars = digest.chars();
            let mut shown: String = chars.by_ref().take(15).collect();
            if chars.next().is_some() {
                shown.push('…');
            }
            fields.push(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id(("release-asset-digest", id))
                            .debug_selector(move || format!("release-asset-digest-{id}"))
                            .tooltip(ui_tooltip(digest.to_string()))
                            .font_family(cx.theme().mono_family.clone())
                            // Lock the mixed-metadata line box so the code face cannot make the
                            // row taller than the UI-font neighbours.
                            .line_height(cx.theme().text_size(TextSize::Xs) * 1.5)
                            .child(crate::ui::script_runs::styled_code(shown, [])),
                    )
                    .child(copy)
                    .into_any_element(),
            );
        }
        if let Some(count) = asset.download_count {
            let label = if count == 1 { "download" } else { "downloads" };
            fields.push(
                div()
                    .debug_selector(move || format!("release-asset-downloads-{id}"))
                    .child(format!("{count} {label}"))
                    .into_any_element(),
            );
        }
        if let Some(size) = asset.size {
            fields.push(
                div()
                    .debug_selector(move || format!("release-asset-size-{id}"))
                    .child(human_size(size))
                    .into_any_element(),
            );
        }
        if let Some(date) = asset.created_at.or(asset.updated_at) {
            fields.push(
                div()
                    .id(("release-asset-date", id))
                    .debug_selector(move || format!("release-asset-date-{id}"))
                    .tooltip(ui_tooltip(date.to_string()))
                    .child(relative(Some(date), SystemTime::now()))
                    .into_any_element(),
            );
        }
        (!fields.is_empty()).then(|| {
            div()
                .debug_selector(move || format!("release-asset-meta-{id}"))
                .flex()
                .flex_wrap()
                .items_center()
                .min_w_0()
                .max_w_full()
                .gap_x_3()
                .gap_y_1()
                .text_size(cx.theme().text_size(TextSize::Xs))
                .text_color(cx.theme().colors.fg_muted)
                .children(fields)
                .into_any_element()
        })
    }

    fn open_release_download(
        &mut self,
        release_id: u64,
        download: Download,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(release) = self.visible_release(release_id, cx) else {
            return;
        };
        let Some(locator) = self
            .details
            .as_ref()
            .map(|details| details.identity.locator())
        else {
            return;
        };
        if let Some(url) = download.url(release, locator) {
            self.emit(PageAction::OpenExternal(url), window, cx);
        }
    }

    fn copy_release_digest(&mut self, release_id: u64, asset_id: u64, cx: &mut Context<Self>) {
        let digest = self
            .visible_release(release_id, cx)
            .and_then(|release| release.assets().find(|asset| asset.id == asset_id))
            .and_then(|asset| asset.digest);
        if let Some(digest) = digest {
            cx.write_to_clipboard(ClipboardItem::new_string(digest.to_string()));
        }
    }
}

fn asset_row(
    selector: String,
    icon: IconName,
    filename: AnyElement,
    metadata: Option<AnyElement>,
    bordered: bool,
    cx: &Context<RepositoryPage>,
) -> AnyElement {
    let colors = &cx.theme().colors;
    div()
        .debug_selector(move || selector.clone())
        .min_w_0()
        .w_full()
        .flex()
        .flex_wrap()
        .justify_between()
        .items_center()
        .gap_x_3()
        .gap_y_1()
        .px_2()
        .py_1()
        .min_h(px(32.0))
        .when(bordered, |row| row.border_t_1().border_color(colors.border))
        .child(
            div()
                .flex()
                .flex_1()
                .flex_basis(px(220.0))
                .min_w_0()
                .max_w_full()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .child(Icon::new(icon).size(IconSize::Sm).color(colors.fg_muted)),
                )
                .child(filename),
        )
        .children(metadata)
        .into_any_element()
}

fn github_url(raw: &str, host: &str) -> Option<reqwest::Url> {
    let url = web_url(raw)?;
    (url.scheme() == "https"
        && url.host_str() == Some(host)
        && url.port().is_none()
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

fn asset_url(asset: &ReleaseAsset<'_>, locator: &RepositoryLocator) -> Option<String> {
    if asset.state.is_some_and(|state| state != "uploaded") {
        return None;
    }
    let url = github_url(asset.browser_download_url?, "github.com")?;
    let mut path = url.path_segments()?;
    if !path.next()?.eq_ignore_ascii_case(locator.owner())
        || !path.next()?.eq_ignore_ascii_case(locator.name())
        || path.next()? != "releases"
        || path.next()? != "download"
        || path.next()?.is_empty()
        || path.next()?.is_empty()
    {
        return None;
    }
    Some(url.to_string())
}
