use super::{
    File, FilesView, Patch, RowKind, Status,
    context::Expansion,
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
    primitives::{Icon, IconName, Tooltip},
    theme::{ActiveTheme, ControlSize, IconSize, Radius, TextSize},
};
use gpui::{
    AnyElement, ClipboardItem, Context, FocusHandle, FontStyle, FontWeight, HighlightStyle,
    IntoElement, ListAlignment, ListHorizontalSizingBehavior, ListOffset, ListState, MouseButton,
    Pixels, ScrollStrategy, UniformListScrollHandle, Window, combine_highlights, div, list,
    prelude::*, px, uniform_list,
};
use std::{cell::OnceCell, ops::Range};

const MAX_SYNTAX_BYTES: usize = 1024;

pub(super) struct Diff {
    pub(super) focus: OnceCell<FocusHandle>,
    pub(super) selection: Option<Selection>,
    pub(super) dragging: bool,
    pub(super) context: Expansion,
    wrap: bool,
    pub(super) wrapped_list: ListState,
    pub(super) height_hint: std::cell::Cell<Option<(Pixels, Pixels)>>,
    pub(super) wrapped_motion: Motion<ListState>,
    pub(super) digits: usize,
}

impl Diff {
    pub(super) fn new() -> Self {
        let wrapped_list = ListState::new(0, ListAlignment::Top, px(120.));
        Self {
            focus: OnceCell::new(),
            selection: None,
            dragging: false,
            context: Expansion::default(),
            wrap: false,
            wrapped_motion: Motion::new(wrapped_list.clone()),
            wrapped_list,
            height_hint: std::cell::Cell::new(None),
            digits: 1,
        }
    }

    fn reset(&mut self, count: usize, digits: usize) {
        self.context = Expansion::default();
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

    pub(super) fn is_wrapped(&self) -> bool {
        self.wrap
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
        crate::ui::scroll::cancel_region(&mut self.diff_bars, &self.diff_motion);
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

    pub(super) fn rows(&self) -> &[Row] {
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
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let opacity = self.diff_bars.opacity(self.now_ms());
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let mono = theme.mono_family.clone();
        let text_sm = theme.text_size(TextSize::Sm);
        let text_xs = theme.text_size(TextSize::Xs);
        let radius_sm = theme.radius(Radius::Sm);
        // Match production SourceView code size (12px) and line height (19px at 100% DPI).
        let code_size = text_sm.to_pixels(window.rem_size());
        let line_height = (code_size * 1.6).round().max(px(18.));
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

        let (status_bg, status_fg) = status_pill_colors(&file.status, &colors);
        let file_meta = div()
            .flex()
            .items_center()
            .gap_2()
            .flex_none()
            .child(div().w(px(1.0)).h(px(14.0)).bg(colors.border))
            .child(
                div()
                    .px_1p5()
                    .py_0p5()
                    .rounded(radius_sm)
                    .bg(status_bg)
                    .text_size(text_xs)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(status_fg)
                    .child(status(&file.status)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .font_family(mono.clone())
                    .text_size(text_xs)
                    .child(
                        div()
                            .text_color(colors.success)
                            .child(format!("+{}", file.additions)),
                    )
                    .child(
                        div()
                            .text_color(colors.danger)
                            .child(format!("−{}", file.deletions)),
                    ),
            )
            .when(!self.rows().is_empty(), |el| {
                let wrapped = self.diff.wrap;
                el.child(
                    div()
                        .id("pr-diff-wrap-slot")
                        .debug_selector(|| "pr-diff-wrap".into())
                        .tooltip(Tooltip::text(if wrapped {
                            "Disable line wrap"
                        } else {
                            "Wrap long lines"
                        }))
                        .child(
                            Button::new("pr-diff-wrap", "Wrap")
                                .size(ControlSize::Sm)
                                .variant(if wrapped {
                                    ButtonVariant::Secondary
                                } else {
                                    ButtonVariant::Ghost
                                })
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.toggle_wrap(line_height);
                                    cx.notify();
                                })),
                        ),
                )
            });

        let current_path_bar = div()
            .flex()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .flex_1()
                    .min_w_0()
                    .child(
                        Icon::new(IconName::FileText)
                            .size(IconSize::Xs)
                            .color(colors.fg_subtle),
                    )
                    .child(self.path_row("", TextId::CurrentPath, &file.filename, cx)),
            )
            .child(file_meta);

        let mut header = div()
            .debug_selector(|| "pr-diff-file-header".into())
            .flex()
            .flex_col()
            .gap_1()
            .flex_shrink_0()
            .px_3()
            .py_1p5()
            .bg(colors.bg)
            .border_b_1()
            .border_color(colors.border)
            .child(current_path_bar);

        if let Some(previous) = &file.previous_filename {
            header =
                header.child(self.path_row("Renamed from", TextId::PreviousPath, previous, cx));
        }

        pane = pane.child(header);

