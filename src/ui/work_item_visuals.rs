//! Shared GitHub state and label presentation for rows and detail views.

use ely_core::{
    primitives::{Icon, IconName},
    theme::{ActiveTheme, ControlSize, IconSize, TextSize},
};
use gpui::{
    AnyElement, App, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, PathBuilder,
    SharedString, StatefulInteractiveElement, Styled, canvas, div, hsla, point, px, rgb,
};

use crate::domain::{
    issue_detail::{IssueState, IssueStateReason, PlanningStatus, PlanningStatusKind},
    pr_conversation::State as PullRequestState,
};
use crate::ui::tooltip::ui_tooltip;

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
    /// Optional GitHub Issue planning status progress arc (`1` = Todo, `2` = In progress,
    /// `3` = In review). When `Some`, the rendered glyph paints an outer circle with an inner
    /// quarter/half/three-quarter arc instead of the fallback `IconName`.
    pub progress_quarters: Option<u8>,
    pub label: SharedString,
    pub aria_label: SharedString,
    pub visual: StateVisual,
}

impl StateChipSpec {
    pub(crate) fn glyph(&self, size: IconSize, colors: &ely_core::theme::Palette) -> AnyElement {
        self.glyph_with_color(size, state_ink(self.visual, colors))
    }

    pub(crate) fn glyph_with_color(&self, size: IconSize, color: Hsla) -> AnyElement {
        if let Some(quarters) = self.progress_quarters {
            return render_progress_ring(quarters, size, color);
        }
        Icon::new(self.icon)
            .size(size)
            .color(color)
            .into_any_element()
    }
}

/// Paint GitHub's planning status ring icon: an outer circle plus an inner progress arc
/// covering `quarters` quadrants clockwise from 12 o'clock (`1` = Todo, `2` = In progress,
/// `3` = In review).
pub(crate) fn render_progress_ring(quarters: u8, size: IconSize, color: Hsla) -> AnyElement {
    let side = match size {
        IconSize::Xs => px(12.0),
        IconSize::Sm => px(16.0),
        IconSize::Md => px(20.0),
        IconSize::Lg => px(24.0),
        IconSize::Xl => px(28.0),
        IconSize::Xxl => px(32.0),
    };
    let quarters = quarters.clamp(1, 3);
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let diameter = bounds.size.width.min(bounds.size.height);
            let center = bounds.center();
            let stroke = (diameter * 0.115).max(px(1.2));
            let outer_r = (diameter - stroke) * 0.44;
            let inner_r = outer_r * 0.56;

            let circle_steps = 28usize;
            let mut outer = PathBuilder::stroke(stroke);
            for step in 0..=circle_steps {
                let angle = (step as f32 / circle_steps as f32) * std::f32::consts::TAU;
                let pt = point(
                    center.x + outer_r * angle.cos(),
                    center.y + outer_r * angle.sin(),
                );
                if step == 0 {
                    outer.move_to(pt);
                } else {
                    outer.line_to(pt);
                }
            }
            outer.close();
            if let Ok(path) = outer.build() {
                window.paint_path(path, color);
            }

            let sweep = (quarters as f32) * std::f32::consts::FRAC_PI_2;
            let start = -std::f32::consts::FRAC_PI_2;
            let arc_steps = (quarters as usize) * 8;
            let mut inner = PathBuilder::stroke((stroke * 1.15).max(px(1.35)));
            for step in 0..=arc_steps {
                let angle = start + (step as f32 / arc_steps as f32) * sweep;
                let pt = point(
                    center.x + inner_r * angle.cos(),
                    center.y + inner_r * angle.sin(),
                );
                if step == 0 {
                    inner.move_to(pt);
                } else {
                    inner.line_to(pt);
                }
            }
            if let Ok(path) = inner.build() {
                window.paint_path(path, color);
            }
        },
    )
    .flex_none()
    .w(side)
    .h(side)
    .into_any_element()
}

