//! One continuous shaped paragraph: prose in Noto Sans, inline code in the
//! theme's code font inside a padded rounded box.
//!
//! Code padding is a layout advance and participates in wrapping, painting and
//! pointer hit testing, so the box can never overlap its neighbours and a copy
//! never contains padding characters. Selection is owned by the document: a
//! paragraph receives the document-wide range to paint and reports pointer
//! positions as document offsets, so a drag can cross blocks. The paragraph
//! therefore keeps no selection of its own.

use std::{cell::RefCell, ops::Range, rc::Rc};

use ely_core::theme::ActiveTheme;
use gpui::{
    App, AvailableSpace, Bounds, CursorStyle, Element, ElementId, GlobalElementId, HighlightStyle,
    Hitbox, HitboxBehavior, InspectorElementId, IntoElement, LayoutId, Pixels, Point, RenderOnce,
    ShapedLine, SharedString, Styled, TextAlign, Window, div, fill, point, prelude::*, px, size,
};
use unicode_segmentation::UnicodeSegmentation;

use super::ast::{Inline, Style};
use super::document::OnLink;
use crate::ui::reader::links::WORK_REFERENCE_SCHEME;

struct LinkRect {
    start: usize,
    bounds: Bounds<Pixels>,
}

/// Horizontal inset of a code box, on each side.
const PAD_X: f32 = 3.5;
/// Vertical inset of a code box, on each side.
const PAD_Y: f32 = 1.0;
/// Corner radius of a code box.
const RADIUS: f32 = 4.0;

#[derive(Clone)]
struct Piece {
    range: Range<usize>,
    line: ShapedLine,
    origin: Point<Pixels>,
    code: bool,
    /// The code region ends here, so the box closes with its right inset.
    closes: bool,
}

/// One paragraph's real layout, shared with the document that owns selection.
#[derive(Default)]
pub struct LocalLayout {
    pieces: Vec<Piece>,
    bounds: Bounds<Pixels>,
    /// The painted rectangles of the interactive link runs, relative to the
    /// paragraph origin. One rectangle per wrapped row segment, so a link that
    /// wraps stays a link on every row and nothing beside it becomes one.
    links: Vec<LinkRect>,
    line_height: Pixels,
    /// Font families requested for code pieces, for the test snapshot.
    code_fonts: Vec<SharedString>,
    /// Alignment applied to the shaped rows (table columns).
    align: TextAlign,
    /// The font size these rows were shaped at.
    font_size: Pixels,
    /// How many syntax colour runs this paragraph asked for. Zero for prose,
    /// inline code and fences without an explicit supported language.
    syntax_runs: usize,
}

