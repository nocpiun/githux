use super::{FilesView, Page, Status, status, visible_text};
use crate::ui::geometry::{SIDEBAR_RESIZE_HIT_WIDTH, SIDEBAR_SASH_FADE_MS, SIDEBAR_SASH_WIDTH};
use crate::ui::scroll;
use ely_core::motion::ease_out_cubic;
use ely_core::{
    buttons::IconButton,
    forms::{Input, InputEvent, TextInput},
    primitives::{Icon, IconName, Tooltip},
    theme::{ActiveTheme, ControlSize, IconSize, Radius, TextSize},
    typography::Ellipsis,
};
use gpui::{
    ClipboardItem, Context, DragMoveEvent, Entity, EntityId, FocusHandle, FontWeight, IntoElement,
    Pixels, Subscription, Window, div, prelude::*, px,
};
use std::{
    cell::{Cell, OnceCell},
    collections::{HashMap, HashSet},
};

#[derive(Clone)]
enum Entry {
    Directory { path: String, depth: usize },
    File { index: usize, depth: usize },
}

impl Entry {
    /// The stable identity a cursor keeps while rows below it appear or leave.
    fn same_as(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Directory { path: a, .. }, Self::Directory { path: b, .. }) => a == b,
            (Self::File { index: a, .. }, Self::File { index: b, .. }) => a == b,
            _ => false,
        }
    }
}

pub(super) struct Navigator {
    pub(super) width: Pixels,
    pub(super) shown: bool,
    /// Presented pane openness, 0..1.
    pane: Ease,
    /// Presented sash visibility, 0..1 (matches sidebar sash hover/drag fade).
    sash: Ease,
    sash_hovered: bool,
    pub(super) sash_dragging: bool,
    pub(super) sash_bounds: Option<gpui::Bounds<Pixels>>,
    collapsed: HashSet<String>,
    /// Directories whose disclosure is still moving, keyed by their full path. A directory
    /// with no entry here rests at its `collapsed` state.
    reveals: HashMap<String, Ease>,
    /// Filtered results are flat and have no directory control, so they ignore disclosure state.
    filtering: bool,
    entries: Vec<Entry>,
    pub(super) cursor: usize,
    input: Option<Entity<TextInput>>,
    subscription: Option<Subscription>,
    pub(super) focus: OnceCell<FocusHandle>,
}

const TREE_ROW_HEIGHT: f32 = 26.0;
const INDENT: f32 = 14.0;
const CHEVRON_SLOT: f32 = 16.0;
/// A disclosure is shorter than a pane move: one folder reveals its own rows, while the pane
/// changes the whole reading surface. Both reuse the project's eased motion curve.
const DISCLOSURE_MS: u64 = 160;
const PANE_MS: u64 = 200;

/// One eased 0..1 value. Retargeting starts from the value already presented, so reversing a
/// collapse or a pane move mid-flight continues from what is drawn instead of jumping to an end
/// point. Reduced motion snaps to the target on the next sample.
#[derive(Clone, Copy, Debug)]
struct Ease {
    presented: f32,
    from: f32,
    to: f32,
    started: u64,
}

impl Ease {
    fn settled(value: f32) -> Self {
        Self {
            presented: value,
            from: value,
            to: value,
            started: 0,
        }
    }

    fn retarget(&mut self, now: u64, to: f32) {
        self.from = self.presented;
        self.to = to;
        self.started = now;
    }

    /// Returns true while another frame is needed.
    fn sample(&mut self, now: u64, milliseconds: u64, reduced: bool) -> bool {
        if self.presented == self.to {
            return false;
        }
        if reduced {
            self.presented = self.to;
            self.from = self.to;
            return false;
        }
        let progress =
            (now.saturating_sub(self.started) as f32 / milliseconds as f32).clamp(0.0, 1.0);
        self.presented = self.from + (self.to - self.from) * ease_out_cubic(progress);
        if progress >= 1.0 {
            self.presented = self.to;
            self.from = self.to;
            return false;
        }
        true
    }

    fn value(self) -> f32 {
        self.presented
    }
}