fn issue_circle(path: &mut PathBuilder, center: gpui::Point<gpui::Pixels>, radius: gpui::Pixels) {
    let top = point(center.x, center.y - radius);
    let bottom = point(center.x, center.y + radius);
    let radii = point(radius, radius);
    path.move_to(top);
    path.arc_to(radii, px(0.0), false, true, bottom);
    path.arc_to(radii, px(0.0), false, true, top);
    path.close();
}

/// Draw repository Issue symbols on one 16px grid with a consistent outline and optical center.
pub(crate) fn render_issue_list_glyph(spec: &StateChipSpec, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let visual = spec.visual;
    if !matches!(
        visual,
        StateVisual::Open | StateVisual::Completed | StateVisual::NotPlanned
    ) && spec.icon != IconName::CircleX
    {
        return spec.glyph(IconSize::Sm, &theme.colors);
    }
    let ink = state_ink(visual, &theme.colors);
    let quarters = spec.progress_quarters;
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let center = bounds.center();
            let unit = bounds.size.width.min(bounds.size.height) / 16.0;
            let at = |x, y| point(center.x + unit * x, center.y + unit * y);
            let mut outline = PathBuilder::stroke(unit * 1.45);
            issue_circle(&mut outline, center, unit * 6.65);
            match (visual, quarters) {
                (StateVisual::Open, Some(quarters)) => {
                    let radius = unit * 3.75;
                    outline.move_to(at(0.0, -3.75));
                    for end in [at(3.75, 0.0), at(0.0, 3.75), at(-3.75, 0.0)]
                        .into_iter()
                        .take(usize::from(quarters))
                    {
                        outline.arc_to(point(radius, radius), px(0.0), false, true, end);
                    }
                }
                (StateVisual::Open, None) => {
                    let mut dot = PathBuilder::fill();
                    issue_circle(&mut dot, center, unit * 1.25);
                    if let Ok(path) = dot.build() {
                        window.paint_path(path, ink);
                    }
                }
                (StateVisual::Completed, _) => {
                    outline.move_to(at(-2.9, 0.05));
                    outline.line_to(at(-0.9, 2.0));
                    outline.line_to(at(3.1, -2.15));
                }
                (StateVisual::NotPlanned, _) => {
                    outline.move_to(at(-4.6, 4.6));
                    outline.line_to(at(4.6, -4.6));
                }
                _ => {
                    outline.move_to(at(-2.3, -2.3));
                    outline.line_to(at(2.3, 2.3));
                    outline.move_to(at(-2.3, 2.3));
                    outline.line_to(at(2.3, -2.3));
                }
            }
            if let Ok(path) = outline.build() {
                window.paint_path(path, ink);
            }
        },
    )
    .flex_none()
    .size(theme.icon_size(IconSize::Sm))
    .into_any_element()
}

/// Map a GitHub Issue's planning status (when present) or its fallback state + state reason
/// to an accessible state chip.
pub(crate) fn issue_planning_status_chip(
    state: &IssueState,
    reason: Option<&IssueStateReason>,
    status: Option<&PlanningStatus>,
) -> StateChipSpec {
    if let Some(status) = status {
        return planning_status_chip(status, Some(state), reason);
    }
    issue_state_chip(state, reason)
}