impl LocalLayout {
    /// Where this paragraph was painted last frame.
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }

    /// The local byte offset under `position`, or None outside the text.
    ///
    /// Hits use the real shaped rows, not the paragraph's padding box: a point
    /// in the gap below a line, or to the right of a short line, belongs to
    /// blank reader space so the document can clear or extend consistently.
    pub fn index_at(&self, position: Point<Pixels>) -> Option<usize> {
        if self.bounds.size.height <= Pixels::ZERO || !self.bounds.contains(&position) {
            return None;
        }
        let local = position - self.bounds.origin;
        let row = (local.y / self.line_height).floor().max(0.0);
        let mut rows: Vec<f32> = self
            .pieces
            .iter()
            .map(|piece| (piece.origin.y / self.line_height).floor())
            .collect();
        rows.sort_unstable_by(|a, b| a.total_cmp(b));
        rows.dedup();
        if !rows.contains(&row) {
            return None;
        }
        // The row ends after its last glyph: a press in the trailing space of
        // a short line is blank reader space, not that line's end.
        let right = self
            .pieces
            .iter()
            .filter(|piece| (piece.origin.y / self.line_height).floor() == row)
            .map(|piece| piece.origin.x + piece.line.width())
            .fold(Pixels::ZERO, Pixels::max);
        if local.x > right + px(PAD_X) {
            return None;
        }
        Some(self.index(position))
    }

    /// The nearest local byte offset for a pointer beside this paragraph's
    /// text: same row when the pointer is beside it, else the first/last row's
    /// nearest end. Used for whitespace inside a wrapped paragraph so a drag
    /// does not collapse to the whole block.
    pub fn nearest_index(&self, position: Point<Pixels>) -> Option<usize> {
        if self.pieces.is_empty() {
            return None;
        }
        let local = position - self.bounds.origin;
        let row = (local.y / self.line_height).floor().max(0.0);
        let mut rows: Vec<f32> = self
            .pieces
            .iter()
            .map(|piece| (piece.origin.y / self.line_height).floor())
            .collect();
        rows.sort_unstable_by(|a, b| a.total_cmp(b));
        rows.dedup();
        let nearest_row = rows
            .iter()
            .copied()
            .min_by(|a, b| (a - row).abs().total_cmp(&(b - row).abs()))
            .unwrap_or(row);
        let pieces: Vec<&Piece> = self
            .pieces
            .iter()
            .filter(|piece| (piece.origin.y / self.line_height).floor() == nearest_row)
            .collect();
        let first = pieces.first()?;
        let last = pieces.last()?;
        if local.x < first.origin.x {
            return Some(first.range.start);
        }
        if local.x > last.origin.x + last.line.width() {
            return Some(last.range.end);
        }
        Some(
            self.index(point(
                local
                    .x
                    .max(first.origin.x)
                    .min(last.origin.x + last.line.width()),
                local.y,
            )),
        )
    }

    /// Whether `position` is over a painted link run of this paragraph.
    ///
    /// This is the pointer-cursor and hover rule: only the link's own glyph
    /// rectangles count, never the paragraph or its blank trailing space.
    pub fn link_at(&self, position: Point<Pixels>) -> bool {
        if !self.bounds.contains(&position) {
            return false;
        }
        let local = position - self.bounds.origin;
        self.links.iter().any(|rect| rect.bounds.contains(&local))
    }

    /// The painted link rectangles, in window coordinates (tests/geometry).
    #[cfg(test)]
    pub fn link_boxes(&self) -> Vec<Bounds<Pixels>> {
        self.links
            .iter()
            .map(|rect| Bounds::new(self.bounds.origin + rect.bounds.origin, rect.bounds.size))
            .collect()
    }

    /// The glyph byte under `position`; None when it is not over a glyph.
    pub fn glyph_at(&self, position: Point<Pixels>) -> Option<usize> {
        let local = position - self.bounds.origin;
        let row = (local.y / self.line_height).floor().max(0.0);
        for piece in self
            .pieces
            .iter()
            .filter(|piece| (piece.origin.y / self.line_height).floor() == row)
        {
            let x = local.x - piece.origin.x;
            if x >= Pixels::ZERO && x < piece.line.width() {
                return piece
                    .line
                    .index_for_x(x)
                    .map(|index| piece.range.start + index)
                    .or(Some(piece.range.end));
            }
        }
        None
    }

    /// Byte position of a pointer, snapped to the nearest grapheme boundary.
    fn index(&self, position: Point<Pixels>) -> usize {
        let local = position - self.bounds.origin;
        let row = (local.y / self.line_height).floor().max(0.0);
        for piece in self
            .pieces
            .iter()
            .filter(|piece| (piece.origin.y / self.line_height).floor() == row)
        {
            if local.x < piece.origin.x + piece.line.width() {
                return piece.range.start
                    + piece.line.closest_index_for_x(local.x - piece.origin.x);
            }
        }
        self.pieces
            .iter()
            .rev()
            .find(|piece| (piece.origin.y / self.line_height).floor() <= row)
            .map_or(0, |piece| piece.range.end)
    }
}

/// A read-only paragraph drawn inside a document that owns selection.
#[derive(IntoElement)]
pub struct ParagraphView {
    id: ElementId,
    inline: Inline,
    /// Syntax colours for a fenced code block; empty for prose.
    syntax: Vec<(Range<usize>, gpui::HighlightStyle)>,
    /// Draw every run in the code font (a fenced code block).
    mono: bool,
    /// Preformatted text: only hard line breaks end a row, and the widest row
    /// sets the element width so its owner can scroll it horizontally.
    nowrap: bool,
    /// Column alignment inherited from the table cell.
    align: TextAlign,
    /// This paragraph's range in the document text model.
    doc: Range<usize>,
    /// The document's current selection, in document offsets.
    selection: Range<usize>,
    layout: Rc<RefCell<LocalLayout>>,
    /// Ranges that open a navigable link; only these paint a pointer cursor.
    links: Vec<Range<usize>>,
    /// False while a selection gesture owns the pointer.
    link_cursor: bool,
    /// Shown before the inline text, such as a list bullet.
    prefix: Option<SharedString>,
    on_work_reference: Option<OnLink>,
}