        let (rows, partial) = match &file.patch {
            Patch::Unavailable => {
                return pane.child(
                    div()
                        .debug_selector(|| "pr-text-diff-unavailable".into())
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap_2()
                        .p_4()
                        .text_size(text_sm)
                        .text_color(colors.fg_muted)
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
                    .justify_between()
                    .flex_wrap()
                    .gap_2()
                    .px_3()
                    .py_1p5()
                    .bg(colors.warning_subtle)
                    .border_b_1()
                    .border_color(colors.border)
                    .text_size(text_xs)
                    .text_color(colors.fg)
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .size(IconSize::Xs)
                                    .color(colors.warning),
                            )
                            .child(if rows.is_empty() {
                                "This text patch could not be displayed."
                            } else {
                                "Showing the available portion of this text patch."
                            }),
                    )
                    .child(self.github_button()),
            );
        }
        if rows.is_empty() {
            return pane;
        }

        let gutter = px(8.0) + code_size * (0.62 * self.diff.digits as f32).max(1.5);
        let metrics = RowMetrics {
            code_size,
            line_height,
            gutter,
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
                opacity,
                false,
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
            scroll_region(
                lines,
                &self.diff_motion,
                "pr-diff",
                WheelAxes::Both,
                opacity,
                false,
                cx,
            )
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
        Button::new("pr-diff-open-github", "View on GitHub")
            .trailing_icon(IconName::ExternalLink)
            .size(ControlSize::Sm)
            .variant(ButtonVariant::Outline)
            .on_click(move |_, _, cx| cx.open_url(url.as_str()))
    }

    fn path_row(
        &self,
        label: &'static str,
        id: TextId,
        path: &str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.theme();
        let colors = &theme.colors;
        let text_xs = theme.text_size(TextSize::Xs);
        let (viewport_id, copy_id) = if id == TextId::PreviousPath {
            ("pr-diff-old-path", "pr-copy-old-path")
        } else {
            ("pr-diff-file-path", "pr-copy-current-path")
        };
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_1p5()
            .text_size(text_xs)
            .when(!label.is_empty(), |el| {
                el.child(
                    div()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .text_color(colors.fg_subtle)
                        .child(label),
                )
            })
            .child(
                div()
                    .id(viewport_id)
                    .flex_1()
                    .min_w_0()
                    .overflow_x_scroll()
                    .whitespace_nowrap()
                    .font_family(theme.mono_family.clone())
                    .text_color(if id == TextId::PreviousPath {
                        colors.fg_muted
                    } else {
                        colors.fg
                    })
                    .tooltip(Tooltip::text(super::visible_text(path)))
                    .child(self.selectable_text(id, path, Vec::new(), cx)),
            )
            .child(
                div()
                    .flex_none()
                    .debug_selector(move || copy_id.into())
                    .child(copy_path(copy_id, path.into())),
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
        if let RowKind::Gap(gap) = row.kind {
            return self.gap_row(gap, index, metrics.line_height, metrics.viewport_width, cx);
        }
        let colors = cx.theme().colors.clone();
        let (accent, background) = match row.kind {
            RowKind::Addition => (colors.success, colors.success.opacity(0.13)),
            RowKind::Deletion => (colors.danger, colors.danger.opacity(0.13)),
            RowKind::Header => (colors.fg_muted, colors.info_subtle.opacity(0.65)),
            RowKind::Note | RowKind::Context => (colors.fg_subtle, gpui::transparent_black()),
            RowKind::Gap(_) => unreachable!("gap rows are rendered separately"),
        };
        let number = |line: Option<u64>, divider: bool| {
            div()
                .w(metrics.gutter)
                .flex_shrink_0()
                .text_right()
                .pr_1p5()
                .text_color(colors.fg_subtle)
                .when(divider, |el| {
                    el.border_r_1().border_color(colors.border.opacity(0.6))
                })
                .child(line.map_or_else(String::new, |line| line.to_string()))
        };
        let code = is_code(row.kind);
        let base = div()
            .debug_selector(move || format!("pr-diff-row-{index}"))
            .flex()
            .items_start()
            .when(metrics.wrap, |el| el.w_full())
            .text_size(metrics.code_size)
            .line_height(metrics.line_height)
            .min_h(metrics.line_height)
            .bg(background)
            .when(row.kind == RowKind::Header, |el| {
                el.border_y_1().border_color(colors.border.opacity(0.5))
            })
            .when(!metrics.wrap, |el| {
                el.h(metrics.line_height)
                    .min_w(metrics.viewport_width)
                    .whitespace_nowrap()
            });
        if !code {
            let body = div().px_3().min_w_0().text_color(accent).child(
                crate::ui::script_runs::styled_code(super::visible_text(&row.text), []),
            );
            return base
                .child(self.observe_width(index, metrics, px(24.), body, cx))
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
            .pr_3()
            .min_h(metrics.line_height);
        let body = self.observe_width(index, metrics, metrics.gutter * 2. + px(34.), body, cx);
        base.child(number(row.old, false))
            .child(number(row.new, true))
            .child(
                div()
                    .w(px(18.))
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

fn status_pill_colors(
    status: &Status,
    colors: &ely_core::theme::Palette,
) -> (gpui::Hsla, gpui::Hsla) {
    match status {
        Status::Added => (colors.success_subtle, colors.success),
        Status::Removed => (colors.danger_subtle, colors.danger),
        Status::Renamed | Status::Copied => (colors.info_subtle, colors.info),
        Status::Modified => (colors.warning_subtle, colors.warning),
        Status::Unchanged | Status::Changed | Status::Other => (colors.hover, colors.fg_muted),
    }
}

#[derive(Clone, Copy)]
struct RowMetrics {
    code_size: Pixels,
    line_height: Pixels,
    gutter: Pixels,
    wrap: bool,
    viewport_width: Pixels,
}