/// Map one GitHub Issue planning status option to its visual chip specification.
pub(crate) fn planning_status_chip(
    status: &PlanningStatus,
    fallback_state: Option<&IssueState>,
    fallback_reason: Option<&IssueStateReason>,
) -> StateChipSpec {
    let trimmed = status.name.trim();
    let label = if trimmed.is_empty() {
        "Unknown".to_string()
    } else {
        trimmed.to_string()
    };
    let aria_label: SharedString = format!("Issue status: {label}").into();
    match status.kind() {
        PlanningStatusKind::Backlog => StateChipSpec {
            icon: IconName::CircleDot,
            progress_quarters: None,
            label: label.into(),
            aria_label,
            visual: StateVisual::Open,
        },
        PlanningStatusKind::Todo => StateChipSpec {
            icon: IconName::CircleDot,
            progress_quarters: Some(1),
            label: label.into(),
            aria_label,
            visual: StateVisual::Open,
        },
        PlanningStatusKind::InProgress => StateChipSpec {
            icon: IconName::CircleDot,
            progress_quarters: Some(2),
            label: label.into(),
            aria_label,
            visual: StateVisual::Open,
        },
        PlanningStatusKind::InReview => StateChipSpec {
            icon: IconName::CircleDot,
            progress_quarters: Some(3),
            label: label.into(),
            aria_label,
            visual: StateVisual::Open,
        },
        PlanningStatusKind::Done => StateChipSpec {
            icon: IconName::CircleCheck,
            progress_quarters: None,
            label: label.into(),
            aria_label,
            visual: StateVisual::Completed,
        },
        PlanningStatusKind::NotPlanned | PlanningStatusKind::Duplicate => StateChipSpec {
            icon: IconName::Ban,
            progress_quarters: None,
            label: label.into(),
            aria_label,
            visual: StateVisual::NotPlanned,
        },
        PlanningStatusKind::Other => {
            let fallback = fallback_state.map(|state| issue_state_chip(state, fallback_reason));
            StateChipSpec {
                icon: fallback
                    .as_ref()
                    .map_or(IconName::CircleHelp, |spec| spec.icon),
                progress_quarters: None,
                label: label.into(),
                aria_label,
                visual: fallback
                    .as_ref()
                    .map_or(StateVisual::Unknown, |spec| spec.visual),
            }
        }
    }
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
            progress_quarters: None,
            label: "Open".into(),
            aria_label: "Issue status: Open".into(),
            visual: StateVisual::Open,
        },
        (IssueState::Closed, Some(IssueStateReason::Completed)) => StateChipSpec {
            icon: IconName::CircleCheck,
            progress_quarters: None,
            label: "Closed · Completed".into(),
            aria_label: "Issue status: Closed as completed".into(),
            visual: StateVisual::Completed,
        },
        (IssueState::Closed, Some(IssueStateReason::NotPlanned)) => StateChipSpec {
            icon: IconName::Ban,
            progress_quarters: None,
            label: "Closed · Not planned".into(),
            aria_label: "Issue status: Closed as not planned".into(),
            visual: StateVisual::NotPlanned,
        },
        (IssueState::Closed, Some(IssueStateReason::Duplicate)) => StateChipSpec {
            icon: IconName::Ban,
            progress_quarters: None,
            label: "Closed · Duplicate".into(),
            aria_label: "Issue status: Closed as duplicate".into(),
            visual: StateVisual::NotPlanned,
        },
        (IssueState::Closed, _) => StateChipSpec {
            icon: IconName::CircleX,
            progress_quarters: None,
            label: "Closed".into(),
            aria_label: "Issue status: Closed".into(),
            visual: StateVisual::Unknown,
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
                progress_quarters: None,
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
            progress_quarters: None,
            label: "Draft".into(),
            aria_label: "Pull request status: Draft".into(),
            visual: StateVisual::Draft,
        },
        PullRequestState::Open => StateChipSpec {
            icon: IconName::GitPullRequest,
            progress_quarters: None,
            label: "Open".into(),
            aria_label: "Pull request status: Open".into(),
            visual: StateVisual::Open,
        },
        PullRequestState::Merged => StateChipSpec {
            icon: IconName::GitMerge,
            progress_quarters: None,
            label: "Merged".into(),
            aria_label: "Pull request status: Merged".into(),
            visual: StateVisual::Merged,
        },
        PullRequestState::Closed => StateChipSpec {
            icon: IconName::GitPullRequestClosed,
            progress_quarters: None,
            label: "Closed".into(),
            aria_label: "Pull request status: Closed".into(),
            visual: StateVisual::Closed,
        },
        PullRequestState::Unknown => StateChipSpec {
            icon: IconName::CircleHelp,
            progress_quarters: None,
            label: "Unknown".into(),
            aria_label: "Pull request status: Unknown".into(),
            visual: StateVisual::Unknown,
        },
    }
}

/// Semantic purple for `Completed` Issues and `Merged` PRs.
///
/// This is a state token, deliberately separate from the decorative `chart` purple and the
/// monochrome `accent`. The dark value is deep enough to stay legible on every row surface
/// while no longer reading as the pale 25%-foreground wash the rows used before; the light
/// value is GitHub's light emphasis purple.
const SEMANTIC_PURPLE_DARK: u32 = 0xab7df8;
const SEMANTIC_PURPLE_LIGHT: u32 = 0x8250df;