impl ParagraphView {
    pub fn new(
        id: impl Into<ElementId>,
        inline: Inline,
        doc: Range<usize>,
        selection: Range<usize>,
        layout: Rc<RefCell<LocalLayout>>,
    ) -> Self {
        Self {
            id: id.into(),
            inline,
            doc,
            selection,
            layout,
            links: Vec::new(),
            link_cursor: true,
            prefix: None,
            on_work_reference: None,
            syntax: Vec::new(),
            mono: false,
            nowrap: false,
            align: TextAlign::Left,
        }
    }

    /// Only `links` may show the pointing hand, and only while `allowed`.
    ///
    /// The document resolves each address first, so a refused scheme is styled
    /// as a link but never claims an interactive cursor. Ranges are sorted and
    /// deduplicated here so the measured layout can sweep them against the
    /// shaped pieces in one pass.
    pub fn link_ranges(mut self, mut links: Vec<Range<usize>>, allowed: bool) -> Self {
        links.sort_unstable_by_key(|range| (range.start, range.end));
        links.dedup();
        self.links = links;
        self.link_cursor = allowed;
        self
    }

    pub fn on_work_reference(mut self, on_link: Option<OnLink>) -> Self {
        self.on_work_reference = on_link;
        self
    }

    /// Align this paragraph's rows inside its box (table columns).
    pub fn align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    /// Draw this paragraph as a fenced code block: code font for every run and
    /// the given syntax colours, without inline-code padding.
    pub fn code(mut self, syntax: Vec<(Range<usize>, gpui::HighlightStyle)>) -> Self {
        self.syntax = syntax;
        self.mono = true;
        self
    }

    /// Lay a fenced block out as preformatted text. Only a hard line break
    /// starts a new row; a long line keeps its literal bytes on one row and the
    /// owner scrolls the wider-than-viewport element horizontally.
    pub fn nowrap(mut self) -> Self {
        self.nowrap = true;
        self
    }

    pub fn prefix(mut self, prefix: impl Into<SharedString>) -> Self {
        self.prefix = Some(prefix.into());
        self
    }
}

impl RenderOnce for ParagraphView {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let prefix = self.prefix;
        let nowrap = self.nowrap;
        let paragraph = Paragraph {
            inline: self.inline,
            doc: self.doc,
            selection: self.selection,
            layout: self.layout,
            links: self.links,
            link_cursor: self.link_cursor,
            syntax: self.syntax,
            mono: self.mono,
            nowrap,
            align: self.align,
            on_work_reference: self.on_work_reference,
        };
        div()
            .id(self.id)
            .debug_selector(|| "reader-inline-paragraph".into())
            .flex()
            .items_start()
            .gap_2()
            // Prose fills the reading column. Preformatted code keeps its own
            // measured width so a wide line overflows into the scroll region
            // instead of being clamped by the column.
            .when(!nowrap, |row| row.w_full())
            .when_some(prefix, |row, prefix| {
                row.child(
                    div()
                        .flex_none()
                        .text_color(theme.colors.fg_muted)
                        .child(prefix),
                )
            })
            .child(if nowrap {
                div().child(paragraph).into_any_element()
            } else {
                div().flex_1().min_w_0().child(paragraph).into_any_element()
            })
            .into_any_element()
    }
}

struct Paragraph {
    inline: Inline,
    doc: Range<usize>,
    selection: Range<usize>,
    layout: Rc<RefCell<LocalLayout>>,
    links: Vec<Range<usize>>,
    link_cursor: bool,
    syntax: Vec<(Range<usize>, gpui::HighlightStyle)>,
    mono: bool,
    nowrap: bool,
    align: TextAlign,
    on_work_reference: Option<OnLink>,
}

