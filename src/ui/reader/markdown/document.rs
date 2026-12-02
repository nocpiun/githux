//! A read-only Markdown document: one virtualized block list with a real
//! [`ListState`], plus the reader's thin scrollbar over that same list.
//!
//! Extracted and simplified for Githux from Ely's `MarkdownDocument` Preview
//! (`ely-documents` @ `30c66fe1`, MIT). Editing modes, block opening, editor
//! history, attachments and page viewers are not carried over. What remains is
//! what reading a repository file needs: background parsing, only visible
//! blocks built, selection in prose, real scrolling and link callbacks.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use ely_core::{
    primitives::Icon,
    theme::{ActiveTheme, IconSize, Radius, TextSize},
};
use gpui::{
    AnyElement, App, AppContext as _, Axis, Bounds, ClipboardItem, Context, CursorStyle, EmptyView,
    EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, ListAlignment,
    ListState, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Task, TextAlign, Window, div, list,
    prelude::*, px, relative,
};

use super::picture::{ImageEnvironment, PictureSource};
use super::{
    ast::{self, AlertKind, Align, Block, Inline},
    doctext::DocText,
    inline::{LocalLayout, ParagraphView},
    rhythm::{self, Rhythm},
};
use crate::ui::reader::images::{self, ImageBoard, ImageHints, ImageState};

/// Texts this long parse at once; longer ones parse in the background.
const AT_ONCE: usize = 128 << 10;

/// Longer texts are not read here; the content layer refuses them earlier.
pub const LARGEST_READ: usize = 2 << 20;

/// What the document tells its owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentEvent {
    /// A new text was read into blocks and headings.
    Parsed,
}

/// Parsed blocks with the source they came from.
#[derive(Default)]
struct Parsed {
    text: String,
    blocks: Vec<Block>,
    headings: Vec<ast::Heading>,
}

/// Marker type for a text-selection drag in the reading area.
struct SelectDrag;

/// The drawing context shared by every nested block of one item.
#[derive(Clone, Copy)]
struct NestedStyle<'a> {
    colors: &'a ely_core::theme::Palette,
    rhythm: Rhythm,
    mono: &'a SharedString,
    radius: gpui::Rems,
    /// Code-fence text size at the top level.
    sm: Pixels,
    /// Language-label size.
    xs: Pixels,
}

/// One pointer hit inside a paragraph.
struct Hit {
    /// Document offset under the pointer.
    at: usize,
    /// The link under the pointer's glyph, if any.
    link: Option<String>,
    /// Start of the paragraph's document range.
    start: usize,
}

/// One painted table-cell picture hit target.
///
/// Its pixels stand in for the cell's alt text, so a press or drag over it
/// belongs to that picture's document unit instead of being blank space.
struct PictureHit {
    bounds: Bounds<Pixels>,
    range: std::ops::Range<usize>,
    link: Option<String>,
}

/// A link pressed in the document; the owner resolves it.
pub type OnLink = std::rc::Rc<dyn Fn(&str, &mut Window, &mut App) + 'static>;

/// How many children of one container may be built before the container is
/// split across independently virtualized rows. Below this, a nested layout
/// keeps its visual grouping; above it, one large list or table must not build
/// every child in a single item.
const LAZY_CHILDREN: usize = 64;

/// The marker of one list item: a checkbox, an ordered number or a bullet.
fn item_marker(start: Option<u64>, task: Option<bool>, at: usize) -> String {
    match (task, start) {
        (Some(true), _) => "☑".to_string(),
        (Some(false), _) => "☐".to_string(),
        (None, Some(first)) => format!("{}.", first + at as u64),
        (None, None) => "•".to_string(),
    }
}

/// A read-only Markdown reading surface.
pub struct MarkdownView {
    parsed: Arc<Parsed>,
    /// Read-order text and the unit table for document-wide selection.
    /// Rebuilt when a disclosure toggles so hidden bodies stay out of
    /// selection and copy.
    doctext: DocText,
    /// Open/closed state of each `<details>` block in `parsed.blocks`, indexed
    /// by `Block::Details::id`.
    disclosure_open: Vec<bool>,
    /// Stable tab-stop focus handle for each `<details>` summary in the current
    /// document, indexed by `Block::Details::id`.
    disclosure_focuses: Vec<FocusHandle>,
    /// A disclosure summary pressed on the last left mouse-down:
    /// `(disclosure_id, top_level_block_ix)`. Toggled on click without drag.
    pressed_disclosure: Option<(usize, usize)>,
    /// Window position of the last left mouse-down, so a fast drag that
    /// releases before a second drag-move event never activates a click.
    pressed_point: Point<Pixels>,
    text: String,
    list: ListState,
    motion: crate::ui::scroll::Motion<ListState>,
    layout: crate::ui::reader::MarkdownLayout,
    focus: FocusHandle,
    on_link: Option<OnLink>,
    /// Bumped for every read, so an older background read lapses.
    generation: u64,
    parsing: Option<Task<()>>,
    /// Scroll to the top once the first read lands.
    pending_top: bool,
    hovered: bool,
    /// The document-wide selection, in document text offsets.
    anchor: usize,
    head: usize,
    dragging: bool,
    /// Whether the pointer rests on a navigable link right now. Hover changes
    /// request a frame, which is when the pointing hand is applied.
    pointer_over_link: bool,
    /// A link pressed on the last press, opened only on a click without drag.
    pressed_link: Option<String>,
    /// Painted bounds of visible table-cell pictures, by their document unit
    /// index, with the unit's document range and the link wrapping the picture.
    /// A picture has no shaped glyphs, so without this a press on it would look
    /// like blank space and a drag would start from offset 0.
    picture_hits: Rc<RefCell<std::collections::HashMap<usize, PictureHit>>>,
    /// Top-level block the press landed in, so a drag maps hits in order.
    anchor_block: Option<usize>,
    /// Real layouts of visible paragraphs, keyed by their unit index in the
    /// document model (never by document start: two units can share one).
    paragraphs: Rc<RefCell<std::collections::HashMap<usize, Rc<RefCell<LocalLayout>>>>>,
    /// Unit index -> its document range, for pointer mapping.
    paragraph_ranges: Rc<RefCell<std::collections::HashMap<usize, std::ops::Range<usize>>>>,
    /// Painted bounds of visible top-level blocks, by block index.
    block_bounds: Rc<RefCell<std::collections::HashMap<usize, Bounds<Pixels>>>>,
    /// Paragraph units painted in the frame being built. Hit testing uses only
    /// these, so a row scrolled away can never win at its old position.
    visible_units: Rc<RefCell<std::collections::HashSet<usize>>>,
    /// The reader's shared picture state, when a host attached one.
    image_board: Option<Rc<RefCell<ImageBoard>>>,
    image_environment: ImageEnvironment,
    /// The fixed repository context relative pictures resolve against.
    resource_context: Option<crate::ui::reader::ResourceContext>,
    /// Horizontal offsets of code fences, keyed by their document unit index.
    /// A fence's bytes never wrap, so the owner can scroll the wide line.
    code_scrolls: Rc<RefCell<std::collections::HashMap<usize, ScrollHandle>>>,
    /// The one code-fence bar currently shown: a fence is hovered or its thumb
    /// is being dragged. Only one fence's bar is built at a time, so the shared
    /// bar identity stays unique without a second scrollbar implementation.
    code_bars: crate::ui::scroll::Bars,
    /// The fence whose bar is built this frame.
    code_bar_block: Option<usize>,
    /// The fence the pointer really rests on, so a stale leave event from a
    /// fence the pointer already left cannot fade out the new owner's bar.
    code_hovered: Option<usize>,
    /// Latest pointer position in window coordinates. GPUI suppresses hover
    /// listeners while a thumb drag is live, so a release needs this to find
    /// the fence that is really under the pointer.
    pointer: Point<Pixels>,
    code_bar_opacity: f32,
    /// Monotonic clock for the code-fence bar's fade and drag bookkeeping.
    clock: super::super::ScrollClock,
    _focus_loss: Option<gpui::Subscription>,
}

impl EventEmitter<DocumentEvent> for MarkdownView {}