/// White icon/label ink shared by the solid semantic chip fills.
const ON_SOLID_NOTICE: u32 = 0xffffff;

/// Solid GitHub emphasis fill for a known state; `None` keeps the neutral unknown fallback.
fn solid_state_fill(visual: StateVisual, dark: bool) -> Option<u32> {
    match visual {
        StateVisual::Open => Some(if dark { 0x238636 } else { 0x1a7f37 }),
        StateVisual::Completed | StateVisual::Merged => {
            Some(if dark { 0x8957e5 } else { 0x8250df })
        }
        StateVisual::Closed => Some(if dark { 0xda3633 } else { 0xcf222e }),
        // GitHub keeps Draft and Not planned on the neutral emphasis gray.
        StateVisual::Draft | StateVisual::NotPlanned => Some(0x6e7781),
        StateVisual::Unknown => None,
    }
}

/// Background, border and content ink for one detail state chip.
///
/// Every chip the page actually renders keeps one measured box whose border is the same color
/// as its background: known states use the solid GitHub emphasis fill with white content, and the
/// unknown fallback uses the theme's neutral hover surface with the muted ink that is legible on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ChipPalette {
    pub(crate) fill: Hsla,
    pub(crate) border: Hsla,
    pub(crate) ink: Hsla,
}

pub(crate) fn state_chip_palette(
    visual: StateVisual,
    colors: &ely_core::theme::Palette,
) -> ChipPalette {
    match solid_state_fill(visual, is_dark_palette(colors)) {
        Some(hex) => {
            // White is GitHub's emphasis foreground in both modes.
            let fill = rgb(hex).into();
            ChipPalette {
                fill,
                border: fill,
                ink: rgb(ON_SOLID_NOTICE).into(),
            }
        }
        None => ChipPalette {
            fill: colors.hover,
            border: colors.hover,
            ink: colors.fg_muted,
        },
    }
}

pub(crate) fn state_ink(visual: StateVisual, colors: &ely_core::theme::Palette) -> Hsla {
    match visual {
        StateVisual::Open => colors.success,
        StateVisual::Completed | StateVisual::Merged => {
            let hex = if is_dark_palette(colors) {
                SEMANTIC_PURPLE_DARK
            } else {
                SEMANTIC_PURPLE_LIGHT
            };
            rgb(hex).into()
        }
        StateVisual::Closed => colors.danger,
        StateVisual::Draft | StateVisual::NotPlanned | StateVisual::Unknown => colors.fg_muted,
    }
}

/// Whether these palette tokens describe the dark ground.
///
/// The locked Ely `Palette` carries no mode flag, so the opaque window ground decides which
/// side of the semantic tokens applies. Both installed themes keep it unambiguous.
fn is_dark_palette(colors: &ely_core::theme::Palette) -> bool {
    relative_luminance(colors.bg) < 0.5
}

/// Render an accessible state pill with a solid GitHub-like semantic fill.
pub(crate) fn render_state_chip(
    spec: &StateChipSpec,
    selector: impl Into<SharedString>,
    cx: &App,
) -> AnyElement {
    let selector = selector.into();
    let theme = cx.theme();
    let palette = state_chip_palette(spec.visual, &theme.colors);
    let height = theme.control_height(ControlSize::Sm) * 0.85;
    div()
        .id(selector.clone())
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
        .border_color(palette.border)
        .bg(palette.fill)
        .text_size(theme.text_size(TextSize::Xs))
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.ink)
        .child(spec.glyph_with_color(IconSize::Xs, palette.ink))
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
    let mut chip = label_chip(id, name, color, cx).h(theme.control_height(ControlSize::Sm) * 0.78);
    if let Some(desc) = description.map(str::trim).filter(|text| !text.is_empty()) {
        chip = chip.tooltip(ui_tooltip(desc.to_string()));
    }
    chip.into_any_element()
}

