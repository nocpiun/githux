//! One smooth selection background painted behind the right workspace sidebar's tree rows.
//!
//! Mirrors `crate::ui::sidebar_active`: left-press previews the target row, effective activation
//! glides the shared background using the same critically-tuned damped oscillator, while the
//! 2px active indicator jumps immediately on the frame the active tab changes. Honors reduced
//! motion by snapping directly to the target row.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui::{
    AnyElement, App, BorderStyle, Bounds, ClickEvent, ContentMask, DispatchPhase, Div, Edges, Hsla,
    InteractiveElement, IntoElement, MouseButton, MouseExitEvent, MouseMoveEvent, Pixels,
    ScrollHandle, Stateful, StatefulInteractiveElement, Styled, Window, canvas, point, px, size,
    transparent_black,
};

use crate::{
    ui::{geometry::RIGHT_SIDEBAR_PADDING, sidebar_active::Spring},
    workspace::TabId,
};

type Rect = Bounds<Pixels>;
type Measurement = (TabId, Rect);

#[derive(Clone, Copy, PartialEq)]
struct Viewport {
    bounds: Rect,
    offset: Pixels,
}

#[derive(Clone, Copy)]
struct Press {
    item: TabId,
    selected: Option<TabId>,
    canceled: bool,
}

struct Frame {
    target: Measurement,
    viewport: Viewport,
    scale: f32,
    top: Spring,
    height: Spring,
    now: u64,
    painted: Rect,
}

#[derive(Clone, Default)]
pub(crate) struct RightSidebarActive {
    previous: Rc<RefCell<Option<Frame>>>,
    press: Rc<Cell<Option<Press>>>,
}

impl RightSidebarActive {
    pub fn reset(&self) {
        self.previous.borrow_mut().take();
        self.cancel_press();
    }

    pub fn cancel_press(&self) {
        if let Some(press) = self.press.get() {
            self.cancel(press.item);
        }
    }

    #[cfg(test)]
    pub fn painted_bounds(&self) -> Option<Bounds<Pixels>> {
        self.previous.borrow().as_ref().map(|frame| frame.painted)
    }

    fn cancel(&self, item: TabId) -> bool {
        let Some(mut press) = self
            .press
            .get()
            .filter(|press| press.item == item && !press.canceled)
        else {
            return false;
        };
        press.canceled = true;
        self.press.set(Some(press));
        true
    }

    pub fn measure(&self, selected: Option<TabId>) -> Measurements {
        if self
            .press
            .get()
            .is_some_and(|press| press.selected != selected)
        {
            self.cancel_press();
        }
        Measurements {
            selected,
            preview: self
                .press
                .get()
                .filter(|press| !press.canceled)
                .map(|press| press.item),
            previous: self.previous.borrow().as_ref().map(|frame| frame.target.0),
            rows: Rc::default(),
        }
    }

    fn bind_row(
        &self,
        row: Stateful<Div>,
        item: TabId,
        selected: Option<TabId>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let down = self.press.clone();
        let up = self.press.clone();
        let click = self.press.clone();
        row.on_mouse_down(MouseButton::Left, move |_, window, _| {
            window.prevent_default();
            down.set(Some(Press {
                item,
                selected,
                canceled: false,
            }));
            window.refresh();
        })
        .on_mouse_up_out(MouseButton::Left, move |_, window, _| {
            if up.get().is_some_and(|press| press.item == item) {
                up.set(None);
                window.refresh();
            }
        })
        .on_click(move |event, window, cx| {
            let press = click.take();
            if matches!(event, ClickEvent::Mouse(_))
                && press.is_some_and(|press| press.item == item && press.canceled)
            {
                window.refresh();
                return;
            }
            window.refresh();
            run(window, cx);
        })
    }