impl Focusable for MarkdownView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl MarkdownView {
    /// An empty document; [`Self::reset`] supplies the text.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let overdraw = window.rem_size() * 40.0;
        let list = ListState::new(0, ListAlignment::Top, overdraw);
        let focus = cx.focus_handle();
        let mut view = Self {
            parsed: Arc::new(Parsed::default()),
            doctext: DocText::default(),
            disclosure_open: Vec::new(),
            disclosure_focuses: Vec::new(),
            pressed_disclosure: None,
            pressed_point: Point::default(),
            text: String::new(),
            motion: crate::ui::scroll::Motion::new(list.clone()),
            layout: crate::ui::reader::MarkdownLayout::Default,
            list,
            focus,
            on_link: None,
            generation: 0,
            parsing: None,
            pending_top: false,
            hovered: false,
            anchor: 0,
            head: 0,
            dragging: false,
            pointer_over_link: false,
            pressed_link: None,
            picture_hits: Default::default(),
            anchor_block: None,
            paragraphs: Default::default(),
            paragraph_ranges: Default::default(),
            block_bounds: Default::default(),
            visible_units: Default::default(),
            image_board: None,
            image_environment: ImageEnvironment::default(),
            resource_context: None,
            code_scrolls: Default::default(),
            code_bars: crate::ui::scroll::Bars::new(),
            code_bar_block: None,
            code_hovered: None,
            pointer: Point::default(),
            code_bar_opacity: 0.0,
            clock: super::super::ScrollClock::new(),
            _focus_loss: None,
        };
        // Losing focus ends the gesture: a later move must not keep extending
        // an old selection.
        let focus = view.focus.clone();
        view._focus_loss = Some(cx.on_blur(&focus, window, |view, _, cx| view.end_drag(cx)));
        // The list owns its offset; the overlay scrollbar lives outside it and
        // needs a frame whenever the list scrolls.
        let this = cx.entity().downgrade();
        view.list.set_scroll_handler(move |_, _, cx| {
            if let Some(view) = this.upgrade() {
                view.update(cx, |_, cx| cx.notify());
            }
        });
        view
    }

    pub(crate) fn set_layout(
        &mut self,
        layout: crate::ui::reader::MarkdownLayout,
        cx: &mut Context<Self>,
    ) {
        if self.layout == layout {
            return;
        }
        self.layout = layout;
        self.motion.cancel();
        self.list.remeasure();
        cx.notify();
    }

    pub(crate) fn set_resource_context(&mut self, context: crate::ui::reader::ResourceContext) {
        self.resource_context = Some(context);
    }

    /// Attaches the reader's shared picture state.
    pub(crate) fn set_images(&mut self, board: Rc<RefCell<ImageBoard>>) {
        self.image_board = Some(board);
    }

    /// Re-measures one top-level block after a picture changed size. The list
    /// keeps its scroll anchor, so a picture landing below the viewport does
    /// not move the text being read.
    pub(crate) fn remeasure_block(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.layout.is_flow() {
            // Flow mode lays every block out in one column on each frame, so the
            // picture's new height reaches the parent layout by re-rendering.
            cx.notify();
            return;
        }
        if ix < self.list.item_count() {
            self.list.remeasure_items(ix..ix + 1);
            cx.notify();
        }
    }

    /// Replaces the text; short texts parse at once, longer ones in the
    /// background pool.
    pub fn reset(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.motion.cancel();
        self.clear_code_scrolls();
        self.generation += 1;
        self.text = text.into();
        self.pending_top = true;
        // Old offsets belong to the old document.
        self.clear_selection(cx);
        self.paragraphs.borrow_mut().clear();
        let generation = self.generation;
        let text = self.text.clone();
        let repository_context = self
            .resource_context
            .as_ref()
            .is_some_and(|context| !context.owner().is_empty() && !context.name().is_empty());
        if text.len() > LARGEST_READ {
            self.parsing = None;
            self.adopt(
                Parsed {
                    text,
                    ..Parsed::default()
                },
                generation,
                cx,
            );
            return;
        }
        if text.len() <= AT_ONCE {
            self.parsing = None;
            let read = ast::parse_with_repository(&text, repository_context);
            self.adopt(
                Parsed {
                    text,
                    blocks: read.blocks,
                    headings: read.headings,
                },
                generation,
                cx,
            );
            return;
        }
        self.parsing = Some(cx.spawn(async move |view, cx| {
            let read = cx
                .background_spawn(
                    async move { ast::parse_with_repository(&text, repository_context) },
                )
                .await;
            let _ = view.update(cx, |view, cx| {
                let text = view.text.clone();
                view.adopt(
                    Parsed {
                        text,
                        blocks: read.blocks,
                        headings: read.headings,
                    },
                    generation,
                    cx,
                );
            });
        }));
    }

    /// Gives the document keyboard focus, as a press in the reading area does.
    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The text as last set.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the shown blocks read the current text.
    pub fn read_now(&self) -> bool {
        self.parsed.text == self.text
    }

    /// The block list's own scroll state: the real source for a scrollbar.
    pub fn list_state(&self) -> &ListState {
        &self.list
    }

    pub(crate) fn motion(&self) -> &crate::ui::scroll::Motion<ListState> {
        &self.motion
    }

    /// Outline as last read: level, title, block index.
    pub fn outline(&self) -> Vec<(u8, String, usize)> {
        self.parsed
            .headings
            .iter()
            .map(|heading| (heading.level, heading.title.clone(), heading.block))
            .collect()
    }

    /// The block at the top of the viewport.
    pub fn top_block(&self) -> usize {
        self.list.logical_scroll_top().item_ix
    }

    /// How many blocks the list holds (only visible ones are built).
    pub fn block_count(&self) -> usize {
        self.list.item_count()
    }

    #[cfg(test)]
    pub(crate) fn painted_content_bounds(&self, index: usize) -> Option<Bounds<Pixels>> {
        self.block_bounds.borrow().get(&index).copied()
    }

    #[cfg(test)]
    pub(crate) fn disclosure_states(&self) -> &[bool] {
        &self.disclosure_open
    }

    #[cfg(test)]
    pub(crate) fn disclosure_focus(&self, id: usize) -> Option<FocusHandle> {
        self.disclosure_focuses.get(id).cloned()
    }

    /// Toggles one `<details>` disclosure and remeasures its owning top-level block.
    fn toggle_disclosure(&mut self, id: usize, ix: usize, cx: &mut Context<Self>) {
        let Some(open) = self.disclosure_open.get_mut(id) else {
            return;
        };
        *open = !*open;
        self.doctext =
            DocText::build_with_disclosures(&self.parsed.blocks, Some(&self.disclosure_open));
        self.clear_selection(cx);
        self.paragraphs.borrow_mut().clear();
        self.paragraph_ranges.borrow_mut().clear();
        self.block_bounds.borrow_mut().clear();
        self.picture_hits.borrow_mut().clear();
        self.clear_code_scrolls();
        self.remeasure_block(ix, cx);
    }

    /// Painted link rectangles of the paragraphs laid out this frame.
    #[cfg(test)]
    pub(crate) fn link_boxes(&self) -> Vec<Bounds<Pixels>> {
        let visible = self.visible_units.borrow();
        self.paragraphs
            .borrow()
            .iter()
            .filter(|(index, _)| visible.contains(index))
            .flat_map(|(_, layout)| layout.borrow().link_boxes())
            .collect()
    }

    /// Takes a completed read, unless a newer document replaced it. The
    /// selection is cleared because old offsets belong to the old text.
    fn adopt(&mut self, mut read: Parsed, generation: u64, cx: &mut Context<Self>) {
        if generation != self.generation {
            return;
        }
        self.motion.cancel();
        read.blocks = flatten(read.blocks);
        read.headings = ast::headings(&read.blocks);
        self.disclosure_open = collect_disclosure_defaults(&read.blocks);
        self.disclosure_focuses = (0..self.disclosure_open.len())
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect();
        self.pressed_disclosure = None;
        self.doctext = DocText::build_with_disclosures(&read.blocks, Some(&self.disclosure_open));
        #[cfg(test)]
        if std::env::var_os("GITHUX_MD_DEBUG").is_some() {
            for ix in 0..read.blocks.len() {
                eprintln!(
                    "block {ix}: units {:?}",
                    self.doctext
                        .units_of(ix)
                        .map(|u| u.at.clone())
                        .collect::<Vec<_>>()
                );
            }
        }
        self.clear_selection(cx);
        self.paragraphs.borrow_mut().clear();
        self.paragraph_ranges.borrow_mut().clear();
        self.block_bounds.borrow_mut().clear();
        self.picture_hits.borrow_mut().clear();
        self.clear_code_scrolls();
        let old = self.parsed.blocks.len();
        let new = read.blocks.len();
        if old == 0 && new > 0 {
            // A list measured while empty keeps that measuring state after a
            // bare splice; a reset lets the first real block lay out.
            self.list.reset(new);
        } else {
            self.list.splice(0..old, new);
        }
        self.parsed = Arc::new(read);
        if std::mem::take(&mut self.pending_top) {
            self.list.scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: gpui::px(0.0),
            });
        }
        cx.emit(DocumentEvent::Parsed);
        cx.notify();
    }

    pub fn on_link(&mut self, handler: impl Fn(&str, &mut Window, &mut App) + 'static) {
        self.on_link = Some(std::rc::Rc::new(handler));
    }

    /// Milliseconds on this view's monotonic clock, for the shared bar's fade
    /// and thumb-drag bookkeeping.
    fn now_ms(&self) -> u64 {
        self.clock.ms()
    }

    /// Freezes this document's code-bar clock for tests.
    #[cfg(test)]
    pub(crate) fn pin_code_clock(&mut self, ms: u64) {
        self.clock.pin(ms);
    }

    /// The fence currently owning the code bar and the opacity last sampled.
    #[cfg(test)]
    pub(crate) fn code_bar(&self) -> (Option<usize>, f32) {
        (self.code_bar_block, self.code_bar_opacity)
    }

    /// Whether a code-bar thumb drag is still recorded.
    #[cfg(test)]
    pub(crate) fn code_bar_dragging(&self) -> bool {
        self.code_bars.dragging().is_some()
    }

    /// Drops per-fence horizontal offsets that belong to the replaced text.
    fn clear_code_scrolls(&mut self) {
        if let Some(block) = self.code_bar_block
            && let Some(handle) = self.code_scrolls.borrow().get(&block).cloned()
        {
            self.code_bars.cancel(&handle);
        }
        self.code_bar_block = None;
        self.code_hovered = None;
        self.code_bar_opacity = 0.0;
        self.code_scrolls.borrow_mut().clear();
    }

    fn reduced_motion(&self, cx: &App) -> bool {
        cx.theme().reduced_motion || cx.reduce_motion()
    }

    /// Tracks which fence owns the one visible code scrollbar. Leaving a fence
    /// keeps its block until the fade completes; entering another hands the bar
    /// over immediately. A thumb drag keeps the bar on the fence it started
    /// from, wherever the pointer travels.
    fn hover_code(&mut self, unit: usize, hovered: bool, cx: &mut Context<Self>) {
        // Keep the pointer's real hover current even during a thumb drag; only
        // the displayed owner is pinned to the fence the drag started from.
        if hovered {
            self.code_hovered = Some(unit);
        } else if self.code_hovered == Some(unit) {
            // A leave from a fence the pointer already left (the new owner's
            // enter can arrive first) must not fade out the new owner's bar.
            self.code_hovered = None;
        } else {
            return;
        }
        if self.code_bars.dragging().is_none() {
            let now = self.now_ms();
            let reduced = self.reduced_motion(cx);
            if hovered {
                self.code_bar_block = Some(unit);
            }
            self.code_bars
                .hover(self.code_hovered.is_some(), now, reduced);
        }
        cx.notify();
    }

    /// The innermost code fence rendered this frame whose scroll viewport
    /// contains `at`.
    ///
    /// A virtualized list unmounts offscreen fences without clearing their
    /// retained handles, so only units laid out in the current frame may take
    /// part - the same rule [`Self::hit_in`] uses for paragraphs. Otherwise a
    /// stale offscreen handle could claim a release over blank space.
    fn code_fence_at(&self, at: Point<Pixels>) -> Option<usize> {
        let visible = self.visible_units.borrow();
        let scrolls = self.code_scrolls.borrow();
        let mut best: Option<(f32, usize)> = None;
        for (unit, handle) in scrolls.iter() {
            if !visible.contains(unit) {
                continue;
            }
            let bounds = handle.bounds();
            if bounds.size.width <= Pixels::ZERO || !bounds.contains(&at) {
                continue;
            }
            let area = f32::from(bounds.size.width) * f32::from(bounds.size.height);
            if best.is_none_or(|(known, _)| area < known) {
                best = Some((area, *unit));
            }
        }
        best.map(|(_, unit)| unit)
    }

    /// Ends a code-bar thumb drag the platform released, including a release
    /// outside the fence or the reader. The shared `Bar` only reports drag
    /// starts, so without this the bar stays pinned to its first fence and
    /// later hovers are ignored forever.
    pub(crate) fn settle_code_bar(&mut self, cx: &App) -> bool {
        if self.code_bars.dragging().is_none() || cx.has_active_drag() {
            return false;
        }
        let Some(handle) = self
            .code_bar_block
            .and_then(|unit| self.code_scrolls.borrow().get(&unit).cloned())
        else {
            return false;
        };
        let settled = self
            .code_bars
            .settle(&handle, self.now_ms(), self.reduced_motion(cx));
        if settled {
            // A drag suppresses hover listeners, so the recorded pointer is the
            // only evidence of what the pointer really rests on after release:
            // reconcile both the fade's hover and the displayed owner from it.
            self.code_hovered = self.code_fence_at(self.pointer);
            if let Some(unit) = self.code_hovered {
                self.code_bar_block = Some(unit);
            }
            self.code_bars.hover(
                self.code_hovered.is_some(),
                self.now_ms(),
                self.reduced_motion(cx),
            );
        }
        settled
    }

    /// Advances the code bar's fade once per frame and asks for another frame
    /// only while it is still moving.
    ///
    /// The first sample of a fade-in can be exactly zero opacity, so the owner
    /// is only forgotten once the fade has settled out; clearing it on
    /// `opacity <= 0` would drop the fence mid-fade and lose the hover.
    fn tick_code_bar(&mut self, window: &mut Window, cx: &App) {
        self.settle_code_bar(cx);
        let now = self.now_ms();
        self.code_bar_opacity = self.code_bars.opacity(now);
        if self.code_bars.is_animating() {
            window.request_animation_frame();
        }
        if !self.code_bars.is_animating()
            && self.code_bars.dragging().is_none()
            && self.code_bar_opacity <= 0.0
        {
            self.code_bar_block = None;
        }
    }

    /// The document-wide selection, in offsets of [`Self::selected_text`]'s
    /// source. Empty when nothing is selected.
    pub fn selection(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    /// The text a copy takes: the model in reading order, never the visible
    /// blocks only.
    pub fn selected_text(&self) -> String {
        let range = self.selection();
        self.doctext.slice(range).to_string()
    }

    /// The whole document's selectable text, for Ctrl+A and tests.
    pub fn document_text(&self) -> &str {
        self.doctext.text()
    }

    /// Selects the whole document, including blocks outside the viewport.
    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.anchor = 0;
        self.head = self.doctext.range().end;
        self.dragging = false;
        self.pressed_link = None;
        self.pressed_disclosure = None;
        cx.notify();
    }

    /// Drops the selection and any drag, without touching scroll position.
    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if self.anchor != self.head
            || self.dragging
            || self.pressed_link.is_some()
            || self.pressed_disclosure.is_some()
        {
            self.anchor = 0;
            self.head = 0;
            self.dragging = false;
            self.pressed_link = None;
            self.pressed_disclosure = None;
            cx.notify();
        }
    }

    /// Ends transient gestures while preserving the completed selection for later copy.
    pub(crate) fn cancel_gesture(&mut self, cx: &mut Context<Self>) {
        self.pressed_link = None;
        self.pressed_disclosure = None;
        self.cancel_code_bar();
        self.end_drag(cx);
    }

    /// Drops the code bar's drag and fade without waiting for a frame: the
    /// window lost focus or the document is being replaced.
    fn cancel_code_bar(&mut self) {
        if let Some(handle) = self
            .code_bar_block
            .and_then(|unit| self.code_scrolls.borrow().get(&unit).cloned())
        {
            self.code_bars.cancel(&handle);
            self.code_bar_opacity = 0.0;
        }
        self.code_hovered = None;
        self.code_bar_block = None;
    }

    /// Copies the selection; false when there is nothing to copy.
    pub fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        let text = self.selected_text();
        if text.is_empty() {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        true
    }

    /// A press started a drag at document offset `at`.
    fn press(
        &mut self,
        at: usize,
        shift: bool,
        link: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.motion.cancel();
        window.focus(&self.focus, cx);
        if !shift {
            self.anchor = at;
        }
        self.head = at;
        self.dragging = true;
        self.pressed_link = link;
        self.pointer_over_link = false;
        cx.notify();
    }

    /// Updates the hover state from the painted link rectangles.
    ///
    /// The platform applies the pointing hand from per-link hitboxes, so this
    /// only records the decision for tests and diagnostics; it never decides
    /// the cursor from a paint-time mouse position.
    fn hover(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let over = !self.dragging
            && self
                .paragraphs
                .borrow()
                .values()
                .any(|layout| layout.borrow().link_at(position));
        if over != self.pointer_over_link {
            self.pointer_over_link = over;
            cx.notify();
        }
    }

    /// Drops the hover state when the pointer leaves the reading area.
    fn leave(&mut self, cx: &mut Context<Self>) {
        if self.pointer_over_link {
            self.pointer_over_link = false;
            cx.notify();
        }
    }

    /// Whether the pointer currently rests on a navigable link.
    pub fn pointer_over_link(&self) -> bool {
        self.pointer_over_link
    }

    /// A drag moved to document offset `at`.
    fn extend(&mut self, at: usize, cx: &mut Context<Self>) {
        // Moving the pointer at all makes this a selection gesture, even when
        // it later returns to the press position: a link or disclosure must
        // not activate.
        if self.dragging {
            self.pressed_link = None;
            self.pressed_disclosure = None;
        }
        if self.dragging && self.head != at {
            self.head = at;
            cx.notify();
        }
    }

    /// Ends a drag, including one released outside the viewport.
    fn end_drag(&mut self, cx: &mut Context<Self>) {
        if self.dragging {
            self.dragging = false;
            cx.notify();
        }
    }

    /// Whether `position` moved past the click jitter tolerance from the last
    /// left mouse-down.
    fn moved_past_click_threshold(&self, position: Point<Pixels>) -> bool {
        let moved = (f32::from(position.x - self.pressed_point.x).powi(2)
            + f32::from(position.y - self.pressed_point.y).powi(2))
        .sqrt();
        moved > 4.0
    }

    /// Opens the link or toggles the disclosure recorded by the press, if the
    /// gesture stayed a click.
    fn click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.anchor != self.head || self.moved_past_click_threshold(self.pointer) {
            self.pressed_link = None;
            self.pressed_disclosure = None;
            return;
        }
        if let Some(url) = self.pressed_link.take() {
            self.pressed_disclosure = None;
            if let Some(on_link) = &self.on_link {
                on_link(&url, window, cx);
            }
            return;
        }
        if let Some((id, ix)) = self.pressed_disclosure.take() {
            self.toggle_disclosure(id, ix, cx);
            if let Some(handle) = self.disclosure_focuses.get(id) {
                window.focus(handle, cx);
            }
        }
    }

    /// The document offset and link under a pointer, through the real layout
    /// of whichever visible paragraph contains it.
    /// A hit against the live layout maps, read at event time.
    fn hit_at_live(&self, position: Point<Pixels>) -> Option<Hit> {
        self.hit_in(
            position,
            &self.paragraphs.borrow(),
            &self.visible_units.borrow(),
        )
    }

    /// A hit against explicit maps (used by tests and the drag fallback).
    fn hit_at(
        &self,
        position: Point<Pixels>,
        layouts: &std::collections::HashMap<usize, Rc<RefCell<LocalLayout>>>,
        visible: &std::collections::HashSet<usize>,
    ) -> Option<Hit> {
        self.hit_in(position, layouts, visible)
    }

    fn hit_in(
        &self,
        position: Point<Pixels>,
        layouts: &std::collections::HashMap<usize, Rc<RefCell<LocalLayout>>>,
        visible: &std::collections::HashSet<usize>,
    ) -> Option<Hit> {
        let ranges = self.paragraph_ranges.borrow();
        let mut order: Vec<usize> = layouts
            .keys()
            .copied()
            .filter(|index| visible.contains(index))
            .collect();
        if order.is_empty() {
            // Layout has not run yet (first frame): fall back to all known.
            order = layouts.keys().copied().collect();
        }
        order.sort_unstable();
        let mut best: Option<(usize, usize, Option<String>)> = None;
        for index in order {
            let Some(layout) = layouts.get(&index) else {
                continue;
            };
            let layout = layout.borrow();
            let Some(local) = layout.index_at(position) else {
                continue;
            };
            let Some(doc) = ranges.get(&index) else {
                continue;
            };
            let at = (doc.start + local).min(doc.end);
            // Table cells and tight list items can share painted rows. In a
            // forward drag keep the furthest hit, in a reverse drag the
            // earliest, so the selection head keeps moving the way the
            // pointer is travelling.
            let forward = self.head >= self.anchor;
            let replace = match &best {
                None => true,
                Some((known, _, _)) => {
                    if forward {
                        at > *known
                    } else {
                        at < *known
                    }
                }
            };
            if replace {
                let link = layout
                    .glyph_at(position)
                    .and_then(|glyph| self.doctext.link_at(doc.start + glyph));
                best = Some((at, at, link));
            }
        }
        // A table-cell picture has no shaped glyphs, so its unit has no
        // paragraph layout. Its painted box is the hit target: without it a
        // drag starting on the picture would look like blank space and select
        // from the beginning of the document.
        {
            let pictures = self.picture_hits.borrow();
            let forward = self.head >= self.anchor;
            for hit in pictures.values() {
                if !hit.bounds.contains(&position) {
                    continue;
                }
                let at = if forward {
                    hit.range.end
                } else {
                    hit.range.start
                };
                let replace = match &best {
                    None => true,
                    Some((known, _, _)) => {
                        if forward {
                            at > *known
                        } else {
                            at < *known
                        }
                    }
                };
                if replace {
                    best = Some((at, at, hit.link.clone()));
                }
            }
        }
        best.map(|(_, at, link)| Hit {
            at,
            link,
            start: at,
        })
    }

    /// The top-level block whose document units contain `start`.
    fn block_of(&self, start: usize) -> Option<usize> {
        (0..self.parsed.blocks.len()).find(|ix| {
            self.doctext
                .units_of(*ix)
                .any(|unit| unit.at.start <= start && start <= unit.at.end)
        })
    }

    /// A document offset for a pointer outside any paragraph's glyphs.
    ///
    /// If the pointer is inside a visible block, its padding or its row gaps
    /// still belong to that block: forward drags take the block's end and
    /// backward drags its start. Outside every block, the same direction rule
    /// extends to the last block above (forward) or first block below
    /// (backward), which also covers dragging past the viewport.
    fn edge_offset(&self, position: Point<Pixels>) -> usize {
        // Beside a visible paragraph's rows: use its nearest row end/start, so
        // dragging into the trailing whitespace of a wrapped line does not
        // swallow the rest of the block.
        {
            let layouts = self.paragraphs.borrow();
            let visible = self.visible_units.borrow();
            let ranges = self.paragraph_ranges.borrow();
            let mut best: Option<(f32, usize)> = None;
            for (index, layout) in layouts.iter() {
                if !visible.contains(index) {
                    continue;
                }
                let layout = layout.borrow();
                let Some(doc) = ranges.get(index) else {
                    continue;
                };
                if position.y < layout.bounds().top() || position.y > layout.bounds().bottom() {
                    continue;
                }
                let Some(local) = layout.nearest_index(position) else {
                    continue;
                };
                let distance = f32::from(position.x - layout.bounds().left()).abs();
                let at = (doc.start + local).min(doc.end);
                if best.is_none_or(|(known, _)| distance < known) {
                    best = Some((distance, at));
                }
            }
            if let Some((_, at)) = best {
                return at;
            }
        }
        let bounds = self.block_bounds.borrow();
        let mut blocks: Vec<(usize, Bounds<Pixels>)> =
            bounds.iter().map(|(ix, b)| (*ix, *b)).collect();
        blocks.sort_by_key(|(ix, _)| *ix);
        if blocks.is_empty() {
            return self.head;
        }
        let forward = self.head >= self.anchor;
        if let Some((ix, _)) = blocks
            .iter()
            .find(|(_, block)| position.y >= block.top() && position.y <= block.bottom())
        {
            return if forward {
                self.block_end(*ix)
            } else {
                self.block_start(*ix)
            };
        }
        if forward {
            let mut chosen = blocks[0].0;
            for (ix, block) in &blocks {
                if block.top() <= position.y {
                    chosen = *ix;
                }
            }
            self.block_end(chosen)
        } else {
            let mut chosen = blocks[blocks.len() - 1].0;
            for (ix, block) in blocks.iter().rev() {
                if block.bottom() >= position.y {
                    chosen = *ix;
                }
            }
            self.block_start(chosen)
        }
    }

    /// The document offset of the first selectable unit of block `ix`.
    fn block_start(&self, ix: usize) -> usize {
        self.doctext
            .units_of(ix)
            .next()
            .map_or(self.head, |unit| unit.at.start)
    }

    /// The document offset of the last selectable unit end of block `ix`.
    fn block_end(&self, ix: usize) -> usize {
        self.doctext
            .units_of(ix)
            .last()
            .map_or(self.head, |unit| unit.at.end)
    }

    fn item(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(block) = self.parsed.blocks.get(ix) else {
            return div().into_any_element();
        };
        let centered = matches!(block, Block::Centered(_));
        // Centering must preserve the normal heading/prose renderer, including
        // its typography and spacing. `flatten` leaves one child per wrapper.
        let block = match block {
            Block::Centered(body) if body.len() == 1 => &body[0],
            _ => block,
        };
        // Consumed in exactly the order `DocText` registered units, so nested
        // containers map to the right document offsets without path matching.
        let unit_cursor = std::cell::Cell::new(0usize);
        let theme = cx.theme();
        let colors = theme.colors.clone();
        let mono = theme.mono_family.clone();
        let body = f32::from(theme.text_size(TextSize::Base).to_pixels(window.rem_size()));
        let sm = f32::from(theme.text_size(TextSize::Sm).to_pixels(window.rem_size()));
        let xs = f32::from(theme.text_size(TextSize::Xs).to_pixels(window.rem_size()));
        let radius = theme.radius(Radius::Md);
        let rhythm = Rhythm::new(body);
        let nested_style = NestedStyle {
            colors: &colors,
            rhythm,
            mono: &mono,
            radius,
            sm: px(sm),
            xs: px(xs),
        };
        if let Block::Image { alt, .. } = block
            && !alt.is_empty()
        {
            let _ = self.next_unit(ix, &unit_cursor);
        }
        let element = match block {
            Block::Paragraph(inline) => div()
                .debug_selector(move || format!("markdown-paragraph-{ix}"))
                .text_size(px(body))
                .line_height(rhythm.line())
                .text_color(colors.fg)
                .child(self.paragraph_unit(
                    gpui::ElementId::Name(format!("reader-inline-{ix}").into()),
                    inline,
                    self.next_unit(ix, &unit_cursor),
                ))
                .into_any_element(),
            Block::Heading(level, inline) => heading_unit(
                ix,
                *level,
                self.paragraph_unit(
                    gpui::ElementId::Name(format!("reader-inline-{ix}").into()),
                    inline,
                    self.next_unit(ix, &unit_cursor),
                ),
                &colors,
                rhythm,
                false,
            ),
            Block::Quote { kind, body: inner } => {
                let (frame, column) =
                    quote_frame(format!("markdown-quote-{ix}"), *kind, nested_style);
                frame
                    .child(
                        column.children(
                            inner
                                .iter()
                                .enumerate()
                                .map(|(at, block)| {
                                    self.nested(
                                        ix,
                                        &unit_cursor,
                                        ("quote", format!("{ix}-{at}")),
                                        block,
                                        nested_style,
                                        window,
                                        cx,
                                    )
                                })
                                .collect::<Vec<_>>(),
                        ),
                    )
                    .into_any_element()
            }
            Block::Code { language, text } => self.code_block(
                ix,
                self.next_unit(ix, &unit_cursor),
                language.as_deref(),
                text,
                false,
                nested_style,
                cx,
            ),
            Block::List {
                start,
                items,
                tight,
            } => {
                let item_gap = if *tight {
                    rhythm.list_item()
                } else {
                    rhythm.block()
                };
                let mut list = list_column(rhythm, item_gap);
                for (at, (task, blocks)) in items.iter().enumerate() {
                    let marker = item_marker(*start, *task, at);
                    list = list.child(
                        div()
                            .flex()
                            .items_start()
                            .gap_2()
                            .w_full()
                            .child(div().flex_none().text_color(colors.fg_muted).child(marker))
                            .child(
                                // Blocks inside one item keep their own
                                // rhythm: a loose item spaces its paragraphs
                                // like the page, a tight item keeps a nested
                                // list glued to its text (Primer's
                                // `ul ul { margin-top: 0 }`).
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(item_inner_gap(*tight, rhythm))
                                    .children(
                                        blocks
                                            .iter()
                                            .enumerate()
                                            .map(|(sub, block)| {
                                                self.nested(
                                                    ix,
                                                    &unit_cursor,
                                                    ("list", format!("{ix}-{at}-{sub}")),
                                                    block,
                                                    nested_style,
                                                    window,
                                                    cx,
                                                )
                                            })
                                            .collect::<Vec<_>>(),
                                    ),
                            ),
                    );
                }
                list.into_any_element()
            }
            Block::Table {
                aligns,
                head,
                rows,
                repeated_head,
            } => {
                let repeated = *repeated_head;
                let cell =
                    |this: &Self, inline: &Inline, row: usize, column: usize, header: bool| {
                        this.table_cell(
                            ix,
                            &unit_cursor,
                            inline,
                            column,
                            aligns,
                            repeated,
                            header,
                            &format!("cell-{ix}-{row}-{column}"),
                            format!("markdown-cell-{ix}-{row}-{column}"),
                            colors.fg_muted,
                            rhythm,
                        )
                    };
                // Table text uses the same body size and line height as prose:
                // cells inherit it, so the shaped runs, selection, links and
                // wrapped heights all agree with the surrounding document.
                let mut table = div()
                    .flex()
                    .flex_col()
                    .text_size(px(body))
                    .line_height(rhythm.line())
                    .rounded(radius)
                    .border_1()
                    .border_color(colors.border)
                    .overflow_hidden()
                    .child(
                        div().flex().bg(colors.hover).children(
                            head.iter()
                                .enumerate()
                                .map(|(column, inline)| cell(self, inline, 0, column, true))
                                .collect::<Vec<_>>(),
                        ),
                    );
                for (row, cells) in rows.iter().enumerate() {
                    table = table.child(
                        div()
                            .flex()
                            .border_t_1()
                            .border_color(colors.border)
                            .children(
                                cells
                                    .iter()
                                    .enumerate()
                                    .map(|(column, inline)| {
                                        cell(self, inline, row + 1, column, false)
                                    })
                                    .collect::<Vec<_>>(),
                            ),
                    );
                }
                table.into_any_element()
            }
            Block::Rule => div()
                .debug_selector(move || format!("markdown-rule-{ix}"))
                .border_t_1()
                .border_color(colors.border)
                .into_any_element(),
            Block::Math { tex, .. } => div()
                .debug_selector(move || format!("markdown-math-{ix}"))
                .px_3()
                .py_2()
                .rounded(radius)
                .bg(colors.sunken)
                .font_family(mono)
                .text_size(gpui::px(sm))
                .child(crate::ui::script_runs::styled_code(tex.clone(), []))
                .into_any_element(),
            Block::ImageRow(pictures) => self.picture_row(ix, &unit_cursor, pictures),
            Block::Centered(blocks) => div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(rhythm.block())
                .children(blocks.iter().enumerate().map(|(at, block)| {
                    self.nested(
                        ix,
                        &unit_cursor,
                        ("center", format!("{ix}-{at}")),
                        block,
                        nested_style,
                        window,
                        cx,
                    )
                }))
                .into_any_element(),
            Block::Image { url, hints, .. } => self.picture_block(ix, url, *hints),
            Block::Html(text) => div()
                .debug_selector(move || format!("markdown-html-{ix}"))
                .font_family(mono)
                .text_size(gpui::px(sm))
                .text_color(colors.fg_subtle)
                .child(crate::ui::script_runs::styled_code(text.clone(), []))
                .into_any_element(),
            Block::Footnote { label, body: inner } => div()
                .flex()
                .gap_2()
                .text_size(gpui::px(sm))
                .text_color(colors.fg_muted)
                .child(div().flex_none().child(format!("[{label}]")))
                .child(
                    div().flex_1().flex().flex_col().children(
                        inner
                            .iter()
                            .enumerate()
                            .map(|(at, block)| {
                                self.nested(
                                    ix,
                                    &unit_cursor,
                                    ("footnote", format!("{ix}-{at}")),
                                    block,
                                    nested_style,
                                    window,
                                    cx,
                                )
                            })
                            .collect::<Vec<_>>(),
                    ),
                )
                .into_any_element(),
            Block::Details {
                id,
                summary,
                default_open,
                body,
            } => self.details_block(
                ix,
                &unit_cursor,
                *id,
                summary,
                *default_open,
                body,
                nested_style,
                window,
                cx,
            ),
        };
        // Record the painted block bounds so a drag can locate blocks even
        // over blank space or outside the viewport.
        let bounds = self.block_bounds.clone();
        let inset = self.layout == crate::ui::reader::MarkdownLayout::Repository;
        // Flow mode uses the same real first/last block inset; the host scrolls
        // it, so the document does not need list-level padding tricks.
        let vertical = window.rem_size() * 0.75;
        let hidden_images = self.only_hidden_images(block);
        // One measured policy owns the vertical rhythm: each wrapper pads its
        // own halves so adjacent blocks never stack duplicated margins.
        let (pad_top, pad_bottom) = if hidden_images {
            (Pixels::ZERO, Pixels::ZERO)
        } else {
            rhythm.block_padding(block, ix == 0)
        };
        div()
            .debug_selector(move || format!("markdown-block-{ix}"))
            .when(centered, |block| {
                block.w_full().flex().flex_col().items_center()
            })
            .when(!self.layout.is_flush(), |block| block.px_3())
            .when(!hidden_images, |block| block.pt(pad_top).pb(pad_bottom))
            .when(hidden_images, |block| {
                block.h(gpui::px(0.0)).overflow_hidden()
            })
            // Include real content insets in first/last block measurements.
            // ListState's scrollbar reach excludes list-level padding, so using
            // list.py here would let Motion/thumb clamp away the bottom inset.
            .when(inset && ix == 0, |block| {
                block.pt(window.rem_size() * 0.25 + vertical)
            })
            .when(inset && ix + 1 == self.parsed.blocks.len(), |block| {
                block.pb(window.rem_size() * 0.25 + vertical)
            })
            .on_children_prepainted(move |painted, _, _| {
                if let Some(painted) = painted.first().copied() {
                    bounds.borrow_mut().insert(ix, painted);
                }
            })
            .child(element)
            .into_any_element()
    }

    /// A block nested inside a quote, list item, disclosure or footnote.
    ///
    /// `ix` and `units` are the owning top-level block and its render-order
    /// unit cursor, so this paragraph maps to the matching document range.
    #[allow(clippy::too_many_arguments)]
    fn nested(
        &self,
        ix: usize,
        units: &std::cell::Cell<usize>,
        id: (&'static str, String),
        block: &Block,
        style: NestedStyle<'_>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.nested_keyed(ix, units, id, block, style, window, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn details_block(
        &self,
        ix: usize,
        units: &std::cell::Cell<usize>,
        id: usize,
        summary: &Inline,
        default_open: bool,
        body: &[Block],
        style: NestedStyle<'_>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let NestedStyle {
            colors,
            rhythm,
            radius,
            ..
        } = style;
        let body_size = rhythm.body();
        let is_open = self
            .disclosure_open
            .get(id)
            .copied()
            .unwrap_or(default_open);
        let focus = self.disclosure_focuses.get(id).cloned();
        let marker = if is_open { "\u{25be}" } else { "\u{25b8}" };
        let summary_content = if summary.cell_images.is_empty() {
            let summary_unit = self.next_unit(ix, units);
            self.paragraph_unit(
                gpui::ElementId::Name(format!("reader-disclosure-summary-text-{id}").into()),
                summary,
                summary_unit,
            )
            .into_any_element()
        } else {
            let mut row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .w_full()
                .min_w_0();
            let mut pending = Vec::new();
            let mut visible_children = 0usize;
            for (at, part) in ast::cell_parts(summary).iter().enumerate() {
                let unit = self.next_unit(ix, units);
                match part.image {
                    Some(image) => {
                        let (url, hints) = image.url.select(self.image_environment, image.hints);
                        let Some(picture) = self.cell_picture(
                            ix,
                            url,
                            hints,
                            format!("disclosure-summary-{id}-picture-{at}"),
                        ) else {
                            if let Some(demand) = self.pending_picture(url, hints, visible_children)
                            {
                                pending.push(demand);
                            }
                            continue;
                        };
                        let drawable = self
                            .picture_visibility(url)
                            .is_some_and(|(board, key)| board.borrow().is_ready(&key));
                        let mut frame = div().flex_none().child(picture);
                        if drawable {
                            let hits = self.picture_hits.clone();
                            let range = unit.1.clone();
                            let link = image.link.clone();
                            frame = frame.on_children_prepainted(move |bounds, _, _| {
                                if let Some(bounds) = bounds.first().copied() {
                                    hits.borrow_mut().insert(
                                        unit.0,
                                        PictureHit {
                                            bounds,
                                            range: range.clone(),
                                            link: link.clone(),
                                        },
                                    );
                                }
                            });
                        }
                        row = row.child(frame);
                        visible_children += 1;
                    }
                    None => {
                        let piece = summary.slice(part.range.clone());
                        row = row.child(self.paragraph_unit(
                            gpui::ElementId::Name(
                                format!("reader-disclosure-summary-text-{id}-{at}").into(),
                            ),
                            &piece,
                            unit,
                        ));
                        visible_children += 1;
                    }
                }
            }
            images::pending_container(row, self.image_board.clone(), pending)
        };
        // The row keeps the whole reading width as its pointer target, while the
        // focus indication belongs to the summary content only: a ring hugging
        // the marker and label reads as "this disclosure has keyboard focus"
        // instead of striping the reading column. `focus_visible` adds it for
        // keyboard navigation only, so clicking never leaves an outline behind.
        let mut summary_content_row = div()
            .flex()
            .items_start()
            .max_w_full()
            .min_w_0()
            .gap(px(body_size * 0.35))
            .px_1()
            .py_0p5()
            .rounded(radius)
            .border_1()
            .border_color(gpui::transparent_black())
            .child(
                div()
                    .debug_selector(move || format!("markdown-disclosure-marker-{id}"))
                    .flex_none()
                    .w(px(body_size * 1.0))
                    .h(rhythm.line())
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(body_size * 0.9))
                    .text_color(colors.fg_muted)
                    .child(marker),
            )
            .child(
                div()
                    .min_w_0()
                    .text_size(px(body_size))
                    .line_height(rhythm.line())
                    .text_color(colors.fg)
                    .child(summary_content),
            );
        if let Some(handle) = focus {
            // Same 1px ring as `ui::interaction::focus_ring`, inlined so the
            // standalone reader module trees do not have to pull in another
            // shared module. `focus_visible` applies it for keyboard navigation
            // only; pointer activation stays outline-free.
            summary_content_row = summary_content_row
                .track_focus(&handle)
                .focus_visible(move |style| style.border_1().border_color(colors.focus));
        }
        let summary_row = div()
            .id(gpui::ElementId::Name(
                format!("reader-disclosure-summary-{id}").into(),
            ))
            .debug_selector(move || format!("markdown-disclosure-summary-{id}"))
            .w_full()
            .min_w_0()
            .flex()
            .items_start()
            .cursor(CursorStyle::PointingHand)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, _, _| {
                    view.pressed_disclosure = Some((id, ix));
                }),
            )
            .on_key_down(cx.listener(move |view, event: &gpui::KeyDownEvent, _, cx| {
                let keystroke = &event.keystroke;
                if keystroke.modifiers.control
                    || keystroke.modifiers.alt
                    || keystroke.modifiers.platform
                    || keystroke.modifiers.function
                {
                    return;
                }
                if matches!(keystroke.key.as_str(), "enter" | "space") {
                    view.toggle_disclosure(id, ix, cx);
                    cx.stop_propagation();
                }
            }))
            .child(summary_content_row);
        let mut container = div()
            .debug_selector(move || format!("markdown-disclosure-{id}"))
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(summary_row);
        if is_open && !body.is_empty() {
            container = container.child(
                div()
                    .debug_selector(move || format!("markdown-disclosure-body-{id}"))
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(rhythm.block())
                    .pt(rhythm.block() * 0.75)
                    .children(
                        body.iter()
                            .enumerate()
                            .map(|(at, block)| {
                                self.nested_keyed(
                                    ix,
                                    units,
                                    ("details", format!("{id}-{at}")),
                                    block,
                                    style,
                                    window,
                                    cx,
                                )
                            })
                            .collect::<Vec<_>>(),
                    ),
            );
        }
        container.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn nested_keyed(
        &self,
        ix: usize,
        units: &std::cell::Cell<usize>,
        id: (&'static str, String),
        block: &Block,
        style: NestedStyle<'_>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let NestedStyle {
            colors,
            rhythm,
            radius,
            ..
        } = style;
        let body = rhythm.body();
        let key = gpui::ElementId::Name(format!("reader-{}-{}", id.0, id.1).into());
        if let Block::Image { alt, .. } = block
            && !alt.is_empty()
        {
            let _ = self.next_unit(ix, units);
        }
        match block {
            Block::Paragraph(inline) => div()
                .text_size(px(body))
                .line_height(rhythm.line())
                .text_color(colors.fg)
                .child(self.paragraph_unit(key, inline, self.next_unit(ix, units)))
                .into_any_element(),
            Block::Code { language, text } => self.code_block(
                ix,
                self.next_unit(ix, units),
                language.as_deref(),
                text,
                true,
                style,
                cx,
            ),
            Block::List {
                start,
                items,
                tight,
            } => {
                let item_gap = if *tight {
                    rhythm.list_item()
                } else {
                    rhythm.block()
                };
                list_column(rhythm, item_gap)
                    .children(
                        items
                            .iter()
                            .enumerate()
                            .map(|(at, (task, blocks))| {
                                let marker = item_marker(*start, *task, at);
                                div()
                                    .flex()
                                    .items_start()
                                    .gap_2()
                                    .child(
                                        div().flex_none().text_color(colors.fg_muted).child(marker),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(item_inner_gap(*tight, rhythm))
                                            .children(
                                                blocks
                                                    .iter()
                                                    .enumerate()
                                                    .map(|(sub, block)| {
                                                        self.nested_keyed(
                                                            ix,
                                                            units,
                                                            (id.0, format!("{}-{at}-{sub}", id.1)),
                                                            block,
                                                            style,
                                                            window,
                                                            cx,
                                                        )
                                                    })
                                                    .collect::<Vec<_>>(),
                                            ),
                                    )
                            })
                            .collect::<Vec<_>>(),
                    )
                    .into_any_element()
            }
            Block::Rule => div()
                .border_t_1()
                .border_color(colors.border)
                .into_any_element(),
            Block::Quote { kind, body: inner } => {
                let (frame, column) = quote_frame(format!("markdown-{}-quote", id.1), *kind, style);
                frame
                    .child(
                        column.children(
                            inner
                                .iter()
                                .enumerate()
                                .map(|(at, block)| {
                                    self.nested_keyed(
                                        ix,
                                        units,
                                        (id.0, format!("{}-quote-{at}", id.1)),
                                        block,
                                        style,
                                        window,
                                        cx,
                                    )
                                })
                                .collect::<Vec<_>>(),
                        ),
                    )
                    .into_any_element()
            }
            Block::Table {
                aligns,
                head,
                rows,
                repeated_head,
            } => {
                let repeated = *repeated_head;
                let cell =
                    |this: &Self, inline: &Inline, row: usize, column: usize, header: bool| {
                        this.table_cell(
                            ix,
                            units,
                            inline,
                            column,
                            aligns,
                            repeated,
                            header,
                            &format!("nested-{}-{row}-{column}", id.1),
                            format!("markdown-nested-cell-{}-{row}-{column}", id.1),
                            colors.fg_muted,
                            rhythm,
                        )
                    };
                // Same body size and line height as prose, so a nested table
                // is not larger than the text around it.
                let mut table = div()
                    .flex()
                    .flex_col()
                    .text_size(px(body))
                    .line_height(rhythm.line())
                    .rounded(radius)
                    .border_1()
                    .border_color(colors.border)
                    .overflow_hidden();
                table = table.child(
                    div().flex().children(
                        head.iter()
                            .enumerate()
                            .map(|(column, inline)| cell(self, inline, 0, column, true))
                            .collect::<Vec<_>>(),
                    ),
                );
                for (row, cells) in rows.iter().enumerate() {
                    table = table.child(
                        div()
                            .flex()
                            .border_t_1()
                            .border_color(colors.border)
                            .children(
                                cells
                                    .iter()
                                    .enumerate()
                                    .map(|(column, inline)| {
                                        cell(self, inline, row + 1, column, false)
                                    })
                                    .collect::<Vec<_>>(),
                            ),
                    );
                }
                table.into_any_element()
            }
            Block::Footnote { label, body: inner } => div()
                .flex()
                .gap_2()
                .text_size(gpui::px(body))
                .text_color(colors.fg_muted)
                .child(div().flex_none().child(format!("[{label}]")))
                .child(
                    div().flex_1().flex().flex_col().children(
                        inner
                            .iter()
                            .enumerate()
                            .map(|(at, block)| {
                                self.nested_keyed(
                                    ix,
                                    units,
                                    (id.0, format!("{}-fn-{at}", id.1)),
                                    block,
                                    style,
                                    window,
                                    cx,
                                )
                            })
                            .collect::<Vec<_>>(),
                    ),
                )
                .into_any_element(),
            Block::Heading(level, inline) => {
                // A nested heading keeps its selectable formatting and link
                // ranges; only its size follows the heading level.
                let view = self.paragraph_unit(
                    gpui::ElementId::Name(format!("reader-nested-{}-{}", id.0, id.1).into()),
                    inline,
                    self.next_unit(ix, units),
                );
                heading_unit(ix, *level, view, colors, rhythm, true)
            }
            Block::ImageRow(pictures) => self.picture_row(ix, units, pictures),
            Block::Details {
                id: disclosure_id,
                summary,
                default_open,
                body,
            } => self.details_block(
                ix,
                units,
                *disclosure_id,
                summary,
                *default_open,
                body,
                style,
                window,
                cx,
            ),
            Block::Centered(blocks) => div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(rhythm.block())
                .children(blocks.iter().enumerate().map(|(at, block)| {
                    self.nested(
                        ix,
                        units,
                        ("center", format!("{ix}-{at}")),
                        block,
                        style,
                        window,
                        cx,
                    )
                }))
                .into_any_element(),
            Block::Image { url, hints, .. } => self.picture_block(ix, url, *hints),
            Block::Math { tex, .. } => {
                let _ = self.next_unit(ix, units);
                div()
                    .font_family(style.mono.clone())
                    .text_size(style.sm)
                    .text_color(colors.fg_muted)
                    .child(crate::ui::script_runs::styled_code(tex.clone(), []))
                    .into_any_element()
            }
            Block::Html(text) => {
                if !text.is_empty() {
                    let _ = self.next_unit(ix, units);
                }
                div()
                    .font_family(style.mono.clone())
                    .text_size(style.sm)
                    .text_color(colors.fg_subtle)
                    .child(crate::ui::script_runs::styled_code(text.clone(), []))
                    .into_any_element()
            }
        }
    }
}

