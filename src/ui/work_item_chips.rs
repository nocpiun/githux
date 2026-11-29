//! Shared work-item reading presentation: state chips, theme-adapted GitHub label chips,
//! keyboard-accessible metadata links, and aligned Markdown/comment cards.
//!
//! Used by both Issue detail and PR Conversation (and reusable by work-item lists) so status
//! semantics, label legibility and card geometry stay consistent across light and dark themes.

use std::rc::Rc;

use ely_core::{
    data_display::Tone,
    primitives::{FocusRing, Icon, IconName},
    theme::{ActiveTheme, ControlSize, IconSize, Radius, TextSize},
};
use gpui::{
    AnyElement, App, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    Modifiers, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
    hsla, px, rgb,
};

use crate::domain::{
    issue_detail::{IssueState, IssueStateReason},
    pr_conversation::State as PullRequestState,
};
use crate::ui::{badge::Badge, reader::ReaderView, tooltip::ui_tooltip};

/// Shared reading column width used by Issue detail and PR Conversation.
pub(crate) const DETAIL_COLUMN_MAX_WIDTH: f32 = 920.0;

/// Callback invoked when a metadata link is activated by click or keyboard.
pub(crate) type LinkCallback = Rc<dyn Fn(&mut Window, &mut App)>;

/// Semantic visual category for a work-item state chip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StateVisual {
    Open,
    Completed,
    Closed,
    Merged,
    Draft,
    NotPlanned,
    Unknown,
}

/// Accessible presentation for an Issue or Pull Request state chip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StateChipSpec {
    pub icon: IconName,
    pub label: SharedString,
    pub aria_label: SharedString,
    pub visual: StateVisual,
}

/// Map an Issue's state and optional state reason to an accessible state chip.
///
/// Unknown states remain unknown instead of collapsing into Open or Closed.
pub(crate) fn issue_state_chip(
    state: &IssueState,
    reason: Option<&IssueStateReason>,
) -> StateChipSpec {
    match (state, reason) {
        (IssueState::Open, _) => StateChipSpec {
            icon: IconName::CircleDot,
            label: "Open".into(),
            aria_label: "Issue status: Open".into(),
            visual: StateVisual::Open,
        },
        (IssueState::Closed, Some(IssueStateReason::Completed)) => StateChipSpec {
            icon: IconName::CircleCheck,
            label: "Closed · Completed".into(),
            aria_label: "Issue status: Closed as completed".into(),
            visual: StateVisual::Completed,
        },
        (IssueState::Closed, Some(IssueStateReason::NotPlanned)) => StateChipSpec {
            icon: IconName::Ban,
            label: "Closed · Not planned".into(),
            aria_label: "Issue status: Closed as not planned".into(),
            visual: StateVisual::NotPlanned,
        },
        (IssueState::Closed, Some(IssueStateReason::Duplicate)) => StateChipSpec {
            icon: IconName::Ban,
            label: "Closed · Duplicate".into(),
            aria_label: "Issue status: Closed as duplicate".into(),
            visual: StateVisual::NotPlanned,
        },
        (IssueState::Closed, _) => StateChipSpec {
            icon: IconName::CircleCheck,
            label: "Closed".into(),
            aria_label: "Issue status: Closed".into(),
            visual: StateVisual::Completed,
        },
        (IssueState::Unknown(raw), _) => {
            let trimmed = raw.trim();
            let label = if trimmed.is_empty() {
                "Unknown".to_string()
            } else {
                trimmed.to_string()
            };
            StateChipSpec {
                icon: IconName::CircleHelp,
                aria_label: format!("Issue status: {label}").into(),
                label: label.into(),
                visual: StateVisual::Unknown,
            }
        }
    }
}

