//! Read-only Files changed pane. Its host activates it only on demand.
mod diff;
mod navigator;
mod selection;
#[cfg(test)]
#[path = "../../bin_support/pr_files_tests.rs"]
pub(crate) mod tests;
mod words;
use crate::data::{Scoped, pr_files::FilesSession};
use crate::domain::{error::GitHubError, repository::RepositoryError};
use crate::github::pr_files::{FILE_LIMIT, File, Page, PageEnd, Patch, Status, patch::RowKind};
use crate::network::{
    cancel::{CancellationToken, CancellationTokenSource},
    executor::BackgroundExecutor,
};
use crate::ui::scroll::{
    self, Bar, BarId, Motion, OnDragging, Placement, ScrollTarget, Style, WheelAxes,
};
use diff::Diff;
use ely_core::{
    buttons::{Button, ButtonVariant},
    motion::Spinner,
    theme::{ActiveTheme, ControlSize},
};
use gpui::{
    Context, IntoElement, Pixels, Render, ScrollHandle, Task, UniformListScrollHandle, Window, div,
    prelude::*, px,
};
use navigator::Navigator;
use std::{rc::Rc, sync::Arc};

pub struct FilesView {
    session: FilesSession,
    executor: Arc<BackgroundExecutor>,
    active: bool,
    page: Option<Page>,
    selected: usize,
    widest_row: Option<usize>,
    widest_text: gpui::Pixels,
    request: Option<CancellationTokenSource>,
    receiver: Option<Task<()>>,
    failure: Option<(u32, RepositoryError)>,
    diff_scroll: UniformListScrollHandle,
    file_scroll: UniformListScrollHandle,
    diff_motion: Motion<ScrollHandle>,
    file_motion: Motion<ScrollHandle>,
    diff: Diff,
    navigator: Navigator,
    body_width: Pixels,
}

impl FilesView {
    pub fn new(session: FilesSession, executor: Arc<BackgroundExecutor>) -> Self {
        let diff_scroll = UniformListScrollHandle::new();
        let file_scroll = UniformListScrollHandle::new();
        let diff_motion = Motion::new(diff_scroll.0.borrow().base_handle.clone());
        let file_motion = Motion::new(file_scroll.0.borrow().base_handle.clone());
        Self {
            session,
            executor,
            active: false,
            page: None,
            selected: 0,
            widest_row: None,
            widest_text: gpui::Pixels::ZERO,
            request: None,
            receiver: None,
            failure: None,
            diff_scroll,
            file_scroll,
            diff_motion,
            file_motion,
            diff: Diff::new(),
            navigator: Navigator::new(),
            body_width: px(560.),
        }
    }

    // The offline preview reuses one entity while the Shell mounts one per PR.
    #[allow(dead_code)]
    pub fn rebind(&mut self, session: FilesSession, cx: &mut Context<Self>) {
        self.cancel();
        self.session = session;
        self.page = None;
        self.failure = None;
        self.reset_filter(cx);
        self.reset_selection(cx);
        if self.active {
            self.load(1, cx);
        }
        cx.notify();
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if !active {
            self.cancel();
        } else if self.page.is_none() && self.failure.is_none() {
            self.load(1, cx);
        }
        cx.notify();
    }

    pub fn is_current(&self) -> bool {
        self.session.verify()
    }

    pub fn is_loading(&self) -> bool {
        self.request.is_some() && self.is_current()
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) -> bool {
        self.load(1, cx)
    }

    fn load(&mut self, number: u32, cx: &mut Context<Self>) -> bool {
        if !self.active || self.request.is_some() || !self.session.verify() {
            return false;
        }
        self.failure = None;
        let session = self.session.clone();
        let (token, source) = CancellationToken::new();
        let worker_token = token.clone();
        let worker_session = session.clone();
        let worker = self
            .executor
            .handle()
            .spawn(async move { worker_session.page(number, worker_token).await });
        match worker {
            Ok(worker) => {
                self.request = Some(source);
                self.receiver = Some(cx.spawn(async move |view, cx| {
                    let result = worker.await.unwrap_or_else(|_| Err(worker_closed()));
                    let _ = view.update(cx, |view, cx| {
                        view.finish(&session, &token, number, result, cx);
                    });
                }));
            }
            Err(_) => self.failure = Some((number, worker_closed())),
        }
        cx.notify();
        true
    }