impl IntoElement for Paragraph {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

/// The styled runs for one paragraph: prose keeps the inherited style, code
/// pieces take the theme's code font.
fn runs(
    inline: &Inline,
    style: &gpui::TextStyle,
    mono: &SharedString,
    link_color: gpui::Hsla,
    syntax: &[(Range<usize>, gpui::HighlightStyle)],
    mono_all: bool,
) -> Vec<gpui::TextRun> {
    let mut edges = vec![0, inline.text.len()];
    for (range, _) in syntax {
        edges.extend([range.start, range.end]);
    }
    for (range, _) in &inline.styles {
        edges.extend([range.start, range.end]);
    }
    for (range, _) in &inline.links {
        edges.extend([range.start, range.end]);
    }
    edges.sort_unstable();
    edges.dedup();
    // Sweep the style boundaries once. Scanning every style for every run
    // would be quadratic in the number of inline code spans.
    let mut events: Vec<(usize, bool, Style)> = inline
        .styles
        .iter()
        .flat_map(|(range, kind)| [(range.start, true, *kind), (range.end, false, *kind)])
        .collect();
    events.sort_by_key(|(at, enters, _)| (*at, !*enters));
    let mut active: Vec<Style> = Vec::new();
    let mut event = 0;
    // Link ranges are sorted and disjoint in an `Inline`; advance through them
    // with the run cursor instead of rescanning all links per run.
    let mut links = inline.links.clone();
    links.sort_unstable_by_key(|(range, _)| range.start);
    let mut link = 0;
    // Syntax runs are also sorted and disjoint in a fenced block: advance a
    // cursor instead of rescanning all of them for every run.
    let mut syntax = syntax.to_vec();
    syntax.sort_unstable_by_key(|(range, _)| range.start);
    let mut syntax_at = 0;
    let mut runs = Vec::with_capacity(edges.len());
    for edge in edges.windows(2) {
        while event < events.len() && events[event].0 <= edge[0] {
            let (_, enters, kind) = events[event];
            if enters {
                active.push(kind);
            } else if let Some(at) = active.iter().position(|active| *active == kind) {
                active.remove(at);
            }
            event += 1;
        }
        let mut run_style = style.clone();
        for kind in &active {
            if !matches!(kind, Style::Code | Style::Math) {
                run_style = run_style.highlight(highlight(*kind));
            }
        }
        while links
            .get(link)
            .is_some_and(|(range, _)| range.end <= edge[0])
        {
            link += 1;
        }
        // A link range is drawn like the rest of the document's links: the
        // theme's link colour and a thin underline, so navigation is visible.
        if links
            .get(link)
            .is_some_and(|(range, _)| range.start <= edge[0] && edge[1] <= range.end)
        {
            run_style = run_style.highlight(HighlightStyle {
                color: Some(link_color),
                underline: Some(gpui::UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(link_color.opacity(0.4)),
                    wavy: false,
                }),
                ..HighlightStyle::default()
            });
        }
        while syntax
            .get(syntax_at)
            .is_some_and(|(range, _)| range.end <= edge[0])
        {
            syntax_at += 1;
        }
        if let Some((_, highlight)) = syntax
            .get(syntax_at)
            .filter(|(range, _)| range.start <= edge[0] && edge[1] <= range.end)
        {
            run_style = run_style.highlight(*highlight);
        }
        let mut run = run_style.to_run(edge[1] - edge[0]);
        if mono_all
            || active
                .iter()
                .any(|kind| matches!(kind, Style::Code | Style::Math))
        {
            run.font.family = mono.clone();
        }
        runs.push(run);
    }
    let ui = crate::ui::script_runs::ui_family();
    crate::ui::script_runs::split_mono_runs(&inline.text, runs, mono, &ui)
}

/// How far a row of `width` shifts inside a `box_width` box.
fn row_shift(align: TextAlign, box_width: Pixels, row_width: Option<Pixels>) -> Pixels {
    let row = row_width.unwrap_or(Pixels::ZERO);
    let space = (box_width - row).max(Pixels::ZERO);
    match align {
        TextAlign::Left => Pixels::ZERO,
        TextAlign::Right => space,
        TextAlign::Center => space / 2.0,
    }
}

fn highlight(style: Style) -> HighlightStyle {
    match style {
        Style::Strong => HighlightStyle {
            font_weight: Some(gpui::FontWeight::BOLD),
            ..HighlightStyle::default()
        },
        Style::Emphasis => HighlightStyle {
            font_style: Some(gpui::FontStyle::Italic),
            ..HighlightStyle::default()
        },
        Style::Strike => HighlightStyle {
            strikethrough: Some(gpui::StrikethroughStyle {
                thickness: px(1.0),
                color: None,
            }),
            ..HighlightStyle::default()
        },
        _ => HighlightStyle::default(),
    }
}