impl MarkdownView {
    /// One table cell: its text runs and any pictures it keeps inline.
    ///
    /// A cell registers one document unit per piece (see [`ast::cell_parts`]),
    /// exactly as `DocText` registered them, so selection, links and copy keep
    /// working through a cell that also shows images. `presentation` marks the
    /// repeated header of a virtualized chunk: it paints the same pieces but
    /// takes no part in offset hit testing.
    #[allow(clippy::too_many_arguments)]
    fn table_cell(
        &self,
        ix: usize,
        units: &std::cell::Cell<usize>,
        cell: &Inline,
        column: usize,
        aligns: &[Align],
        repeated: bool,
        header: bool,
        key: &str,
        selector: String,
        muted: gpui::Hsla,
        rhythm: Rhythm,
    ) -> AnyElement {
        let align = table_align(aligns, column);
        let presentation = repeated && header;
        let content = if cell.cell_images.is_empty() {
            // A cell without pictures draws exactly as it always has: one
            // shaped paragraph, aligned per column.
            if presentation {
                let _ = self.next_unit(ix, units);
                div().child(cell.text.clone()).into_any_element()
            } else {
                self.paragraph_unit(
                    gpui::ElementId::Name(format!("reader-{key}-0").into()),
                    cell,
                    self.next_unit(ix, units),
                )
                .align(align)
                .into_any_element()
            }
        } else {
            // A cell with pictures stacks them with its text runs in reading
            // order. Each piece keeps the cell's full inner width, so a
            // picture shrinks to a narrow cell and keeps its aspect ratio
            // instead of being clipped or stretching the column.
            let mut content = div().flex().flex_col().gap_1().w_full().min_w_0();
            content = match align {
                TextAlign::Center => content.items_center(),
                TextAlign::Right => content.items_end(),
                TextAlign::Left => content.items_start(),
            };
            let mut pending = Vec::new();
            let mut visible_children = 0usize;
            let parts = ast::cell_parts(cell);
            for (at, part) in parts.iter().enumerate() {
                match part.image {
                    Some(image) => {
                        // `DocText` registered one unit per piece, in this
                        // order, so the cursor advances once per piece either
                        // way; a picture's unit is its alt text, so copying
                        // keeps the description while the cell paints pixels.
                        let unit = self.next_unit(ix, units);
                        let link = image.link.clone();
                        let (url, hints) = image.url.select(self.image_environment, image.hints);
                        let Some(picture) =
                            self.cell_picture(ix, url, hints, format!("{key}-picture-{at}"))
                        else {
                            // Pending demand stays invisible and adds no cell
                            // row; the board still has the request and remeasures
                            // this block when the picture lands.
                            if let Some(demand) = self.pending_picture(url, hints, visible_children)
                            {
                                pending.push(demand);
                            }
                            continue;
                        };
                        let drawable = self
                            .picture_visibility(url)
                            .is_some_and(|(board, key)| board.borrow().is_ready(&key));
                        let mut frame = div()
                            .w_full()
                            .min_w_0()
                            .flex()
                            .when(align == TextAlign::Center, |row| row.justify_center())
                            .when(align == TextAlign::Right, |row| row.justify_end())
                            .child(picture);
                        // Only a picture that really navigates is a pointer
                        // target, and never while a selection gesture owns it.
                        let navigates = !self.dragging
                            && link
                                .as_deref()
                                .is_some_and(|url| self.link_is_interactive(url));
                        if navigates {
                            frame = frame.cursor(CursorStyle::PointingHand);
                        }
                        if !presentation && drawable {
                            // The painted picture is the hit target for its own
                            // document unit, so a selection drag starts here
                            // instead of at document offset 0.
                            let hits = self.picture_hits.clone();
                            let range = unit.1.clone();
                            let link = link.clone();
                            frame = frame.on_children_prepainted(move |bounds, _, _| {
                                if let Some(bounds) = bounds.first().copied() {
                                    hits.borrow_mut().insert(
                                        unit.0,
                                        PictureHit {
                                            bounds,
                                            range: range.clone(),
                                            link: link.clone(),
                                        },
                                    );
                                }
                            });
                        }
                        content = content.child(frame.into_any_element());
                    }
                    None => {
                        // One unit per text run, in the same order `DocText`
                        // registered them. A repeated chunk header is
                        // presentation only: it consumes its unit to keep the
                        // cursor in step but stays out of offset hit testing.
                        let unit = self.next_unit(ix, units);
                        let piece = cell.slice(part.range.clone());
                        content = content.child(div().w_full().min_w_0().child(if presentation {
                            div().child(piece.text).into_any_element()
                        } else {
                            self.paragraph_unit(
                                gpui::ElementId::Name(format!("reader-{key}-{at}").into()),
                                &piece,
                                unit,
                            )
                            .align(align)
                            .into_any_element()
                        }));
                    }
                }
                visible_children += 1;
            }
            images::pending_container(content, self.image_board.clone(), pending)
        };
        let (cell_x, cell_y) = rhythm.cell_padding();
        let mut cell = div()
            .debug_selector(move || selector)
            .flex_1()
            .min_w_0()
            .px(cell_x)
            .py(cell_y)
            .child(content);
        if header {
            cell = cell.font_weight(gpui::FontWeight::MEDIUM).text_color(muted);
        }
        cell.into_any_element()
    }