    fn finish(
        &mut self,
        session: &FilesSession,
        token: &CancellationToken,
        number: u32,
        result: Result<Scoped<Page>, RepositoryError>,
        cx: &mut Context<Self>,
    ) {
        if !self.active
            || token.is_cancelled()
            || !self.session.verify()
            || session.target() != self.session.target()
            || session.context() != self.session.context()
        {
            return;
        }
        self.request = None;
        match result {
            Ok(scoped)
                if &scoped.context == self.session.context() && scoped.value.number == number =>
            {
                self.page = Some(scoped.value);
                self.reset_selection(cx);
            }
            Ok(_) => {
                self.failure = Some((
                    number,
                    RepositoryError::InvalidResponse {
                        message: "unexpected pull request files page identity".into(),
                    },
                ))
            }
            Err(error) => {
                if matches!(
                    error,
                    RepositoryError::GitHub(
                        GitHubError::Unauthorized
                            | GitHubError::Forbidden
                            | GitHubError::NotFound
                            | GitHubError::SsoRequired { .. }
                    )
                ) {
                    self.page = None;
                    self.reset_selection(cx);
                }
                self.failure = Some((number, error));
            }
        }
        cx.notify();
    }

    fn cancel(&mut self) {
        if let Some(source) = self.request.take() {
            source.cancel();
        }
        self.receiver = None;
        self.diff.cancel();
        self.diff_motion.cancel();
        self.file_motion.cancel();
    }

    fn reset_selection(&mut self, cx: &mut Context<Self>) {
        self.select_file(0);
        self.reset_navigator(cx);
    }

    fn select_file(&mut self, index: usize) {
        self.selected = index;
        self.reset_diff();
    }

    fn file(&self) -> Option<&File> {
        self.page.as_ref()?.files.get(self.selected)
    }
}

impl Drop for FilesView {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl Render for FilesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let root = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme.colors.surface)
            .text_color(theme.colors.fg)
            .font_family(theme.font_family.clone());
        if !self.active {
            return root;
        }
        if !self.session.verify() {
            return root.child(
                div()
                    .p_3()
                    .child("Files are unavailable for the current account."),
            );
        }
        let now = cx.background_executor().now();
        let reduced = cx.reduce_motion() || cx.theme().reduced_motion;
        let files_moving = self.file_motion.tick(now, reduced);
        let diff_moving = self.diff_motion.tick(now, reduced);
        let wrapped_moving = self.diff.wrapped_motion.tick(now, reduced);
        if files_moving || diff_moving || wrapped_moving {
            window.request_animation_frame();
        }
        let mut actions = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .p_2()
            .flex_shrink_0();
        if let Some(page) = &self.page {
            if !page.files.is_empty() {
                actions = actions.child(
                    Button::new(
                        "pr-toggle-navigator",
                        if self.navigator.shown {
                            "Hide files"
                        } else {
                            "Show files"
                        },
                    )
                    .size(ControlSize::Sm)
                    .variant(ButtonVariant::Ghost)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.navigator.shown = !view.navigator.shown;
                        view.file_motion.cancel();
                        cx.notify();
                    })),
                );
            }
            if page.number > 1 {
                actions = actions.child(page_button(
                    "pr-files-prev",
                    "Previous",
                    page.number - 1,
                    self.is_loading(),
                    cx,
                ));
            }
            let mut page_label = format!("Page {}", page.number);
            if !page.files.is_empty() {
                page_label.push_str(&format!(
                    " · Files {}–{}",
                    page.offset() + 1,
                    page.offset() + page.files.len() as u32
                ));
            }
            actions = actions.child(
                div()
                    .debug_selector({
                        let label = page_label.clone();
                        move || label.clone()
                    })
                    .child(page_label),
            );
            if page.end == PageEnd::More {
                actions = actions.child(page_button(
                    "pr-files-next",
                    "Next",
                    page.number + 1,
                    self.is_loading(),
                    cx,
                ));
            }
            if page.end == PageEnd::FileLimit {
                actions =
                    actions.child(format!("GitHub lists at most {FILE_LIMIT} changed files."));
            }
        }
        if self.is_loading() {
            actions = actions.child(Spinner::new("pr-files-loading"));
        }
        if let Some((page, error)) = &self.failure {
            actions = actions.child(error_message(error)).child(page_button(
                "pr-files-retry",
                "Retry",
                *page,
                false,
                cx,
            ));
        }
        let root = root.child(actions);
        let Some(page) = &self.page else {
            return root;
        };
        if page.files.is_empty() {
            return root.child(
                div()
                    .debug_selector(|| "pr-files-empty".into())
                    .p_3()
                    .child(if page.number == 1 && page.end == PageEnd::Complete {
                        "No changed files."
                    } else {
                        "No changed files on this page."
                    }),
            );
        }
        let width = self.body_width.min(window.viewport_size().width);
        let maximum = width * 0.42;
        let stacked = width < px(560.);
        let navigator_width = if stacked {
            width
        } else {
            self.navigator.width.min(maximum)
        };
        let mut body = div()
            .w_full()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .overflow_hidden()
            .when(stacked, |el| el.flex_col());
        if self.navigator.shown {
            let navigator = self.navigator(navigator_width, window, cx);
            if stacked {
                body = body.child(
                    navigator
                        .h(self.navigator.stacked_height())
                        .max_h(gpui::relative(0.38))
                        .border_b_1()
                        .border_color(cx.theme().colors.border),
                );
            } else {
                body = body
                    .child(navigator.h_full())
                    .child(self.sash(navigator_width, cx));
            }
        }
        let entity = cx.entity().downgrade();
        root.child(body.child(self.render_diff(window, cx)))
            .on_children_prepainted(move |bounds, window, cx| {
                if let Some(body) = bounds.get(1) {
                    let changed = entity
                        .update(cx, |view, _| {
                            if view.body_width == body.size.width {
                                return false;
                            }
                            view.body_width = body.size.width;
                            true
                        })
                        .unwrap_or(false);
                    if changed {
                        window.request_animation_frame();
                    }
                }
            })
    }
}