impl Paragraph {
    // Keyboard and accessibility nodes share the painted link geometry. The
    // document keeps mouse activation so a drag over a link still selects text.
    fn prepaint_work_references(&self, window: &mut Window, cx: &mut App) -> Vec<gpui::AnyElement> {
        let Some(on_link) = &self.on_work_reference else {
            return Vec::new();
        };
        let mut references: Vec<_> = self
            .inline
            .links
            .iter()
            .filter(|(_, url)| url.starts_with(WORK_REFERENCE_SCHEME))
            .collect();
        references.sort_unstable_by_key(|(range, _)| range.start);
        if references.is_empty() {
            return Vec::new();
        }
        let layout = self.layout.borrow();
        let mask = window.content_mask().bounds;
        let focus = cx.theme().colors.focus;
        let mut rects = layout.links.iter().peekable();
        let mut elements = Vec::new();
        for (range, url) in references {
            while rects.peek().is_some_and(|rect| rect.start < range.start) {
                rects.next();
            }
            while rects.peek().is_some_and(|rect| rect.start == range.start) {
                let rect = rects
                    .next()
                    .expect("the reference rectangle was just peeked");
                let bounds = mask.intersect(&Bounds::new(
                    layout.bounds.origin + rect.bounds.origin,
                    rect.bounds.size,
                ));
                if bounds.size.width <= Pixels::ZERO || bounds.size.height <= Pixels::ZERO {
                    continue;
                }
                let label = self.inline.text[range.clone()].to_string();
                let selector = format!("markdown-work-reference-{label}");
                let key_link = on_link.clone();
                let accessible_link = on_link.clone();
                let key_url = url.clone();
                let accessible_url = url.clone();
                let mut element = div()
                    .id(("markdown-work-reference", range.start))
                    .debug_selector(move || selector.clone())
                    .role(gpui::Role::Link)
                    .aria_label(label)
                    .tab_index(0)
                    .w(bounds.size.width)
                    .h(bounds.size.height)
                    .rounded_sm()
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .focus_visible(move |style| style.border_1().border_color(focus))
                    .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
                        if !event.is_held
                            && !event.keystroke.modifiers.modified()
                            && matches!(event.keystroke.key.as_str(), "enter" | "space")
                        {
                            cx.stop_propagation();
                            key_link(&key_url, window, cx);
                        }
                    })
                    .on_a11y_action(gpui::AccessibleAction::Click, move |_, window, cx| {
                        accessible_link(&accessible_url, window, cx);
                    })
                    .into_any_element();
                element.prepaint_as_root(
                    bounds.origin,
                    bounds.size.map(AvailableSpace::Definite),
                    window,
                    cx,
                );
                elements.push(element);
                break;
            }
        }
        elements
    }
}

