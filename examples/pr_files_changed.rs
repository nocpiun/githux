//! Offline preview of the Files changed pane with the real account-bound reader.
#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]
#[path = "../src/app/theme.rs"]
mod app_theme;
#[path = "../src/auth/mod.rs"]
mod auth;
#[path = "../src/content/mod.rs"]
mod content;
#[path = "../src/data/mod.rs"]
mod data;
#[path = "../src/diagnostics/mod.rs"]
mod diagnostics;
#[path = "../src/domain/mod.rs"]
mod domain;
#[cfg(not(test))]
#[path = "../src/bin_support/pr_files_fixture.rs"]
mod fixture;
#[cfg(test)]
use ui::pr_files::tests::fixture;
#[path = "../src/platform/fonts.rs"]
mod fonts;
#[path = "../src/github/mod.rs"]
mod github;
#[path = "../src/network/mod.rs"]
mod network;
#[path = "../src/storage/mod.rs"]
mod storage;
#[path = "../src/bin_support/pr_files_ui.rs"]
mod ui;

use ely_core::{
    Assets,
    buttons::Button,
    primitives::FocusScope,
    theme::{ActiveTheme, ControlSize, Mode, Theme},
};
use fixture::{EMPTY, FIRST, Fixture, ONE_PAGE};
use gpui::{
    App, Bounds, Context, Entity, FocusHandle, Render, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use ui::pr_files::FilesView;

struct Preview {
    fixture: Fixture,
    files: Entity<FilesView>,
    focus: FocusHandle,
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        FocusScope::new(&self.focus)
            .root()
            .size_full()
            .bg(cx.theme().colors.surface)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .p_2()
                    .child(
                        Button::new("preview-conversation", "Conversation")
                            .size(ControlSize::Sm)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.files
                                    .update(cx, |files, cx| files.set_active(false, cx))
                            })),
                    )
                    .children(
                        [
                            (FIRST, "Files changed · PR #1 (30+ files)"),
                            (ONE_PAGE, "Files changed · PR #5 (9 files)"),
                            (EMPTY, "Files changed · PR #2 (empty)"),
                        ]
                        .map(|(number, title)| {
                            Button::new(("preview-pr", number as usize), title)
                                .size(ControlSize::Sm)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    let session = view.fixture.session(number);
                                    view.files.update(cx, |files, cx| {
                                        files.rebind(session, cx);
                                        files.set_active(true, cx);
                                    });
                                }))
                        }),
                    )
                    .child(
                        Button::new("preview-refresh", "Refresh")
                            .size(ControlSize::Sm)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.files.update(cx, |files, cx| files.refresh(cx));
                            })),
                    )
                    .child(
                        Button::new(
                            "preview-theme",
                            if cx.theme().is_dark() {
                                "Light theme"
                            } else {
                                "Dark theme"
                            },
                        )
                        .size(ControlSize::Sm)
                        .on_click(|_, _, cx| {
                            let mode = if cx.theme().is_dark() {
                                Mode::Light
                            } else {
                                Mode::Dark
                            };
                            Theme::set_mode_now(mode, cx);
                        }),
                    ),
            )
            .child(div().flex_1().min_h_0().child(self.files.clone()))
    }
}

fn main() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let fixture = runtime.block_on(Fixture::new());
    gpui_platform::application()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            ely_core::init(cx).unwrap();
            fonts::register(cx).unwrap();
            app_theme::install(cx);
            Theme::update(cx, |theme| {
                theme.font_family = fonts::UI_FAMILY.into();
                theme.mono_family = fonts::CODE_FAMILY.into();
            });
            if matches!(
                std::env::var("GITHUX_PR_FILES_MODE").as_deref(),
                Ok("light")
            ) {
                Theme::set_mode_now(Mode::Light, cx);
            }
            let width: f32 = std::env::var("GITHUX_PR_FILES_WIDTH")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(1000.0);
            let height: f32 = std::env::var("GITHUX_PR_FILES_HEIGHT")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(720.0);
            let initial_pr: Option<u64> = std::env::var("GITHUX_PR_FILES_PR")
                .ok()
                .and_then(|v| v.parse().ok());
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(width), px(height)),
                    cx,
                ))),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Githux · Files changed preview".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            cx.open_window(options, move |_, cx| {
                let pr = initial_pr.unwrap_or(FIRST);
                let files = cx.new(|cx| {
                    let mut view = FilesView::new(fixture.session(pr), fixture.executor.clone());
                    if initial_pr.is_some() {
                        view.set_active(true, cx);
                    }
                    view
                });
                cx.new(|cx| Preview {
                    fixture,
                    files,
                    focus: cx.focus_handle(),
                })
            })
            .unwrap();
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
}