fn scroll_region<T: ScrollTarget + Clone + 'static>(
    list: impl IntoElement,
    motion: &Motion<T>,
    name: &'static str,
    axes: WheelAxes,
    cx: &Context<FilesView>,
) -> gpui::Div {
    use gpui::Axis::{Horizontal, Vertical};
    let horizontal = matches!(axes, WheelAxes::Both);
    let metrics = |target: &Motion<T>| {
        (
            target.viewport_bounds(),
            target.max_offset(),
            target.offset(),
        )
    };
    let before = metrics(motion);
    let after_layout = motion.clone();
    let entity = cx.entity().downgrade();
    let drag_motion = motion.clone();
    let on_drag: OnDragging = Rc::new(move |_, _, _, cx| {
        drag_motion.cancel();
        let _ = entity.update(cx, |_, cx| cx.notify());
    });
    let placement = Placement::overlay(1.5, 8.0);
    let bar = |axis, id, placement| {
        Bar {
            target: motion,
            id: BarId {
                owner: cx.entity_id(),
                name: id,
                axis,
            },
            placement,
            style: Style::DEFAULT,
            opacity: 1.0,
            on_drag: on_drag.clone(),
        }
        .render(cx)
    };
    let entity = cx.entity().downgrade();
    let clock = cx.background_executor().clone();
    div()
        .size_full()
        .min_h_0()
        .debug_selector(move || format!("{name}-viewport"))
        .relative()
        .overflow_hidden()
        .child(list)
        .child(scroll::wheel_overlay_with(
            name,
            axes,
            motion.clone(),
            move || clock.now(),
        ))
        .child(bar(
            Vertical,
            name,
            if horizontal {
                placement.clear_of(&placement, 0.0)
            } else {
                placement
            },
        ))
        .when(horizontal, |el| {
            el.child(bar(Horizontal, "pr-diff-horizontal", placement))
        })
        .on_children_prepainted(move |_, _, cx| {
            if before != metrics(&after_layout) {
                let _ = entity.update(cx, |_, cx| cx.notify());
            }
        })
}

fn worker_closed() -> RepositoryError {
    GitHubError::Network {
        message: "files request worker unavailable".into(),
    }
    .into()
}

fn page_button(
    id: &'static str,
    label: &'static str,
    number: u32,
    disabled: bool,
    cx: &mut Context<FilesView>,
) -> Button {
    Button::new(id, label)
        .size(ControlSize::Sm)
        .disabled(disabled)
        .on_click(cx.listener(move |view, _, _, cx| {
            view.load(number, cx);
        }))
}

fn status(status: &Status) -> &'static str {
    match status {
        Status::Added => "Added",
        Status::Removed => "Deleted",
        Status::Renamed => "Renamed",
        Status::Modified => "Modified",
        Status::Copied => "Copied",
        Status::Unchanged => "Unchanged",
        Status::Changed | Status::Other => "Changed",
    }
}

fn error_message(error: &RepositoryError) -> &'static str {
    match error {
        RepositoryError::GitHub(GitHubError::Unauthorized) => {
            "Authentication expired. Replace the account token and retry."
        }
        RepositoryError::GitHub(GitHubError::Forbidden | GitHubError::NotFound) => {
            "This pull request could not be accessed."
        }
        RepositoryError::GitHub(GitHubError::RateLimited { .. }) => {
            "GitHub rate limit reached. Wait before retrying."
        }
        RepositoryError::GitHub(GitHubError::SsoRequired { .. })
        | RepositoryError::SsoPartial { .. } => {
            "Organization authorization is required to read these files."
        }
        RepositoryError::GitHub(GitHubError::ResponseTooLarge { .. }) => {
            "This page of changed files is too large to load."
        }
        _ => "Could not load this page of changed files.",
    }
}

fn visible_text(text: &str) -> String {
    let mut display = String::with_capacity(text.len());
    for character in text.chars() {
        append_visible_char(&mut display, character);
    }
    display
}

fn append_visible_char(display: &mut String, character: char) {
    match character {
        '\t' => display.push_str("    "),
        '\u{061c}'
        | '\u{200e}'
        | '\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2066}'..='\u{2069}' => display.extend(character.escape_unicode()),
        character if character.is_control() => display.extend(character.escape_default()),
        character => display.push(character),
    }
}
