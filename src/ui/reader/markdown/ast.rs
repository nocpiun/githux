//! Markdown read into blocks, with inline styles kept as byte ranges.
//!
//! Extracted and rewritten for Githux from Ely's `MarkdownDocument` reader
//! (`ely-documents` @ `30c66fe1`, MIT). The syntax tree is produced by
//! `pulldown-cmark` rather than Ely's mdast so the reader owns the parser too.
//! Only the read-only subset is kept: no editing blocks, tables or history.
//!
//! Raw HTML is normalised by [`super::html`]: comments never reach the model,
//! inline tags become the same styles/links the Markdown syntax produces, and
//! block tags map onto the existing `Block` variants. HTML inside code spans
//! and fenced code is untouched because those arrive as `Code`/`CodeBlock`
//! events, not HTML events.

use std::ops::Range;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use super::super::images;
use super::super::links;
use super::html::{self, Element, Node};
use super::picture::{PictureSource, Source, image_hints};

/// How a stretch of inline text prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Strong,
    Emphasis,
    Strike,
    /// An inline code span: the reader gives it its own font and padding box.
    Code,
    Link,
    Math,
}

/// Inline text with its styled ranges and link addresses, both in bytes of
/// [`Inline::text`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inline {
    pub text: String,
    pub styles: Vec<(Range<usize>, Style)>,
    pub links: Vec<(Range<usize>, String)>,
    /// Pictures that stay inside a table cell, in reading order.
    ///
    /// A cell has no block list, so a picture cannot be moved after the text
    /// the way a paragraph's pictures are. The alternative — keeping only the
    /// alt text — hid real screenshots. Every other `Inline` leaves this empty.
    pub cell_images: Vec<CellImage>,
}

impl Inline {
    /// Plain text of `ranges`, for copy or a heading title.
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.styles.is_empty()
    }

    /// The part of this inline between `range`'s byte offsets, with the styles
    /// and links that overlap it clipped and rebased to the new text.
    ///
    /// A table cell is drawn piece by piece (text runs around its pictures),
    /// and each piece keeps its own byte offsets so selection mapping and link
    /// opening still work through the document model.
    pub fn slice(&self, range: Range<usize>) -> Inline {
        let start = range.start.min(self.text.len());
        let end = range.end.clamp(start, self.text.len());
        let clip = |range: &Range<usize>| -> Option<Range<usize>> {
            let from = range.start.max(start).min(end);
            let to = range.end.min(end).max(from);
            (from < to).then(|| from - start..to - start)
        };
        Inline {
            text: self.text[start..end].to_string(),
            styles: self
                .styles
                .iter()
                .filter_map(|(range, style)| clip(range).map(|range| (range, *style)))
                .collect(),
            links: self
                .links
                .iter()
                .filter_map(|(range, url)| clip(range).map(|range| (range, url.clone())))
                .collect(),
            cell_images: Vec::new(),
        }
    }
}

/// A picture inside a table cell and the alt text it keeps in the cell text.
///
/// The alt text stays part of [`Inline::text`] so a copy still carries the
/// description and the surrounding words keep their order; [`alt_range`] marks
/// the bytes a renderer replaces with the picture itself.
///
/// [`alt_range`]: CellImage::alt_range
#[derive(Clone, Debug, PartialEq)]
pub struct CellImage {
    pub alt: String,
    pub url: PictureSource,
    /// HTML `width`/`height` hints, if the author wrote them.
    pub hints: images::ImageHints,
    /// Bytes of the owning cell's `Inline::text` that hold the alt text.
    pub alt_range: Range<usize>,
    /// The link the picture itself is wrapped in, if the author wrote
    /// `[![alt](img)](href)`.
    ///
    /// Kept on the picture instead of inferred from `Inline::links` ranges:
    /// an empty-alt picture has a zero-length byte range, so it cannot tell an
    /// enclosing link from a neighbouring link that merely touches that offset.
    pub link: Option<String>,
}

/// One piece of a table cell, in reading order.
#[derive(Clone, Debug, PartialEq)]
pub struct CellPart<'a> {
    /// The bytes this piece covers inside the cell's inline text. For a picture
    /// these are its alt text; the renderer draws the picture there instead.
    pub range: Range<usize>,
    /// The cell text of `range`.
    pub text: &'a str,
    /// The picture drawn at this position, if this piece is one.
    pub image: Option<&'a CellImage>,
}

/// Split one cell into the text runs and pictures it draws, in reading order.
///
/// Both the document text model and the renderer walk these pieces, so a cell
/// registers exactly the units that are painted and neither side has to know
/// how the other splits a cell.
///
pub fn cell_parts(cell: &Inline) -> Vec<CellPart<'_>> {
    let len = cell.text.len();
    if cell.cell_images.is_empty() {
        return vec![CellPart {
            range: 0..len,
            text: &cell.text,
            image: None,
        }];
    }
    let mut parts = Vec::with_capacity(cell.cell_images.len() * 2 + 1);
    let mut at = 0;
    for image in &cell.cell_images {
        let start = image.alt_range.start.clamp(at, len);
        let end = image.alt_range.end.clamp(start, len);
        if start > at {
            parts.push(CellPart {
                range: at..start,
                text: &cell.text[at..start],
                image: None,
            });
        }
        parts.push(CellPart {
            range: start..end,
            text: &cell.text[start..end],
            image: Some(image),
        });
        at = end;
    }
    if at < len {
        parts.push(CellPart {
            range: at..len,
            text: &cell.text[at..],
            image: None,
        });
    }
    parts
}

/// Table column alignment.
pub type Align = Alignment;

/// A GitHub alert's kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl AlertKind {
    /// The title GitHub shows.
    pub fn title(self) -> &'static str {
        match self {
            Self::Note => "Note",
            Self::Tip => "Tip",
            Self::Important => "Important",
            Self::Warning => "Warning",
            Self::Caution => "Caution",
        }
    }
}

/// One block of the document.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Paragraph(Inline),
    Heading(u8, Inline),
    Quote {
        kind: Option<AlertKind>,
        body: Vec<Block>,
    },
    Code {
        language: Option<String>,
        text: String,
    },
    List {
        start: Option<u64>,
        /// Each item, and whether it is a checked task.
        items: Vec<(Option<bool>, Vec<Block>)>,
        /// A tight list keeps its items close together; a loose list (blank
        /// lines between items) spaces them like paragraphs, as GitHub does.
        tight: bool,
    },
    Table {
        aligns: Vec<Align>,
        head: Vec<Inline>,
        rows: Vec<Vec<Inline>>,
        /// Drawn as a repeated page-like header for a virtualized chunk. It is
        /// presentation only, so copying does not repeat it.
        repeated_head: bool,
    },
    Rule,
    Math {
        inline: bool,
        tex: String,
    },
    /// A row of pictures that were written together in one paragraph, drawn
    /// side by side.
    ImageRow(Vec<(String, PictureSource, images::ImageHints)>),
    /// A centred container from raw HTML; children keep their own blocks.
    Centered(Vec<Block>),
    /// A picture outside a table cell: it is drawn as its own block after the
    /// paragraph, which shows its alt text as a note until the picture lands.
    Image {
        alt: String,
        url: PictureSource,
        /// HTML `width`/`height` hints, if the author wrote an `<img>` tag
        /// with them. Markdown images leave this empty.
        hints: images::ImageHints,
    },
    /// Raw HTML kept for compatibility with callers that still match on it.
    ///
    /// The parser no longer produces this variant: comments are dropped and
    /// common HTML is converted to the other block types. It stays so the
    /// renderer in `document.rs` (owned by the image task) keeps compiling
    /// until both tasks agree on removing it.
    Html(String),
    Footnote {
        label: String,
        body: Vec<Block>,
    },
    /// A collapsible `<details>` disclosure block from raw HTML.
    Details {
        /// Deterministic per-document index assigned in preorder traversal.
        id: usize,
        /// Inline content of the `<summary>` element (or `"Details"` when absent).
        summary: Inline,
        /// Whether the HTML `open` attribute was present.
        default_open: bool,
        /// Nested blocks revealed when the disclosure is expanded.
        body: Vec<Block>,
    },
}

/// Maximum `<details>` nesting depth preserved as nested disclosures.
/// Deeper `<details>` tags are flattened so pathological input cannot overflow
/// recursive AST/DocText/layout passes.
const MAX_DETAILS_DEPTH: usize = 32;

/// An open `<details>` block whose matching `</details>` has not yet arrived.
struct OpenDetails {
    /// `stack.len()` where this `<details>` was opened, so closing an enclosing
    /// blockquote/list item/footnote automatically closes unclosed disclosures.
    container_depth: usize,
    /// Output index in the owning container where this disclosure's body starts.
    start: usize,
    /// The first `<summary>` child seen for this disclosure, if any.
    summary: Option<Inline>,
    /// Whether the HTML `open` attribute was present.
    default_open: bool,
}

fn default_details_summary() -> Inline {
    Inline {
        text: "Details".to_string(),
        ..Inline::default()
    }
}

/// An HTML `<div>` / `<details>` stack for block-level constructs spanning
/// multiple pulldown-cmark events.
fn close_one_details(stack: &mut [Container], open_details: &mut Vec<OpenDetails>) {
    let Some(frame) = open_details.pop() else {
        return;
    };
    let out = match stack.last_mut() {
        Some(Container::Blocks { out, .. }) => Some(out),
        Some(Container::List { current, .. }) => Some(current),
        _ => None,
    };
    let Some(out) = out else {
        return;
    };
    let start = frame.start.min(out.len());
    let body = out.drain(start..).collect();
    let summary = frame
        .summary
        .filter(|s| !s.is_empty() || !s.cell_images.is_empty())
        .unwrap_or_else(default_details_summary);
    out.push(Block::Details {
        id: 0,
        summary,
        default_open: frame.default_open,
        body,
    });
}

fn close_details_at_depth(
    stack: &mut [Container],
    open_details: &mut Vec<OpenDetails>,
    depth: usize,
) {
    while open_details
        .last()
        .is_some_and(|frame| frame.container_depth >= depth)
    {
        close_one_details(stack, open_details);
    }
}

fn assign_disclosure_ids(blocks: &mut [Block]) {
    fn walk(blocks: &mut [Block], next_id: &mut usize) {
        for block in blocks {
            match block {
                Block::Details { id, body, .. } => {
                    *id = *next_id;
                    *next_id += 1;
                    walk(body, next_id);
                }
                Block::Quote { body, .. }
                | Block::Footnote { body, .. }
                | Block::Centered(body) => walk(body, next_id),
                Block::List { items, .. } => {
                    for (_, item_blocks) in items {
                        walk(item_blocks, next_id);
                    }
                }
                _ => {}
            }
        }
    }
    let mut next_id = 0;
    walk(blocks, &mut next_id);
}

/// A heading with the block it starts.
#[derive(Clone, Debug, PartialEq)]
pub struct Heading {
    pub level: u8,
    pub title: String,
    pub block: usize,
}

/// A parsed document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Document {
    pub blocks: Vec<Block>,
    pub headings: Vec<Heading>,
}

fn level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn alert(kind: Option<pulldown_cmark::BlockQuoteKind>) -> Option<AlertKind> {
    use pulldown_cmark::BlockQuoteKind as K;
    match kind? {
        K::Note => Some(AlertKind::Note),
        K::Tip => Some(AlertKind::Tip),
        K::Important => Some(AlertKind::Important),
        K::Warning => Some(AlertKind::Warning),
        K::Caution => Some(AlertKind::Caution),
    }
}

/// Inline being built, with the styles and links still open around the end.
#[derive(Default)]
struct Building {
    inline: Inline,
    open: Vec<(usize, Open)>,
    /// Pictures met inside this paragraph, shown after it.
    notes: Vec<Block>,
    /// A task list marker waiting for this item's first block.
    task: Option<bool>,
    /// True while this builder belongs to a table cell.
    in_cell: bool,
    /// Inline HTML elements left open between `InlineHtml` events.
    html: Vec<HtmlOpen>,
    /// A comment-only HTML fragment sat between two text runs; the next run
    /// collapses its leading whitespace so the copy reads like the browser.
    html_gap: bool,
    /// An inline element whose whole content is dropped (`script`, `style`,
    /// ...). Its tags and text arrive as separate events, so suppression must
    /// survive the HTML helper returning.
    suppressed: Option<(String, usize)>,
    /// The raw-text element inside a dropped inline span. Its closing-looking
    /// strings arrive as ordinary Markdown text, so never scan those as tags.
    suppressed_raw: Option<String>,
    /// Openings discarded inside suppression still own their eventual ends,
    /// including ends that arrive after the dropped region closes.
    html_visibility: std::collections::HashMap<String, Vec<bool>>,
}