/// What one sampling step changed. `structural` reports a collapse that settled, so the rows
/// below that folder can leave the entry list now that they are drawn at zero height.
pub(super) struct Sample {
    pub(super) moving: bool,
    pub(super) structural: bool,
}

impl Navigator {
    pub(super) fn new() -> Self {
        Self {
            width: px(268.),
            shown: true,
            pane: Ease::settled(1.0),
            sash: Ease::settled(0.0),
            sash_hovered: false,
            sash_dragging: false,
            sash_bounds: None,
            collapsed: HashSet::new(),
            reveals: HashMap::new(),
            filtering: false,
            entries: Vec::new(),
            cursor: 0,
            input: None,
            subscription: None,
            focus: OnceCell::new(),
        }
    }

    /// Presented pane openness (0 closed .. 1 open).
    pub(super) fn pane_openness(&self) -> f32 {
        self.pane.value()
    }

    /// Presented sash opacity (0 resting .. 1 hovered or dragging).
    pub(super) fn sash_opacity(&self) -> f32 {
        self.sash.value()
    }

    pub(super) fn set_sash_hover(&mut self, hovered: bool, now: u64, reduced: bool) {
        if self.sash_hovered == hovered {
            return;
        }
        self.sash_hovered = hovered;
        self.retarget_sash(now, reduced);
    }

    pub(super) fn begin_sash_drag(&mut self, now: u64, reduced: bool) {
        self.sash_dragging = true;
        self.sash_hovered = true;
        self.retarget_sash(now, reduced);
    }

    pub(super) fn end_sash_drag(&mut self, hovered: bool, now: u64, reduced: bool) {
        if !self.sash_dragging && self.sash_hovered == hovered {
            return;
        }
        self.sash_dragging = false;
        self.sash_hovered = hovered;
        self.retarget_sash(now, reduced);
    }

    fn retarget_sash(&mut self, now: u64, reduced: bool) {
        let to = if self.sash_hovered || self.sash_dragging {
            1.0
        } else {
            0.0
        };
        if self.sash.to != to {
            self.sash.retarget(now, to);
        }
        let _ = self.sash.sample(now, SIDEBAR_SASH_FADE_MS, reduced);
    }

    /// Toggles the pane target and returns true when it is now closing.
    fn toggle_pane(&mut self, now: u64, reduced: bool) -> bool {
        self.shown = !self.shown;
        if !self.shown {
            self.sash_dragging = false;
            self.sash_hovered = false;
            self.sash_bounds = None;
            self.retarget_sash(now, reduced);
        }
        let to = if self.shown { 1.0 } else { 0.0 };
        self.pane.retarget(now, to);
        // Reduced motion settles in the click's own frame; normal motion keeps the presented
        // value and advances on the next frame.
        let _ = self.pane.sample(now, PANE_MS, reduced);
        !self.shown
    }

    /// Advances the pane move, sash fade and every folder disclosure. Call once per frame before
    /// the rows are drawn.
    pub(super) fn sample(&mut self, now: u64, reduced: bool) -> Sample {
        let mut moving = self.pane.sample(now, PANE_MS, reduced);
        moving |= self.sash.sample(now, SIDEBAR_SASH_FADE_MS, reduced);
        let mut structural = false;
        self.reveals.retain(|_, ease| {
            let running = ease.sample(now, DISCLOSURE_MS, reduced);
            moving |= running;
            if !running && ease.to <= 0.0 {
                structural = true;
            }
            running
        });
        Sample { moving, structural }
    }

    /// Presented progress for one directory. Missing entries rest at their target.
    fn reveal(&self, path: &str) -> f32 {
        self.reveals.get(path).map_or_else(
            || {
                if self.collapsed.contains(path) {
                    0.0
                } else {
                    1.0
                }
            },
            |ease| ease.value(),
        )
    }

    /// A collapsed folder keeps its rows in the list until its disclosure settles, so they can
    /// shrink in place instead of disappearing in one frame.
    fn settled_collapsed(&self, path: &str) -> bool {
        self.collapsed.contains(path) && !self.reveals.contains_key(path)
    }