/// Map a Pull Request's state and draft flag to an accessible state chip.
///
/// Unknown states remain unknown instead of collapsing into Open or Closed.
pub(crate) fn pull_request_state_chip(state: PullRequestState, draft: bool) -> StateChipSpec {
    match state {
        PullRequestState::Open if draft => StateChipSpec {
            icon: IconName::GitPullRequestDraft,
            label: "Draft".into(),
            aria_label: "Pull request status: Draft".into(),
            visual: StateVisual::Draft,
        },
        PullRequestState::Open => StateChipSpec {
            icon: IconName::GitPullRequest,
            label: "Open".into(),
            aria_label: "Pull request status: Open".into(),
            visual: StateVisual::Open,
        },
        PullRequestState::Merged => StateChipSpec {
            icon: IconName::GitMerge,
            label: "Merged".into(),
            aria_label: "Pull request status: Merged".into(),
            visual: StateVisual::Merged,
        },
        PullRequestState::Closed => StateChipSpec {
            icon: IconName::GitPullRequestClosed,
            label: "Closed".into(),
            aria_label: "Pull request status: Closed".into(),
            visual: StateVisual::Closed,
        },
        PullRequestState::Unknown => StateChipSpec {
            icon: IconName::CircleHelp,
            label: "Unknown".into(),
            aria_label: "Pull request status: Unknown".into(),
            visual: StateVisual::Unknown,
        },
    }
}

/// Render an accessible state pill with icon, text and semantic tint.
pub(crate) fn render_state_chip(
    spec: &StateChipSpec,
    selector: &'static str,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let colors = &theme.colors;
    let (ink, fill, border) = match spec.visual {
        StateVisual::Open => (
            colors.success,
            colors.success.opacity(0.14),
            colors.success.opacity(0.32),
        ),
        StateVisual::Completed | StateVisual::Merged => (
            colors.accent,
            colors.accent.opacity(0.14),
            colors.accent.opacity(0.32),
        ),
        StateVisual::Closed => (
            colors.danger,
            colors.danger.opacity(0.14),
            colors.danger.opacity(0.32),
        ),
        StateVisual::Draft | StateVisual::NotPlanned | StateVisual::Unknown => {
            (colors.fg_muted, colors.hover, colors.border)
        }
    };
    let height = theme.control_height(ControlSize::Sm) * 0.85;
    div()
        .id(selector)
        .debug_selector(move || selector.to_string())
        .aria_label(spec.aria_label.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .h(height)
        .px_2()
        .rounded_full()
        .border_1()
        .border_color(border)
        .bg(fill)
        .text_size(theme.text_size(TextSize::Xs))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .child(Icon::new(spec.icon).size(IconSize::Xs).color(ink))
        .child(spec.label.clone())
        .into_any_element()
}

/// Computed theme-safe colors for one GitHub label chip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LabelColors {
    pub bg: Hsla,
    pub border: Hsla,
    pub fg: Hsla,
}

/// Parse a 6-digit GitHub hex color (`"d73a4a"` or `"#d73a4a"`).
pub(crate) fn parse_github_hex(raw: &str) -> Option<(u8, u8, u8)> {
    let trimmed = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if trimmed.len() != 6 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&trimmed[0..2], 16).ok()?;
    let g = u8::from_str_radix(&trimmed[2..4], 16).ok()?;
    let b = u8::from_str_radix(&trimmed[4..6], 16).ok()?;
    Some((r, g, b))
}

/// Derive legible background, border and foreground colors for a GitHub label hex in either theme.
///
/// The foreground lightness is adjusted along the label's hue so WCAG AA contrast (>= 4.5:1)
/// holds against the composited chip background over `surface`.
pub(crate) fn label_chip_colors(
    hex: Option<&str>,
    is_dark: bool,
    surface: Hsla,
    fallback_bg: Hsla,
    fallback_border: Hsla,
    fallback_fg: Hsla,
) -> LabelColors {
    let Some((r, g, b)) = hex.and_then(parse_github_hex) else {
        return LabelColors {
            bg: fallback_bg,
            border: fallback_border,
            fg: fallback_fg,
        };
    };
    let source: Hsla = rgb(((r as u32) << 16) | ((g as u32) << 8) | (b as u32)).into();
    let achromatic = source.s < 0.08;
    let hue = source.h;
    let sat = if achromatic {
        0.0
    } else {
        source.s.clamp(0.28, 0.85)
    };

    let (bg, border, mut fg_l) = if is_dark {
        let bg = hsla(hue, sat, if achromatic { 0.50 } else { 0.55 }, 0.16);
        let border = hsla(hue, sat, if achromatic { 0.56 } else { 0.62 }, 0.38);
        (bg, border, 0.78_f32)
    } else {
        let bg = hsla(hue, sat, if achromatic { 0.52 } else { 0.50 }, 0.14);
        let border = hsla(hue, sat, if achromatic { 0.45 } else { 0.44 }, 0.34);
        (bg, border, 0.30_f32)
    };

    let fg_sat = if achromatic {
        0.0
    } else if is_dark {
        sat.clamp(0.25, 0.82)
    } else {
        sat.clamp(0.30, 0.88)
    };
    let composited_bg = composite_over(bg, surface);
    let mut fg = hsla(hue, fg_sat, fg_l, 1.0);
    for _ in 0..16 {
        if wcag_contrast_ratio(fg, composited_bg) >= 4.5 {
            break;
        }
        if is_dark {
            fg_l = (fg_l + 0.03).min(0.98);
        } else {
            fg_l = (fg_l - 0.03).max(0.05);
        }
        fg = hsla(hue, fg_sat, fg_l, 1.0);
    }

    LabelColors { bg, border, fg }
}

