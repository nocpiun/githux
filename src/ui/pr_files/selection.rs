use super::{FilesView, append_visible_char};
use ely_core::theme::ActiveTheme;
use gpui::{
    Context, CursorStyle, HighlightStyle, MouseButton, MouseDownEvent, MouseMoveEvent,
    combine_highlights, div, prelude::*,
};
use std::{ops::Range, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TextId {
    PreviousPath,
    CurrentPath,
    Code(usize),
}

#[derive(Clone, Copy)]
pub(super) struct Selection {
    source: TextId,
    anchor: (usize, usize),
    head: (usize, usize),
}

impl Selection {
    pub(super) fn splice_gap(&mut self, index: usize, count: usize) {
        if !matches!(self.source, TextId::Code(_)) {
            return;
        }
        for point in [&mut self.anchor, &mut self.head] {
            if point.0 > index {
                point.0 = point.0 - 1 + count;
            }
        }
    }

    fn accepts(self, target: TextId) -> bool {
        self.source == target || matches!((self.source, target), (TextId::Code(_), TextId::Code(_)))
    }

    fn range(self, target: TextId, len: usize) -> Option<Range<usize>> {
        if !self.accepts(target) {
            return None;
        }
        let row = target.row();
        let start = self.anchor.min(self.head);
        let end = self.anchor.max(self.head);
        if !(start.0..=end.0).contains(&row) {
            return None;
        }
        let from = if row == start.0 { start.1 } else { 0 };
        let to = if row == end.0 { end.1 } else { len };
        (from < to).then_some(from..to)
    }
}

impl TextId {
    fn row(self) -> usize {
        match self {
            Self::Code(index) => index,
            Self::PreviousPath | Self::CurrentPath => 0,
        }
    }
}

impl FilesView {
    pub(super) fn selectable_text(
        &self,
        id: TextId,
        raw: &str,
        styles: Vec<(Range<usize>, HighlightStyle)>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let display = Rc::new(DisplayText::new(raw));
        let selection = self.diff.selection.and_then(|s| s.range(id, raw.len()));
        let colors = &cx.theme().colors;
        let styles = if let Some(range) = selection {
            // Selection supersedes the word-change fill while keeping syntax colors.
            combine_highlights(
                styles,
                [(
                    range.clone(),
                    HighlightStyle {
                        background_color: Some(colors.selection),
                        ..Default::default()
                    },
                )],
            )
            .map(|(span, mut style)| {
                if range.contains(&span.start) {
                    style.background_color = Some(colors.selection);
                }
                (span, style)
            })
            .collect()
        } else {
            styles
        };
        let text = crate::ui::script_runs::styled_code(
            display.text.clone(),
            styles.into_iter().map(|(range, style)| {
                (
                    display.display_index(range.start)..display.display_index(range.end),
                    style,
                )
            }),
        );
        let press_layout = text.layout().clone();
        let drag_layout = text.layout().clone();
        let press_text = display.clone();
        let at = move |position| {
            let index = drag_layout
                .index_for_position(position)
                .unwrap_or_else(|index| index);
            (id.row(), display.raw_index(index))
        };
        div()
            .debug_selector(move || match id {
                TextId::Code(index) => format!("pr-diff-code-{index}"),
                TextId::PreviousPath => "pr-diff-old-path-text".into(),
                TextId::CurrentPath => "pr-diff-file-path-text".into(),
            })
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                    view.diff_motion.cancel();
                    view.diff.cancel();
                    window.focus(view.diff.focus.get().expect("diff is rendered"), cx);
                    let index = press_layout
                        .index_for_position(event.position)
                        .unwrap_or_else(|index| index);
                    let head = (id.row(), press_text.raw_index(index));
                    let anchor = if event.modifiers.shift {
                        view.diff
                            .selection
                            .filter(|s| s.accepts(id))
                            .map_or(head, |s| s.anchor)
                    } else {
                        head
                    };
                    view.diff.selection = Some(Selection {
                        source: id,
                        anchor,
                        head,
                    });
                    view.diff.dragging = true;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |view, event: &MouseMoveEvent, _, cx| {
                if view.diff.dragging
                    && event.dragging()
                    && let Some(selection) = view.diff.selection.as_mut().filter(|s| s.accepts(id))
                {
                    let head = at(event.position);
                    if selection.head != head {
                        selection.head = head;
                        cx.notify();
                    }
                }
            }))
            .child(text)
    }

    pub(super) fn selected_text(&self) -> Option<String> {
        let selection = self.diff.selection?;
        if selection.anchor == selection.head {
            return None;
        }
        let file = self.file()?;
        let path = match selection.source {
            TextId::PreviousPath => file.previous_filename.as_deref(),
            TextId::CurrentPath => Some(file.filename.as_str()),
            TextId::Code(_) => {
                let rows = self.rows();
                let (start, end) = (
                    selection.anchor.min(selection.head),
                    selection.anchor.max(selection.head),
                );
                let mut copied = String::new();
                for (index, row) in rows.iter().enumerate().take(end.0 + 1).skip(start.0) {
                    if !super::diff::is_code(row.kind) {
                        continue;
                    }
                    if index > start.0 {
                        copied.push('\n');
                    }
                    let from = if index == start.0 { start.1 } else { 0 };
                    let to = if index == end.0 {
                        end.1
                    } else {
                        row.text.len()
                    };
                    copied.push_str(&row.text[from..to]);
                }
                return Some(copied);
            }
        }?;
        let range = selection.range(selection.source, path.len())?;
        Some(path[range].into())
    }

    pub(super) fn select_all(&mut self) {
        let Some(file) = self.file() else {
            return;
        };
        let source = self.diff.selection.map_or(TextId::Code(0), |s| s.source);
        let (anchor, head) = match source {
            TextId::CurrentPath => ((0, 0), (0, file.filename.len())),
            TextId::PreviousPath => (
                (0, 0),
                (0, file.previous_filename.as_ref().map_or(0, String::len)),
            ),
            TextId::Code(_) => {
                let rows = self.rows();
                let Some(first) = rows.iter().position(|row| super::diff::is_code(row.kind)) else {
                    return;
                };
                let last = rows
                    .iter()
                    .rposition(|row| super::diff::is_code(row.kind))
                    .unwrap_or(first);
                ((first, 0), (last, rows[last].text.len()))
            }
        };
        self.diff.selection = Some(Selection {
            source,
            anchor,
            head,
        });
    }
}

