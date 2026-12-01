use ely_core::theme::{ActiveTheme, TextSize};
use gpui::{
    App, Div, InteractiveElement, ParentElement, Role, SharedString, Stateful,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};

use crate::domain::reactions::{Reaction, Reactions};

fn presentation(kind: Reaction) -> (&'static str, &'static str, &'static str) {
    match kind {
        Reaction::ThumbsUp => ("thumbs-up", "👍", "Thumbs up"),
        Reaction::ThumbsDown => ("thumbs-down", "👎", "Thumbs down"),
        Reaction::Laugh => ("laugh", "😄", "Laugh"),
        Reaction::Hooray => ("hooray", "🎉", "Hooray"),
        Reaction::Confused => ("confused", "😕", "Confused"),
        Reaction::Heart => ("heart", "❤️", "Heart"),
        Reaction::Rocket => ("rocket", "🚀", "Rocket"),
        Reaction::Eyes => ("eyes", "👀", "Eyes"),
    }
}

pub(super) fn render(owner: &str, reactions: &Reactions, cx: &App) -> Option<Stateful<Div>> {
    let mut visible = reactions.iter().filter(|(_, count)| **count > 0).peekable();
    visible.peek()?;
    let theme = cx.theme();
    let id = format!("{owner}-reactions");
    Some(
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .role(Role::List)
            .aria_label("Reactions")
            .mt_2()
            .flex()
            .flex_wrap()
            .gap_1()
            .children(visible.map(|(&kind, count)| {
                let (name, glyph, label) = presentation(kind);
                let id = format!("{owner}-reaction-{name}");
                let count_id = format!("{owner}-reaction-{name}-count");
                let emoji_id = format!("{owner}-reaction-{name}-emoji");
                div()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .role(Role::ListItem)
                    .aria_label(format!("{label}: {count}"))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    // 4 logical px above and below on the shared line box. The earlier 2px
                    // still let the capsule read as tight around the emoji; the extra 2px
                    // per side only grows every capsule by the same height.
                    .py(px(4.0))
                    .rounded_full()
                    .border_1()
                    .border_color(theme.colors.border)
                    .px_2()
                    // Vertical padding and one shared line box keep the emoji
                    // and the count centred together, so the capsule border
                    // never hugs the glyph. The height is the same for every
                    // reaction; only a larger count widens the pill.
                    .line_height(theme.text_size(TextSize::Xs) * 1.4)
                    .text_size(theme.text_size(TextSize::Xs))
                    .text_color(theme.colors.fg_muted)
                    .child(
                        div()
                            .debug_selector(move || emoji_id.clone())
                            .when(cfg!(target_os = "windows"), |emoji| {
                                emoji.font_family("Segoe UI Emoji")
                            })
                            .child(glyph),
                    )
                    .child(
                        div()
                            .debug_selector(move || count_id.clone())
                            .child(count.to_string()),
                    )
            })),
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ely_core::theme::{Mode, Palette, Theme};
    use gpui::{
        Bounds, Context, IntoElement, ParentElement, Pixels, Quad, Render, TestAppContext,
        VisualTestContext, Window, div, px, size,
    };

    use super::*;
    use crate::domain::reactions::{Reaction, Reactions};

    struct Probe {
        reactions: Reactions,
        width: f32,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(self.width))
                .font_family(cx.theme().font_family.clone())
                .children(super::render("probe", &self.reactions, cx))
        }
    }

    fn bounds(cx: &mut VisualTestContext, selector: String) -> Bounds<Pixels> {
        let selector: &'static str = Box::leak(selector.into_boxed_str());
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"))
    }

    fn pill(cx: &mut VisualTestContext, name: &str) -> Bounds<Pixels> {
        bounds(cx, format!("probe-reaction-{name}"))
    }

    fn emoji(cx: &mut VisualTestContext, name: &str) -> Bounds<Pixels> {
        bounds(cx, format!("probe-reaction-{name}-emoji"))
    }

    fn count(cx: &mut VisualTestContext, name: &str) -> Bounds<Pixels> {
        bounds(cx, format!("probe-reaction-{name}-count"))
    }

    /// The pill's own border quad, matched by its painted bounds.
    fn border_quad(window: &Window, bounds: Bounds<Pixels>) -> Quad {
        let scale = window.scale_factor();
        let expected = bounds.scale(scale);
        let close = |a: f32, b: f32| (a - b).abs() <= 1.5 * scale;
        window
            .painted_quads()
            .into_iter()
            .rev()
            .find(|quad| {
                close(quad.bounds.left().0, expected.left().0)
                    && close(quad.bounds.top().0, expected.top().0)
                    && close(quad.bounds.size.width.0, expected.size.width.0)
                    && close(quad.bounds.size.height.0, expected.size.height.0)
                    && quad.border_widths.top.0 > 0.0
                    && quad.border_color.a > 0.0
            })
            .unwrap_or_else(|| panic!("no border quad for pill bounds {bounds:?}"))
    }

    fn harness(
        cx: &mut TestAppContext,
        mode: Mode,
        palette: Palette,
        reactions: Reactions,
        width: f32,
    ) -> &mut VisualTestContext {
        cx.update(|cx| {
            Theme::set_palette(mode, Some(palette), cx);
            Theme::set_mode_now(mode, cx);
        });
        let (_, cx) = cx.add_window_view(|_, _| Probe { reactions, width });
        cx.simulate_resize(size(px(width), px(400.0)));
        cx.run_until_parked();
        cx
    }

    fn small_reactions() -> Reactions {
        let mut reactions = BTreeMap::new();
        for (kind, count) in [
            (Reaction::ThumbsUp, 3),
            (Reaction::Heart, 12),
            (Reaction::Rocket, 18446744073709551615),
        ] {
            reactions.insert(kind, count);
        }
        reactions
    }

    fn assert_pill_geometry(
        cx: &mut VisualTestContext,
        name: &str,
        expected_height: Option<Pixels>,
    ) {
        let pill = pill(cx, name);
        let emoji = emoji(cx, name);
        let count = count(cx, name);
        if let Some(height) = expected_height {
            assert_eq!(
                pill.size.height, height,
                "{name}: every reaction shares one capsule height"
            );
        }
        assert!(
            emoji.size.width > px(0.0) && count.size.width > px(0.0),
            "{name}: the emoji and count both take space"
        );
        // One 1px border plus the 8px side inset keeps both children clear of
        // the outline.
        assert!(
            emoji.left() - pill.left() >= px(8.0),
            "{name}: emoji must sit inside the left border: pill={pill:?}, emoji={emoji:?}"
        );
        assert!(
            pill.right() - count.right() >= px(8.0),
            "{name}: count must sit inside the right border: pill={pill:?}, count={count:?}"
        );
        // One 1px border plus 4px vertical padding on each side.
        for (label, child) in [("emoji", emoji), ("count", count)] {
            let above = child.top() - pill.top();
            let below = pill.bottom() - child.bottom();
            assert!(
                (above - px(5.0)).abs() <= px(0.5),
                "{name}: {label} must keep the 1px border plus 4px vertical inset above: pill={pill:?}, {label}={child:?}"
            );
            assert!(
                (below - px(5.0)).abs() <= px(0.5),
                "{name}: {label} must keep the 1px border plus 4px vertical inset below: pill={pill:?}, {label}={child:?}"
            );
            assert!(
                (child.center().y - pill.center().y).abs() <= px(0.5),
                "{name}: {label} must be centred in the capsule: pill={pill:?}, {label}={child:?}"
            );
        }
        assert!(
            count.left() - emoji.right() >= px(3.0),
            "{name}: emoji and count keep the shared gap: emoji={emoji:?}, count={count:?}"
        );

        let border = cx.update(|window, cx| {
            let border = border_quad(window, pill);
            let expected = cx.theme().colors.border;
            assert_eq!(
                border.border_color, expected,
                "{name}: the pill border keeps the theme border colour"
            );
            let scale = window.scale_factor();
            assert!(
                (border.border_widths.top.0 - scale).abs() <= scale,
                "{name}: the pill keeps a 1px border: {:?}",
                border.border_widths
            );
            border
        });
        let half = border.bounds.size.height.0 / 2.0;
        for radius in [
            border.corner_radii.top_left,
            border.corner_radii.top_right,
            border.corner_radii.bottom_left,
            border.corner_radii.bottom_right,
        ] {
            assert!(
                radius.0 >= half - 1.0,
                "{name}: every corner stays fully rounded: {radius:?}, half={half}"
            );
        }
    }

    #[gpui::test]
    fn reaction_pills_centre_emoji_and_count_and_wrap_large_counts_in_both_palettes(
        cx: &mut TestAppContext,
    ) {
        cx.update(ely_core::init_for_tests);
        // Dark uses the shipped Geek Neutral palette; light uses Ely's.
        for (mode, palette) in [
            (Mode::Dark, crate::app::theme::geek_neutral()),
            (Mode::Light, Palette::light(false)),
        ] {
            let mut reactions = small_reactions();
            reactions.insert(Reaction::ThumbsDown, 1);
            reactions.insert(Reaction::Laugh, 2);
            reactions.insert(Reaction::Hooray, 4);
            // A narrow host forces the longest pill onto its own wrapped row.
            let cx = harness(cx, mode, palette, reactions, 210.0);
            let first = pill(cx, "thumbs-up");
            let height = first.size.height;
            for name in ["thumbs-up", "heart", "rocket"] {
                assert_pill_geometry(cx, name, Some(height));
            }
            let long = pill(cx, "rocket");
            assert!(
                long.size.width > height * 3.0,
                "a large count widens the same-height pill instead of enlarging it: {long:?}"
            );
            assert!(
                long.right() <= px(210.0),
                "a wrapped long pill stays inside its host: {long:?}"
            );
            assert!(
                long.top() > first.top(),
                "larger counts wrap as whole pills: first={first:?}, long={long:?}"
            );
            for name in ["thumbs-down", "laugh", "hooray"] {
                assert_pill_geometry(cx, name, Some(height));
            }
        }
    }
}