/// Render a readable GitHub label pill using the label's hex hue adapted to the active theme.
pub(crate) fn render_label_chip(
    id: impl Into<SharedString>,
    name: &str,
    color: Option<&str>,
    description: Option<&str>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let colors = &theme.colors;
    let palette = label_chip_colors(
        color,
        theme.is_dark(),
        colors.surface,
        colors.hover,
        colors.border,
        colors.fg_muted,
    );
    let height = theme.control_height(ControlSize::Sm) * 0.78;
    let mut chip = div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .max_w(px(240.0))
        .h(height)
        .px_2()
        .rounded_full()
        .border_1()
        .border_color(palette.border)
        .bg(palette.bg)
        .text_size(theme.text_size(TextSize::Xs))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.fg)
        .child(div().min_w_0().truncate().child(name.to_string()));

    if let Some(desc) = description.map(str::trim).filter(|text| !text.is_empty()) {
        chip = chip.tooltip(ui_tooltip(desc.to_string()));
    }
    chip.into_any_element()
}

/// Keyboard- and pointer-accessible inline link for repository and author destinations.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_text_link(
    id: impl Into<SharedString>,
    selector: impl Into<String>,
    label: impl Into<SharedString>,
    aria_label: impl Into<SharedString>,
    color: Hsla,
    hover_color: Hsla,
    weight: FontWeight,
    on_activate: LinkCallback,
    cx: &App,
) -> AnyElement {
    let id: SharedString = id.into();
    let selector: String = selector.into();
    let on_click = on_activate.clone();
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .role(Role::Link)
        .aria_label(aria_label.into())
        .tab_index(0)
        .cursor_pointer()
        .rounded(cx.theme().radius(Radius::Sm))
        .focus_ring(cx)
        .font_weight(weight)
        .text_color(color)
        .hover(move |style| style.underline().text_color(hover_color))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            if !event.is_held
                && event.keystroke.modifiers == Modifiers::none()
                && matches!(event.keystroke.key.as_str(), "enter" | "space")
            {
                cx.stop_propagation();
                on_activate(window, cx);
            }
        })
        .child(label.into())
        .into_any_element()
}

/// Render a bordered Markdown description card without double horizontal/vertical padding.
///
/// `ReaderView` in `MarkdownLayout::Flow` already applies `0.5rem` horizontal padding (`px_2`)
/// and `0.75rem` vertical padding (`py_3`). Wrapping it in `px_2()` produces `1.0rem` (`px_4`)
/// total horizontal inset, matching comment headers and empty-state cards exactly.
pub(crate) fn render_markdown_card(
    selector: &'static str,
    empty_selector: &'static str,
    reader: Option<Entity<ReaderView>>,
    empty_text: &'static str,
    cx: &App,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let radius = cx.theme().radius(Radius::Md);
    let text_sm = cx.theme().text_size(TextSize::Sm);

    if let Some(reader) = reader {
        div()
            .debug_selector(move || selector.to_string())
            .w_full()
            .min_w_0()
            .px_2()
            .rounded(radius)
            .border_1()
            .border_color(colors.border)
            .child(reader)
            .into_any_element()
    } else {
        div()
            .debug_selector(move || empty_selector.to_string())
            .w_full()
            .px_4()
            .py_3()
            .rounded(radius)
            .border_1()
            .border_color(colors.border)
            .text_size(text_sm)
            .text_color(colors.fg_subtle)
            .italic()
            .child(empty_text)
            .into_any_element()
    }
}

