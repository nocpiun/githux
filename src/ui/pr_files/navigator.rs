use super::{FilesView, Page, status, visible_text};
use crate::ui::scroll;
use ely_core::{
    buttons::IconButton,
    forms::{InputEvent, TextInput},
    primitives::{IconName, Tooltip},
    theme::{ActiveTheme, ControlSize},
};
use gpui::{
    ClipboardItem, Context, DragMoveEvent, Entity, EntityId, FocusHandle, IntoElement, Pixels,
    Subscription, Window, div, prelude::*, px, uniform_list,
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

const FILE_ROW_REMS: f32 = 2.5;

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

    pub(super) fn stacked_height(&self) -> gpui::Rems {
        gpui::rems(3. + self.entries.len().max(1) as f32 * FILE_ROW_REMS)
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
            let input = cx.new(|cx| TextInput::new(window, cx).placeholder("Filter this page"));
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
        let entries = &self.navigator.entries;
        let files = uniform_list(
            "pr-files-list",
            entries.len(),
            cx.processor(|view, range: Range<usize>, window, cx| {
                range
                    .map(|at| view.navigator_entry(at, window, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.file_scroll)
        .size_full();
        let body = if entries.is_empty() {
            div()
                .px_2()
                .text_sm()
                .text_color(cx.theme().colors.fg_muted)
                .child("No matching files on this page.")
        } else {
            super::scroll_region(
                files,
                &self.file_motion,
                "pr-files",
                scroll::WheelAxes::Vertical,
                cx,
            )
        };
        div()
            .debug_selector(|| "pr-files-navigator".into())
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .w(width)
            .flex_shrink_0()
            .child(
                div()
                    .debug_selector(|| "pr-files-filter".into())
                    .p_2()
                    .child(self.navigator.input.clone().unwrap()),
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
        let colors = cx.theme().colors.clone();
        let keyboard_cursor = at == self.navigator.cursor
            && self
                .navigator
                .focus
                .get()
                .is_some_and(|focus| focus.is_focused(window));
        let row = div()
            .id(("pr-tree-row", at))
            .flex()
            .items_center()
            .w_full()
            .h(gpui::rems(FILE_ROW_REMS))
            .pr(px(9.))
            .border_l_2()
            .border_color(if keyboard_cursor {
                colors.fg_muted
            } else {
                gpui::transparent_black()
            })
            .hover(|el| el.bg(colors.selection.opacity(0.45)));
        let activate = cx.listener(move |view, _: &gpui::ClickEvent, window, cx| {
            view.navigator.cursor = at;
            view.toggle_entry(at, window, cx);
        });
        match &self.navigator.entries[at] {
            Entry::Directory { path, depth } => {
                let marker = if self.navigator.collapsed.contains(path) {
                    "▸"
                } else {
                    "▾"
                };
                let name = path.rsplit('/').next().unwrap_or(path);
                let selector = format!("pr-dir-{path}");
                row.debug_selector(move || selector.clone())
                    .pl(indent(*depth))
                    .gap_1()
                    .cursor_pointer()
                    .tooltip(Tooltip::text(visible_text(path)))
                    .on_click(activate)
                    .child(marker)
                    .child(div().truncate().text_sm().child(visible_text(name)))
                    .into_any_element()
            }
            Entry::File { index, depth } => {
                let index = *index;
                let file = &self.page.as_ref().unwrap().files[index];
                let (folder, name) = split_filename(&file.filename);
                row.pl(indent(*depth))
                    .when(index == self.selected, |el| el.bg(colors.selection))
                    .child(
                        div()
                            .id(("pr-file", index))
                            .debug_selector(move || format!("pr-file-{index}"))
                            .flex_1()
                            .h_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .cursor_pointer()
                            .tooltip(Tooltip::text(visible_text(&file.filename)))
                            .on_click(activate)
                            .child(div().truncate().text_sm().child(visible_text(name)))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(colors.fg_muted)
                                    .child(status(&file.status))
                                    .child(
                                        div()
                                            .text_color(colors.success)
                                            .child(format!("+{}", file.additions)),
                                    )
                                    .child(
                                        div()
                                            .text_color(colors.danger)
                                            .child(format!("−{}", file.deletions)),
                                    )
                                    .when(!folder.is_empty() && *depth == 0, |el| {
                                        el.child(div().truncate().child(visible_text(folder)))
                                    }),
                            ),
                    )
                    .child(copy_path(
                        ("pr-copy-file-path", index),
                        file.filename.clone(),
                    ))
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
            .w(px(6.))
            .h_full()
            .flex_shrink_0()
            .cursor(gpui::CursorStyle::ResizeLeftRight)
            .border_l_1()
            .border_color(colors.border)
            .hover(|el| el.bg(colors.selection))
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
                        view.navigator.width = (width + delta).clamp(px(148.), px(540.));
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
    px(8. + depth.min(5) as f32 * 10.)
}

pub(super) fn copy_path(id: impl Into<gpui::ElementId>, path: String) -> IconButton {
    IconButton::new(id, IconName::Copy)
        .size(ControlSize::Sm)
        .tooltip(format!("Copy path · {}", visible_text(&path)))
        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(path.clone())))
}