    /// One picture inside a table cell, sized within the cell.
    ///
    /// It draws through the same picture presenter as every other picture.
    /// `None` means nothing is drawn: still loading, failed/refused,
    /// unavailable or released after eviction. Alt text stays in the copy
    /// model; ready sizing and measured geometry survive resource eviction.
    fn cell_picture(
        &self,
        ix: usize,
        url: &str,
        hints: ImageHints,
        key: String,
    ) -> Option<AnyElement> {
        let state = match (&self.image_board, &self.resource_context) {
            (Some(board), Some(context)) => match images::resolve_target(url, context) {
                Ok(target) => board.borrow_mut().want(ix, target),
                Err(failure) => ImageState::Failed(failure),
            },
            _ => ImageState::Unavailable,
        };
        if !state.is_ready() {
            return None;
        }
        let element = images::image_element(
            gpui::ElementId::Name(format!("reader-{key}").into()),
            format!("markdown-{key}"),
            &state,
            hints,
            format!("markdown-{key}-frame"),
        );
        Some(images::painted_when_visible(
            element,
            self.picture_visibility(url),
            hints,
        ))
    }

    /// One picture row. Alt text remains in the document/copy model while
    /// non-ready picture UI stays silent.
    fn picture_row(
        &self,
        ix: usize,
        units: &std::cell::Cell<usize>,
        pictures: &[(String, PictureSource, ImageHints)],
    ) -> AnyElement {
        let mut pending = Vec::new();
        let mut visible_children = 0usize;
        let content = div()
            .debug_selector(move || format!("markdown-picture-row-{ix}"))
            .max_w_full()
            .flex()
            .flex_wrap()
            .items_center()
            .when(
                self.parsed
                    .blocks
                    .get(ix)
                    .is_some_and(|block| matches!(block, Block::Centered(_))),
                |row| row.justify_center(),
            )
            .gap_1()
            .children(
                pictures
                    .iter()
                    .enumerate()
                    .filter_map(|(at, (alt, url, hints))| {
                        if !alt.is_empty() {
                            let _ = self.next_unit(ix, units);
                        }
                        // Every non-ready picture is dropped from the row, so it
                        // cannot claim its own gap or keep an empty box. The
                        // shared presenter already reports only pixels.
                        let (url, hints) = url.select(self.image_environment, *hints);
                        let Some(picture) = self.picture_unit(ix, url, hints) else {
                            if let Some(demand) = self.pending_picture(url, hints, visible_children)
                            {
                                pending.push(demand);
                            }
                            return None;
                        };
                        visible_children += 1;
                        // Different pictures in one paragraph must keep independent element IDs.
                        Some(
                            div()
                                .debug_selector(move || {
                                    format!("markdown-inline-picture-{ix}-{at}")
                                })
                                .id(gpui::ElementId::Name(
                                    format!("picture-row-{ix}-{at}").into(),
                                ))
                                .child(picture),
                        )
                    }),
            );
        images::pending_container(content, self.image_board.clone(), pending)
    }

