use gpui::{
    Div, Hsla, InteractiveElement, ParentElement, Styled, div, linear_color_stop, linear_gradient,
    px, relative,
};

pub(crate) const NODE_LANE_WIDTH: f32 = 32.;
pub(crate) const EVENT_NODE_SIZE: f32 = 24.;
pub(crate) const RAIL_WIDTH: f32 = 2.;

const FADE_LENGTH: f32 = 12.;
const TINT_OPACITY: f32 = 0.75;

pub(crate) fn segment(
    selector: String,
    neutral: Hsla,
    top_tint: Option<Hsla>,
    bottom_tint: Option<Hsla>,
) -> Div {
    // When two nodes share a short segment, both fades reach neutral before they meet.
    let fade_height = relative(if top_tint.is_some() && bottom_tint.is_some() {
        0.5
    } else {
        1.
    });
    let tint = |fill: Hsla| neutral.blend(fill.opacity(TINT_OPACITY));
    let fade = |selector: String, top, bottom| {
        div()
            .debug_selector(move || selector.clone())
            .absolute()
            .left_0()
            .w_full()
            .h(fade_height)
            .max_h(px(FADE_LENGTH))
            .bg(linear_gradient(
                180.,
                linear_color_stop(top, 0.),
                linear_color_stop(bottom, 1.),
            ))
    };
    let top =
        top_tint.map(|fill| fade(format!("{selector}-fade-top"), tint(fill), neutral).top_0());
    let bottom = bottom_tint
        .map(|fill| fade(format!("{selector}-fade-bottom"), neutral, tint(fill)).bottom_0());
    div()
        .debug_selector(move || selector.clone())
        .absolute()
        .left(px((NODE_LANE_WIDTH - RAIL_WIDTH) / 2.))
        .w(px(RAIL_WIDTH))
        .bg(neutral)
        .children(top)
        .children(bottom)
}
