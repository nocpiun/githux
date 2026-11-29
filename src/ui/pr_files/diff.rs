use super::{
    File, FilesView, Patch, RowKind,
    navigator::copy_path,
    scroll_region,
    selection::{Selection, TextId},
    status,
};
use crate::github::pr_files::patch::Row;
use crate::ui::scroll::{Motion, ScrollTarget, WheelAxes};
use ely_core::{
    buttons::{Button, ButtonVariant},
    forms::{code_highlights_with, syntax_of},
    primitives::Tooltip,
    theme::{ActiveTheme, ControlSize},
};
use gpui::{
    AnyElement, ClipboardItem, Context, FocusHandle, FontStyle, HighlightStyle, IntoElement,
    ListAlignment, ListHorizontalSizingBehavior, ListOffset, ListState, MouseButton, Pixels,
    ScrollStrategy, UniformListScrollHandle, Window, combine_highlights, div, list, prelude::*, px,
    uniform_list,
};
use std::{cell::OnceCell, ops::Range};

const MAX_SYNTAX_BYTES: usize = 1024;

pub(super) struct Diff {
    pub(super) focus: OnceCell<FocusHandle>,
    pub(super) selection: Option<Selection>,
    pub(super) dragging: bool,
    wrap: bool,
    wrapped_list: ListState,
    height_hint: std::cell::Cell<Option<(Pixels, Pixels)>>,
    pub(super) wrapped_motion: Motion<ListState>,
    digits: usize,
}

impl Diff {
    pub(super) fn new() -> Self {
        let wrapped_list = ListState::new(0, ListAlignment::Top, px(120.));
        Self {
            focus: OnceCell::new(),
            selection: None,
            dragging: false,
            wrap: false,
            wrapped_motion: Motion::new(wrapped_list.clone()),
            wrapped_list,
            height_hint: std::cell::Cell::new(None),
            digits: 1,
        }
    }

    fn reset(&mut self, count: usize, digits: usize) {
        self.digits = digits;
        self.selection = None;
        self.dragging = false;
        self.wrapped_motion.cancel();
        self.height_hint.set(None);
        self.wrapped_list.reset(count);
    }

    pub(super) fn cancel(&mut self) {
        self.dragging = false;
        self.wrapped_motion.cancel();
    }
}

pub(super) fn is_code(kind: RowKind) -> bool {
    matches!(
        kind,
        RowKind::Context | RowKind::Deletion | RowKind::Addition
    )
}

impl FilesView {
    pub(super) fn reset_diff(&mut self) {
        self.diff_scroll = UniformListScrollHandle::new();
        self.diff_motion = Motion::new(self.diff_scroll.0.borrow().base_handle.clone());
        self.widest_row = None;
        self.widest_text = Pixels::ZERO;
        let rows = self.rows();
        let max = rows
            .iter()
            .flat_map(|row| [row.old, row.new])
            .flatten()
            .max()
            .unwrap_or(1);
        self.diff.reset(rows.len(), max.ilog10() as usize + 1);
    }

    fn rows(&self) -> &[Row] {
        match self.file().map(|file| &file.patch) {
            Some(Patch::Text { rows, .. }) => rows,
            _ => &[],
        }
    }

    fn toggle_wrap(&mut self, line_height: Pixels) {
        self.diff_motion.cancel();
        self.diff.wrapped_motion.cancel();
        let offset = self.diff.wrapped_list.logical_scroll_top();
        if self.diff.wrap {
            self.diff_scroll
                .scroll_to_item_strict(offset.item_ix, ScrollStrategy::Top);
        } else {
            let y = -self.diff_scroll.0.borrow().base_handle.offset().y;
            self.diff.wrapped_list.scroll_to(ListOffset {
                item_ix: (f32::from(y) / f32::from(line_height)) as usize,
                offset_in_item: Pixels::ZERO,
            });
        }
        self.diff.wrap = !self.diff.wrap;
    }