    fn pending_picture(
        &self,
        url: &str,
        hints: ImageHints,
        position: usize,
    ) -> Option<images::PendingDemand> {
        let (board, key) = self.picture_visibility(url)?;
        if board.borrow().has_layout_geometry(&key) {
            return None;
        }
        Some((key, hints, position))
    }
    fn picture_block(&self, ix: usize, source: &PictureSource, hints: ImageHints) -> AnyElement {
        let (url, hints) = source.select(self.image_environment, hints);
        self.picture_unit(ix, url, hints).unwrap_or_else(|| {
            let pending = self.pending_picture(url, hints, 0).into_iter().collect();
            images::pending_container(div().w_full(), self.image_board.clone(), pending)
        })
    }

    /// The board and source key a picture's animation visibility belongs to.
    fn picture_visibility(
        &self,
        url: &str,
    ) -> Option<(Rc<RefCell<ImageBoard>>, crate::content::images::ImageKey)> {
        self.image_board.clone().zip(
            self.resource_context
                .as_ref()
                .and_then(|context| images::resolve_target(url, context).ok())
                .map(|target| target.key()),
        )
    }

    /// Whether a picture source is on screen right now.
    ///
    /// Only `Ready` paints. Loading/unrequested, failed/refused, unavailable
    /// and released pictures all render nothing, so a block made only of them
    /// must not keep its image padding or an empty row around them.
    fn picture_has_geometry(&self, url: &str) -> bool {
        let Some(board) = self.image_board.as_ref() else {
            // Without a board no picture can paint.
            return false;
        };
        let Some(context) = self.resource_context.as_ref() else {
            return false;
        };
        match images::resolve_target(url, context) {
            Ok(target) => board.borrow().has_layout_geometry(&target.key()),
            Err(_) => false,
        }
    }