    /// How much of one row is presented, from its ancestor directories' disclosure progress.
    /// Filtered rows are flat results with no folder to expand, so they always present fully.
    fn factor(&self, page: Option<&Page>, at: usize) -> f32 {
        let (Some(page), Some(entry)) = (page, self.entries.get(at)) else {
            return 1.0;
        };
        if self.filtering {
            return 1.0;
        }
        let path = match entry {
            Entry::Directory { path, .. } => path.as_str(),
            Entry::File { index, .. } => page
                .files
                .get(*index)
                .map_or("", |file| file.filename.as_str()),
        };
        path.match_indices('/')
            .fold(1.0, |factor, (end, _)| factor * self.reveal(&path[..end]))
            .clamp(0.0, 1.0)
    }

    /// Height of the stacked pane above the diff, following the rows still presented.
    pub(super) fn stacked_height(&self, page: &Page) -> Pixels {
        let rows: f32 = (0..self.entries.len())
            .map(|at| self.factor(Some(page), at) * TREE_ROW_HEIGHT)
            .sum();
        px(50.0 + rows.max(TREE_ROW_HEIGHT) + 14.0)
    }

    /// Flips one directory's target, continuing from its presented progress. Returns true when
    /// the folder is now collapsing.
    fn toggle_directory(&mut self, now: u64, path: &str) -> bool {
        let before = self.reveal(path);
        let collapsing = !self.collapsed.remove(path);
        if collapsing {
            self.collapsed.insert(path.to_owned());
        }
        let to = if collapsing { 0.0 } else { 1.0 };
        if before == to {
            self.reveals.remove(path);
        } else {
            let mut ease = self
                .reveals
                .remove(path)
                .unwrap_or_else(|| Ease::settled(before));
            ease.retarget(now, to);
            self.reveals.insert(path.to_owned(), ease);
        }
        collapsing
    }

    fn is_filtering(&self, cx: &Context<FilesView>) -> bool {
        self.input
            .as_ref()
            .is_some_and(|input| !input.read(cx).text().trim().is_empty())
    }

    fn rebuild(&mut self, page: Option<&Page>, cx: &Context<FilesView>) {
        let query = self
            .input
            .as_ref()
            .map_or("", |input| input.read(cx).text());
        self.filtering = !query.trim().is_empty();
        self.entries = page.map_or_else(Vec::new, |page| entries(page, query, self));
        self.cursor = 0;
    }

    /// Rebuilds after a disclosure settles without moving the keyboard cursor off its row.
    pub(super) fn rebuild_preserving_cursor(
        &mut self,
        page: Option<&Page>,
        cx: &Context<FilesView>,
    ) {
        let cursor = self.entries.get(self.cursor).cloned();
        self.rebuild(page, cx);
        if let Some(cursor) = cursor
            && let Some(at) = self.entries.iter().position(|entry| entry.same_as(&cursor))
        {
            self.cursor = at;
        }
    }
}

fn entries(page: &Page, query: &str, navigator: &Navigator) -> Vec<Entry> {
    let query = query.trim().to_lowercase();
    let mut entries = Vec::new();
    let mut visited = HashSet::new();
    // Keep directory subtrees together, and preserve the page's order within
    // a directory. The file already open from the page stays near its top.
    let mut files: Vec<_> = page.files.iter().enumerate().collect();
    files.sort_by(|a, b| {
        split_filename(&a.1.filename)
            .0
            .split('/')
            .cmp(split_filename(&b.1.filename).0.split('/'))
    });
    for (index, file) in files {
        if !query.is_empty() {
            if file.filename.to_lowercase().contains(&query)
                || file
                    .previous_filename
                    .as_ref()
                    .is_some_and(|path| path.to_lowercase().contains(&query))
            {
                entries.push(Entry::File { index, depth: 0 });
            }
            continue;
        }
        let mut depth = 0;
        let mut hidden = false;
        for (end, _) in file.filename.match_indices('/') {
            let path = &file.filename[..end];
            if visited.insert(path) {
                entries.push(Entry::Directory {
                    path: path.into(),
                    depth,
                });
            }
            if navigator.settled_collapsed(path) {
                hidden = true;
                break;
            }
            depth += 1;
        }
        if !hidden {
            entries.push(Entry::File { index, depth });
        }
    }
    entries
}

