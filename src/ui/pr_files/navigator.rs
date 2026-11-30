use super::{FilesView, Page, Status, status, visible_text};
use crate::ui::scroll;
use ely_core::{
    buttons::IconButton,
    forms::{Input, InputEvent, TextInput},
    primitives::{Icon, IconName, Tooltip},
    theme::{ActiveTheme, ControlSize, IconSize, Radius, TextSize},
    typography::Ellipsis,
};
use gpui::{
    ClipboardItem, Context, DragMoveEvent, Entity, EntityId, FocusHandle, FontWeight, IntoElement,
    Pixels, Subscription, Window, div, prelude::*, px, uniform_list,
};
use std::{
    cell::{Cell, OnceCell},
    collections::HashSet,
    ops::Range,
};

#[derive(Clone)]
enum Entry {
    Directory { path: String, depth: usize },
    File { index: usize, depth: usize },
}

pub(super) struct Navigator {
    pub(super) width: Pixels,
    pub(super) shown: bool,
    collapsed: HashSet<String>,
    entries: Vec<Entry>,
    cursor: usize,
    input: Option<Entity<TextInput>>,
    subscription: Option<Subscription>,
    focus: OnceCell<FocusHandle>,
}

const TREE_ROW_HEIGHT: f32 = 26.0;
const INDENT: f32 = 14.0;
const CHEVRON_SLOT: f32 = 16.0;

impl Navigator {
    pub(super) fn new() -> Self {
        Self {
            width: px(268.),
            shown: true,
            collapsed: HashSet::new(),
            entries: Vec::new(),
            cursor: 0,
            input: None,
            subscription: None,
            focus: OnceCell::new(),
        }
    }

    pub(super) fn stacked_height(&self) -> Pixels {
        px(50.0 + self.entries.len().max(1) as f32 * TREE_ROW_HEIGHT + 14.0)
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
        self.entries = page.map_or_else(Vec::new, |page| entries(page, query, &self.collapsed));
        self.cursor = 0;
    }
}

fn entries(page: &Page, query: &str, collapsed: &HashSet<String>) -> Vec<Entry> {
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
            if collapsed.contains(path) {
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
        self.navigator.rebuild(self.page.as_ref(), cx);
        self.file_motion.set_offset(gpui::Point::default());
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
        match self.navigator.entries.get(at).cloned() {
            Some(Entry::Directory { path, .. }) => {
                if !self.navigator.collapsed.remove(&path) {
                    self.navigator.collapsed.insert(path.clone());
                }
                self.navigator.rebuild(self.page.as_ref(), cx);
                if let Some(position) = self.navigator.entries.iter().position(|entry| {
                    matches!(entry, Entry::Directory { path: candidate, .. } if *candidate == path)
                }) {
                    self.navigator.cursor = position;
                }
            }
            Some(Entry::File { index, .. }) if index != self.selected => self.select_file(index),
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
        let files = uniform_list(
            "pr-files-list",
            entries_len,
            cx.processor(|view, range: Range<usize>, window, cx| {
                range
                    .map(|at| view.navigator_entry(at, window, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.file_scroll)
        .size_full()
        .py(edge_gap);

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
            .debug_selector(|| "pr-files-navigator".into())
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
                        view.file_scroll
                            .scroll_to_item(next, gpui::ScrollStrategy::Nearest);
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
                    .min_h(px(TREE_ROW_HEIGHT))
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
                    .min_h(px(TREE_ROW_HEIGHT))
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
        div()
            .id("pr-files-sash")
            .debug_selector(|| "pr-files-sash".into())
            // Overlay the start of the diff so the resize hit area does not consume layout width.
            .absolute()
            .top_0()
            .left(width)
            .w(px(5.))
            .h_full()
            .block_mouse_except_scroll()
            .cursor(gpui::CursorStyle::ResizeLeftRight)
            .border_l_1()
            .border_color(colors.border)
            .hover(|el| el.bg(colors.border_strong.opacity(0.5)))
            .on_drag(
                NavigatorDrag {
                    owner,
                    grab: Cell::new(Pixels::ZERO),
                },
                |drag, position, _, cx| {
                    drag.grab.set(position.x);
                    cx.new(|_| SashDragView)
                },
            )
            .on_drag_move(
                cx.listener(move |view, event: &DragMoveEvent<NavigatorDrag>, _, cx| {
                    let drag = event.drag(cx);
                    if drag.owner == cx.entity_id() {
                        let delta = event.event.position.x - event.bounds.left() - drag.grab.get();
                        view.navigator.width = (width + delta).clamp(px(168.), px(540.));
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