enum Open {
    Style(Style),
    Link(String),
    Image { url: String, start: usize },
}

/// One open inline HTML element and the style or link it contributes.
struct HtmlOpen {
    name: String,
    kind: HtmlKind,
    start: usize,
}

enum HtmlKind {
    Style(Style),
    Link(String),
    Picture(Option<Vec<Source>>),
}

impl Building {
    fn push_text(&mut self, text: &str) {
        self.push_run(text, Some(&[]), false);
    }

    /// Appends text that can never hold a mention: a code span or maths.
    fn push_literal(&mut self, text: &str) {
        self.push_run(text, None, false);
    }

    /// Appends one text run, preserving escaped punctuation and recording
    /// auto-links only in ordinary text.
    fn push_run(&mut self, text: &str, escaped: Option<&[usize]>, repository_context: bool) {
        if self.suppressed.is_some() {
            return;
        }
        let text_start = if std::mem::take(&mut self.html_gap)
            && (self.inline.text.is_empty() || self.inline.text.ends_with(' '))
        {
            text.len() - text.trim_start_matches(' ').len()
        } else {
            0
        };
        let text = &text[text_start..];
        self.revalidate_links_at_end(text);
        let start = self.inline.text.len();
        self.inline.text.push_str(text);
        if let Some(escaped) = escaped {
            self.note_links(start, text, escaped, text_start, repository_context);
        }
    }

    /// Reject an auto-link when the next text run continues its token.
    fn revalidate_links_at_end(&mut self, next: &str) {
        if mention_ends_after(next.chars().next()) && !looks_like_domain(next) {
            return;
        }
        let end = self.inline.text.len();
        if self.inline.links.last().is_some_and(|(range, url)| {
            range.end == end
                && (url.starts_with(links::MENTION_SCHEME)
                    || url.starts_with(links::WORK_REFERENCE_SCHEME))
        }) {
            self.inline.links.pop();
        }
    }

    /// Auto-links use the same ranges as authored links, including for selection
    /// and copying. Links, images and code own their text and skip recognition.
    fn note_links(
        &mut self,
        start: usize,
        text: &str,
        escaped: &[usize],
        text_start: usize,
        repository_context: bool,
    ) {
        if self
            .open
            .iter()
            .any(|(_, open)| matches!(open, Open::Link(_) | Open::Image { .. }))
        {
            return;
        }
        // Text between inline HTML tags arrives as ordinary text events, so an
        // open `<code>`/`<kbd>`/`<samp>` or HTML link also owns this run.
        if self.html.iter().any(|open| {
            matches!(
                open.kind,
                HtmlKind::Link(_) | HtmlKind::Style(Style::Code | Style::Math)
            )
        }) {
            return;
        }
        let mut from = 0;
        while let Some(offset) = text[from..].find(['@', '#']) {
            let at = from + offset;
            from = at + 1;
            if escaped.binary_search(&(text_start + at)).is_ok() {
                continue;
            }
            if text.as_bytes()[at] == b'#' {
                if let Some(range) =
                    work_reference_range(&self.inline.text, start, start + at, repository_context)
                {
                    let local_start = text_start + range.start - start;
                    let first_escape = escaped.partition_point(|&at| at < local_start);
                    if escaped
                        .get(first_escape)
                        .is_some_and(|&at| at < text_start + range.end - start)
                    {
                        continue;
                    }
                    let reference = &self.inline.text[range.clone()];
                    self.inline.links.push((
                        range,
                        format!("{}{reference}", links::WORK_REFERENCE_SCHEME),
                    ));
                }
                continue;
            }
            if !mention_starts_here(&self.inline.text, start + at) {
                continue;
            }
            let rest = &text[from..];
            let len = login_run_len(rest);
            let Some(login) = links::mention_login(&rest[..len]) else {
                continue;
            };
            let after = rest[len..].chars().next();
            if !mention_ends_after(after) || looks_like_domain(&rest[len..]) {
                continue;
            }
            let begin = start + at;
            self.inline
                .links
                .push((begin..begin + 1 + len, links::mention_address(login)));
        }
    }

    /// Convert an inline HTML fragment into text, styles, links and pictures.
    fn push_html(&mut self, fragment: &str) {
        let nodes = html::parse(fragment);
        let text = self.inline.text.len();
        let notes = self.notes.len();
        let opens = self.html.len();
        let pictures = self.inline.cell_images.len();
        // An HTML `<img>` inside a Markdown link still belongs to that link:
        // the Markdown span lives in `open`, not in the HTML opening stack.
        let markdown_link = self.enclosing_markdown_link();
        if let Some((name, mut depth)) = self.suppressed.clone() {
            if !html::is_raw_text(&name) && self.suppressed_raw.is_none() {
                for node in &nodes {
                    match node {
                        Node::Element(element)
                            if !element.closed && !html::is_void(&element.name) =>
                        {
                            self.html_visibility
                                .entry(element.name.clone())
                                .or_default()
                                .push(false);
                        }
                        Node::End(end) if !self.consume_hidden_end(end) => {
                            close_html(&mut self.html, end, &mut self.inline);
                        }
                        _ => {}
                    }
                }
            }
            let closed = html::inline_span(fragment, &name, &mut depth, &mut self.suppressed_raw);
            self.suppressed = (!closed).then_some((name, depth));
            self.html_gap = true;
            return;
        }
        for node in &nodes {
            match node {
                Node::End(end) if self.consume_hidden_end(end) => {}
                Node::Suppressed(name) => self.suppressed = Some((name.clone(), 1)),
                Node::Element(element)
                    if html::is_dropped(&element.name)
                        && !html::is_void(&element.name)
                        && !element.closed =>
                {
                    self.suppressed = Some((element.name.clone(), 1));
                }
                _ => {
                    if let Node::Element(element) = node
                        && !element.closed
                        && !html::is_void(&element.name)
                    {
                        self.html_visibility
                            .entry(element.name.clone())
                            .or_default()
                            .push(true);
                    }
                    append_html_inline(
                        std::slice::from_ref(node),
                        &mut self.inline,
                        &mut self.notes,
                        &mut self.html,
                        self.in_cell,
                    );
                }
            }
        }
        if let Some(link) = markdown_link {
            for image in &mut self.inline.cell_images[pictures..] {
                if image.link.is_none() {
                    image.link = Some(link.clone());
                }
            }
        }
        // A comment or dropped element glues the surrounding text runs.
        self.html_gap =
            self.inline.text.len() == text && self.notes.len() == notes && self.html.len() == opens;
    }

    /// The innermost Markdown link still open around this point, if any.
    fn enclosing_markdown_link(&self) -> Option<String> {
        self.open.iter().rev().find_map(|(_, open)| match open {
            Open::Link(url) => Some(url.clone()),
            _ => None,
        })
    }

    fn consume_hidden_end(&mut self, name: &str) -> bool {
        let Some(visibility) = self.html_visibility.get_mut(name) else {
            return false;
        };
        let hidden = visibility.pop() == Some(false);
        if visibility.is_empty() {
            self.html_visibility.remove(name);
        }
        hidden
    }

    /// Close any HTML element still open at the end of this builder.
    fn close_html(&mut self) {
        close_html_opens(&mut self.html, &mut self.inline);
    }

    fn close(&mut self, end: usize) {
        if let Some((start, open)) = self.open.pop() {
            match open {
                Open::Style(style) => self.inline.styles.push((start.min(end)..end, style)),
                Open::Link(url) => self.inline.links.push((start.min(end)..end, url)),
                Open::Image { url, .. } => {
                    let start = start.min(end);
                    let alt = self.inline.text[start..end].to_string();
                    if self.in_cell {
                        // A cell has no block list to move a picture into, so
                        // it stays where the author put it: the alt bytes mark
                        // the spot the renderer draws the picture, and the text
                        // itself stays for copying and for the surrounding
                        // words' order.
                        // The picture may be wrapped by a Markdown link or by
                        // an HTML `<a>` that is still open.
                        let link = self.enclosing_markdown_link().or_else(|| {
                            self.html.iter().rev().find_map(|open| match &open.kind {
                                HtmlKind::Link(url) => Some(url.clone()),
                                _ => None,
                            })
                        });
                        self.inline.cell_images.push(CellImage {
                            alt,
                            url: url.into(),
                            hints: images::ImageHints::default(),
                            alt_range: start..start.max(end),
                            link,
                        });
                        // Formatting and links that began inside the description
                        // belong to it; dropping them cannot style the picture or
                        // split a following multibyte character.
                        self.inline
                            .styles
                            .retain(|(range, _)| range.end <= start || range.start >= end);
                        self.inline
                            .links
                            .retain(|(range, _)| range.end <= start || range.start >= end);
                        return;
                    }
                    self.notes.push(Block::Image {
                        alt,
                        url: url.into(),
                        hints: images::ImageHints::default(),
                    });
                    self.inline.text.truncate(start);
                    // HTML opened before this image keeps spanning the text
                    // that follows it; only ranges that began inside the
                    // removed alt text are dropped, so no stale byte offset
                    // can split the following UTF-8 characters.
                    self.html.retain(|open| open.start <= start);
                    // The description's formatting belongs to the removed
                    // text. Keeping it would style the following text with
                    // stale ranges, or even cut a multibyte character.
                    self.inline.styles.retain(|(range, _)| range.end <= start);
                    self.inline.links.retain(|(range, _)| range.end <= start);
                }
            }
        }
    }
}

fn work_reference_range(
    text: &str,
    run_start: usize,
    hash: usize,
    repository_context: bool,
) -> Option<std::ops::Range<usize>> {
    let digits_start = hash + 1;
    let digits_len = text[digits_start..]
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count();
    let end = digits_start + digits_len;
    let number = text[digits_start..end].parse::<u64>().ok()?;
    let after = &text[end..];
    if number == 0
        || !mention_ends_after(after.chars().next())
        || looks_like_domain(after)
        || after.starts_with('#')
    {
        return None;
    }
    let prefix = &text[run_start..hash];
    let token_start = hash
        - prefix
            .bytes()
            .rev()
            .take_while(|&byte| byte == b'/' || links::is_repository_name_byte(byte))
            .count();
    let start = if links::repository_reference(&text[token_start..hash]).is_some() {
        token_start
    } else if repository_context {
        hash
    } else {
        return None;
    };
    let previous = text[..start].chars().next_back();
    (mention_starts_here(text, start) && !matches!(previous, Some('#' | ':'))).then_some(start..end)
}

/// Whether the `@` at byte `at` may begin a mention: not inside a word, an
/// email (`user@example.com`) or the tail of another address.
fn mention_starts_here(text: &str, at: usize) -> bool {
    match text[..at].chars().next_back() {
        None => true,
        Some(prev) => {
            !(prev.is_ascii_alphanumeric() || matches!(prev, '_' | '-' | '@' | '/' | '.' | '\\'))
        }
    }
}

/// Bytes of the username run right after `@`.
fn login_run_len(rest: &str) -> usize {
    rest.bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
        .count()
}

/// A mention must end at a boundary. `@user_x`, `@user-x` and `@user/x` are
/// identifiers, scoped packages or team mentions, not user profiles.
fn mention_ends_after(next: Option<char>) -> bool {
    match next {
        None => true,
        Some(next) => {
            !(next.is_ascii_alphanumeric() || matches!(next, '_' | '-' | '@' | '/' | '\\'))
        }
    }
}

/// `@user.com` is a domain fragment, not a mention followed by a sentence
/// period, so it stays plain text.
fn looks_like_domain(rest: &str) -> bool {
    let mut chars = rest.chars();
    chars.next() == Some('.')
        && chars
            .next()
            .is_some_and(|next| next.is_ascii_alphanumeric())
}

/// How many `\` bytes end `text`.
fn trailing_backslashes(text: &str) -> usize {
    text.bytes().rev().take_while(|byte| *byte == b'\\').count()
}