    /// A block whose pictures are all invisible contributes no image row.
    fn only_hidden_images(&self, block: &Block) -> bool {
        let hidden = |url: &PictureSource, hints| {
            let (url, _) = url.select(self.image_environment, hints);
            !self.picture_has_geometry(url)
        };
        match block {
            Block::Image { url, hints, .. } => hidden(url, *hints),
            Block::ImageRow(pictures) => {
                !pictures.is_empty() && pictures.iter().all(|(_, url, hints)| hidden(url, *hints))
            }
            Block::Centered(body) => {
                !body.is_empty() && body.iter().all(|block| self.only_hidden_images(block))
            }
            _ => false,
        }
    }

    /// One picture block: real pixels when ready, nothing at all otherwise.
    ///
    /// `None` means the picture contributes no element of its own: still
    /// loading/unrequested, failed/refused, unavailable or released. Demand is
    /// still registered through `want`, so the state machine, budgets,
    /// cancellation and remeasurement are unchanged; only the visuals are
    /// omitted, and alt text stays in the copy model.
    fn picture_unit(&self, ix: usize, url: &str, hints: ImageHints) -> Option<AnyElement> {
        let state = match (&self.image_board, &self.resource_context) {
            (Some(board), Some(context)) => match images::resolve_target(url, context) {
                Ok(target) => board.borrow_mut().want(ix, target),
                Err(failure) => ImageState::Failed(failure),
            },
            _ => ImageState::Unavailable,
        };
        if !state.is_ready() {
            return None;
        }
        let picture = images::image_element(
            gpui::ElementId::Name(format!("reader-picture-{ix}-{url}").into()),
            images::image_selector(ix),
            &state,
            hints,
            images::frame_selector(ix),
        );
        Some(images::painted_when_visible(
            picture,
            self.picture_visibility(url),
            hints,
        ))
    }