/// Render a bordered comment card whose header (`px_4`) aligns with its Markdown body (`px_2` +
/// reader's internal `0.5rem` = `px_4`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_comment_card(
    id: u64,
    selector_prefix: &'static str,
    author_line: AnyElement,
    author_association: Option<&str>,
    reader: Option<Entity<ReaderView>>,
    empty_text: &'static str,
    cx: &App,
) -> AnyElement {
    let colors = &cx.theme().colors;
    let radius = cx.theme().radius(Radius::Md);
    let text_sm = cx.theme().text_size(TextSize::Sm);

    let mut header = div()
        .debug_selector(move || format!("{selector_prefix}-{id}-header"))
        .px_4()
        .py_2()
        .border_b_1()
        .border_color(colors.border)
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(author_line);

    if let Some(assoc) = author_association {
        header = header.child(Badge::new(format_author_association(assoc)).tone(Tone::Neutral));
    }

    let body: AnyElement = if let Some(reader) = reader {
        div()
            .debug_selector(move || format!("{selector_prefix}-{id}-body"))
            .w_full()
            .min_w_0()
            .px_2()
            .child(reader)
            .into_any_element()
    } else {
        div()
            .debug_selector(move || format!("{selector_prefix}-{id}-body"))
            .w_full()
            .px_4()
            .py_3()
            .text_size(text_sm)
            .text_color(colors.fg_subtle)
            .italic()
            .child(empty_text)
            .into_any_element()
    };

    div()
        .id((selector_prefix, id))
        .debug_selector(move || format!("{selector_prefix}-{id}"))
        .w_full()
        .min_w_0()
        .rounded(radius)
        .border_1()
        .border_color(colors.border)
        .flex()
        .flex_col()
        .child(header)
        .child(body)
        .into_any_element()
}

pub(crate) fn format_author_association(raw: &str) -> String {
    match raw.trim().to_ascii_uppercase().as_str() {
        "OWNER" => "Owner".into(),
        "MEMBER" => "Member".into(),
        "COLLABORATOR" => "Collaborator".into(),
        "CONTRIBUTOR" => "Contributor".into(),
        "FIRST_TIME_CONTRIBUTOR" => "First-time contributor".into(),
        "FIRST_TIMER" => "First-timer".into(),
        "MANNEQUIN" => "Mannequin".into(),
        other => other.to_string(),
    }
}

fn hsla_to_rgba(color: Hsla) -> (f32, f32, f32, f32) {
    let rgba = color.to_rgb();
    (rgba.r, rgba.g, rgba.b, rgba.a)
}

fn composite_over(fg: Hsla, bg: Hsla) -> Hsla {
    let (fr, fg_c, fb, fa) = hsla_to_rgba(fg);
    let (br, bg_c, bb, _) = hsla_to_rgba(bg);
    let r = fr * fa + br * (1.0 - fa);
    let g = fg_c * fa + bg_c * (1.0 - fa);
    let b = fb * fa + bb * (1.0 - fa);
    gpui::Rgba { r, g, b, a: 1.0 }.into()
}