/// Byte offsets in `text` that came from a backslash escape or a character
/// reference rather than a literal source character.
///
/// `None` when the event text cannot be aligned with its source slice; that
/// run is then left out of mention recognition, which keeps an escaped `@`
/// literal instead of guessing.
fn escaped_offsets(source: &str, text: &str) -> Option<Vec<usize>> {
    let mut escaped = Vec::new();
    let mut at = 0;
    let mut out = 0;
    while out < text.len() {
        let out_char = text[out..].chars().next()?;
        let src = source.get(at..)?.chars().next()?;
        if src == '\\' {
            let mut chars = source[at..].chars();
            chars.next();
            let escaped_char = chars.next()?;
            if escaped_char != out_char || !escaped_char.is_ascii_punctuation() {
                return None;
            }
            escaped.push(out);
            at += 1 + escaped_char.len_utf8();
        } else if src == '&' {
            match html::decode_at(source, at) {
                Some((decoded, next)) if decoded == out_char => {
                    escaped.push(out);
                    at = next;
                }
                _ if src == out_char => at += 1,
                _ => return None,
            }
        } else if src == out_char {
            at += src.len_utf8();
        } else {
            return None;
        }
        out += out_char.len_utf8();
    }
    (at == source.len()).then_some(escaped)
}

/// An open container collecting blocks.
enum Container {
    Blocks {
        out: Vec<Block>,
        quote: Option<AlertKind>,
    },
    List {
        start: Option<u64>,
        items: Vec<(Option<bool>, Vec<Block>)>,
        current: Vec<Block>,
        /// The task marker seen in this item; nested lists keep their own
        /// container on the stack, so a child cannot clear the parent's.
        task: Option<bool>,
        /// A paragraph started explicitly inside an item means a loose list;
        /// tight items deliver their text without a paragraph tag.
        loose: bool,
    },
    Table {
        aligns: Vec<Align>,
        head: Vec<Inline>,
        rows: Vec<Vec<Inline>>,
        row: Vec<Inline>,
    },
    /// A table cell holds inline text only.
    Cell(Building),
}

/// Parse `markdown` for reading.
///
/// GitHub's tables, footnotes, strikethrough, task lists, maths and alerts are
/// on; editing extensions are off. HTML is normalized to the existing blocks
/// and inline styles, and pictures retain their URL for the reader pipeline.
#[cfg(test)]
pub fn parse(markdown: &str) -> Document {
    parse_with_repository(markdown, false)
}