    pub(super) fn render_diff(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let mono = theme.mono_family.clone();
        let line_height = (window.rem_size() * 1.4).ceil().max(px(18.));
        let focus = self
            .diff
            .focus
            .get_or_init(|| cx.focus_handle().tab_stop(true));
        let mut pane = div()
            .id("pr-diff-pane")
            .track_focus(focus)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, _, _, _| view.diff.dragging = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _, _, _| view.diff.dragging = false),
            )
            .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, _, cx| {
                let key = &event.keystroke;
                if !key.modifiers.secondary(cx) {
                    return;
                }
                match key.key.as_str() {
                    "c" => {
                        if let Some(text) = view.selected_text() {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                        }
                    }
                    "a" => {
                        view.select_all();
                        cx.notify();
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }));
        let Some(file) = self.file() else {
            return pane;
        };
        let mut paths = div().flex().flex_col().flex_shrink_0().px_2().pt_1();
        if let Some(previous) = &file.previous_filename {
            paths = paths.child(self.path_row("Old", TextId::PreviousPath, previous, cx));
        }
        paths = paths.child(self.path_row(
            if file.previous_filename.is_some() {
                "New"
            } else {
                ""
            },
            TextId::CurrentPath,
            &file.filename,
            cx,
        ));
        pane = pane.child(paths).child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap_2()
                .px_2()
                .pb_1()
                .flex_shrink_0()
                .text_sm()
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
                .when(!self.rows().is_empty(), |el| {
                    el.child(
                        div().debug_selector(|| "pr-diff-wrap".into()).child(
                            Button::new(
                                "pr-diff-wrap",
                                if self.diff.wrap {
                                    "Wrap: on"
                                } else {
                                    "Wrap: off"
                                },
                            )
                            .size(ControlSize::Sm)
                            .variant(ButtonVariant::Ghost)
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    view.toggle_wrap(line_height);
                                    cx.notify();
                                },
                            )),
                        ),
                    )
                }),
        );
        let (rows, partial) = match &file.patch {
            Patch::Unavailable => {
                return pane.child(
                    div()
                        .debug_selector(|| "pr-text-diff-unavailable".into())
                        .p_2()
                        .child("GitHub did not include a text patch for this file.")
                        .child(self.github_button()),
                );
            }
            Patch::Text { rows, partial } => (rows, *partial),
        };
        if partial {
            pane = pane.child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_1()
                    .px_2()
                    .text_sm()
                    .flex_shrink_0()
                    .child(if rows.is_empty() {
                        "This text patch could not be displayed."
                    } else {
                        "Showing the available portion of this text patch."
                    })
                    .child(self.github_button()),
            );
        }
        if rows.is_empty() {
            return pane;
        }

        let metrics = RowMetrics {
            line_height,
            gutter: window.rem_size() * (0.56 * self.diff.digits as f32 + 0.35).max(2.15),
            wrap: self.diff.wrap,
            viewport_width: self.diff_motion.viewport_bounds().size.width,
        };
        let body = if self.diff.wrap {
            let entity = cx.entity().downgrade();
            let lines = list(self.diff.wrapped_list.clone(), move |index, _, cx| {
                entity
                    .update(cx, |view, cx| view.diff_row(index, metrics, cx))
                    .unwrap_or_else(|_| div().into_any_element())
            })
            .size_full();
            let entity = cx.entity().downgrade();
            let lines = div()
                .size_full()
                .child(lines)
                .on_children_prepainted(move |_, _, cx| {
                    let _ = entity.update(cx, |view, cx| {
                        let state = &view.diff.wrapped_list;
                        let width = state.viewport_bounds().size.width;
                        let stamp = (width, metrics.line_height);
                        // GPUI invalidates all width-dependent measurements on resize.
                        // Estimate unseen rows once per width, then let visible rows
                        // refine the extent without shaping the rest of the patch.
                        if width > Pixels::ZERO && view.diff.height_hint.get() != Some(stamp) {
                            let _ = state.clone().with_uniform_item_height(metrics.line_height);
                            view.diff.height_hint.set(Some(stamp));
                            cx.notify();
                        }
                    });
                });
            scroll_region(
                lines,
                &self.diff.wrapped_motion,
                "pr-diff",
                WheelAxes::Vertical,
                cx,
            )
        } else {
            let lines = uniform_list(
                "pr-diff-lines",
                rows.len(),
                cx.processor(move |view, range: Range<usize>, _, cx| {
                    range
                        .map(|index| view.diff_row(index, metrics, cx))
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.diff_scroll)
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .with_width_from_item(self.widest_row)
            .size_full();
            scroll_region(lines, &self.diff_motion, "pr-diff", WheelAxes::Both, cx)
        };
        pane.child(
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .font_family(mono)
                .child(body),
        )
    }

    fn github_button(&self) -> Button {
        let target = self.session.target();
        let mut url = reqwest::Url::parse("https://github.com").expect("fixed GitHub origin");
        url.path_segments_mut().expect("HTTPS URL").extend([
            target.repository.owner(),
            target.repository.name(),
            "pull",
            &target.number.to_string(),
            "files",
        ]);
        Button::new("pr-diff-open-github", "View PR files on GitHub")
            .size(ControlSize::Sm)
            .variant(ButtonVariant::Ghost)
            .on_click(move |_, _, cx| cx.open_url(url.as_str()))
    }

    fn path_row(
        &self,
        label: &'static str,
        id: TextId,
        path: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let (viewport_id, copy_id) = if id == TextId::PreviousPath {
            ("pr-diff-old-path", "pr-copy-old-path")
        } else {
            ("pr-diff-file-path", "pr-copy-current-path")
        };
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap_1()
            .text_sm()
            .when(!label.is_empty(), |el| {
                el.child(
                    div()
                        .w(gpui::rems(2.5))
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .text_color(cx.theme().colors.fg_muted)
                        .child(label),
                )
            })
            .child(
                div()
                    .flex_none()
                    .debug_selector(move || copy_id.into())
                    .child(copy_path(copy_id, path.into())),
            )
            .child(
                div()
                    .id(viewport_id)
                    .flex_1()
                    .min_w_0()
                    .overflow_x_scroll()
                    .whitespace_nowrap()
                    .font_family(cx.theme().mono_family.clone())
                    .tooltip(Tooltip::text(super::visible_text(path)))
                    .child(self.selectable_text(id, path, Vec::new(), cx)),
            )
    }

    fn diff_row(&self, index: usize, metrics: RowMetrics, cx: &mut Context<Self>) -> AnyElement {
        let Some(
            file @ File {
                patch: Patch::Text { rows, .. },
                ..
            },
        ) = self.file()
        else {
            return div().into_any_element();
        };
        let row = &rows[index];
        let colors = cx.theme().colors.clone();
        let (accent, background) = match row.kind {
            RowKind::Addition => (colors.success, colors.success.opacity(0.13)),
            RowKind::Deletion => (colors.danger, colors.danger.opacity(0.13)),
            RowKind::Header => (colors.fg_muted, colors.fg.opacity(0.07)),
            RowKind::Note | RowKind::Context => (colors.fg_muted, gpui::transparent_black()),
        };
        let number = |line: Option<u64>| {
            div()
                .w(metrics.gutter)
                .flex_shrink_0()
                .text_right()
                .pr_1()
                .text_color(colors.fg_muted)
                .child(line.map_or_else(String::new, |line| line.to_string()))
        };
        let code = is_code(row.kind);
        let base = div()
            .debug_selector(move || format!("pr-diff-row-{index}"))
            .flex()
            .items_start()
            .when(metrics.wrap, |el| el.w_full())
            .text_sm()
            .line_height(metrics.line_height)
            .min_h(metrics.line_height)
            .bg(background)
            .when(!metrics.wrap, |el| {
                el.h(metrics.line_height)
                    .min_w(metrics.viewport_width)
                    .whitespace_nowrap()
            });
        if !code {
            let body = div()
                .px_2()
                .min_w_0()
                .text_color(accent)
                .child(super::visible_text(&row.text));
            return base
                .child(self.observe_width(index, metrics, Pixels::ZERO, body, cx))
                .into_any_element();
        }
        let filename = if row.kind == RowKind::Deletion {
            file.previous_filename.as_deref().unwrap_or(&file.filename)
        } else {
            &file.filename
        };
        let syntax = syntax_of(filename).filter(|_| row.text.len() <= MAX_SYNTAX_BYTES);
        let styles = syntax.map_or_else(Vec::new, |syntax| {
            code_highlights_with(&row.text, syntax, cx)
                .into_iter()
                .map(|(range, highlight)| {
                    (
                        range,
                        HighlightStyle {
                            color: Some(highlight.color),
                            font_weight: highlight.weight,
                            font_style: highlight.italic.then_some(FontStyle::Italic),
                            ..Default::default()
                        },
                    )
                })
                .collect()
        });
        let words = super::words::changed_words(rows, index)
            .into_iter()
            .map(|range| {
                (
                    range,
                    HighlightStyle {
                        background_color: Some(accent.opacity(0.30)),
                        ..Default::default()
                    },
                )
            });
        let body = self
            .selectable_text(
                TextId::Code(index),
                &row.text,
                combine_highlights(styles, words).collect(),
                cx,
            )
            .pl_1()
            .min_h(metrics.line_height);
        let body = self.observe_width(index, metrics, metrics.gutter * 2. + px(19.), body, cx);
        base.child(number(row.old))
            .child(number(row.new))
            .child(
                div()
                    .w(px(15.))
                    .flex_shrink_0()
                    .text_center()
                    .text_color(accent)
                    .child(row.kind.prefix()),
            )
            .child(body)
            .into_any_element()
    }

    fn observe_width(
        &self,
        index: usize,
        metrics: RowMetrics,
        extra: Pixels,
        body: gpui::Div,
        cx: &Context<Self>,
    ) -> gpui::Div {
        if metrics.wrap {
            return body.flex_1().min_w_0();
        }
        let entity = cx.entity().downgrade();
        body.flex_shrink_0()
            .on_children_prepainted(move |bounds, window, cx| {
                let Some(text) = bounds.first() else {
                    return;
                };
                let width = text.size.width + extra;
                let grew = entity
                    .update(cx, |view, _| {
                        if width <= view.widest_text {
                            return false;
                        }
                        view.widest_text = width;
                        view.widest_row = Some(index);
                        true
                    })
                    .unwrap_or(false);
                if grew {
                    window.request_animation_frame();
                }
            })
    }
}

#[derive(Clone, Copy)]
struct RowMetrics {
    line_height: Pixels,
    gutter: Pixels,
    wrap: bool,
    viewport_width: Pixels,
}