    pub fn layer(&self, measurements: Measurements, style: LayerStyle) -> AnyElement {
        let previous = self.previous.clone();
        let motion = self.clone();
        canvas(
            |_, _, _| {},
            move |layer_bounds, _, window, _| {
                let rows = measurements.rows.borrow();
                let mut previous = previous.borrow_mut();
                let prior = previous.take();
                let viewport = Viewport {
                    bounds: style.scroll.bounds(),
                    offset: style.scroll.offset().y,
                };
                let mask = window.content_mask().bounds.intersect(&layer_bounds);
                let clip = mask.intersect(&viewport.bounds);
                let visible = |(_, bounds): &Measurement| has_area(clip.intersect(bounds));
                let preview = rows.preview.filter(|(_, bounds)| {
                    let hit_bounds = clip.intersect(bounds);
                    has_area(hit_bounds) && hit_bounds.contains(&window.mouse_position())
                });
                if let Some((item, bounds)) = preview {
                    let hit_bounds = clip.intersect(&bounds);
                    let leave = motion.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                        if phase == DispatchPhase::Capture
                            && (event.pressed_button != Some(MouseButton::Left)
                                || !hit_bounds.contains(&event.position))
                            && leave.cancel(item)
                        {
                            window.refresh();
                        }
                    });
                    let leave = motion.clone();
                    window.on_mouse_event(move |_: &MouseExitEvent, phase, window, _| {
                        if phase == DispatchPhase::Capture && leave.cancel(item) {
                            window.refresh();
                        }
                    });
                } else if let Some(item) = measurements.preview {
                    motion.cancel(item);
                }
                let Some(target @ (_, bounds)) = preview.or_else(|| rows.selected.filter(visible))
                else {
                    return;
                };

                let scale = window.scale_factor();
                let mut frame = prior
                    .filter(|prior| {
                        !style.reduced
                            && prior.scale == scale
                            && rows.previous == Some(prior.target)
                            && prior.viewport == viewport
                    })
                    .unwrap_or_else(|| Frame {
                        target,
                        viewport,
                        scale,
                        top: Spring::at(bounds.top()),
                        height: Spring::at(bounds.size.height),
                        now: style.now,
                        painted: bounds,
                    });
                if frame.target == target {
                    let elapsed = style.now.saturating_sub(frame.now) as f32 / 1000.0;
                    frame.top.step(bounds.top(), elapsed);
                    frame.height.step(bounds.size.height, elapsed);
                }
                let moving =
                    !frame.top.settled(bounds.top()) || !frame.height.settled(bounds.size.height);
                let painted = Bounds::new(
                    point(bounds.left(), px(frame.top.position)),
                    size(bounds.size.width, px(frame.height.position)),
                );
                if has_area(clip.intersect(&painted)) {
                    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                        window.paint_quad(gpui::quad(
                            painted,
                            style.radius,
                            style.color,
                            Edges::default(),
                            transparent_black(),
                            BorderStyle::Solid,
                        ));
                    });
                }
                if moving {
                    window.request_animation_frame();
                }
                frame.target = target;
                frame.viewport = viewport;
                frame.now = style.now;
                frame.painted = painted;
                *previous = Some(frame);
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }
}

pub(crate) struct LayerStyle {
    pub scroll: ScrollHandle,
    pub radius: Pixels,
    pub reduced: bool,
    pub now: u64,
    pub color: Hsla,
}

#[derive(Default)]
struct Rows {
    selected: Option<Measurement>,
    preview: Option<Measurement>,
    previous: Option<Measurement>,
}

pub(crate) struct Measurements {
    selected: Option<TabId>,
    preview: Option<TabId>,
    previous: Option<TabId>,
    rows: Rc<RefCell<Rows>>,
}

pub(crate) struct RowSelection<'a> {
    pub motion: &'a RightSidebarActive,
    pub measurements: &'a Measurements,
    pub item: TabId,
}

impl RowSelection<'_> {
    pub fn active(&self) -> bool {
        self.measurements.selected == Some(self.item)
    }

    pub fn with_hover(&self, row: Stateful<Div>, fill: Hsla, foreground: Hsla) -> Stateful<Div> {
        if self.active() {
            return row;
        }
        let preview = self.measurements.preview == Some(self.item);
        row.hover(move |style| {
            let style = style.text_color(foreground);
            if preview { style } else { style.bg(fill) }
        })
    }

    pub fn probe(&self) -> Option<AnyElement> {
        self.measurements.probe(self.item)
    }

    pub fn bind(
        &self,
        row: Stateful<Div>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        self.motion
            .bind_row(row, self.item, self.measurements.selected, run)
    }
}

impl Measurements {
    fn probe(&self, item: TabId) -> Option<AnyElement> {
        let selected = self.selected == Some(item);
        let preview = self.preview == Some(item);
        let previous = self.previous == Some(item);
        if !selected && !preview && !previous {
            return None;
        }
        let rows = self.rows.clone();
        Some(
            canvas(
                move |bounds, _, _| {
                    let mut rows = rows.borrow_mut();
                    let measurement = Some((item, bounds));
                    if selected {
                        rows.selected = measurement;
                    }
                    if preview {
                        rows.preview = measurement;
                    }
                    if previous {
                        rows.previous = measurement;
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(RIGHT_SIDEBAR_PADDING))
            .right(px(RIGHT_SIDEBAR_PADDING))
            .into_any_element(),
        )
    }
}

fn has_area(bounds: Rect) -> bool {
    bounds.size.width > Pixels::ZERO && bounds.size.height > Pixels::ZERO
}