pub fn parse_with_repository(markdown: &str, repository_context: bool) -> Document {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_GFM;
    let mut stack = vec![Container::Blocks {
        out: Vec::new(),
        quote: None,
    }];
    // Paragraph or heading text being collected.
    let mut inline: Option<(Option<u8>, Building)> = None;
    // The dropped element whose closing tag has not arrived yet, with how
    // many same-name copies are still open across fragments.
    let mut dropped: Option<(String, usize)> = None;
    let mut dropped_raw: Option<String> = None;
    let mut code: Option<(Option<String>, String)> = None;
    let mut html_buffer = String::new();
    let mut footnotes: Vec<String> = Vec::new();
    // Preserve parser bookkeeping for hidden blocks without publishing their
    // empty containers or labels. The destination vector length marks where
    // any output from that hidden block would have been appended.
    let mut hidden_blocks: Vec<(TagEnd, usize)> = Vec::new();
    // Every Markdown span remembers whether it started in a dropped region.
    // Its end must use that ownership even if suppression has since changed.
    let mut html_centers: Vec<Option<usize>> = Vec::new();
    let mut open_details: Vec<OpenDetails> = Vec::new();
    let mut inline_visibility = Vec::new();

    fn finish_inline(
        inline: &mut Option<(Option<u8>, Building)>,
        stack: &mut [Container],
        dropped: &mut Option<(String, usize)>,
        dropped_raw: &mut Option<String>,
    ) {
        let Some((heading, mut building)) = inline.take() else {
            return;
        };
        // A dropped element opened by inline HTML must keep suppressing after
        // this paragraph ends: the rest of it is ordinary Markdown events.
        if dropped.is_none() {
            *dropped = building.suppressed.clone();
            *dropped_raw = building.suppressed_raw.clone();
        }
        while !building.open.is_empty() {
            let end = building.inline.text.len();
            building.close(end);
        }
        building.close_html();
        let notes = std::mem::take(&mut building.notes);
        let inline = building.inline;
        // A table cell collects inline text only.
        if let Some(Container::Cell(cell)) = stack.last_mut() {
            let at = cell.inline.text.len();
            if at > 0 {
                cell.inline.text.push(' ');
            }
            let shift = cell.inline.text.len();
            cell.inline.text.push_str(&inline.text);
            cell.inline.styles.extend(
                inline
                    .styles
                    .into_iter()
                    .map(|(range, style)| (range.start + shift..range.end + shift, style)),
            );
            cell.inline.links.extend(
                inline
                    .links
                    .into_iter()
                    .map(|(range, url)| (range.start + shift..range.end + shift, url)),
            );
            cell.inline
                .cell_images
                .extend(inline.cell_images.into_iter().map(|mut image| {
                    image.alt_range = image.alt_range.start + shift..image.alt_range.end + shift;
                    image
                }));
            return;
        }
        let out = match stack.last_mut() {
            Some(Container::Blocks { out, .. }) => out,
            Some(Container::List { current, .. }) => current,
            _ => return,
        };
        let images_only = inline.is_empty() && heading.is_none();
        if let Some(level) = heading {
            out.push(Block::Heading(level, inline));
        } else if !inline.is_empty() {
            out.push(Block::Paragraph(inline));
        }
        append_picture_notes(notes, images_only, out);
    }

    for (event, range) in Parser::new_ext(markdown, options).into_offset_iter() {
        let hiding =
            dropped.is_some() || inline.as_ref().is_some_and(|(_, b)| b.suppressed.is_some());
        match &event {
            Event::Start(
                Tag::Emphasis
                | Tag::Strong
                | Tag::Strikethrough
                | Tag::Link { .. }
                | Tag::Image { .. },
            ) => {
                inline_visibility.push(!hiding);
                if hiding {
                    continue;
                }
            }
            Event::End(
                TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Link
                | TagEnd::Image,
            ) => {
                if inline_visibility.pop() == Some(false) {
                    // This span never entered Building::open, so closing it
                    // must not pop a visible outer link or formatting span.
                    continue;
                }
                if hiding {
                    if let Some((_, building)) = inline.as_mut() {
                        let end = building.inline.text.len();
                        building.close(end);
                    }
                    continue;
                }
            }
            _ => {}
        }
        if dropped.is_some()
            && let Event::Start(tag) = &event
            && matches!(
                tag,
                Tag::CodeBlock(_)
                    | Tag::List(_)
                    | Tag::BlockQuote(_)
                    | Tag::Table(_)
                    | Tag::FootnoteDefinition(_)
            )
        {
            hidden_blocks.push((tag.to_end(), output_len(&stack)));
        }
        // Dropped HTML can span several pulldown-cmark blocks: a blank line
        // ends one `HtmlBlock`, and the elements inside it arrive as ordinary
        // Markdown events. Finalizing that block must not end the suppression,
        // so this state lives here rather than only inside an inline builder.
        // Inline HTML is handled by its builder, which owns the same spans
        // between `InlineHtml` events.
        if dropped.is_some()
            && !matches!(
                &event,
                Event::Start(Tag::HtmlBlock) | Event::End(TagEnd::HtmlBlock)
            )
        {
            // Block HTML arrives line by line, so its closing tag must be
            // judged with the whole block: a `</template>` inside a multiline
            // comment is not a real close. Buffer the block and decide at its
            // end. Inline HTML (a closing tag inside a paragraph) is complete
            // by itself.
            match &event {
                Event::Html(text) => {
                    // Accumulate only. Searching the growing prefix on every
                    // line would be quadratic; the block is judged once, at
                    // `End(HtmlBlock)`.
                    html_buffer.push_str(text);
                    continue;
                }
                Event::InlineHtml(text) => {
                    let (name, depth) = dropped.clone().expect("checked above");
                    let span = html::scan_dropped_span(text, &name, depth, &mut dropped_raw);
                    if let Some(start) = span.tail_start {
                        if span.depth == 0 {
                            dropped = None;
                        } else {
                            dropped = Some((name, span.depth));
                        }
                        let tail = &text[start..];
                        apply_block_suffix(
                            &mut stack,
                            &mut open_details,
                            &mut dropped,
                            &mut dropped_raw,
                            tail,
                        );
                    } else {
                        dropped = Some((name, span.depth));
                    }
                    continue;
                }
                // Keep every block container balanced, including tables and
                // footnotes. Inline output remains suppressed, but their end
                // events must never pop a container that was never opened.
                Event::Start(
                    Tag::Emphasis
                    | Tag::Strong
                    | Tag::Strikethrough
                    | Tag::Link { .. }
                    | Tag::Image { .. },
                )
                | Event::End(
                    TagEnd::Emphasis
                    | TagEnd::Strong
                    | TagEnd::Strikethrough
                    | TagEnd::Link
                    | TagEnd::Image,
                ) => continue,
                Event::Start(_) | Event::End(_) => {}
                _ => continue,
            }
        }
        // Inside a table cell an image note has nowhere to go, so the alt
        // text must stay in place instead of being moved after the cell.
        let in_cell = matches!(stack.last(), Some(Container::Cell(_)));
        let suppressed = inline
            .as_ref()
            .is_some_and(|(_, building)| building.suppressed.is_some())
            || matches!(stack.last(), Some(Container::Cell(cell)) if cell.suppressed.is_some());
        // Dropped HTML spans contain Markdown events too. Ignore their entire
        // inline output, including image notes, rather than only their text.
        // HTML events still reach the builder to recognize the closing tag;
        // block boundaries still finalize their owning containers.
        if suppressed
            && matches!(
                &event,
                Event::Text(_)
                    | Event::Code(_)
                    | Event::InlineMath(_)
                    | Event::DisplayMath(_)
                    | Event::SoftBreak
                    | Event::HardBreak
                    | Event::FootnoteReference(_)
                    | Event::TaskListMarker(_)
                    | Event::Start(
                        Tag::Emphasis
                            | Tag::Strong
                            | Tag::Strikethrough
                            | Tag::Link { .. }
                            | Tag::Image { .. }
                    )
                    | Event::End(
                        TagEnd::Emphasis
                            | TagEnd::Strong
                            | TagEnd::Strikethrough
                            | TagEnd::Link
                            | TagEnd::Image
                    )
            )
        {
            continue;
        }
        let closing_event = match &event {
            Event::End(end) => Some(*end),
            _ => None,
        };
        match event {
            Event::Start(Tag::Paragraph) => {
                if let Some(Container::List { loose, .. }) = stack.last_mut() {
                    *loose = true;
                }
                inline = Some((None, Building::default()))
            }
            Event::End(TagEnd::Paragraph) => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw)
            }
            Event::Start(Tag::Heading { level: l, .. }) => {
                inline = Some((Some(level(l)), Building::default()))
            }
            Event::End(TagEnd::Heading(_)) => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw)
            }
            Event::Start(Tag::Emphasis) => open(&mut inline, Open::Style(Style::Emphasis), in_cell),
            Event::Start(Tag::Strong) => open(&mut inline, Open::Style(Style::Strong), in_cell),
            Event::Start(Tag::Strikethrough) => {
                open(&mut inline, Open::Style(Style::Strike), in_cell)
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                open(&mut inline, Open::Link(dest_url.to_string()), in_cell)
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                let start = inline.as_ref().map_or(0, |(_, b)| b.inline.text.len());
                open(
                    &mut inline,
                    Open::Image {
                        url: dest_url.to_string(),
                        start,
                    },
                    in_cell,
                );
            }
            Event::End(TagEnd::Emphasis)
            | Event::End(TagEnd::Strong)
            | Event::End(TagEnd::Strikethrough)
            | Event::End(TagEnd::Link)
            | Event::End(TagEnd::Image) => close(&mut inline),
            Event::Text(text) => {
                // A backslash escape is consumed by the parser, so the run
                // starts right after it; the text itself still begins with the
                // escaped character.
                let escaped =
                    escaped_offsets(&markdown[range.clone()], &text).map(|mut offsets| {
                        if trailing_backslashes(&markdown[..range.start]) % 2 == 1 {
                            offsets.insert(0, 0);
                        }
                        offsets
                    });
                match (&mut code, &mut inline) {
                    (Some((_, raw)), _) => raw.push_str(&text),
                    (None, Some((_, building))) => {
                        building.push_run(&text, escaped.as_deref(), repository_context)
                    }
                    (None, None) => {
                        // Tight list items and table cells hold text with no
                        // paragraph of their own.
                        if let Some(Container::Cell(cell)) = stack.last_mut() {
                            cell.push_run(&text, escaped.as_deref(), repository_context);
                        } else {
                            inline = Some((None, Building::default()));
                            if let Some((_, building)) = inline.as_mut() {
                                building.push_run(&text, escaped.as_deref(), repository_context);
                            }
                        }
                    }
                }
            }
            Event::Code(text) if inline.is_none() => {
                if let Some(Container::Cell(cell)) = stack.last_mut() {
                    let start = cell.inline.text.len();
                    cell.inline.text.push_str(&text);
                    let end = cell.inline.text.len();
                    cell.inline.styles.push((start..end, Style::Code));
                } else {
                    with_inline(&mut inline, |building| {
                        let start = building.inline.text.len();
                        building.push_literal(&text);
                        let end = building.inline.text.len();
                        building.inline.styles.push((start..end, Style::Code));
                    });
                }
            }
            Event::Code(text) => with_inline(&mut inline, |building| {
                let start = building.inline.text.len();
                building.push_literal(&text);
                let end = building.inline.text.len();
                building.inline.styles.push((start..end, Style::Code));
            }),
            Event::InlineMath(tex) => {
                with_inline(&mut inline, |building| {
                    let start = building.inline.text.len();
                    building.push_literal(&tex);
                    let end = building.inline.text.len();
                    building.inline.styles.push((start..end, Style::Math));
                });
            }
            Event::DisplayMath(tex) => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
                push_block(
                    &mut stack,
                    Block::Math {
                        inline: false,
                        tex: tex.to_string(),
                    },
                );
            }
            Event::SoftBreak => with_inline(&mut inline, |building| building.push_text(" ")),
            Event::HardBreak => with_inline(&mut inline, |building| building.push_text("\n")),
            Event::FootnoteReference(label) => with_inline(&mut inline, |building| {
                building.push_text(&format!("[{label}]"));
            }),
            Event::Rule => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
                push_block(&mut stack, Block::Rule);
            }
            Event::TaskListMarker(done) => {
                if let Some(Container::List { task, .. }) = stack.last_mut() {
                    *task = Some(done);
                }
            }
            Event::Start(Tag::BlockQuote(kind)) => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
                stack.push(Container::Blocks {
                    out: Vec::new(),
                    quote: alert(kind),
                });
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
                let depth = stack.len();
                close_details_at_depth(&mut stack, &mut open_details, depth);
                let Some(Container::Blocks { out, quote }) = stack.pop() else {
                    continue;
                };
                push_block(
                    &mut stack,
                    Block::Quote {
                        kind: quote,
                        body: out,
                    },
                );
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
                let language = match kind {
                    CodeBlockKind::Fenced(info) => {
                        let name = info.trim();
                        (!name.is_empty()).then(|| name.to_string())
                    }
                    CodeBlockKind::Indented => None,
                };
                code = Some((language, String::new()));
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((language, mut text)) = code.take() {
                    while text.ends_with('\n') {
                        text.pop();
                    }
                    push_block(&mut stack, Block::Code { language, text });
                }
            }
            Event::Start(Tag::List(start)) => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
                stack.push(Container::List {
                    start,
                    items: Vec::new(),
                    current: Vec::new(),
                    task: None,
                    loose: false,
                });
            }
            Event::Start(Tag::Item) => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
            }
            Event::End(TagEnd::Item) => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
                let depth = stack.len();
                close_details_at_depth(&mut stack, &mut open_details, depth);
                if let Some(Container::List {
                    items,
                    current,
                    task,
                    ..
                }) = stack.last_mut()
                {
                    items.push((task.take(), std::mem::take(current)));
                }
            }
            Event::End(TagEnd::List(_)) => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
                let depth = stack.len();
                close_details_at_depth(&mut stack, &mut open_details, depth);
                if let Some(Container::List {
                    start,
                    items,
                    loose,
                    ..
                }) = stack.pop()
                {
                    push_block(
                        &mut stack,
                        Block::List {
                            start,
                            items,
                            tight: !loose,
                        },
                    );
                }
            }
            Event::Start(Tag::Table(aligns)) => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
                stack.push(Container::Table {
                    aligns,
                    head: Vec::new(),
                    rows: Vec::new(),
                    row: Vec::new(),
                });
            }
            Event::Start(Tag::TableCell) => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
                stack.push(Container::Cell(Building {
                    in_cell: true,
                    ..Building::default()
                }));
                // Keep every inline event in one builder from the first cell
                // byte onward. Starting one only when Markdown emphasis opens
                // splits the HTML stack and loses closing-tag positions.
                inline = Some((
                    None,
                    Building {
                        in_cell: true,
                        ..Building::default()
                    },
                ));
            }
            Event::End(TagEnd::TableCell) => {
                // Collect the single builder used by this cell.
                if let Some(Container::Cell(cell)) = stack.last_mut()
                    && let Some((_, pending)) = inline.take()
                {
                    if dropped.is_none() {
                        dropped = pending.suppressed.clone();
                        dropped_raw = pending.suppressed_raw.clone();
                    }
                    merge_cell_builder(cell, pending);
                }
                let Some(Container::Cell(mut building)) = stack.pop() else {
                    continue;
                };
                building.close_html();
                while !building.open.is_empty() {
                    let end = building.inline.text.len();
                    building.close(end);
                }
                // A cell has no block list to attach image notes to; a picture
                // met inside one is recorded as a cell picture instead. Keep
                // any lingering note's description rather than dropping text.
                for note in std::mem::take(&mut building.notes) {
                    if let Block::Image { alt, .. } = note
                        && !alt.is_empty()
                    {
                        building.inline.text.push_str(&alt);
                    }
                }
                normalize_cell_images(&mut building.inline);
                if let Some(Container::Table { row, .. }) = stack.last_mut() {
                    row.push(building.inline);
                }
            }
            Event::End(TagEnd::TableHead) => {
                if let Some(Container::Table { head, row, .. }) = stack.last_mut() {
                    *head = std::mem::take(row);
                }
            }
            Event::End(TagEnd::TableRow) => {
                if let Some(Container::Table { rows, row, .. }) = stack.last_mut() {
                    rows.push(std::mem::take(row));
                }
            }
            Event::End(TagEnd::Table) => {
                if let Some(Container::Table {
                    aligns, head, rows, ..
                }) = stack.pop()
                {
                    push_block(
                        &mut stack,
                        Block::Table {
                            aligns,
                            head,
                            rows,
                            repeated_head: false,
                        },
                    );
                }
            }
            Event::Start(Tag::FootnoteDefinition(label)) => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
                stack.push(Container::Blocks {
                    out: Vec::new(),
                    quote: None,
                });
                footnotes.push(label.to_string());
            }
            Event::End(TagEnd::FootnoteDefinition) => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
                if let Some(Container::Cell(_)) = stack.last() {
                    stack.pop();
                }
                let depth = stack.len();
                close_details_at_depth(&mut stack, &mut open_details, depth);
                if let Some(Container::Blocks { out, .. }) = stack.pop() {
                    push_block(
                        &mut stack,
                        Block::Footnote {
                            label: footnotes.pop().unwrap_or_default(),
                            body: out,
                        },
                    );
                }
            }
            Event::Start(Tag::HtmlBlock) => {
                finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
                html_buffer.clear();
            }
            // Block HTML is buffered until its closing event. Inline HTML
            // belongs to the surrounding paragraph, tight list item or cell,
            // so it must reach a builder even when none exists yet: those
            // contexts never emit `End(HtmlBlock)`.
            Event::Html(text) => match &mut inline {
                Some((_, building)) => building.push_html(&text),
                None => html_buffer.push_str(&text),
            },
            Event::InlineHtml(text) => {
                if text.trim().eq_ignore_ascii_case("</details>")
                    && !in_cell
                    && open_details
                        .last()
                        .is_some_and(|frame| frame.container_depth == stack.len())
                {
                    finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
                    close_one_details(&mut stack, &mut open_details);
                    continue;
                }
                match &mut inline {
                    Some((_, building)) => building.push_html(&text),
                    None => {
                        if let Some(Container::Cell(cell)) = stack.last_mut() {
                            cell.push_html(&text);
                        } else {
                            with_inline(&mut inline, |building| building.push_html(&text));
                        }
                    }
                }
            }
            Event::End(TagEnd::HtmlBlock) => {
                // Judge the whole block, not its individual line events: a
                // multiline comment or attribute can contain a tag that looks
                // like a dropped opening but is still markup context.
                let text = std::mem::take(&mut html_buffer);
                let elements = html::parse(&text);
                for node in &elements {
                    if let Node::Element(e) = node
                        && e.name == "div"
                        && !e.closed
                    {
                        let start = (html_centers.len() < 256
                            && e.attr("align")
                                .is_some_and(|v| v.eq_ignore_ascii_case("center")))
                        .then(|| output_len(&stack));
                        // Extra openings still own their closes, but do not
                        // create an unbounded recursive presentation tree.
                        html_centers.push(start);
                    }
                }
                if text.trim().eq_ignore_ascii_case("</div>")
                    && let Some(Some(start)) = html_centers.pop()
                {
                    let out = match stack.last_mut() {
                        Some(Container::Blocks { out, .. }) => Some(out),
                        Some(Container::List { current, .. }) => Some(current),
                        _ => None,
                    };
                    if let Some(out) = out
                        && start < out.len()
                    {
                        let body = out.drain(start..).collect();
                        out.push(Block::Centered(body));
                    }
                    continue;
                }
                if let Some((name, depth)) = dropped.clone() {
                    let span = html::scan_dropped_span(&text, &name, depth, &mut dropped_raw);
                    if let Some(start) = span.tail_start {
                        if span.depth == 0 {
                            dropped = None;
                        } else {
                            dropped = Some((name, span.depth));
                        }
                        let tail = text[start..].to_string();
                        apply_block_suffix(
                            &mut stack,
                            &mut open_details,
                            &mut dropped,
                            &mut dropped_raw,
                            &tail,
                        );
                    } else {
                        // Still inside the dropped span; the block is content.
                        dropped = Some((name, span.depth));
                    }
                } else if let Some((open, depth)) = unclosed_dropped(&text) {
                    let (span, raw) = html::outstanding_span_context(&text, &open);
                    let head_end = span.head_end;
                    dropped_raw = raw;
                    apply_html_fragment(&text[..head_end], &mut stack, &mut open_details);
                    dropped = Some((open, depth));
                } else if !text.trim().is_empty() {
                    apply_html_fragment(&text, &mut stack, &mut open_details);
                }
            }
            Event::End(_) => {}
            Event::Start(_) => {}
        }
        if let Some(end) = closing_event
            && hidden_blocks.last().is_some_and(|(tag, _)| *tag == end)
        {
            let (_, len) = hidden_blocks.pop().expect("matched hidden block");
            // If suppression ended inside this block, retain newly visible
            // content; otherwise discard its purely hidden empty shell.
            if dropped.is_some() {
                truncate_output(&mut stack, len);
            }
        }
    }
    finish_inline(&mut inline, &mut stack, &mut dropped, &mut dropped_raw);
    close_details_at_depth(&mut stack, &mut open_details, 1);
    let mut blocks = match stack.pop() {
        Some(Container::Blocks { out, .. }) => out,
        _ => Vec::new(),
    };
    assign_disclosure_ids(&mut blocks);
    let headings = headings(&blocks);
    Document { blocks, headings }
}