struct DisplayText {
    text: String,
    // Only characters whose rendered byte length changed need an offset entry.
    escapes: Vec<(Range<usize>, Range<usize>)>,
}

impl DisplayText {
    fn new(raw: &str) -> Self {
        let mut text = String::with_capacity(raw.len());
        let mut escapes = Vec::new();
        for (at, ch) in raw.char_indices() {
            let start = text.len();
            append_visible_char(&mut text, ch);
            if text.len() - start != ch.len_utf8() {
                escapes.push((at..at + ch.len_utf8(), start..text.len()));
            }
        }
        Self { text, escapes }
    }

    fn display_index(&self, raw: usize) -> usize {
        let before = self.escapes.partition_point(|(range, _)| range.end <= raw);
        if before == 0 {
            raw
        } else {
            let (original, shown) = &self.escapes[before - 1];
            shown.end + raw - original.end
        }
    }

    fn raw_index(&self, display: usize) -> usize {
        let display = self.text.floor_char_boundary(display.min(self.text.len()));
        let before = self
            .escapes
            .partition_point(|(_, range)| range.end <= display);
        if let Some((original, shown)) = self
            .escapes
            .get(before)
            .filter(|(_, shown)| shown.contains(&display))
        {
            return if (display - shown.start) * 2 < shown.len() {
                original.start
            } else {
                original.end
            };
        }
        if before == 0 {
            display
        } else {
            let (original, shown) = &self.escapes[before - 1];
            original.end + display - shown.end
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_changed_selection_maps_escaped_characters_to_original_bytes() {
        let raw = "α\t\u{202e}🧪";
        let display = DisplayText::new(raw);
        assert_eq!(display.text, "α    \\u{202e}🧪");
        for index in raw
            .char_indices()
            .map(|(index, _)| index)
            .chain([raw.len()])
        {
            assert_eq!(display.raw_index(display.display_index(index)), index);
        }
        assert_eq!(display.raw_index(3), "α".len());
        assert_eq!(display.raw_index(5), "α\t".len());
    }
}