pub(crate) fn render_issue_type_chip(
    id: impl Into<SharedString>,
    issue_type: &crate::domain::work_item::IssueType,
    cx: &App,
) -> AnyElement {
    label_chip(id, &issue_type.name, issue_type.color, cx)
        .h(cx.theme().text_size(TextSize::Xs) * 1.5)
        .max_w(gpui::relative(0.35))
        .aria_label(format!("Issue type: {}", issue_type.name))
        .tooltip(ui_tooltip(issue_type.name.clone()))
        .into_any_element()
}

fn label_chip(
    id: impl Into<SharedString>,
    name: &str,
    color: Option<&str>,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let id = id.into();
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
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .aria_label(name.to_owned())
        .flex()
        .flex_none()
        .flex_shrink_1()
        .items_center()
        .min_w_0()
        .max_w(px(240.0))
        .overflow_hidden()
        // 6 logical px per side: the shared list/detail pill keeps its height, border and
        // truncation, so this inset only decides how much room the label text gets. It is
        // deliberately narrower than the earlier 10px, which left visible slack around
        // short labels such as `dev` and `enhancement`.
        .px(px(6.0))
        .rounded_full()
        .border_1()
        .border_color(palette.border)
        .bg(palette.bg)
        .font_family(theme.font_family.clone())
        .text_size(theme.text_size(TextSize::Xs))
        .line_height(theme.text_size(TextSize::Xs) * 1.5)
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.fg)
        .child(div().min_w_0().truncate().child(name.to_owned()))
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

    /// The shared detail pill keeps its 6 logical px side inset without changing its height.
    /// The chip is rendered through the production builder; the measurement compares
    /// its real bounds with the shaped label width from the same text system.
    #[gpui::test]
    fn detail_label_chip_keeps_its_height_and_uses_six_side_pixels(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            ely_core::init_for_tests(cx);
            // The chip text is measured with the bundled families, so they must be registered in
            // this app context; an unresolved family would report unrelated advances.
            crate::platform::fonts::register(cx).expect("bundled fonts");
            ely_core::theme::Theme::update(cx, |theme| {
                theme.font_family = crate::platform::fonts::UI_FAMILY.into();
                theme.mono_family = crate::platform::fonts::CODE_FAMILY.into();
            });
        });
        struct Chip;
        impl gpui::Render for Chip {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                cx: &mut gpui::Context<Self>,
            ) -> impl gpui::IntoElement {
                // A flex row keeps the pill at its own content width; a block parent would
                // stretch it to the maximum width instead.
                gpui::div().p_4().flex().child(render_label_chip(
                    "detail-chip",
                    "enhancement",
                    Some("0e8a16"),
                    None,
                    cx,
                ))
            }
        }
        let (_, cx) = cx.add_window_view(|_, _| Chip);
        cx.run_until_parked();
        let chip = cx.debug_bounds("detail-chip").expect("painted label chip");
        let label = "enhancement";
        let shaped = cx.update(|window, cx| {
            use ely_core::theme::{ActiveTheme, TextSize};
            let run = gpui::TextRun {
                len: label.len(),
                font: gpui::Font {
                    weight: gpui::FontWeight::MEDIUM,
                    ..gpui::font(crate::platform::fonts::UI_FAMILY)
                },
                ..Default::default()
            };
            window
                .text_system()
                .layout_line(
                    label,
                    cx.theme()
                        .text_size(TextSize::Xs)
                        .to_pixels(window.rem_size()),
                    &[run],
                    None,
                )
                .width
        });
        let expected_height = cx.update(|window, cx| {
            use ely_core::theme::{ActiveTheme, ControlSize};
            (cx.theme().control_height(ControlSize::Sm) * 0.78).to_pixels(window.rem_size())
        });
        // The pill keeps `control_height(Sm) * 0.78`; layout snaps that value to the nearest
        // half pixel, so compare within the snap tolerance instead of the unrounded rem value.
        assert!(
            (chip.size.height - expected_height).abs() <= gpui::px(0.5),
            "pill height must stay {expected_height:?}, got {:?}",
            chip.size.height
        );
        // 1px border per side, then the 6 logical px padding: half the earlier 10px inset.
        let padding = (chip.size.width - shaped - gpui::px(2.0)) / 2.0;
        assert!(
            (padding - gpui::px(6.0)).abs() <= gpui::px(0.5),
            "detail pill side padding must be 6 logical px, got {padding:?} (chip {chip:?}, text {shaped:?})"
        );
    }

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
    fn issue_planning_status_chips_cover_all_seven_statuses_and_fallback_no_status() {
        use crate::domain::issue_detail::{PlanningStatus, PlanningStatusCategory};

        let make = |name: &str, category: &str| PlanningStatus {
            id: Some(format!("IS_{name}")),
            rest_id: None,
            name: name.into(),
            category: PlanningStatusCategory::parse(category),
        };
        let backlog =
            issue_planning_status_chip(&IssueState::Open, None, Some(&make("Backlog", "backlog")));
        assert_eq!(backlog.icon, IconName::CircleDot);
        assert_eq!(backlog.progress_quarters, None);
        assert_eq!(backlog.visual, StateVisual::Open);
        assert_eq!(backlog.label, "Backlog");

        let todo =
            issue_planning_status_chip(&IssueState::Open, None, Some(&make("Todo", "planned")));
        assert_eq!(todo.progress_quarters, Some(1));
        assert_eq!(todo.visual, StateVisual::Open);
        assert_eq!(todo.label, "Todo");

        let in_progress = issue_planning_status_chip(
            &IssueState::Open,
            None,
            Some(&make("In progress", "started")),
        );
        assert_eq!(in_progress.progress_quarters, Some(2));
        assert_eq!(in_progress.visual, StateVisual::Open);
        assert_eq!(in_progress.label, "In progress");

        let in_review = issue_planning_status_chip(
            &IssueState::Open,
            None,
            Some(&make("In review", "started")),
        );
        assert_eq!(in_review.progress_quarters, Some(3));
        assert_eq!(in_review.visual, StateVisual::Open);
        assert_eq!(in_review.label, "In review");

        let done = issue_planning_status_chip(
            &IssueState::Closed,
            Some(&IssueStateReason::Completed),
            Some(&make("Done", "completed")),
        );
        assert_eq!(done.icon, IconName::CircleCheck);
        assert_eq!(done.progress_quarters, None);
        assert_eq!(done.visual, StateVisual::Completed);
        assert_eq!(done.label, "Done");

        let not_planned = issue_planning_status_chip(
            &IssueState::Closed,
            Some(&IssueStateReason::NotPlanned),
            Some(&make("Not planned", "not_planned")),
        );
        assert_eq!(not_planned.icon, IconName::Ban);
        assert_eq!(not_planned.visual, StateVisual::NotPlanned);
        assert_eq!(not_planned.label, "Not planned");

        let duplicate = issue_planning_status_chip(
            &IssueState::Closed,
            Some(&IssueStateReason::Duplicate),
            Some(&make("Duplicate", "duplicate")),
        );
        assert_eq!(duplicate.icon, IconName::Ban);
        assert_eq!(duplicate.visual, StateVisual::NotPlanned);
        assert_eq!(duplicate.label, "Duplicate");

        // Old no-status issues fall back cleanly to Open / Closed.
        let legacy_open = issue_planning_status_chip(&IssueState::Open, None, None);
        assert_eq!(legacy_open.label, "Open");
        assert_eq!(legacy_open.progress_quarters, None);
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
    fn state_inks_keep_their_hue_and_contrast_across_themes() {
        for colors in [Palette::dark(false), Palette::light(false)] {
            let purple = state_ink(StateVisual::Completed, &colors);
            let rgb = purple.to_rgb();
            assert!(rgb.b > rgb.r && rgb.r > rgb.g);
            assert_eq!(purple, state_ink(StateVisual::Merged, &colors));
            assert_eq!(state_ink(StateVisual::Open, &colors), colors.success);
            assert_eq!(state_ink(StateVisual::Closed, &colors), colors.danger);
            for visual in [
                StateVisual::Draft,
                StateVisual::NotPlanned,
                StateVisual::Unknown,
            ] {
                assert_eq!(state_ink(visual, &colors), colors.fg_muted);
            }
            for bg in [colors.surface, colors.hover, colors.active] {
                for ink in [purple, colors.success, colors.danger, colors.fg_muted] {
                    assert!(wcag_contrast_ratio(ink, bg) >= 3.0);
                }
            }
        }
    }

    /// A palette token's 0xRRGGBB, for locking the semantic state values.
    fn hex_of(color: Hsla) -> u32 {
        let rgba = color.to_rgb();
        let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
        (channel(rgba.r) << 16) | (channel(rgba.g) << 8) | channel(rgba.b)
    }

    #[test]
    fn completed_and_merged_row_glyphs_use_the_deeper_semantic_purple() {
        let dark = Palette::dark(false);
        let light = Palette::light(false);
        // The previous value was a 25% foreground wash over the decorative chart purple,
        // which read pale in Geek Neutral. The semantic token is a deeper, separate hue.
        assert_eq!(hex_of(state_ink(StateVisual::Completed, &dark)), 0xab7df8);
        assert_eq!(hex_of(state_ink(StateVisual::Merged, &dark)), 0xab7df8);
        assert_eq!(hex_of(state_ink(StateVisual::Completed, &light)), 0x8250df);
        assert_ne!(state_ink(StateVisual::Completed, &dark), dark.chart[4]);
        assert_ne!(state_ink(StateVisual::Merged, &light), light.chart[4]);
    }

    #[test]
    fn detail_state_chips_keep_one_fill_and_border_color_for_every_rendered_state() {
        for colors in [Palette::dark(false), Palette::light(false)] {
            let mut fills = Vec::new();
            for visual in [
                StateVisual::Open,
                StateVisual::Completed,
                StateVisual::Merged,
                StateVisual::Closed,
                StateVisual::Draft,
                StateVisual::NotPlanned,
                StateVisual::Unknown,
            ] {
                let chip = state_chip_palette(visual, &colors);
                assert_eq!(chip.fill, chip.border, "{visual:?} border equals its fill");
                assert_eq!(chip.fill.a, 1.0, "{visual:?} fill is opaque");
                assert!(
                    wcag_contrast_ratio(chip.ink, chip.fill) >= 4.5,
                    "{visual:?} content ink must stay legible on its own fill"
                );
                fills.push(chip.fill);
            }
            let completed = fills[1];
            let merged = fills[2];
            assert_eq!(completed, merged, "Completed and Merged share the purple");
            let rgb = completed.to_rgb();
            assert!(
                rgb.b > rgb.r && rgb.r > rgb.g,
                "the shared fill stays purple"
            );
            for (visual, fill) in [
                (StateVisual::Open, fills[0]),
                (StateVisual::Closed, fills[3]),
                (StateVisual::Draft, fills[4]),
                (StateVisual::NotPlanned, fills[5]),
                (StateVisual::Unknown, fills[6]),
            ] {
                assert_ne!(fill, completed, "{visual:?} must not borrow the purple");
            }

            // The unknown fallback is what actually renders for an unreported state: the same
            // measured pill with the neutral hover surface as both background and border, and
            // the muted ink that stays legible on it instead of the white known-state content.
            let unknown = state_chip_palette(StateVisual::Unknown, &colors);
            assert_eq!(unknown.fill, colors.hover);
            assert_eq!(unknown.border, colors.hover);
            assert_eq!(unknown.ink, colors.fg_muted);
            assert!(wcag_contrast_ratio(unknown.ink, unknown.fill) >= 4.5);
        }

        // White content is only used where the solid fill actually carries it.
        let dark_unknown = state_chip_palette(StateVisual::Unknown, &Palette::dark(false));
        assert_ne!(dark_unknown.ink, rgb(ON_SOLID_NOTICE).into());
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
            for color in [None, Some("not-a-color")] {
                let fallback = label_chip_colors(
                    color,
                    is_dark,
                    palette.surface,
                    palette.hover,
                    palette.border,
                    palette.fg_muted,
                );
                assert_eq!(fallback.bg, palette.hover);
                assert_eq!(fallback.fg, palette.fg_muted);
                assert_eq!(fallback.border, palette.border);
            }
        }
    }
}