    /// A paragraph drawn from one unit of the document model.
    ///
    /// The paragraph paints the document's selection, registers its real
    /// layout for pointer mapping, and keeps a key unique per nesting path.
    fn paragraph_unit(
        &self,
        key: gpui::ElementId,
        inline: &Inline,
        unit: (usize, std::ops::Range<usize>),
    ) -> ParagraphView {
        let (index, doc) = unit;
        // Laid out this frame: it may take part in hit testing.
        self.visible_units.borrow_mut().insert(index);
        self.paragraph_ranges
            .borrow_mut()
            .insert(index, doc.clone());
        let layout = self
            .paragraphs
            .borrow_mut()
            .entry(index)
            .or_insert_with(|| Rc::new(RefCell::new(LocalLayout::default())))
            .clone();
        let centered = self
            .doctext
            .unit(index)
            .and_then(|unit| self.parsed.blocks.get(unit.block))
            .is_some_and(|block| matches!(block, Block::Centered(_)));
        // Only links that actually navigate may claim the pointer; a refused
        // scheme keeps its link styling but stays inert.
        let links = self
            .doctext
            .unit(index)
            .map(|unit| {
                unit.links
                    .iter()
                    .filter(|(_, url)| self.link_is_interactive(url))
                    .map(|(range, _)| range.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        ParagraphView::new(key, inline.clone(), doc, self.selection(), layout)
            .link_ranges(links, !self.dragging)
            .on_work_reference(self.on_link.clone())
            .align(if centered {
                TextAlign::Center
            } else {
                TextAlign::Left
            })
    }

    /// One code fence, shared by the top level and nested containers.
    ///
    /// Only an explicitly supported language gets syntax colours; an unlabelled
    /// or unknown fence stays plain preformatted text. Bytes, spaces and hard
    /// line breaks are never rewritten, and a long row is not wrapped: the
    /// fence scrolls horizontally through the shared bar instead.
    #[allow(clippy::too_many_arguments)]
    fn code_block(
        &self,
        ix: usize,
        unit: (usize, std::ops::Range<usize>),
        language: Option<&str>,
        text: &str,
        nested: bool,
        style: NestedStyle<'_>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let NestedStyle {
            colors,
            rhythm,
            mono,
            radius,
            sm,
            xs,
        } = style;
        let body = rhythm.body();
        let unit_index = unit.0;
        let styles = language
            .and_then(ely_core::forms::syntax_fenced)
            .map_or_else(Vec::new, |syntax| {
                ely_core::forms::code_highlights_with(text, syntax, cx)
            });
        let highlights = styles.into_iter().map(|(range, highlight)| {
            let mut style = gpui::HighlightStyle {
                color: Some(highlight.color),
                font_weight: highlight.weight,
                font_style: highlight.italic.then_some(gpui::FontStyle::Italic),
                background_color: highlight.background,
                ..gpui::HighlightStyle::default()
            };
            if highlight.strike {
                style.strikethrough = Some(gpui::StrikethroughStyle {
                    thickness: gpui::px(1.0),
                    color: Some(highlight.color),
                });
            }
            (range, style)
        });
        // A code block is selectable like prose: its own unit range, real glyph
        // layout, and the document's selection drawn over it. No padding is
        // inserted into the copied bytes.
        let code_inline = Inline {
            text: text.to_string(),
            styles: Vec::new(),
            links: Vec::new(),
            cell_images: Vec::new(),
        };
        let handle = self
            .code_scrolls
            .borrow_mut()
            .entry(unit_index)
            .or_default()
            .clone();
        let paragraph = self
            .paragraph_unit(
                gpui::ElementId::Name(format!("reader-code-{unit_index}").into()),
                &code_inline,
                unit,
            )
            .code(highlights.collect())
            .nowrap();
        let (block_selector, language_selector, text_selector, scroll_selector) = if nested {
            (
                format!("markdown-nested-code-block-{unit_index}"),
                format!("markdown-nested-code-language-{unit_index}"),
                format!("markdown-nested-code-text-{unit_index}"),
                format!("markdown-nested-code-scroll-{unit_index}"),
            )
        } else {
            (
                format!("markdown-code-block-{ix}"),
                format!("markdown-code-language-{ix}"),
                format!("markdown-code-text-{ix}"),
                format!("markdown-code-scroll-{ix}"),
            )
        };
        let bar = if self.code_bar_block == Some(unit_index) {
            let this = cx.entity().downgrade();
            let owner = cx.entity_id();
            let target = handle.clone();
            let scrolls = self.code_scrolls.clone();
            crate::ui::scroll::Bar {
                target: &target,
                id: crate::ui::scroll::BarId {
                    owner,
                    name: "markdown-code-scrollbar",
                    axis: Axis::Horizontal,
                },
                placement: crate::ui::scroll::Placement::overlay(1.5, 8.0),
                style: crate::ui::scroll::Style::DEFAULT,
                opacity: self.code_bar_opacity,
                on_drag: std::rc::Rc::new(move |axis, active, _window, cx| {
                    let _ = this.update(cx, |view, cx| {
                        let handle = scrolls.borrow().get(&unit_index).cloned();
                        if let Some(handle) = handle {
                            view.code_bars.drag(
                                &handle,
                                axis,
                                active,
                                view.now_ms(),
                                view.reduced_motion(cx),
                            );
                        }
                        cx.notify();
                    });
                }),
            }
            .render(cx)
        } else {
            div().into_any_element()
        };
        let (cell_x, _) = rhythm.cell_padding();
        let (pad_x, pad_top, pad_bottom) = if nested {
            (rhythm.code_padding(), px(body * 0.4), px(body * 0.4))
        } else {
            (cell_x, px(body * 0.5), rhythm.code_padding())
        };
        div()
            .id(gpui::ElementId::Name(
                format!("reader-code-block-{unit_index}").into(),
            ))
            .debug_selector(move || block_selector)
            .flex()
            .flex_col()
            .rounded(radius)
            .bg(colors.sunken)
            .px(pad_x)
            .pt(pad_top)
            .pb(pad_bottom)
            .font_family(mono.clone())
            .text_size(if nested { px(body) } else { sm })
            .text_color(colors.syntax.variable)
            .on_hover(cx.listener(move |view, hovered, _, cx| {
                view.hover_code(unit_index, *hovered, cx);
            }))
            .when_some(language.map(str::to_string), |block, language| {
                block.child(
                    div()
                        .debug_selector(move || language_selector)
                        .mb_1()
                        .relative()
                        .top(gpui::px(-6.0))
                        .text_size(xs)
                        .text_color(colors.fg_subtle)
                        .child(crate::ui::script_runs::styled_code(language, [])),
                )
            })
            .child(
                // The scroll viewport is exactly as wide as the fence. Only
                // the preformatted content inside scrolls; the language label
                // and the shared bar stay put.
                div()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .child(
                        div()
                            .id(gpui::ElementId::Name(
                                format!("reader-code-scroll-{unit_index}").into(),
                            ))
                            .debug_selector(move || scroll_selector)
                            .w_full()
                            .min_w_0()
                            .overflow_x_scroll()
                            .restrict_scroll_to_axis()
                            .track_scroll(&handle)
                            .flex()
                            .flex_col()
                            .items_start()
                            .child(div().debug_selector(move || text_selector).child(paragraph)),
                    )
                    .child(bar),
            )
            .into_any_element()
    }

    /// Whether a Markdown address really navigates.
    ///
    /// The cursor uses the same resolution the press path uses, so a refused
    /// scheme never looks clickable. Without a repository context the document
    /// cannot resolve addresses, and every link counts as interactive.
    fn link_is_interactive(&self, url: &str) -> bool {
        match &self.resource_context {
            Some(context) => !matches!(
                super::super::links::resolve(url, context),
                super::super::links::LinkTarget::Refused { .. }
            ),
            None => true,
        }
    }

    /// The next unit of block `ix`: its global unit index and document range.
    fn next_unit(
        &self,
        ix: usize,
        cursor: &std::cell::Cell<usize>,
    ) -> (usize, std::ops::Range<usize>) {
        let at = cursor.get();
        cursor.set(at + 1);
        // The global index already addresses the unit directly, so a wide
        // table does not rescan every preceding cell.
        let global = self.doctext.unit_index(ix, at);
        let range = global
            .and_then(|index| self.doctext.unit(index))
            .map(|unit| unit.at.clone())
            .unwrap_or(0..0);
        (global.unwrap_or(usize::MAX), range)
    }
}

/// Collects each `Block::Details`'s `default_open` flag indexed by its `id`.
fn collect_disclosure_defaults(blocks: &[Block]) -> Vec<bool> {
    fn walk(blocks: &[Block], out: &mut Vec<bool>) {
        for block in blocks {
            match block {
                Block::Details {
                    id,
                    default_open,
                    body,
                    ..
                } => {
                    if out.len() <= *id {
                        out.resize(*id + 1, false);
                    }
                    out[*id] = *default_open;
                    walk(body, out);
                }
                Block::Quote { body, .. }
                | Block::Footnote { body, .. }
                | Block::Centered(body) => walk(body, out),
                Block::List { items, .. } => {
                    for (_, item_blocks) in items {
                        walk(item_blocks, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(blocks, &mut out);
    out
}

/// Split only over-large containers into several virtualized blocks. A list
/// keeps its own numbering by carrying the original first number and index.
/// The text alignment a table column asks for.
fn table_align(aligns: &[Align], column: usize) -> TextAlign {
    match aligns.get(column) {
        Some(Align::Right) => TextAlign::Right,
        Some(Align::Center) => TextAlign::Center,
        _ => TextAlign::Left,
    }
}

fn flatten(blocks: Vec<Block>) -> Vec<Block> {
    let mut out = Vec::with_capacity(blocks.len());
    for block in blocks {
        match block {
            Block::Centered(body) => {
                // Centering is presentation, not one unbounded virtual-list row.
                for child in flatten(body) {
                    if matches!(child, Block::Centered(_)) {
                        out.push(child);
                    } else {
                        out.push(Block::Centered(vec![child]));
                    }
                }
            }
            Block::List {
                start,
                items,
                tight,
            } if items.len() > LAZY_CHILDREN => {
                for (chunk, group) in items.chunks(LAZY_CHILDREN).enumerate() {
                    let first = chunk * LAZY_CHILDREN;
                    out.push(Block::List {
                        // Numbering continues across the split rows.
                        start: start.map(|first_number| first_number + first as u64),
                        items: group.to_vec(),
                        tight,
                    });
                }
            }
            Block::Table {
                aligns, head, rows, ..
            } if rows.len() > LAZY_CHILDREN => {
                for (chunk, group) in rows.chunks(LAZY_CHILDREN).enumerate() {
                    out.push(Block::Table {
                        aligns: aligns.clone(),
                        // The header repeats on each virtual row, as a table
                        // header does on a long printed page. Only the first
                        // chunk owns the real header for copying.
                        head: head.clone(),
                        rows: group.to_vec(),
                        repeated_head: chunk > 0,
                    });
                }
            }
            other => out.push(other),
        }
    }
    out
}

impl MarkdownView {
    /// Natural height: every block in one column, so the element reports the
    /// document's full height and the host's scroll container scrolls it.
    ///
    /// Nothing about the document changes: the same `item()` builds each block,
    /// so selection units, links, code, tables and pictures behave exactly as in
    /// the virtualized viewport. Only the sizing differs.
    fn render_flow(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.tick_code_bar(window, cx);
        let flush = self.layout.is_flush();
        let horizontal = if flush {
            gpui::px(0.0)
        } else {
            window.rem_size() * 0.5
        };
        self.visible_units.borrow_mut().clear();
        self.picture_hits.borrow_mut().clear();
        let blocks = self.parsed.blocks.len();
        let mut column = div().flex().flex_col().w_full().min_w_0();
        for ix in 0..blocks {
            column = column.child(self.item(ix, window, cx));
        }
        div()
            .id("reader-markdown")
            .debug_selector(|| "reader-markdown".to_string())
            .track_focus(&self.focus)
            .key_context("ReaderMarkdown")
            .relative()
            .w_full()
            .min_w_0()
            // Flow is a section of the host's page: the host owns the background, so the
            // document paints none and the surrounding section shows through. Code fences,
            // inline code and quotes keep their own semantic fills.
            .px(horizontal)
            .when(!flush, |root| root.py_3())
            .child(column)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                    view.pointer = event.position;
                    view.pressed_point = event.position;
                    view.motion.cancel();
                    window.focus(&view.focus, cx);
                    match view.hit_at_live(event.position) {
                        Some(hit) => {
                            if !event.modifiers.shift {
                                view.anchor_block = view.block_of(hit.start);
                            }
                            view.press(hit.at, event.modifiers.shift, hit.link, window, cx)
                        }
                        None => {
                            view.anchor = 0;
                            view.head = 0;
                            view.dragging = true;
                            view.pressed_link = None;
                            cx.notify();
                        }
                    }
                }),
            )
            .on_drag(SelectDrag, |_, _, _, cx| cx.new(|_| EmptyView))
            .on_drag_move(cx.listener(
                move |view, event: &gpui::DragMoveEvent<SelectDrag>, _, cx| {
                    if !view.dragging {
                        return;
                    }
                    let position = event.event.position;
                    if let Some(hit) = view.hit_at_live(position) {
                        view.extend(hit.at, cx);
                    } else {
                        view.extend(view.edge_offset(position), cx);
                    }
                },
            ))
            .on_mouse_move(cx.listener(|view, event: &gpui::MouseMoveEvent, _, cx| {
                view.pointer = event.position;
                if view.dragging && event.pressed_button == Some(MouseButton::Left) {
                    if view.moved_past_click_threshold(event.position) {
                        if let Some(hit) = view.hit_at_live(event.position) {
                            view.extend(hit.at, cx);
                        } else {
                            view.extend(view.edge_offset(event.position), cx);
                        }
                    }
                } else {
                    view.hover(event.position, cx);
                }
            }))
            .on_hover(cx.listener(|view, hovered: &bool, _, cx| {
                if !*hovered {
                    view.leave(cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |view, event: &gpui::MouseUpEvent, window, cx| {
                    view.pointer = event.position;
                    view.end_drag(cx);
                    view.settle_code_bar(cx);
                    view.click(window, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, event: &gpui::MouseUpEvent, _, cx| {
                    view.pointer = event.position;
                    view.pressed_link = None;
                    view.pressed_disclosure = None;
                    view.end_drag(cx);
                    if view.settle_code_bar(cx) {
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, _, cx| {
                let keystroke = &event.keystroke;
                if !keystroke.modifiers.secondary(cx) {
                    return;
                }
                match keystroke.key.as_str() {
                    "a" => {
                        view.select_all(cx);
                        cx.stop_propagation();
                    }
                    "c" if view.copy(cx) => cx.stop_propagation(),
                    _ => {}
                }
            }))
            .into_any_element()
    }
}

impl Render for MarkdownView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let environment = ImageEnvironment {
            dark: cx.theme().is_dark(),
            viewport: window.viewport_size().width.into(),
            scale: window.scale_factor(),
        };
        if self.image_environment != environment {
            self.image_environment = environment;
            if !self.layout.is_flow() {
                self.list.remeasure();
            }
        }
        if self.layout.is_flow() {
            return self.render_flow(window, cx);
        }
        self.tick_code_bar(window, cx);
        let colors = cx.theme().colors.clone();
        let repository_layout = self.layout == crate::ui::reader::MarkdownLayout::Repository;
        let horizontal = window.rem_size() * 0.5
            + if repository_layout {
                gpui::px(4.0)
            } else {
                gpui::px(0.0)
            };
        // A new frame: only paragraphs and pictures laid out below are
        // hit-testable.
        self.visible_units.borrow_mut().clear();
        self.picture_hits.borrow_mut().clear();
        let list = list(
            self.list.clone(),
            cx.processor(|view: &mut Self, ix: usize, window: &mut Window, cx| {
                view.item(ix, window, cx)
            }),
        )
        // Content insets belong to real first/last item measurements (see item).
        .size_full();
        // Pointer positions inside a visible paragraph map through that
        // paragraph's real layout to document offsets; positions on blank
        // reader space (padding, gaps, after the last block) clear selection.
        // Hit testing reads the live maps inside each event: the list's layout
        // callback can register new paragraphs after `render()` builds these
        // closures, and those units must be clickable immediately.
        div()
            .id("reader-markdown")
            .debug_selector(|| "reader-markdown".to_string())
            .track_focus(&self.focus)
            .key_context("ReaderMarkdown")
            .relative()
            .size_full()
            .min_h_0()
            .bg(colors.surface)
            .px(horizontal)
            .when(!repository_layout, |root| root.py_3())
            .child(list)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                    view.pointer = event.position;
                    view.pressed_point = event.position;
                    view.motion.cancel();
                    window.focus(&view.focus, cx);
                    let hit = view.hit_at_live(event.position);
                    match hit {
                        Some(hit) => {
                            if !event.modifiers.shift {
                                view.anchor_block = view.block_of(hit.start);
                            }
                            view.press(hit.at, event.modifiers.shift, hit.link, window, cx)
                        }
                        // Blank space anywhere in the reading area starts a
                        // fresh gesture and drops the previous selection.
                        None => {
                            view.anchor = 0;
                            view.head = 0;
                            view.dragging = true;
                            view.pressed_link = None;
                            cx.notify();
                        }
                    }
                }),
            )
            // A drag started in the reading area keeps receiving moves even
            // when the pointer leaves this element, so selection can cross
            // blocks and the viewport. `on_drag_move` is the capture-phase
            // channel gpui provides for exactly this (see the scrollbar).
            .on_drag(SelectDrag, |_, _, _, cx| cx.new(|_| EmptyView))
            .on_drag_move(cx.listener(
                move |view, event: &gpui::DragMoveEvent<SelectDrag>, _, cx| {
                    if !view.dragging {
                        return;
                    }
                    let position = event.event.position;
                    if let Some(hit) = view.hit_at_live(position) {
                        view.extend(hit.at, cx);
                    } else {
                        view.extend(view.edge_offset(position), cx);
                    }
                },
            ))
            .on_mouse_move(cx.listener(|view, event: &gpui::MouseMoveEvent, _, cx| {
                view.pointer = event.position;
                if view.dragging && event.pressed_button == Some(MouseButton::Left) {
                    if view.moved_past_click_threshold(event.position) {
                        if let Some(hit) = view.hit_at_live(event.position) {
                            view.extend(hit.at, cx);
                        } else {
                            view.extend(view.edge_offset(event.position), cx);
                        }
                    }
                } else {
                    view.hover(event.position, cx);
                }
            }))
            .on_hover(cx.listener(|view, hovered: &bool, _, cx| {
                if !*hovered {
                    view.leave(cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |view, event: &gpui::MouseUpEvent, window, cx| {
                    view.pointer = event.position;
                    view.end_drag(cx);
                    view.settle_code_bar(cx);
                    view.click(window, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, event: &gpui::MouseUpEvent, _, cx| {
                    view.pointer = event.position;
                    view.pressed_link = None;
                    view.pressed_disclosure = None;
                    view.end_drag(cx);
                    if view.settle_code_bar(cx) {
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, _, cx| {
                let keystroke = &event.keystroke;
                if !keystroke.modifiers.secondary(cx) {
                    return;
                }
                match keystroke.key.as_str() {
                    "a" => {
                        view.select_all(cx);
                        cx.stop_propagation();
                    }
                    "c" if view.copy(cx) => cx.stop_propagation(),
                    _ => {}
                }
            }))
            .into_any_element()
    }
}

/// One list column: items share the marker style and the policy gap.
fn list_column(rhythm: Rhythm, item_gap: Pixels) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(item_gap)
        // The marker and the item text share one text style, so a bullet's
        // line box no longer sets the row height on its own.
        .text_size(px(rhythm.body()))
        .line_height(rhythm.line())
}

/// Gap between the blocks of one list item.
///
/// A tight item's blocks are its text plus a nested list, which GitHub glues
/// together; a loose item's extra paragraphs get the normal block gap.
fn item_inner_gap(tight: bool, rhythm: Rhythm) -> Pixels {
    if tight { Pixels::ZERO } else { rhythm.block() }
}

/// One heading, shared by the top-level list and nested containers.
///
/// Primer: sizes 2 / 1.5 / 1.25 / 1 / 0.875 / 0.85em, weight 600, condensed
/// line height, `h1`/`h2` underlined with `padding-bottom: 0.3em`, and `h6`
/// in the muted colour.
fn heading_unit(
    ix: usize,
    level: u8,
    view: ParagraphView,
    colors: &ely_core::theme::Palette,
    rhythm: Rhythm,
    nested: bool,
) -> AnyElement {
    let body = rhythm.body();
    let size = body * rhythm.heading_scale(level);
    let mut heading = div()
        .debug_selector(move || format!("markdown-heading-{ix}"))
        .text_size(px(size))
        .line_height(relative(rhythm.heading_line()))
        .font_weight(rhythm.heading_weight())
        .text_color(if level == 6 {
            colors.fg_muted
        } else {
            colors.fg
        })
        .child(view);
    if !nested && rhythm.heading_rule(level) {
        heading = heading
            .pb(px(size * 0.3))
            .border_b_1()
            .border_color(colors.border);
    }
    heading.into_any_element()
}

/// The shared quote/callout frame: `(outer, body column)`.
///
/// A plain blockquote stays neutral (muted text, neutral bar). A GitHub alert
/// gets its kind's tinted fill, accent bar, and an icon + title row in the
/// accent colour. Both paths use this one policy, so a nested callout looks
/// exactly like a top-level one.
fn quote_frame(
    selector: String,
    kind: Option<AlertKind>,
    style: NestedStyle<'_>,
) -> (gpui::Div, gpui::Div) {
    let rhythm = style.rhythm;
    let colors = style.colors;
    let column = div().flex().flex_col().gap(rhythm.block());
    let frame = div()
        .debug_selector({
            let selector = selector.clone();
            move || selector.clone()
        })
        .flex()
        .flex_col()
        .pl(rhythm.quote_inset())
        .pr(rhythm.quote_inset() * 0.5)
        .border_l(rhythm.quote_bar());
    match kind {
        Some(kind) => {
            let alert = rhythm::alert_style(kind, colors);
            let title = div()
                .debug_selector({
                    let selector = format!("{selector}-title");
                    move || selector.clone()
                })
                .flex()
                .items_center()
                .gap(px(rhythm.body() * 0.4))
                .text_color(alert.accent)
                .font_weight(rhythm.heading_weight())
                .child(Icon::new(alert.icon).size(IconSize::Sm).color(alert.accent))
                .child(kind.title());
            (
                frame
                    .py(rhythm.quote_padding_y())
                    .rounded(style.radius)
                    .bg(alert.fill)
                    .border_color(alert.accent)
                    .text_color(colors.fg),
                column.child(title),
            )
        }
        None => (
            frame
                .py(px(rhythm.body() * 0.15))
                .border_color(colors.border)
                .text_color(colors.fg_muted),
            column,
        ),
    }
}

#[cfg(test)]
mod review_tests {
    use super::item_marker;

    #[test]
    fn every_nesting_level_uses_the_same_item_marker() {
        assert_eq!(item_marker(Some(3), None, 0), "3.");
        assert_eq!(item_marker(Some(3), None, 2), "5.");
        assert_eq!(item_marker(None, Some(false), 0), "☐");
        assert_eq!(item_marker(None, Some(true), 0), "☑");
        assert_eq!(item_marker(None, None, 0), "•");
    }
}