fn linearize_channel(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.03928 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn relative_luminance(color: Hsla) -> f32 {
    let (r, g, b, _) = hsla_to_rgba(color);
    0.2126 * linearize_channel(r) + 0.7152 * linearize_channel(g) + 0.0722 * linearize_channel(b)
}

/// WCAG 2.1 contrast ratio between two opaque colors.
pub(crate) fn wcag_contrast_ratio(a: Hsla, b: Hsla) -> f32 {
    let l1 = relative_luminance(a);
    let l2 = relative_luminance(b);
    let (lighter, darker) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (lighter + 0.05) / (darker + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ely_core::theme::Palette;

    #[test]
    fn issue_state_chips_distinguish_completed_not_planned_and_unknown() {
        let open = issue_state_chip(&IssueState::Open, None);
        let completed = issue_state_chip(&IssueState::Closed, Some(&IssueStateReason::Completed));
        let not_planned =
            issue_state_chip(&IssueState::Closed, Some(&IssueStateReason::NotPlanned));
        let duplicate = issue_state_chip(&IssueState::Closed, Some(&IssueStateReason::Duplicate));
        let unknown = issue_state_chip(&IssueState::Unknown("archived".into()), None);
        let empty_unknown = issue_state_chip(&IssueState::Unknown(String::new()), None);

        assert_eq!(open.visual, StateVisual::Open);
        assert_eq!(open.icon, IconName::CircleDot);
        assert_eq!(completed.visual, StateVisual::Completed);
        assert_eq!(completed.icon, IconName::CircleCheck);
        assert_eq!(completed.label, "Closed · Completed");
        assert_eq!(not_planned.visual, StateVisual::NotPlanned);
        assert_eq!(not_planned.icon, IconName::Ban);
        assert_eq!(not_planned.label, "Closed · Not planned");
        assert_eq!(duplicate.label, "Closed · Duplicate");
        assert_ne!(completed.visual, not_planned.visual);
        assert_ne!(completed.icon, not_planned.icon);
        assert_eq!(unknown.visual, StateVisual::Unknown);
        assert_eq!(unknown.icon, IconName::CircleHelp);
        assert_eq!(unknown.label, "archived");
        assert_eq!(empty_unknown.label, "Unknown");
    }

    #[test]
    fn pr_state_chips_distinguish_open_draft_merged_closed_and_unknown() {
        let open = pull_request_state_chip(PullRequestState::Open, false);
        let draft = pull_request_state_chip(PullRequestState::Open, true);
        let merged = pull_request_state_chip(PullRequestState::Merged, false);
        let closed = pull_request_state_chip(PullRequestState::Closed, false);
        let unknown = pull_request_state_chip(PullRequestState::Unknown, false);

        assert_eq!(open.visual, StateVisual::Open);
        assert_eq!(open.icon, IconName::GitPullRequest);
        assert_eq!(draft.visual, StateVisual::Draft);
        assert_eq!(draft.icon, IconName::GitPullRequestDraft);
        assert_eq!(merged.visual, StateVisual::Merged);
        assert_eq!(merged.icon, IconName::GitMerge);
        assert_eq!(closed.visual, StateVisual::Closed);
        assert_eq!(closed.icon, IconName::GitPullRequestClosed);
        assert_eq!(unknown.visual, StateVisual::Unknown);
        assert_eq!(unknown.icon, IconName::CircleHelp);
        assert_eq!(unknown.label, "Unknown");

        let visuals = [
            open.visual,
            draft.visual,
            merged.visual,
            closed.visual,
            unknown.visual,
        ];
        for (i, v) in visuals.iter().enumerate() {
            for other in &visuals[i + 1..] {
                assert_ne!(v, other, "PR state visuals must be distinct");
            }
        }
    }

    #[test]
    fn github_label_colors_meet_wcag_aa_contrast_in_both_themes() {
        let hexes = [
            "000000", "ffffff", "cfd3d7", "fbca04", "d73a4a", "0e8a16", "0075ca", "5319e7",
            "e99695", "c5def5", "fef2c0", "1d76db", "#b60205", "0052cc",
        ];
        for (is_dark, palette) in [(false, Palette::light(false)), (true, Palette::dark(false))] {
            for hex in hexes {
                let colors = label_chip_colors(
                    Some(hex),
                    is_dark,
                    palette.surface,
                    palette.hover,
                    palette.border,
                    palette.fg_muted,
                );
                let bg = composite_over(colors.bg, palette.surface);
                let ratio = wcag_contrast_ratio(colors.fg, bg);
                assert!(
                    ratio >= 4.5,
                    "label #{hex} in dark={is_dark} had insufficient contrast {ratio:.2}"
                );
            }
            // Invalid or missing hex falls back cleanly to neutral tokens.
            let fallback = label_chip_colors(
                Some("not-a-color"),
                is_dark,
                palette.surface,
                palette.hover,
                palette.border,
                palette.fg_muted,
            );
            assert_eq!(fallback.bg, palette.hover);
            assert_eq!(fallback.fg, palette.fg_muted);
        }
    }
}