impl Element for Paragraph {
    type RequestLayoutState = ();
    /// One hitbox per painted link rectangle (per link run, per row).
    ///
    /// The cursor is decided by the platform from the hitbox under the
    /// pointer, not from the mouse position at paint time, so moving quickly
    /// from one paragraph's link straight to another's is still correct
    /// without an intervening repaint.
    type PrepaintState = (Vec<Hitbox>, Vec<gpui::AnyElement>);

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height().max(font_size + px(4.0));
        let theme = cx.theme();
        let mono = theme.mono_family.clone();
        let inline = self.inline.clone();
        let nowrap = self.nowrap;
        let paragraph_links = self.links.clone();
        let link_color = cx.theme().colors.link;
        let shaped_runs = runs(&inline, &style, &mono, link_color, &self.syntax, self.mono);
        let align = self.align;
        let layout = self.layout.clone();
        let code_fonts = shaped_runs
            .iter()
            .filter(|run| run.font.family == mono)
            .map(|run| run.font.family.clone())
            .collect::<Vec<_>>();
        let syntax_runs = self.syntax.len();
        let id = window.request_measured_layout(
            gpui::Style::default(),
            move |known, available, window, _| {
                let width = known
                    .width
                    .or(match available.width {
                        AvailableSpace::Definite(width) => Some(width),
                        _ => None,
                    })
                    .unwrap_or(px(100_000.0))
                    .max(px(1.0));
                // `shape_line` is single-line: hard breaks are kept as row
                // boundaries by the wrapper below, not by the shaper. Replacing
                // each newline with one space keeps byte offsets identical, so
                // rows, selection and links still index the original text.
                let text = inline.text.trim_end_matches('\n').to_string();
                let shaped_text = text.replace('\n', " ");
                let shaped = window.text_system().shape_line(
                    SharedString::from(shaped_text),
                    font_size,
                    &shaped_runs,
                    None,
                );
                // Glyph positions are indexed once; GPUI's `x_for_index`
                // scans from the start for every call.
                let mut positions = vec![shaped.width(); text.len() + 1];
                for run in &shaped.runs {
                    for glyph in &run.glyphs {
                        positions[glyph.index] = glyph.position.x;
                    }
                }
                let mut next = shaped.width();
                for at in (0..text.len()).rev() {
                    if positions[at] == shaped.width() {
                        positions[at] = next;
                    } else {
                        next = positions[at];
                    }
                }
                let mut code_at = vec![false; text.len() + 1];
                for (range, kind) in &inline.styles {
                    if *kind == Style::Code && range.end <= text.len() {
                        for at in range.clone() {
                            code_at[at] = true;
                        }
                    }
                }
                let is_code = |at: usize| code_at.get(at).copied().unwrap_or(false);
                // Style-piece boundaries: wrapping and painting must agree on
                // where the padding insets go.
                let mut edges = vec![0, text.len()];
                for (range, _) in &inline.styles {
                    if range.end <= text.len() {
                        edges.extend([range.start, range.end]);
                    }
                }
                edges.sort_unstable();
                edges.dedup();
                let chars: Vec<_> = text
                    .grapheme_indices(true)
                    .map(|(at, grapheme)| (at, at + grapheme.len(), grapheme))
                    .collect();
                let mut rows = Vec::new();
                let mut start = 0;
                while start < chars.len() {
                    let mut end = start;
                    let mut used = Pixels::ZERO;
                    let mut candidate = None;
                    while end < chars.len() {
                        let (a, b, grapheme) = chars[end];
                        if grapheme == "\n" {
                            end += 1;
                            break;
                        }
                        if nowrap {
                            // Preformatted: only a hard break starts a row.
                            end += 1;
                            continue;
                        }
                        let code = is_code(a);
                        // A code piece that continues from the previous row
                        // still starts with its left inset in construction.
                        let opens_piece = code && (end == start || edges.binary_search(&a).is_ok());
                        let closes_piece = code && edges.binary_search(&b).is_ok();
                        let advance = positions[b] - positions[a];
                        let extra = if opens_piece { px(PAD_X) } else { Pixels::ZERO }
                            + if closes_piece {
                                px(PAD_X)
                            } else {
                                Pixels::ZERO
                            };
                        if used + advance + extra > width && end > start {
                            if let Some(candidate) = candidate {
                                end = candidate;
                            }
                            break;
                        }
                        used += advance + extra;
                        end += 1;
                        if grapheme.chars().all(char::is_whitespace) || !grapheme.is_ascii() {
                            candidate = Some(end);
                        }
                    }
                    end = end.max(start + 1);
                    rows.push(chars[start].0..chars[end - 1].1);
                    start = end;
                }
                let mut pieces = Vec::new();
                let mut cursor = shaped.cursor();
                let mut measured = Pixels::ZERO;
                let mut row_widths = Vec::with_capacity(rows.len());
                for (row, range) in rows.iter().enumerate() {
                    let mut at = range.start;
                    let mut x = Pixels::ZERO;
                    while at < range.end {
                        let code = is_code(at);
                        let next = edges.partition_point(|edge| *edge <= at);
                        let end = edges
                            .get(next)
                            .copied()
                            .filter(|edge| *edge < range.end)
                            .unwrap_or(range.end);
                        let line = cursor.take_until(end);
                        if code {
                            x += px(PAD_X);
                        }
                        let advance = line.width();
                        let closes = code && edges.binary_search(&end).is_ok();
                        pieces.push(Piece {
                            range: at..end,
                            line,
                            origin: point(x, line_height * row),
                            code,
                            closes,
                        });
                        x += advance;
                        if closes {
                            x += px(PAD_X);
                        }
                        at = end;
                    }
                    measured = measured.max(x);
                    row_widths.push(x);
                }
                // Alignment is applied to the real shaped rows, so painting,
                // selection and hit testing all agree. `width` is the box the
                // rows were wrapped into. Rows and pieces are both in body
                // order, so one pass over the pieces applies every shift.
                if align != TextAlign::Left {
                    let mut shift = row_shift(align, width, row_widths.first().copied());
                    let mut row = 0;
                    for piece in &mut pieces {
                        while row + 1 < rows.len() && piece.range.start >= rows[row].end {
                            row += 1;
                            shift = row_shift(align, width, row_widths.get(row).copied());
                        }
                        piece.origin.x += shift;
                    }
                }
                let height = line_height * rows.len().max(1);
                // The pointer cursor is decided from these real glyph
                // rectangles: one per (link run, row) so wrapped links stay
                // links and nothing else does.
                //
                // Both lists are in byte order, so a sweep pairs them instead
                // of intersecting every link with every piece: a paragraph
                // with thousands of links and inline-code pieces would
                // otherwise do hundreds of millions of comparisons inside
                // this measured layout, on the UI thread.
                let mut links = Vec::new();
                let mut piece_at = 0;
                for range in &paragraph_links {
                    // Pieces that end before this link starts can never match
                    // a later link either, so the cursor only moves forward.
                    while piece_at < pieces.len() && pieces[piece_at].range.end <= range.start {
                        piece_at += 1;
                    }
                    for piece in pieces[piece_at..]
                        .iter()
                        .take_while(|piece| piece.range.start < range.end)
                    {
                        let start = piece.range.start.max(range.start);
                        let end = piece.range.end.min(range.end);
                        if start >= end {
                            continue;
                        }
                        let x0 = piece.line.x_for_index(start - piece.range.start);
                        let x1 = piece.line.x_for_index(end - piece.range.start);
                        if x1 <= x0 {
                            continue;
                        }
                        let pad = if piece.code { px(PAD_X) } else { Pixels::ZERO };
                        links.push(LinkRect {
                            start: range.start,
                            bounds: Bounds::new(
                                point(piece.origin.x + x0 - pad, piece.origin.y),
                                size(x1 - x0 + pad * 2.0, line_height),
                            ),
                        });
                    }
                }
                *layout.borrow_mut() = LocalLayout {
                    pieces,
                    bounds: Bounds::default(),
                    links,
                    line_height,
                    code_fonts: code_fonts.clone(),
                    align,
                    font_size,
                    syntax_runs,
                };
                // A preformatted block reports the widest shaped row so the
                // scroll owner's content box (and reach) follows the real
                // glyphs instead of the visible column.
                let measured_width = if nowrap {
                    measured.ceil().max(px(1.0))
                } else {
                    known.width.unwrap_or(measured.ceil().min(width))
                };
                size(measured_width, height)
            },
        );
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.layout.borrow_mut().bounds = bounds;
        self.layout.borrow_mut().align = self.align;
        // Each link run gets its own hitbox, so a wrapped link is clickable
        // and pointed at on every row and nothing beside it is.
        let hitboxes = if self.link_cursor {
            let layout = self.layout.borrow();
            layout
                .links
                .iter()
                .map(|rect| {
                    window.insert_hitbox(
                        Bounds::new(bounds.origin + rect.bounds.origin, rect.bounds.size),
                        HitboxBehavior::Normal,
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        #[cfg(test)]
        {
            let layout = self.layout.borrow();
            let snapshot = Snapshot {
                text: self.inline.text.clone(),
                link_boxes: layout.link_boxes(),
                bounds,
                font_size: layout.font_size,
                line_height: layout.line_height,
                code_fonts: layout.code_fonts.clone(),
                syntax_runs: layout.syntax_runs,
                pieces: layout
                    .pieces
                    .iter()
                    .map(|piece| PieceSnapshot {
                        range: piece.range.clone(),
                        code: piece.code,
                        text_bounds: Bounds::new(
                            bounds.origin + piece.origin,
                            size(piece.line.width(), layout.line_height),
                        ),
                        box_bounds: code_box(bounds.origin + piece.origin, piece, &layout),
                    })
                    .collect(),
            };
            if !cx.has_global::<Snapshots>() {
                cx.set_global(Snapshots::default());
            }
            cx.global_mut::<Snapshots>()
                .0
                .insert(snapshot.text.clone(), snapshot);
        }
        let work_links = self.prepaint_work_references(window, cx);
        (hitboxes, work_links)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        (hitboxes, work_links): &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        // Every link hitbox declares the pointing hand, and the platform picks
        // the style from the hitbox actually under the pointer. Nothing here
        // depends on the mouse position at paint time, so a fast move from one
        // paragraph's link straight to another's is still correct without an
        // intervening repaint.
        //
        // The owner clears `link_cursor` for a selection gesture, and an
        // active drag suppresses it too, so dragging a selection never shows
        // the hand (gpui drops per-element cursor styles during a drag).
        if self.link_cursor && !cx.has_active_drag() {
            for hitbox in hitboxes.iter() {
                window.set_cursor_style(CursorStyle::PointingHand, hitbox);
            }
        }
        for link in work_links {
            link.paint(window, cx);
        }
        let layout = self.layout.borrow();
        // The document's selection, translated into this paragraph's bytes.
        let selected =
            self.selection.start.max(self.doc.start)..self.selection.end.min(self.doc.end);
        let selected = if selected.start < selected.end {
            selected.start - self.doc.start..selected.end - self.doc.start
        } else {
            0..0
        };
        let (box_color, selection) = {
            let theme = cx.theme();
            (theme.colors.sunken, theme.colors.selection)
        };
        let visible = window.content_mask().bounds;
        for piece in &layout.pieces {
            let origin = layout.bounds.origin + piece.origin;
            // Only visible rows are painted; the layout is still complete so
            // selection coordinates and links stay valid.
            if origin.y + layout.line_height < visible.top() || origin.y > visible.bottom() {
                continue;
            }
            if piece.code {
                let bounds = code_box(origin, piece, &layout);
                window.paint_quad(gpui::quad(
                    bounds,
                    px(RADIUS),
                    box_color,
                    gpui::Edges::default(),
                    gpui::transparent_black(),
                    gpui::BorderStyle::default(),
                ));
            }
            let start = selected.start.max(piece.range.start);
            let end = selected.end.min(piece.range.end);
            if start < end {
                let x = piece.line.x_for_index(start - piece.range.start);
                let to = piece.line.x_for_index(end - piece.range.start);
                window.paint_quad(fill(
                    Bounds::new(origin + point(x, px(0.0)), size(to - x, layout.line_height)),
                    selection,
                ));
            }
            let _ = piece
                .line
                .paint(origin, layout.line_height, layout.align, None, window, cx);
        }
    }
}

fn code_box(origin: Point<Pixels>, piece: &Piece, layout: &LocalLayout) -> Bounds<Pixels> {
    Bounds::new(
        origin - point(px(PAD_X), px(-PAD_Y)),
        size(
            piece.line.width()
                + px(PAD_X)
                + if piece.closes {
                    px(PAD_X)
                } else {
                    Pixels::ZERO
                },
            layout.line_height - px(PAD_Y * 2.0),
        ),
    )
}

/// Last real paragraph layouts, so tests inspect actual geometry and fonts
/// instead of estimating widths.
#[cfg(test)]
#[derive(Clone, Debug)]
pub struct PieceSnapshot {
    pub range: Range<usize>,
    pub code: bool,
    pub text_bounds: Bounds<Pixels>,
    pub box_bounds: Bounds<Pixels>,
}

#[cfg(test)]
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub text: String,
    /// Painted link rectangles, in window coordinates.
    pub link_boxes: Vec<Bounds<Pixels>>,
    pub bounds: Bounds<Pixels>,
    pub font_size: Pixels,
    pub line_height: Pixels,
    pub code_fonts: Vec<SharedString>,
    /// Syntax colour runs requested for this paragraph (0 = none invented).
    pub syntax_runs: usize,
    pub pieces: Vec<PieceSnapshot>,
}

#[cfg(test)]
#[derive(Default)]
struct Snapshots(std::collections::HashMap<String, Snapshot>);

#[cfg(test)]
impl gpui::Global for Snapshots {}

#[cfg(test)]
pub fn snapshot(text: &str, cx: &App) -> Option<Snapshot> {
    cx.try_global::<Snapshots>()?.0.get(text).cloned()
}

/// Every laid-out paragraph text, for diagnosing a missing snapshot.
#[cfg(test)]
pub fn snapshot_texts(cx: &App) -> Vec<String> {
    cx.try_global::<Snapshots>()
        .map(|snapshots| snapshots.0.keys().cloned().collect())
        .unwrap_or_default()
}