fn split_filename(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

struct NavigatorDrag {
    owner: EntityId,
    grab: Cell<Pixels>,
}

impl FilesView {
    pub(super) fn reset_navigator(&mut self, cx: &mut Context<Self>) {
        self.navigator.collapsed.clear();
        self.navigator.reveals.clear();
        self.navigator.rebuild(self.page.as_ref(), cx);
        self.file_motion.set_offset(gpui::Point::default());
    }

    /// Hides or reveals the navigator pane, animating its width (or, when stacked, its height)
    /// and returning keyboard focus to the diff when the pane leaves the element tree.
    pub(super) fn toggle_navigator(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reduced = cx.reduce_motion() || cx.theme().reduced_motion;
        let focus_inside = self
            .navigator
            .focus
            .get()
            .is_some_and(|focus| focus.is_focused(window))
            || self
                .navigator
                .input
                .as_ref()
                .is_some_and(|input| input.read(cx).focus().is_focused(window));
        let collapsing = self.navigator.toggle_pane(self.now_ms(), reduced);
        scroll::cancel_region(&mut self.file_bars, &self.file_motion);
        if collapsing
            && focus_inside
            && let Some(focus) = self.diff.focus.get()
        {
            window.focus(focus, cx);
        }
        cx.notify();
    }

    pub(super) fn reset_filter(&mut self, cx: &mut Context<Self>) {
        if let Some(input) = &self.navigator.input {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
    }

    fn toggle_entry(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(
            self.navigator.focus.get().expect("navigator is rendered"),
            cx,
        );
        let now = self.now_ms();
        match self.navigator.entries.get(at).cloned() {
            Some(Entry::Directory { path, .. }) => {
                self.navigator.toggle_directory(now, &path);
                // Expanding re-inserts the children at zero height; collapsing keeps them until
                // the disclosure settles. Either way the row list follows the new target.
                self.navigator.rebuild(self.page.as_ref(), cx);
                if let Some(position) = self.navigator.entries.iter().position(|entry| {
                    matches!(entry, Entry::Directory { path: candidate, .. } if *candidate == path)
                }) {
                    self.navigator.cursor = position;
                }
            }
            Some(Entry::File { index, .. }) if index != self.selected => {
                self.select_file(index, cx)
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn navigator(
        &mut self,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        if self.navigator.input.is_none() {
            let input =
                cx.new(|cx| TextInput::new(window, cx).placeholder("Filter files on this page"));
            self.navigator.subscription = Some(cx.subscribe(&input, |view, _, event, cx| {
                if matches!(event, InputEvent::Changed) {
                    view.navigator.rebuild(view.page.as_ref(), cx);
                    view.file_motion.set_offset(gpui::Point::default());
                    cx.notify();
                }
            }));
            self.navigator.input = Some(input);
        }
        let focus = self
            .navigator
            .focus
            .get_or_init(|| cx.focus_handle().tab_stop(true))
            .clone();
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let text_xs = theme.text_size(TextSize::Xs);
        let edge_gap = window.pixel_snap(px(7.0));
        let input_entity = self.navigator.input.clone().unwrap();
        let has_query = !input_entity.read(cx).text().is_empty();
        let clear_input = input_entity.clone();
        let search_field = Input::new(&input_entity)
            .size(ControlSize::Sm)
            .prefix(
                Icon::new(IconName::Search)
                    .size(IconSize::Xs)
                    .color(colors.fg_subtle),
            )
            .when(has_query, |field| {
                // Non-tab-stop clear trigger so Tab moves straight from filter to the file tree.
                field.suffix(
                    div()
                        .id("pr-files-filter-clear")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(18.0))
                        .rounded(theme.radius(Radius::Sm))
                        .cursor_pointer()
                        .text_color(colors.fg_subtle)
                        .hover(|s| s.bg(colors.hover).text_color(colors.fg))
                        .tooltip(Tooltip::text("Clear filter"))
                        .child(Icon::new(IconName::CircleX).size(IconSize::Xs))
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            clear_input.update(cx, |input, cx| input.set_text("", cx));
                            window.focus(&clear_input.read(cx).focus().clone(), cx);
                        }),
                )
            });

        let entries_len = self.navigator.entries.len();
        let rows = (0..entries_len)
            .map(|at| self.navigator_entry(at, window, cx))
            .collect::<Vec<_>>();
        // Rows are direct children so the tree's scroll handle can reveal one by index; a
        // disclosure changes their heights instead of replacing the list.
        let files = div()
            .id("pr-files-list")
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .py(edge_gap)
            .overflow_y_scroll()
            .track_scroll(&self.file_scroll)
            .children(rows);

        let opacity = self.file_bars.opacity(self.now_ms());
        let body = if entries_len == 0 {
            div()
                .px_3()
                .py_3()
                .text_size(text_xs)
                .text_color(colors.fg_muted)
                .child("No matching files on this page.")
                .into_any_element()
        } else {
            super::scroll_region(
                div().size_full().px(px(7.0)).child(files),
                &self.file_motion,
                "pr-files",
                scroll::WheelAxes::Vertical,
                opacity,
                true,
                cx,
            )
            .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .w(width)
            .flex_shrink_0()
            .bg(colors.surface)
            .child(
                div()
                    .debug_selector(|| "pr-files-filter".into())
                    .px_2()
                    .py_1p5()
                    .border_b_1()
                    .border_color(colors.border)
                    .child(search_field),
            )
            .child(
                div()
                    .id("pr-files-tree")
                    .debug_selector(|| "pr-files-tree".into())
                    .track_focus(&focus)
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, window, cx| {
                        let count = view.navigator.entries.len();
                        if count == 0 {
                            return;
                        }
                        let at = view.navigator.cursor;
                        let next = match event.keystroke.key.as_str() {
                            "up" => at.saturating_sub(1),
                            "down" => (at + 1).min(count - 1),
                            "home" => 0,
                            "end" => count - 1,
                            "enter" | "space" => {
                                view.toggle_entry(at, window, cx);
                                cx.stop_propagation();
                                return;
                            }
                            _ => return,
                        };
                        view.navigator.cursor = next;
                        view.file_motion.cancel();
                        view.file_scroll.scroll_to_item(next);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(body),
            )
    }

    fn navigator_entry(
        &self,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let text_xs = theme.text_size(TextSize::Xs);
        let radius = theme.radius(Radius::Sm);
        let mono = theme.mono_family.clone();
        let filtering = self.navigator.is_filtering(cx);
        let keyboard_cursor = at == self.navigator.cursor
            && self
                .navigator
                .focus
                .get()
                .is_some_and(|focus| focus.is_focused(window));
        let activate = cx.listener(move |view, _: &gpui::ClickEvent, window, cx| {
            view.navigator.cursor = at;
            view.toggle_entry(at, window, cx);
        });
        let factor = self.navigator.factor(self.page.as_ref(), at);
        if factor <= 0.0 {
            // A row whose folder is fully collapsed keeps its slot so scroll indices stay
            // stable, but draws no content, height, hit target or focus stop.
            return div()
                .id(("pr-tree-row", at))
                .w_full()
                .h(px(0.0))
                .flex_none()
                .into_any_element();
        }
        let row_height = px(TREE_ROW_HEIGHT * factor);
        match &self.navigator.entries[at] {
            Entry::Directory { path, depth } => {
                let collapsed = self.navigator.collapsed.contains(path);
                let name = path.rsplit('/').next().unwrap_or(path);
                let selector = format!("pr-dir-{path}");
                div()
                    .id(("pr-tree-row", at))
                    .debug_selector(move || selector.clone())
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .w_full()
                    .h(row_height)
                    .flex_none()
                    .opacity(factor)
                    .overflow_hidden()
                    .pl(indent(*depth))
                    .pr_2()
                    .rounded(radius)
                    .text_size(text_xs)
                    .text_color(colors.fg_muted)
                    .cursor_pointer()
                    .border_1()
                    .border_color(if keyboard_cursor {
                        colors.focus
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(|el| el.bg(colors.hover).text_color(colors.fg))
                    .tooltip(Tooltip::text(visible_text(path)))
                    .on_click(activate)
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(CHEVRON_SLOT))
                            .child(
                                Icon::new(if collapsed {
                                    IconName::ChevronRight
                                } else {
                                    IconName::ChevronDown
                                })
                                .size(IconSize::Xs)
                                .color(colors.fg_muted),
                            ),
                    )
                    .child(
                        Icon::new(if collapsed {
                            IconName::Folder
                        } else {
                            IconName::FolderOpen
                        })
                        .size(IconSize::Xs)
                        .color(colors.fg_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(Ellipsis::new(visible_text(name))),
                    )
                    .into_any_element()
            }
            Entry::File { index, depth } => {
                let index = *index;
                let file = &self.page.as_ref().unwrap().files[index];
                let (folder, name) = split_filename(&file.filename);
                let is_selected = index == self.selected;
                let (badge_letter, badge_color) = status_badge(&file.status, &colors);
                let row_tooltip = if let Some(prev) = &file.previous_filename {
                    format!(
                        "{} (renamed from {}) · {} +{} −{}",
                        visible_text(&file.filename),
                        visible_text(prev),
                        status(&file.status),
                        file.additions,
                        file.deletions
                    )
                } else {
                    format!(
                        "{} · {} +{} −{}",
                        visible_text(&file.filename),
                        status(&file.status),
                        file.additions,
                        file.deletions
                    )
                };
                let group_name = gpui::SharedString::from(format!("pr-file-row-{index}"));
                let copy_path_str = file.filename.clone();
                div()
                    .id(("pr-file", index))
                    .debug_selector(move || format!("pr-file-{index}"))
                    .group(group_name.clone())
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .w_full()
                    .h(row_height)
                    .flex_none()
                    .opacity(factor)
                    .overflow_hidden()
                    .pl(indent(*depth))
                    .pr_1p5()
                    .rounded(radius)
                    .text_size(text_xs)
                    .cursor_pointer()
                    .border_1()
                    .border_color(if keyboard_cursor {
                        colors.focus
                    } else {
                        gpui::transparent_black()
                    })
                    .when(is_selected, |el| {
                        el.bg(colors.active)
                            .text_color(colors.fg)
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .when(!is_selected, |el| {
                        el.text_color(colors.fg_muted)
                            .hover(|s| s.bg(colors.hover).text_color(colors.fg))
                    })
                    .tooltip(Tooltip::text(row_tooltip))
                    .on_click(activate)
                    .when(!filtering, |el| {
                        el.child(div().flex_none().w(px(CHEVRON_SLOT)))
                    })
                    .child(
                        Icon::new(IconName::FileText)
                            .size(IconSize::Xs)
                            .color(if is_selected {
                                colors.fg
                            } else {
                                colors.fg_subtle
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .overflow_hidden()
                            .child(
                                div()
                                    .min_w_0()
                                    .when(!filtering || folder.is_empty(), |el| el.flex_1())
                                    .overflow_hidden()
                                    .child(Ellipsis::new(visible_text(name))),
                            )
                            .when(filtering && !folder.is_empty(), |el| {
                                el.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(colors.fg_subtle)
                                        .child(Ellipsis::new(visible_text(folder))),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .opacity(if is_selected { 1.0 } else { 0.0 })
                            .group_hover(group_name, |s| s.opacity(1.0))
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .child(copy_path(("pr-copy-file-path", index), copy_path_str)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(14.0))
                            .text_center()
                            .font_family(mono)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(badge_color)
                            .child(badge_letter),
                    )
                    .into_any_element()
            }
        }
    }

    pub(super) fn sash(&self, width: Pixels, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let colors = cx.theme().colors.clone();
        let owner = cx.entity_id();
        let sash_opacity = self.navigator.sash_opacity();
        let band_bounds = cx.entity();
        let drag_entity = cx.entity();
        div()
            .id("pr-files-sash")
            .debug_selector(|| "pr-files-sash".into())
            // Match the sidebar resize hit band width (8px), centered on the navigator/diff seam
            // so the hit area does not consume layout width.
            .absolute()
            .top_0()
            .bottom_0()
            .left((width - px(SIDEBAR_RESIZE_HIT_WIDTH / 2.0)).max(px(0.0)))
            .w(px(SIDEBAR_RESIZE_HIT_WIDTH))
            .block_mouse_except_scroll()
            .cursor(gpui::CursorStyle::ResizeLeftRight)
            .child(
                // Same rounded capsule width, radius, theme token and hover/drag fade as the
                // left and right sidebar sashes.
                div()
                    .debug_selector(|| "pr-files-sash-indicator".into())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px((SIDEBAR_RESIZE_HIT_WIDTH - SIDEBAR_SASH_WIDTH) / 2.0))
                    .w(px(SIDEBAR_SASH_WIDTH))
                    .rounded(px(SIDEBAR_SASH_WIDTH / 2.0))
                    .bg(colors.fg_muted.opacity(sash_opacity)),
            )
            .child(
                gpui::canvas(
                    move |bounds, _, cx| {
                        band_bounds.update(cx, |view, _| {
                            view.navigator.sash_bounds = Some(bounds);
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .on_hover(cx.listener(|view, hovered, _, cx| {
                let now = view.now_ms();
                let reduced = cx.reduce_motion() || cx.theme().reduced_motion;
                view.navigator.set_sash_hover(*hovered, now, reduced);
                cx.notify();
            }))
            .on_drag(
                NavigatorDrag {
                    owner,
                    grab: Cell::new(Pixels::ZERO),
                },
                move |drag, position, window, cx| {
                    drag.grab.set(position.x);
                    drag_entity.update(cx, |view, cx| {
                        let now = view.now_ms();
                        let reduced = cx.reduce_motion() || cx.theme().reduced_motion;
                        view.navigator.begin_sash_drag(now, reduced);
                        cx.notify();
                    });
                    cx.set_active_drag_cursor_style(gpui::CursorStyle::ResizeLeftRight, window);
                    cx.new(|_| SashDragView)
                },
            )
            .on_drag_move(
                cx.listener(move |view, event: &DragMoveEvent<NavigatorDrag>, _, cx| {
                    let drag = event.drag(cx);
                    if drag.owner == cx.entity_id() {
                        let delta = event.event.position.x - event.bounds.left() - drag.grab.get();
                        view.navigator.width = (width + delta).clamp(px(168.), px(540.));
                        let hovered = view
                            .navigator
                            .sash_bounds
                            .is_some_and(|band| band.contains(&event.event.position));
                        let now = view.now_ms();
                        let reduced = cx.reduce_motion() || cx.theme().reduced_motion;
                        view.navigator.set_sash_hover(hovered, now, reduced);
                        cx.notify();
                    }
                }),
            )
    }
}

struct SashDragView;

impl gpui::Render for SashDragView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn indent(depth: usize) -> Pixels {
    px(6. + depth.min(6) as f32 * INDENT)
}

fn status_badge(status: &Status, colors: &ely_core::theme::Palette) -> (&'static str, gpui::Hsla) {
    match status {
        Status::Added => ("A", colors.success),
        Status::Removed => ("D", colors.danger),
        Status::Renamed => ("R", colors.info),
        Status::Copied => ("C", colors.info),
        Status::Modified => ("M", colors.warning),
        Status::Unchanged => ("U", colors.fg_subtle),
        Status::Changed | Status::Other => ("M", colors.fg_muted),
    }
}

pub(super) fn copy_path(id: impl Into<gpui::ElementId>, path: String) -> IconButton {
    IconButton::new(id, IconName::Copy)
        .size(ControlSize::Sm)
        .tooltip(format!("Copy path · {}", visible_text(&path)))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
        })
}