pub fn headings(blocks: &[Block]) -> Vec<Heading> {
    fn collect(block: &Block, index: usize, out: &mut Vec<Heading>) {
        match block {
            Block::Heading(level, inline) => out.push(Heading {
                level: *level,
                title: inline.text.clone(),
                block: index,
            }),
            Block::Centered(body) => {
                for child in body {
                    collect(child, index, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        collect(block, index, &mut out);
    }
    out
}

fn open(inline: &mut Option<(Option<u8>, Building)>, what: Open, in_cell: bool) {
    with_inline(inline, |building| {
        building.in_cell |= in_cell;
        let start = building.inline.text.len();
        building.open.push((start, what));
    });
}

fn close(inline: &mut Option<(Option<u8>, Building)>) {
    with_inline(inline, |building| {
        let end = building.inline.text.len();
        building.close(end);
    });
}

fn with_inline(inline: &mut Option<(Option<u8>, Building)>, edit: impl FnOnce(&mut Building)) {
    if inline.is_none() {
        *inline = Some((None, Building::default()));
    }
    if let Some((_, building)) = inline.as_mut() {
        edit(building);
    }
}

/// Merge a cell's pending builder into the cell while re-basing its open
/// Markdown and HTML stacks, so mixed content like `<a href="…">read *this*</a>`
/// keeps its HTML link after the emphasis builder merges back.
fn merge_cell_builder(cell: &mut Building, mut pending: Building) {
    let at = cell.inline.text.len();
    for (start, _open) in &mut pending.open {
        *start += at;
    }
    for open in &mut pending.html {
        open.start += at;
    }
    cell.open.append(&mut pending.open);
    cell.html.append(&mut pending.html);
    cell.inline.text.push_str(&pending.inline.text);
    cell.inline.styles.extend(
        pending
            .inline
            .styles
            .into_iter()
            .map(|(range, style)| (range.start + at..range.end + at, style)),
    );
    cell.inline.links.extend(
        pending
            .inline
            .links
            .into_iter()
            .map(|(range, url)| (range.start + at..range.end + at, url)),
    );
    cell.inline
        .cell_images
        .extend(pending.inline.cell_images.into_iter().map(|mut image| {
            image.alt_range = image.alt_range.start + at..image.alt_range.end + at;
            image
        }));
    // A cell keeps its pictures inline; anything else still has notes to attach.
    if !cell.in_cell {
        cell.notes.append(&mut pending.notes);
    }
}

fn output_len(stack: &[Container]) -> usize {
    match stack.last() {
        Some(Container::Blocks { out, .. }) => out.len(),
        Some(Container::List { current, .. }) => current.len(),
        _ => 0,
    }
}

fn truncate_output(stack: &mut [Container], len: usize) {
    match stack.last_mut() {
        Some(Container::Blocks { out, .. }) => out.truncate(len),
        Some(Container::List { current, .. }) => current.truncate(len),
        _ => {}
    }
}

fn push_block(stack: &mut [Container], block: Block) {
    match stack.last_mut() {
        Some(Container::Blocks { out, .. }) => out.push(block),
        Some(Container::List { current, .. }) => current.push(block),
        _ => {}
    }
}

/// The dropped element a fragment opens without closing, if any, with the
/// number of same-name copies it leaves open.
///
/// A block-HTML fragment can end at a blank line while the element is still
/// open; its content continues as ordinary Markdown, so the caller keeps
/// suppressing until the matching end tag arrives in a later fragment.
fn unclosed_dropped(fragment: &str) -> Option<(String, usize)> {
    let nodes = html::parse(fragment);
    unclosed_node(&nodes, fragment)
}

fn unclosed_node(nodes: &[Node], fragment: &str) -> Option<(String, usize)> {
    for node in nodes.iter().rev() {
        match node {
            Node::Suppressed(name) => {
                return Some((name.clone(), html::outstanding_span(fragment, name).depth));
            }
            Node::Element(element)
                if html::is_dropped(&element.name)
                    && !html::is_void(&element.name)
                    && !element.closed =>
            {
                return Some((
                    element.name.clone(),
                    html::outstanding_span(fragment, &element.name).depth,
                ));
            }
            Node::Element(element) => {
                if let Some(open) = unclosed_node(&element.children, fragment) {
                    return Some(open);
                }
            }
            _ => {}
        }
    }
    None
}

/// Convert the readable text after a dropped close, then resume suppression if
/// that suffix itself opens another dropped element.
fn apply_block_suffix(
    stack: &mut [Container],
    open_details: &mut Vec<OpenDetails>,
    dropped: &mut Option<(String, usize)>,
    dropped_raw: &mut Option<String>,
    tail: &str,
) {
    if let Some((open, depth)) = unclosed_dropped(tail) {
        let (span, raw) = html::outstanding_span_context(tail, &open);
        let head_end = span.head_end;
        *dropped_raw = raw;
        apply_html_fragment(&tail[..head_end], stack, open_details);
        *dropped = Some((open, depth));
    } else if !tail.trim().is_empty() {
        apply_html_fragment(tail, stack, open_details);
    }
}

/// Parse one visible HTML block fragment and apply it to `stack`, preserving
/// open `<details>` disclosures across blank lines and Markdown blocks.
fn apply_html_fragment(
    fragment: &str,
    stack: &mut [Container],
    open_details: &mut Vec<OpenDetails>,
) {
    let nodes = html::parse(fragment);
    process_html_nodes(&nodes, stack, open_details);
}

fn process_html_nodes(
    nodes: &[Node],
    stack: &mut [Container],
    open_details: &mut Vec<OpenDetails>,
) {
    let mut run = Inline::default();
    let mut notes = Vec::new();
    let mut opens = Vec::new();
    let flush = |run: &mut Inline,
                 notes: &mut Vec<Block>,
                 opens: &mut Vec<HtmlOpen>,
                 stack: &mut [Container]| {
        let mut flushed = Vec::new();
        flush_html_run(run, notes, opens, &mut flushed);
        for block in flushed {
            push_block(stack, block);
        }
    };
    for node in nodes {
        match node {
            Node::Text(text) => push_html_text(&mut run, text),
            Node::End(name) if name == "details" => {
                flush(&mut run, &mut notes, &mut opens, stack);
                if open_details
                    .last()
                    .is_some_and(|frame| frame.container_depth == stack.len())
                {
                    close_one_details(stack, open_details);
                }
            }
            Node::End(_) | Node::Suppressed(_) => {}
            Node::Element(element) if element.name == "details" => {
                flush(&mut run, &mut notes, &mut opens, stack);
                if element.closed {
                    let mut out = Vec::new();
                    details_from_element(element, open_details.len(), &mut out);
                    for block in out {
                        push_block(stack, block);
                    }
                } else if open_details.len() < MAX_DETAILS_DEPTH {
                    open_details.push(OpenDetails {
                        container_depth: stack.len(),
                        start: output_len(stack),
                        summary: None,
                        default_open: element.attr("open").is_some(),
                    });
                    process_html_nodes(&element.children, stack, open_details);
                } else {
                    process_html_nodes(&element.children, stack, open_details);
                }
            }
            Node::Element(element) if element.name == "summary" => {
                flush(&mut run, &mut notes, &mut opens, stack);
                if let Some(frame) = open_details
                    .last_mut()
                    .filter(|frame| frame.container_depth == stack.len() && frame.summary.is_none())
                {
                    let (mut inline, _) = inline_of_nodes(&element.children, true);
                    normalize_cell_images(&mut inline);
                    frame.summary = Some(inline);
                } else {
                    let (inline, img_notes) = inline_of_nodes(&element.children, false);
                    if !inline.is_empty() {
                        push_block(stack, Block::Paragraph(inline));
                    }
                    for note in img_notes {
                        push_block(stack, note);
                    }
                }
            }
            Node::Element(element) if html::is_block(&element.name) => {
                flush(&mut run, &mut notes, &mut opens, stack);
                if !element.closed
                    && !html::is_dropped(&element.name)
                    && matches!(
                        element.name.as_str(),
                        "div"
                            | "section"
                            | "article"
                            | "main"
                            | "aside"
                            | "header"
                            | "footer"
                            | "center"
                            | "figure"
                            | "figcaption"
                            | "body"
                            | "html"
                    )
                {
                    process_html_nodes(&element.children, stack, open_details);
                } else {
                    let mut out = Vec::new();
                    block_from_element(element, &mut out);
                    for block in out {
                        push_block(stack, block);
                    }
                }
            }
            Node::Element(element) => {
                append_html_element(element, &mut run, &mut notes, &mut opens, false);
            }
        }
    }
    flush(&mut run, &mut notes, &mut opens, stack);
}

fn details_from_element(element: &Element, depth: usize, out: &mut Vec<Block>) {
    if depth >= MAX_DETAILS_DEPTH {
        blocks_from_nodes(&element.children, out);
        return;
    }
    let default_open = element.attr("open").is_some();
    let mut summary: Option<Inline> = None;
    let mut body = Vec::new();
    let mut run = Inline::default();
    let mut notes = Vec::new();
    let mut opens = Vec::new();
    for child in &element.children {
        match child {
            Node::Text(text) => push_html_text(&mut run, text),
            Node::End(_) | Node::Suppressed(_) => {}
            Node::Element(el) if el.name == "summary" && summary.is_none() => {
                flush_html_run(&mut run, &mut notes, &mut opens, &mut body);
                let (mut inline, _) = inline_of_nodes(&el.children, true);
                normalize_cell_images(&mut inline);
                summary = Some(inline);
            }
            Node::Element(el) if el.name == "details" => {
                flush_html_run(&mut run, &mut notes, &mut opens, &mut body);
                details_from_element(el, depth + 1, &mut body);
            }
            Node::Element(el) if html::is_block(&el.name) => {
                flush_html_run(&mut run, &mut notes, &mut opens, &mut body);
                block_from_element(el, &mut body);
            }
            Node::Element(el) => {
                append_html_element(el, &mut run, &mut notes, &mut opens, false);
            }
        }
    }
    flush_html_run(&mut run, &mut notes, &mut opens, &mut body);
    let summary = summary
        .filter(|s| !s.is_empty() || !s.cell_images.is_empty())
        .unwrap_or_else(default_details_summary);
    out.push(Block::Details {
        id: 0,
        summary,
        default_open,
        body,
    });
}

/// Walk `nodes` as block content, turning inline runs into paragraphs.
fn blocks_from_nodes(nodes: &[Node], out: &mut Vec<Block>) {
    let mut run = Inline::default();
    let mut notes = Vec::new();
    let mut opens = Vec::new();
    for node in nodes {
        match node {
            Node::Text(text) => push_html_text(&mut run, text),
            Node::End(_) | Node::Suppressed(_) => {}
            Node::Element(element) if html::is_block(&element.name) => {
                flush_html_run(&mut run, &mut notes, &mut opens, out);
                block_from_element(element, out);
            }
            Node::Element(element) => {
                append_html_element(element, &mut run, &mut notes, &mut opens, false);
            }
        }
    }
    flush_html_run(&mut run, &mut notes, &mut opens, out);
}

fn append_picture_notes(notes: Vec<Block>, images_only: bool, out: &mut Vec<Block>) {
    if notes.len() > 1 && images_only && notes.iter().all(|b| matches!(b, Block::Image { .. })) {
        let mut pictures = notes
            .into_iter()
            .filter_map(|b| match b {
                Block::Image { alt, url, hints } => Some((alt, url, hints)),
                _ => None,
            })
            .peekable();
        while pictures.peek().is_some() {
            // An exceptionally long badge paragraph must remain virtualizable.
            out.push(Block::ImageRow(pictures.by_ref().take(64).collect()));
        }
    } else {
        out.extend(notes);
    }
}

fn flush_html_run(
    run: &mut Inline,
    notes: &mut Vec<Block>,
    opens: &mut Vec<HtmlOpen>,
    out: &mut Vec<Block>,
) {
    close_html_opens(opens, run);
    trim_inline_end(run);
    let images_only = run.is_empty();
    if !images_only {
        out.push(Block::Paragraph(std::mem::take(run)));
    }
    append_picture_notes(std::mem::take(notes), images_only, out);
}

/// Build the inline content of a heading or table cell.
///
/// `in_cell` keeps a picture's alternative text where the picture was; a
/// heading returns the pictures as notes for the caller to place after it.
fn inline_of_nodes(nodes: &[Node], in_cell: bool) -> (Inline, Vec<Block>) {
    let mut inline = Inline::default();
    let mut notes = Vec::new();
    let mut opens = Vec::new();
    append_html_inline(nodes, &mut inline, &mut notes, &mut opens, in_cell);
    close_html_opens(&mut opens, &mut inline);
    trim_inline_end(&mut inline);
    (inline, notes)
}

fn block_from_element(element: &Element, out: &mut Vec<Block>) {
    let name = element.name.as_str();
    if html::is_dropped(name) {
        return;
    }
    let start = out.len();
    match name {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = name.as_bytes()[1] - b'0';
            let (inline, notes) = inline_of_nodes(&element.children, false);
            if !inline.is_empty() {
                out.push(Block::Heading(level, inline));
            }
            out.extend(notes);
        }
        "hr" => out.push(Block::Rule),
        "img" => push_html_image(element, out),
        "br" => {}
        "pre" => push_html_code(element, out),
        "blockquote" => {
            let mut body = Vec::new();
            blocks_from_nodes(&element.children, &mut body);
            out.push(Block::Quote { kind: None, body });
        }
        "ul" | "ol" => push_html_list(element, out),
        "table" => {
            if let Some(table) = html_table(element) {
                out.push(table);
            } else {
                // A malformed or over-budget table still reads as text instead
                // of allocating an enormous padded grid.
                blocks_from_nodes(&element.children, out);
            }
        }
        "details" => details_from_element(element, 0, out),
        "summary" => {
            // A stray `<summary>` outside `<details>` keeps its inline formatting.
            let (inline, notes) = inline_of_nodes(&element.children, false);
            if !inline.is_empty() {
                out.push(Block::Paragraph(inline));
            }
            out.extend(notes);
        }
        _ => blocks_from_nodes(&element.children, out),
    }
    if element.closed
        && element
            .attr("align")
            .is_some_and(|v| v.eq_ignore_ascii_case("center"))
        && out.len() > start
    {
        let body = out.drain(start..).collect();
        out.push(Block::Centered(body));
    }
}

fn push_html_image(element: &Element, out: &mut Vec<Block>) {
    let alt = element.attr("alt").unwrap_or_default();
    let url = PictureSource::from_html(element, Vec::new());
    if url.is_empty() {
        if !alt.trim().is_empty() {
            out.push(Block::Paragraph(Inline {
                text: alt.to_string(),
                ..Inline::default()
            }));
        }
        return;
    }
    out.push(Block::Image {
        alt: alt.to_string(),
        url,
        hints: image_hints(element),
    });
}

fn push_html_code(element: &Element, out: &mut Vec<Block>) {
    let language = find_code_language(&element.children);
    let mut text = html::raw_text(&element.children);
    if let Some(stripped) = text.strip_prefix('\n') {
        text = stripped.to_string();
    }
    while text.ends_with('\n') {
        text.pop();
    }
    out.push(Block::Code { language, text });
}

fn find_code_language(nodes: &[Node]) -> Option<String> {
    for node in nodes {
        let Node::Element(element) = node else {
            continue;
        };
        if element.name == "code" {
            let class = element.attr("class")?;
            for token in class.split_whitespace() {
                if let Some(language) = token
                    .strip_prefix("language-")
                    .or_else(|| token.strip_prefix("lang-"))
                {
                    return Some(language.to_string());
                }
            }
        }
        if let Some(language) = find_code_language(&element.children) {
            return Some(language);
        }
    }
    None
}

fn push_html_list(element: &Element, out: &mut Vec<Block>) {
    let start = if element.name == "ol" {
        Some(
            element
                .attr("start")
                .and_then(|value| value.trim().parse::<u64>().ok())
                // The renderer adds the item index to this number, and a list
                // may hold as many items as the content budget allows. Cap it
                // so `first + index` can never overflow.
                .map(|first| first.min(html::MAX_LIST_START))
                .unwrap_or(1),
        )
    } else {
        None
    };
    let mut items = Vec::new();
    for child in &element.children {
        let Node::Element(item) = child else {
            continue;
        };
        if item.name != "li" {
            continue;
        }
        let mut body = Vec::new();
        blocks_from_nodes(&item.children, &mut body);
        items.push((None, body));
    }
    if !items.is_empty() {
        out.push(Block::List {
            start,
            items,
            tight: true,
        });
    }
}

/// Upper bound on padded table cells (rows plus header times widest row).
///
/// One wide row followed by thousands of narrow rows would otherwise expand a
/// few hundred kilobytes of HTML into gigabytes of `Inline` values.
const MAX_TABLE_CELLS: usize = 65_536;

fn html_table(element: &Element) -> Option<Block> {
    let mut head = Vec::new();
    let mut rows = Vec::new();
    let mut aligns = Vec::new();
    collect_table_rows(element, &mut head, &mut rows, &mut aligns);
    if head.is_empty() && !rows.is_empty() {
        head = rows.remove(0);
    }
    if head.is_empty() {
        return None;
    }
    let width = head
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0))
        .max(aligns.len());
    if width.saturating_mul(rows.len().saturating_add(1)) > MAX_TABLE_CELLS {
        return None;
    }
    aligns.resize(width, Align::None);
    head.resize(width, Inline::default());
    for row in rows.iter_mut() {
        row.resize(width, Inline::default());
    }
    Some(Block::Table {
        aligns,
        head,
        rows,
        repeated_head: false,
    })
}

fn collect_table_rows(
    element: &Element,
    head: &mut Vec<Inline>,
    rows: &mut Vec<Vec<Inline>>,
    aligns: &mut Vec<Align>,
) {
    for child in &element.children {
        let Node::Element(node) = child else {
            continue;
        };
        match node.name.as_str() {
            "tr" => {
                let mut cells = Vec::new();
                let mut row_aligns = Vec::new();
                let mut has_th = false;
                for cell in &node.children {
                    let Node::Element(cell) = cell else {
                        continue;
                    };
                    if cell.name != "td" && cell.name != "th" {
                        continue;
                    }
                    has_th |= cell.name == "th";
                    let (mut inline, _) = inline_of_nodes(&cell.children, true);
                    normalize_cell_images(&mut inline);
                    cells.push(inline);
                    row_aligns.push(cell_align(cell));
                }
                if cells.is_empty() {
                    continue;
                }
                if head.is_empty() && rows.is_empty() && has_th {
                    *head = cells;
                } else {
                    rows.push(cells);
                }
                for (column, align) in row_aligns.into_iter().enumerate() {
                    if align == Align::None {
                        continue;
                    }
                    if aligns.len() <= column {
                        aligns.resize(column + 1, Align::None);
                    }
                    if aligns[column] == Align::None {
                        aligns[column] = align;
                    }
                }
            }
            "thead" | "tbody" | "tfoot" => collect_table_rows(node, head, rows, aligns),
            _ => {}
        }
    }
}

fn cell_align(cell: &Element) -> Align {
    if let Some(align) = cell.attr("align") {
        return match align.to_ascii_lowercase().as_str() {
            "center" => Align::Center,
            "right" => Align::Right,
            "left" => Align::Left,
            _ => Align::None,
        };
    }
    if let Some(style) = cell.attr("style") {
        let style = style.to_ascii_lowercase();
        if style.contains("text-align:center") || style.contains("text-align: center") {
            return Align::Center;
        }
        if style.contains("text-align:right") || style.contains("text-align: right") {
            return Align::Right;
        }
        if style.contains("text-align:left") || style.contains("text-align: left") {
            return Align::Left;
        }
    }
    Align::None
}

/// Append the readable content of parsed HTML nodes to an inline run.
fn append_html_inline(
    nodes: &[Node],
    inline: &mut Inline,
    notes: &mut Vec<Block>,
    opens: &mut Vec<HtmlOpen>,
    in_cell: bool,
) {
    for node in nodes {
        match node {
            Node::Text(text) => push_html_text(inline, text),
            Node::End(name) => close_html(opens, name, inline),
            Node::Suppressed(_) => {}
            Node::Element(element) => append_html_element(element, inline, notes, opens, in_cell),
        }
    }
}

fn append_html_element(
    element: &Element,
    inline: &mut Inline,
    notes: &mut Vec<Block>,
    opens: &mut Vec<HtmlOpen>,
    in_cell: bool,
) {
    let name = element.name.as_str();
    if html::is_dropped(name) {
        return;
    }
    let style = match name {
        "code" | "kbd" | "samp" => Some(HtmlKind::Style(Style::Code)),
        "strong" | "b" => Some(HtmlKind::Style(Style::Strong)),
        "em" | "i" => Some(HtmlKind::Style(Style::Emphasis)),
        "del" | "s" | "strike" => Some(HtmlKind::Style(Style::Strike)),
        _ => None,
    };
    if let Some(kind) = style {
        return open_html(element, kind, inline, notes, opens, in_cell);
    }
    match name {
        "br" => inline.text.push('\n'),
        "wbr" | "hr" => {}
        "picture" => open_html(
            element,
            HtmlKind::Picture(Some(Vec::new())),
            inline,
            notes,
            opens,
            in_cell,
        ),
        "source" => {
            if let Some(HtmlKind::Picture(Some(sources))) =
                opens.last_mut().map(|open| &mut open.kind)
                && let Some(source) = Source::parse(element)
            {
                sources.push(source);
            }
        }
        "img" => {
            let sources = match opens.last_mut().map(|open| &mut open.kind) {
                Some(HtmlKind::Picture(sources)) => {
                    let Some(sources) = sources.take() else {
                        return;
                    };
                    sources
                }
                _ => Vec::new(),
            };
            let alt = element.attr("alt").unwrap_or_default();
            let url = PictureSource::from_html(element, sources);
            let hints = image_hints(element);
            if url.is_empty() {
                push_html_text(inline, alt);
            } else if in_cell {
                // A cell keeps its pictures inline: the description stays in
                // the cell text and marks where the picture is drawn.
                let start = inline.text.len();
                push_html_text(inline, alt);
                let alt = inline.text[start..].to_string();
                let link = opens.iter().rev().find_map(|open| match &open.kind {
                    HtmlKind::Link(url) => Some(url.clone()),
                    _ => None,
                });
                inline.cell_images.push(CellImage {
                    alt,
                    url,
                    hints,
                    alt_range: start..inline.text.len(),
                    link,
                });
            } else {
                notes.push(Block::Image {
                    alt: alt.to_string(),
                    url,
                    hints,
                });
            }
        }
        "a" => match element.attr("href").filter(|href| !href.is_empty()) {
            Some(href) => open_html(
                element,
                HtmlKind::Link(href.to_string()),
                inline,
                notes,
                opens,
                in_cell,
            ),
            None => append_html_inline(&element.children, inline, notes, opens, in_cell),
        },
        name if html::is_block(name) => {
            // A block inside inline content (for example a `<p>` in a table
            // cell) still reads as one run, separated by a space.
            push_html_text(inline, " ");
            append_html_inline(&element.children, inline, notes, opens, in_cell);
            push_html_text(inline, " ");
        }
        _ => append_html_inline(&element.children, inline, notes, opens, in_cell),
    }
}

fn open_html(
    element: &Element,
    kind: HtmlKind,
    inline: &mut Inline,
    notes: &mut Vec<Block>,
    opens: &mut Vec<HtmlOpen>,
    in_cell: bool,
) {
    let start = inline.text.len();
    // The HTML parser bounds one fragment's tree, but this stack survives
    // across `InlineHtml` events. Bound it too, so an unmatched closing tag
    // never scans an unbounded history of openings.
    if opens.len() >= html::MAX_DEPTH {
        return;
    }
    opens.push(HtmlOpen {
        name: element.name.clone(),
        kind,
        start,
    });
    // A start tag delivered on its own stays open across the following text
    // and end-tag events; a complete element (including an empty one) closes
    // here.
    if !element.children.is_empty() {
        append_html_inline(&element.children, inline, notes, opens, in_cell);
        close_html(opens, &element.name, inline);
    } else if element.closed {
        close_html(opens, &element.name, inline);
    }
}

fn close_html(opens: &mut Vec<HtmlOpen>, name: &str, inline: &mut Inline) {
    let Some(position) = opens.iter().rposition(|open| open.name == name) else {
        return;
    };
    close_html_to(opens, position, inline);
}

fn close_html_opens(opens: &mut Vec<HtmlOpen>, inline: &mut Inline) {
    close_html_to(opens, 0, inline);
}

fn close_html_to(opens: &mut Vec<HtmlOpen>, position: usize, inline: &mut Inline) {
    while opens.len() > position {
        let open = opens.pop().expect("an open HTML element");
        let end = inline.text.len();
        let start = open.start.min(end);
        if start == end {
            continue;
        }
        match open.kind {
            HtmlKind::Style(style) => inline.styles.push((start..end, style)),
            HtmlKind::Link(url) => inline.links.push((start..end, url)),
            HtmlKind::Picture(_) => {}
        }
    }
}

/// Append collapsed HTML text, avoiding doubled or leading spaces.
fn push_html_text(inline: &mut Inline, text: &str) {
    let collapsed = html::collapse_whitespace(text);
    if collapsed.is_empty() {
        return;
    }
    if inline.text.is_empty() {
        let trimmed = collapsed.trim_start_matches(' ');
        if trimmed.is_empty() {
            return;
        }
        inline.text.push_str(trimmed);
    } else if inline.text.ends_with(' ')
        && let Some(rest) = collapsed.strip_prefix(' ')
    {
        inline.text.push_str(rest);
    } else {
        inline.text.push_str(&collapsed);
    }
}

/// Drop trailing spaces and clamp the ranges that pointed past them.
fn trim_inline_end(inline: &mut Inline) {
    let len = inline.text.trim_end_matches(' ').len();
    if len == inline.text.len() {
        return;
    }
    inline.text.truncate(len);
    for (range, _) in inline.styles.iter_mut() {
        range.end = range.end.min(len);
    }
    for (range, _) in inline.links.iter_mut() {
        range.end = range.end.min(len);
    }
    inline.styles.retain(|(range, _)| range.start < range.end);
    inline.links.retain(|(range, _)| range.start < range.end);
    // A picture only shrinks to an empty description when the author wrote no
    // alt text at all; it still stays where it was so the picture is drawn.
    for image in inline.cell_images.iter_mut() {
        image.alt_range.start = image.alt_range.start.min(len);
        image.alt_range.end = image.alt_range.end.clamp(image.alt_range.start, len);
    }
}

/// Sort a cell's pictures by position and drop overlaps.
///
/// Pictures are recorded in the order their closing events arrived, which can
/// differ from their alt text's order when HTML and Markdown are mixed. The
/// renderer walks one ordered list, so make that order explicit and never let
/// two pictures claim the same bytes.
fn normalize_cell_images(inline: &mut Inline) {
    if inline.cell_images.is_empty() {
        return;
    }
    let len = inline.text.len();
    for image in inline.cell_images.iter_mut() {
        image.alt_range.start = image.alt_range.start.min(len);
        image.alt_range.end = image.alt_range.end.clamp(image.alt_range.start, len);
    }
    inline
        .cell_images
        .sort_by_key(|image| (image.alt_range.start, image.alt_range.end));
    let mut at = 0;
    let mut kept = Vec::with_capacity(inline.cell_images.len());
    for mut image in std::mem::take(&mut inline.cell_images) {
        image.alt_range.start = image.alt_range.start.max(at);
        image.alt_range.end = image.alt_range.end.max(image.alt_range.start);
        at = image.alt_range.end;
        kept.push(image);
    }
    inline.cell_images = kept;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every link in the document, with its text and address, in reading order.
    fn links(markdown: &str) -> Vec<(String, String)> {
        document_links(&parse(markdown))
    }

    fn document_links(document: &Document) -> Vec<(String, String)> {
        fn walk(blocks: &[Block], out: &mut Vec<(String, String)>) {
            for block in blocks {
                match block {
                    Block::Paragraph(inline) | Block::Heading(_, inline) => {
                        collect(inline, out);
                    }
                    Block::Quote { body, .. } | Block::Footnote { body, .. } => walk(body, out),
                    Block::List { items, .. } => {
                        for (_, item) in items {
                            walk(item, out);
                        }
                    }
                    Block::Table { head, rows, .. } => {
                        for cell in head.iter().chain(rows.iter().flatten()) {
                            collect(cell, out);
                        }
                    }
                    _ => {}
                }
            }
        }
        fn collect(inline: &Inline, out: &mut Vec<(String, String)>) {
            for (range, url) in &inline.links {
                out.push((inline.text[range.clone()].to_string(), url.clone()));
            }
        }
        let mut out = Vec::new();
        walk(&document.blocks, &mut out);
        out
    }

    #[test]
    fn work_references_keep_their_text_and_markdown_boundaries() {
        let markdown = r#"# Heading [anchor](#610)

#610说的，或看 (Other/tool.v2#26), @alice.

\#611 &#35;612 Other/tool\#613 `#614` <code>#615</code> [#616](./guide.md)

#abc #a1b2c3 #123abc ##617 #618suffix #619<!-- -->abc path/to/file#620

```text
#621
```

| Note |
| --- |
| **#622** |
"#;
        let document = parse_with_repository(markdown, true);
        assert_eq!(document.headings[0].title, "Heading anchor");
        assert_eq!(
            document_links(&document),
            [
                ("anchor".into(), "#610".into()),
                ("#610".into(), "work-reference:#610".into()),
                (
                    "Other/tool.v2#26".into(),
                    "work-reference:Other/tool.v2#26".into()
                ),
                ("@alice".into(), "mention:alice".into()),
                ("#616".into(), "./guide.md".into()),
                ("#622".into(), "work-reference:#622".into()),
            ]
        );
        assert_eq!(
            links("#610 and Other/tool#26"),
            [(
                "Other/tool#26".into(),
                "work-reference:Other/tool#26".into()
            ),]
        );
    }

    #[test]
    fn a_mention_becomes_a_user_link_without_rewriting_the_text() {
        // The exact sentence from the owner's screenshot.
        let markdown = "@james-elicx when you have a moment, would you take a look?";
        assert_eq!(
            links(markdown),
            vec![(
                "@james-elicx".to_string(),
                links::mention_address("james-elicx")
            )]
        );
        let document = parse(markdown);
        let Block::Paragraph(inline) = &document.blocks[0] else {
            panic!("a paragraph")
        };
        assert_eq!(inline.text, markdown);
        assert_eq!(inline.links[0].0, 0..12);
    }

    #[test]
    fn mention_punctuation_and_boundaries_follow_github() {
        let found = |markdown: &str| {
            links(markdown)
                .into_iter()
                .map(|(text, _)| text)
                .collect::<Vec<_>>()
        };
        assert_eq!(found("(@james-elicx)"), vec!["@james-elicx"]);
        assert_eq!(found("Thanks @james-elicx."), vec!["@james-elicx"]);
        assert_eq!(found("@james-elicx's review"), vec!["@james-elicx"]);
        assert_eq!(found("ping @a and @B"), vec!["@a", "@B"]);
        assert_eq!(found("请 @james-elicx 看一下"), vec!["@james-elicx"]);
        // An inline comment glues text but a following space still ends the
        // mention normally.
        assert_eq!(
            found("@james-elicx<!-- --> when free"),
            vec!["@james-elicx"]
        );
    }

    #[test]
    fn mention_look_alikes_stay_plain_text() {
        for markdown in [
            "mail user@example.com",
            "`@james-elicx`",
            "```\n@james-elicx\n```",
            "[see @james-elicx](https://example.com)",
            "[x](https://example.com/@james-elicx)",
            "\\@james-elicx",
            "&#64;james-elicx",
            "@scope/pkg",
            "@org/team",
            "@user.com",
            "<code>@james-elicx</code>",
            "<kbd>@james-elicx</kbd>",
            "<samp>@james-elicx</samp>",
            "@scope<!-- -->/pkg",
            "@fake<!-- -->user",
            "@@james-elicx",
            "@-user",
            "@user-",
            "@a--b",
            "@\u{4f60}\u{597d}",
        ] {
            let mentions: Vec<_> = links(markdown)
                .into_iter()
                .filter(|(_, url)| url.starts_with(links::MENTION_SCHEME))
                .collect();
            assert!(
                mentions.is_empty(),
                "{markdown:?} must not become a mention: {mentions:?}"
            );
        }
        // More than 39 characters cannot be a GitHub username.
        let long = format!("@{} x", "a".repeat(40));
        assert!(
            links(&long)
                .iter()
                .all(|(_, url)| !url.starts_with(links::MENTION_SCHEME)),
            "{long:?}"
        );
    }

    #[test]
    fn mentions_work_in_headings_lists_and_table_cells() {
        let document =
            parse("## Thanks @james-elicx\n\n- ping @reviewer\n\n| a |\n|---|\n| @cell-user |");
        let found: Vec<String> =
            links("## Thanks @james-elicx\n\n- ping @reviewer\n\n| a |\n|---|\n| @cell-user |")
                .into_iter()
                .map(|(text, _)| text)
                .collect();
        assert_eq!(found, vec!["@james-elicx", "@reviewer", "@cell-user"]);
        assert!(matches!(document.blocks[0], Block::Heading(..)));
    }

    /// A `Tag::Paragraph` inside an item is what makes a list loose; tight
    /// items deliver their text without one, and HTML `<li>` lists have none.
    #[test]
    fn tight_and_loose_lists_are_distinguished() {
        let tightness = |markdown: &str| {
            parse(markdown)
                .blocks
                .into_iter()
                .find_map(|block| match block {
                    Block::List { tight, .. } => Some(tight),
                    _ => None,
                })
                .expect("a list")
        };
        assert!(
            tightness(
                "- one
- two
"
            ),
            "tight items emit no paragraph"
        );
        assert!(
            !tightness(
                "- one

- two
"
            ),
            "a blank line between items makes the list loose"
        );
        assert!(
            !tightness(
                "- first

  second paragraph
"
            ),
            "a second paragraph inside an item makes the list loose"
        );
        assert!(
            tightness("<ul><li>one</li><li>two</li></ul>"),
            "HTML list items have no paragraph tag"
        );
        // A nested list keeps its own tightness, not the parent's.
        let doc = parse(
            "- parent
  - child one
  - child two
",
        );
        let Block::List { tight, items, .. } = &doc.blocks[0] else {
            panic!("a list");
        };
        assert!(*tight);
        assert!(
            items[0]
                .1
                .iter()
                .any(|block| matches!(block, Block::List { tight: true, .. })),
            "the nested list stays tight: {:?}",
            items[0].1
        );
    }

    fn inline(text: &str) -> Inline {
        let doc = parse(text);
        match &doc.blocks[0] {
            Block::Paragraph(inline) => inline.clone(),
            other => panic!("expected paragraph, got {other:?}"),
        }
    }

    #[test]
    fn inline_styles_and_links_use_byte_ranges() {
        let parsed = inline("a **b** `c` [d](guide.md) ~~e~~ 中文");
        assert_eq!(parsed.text, "a b c d e 中文");
        assert!(parsed.styles.contains(&(2..3, Style::Strong)));
        assert!(parsed.styles.contains(&(4..5, Style::Code)));
        assert!(parsed.styles.contains(&(8..9, Style::Strike)));
        assert_eq!(parsed.links, vec![(6..7, "guide.md".to_string())]);
    }

    #[test]
    fn blocks_cover_the_syntax_the_reader_draws() {
        let doc = parse(
            "# Title\n\n- a\n- b\n\n1. c\n\n> quote\n\n```rust\nfn main() {}\n```\n\n| a | b |\n|:--|--:|\n| 1 | 2 |\n\n---\n\n$m$\n\n[^1]\n\n[^1]: note\n",
        );
        assert!(matches!(doc.blocks[0], Block::Heading(1, _)));
        assert!(
            doc.blocks
                .iter()
                .any(|b| matches!(b, Block::List { start: None, .. }))
        );
        assert!(
            doc.blocks
                .iter()
                .any(|b| matches!(b, Block::List { start: Some(1), .. }))
        );
        assert!(doc.blocks.iter().any(|b| matches!(b, Block::Quote { .. })));
        assert!(doc.blocks.iter().any(|b| matches!(
            b,
            Block::Code { language: Some(lang), text } if lang == "rust" && text.contains("fn main")
        )));
        assert!(doc.blocks.iter().any(|b| matches!(b, Block::Table { .. })));
        assert!(doc.blocks.iter().any(|b| matches!(b, Block::Rule)));
        assert_eq!(doc.headings[0].title, "Title");
    }

    #[test]
    fn table_cells_keep_their_text() {
        let doc = parse(
            "| a | b |
|:--|--:|
| 1 | 2 |",
        );
        let table = doc.blocks.iter().find_map(|b| match b {
            Block::Table { head, rows, .. } => Some((head, rows)),
            _ => None,
        });
        let (head, rows) = table.expect("a table");
        assert_eq!(head.len(), 2, "{head:?}");
        assert!(
            head.iter().all(|cell| !cell.text.trim().is_empty()),
            "{head:?}"
        );
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(
            rows[0].iter().all(|cell| !cell.text.trim().is_empty()),
            "{rows:?}"
        );
    }

    #[test]
    fn pictures_keep_only_alt_text_and_never_load() {
        let doc = parse("![alt 图](file://attacker/share/a.png)\n\ntext");
        assert!(
            matches!(&doc.blocks[0], Block::Image { alt, url, .. } if alt == "alt 图" && url.fallback.contains("file:"))
        );
        assert!(matches!(&doc.blocks[1], Block::Paragraph(p) if p.text == "text"));
    }

    #[test]
    fn script_content_is_dropped_instead_of_shown_as_html() {
        let doc = parse("<script>alert(1)</script>\n\nplain");
        let visible = format!("{:?}", doc.blocks);
        assert!(!visible.contains("alert"), "{visible}");
        assert!(!visible.contains("<script"), "{visible}");
        assert!(visible.contains("plain"), "{visible}");
    }

    #[test]
    fn an_image_in_a_table_cell_keeps_its_alt_text() {
        let doc = parse(
            "| a | b |
|---|---|
| ![Windows](w.svg) or ![Linux](l.svg) | x |",
        );
        let cells = match &doc.blocks[0] {
            Block::Table { rows, .. } => &rows[0],
            other => panic!("{other:?}"),
        };
        assert_eq!(
            cells[0].text, "Windows or Linux",
            "the alt text stays where the image was"
        );
        assert_eq!(cells[0].cell_images.len(), 2, "{:?}", cells[0]);
    }

    fn table_cell(markdown: &str) -> Inline {
        let doc = parse(markdown);
        let Block::Table { rows, .. } = &doc.blocks[0] else {
            panic!("expected a table: {doc:?}");
        };
        rows[0][0].clone()
    }

    #[test]
    fn a_markdown_table_cell_keeps_its_picture_at_the_alt_text() {
        let cell = table_cell(
            "| a | b |
|---|---|
| ![Dashboard](./images/preview-dashboard.png) | x |",
        );
        assert_eq!(cell.text, "Dashboard");
        assert_eq!(cell.cell_images.len(), 1, "{cell:?}");
        let image = &cell.cell_images[0];
        assert_eq!(image.url.fallback, "./images/preview-dashboard.png");
        assert_eq!(image.alt, "Dashboard");
        assert_eq!(image.alt_range, 0..9);
    }

    #[test]
    fn pictures_and_text_keep_their_cell_order() {
        let cell = table_cell(
            "| a | b |
|---|---|
| before ![Map](map.png) after ![Players](p.png) end | x |",
        );
        assert_eq!(cell.text, "before Map after Players end");
        let parts = cell_parts(&cell);
        let shapes: Vec<_> = parts
            .iter()
            .map(|part| match part.image {
                Some(image) => format!("<{}>", image.url.fallback),
                None => part.text.to_string(),
            })
            .collect();
        assert_eq!(
            shapes,
            vec!["before ", "<map.png>", " after ", "<p.png>", " end"],
            "{parts:?}"
        );
    }

    #[test]
    fn an_html_picture_in_a_cell_keeps_its_size_hints() {
        let cell = table_cell(
            "| a |
|---|
| <img src=\"images/badge.png\" width=\"64\" height=\"36\" alt=\"badge\"> |",
        );
        assert_eq!(cell.text, "badge");
        assert_eq!(cell.cell_images.len(), 1, "{cell:?}");
        let image = &cell.cell_images[0];
        assert_eq!(image.url.fallback, "images/badge.png");
        assert_eq!(image.hints.width, Some(64));
        assert_eq!(image.hints.height, Some(36));
    }

    #[test]
    fn an_html_table_cell_picture_uses_the_same_inline_model() {
        let doc =
            parse("<table><tr><td><img src=\"a.png\" alt=\"A\"></td><td>plain</td></tr></table>");
        let Block::Table { head, .. } = &doc.blocks[0] else {
            panic!("expected a table: {doc:?}");
        };
        // A header-less HTML table promotes its first row to the header row.
        assert_eq!(head[0].text, "A");
        assert_eq!(head[0].cell_images.len(), 1, "{:?}", head[0]);
        assert_eq!(head[0].cell_images[0].url.fallback, "a.png");
        assert_eq!(head[1].text, "plain");
        assert!(head[1].cell_images.is_empty(), "{:?}", head[1]);
    }

    #[test]
    fn a_cell_picture_records_its_own_enclosing_link() {
        let cell = table_cell(
            "| a |
|---|
| [Guide](guide.md)[![](shot.png)](shot.md) |",
        );
        assert_eq!(cell.cell_images.len(), 1, "{cell:?}");
        assert_eq!(
            cell.cell_images[0].link.as_deref(),
            Some("shot.md"),
            "the empty-alt picture keeps its own link, not the neighbouring one: {cell:?}"
        );
        let unlinked = table_cell(
            "| a |
|---|
| [Guide](guide.md) ![](shot.png) |",
        );
        assert!(unlinked.cell_images[0].link.is_none(), "{unlinked:?}");
    }

    #[test]
    fn a_cell_picture_keeps_its_link_across_markup_syntaxes() {
        // Markdown link wrapping an HTML <img>.
        let md_outer = table_cell(
            "| a |
|---|
| [<img src=\"shot.png\" alt=\"Shot\">](guide.md) |",
        );
        assert_eq!(
            md_outer.cell_images[0].link.as_deref(),
            Some("guide.md"),
            "{md_outer:?}"
        );
        // HTML <a> wrapping a Markdown image.
        let html_outer = table_cell(
            "| a |
|---|
| <a href=\"guide.md\">![Shot](shot.png)</a> |",
        );
        assert_eq!(
            html_outer.cell_images[0].link.as_deref(),
            Some("guide.md"),
            "{html_outer:?}"
        );
    }

    #[test]
    fn a_picture_without_alt_text_still_marks_its_place_in_a_cell() {
        let cell = table_cell(
            "| a |
|---|
| x ![](empty.png) y |",
        );
        assert_eq!(cell.text, "x  y");
        assert_eq!(cell.cell_images.len(), 1, "{cell:?}");
        let image = &cell.cell_images[0];
        assert!(image.alt.is_empty());
        assert_eq!(image.alt_range.start, image.alt_range.end);
        let parts = cell_parts(&cell);
        assert_eq!(
            parts
                .iter()
                .map(|part| part.image.is_some())
                .collect::<Vec<_>>(),
            vec![false, true, false]
        );
    }

    #[test]
    fn inline_html_becomes_text_styles_in_a_tight_item() {
        let doc = parse(
            "- <kbd>Ctrl</kbd>
- plain

| <b>h</b> |
|---|
| <i>x</i> |",
        );
        let text: String = doc
            .blocks
            .iter()
            .map(|block| format!("{block:?}"))
            .collect();
        assert!(!text.contains("<kbd>"), "{text}");
        assert!(!text.contains("<b>"), "{text}");
        assert!(!text.contains("<i>"), "{text}");
        assert!(text.contains("Ctrl"), "{text}");
        assert!(text.contains("h"), "{text}");
        assert!(text.contains("x"), "{text}");
    }
}

#[cfg(test)]
mod extra_tests {
    use super::*;

    #[test]
    fn nested_lists_keep_their_parent_task_marker() {
        let doc = parse(
            "- [x] parent
  - child
- [ ] second",
        );
        let list = doc
            .blocks
            .iter()
            .find_map(|b| match b {
                Block::List { items, .. } => Some(items),
                _ => None,
            })
            .expect("a list");
        assert_eq!(
            list[0].0,
            Some(true),
            "parent checkbox survives nested item"
        );
        assert_eq!(
            list[1].0,
            Some(false),
            "sibling keeps its own unchecked state"
        );
        let nested = list[0]
            .1
            .iter()
            .find_map(|b| match b {
                Block::List { items, .. } => Some(items),
                _ => None,
            })
            .expect("nested list");
        assert_eq!(nested[0].0, None, "child is an ordinary bullet");
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;

    #[test]
    fn a_table_cell_keeps_emphasis_and_links() {
        let doc = parse(
            "| a | b |
|---|---|
| [Guide](guide.md) | **bold** tail |",
        );
        let (head, rows) = doc
            .blocks
            .iter()
            .find_map(|b| match b {
                Block::Table { head, rows, .. } => Some((head, rows)),
                _ => None,
            })
            .expect("table");
        let _ = head;
        assert_eq!(rows[0][0].text, "Guide");
        assert_eq!(rows[0][0].links, vec![(0..5, "guide.md".to_string())]);
        assert_eq!(rows[0][1].text, "bold tail");
        assert!(rows[0][1].styles.contains(&(0..4, Style::Strong)));
    }

    #[test]
    fn a_formatted_image_description_cannot_style_or_split_following_text() {
        let doc = parse("![**alt**](img.png)plain é");
        let text = doc
            .blocks
            .iter()
            .find_map(|b| match b {
                Block::Paragraph(inline) => Some(inline.clone()),
                _ => None,
            })
            .expect("paragraph");
        assert_eq!(text.text, "plain é");
        assert!(text.styles.is_empty(), "{:?}", text.styles);
        for (range, _) in &text.styles {
            assert!(
                text.text.is_char_boundary(range.start) && text.text.is_char_boundary(range.end)
            );
        }
    }
}

#[cfg(test)]
mod quote_heading_test {
    use super::*;
    #[test]
    fn a_heading_inside_a_quote_keeps_its_link_ranges() {
        let doc = parse("> # [Guide](guide.md)");
        let quote = doc
            .blocks
            .iter()
            .find_map(|b| match b {
                Block::Quote { body, .. } => Some(body),
                _ => None,
            })
            .expect("quote");
        let heading = quote
            .iter()
            .find_map(|b| match b {
                Block::Heading(1, inline) => Some(inline),
                _ => None,
            })
            .expect("heading");
        assert_eq!(heading.text, "Guide");
        assert_eq!(heading.links, vec![(0..5, "guide.md".to_string())]);
    }
}

#[cfg(test)]
mod profile_media_regressions {
    use super::*;
    #[test]
    fn center_container_keeps_image_paragraphs_grouped_and_blank_lines_separate_rows() {
        let read = parse(
            "<div align=\"center\">

# Heading

![Card](card.svg)

[![A](a.svg)](https://a.invalid)
[![B](b.svg)](https://b.invalid)

![C](c.svg) ![D](d.svg)

</div>

## Links",
        );
        let Block::Centered(body) = &read.blocks[0] else {
            panic!("{:?}", read.blocks);
        };
        assert!(matches!(&body[0], Block::Heading(1, _)));
        assert!(matches!(&body[1],Block::Image{url,..} if url.fallback == "card.svg"));
        assert!(
            matches!(&body[2],Block::ImageRow(images) if images.len() == 2 && images[0].1.fallback == "a.svg" && images[1].1.fallback == "b.svg")
        );
        assert!(
            matches!(&body[3],Block::ImageRow(images) if images.len() == 2 && images[0].1.fallback == "c.svg")
        );
        assert_eq!(body.len(), 4, "no comment/alt-only/whitespace paragraphs");
        assert!(
            matches!(&read.blocks[1], Block::Heading(2, _)),
            "center scope closes before Links"
        );
    }
}

#[cfg(test)]
mod html_picture_row_regressions {
    use super::*;
    #[test]
    fn html_image_paragraph_preserves_grouping_hints_and_center_scope() {
        let doc = parse(
            "<p align=\"center\"><img src=\"a.svg\" width=\"30\"/><img src=\"b.svg\" height=\"20\"/></p>",
        );
        let Block::Centered(body) = &doc.blocks[0] else {
            panic!("{:?}", doc.blocks);
        };
        let Block::ImageRow(images) = &body[0] else {
            panic!("{body:?}");
        };
        assert_eq!(images.len(), 2);
        assert_eq!(images[0].2.width, Some(30));
        assert_eq!(images[1].2.height, Some(20));
    }
}

#[cfg(test)]
mod media_model_bounds {
    use super::*;
    #[test]
    fn centered_fragments_and_long_image_paragraphs_keep_bounded_render_units() {
        let markdown = format!(
            "{}![image](a.svg)

{}",
            "<div align=\"center\">

"
            .repeat(1000),
            "</div>

"
            .repeat(1000)
        );
        let parsed = parse(&markdown);
        let mut stack = parsed
            .blocks
            .iter()
            .map(|b| (b, 0usize))
            .collect::<Vec<_>>();
        let mut max_depth = 0;
        while let Some((block, depth)) = stack.pop() {
            max_depth = max_depth.max(depth);
            if let Block::Centered(body) = block {
                stack.extend(body.iter().map(|b| (b, depth + 1)));
            }
        }
        assert!(
            max_depth <= 256,
            "cross-fragment HTML cannot bypass the nesting bound: {max_depth}"
        );
        let parsed = parse(&"![badge](badge.svg) ".repeat(200));
        assert_eq!(parsed.blocks.len(), 4);
        assert!(
            parsed
                .blocks
                .iter()
                .all(|b| matches!(b,Block::ImageRow(images) if images.len() <= 64))
        );
    }
}
