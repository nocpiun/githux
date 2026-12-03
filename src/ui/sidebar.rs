//! Fixed global sidebar: top navigation, a bounded repository group, the account row and the four
//! quick entries.
//!
//! Only the repository group scrolls. Home, Settings, the account row and the quick entries are
//! flex-none children of a full-height column, so resizing the window moves the boundary of the
//! scroll group and never the fixed parts. The repository group titles scroll with their rows and
//! carry their own membership counts; there is no aggregate title above the viewport. Rows expose
//! accessible names and full identifiers; long names are cut inside the column instead of widening
//! it.

use crate::ui::tooltip::ui_tooltip;
use ely_core::{
    primitives::{Icon, IconName},
    theme::{ActiveTheme, AvatarSize, IconSize, Radius, TextSize},
    typography::Ellipsis,
};
use gpui::{
    AnyElement, App, FocusHandle, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Role, ScrollHandle, Styled, Window, div, prelude::*, px, transparent_black,
};

use crate::domain::RepoSummary;
use crate::domain::repo::{PartialReason, ReposOutcome, ReposReadiness};

use super::{
    geometry::{
        ACCOUNT_ROW_HEIGHT, FOOTER_DIVIDER_HEIGHT, FOOTER_DIVIDER_SPACE, REPO_LEFT_PADDING,
        REPO_ROW_HEIGHT, SIDEBAR_INDICATOR_HEIGHT_RATIO, SIDEBAR_INDICATOR_MAX_HEIGHT,
        SIDEBAR_INDICATOR_MIN_HEIGHT, SIDEBAR_INDICATOR_RADIUS, SIDEBAR_INDICATOR_WIDTH,
        SIDEBAR_PADDING, SIDEBAR_RAIL_ITEM_SIZE, SIDEBAR_ROW_GAP, STATUS_BUTTON_SIZE,
    },
    interaction,
    scroll::{self, Motion},
    sidebar_active::RowSelection,
    sidebar_state::SidebarFrame,
};

type Run = Box<dyn Fn(&mut Window, &mut App) + 'static>;
pub(super) type SharedRun = std::rc::Rc<dyn Fn(&mut Window, &mut App) + 'static>;

/// What the account row draws. Built from the real `GET /user` identity of the active account, or
/// from nothing at all while logged out — there is no placeholder identity in the product.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AccountDisplay {
    pub name: String,
    pub login: String,
}

impl AccountDisplay {
    pub(super) fn new(name: String, login: String) -> Self {
        Self { name, login }
    }
}

impl super::Shell {
    pub(super) fn sidebar_divider(
        &self,
        _window: &Window,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        use super::{geometry::*, sidebar_state::SidebarDrag};
        let width = self.sidebar_state.frame.width;
        let collapsed = self.sidebar_state.collapsed;
        let (bg, hover, fg) = (
            cx.theme().colors.bg,
            cx.theme().colors.hover,
            cx.theme().colors.fg_muted,
        );
        let this = cx.entity();
        let sash_opacity = self.sidebar_state.sash();
        // The visible line spans the island's outer frame. Its ends are expressed with the same
        // constants that place the island (bottom inset plus the island's own border), so the line
        // is not shortened by a second, unrelated inset as it was before.
        let band_bounds = cx.entity();
        let handle = div()
            .id("sidebar-resize")
            .debug_selector(|| "sidebar-resize".to_string())
            .absolute()
            .top_0()
            .bottom(px(ISLAND_INSET))
            .left(px(width))
            .w(px(SIDEBAR_RESIZE_HIT_WIDTH))
            .cursor(gpui::CursorStyle::ResizeLeftRight)
            .child(
                // A thin foreground line centred in the hit band. Invisible until the pointer is
                // on the band or a drag is running, then a short foreground fade; the hit band
                // itself stays wide and independent of this visual width.
                div()
                    .debug_selector(|| "sidebar-sash".to_string())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    // Anchor and width are separate: the left edge keeps its historical position,
                    // while the right edge grows to the band end (the island's outer frame).
                    .left(px(SIDEBAR_SASH_LEFT))
                    .w(px(SIDEBAR_SASH_WIDTH))
                    .rounded(px(SIDEBAR_SASH_WIDTH / 2.0))
                    .bg(fg.opacity(sash_opacity)),
            )
            .child(
                // Records the band's window-space bounds from the real layout, so pointer events
                // can be tested against it without assuming the title bar inset is zero.
                gpui::canvas(
                    move |bounds, _, cx| {
                        band_bounds.update(cx, |shell, _| {
                            shell.sidebar_resize_band = Some(bounds);
                            shell.sidebar_body_left = Some(bounds.left() - gpui::px(width));
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            // Hover lifecycle, not a window exit: `on_mouse_exit` only fires when the pointer
            // leaves the window, so it never reports moving onto the sidebar or the island and the
            // line used to stay lit. `on_hover` reports both directions, including while the mouse
            // is stationary, and is suppressed during an active drag — the drag path below decides
            // from the pointer position in that case.
            .on_hover(cx.listener(move |shell, hovered, _, cx| {
                shell.sidebar_state.set_sash_hover(
                    *hovered,
                    cx.background_executor().now(),
                    cx.theme().reduced_motion || cx.reduce_motion(),
                );
                cx.notify();
            }))
            // Dragging is valid from the rail too: the same gesture expands after its threshold.
            .on_drag(
                SidebarDrag {
                    owner: cx.entity_id(),
                    start_x: std::cell::Cell::new(_window.mouse_position().x),
                },
                move |drag, _, window, cx| {
                    // Everything here is in the shell body's coordinates: the sash anchor is the
                    // width of the column, and the pointer is converted from window coordinates by
                    // the caller. Only the real few-pixel grab offset inside the band is kept.
                    let press = f32::from(drag.start_x.get());
                    let now = f32::from(window.mouse_position().x);
                    this.update(cx, |shell, cx| {
                        shell
                            .sidebar_state
                            .begin_resize(press, shell.sidebar_state.frame.width);
                        // `press` is already the pointer in window coordinates; the sash sits at
                        // `frame.width` inside the shell body, so the offset between them is the
                        // real grab position and no title-bar/DPI conversion is needed here.
                        shell.sidebar_state.start_at(
                            now,
                            cx.background_executor().now(),
                            window.viewport_size().width.into(),
                            cx.theme().reduced_motion || cx.reduce_motion(),
                        );
                        shell.sidebar_state.note_drag(
                            cx.background_executor().now(),
                            cx.theme().reduced_motion || cx.reduce_motion(),
                        );
                        cx.notify();
                    });
                    cx.set_active_drag_cursor_style(gpui::CursorStyle::ResizeLeftRight, window);
                    // A drag uses GPUI capture and an empty drag image; no page can receive a click.
                    window.prevent_default();
                    cx.new(|_| gpui::EmptyView)
                },
            );
        // The toggle owns its focus handle across mode changes: activating it by keyboard must
        // leave focus on the same actionable button.
        let toggle_focus = self.sidebar_toggle_focus.clone();
        // The round toggle is the one control in the fixed column that really rests over other
        // content: it straddles the seam between the sidebar and the island. Rows, the account
        // identity and the quick entries stay flat — they are surfaces inside one column, not
        // things floating over it — so the shadow stays a depth cue instead of decoration.
        let button = crate::ui::elevation::attach(div(), cx)
            .id("sidebar-toggle")
            .debug_selector(|| "sidebar-toggle".to_string())
            .track_focus(&toggle_focus)
            .absolute()
            // Centre on the island's left border line, and on the island's own height (which
            // stops at the bottom inset), so both follow one geometry source through animation,
            // resize, maximize and restore.
            .left(px(
                width + ISLAND_GAP + ISLAND_BORDER_WIDTH / 2.0 - SIDEBAR_TOGGLE_SIZE / 2.0
            ))
            .top(gpui::relative(0.5))
            .mt(px(-(SIDEBAR_TOGGLE_SIZE + ISLAND_INSET) / 2.0))
            .size(px(SIDEBAR_TOGGLE_SIZE))
            .rounded_full()
            .bg(bg)
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .role(Role::Button)
            .aria_label(if collapsed {
                "Expand sidebar"
            } else {
                "Collapse sidebar"
            })
            .tab_index(0)
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(|shell, _, window, cx| {
                window.focus(&shell.sidebar_toggle_focus, cx);
                // A mode change drops any open footer overlay instead of leaving it floating.
                shell.close_sidebar_menu(window, cx);
                let reduced = cx.theme().reduced_motion || cx.reduce_motion();
                shell.sidebar_state.toggle(
                    cx.background_executor().now(),
                    window.viewport_size().width.into(),
                    reduced,
                );
                cx.stop_active_drag(window);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                Icon::new(if collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronLeft
                })
                .size(IconSize::Xs)
                .color(fg),
            );
        div()
            .absolute()
            .size_full()
            .top_0()
            .left_0()
            .child(handle)
            .child(button)
            .into_any_element()
    }
}

/// Per-render row metrics shared by the sidebar navigation rows: the animation's expansion
/// ratio and the resulting row height, so the marker and the row agree.
#[derive(Clone, Copy)]
pub(super) struct RowMetrics {
    pub expansion: f32,
    pub height: f32,
}

/// Build navigation-row metrics from the current frame and the window's rem size.
pub(super) fn nav_metrics(expansion: f32, rem_size: gpui::Pixels, cx: &App) -> RowMetrics {
    let expanded = f32::from(
        cx.theme()
            .control_height(ely_core::theme::ControlSize::Md)
            .to_pixels(rem_size),
    );
    RowMetrics {
        expansion,
        height: SIDEBAR_RAIL_ITEM_SIZE + (expanded - SIDEBAR_RAIL_ITEM_SIZE) * expansion,
    }
}

/// Home or Settings; walks and clicks as every other sidebar row does.
pub(super) fn nav_row(
    selector: &'static str,
    icon: IconName,
    label: &'static str,
    metrics: RowMetrics,
    selection: RowSelection<'_>,
    run: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (fg, hover, muted) = (theme.colors.fg, theme.colors.hover, theme.colors.fg_muted);
    let active = selection.active();
    let (height, expansion) = (metrics.height, metrics.expansion);
    let collapsed = expansion == 0.0;
    let row = div()
        .id(selector)
        .debug_selector(move || selector.to_string())
        .flex()
        .items_center()
        .gap(px(8.0 * expansion))
        .h(px(height))
        .w_full()
        .min_w_0()
        .rounded(theme.radius(Radius::Md))
        .border_1()
        .border_color(transparent_black())
        .text_size(theme.text_size(TextSize::Sm))
        .text_color(if active { fg } else { muted })
        .when(active, |row| row.font_weight(FontWeight::MEDIUM))
        .map(|row| selection.with_hover(row, hover, fg))
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .tab_index(0)
        .focus(interaction::focus_ring(cx))
        .map(|row| selection.bind(row, run))
        .child(Icon::new(icon).size(IconSize::Sm))
        .map(|row| {
            if collapsed {
                row.justify_center()
            } else {
                row.px(px(6.0 + 2.0 * expansion)).overflow_hidden().child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .opacity(expansion)
                        .child(Ellipsis::new(label)),
                )
            }
        })
        .tooltip(ui_tooltip(label));
    marked(
        row.into_any_element(),
        active,
        height,
        selection.probe(),
        cx,
    )
}

/// Full-width lane: clickable background starts at the inset; marker has no hitbox.
/// Repository lanes and their markers are clipped together by the repository viewport.
fn marked(
    row: AnyElement,
    active: bool,
    row_height: f32,
    probe: Option<AnyElement>,
    cx: &App,
) -> AnyElement {
    let indicator_height = (row_height * SIDEBAR_INDICATOR_HEIGHT_RATIO)
        .clamp(SIDEBAR_INDICATOR_MIN_HEIGHT, SIDEBAR_INDICATOR_MAX_HEIGHT);
    let inset = ((row_height - indicator_height) / 2.0).max(0.0);
    div()
        .relative()
        .flex_none()
        .w_full()
        .min_w_0()
        .h(px(row_height))
        .pl(px(SIDEBAR_PADDING))
        .child(row)
        .children(probe)
        .when(active, |lane| {
            lane.child(
                div()
                    .debug_selector(|| "sidebar-indicator".to_string())
                    .absolute()
                    .left_0()
                    .top(px(inset))
                    .w(px(SIDEBAR_INDICATOR_WIDTH))
                    .h(px(indicator_height))
                    .rounded_tl(px(0.0))
                    .rounded_bl(px(0.0))
                    .rounded_tr(px(SIDEBAR_INDICATOR_RADIUS))
                    .rounded_br(px(SIDEBAR_INDICATOR_RADIUS))
                    .bg(cx.theme().colors.fg_muted),
            )
        })
        .into_any_element()
}

/// One `namespace/repo` row: the namespace's avatar, then the full identifier.
///
/// `focus` is the row's own tab stop. The shell subscribes to it so a row reached with Tab is
/// scrolled into view; a row that is merely clipped would otherwise take focus invisibly.
/// A repository row's per-frame inputs. Grouping them keeps the row builder within a sane argument
/// count while still passing exactly what the layout needs.
pub(super) struct RepoRowView<'a> {
    pub index: usize,
    pub repo: &'a RepoSummary,
    pub avatar: AnyElement,
    pub focus: &'a FocusHandle,
    pub frame: SidebarFrame,
    pub selection: RowSelection<'a>,
    pub pin: Option<RepoPinView<'a>>,
    pub run: Run,
}

pub(super) struct RepoPinView<'a> {
    pub focus: &'a FocusHandle,
    pub pinned: bool,
    pub run: Run,
}

pub(super) fn repo_row(view: RepoRowView<'_>, cx: &App) -> AnyElement {
    let RepoRowView {
        index,
        repo,
        avatar,
        focus,
        frame,
        selection,
        pin,
        run,
    } = view;
    let theme = cx.theme();
    let colors = &theme.colors;
    let (radius, text) = (theme.radius(Radius::Md), theme.text_size(TextSize::Sm));
    let (fg, muted, hover) = (colors.fg, colors.fg_muted, colors.hover);
    let active = selection.active();
    let collapsed = frame.expansion == 0.0;
    let height =
        SIDEBAR_RAIL_ITEM_SIZE + (REPO_ROW_HEIGHT - SIDEBAR_RAIL_ITEM_SIZE) * frame.expansion;
    let full_name = repo.full_name.clone();
    let group = format!("repo-actions-{}", repo.id);
    let row = div()
        .id(("repo-row", repo.id))
        .debug_selector(move || format!("repo-row-{index}"))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0 * frame.expansion))
        .h(px(height))
        .overflow_hidden()
        .w_full()
        .min_w_0()
        .when(collapsed, |row| row.justify_center())
        .when(!collapsed, |row| {
            row.pl(px(3.0 + (REPO_LEFT_PADDING - 3.0) * frame.expansion))
                .pr(px(8.0 * frame.expansion
                    + if pin.is_some() {
                        STATUS_BUTTON_SIZE
                    } else {
                        0.0
                    }))
        })
        .rounded(radius)
        .border_1()
        .border_color(transparent_black())
        .text_size(text)
        .text_color(if active { fg } else { muted })
        .when(active, |row| row.font_weight(FontWeight::MEDIUM))
        .map(|row| selection.with_hover(row, hover, fg))
        .role(Role::Button)
        .aria_label(full_name.clone())
        .cursor_pointer()
        .track_focus(focus)
        .focus(interaction::focus_ring(cx))
        .map(|row| selection.bind(row, run))
        .child(
            div()
                .debug_selector(move || format!("sidebar-repo-avatar-{index}"))
                .flex_none()
                .child(avatar),
        )
        .when(!collapsed, |row| {
            row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .opacity(frame.expansion)
                    .child(Ellipsis::new(full_name.clone())),
            )
        })
        .tooltip(ui_tooltip(full_name.clone()));
    let row = div()
        .relative()
        .w_full()
        .min_w_0()
        .group(group.clone())
        .child(row)
        .children(pin.map(|pin| {
            let action = if pin.pinned { "Unpin" } else { "Pin" };
            let icon = if pin.pinned {
                IconName::PinOff
            } else {
                IconName::Pin
            };
            div()
                .id(("repo-pin", repo.id))
                .debug_selector(move || format!("repo-pin-{index}"))
                .absolute()
                .right(px(4.0))
                .top(px((height - STATUS_BUTTON_SIZE) / 2.0))
                .size(px(STATUS_BUTTON_SIZE))
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme.radius(Radius::Sm))
                .border_1()
                .border_color(transparent_black())
                .cursor_pointer()
                .role(Role::Button)
                .aria_label(format!("{action} {full_name}"))
                .track_focus(pin.focus)
                .opacity(0.0)
                .group_hover(group, |style| style.opacity(1.0))
                .focus(|style| style.opacity(1.0))
                .focus_visible(interaction::focus_ring(cx))
                .hover(move |style| style.opacity(1.0).bg(hover))
                .active(interaction::pressed_fill(cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    (pin.run)(window, cx);
                })
                .tooltip(ui_tooltip(action))
                .child(Icon::new(icon).size(IconSize::Xs).color(muted))
        }))
        .into_any_element();
    marked(row, active, height, selection.probe(), cx)
}

/// One group title inside the repository viewport, for example `Pinned (2)` or
/// `Your repositories (7)`.
///
/// The count comes from the same group rows that are drawn below it, so collapsing or toggling a
/// pin (which re-projects the groups) cannot leave a stale number behind. The leading inset is the
/// one the removed aggregate `Repositories (N)` title used, so group titles keep the old text
/// origin. Collapsed rails draw no titles, exactly as before.
pub(super) fn repository_group_heading(
    label: &str,
    count: usize,
    expansion: f32,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let label = label.to_string();
    let selector = format!("repo-owner-heading-{label}");
    let label_selector = format!("repo-group-label-{label}");
    let count_selector = format!("repo-group-count-{label}-{count}");
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .flex_none()
        .gap_1()
        .h(px(20.0 * expansion))
        .min_w_0()
        .overflow_hidden()
        .pl(px(SIDEBAR_PADDING + 8.0))
        .pr_2()
        .opacity(expansion)
        .text_size(theme.text_size(TextSize::Xs))
        .text_color(theme.colors.fg_subtle)
        .font_weight(FontWeight::MEDIUM)
        .child(
            div()
                .debug_selector(move || label_selector.clone())
                .min_w_0()
                .child(Ellipsis::new(label)),
        )
        .child(
            div()
                .debug_selector(move || count_selector.clone())
                .flex_none()
                .child(format!("({count})")),
        )
        .into_any_element()
}

/// The account row. Signed in, only the compact avatar/name/@id cluster opens the profile; the row
/// itself is not a button and does not light up as a whole. Expanded mode adds a separate
/// Notifications bell on the right (the old status placeholder position); `notifications` is the
/// same navigation the removed quick action used to run.
///
/// Logged out there is no identity to draw: the same control becomes a plain "Sign in" entry with
/// no name, login or bell, so the sidebar never shows an account that is not there.
pub(super) fn account_row(
    account: Option<AccountDisplay>,
    // The signed-in account's avatar at the interpolated expansion size. `None` while logged out,
    // where the row draws its own sign-in glyph instead.
    avatar: Option<AnyElement>,
    active: bool,
    frame: SidebarFrame,
    // Opens the profile (signed in) or the sign-in form (signed out).
    run: impl Fn(&mut Window, &mut App) + 'static,
    // Opens the Notifications inbox; this is the old quick action, now in the status position.
    notifications: Run,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let colors = &theme.colors;
    let (name_size, login_size) = (theme.text_size(TextSize::Sm), theme.text_size(TextSize::Xs));
    let (fg, subtle) = (colors.fg, colors.fg_subtle);
    let collapsed = frame.expansion == 0.0;
    let height =
        SIDEBAR_RAIL_ITEM_SIZE + (ACCOUNT_ROW_HEIGHT - SIDEBAR_RAIL_ITEM_SIZE) * frame.expansion;
    let run: Run = Box::new(run);

    let Some(account) = account else {
        let sign_in_label = "Sign in to read your repositories";
        let identity = div()
            .id("account-identity")
            .debug_selector(|| "account-identity".to_string())
            .debug_selector(|| "account-signed-out".to_string())
            .flex()
            .items_center()
            .min_w_0()
            .gap(px(8.0 * frame.expansion))
            .rounded(theme.radius(Radius::Sm))
            .border_1()
            .border_color(transparent_black())
            .role(Role::Button)
            .aria_label(sign_in_label)
            .cursor_pointer()
            .tab_index(0)
            .focus(interaction::focus_ring(cx))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(move |_, window, cx| run(window, cx))
            .tooltip(ui_tooltip(sign_in_label))
            .child(
                div()
                    .debug_selector(|| "sidebar-account-avatar".to_string())
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(avatar_side(cx, frame.expansion))
                    .rounded_full()
                    .border_1()
                    .border_color(colors.border)
                    .child(
                        Icon::new(IconName::User)
                            .size(IconSize::Sm)
                            .color(colors.fg_muted),
                    ),
            )
            .when(!collapsed, |identity| {
                identity.child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .opacity(frame.expansion)
                        .child(
                            div()
                                .debug_selector(|| "account-name".to_string())
                                .text_size(name_size)
                                .text_color(fg)
                                .child(Ellipsis::new("Sign in")),
                        )
                        .child(
                            div()
                                .debug_selector(|| "account-login".to_string())
                                .text_size(login_size)
                                .text_color(subtle)
                                .child(Ellipsis::new("No account active")),
                        ),
                )
            });
        let row = div()
            .id("account-row")
            .debug_selector(|| "account-row".to_string())
            .flex()
            .flex_none()
            .items_center()
            .h(px(height))
            .overflow_hidden()
            .w_full()
            .min_w_0()
            .when(collapsed, |row| row.justify_center())
            .when(!collapsed, |row| row.pr(px(3.0 + 5.0 * frame.expansion)))
            .text_color(fg)
            .child(identity)
            .into_any_element();
        return marked(row, active, height, None, cx);
    };

    let identity_label = format!("Profile: {} (@{})", account.name, account.login);
    let collapsed_label = identity_label.clone();

    let identity = div()
        .id("account-identity")
        .debug_selector(|| "account-identity".to_string())
        .flex()
        .items_center()
        .min_w_0()
        .gap(px(8.0 * frame.expansion))
        .rounded(theme.radius(Radius::Sm))
        .border_1()
        .border_color(transparent_black())
        .role(Role::Button)
        .aria_label(if collapsed {
            collapsed_label.clone()
        } else {
            identity_label.clone()
        })
        .cursor_pointer()
        .tab_index(0)
        .focus(interaction::focus_ring(cx))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(move |_, window, cx| run(window, cx))
        .tooltip(ui_tooltip(if collapsed {
            collapsed_label.clone()
        } else {
            identity_label.clone()
        }))
        .child(avatar.unwrap_or_else(|| {
            // Defensive: the caller always supplies one while signed in. Falling back to initials
            // at the same interpolated size keeps the row height stable if it ever does not.
            SidebarAvatar {
                name: account.name.clone().into(),
                expansion: frame.expansion,
            }
            .into_any_element()
        }))
        .when(!collapsed, |identity| {
            identity.child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .opacity(frame.expansion)
                    .child(
                        div()
                            .debug_selector(|| "account-name".to_string())
                            .text_size(name_size)
                            .text_color(fg)
                            .child(Ellipsis::new(account.name.clone())),
                    )
                    .child(
                        div()
                            .debug_selector(|| "account-login".to_string())
                            .text_size(login_size)
                            .text_color(subtle)
                            .child(Ellipsis::new(format!("@{}", account.login)))
                            .hover(|style| style.underline()),
                    ),
            )
        });

    // The bell replaces the old placeholder status emoji in the same spot, with the same 24px
    // box and the same ghost styling. It runs the Notifications navigation that the removed
    // quick action used to own, and stops propagation so it never reads as a Profile click.
    let notifications = notifications;
    let bell = div()
        .id("account-notifications")
        .debug_selector(|| "account-notifications".to_string())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(STATUS_BUTTON_SIZE))
        .rounded(theme.radius(Radius::Sm))
        .border_1()
        .border_color(transparent_black())
        .role(Role::Button)
        .aria_label("Notifications")
        .cursor_pointer()
        .tab_index(0)
        .focus(interaction::focus_ring(cx))
        .hover(move |style| style.bg(colors.hover))
        .active(interaction::pressed_fill(cx))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            notifications(window, cx);
        })
        .tooltip(ui_tooltip("Notifications"))
        .child(
            Icon::new(IconName::Bell)
                .size(IconSize::Sm)
                .color(colors.fg_muted),
        );

    let row = div()
        .id("account-row")
        .debug_selector(|| "account-row".to_string())
        .flex()
        .flex_none()
        .items_center()
        .h(px(height))
        .overflow_hidden()
        .w_full()
        .min_w_0()
        .when(collapsed, |row| row.justify_center())
        .when(!collapsed, |row| {
            row.justify_between().pr(px(3.0 + 5.0 * frame.expansion))
        })
        .text_color(fg)
        .child(identity)
        .when(!collapsed, |row| row.child(bell))
        .into_any_element();
    marked(row, active, height, None, cx)
}

/// The account avatar's interpolated diameter in rems, exposed so the Shell can build the real
/// avatar at exactly the size the row's expansion implies.
pub(super) fn account_avatar_rems(expansion: f32, cx: &App) -> gpui::Rems {
    avatar_side(cx, expansion)
}

/// The account avatar's interpolated diameter, shared by the signed-in and signed-out rows.
fn avatar_side(cx: &App, expansion: f32) -> gpui::Rems {
    let theme = cx.theme();
    let small = theme.avatar_size(AvatarSize::Xs);
    let large = theme.avatar_size(AvatarSize::Md);
    small + (large - small) * expansion
}

/// Account-only interpolated avatar. Ely Avatar exposes enum sizes, so use its initials/tint
/// convention here with a continuous diameter; Profile's own Ely avatar is untouched.
#[derive(IntoElement)]
struct SidebarAvatar {
    name: gpui::SharedString,
    expansion: f32,
}
impl gpui::RenderOnce for SidebarAvatar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let small = theme.avatar_size(AvatarSize::Xs);
        let large = theme.avatar_size(AvatarSize::Md);
        let side = small + (large - small) * self.expansion;
        let hash = self.name.bytes().fold(0u32, |hash, byte| {
            hash.wrapping_mul(31).wrapping_add(u32::from(byte))
        });
        let tint = theme.colors.chart[hash as usize % theme.colors.chart.len()];
        let words = self.name.split_whitespace().collect::<Vec<_>>();
        let mut initials = words
            .first()
            .and_then(|s| s.chars().next())
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default();
        if words.len() > 1
            && let Some(last) = words.last().and_then(|s| s.chars().next())
        {
            initials.extend(last.to_uppercase());
        }
        div()
            .debug_selector(|| "sidebar-account-avatar".to_string())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(side)
            .rounded_full()
            .bg(tint.opacity(0.16))
            .text_color(tint)
            .text_size(
                theme.text_size(TextSize::Xs) * (1.0 - self.expansion)
                    + theme.text_size(TextSize::Sm) * self.expansion,
            )
            .font_weight(FontWeight::SEMIBOLD)
            .child(initials)
    }
}

/// One of the four equal-width quick entries. New stays unavailable this round: its resource list
/// is not approved, so it keeps an accessible name, takes no focus and runs nothing.
pub(super) fn quarter_button(
    name: &'static str,
    icon: IconName,
    label: &'static str,
    active: bool,
    disabled: bool,
    run: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let colors = &theme.colors;
    let (radius, hover, muted, border) = (
        theme.radius(Radius::Md),
        colors.hover,
        if active { colors.fg } else { colors.fg_muted },
        colors.border,
    );
    let run: Run = Box::new(run);
    div()
        .id(name)
        .debug_selector(move || format!("quarter-{name}"))
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .h(px(REPO_ROW_HEIGHT))
        .rounded(radius)
        .border_1()
        .border_color(border)
        .role(Role::Button)
        .aria_label(label)
        .when(active, |button| {
            button.bg(colors.active).font_weight(FontWeight::MEDIUM)
        })
        .map(|button| {
            if disabled {
                return button
                    .aria_description("Creating resources is not available in this round.")
                    .opacity(interaction::DISABLED_OPACITY)
                    .cursor_not_allowed();
            }
            button
                .when(!active, |button| {
                    button
                        .hover(move |style| style.bg(hover))
                        .active(interaction::pressed_fill(cx))
                })
                .cursor_pointer()
                .tab_index(0)
                .focus(interaction::focus_ring(cx))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(move |_, window, cx| run(window, cx))
        })
        .child(Icon::new(icon).size(IconSize::Sm).color(muted))
        .tooltip(ui_tooltip(label))
        .into_any_element()
}

/// The four equal-width quick entries under the account row.
pub(super) fn quarter_row(buttons: [AnyElement; 4]) -> AnyElement {
    div()
        .debug_selector(|| "quarter-row".to_string())
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .w_full()
        .pl(px(SIDEBAR_PADDING))
        .children(buttons)
        .into_any_element()
}

/// What the repository list reports above its viewport. There is no permanent refresh button and
/// no success narration: a complete list shows only its group titles and rows. Only a real
/// loading, partial or failed read produces a line, and a failed one may offer a recovery action
/// that exists only while the failure does.
pub(super) struct RepositoryStatus {
    /// The one line above the viewport, when the current state has something the user must know.
    pub message: Option<String>,
    /// Only a genuine incomplete or failed read is a warning.
    pub warning: bool,
    /// Whether a read is currently running (draws the light loading indicator).
    pub loading: bool,
    /// A recovery action shown only for a real failure, never as a permanent refresh control.
    pub retry: Option<SharedRun>,
}

/// The line above the repository viewport for a partial, failed, reading or empty state. A
/// complete list shows nothing here, so no "Complete set of N repositories" text remains on a
/// successful screen. The loading indicator lives in this line now that no aggregate title sits
/// between the navigation rows and the scrolling group titles.
pub(super) fn repository_status(status: &RepositoryStatus, cx: &App) -> Option<AnyElement> {
    let message = status.message.as_deref();
    if message.is_none() && !status.loading {
        return None;
    }
    let theme = cx.theme();
    let colors = &theme.colors;
    let retry = status.retry.clone();
    Some(
        div()
            .debug_selector(|| "repo-list-status".to_string())
            .flex()
            .items_center()
            .gap_2()
            .pl(px(SIDEBAR_PADDING + 8.0))
            .pr_2()
            .py_0p5()
            .text_size(theme.text_size(TextSize::Xs))
            .text_color(if status.warning {
                colors.warning
            } else {
                colors.fg_subtle
            })
            .when_some(message, |row, message| {
                row.child(div().min_w_0().child(message.to_string()))
            })
            // A light, size-stable indicator instead of a "Reading…" button: the old control
            // looked like an action and occupied the action slot even while disabled.
            .when(status.loading, |row| {
                row.child(
                    div()
                        .debug_selector(|| "repo-loading".to_string())
                        .flex_none()
                        .child(crate::ui::compact_status::loading(
                            "sidebar-repositories-loading",
                            "Loading repositories",
                            cx,
                        )),
                )
            })
            .when_some(retry, |row, retry| {
                // Only a real failure offers this; it is not a permanent refresh control.
                row.child(
                    div()
                        .debug_selector(|| "repo-list-retry".to_string())
                        .flex_none()
                        .child(
                            ely_core::buttons::Button::new("repo-list-retry", "Retry")
                                .size(ely_core::theme::ControlSize::Sm)
                                .on_click(move |_, window, cx| retry(window, cx)),
                        ),
                )
            })
            .into_any_element(),
    )
}

/// Maps a partial read to the one line worth showing. A complete list returns `None`: a successful
/// non-empty screen must not narrate completeness, and a successful empty list has its own concise
/// empty state elsewhere.
pub(super) fn partial_status(outcome: &ReposOutcome) -> Option<(bool, String)> {
    match &outcome.readiness {
        ReposReadiness::Complete => None,
        ReposReadiness::Partial { reason } => Some((
            true,
            match reason {
                PartialReason::PageFailed { .. } if outcome.repositories.is_empty() => {
                    "No repositories could be loaded.".to_string()
                }
                PartialReason::PageFailed { .. } => "Could not load more repositories.".to_string(),
                PartialReason::SsoPartial { organizations } => format!(
                    "Authorize your token for {} on GitHub, then retry.",
                    organizations.join(", ")
                ),
            },
        )),
    }
}

/// The collapsed rail's overflow trigger and menu.
///
/// The menu is drawn here with Ely's public theme tokens (overlay surface, border, elevation and
/// menu width), and the shell owns its open state, focus and keys. Ely's `OverflowMenu` keeps a
/// private focus takeover; a sidebar repaint during the collapse animation could re-arm it and
/// leave Escape or a window change unable to close the panel. Owning the state keeps every
/// dismissal path explicit (and testable) while the look still follows the theme.
pub(super) struct OverflowMenuView<'a> {
    pub shell: gpui::Entity<super::Shell>,
    pub route: &'a crate::workspace::Route,
    pub focus: &'a FocusHandle,
    pub menu_focus: &'a FocusHandle,
    pub open: std::rc::Rc<std::cell::Cell<bool>>,
    pub menu_open: bool,
    pub cursor: usize,
    pub viewport: gpui::Size<gpui::Pixels>,
}

pub(super) fn overflow(view: OverflowMenuView<'_>, cx: &App) -> AnyElement {
    let OverflowMenuView {
        shell,
        route,
        focus,
        menu_focus,
        open,
        menu_open,
        cursor,
        viewport,
    } = view;
    let theme = cx.theme();
    let colors = &theme.colors;
    let this = shell.clone();
    let toggle = {
        let this = this.clone();
        let open = open.clone();
        move |window: &mut Window, cx: &mut App| {
            let opening = !open.get();
            open.set(opening);
            this.update(cx, |shell, cx| {
                if opening {
                    shell.open_sidebar_menu(window, cx);
                } else {
                    shell.close_sidebar_menu(window, cx);
                }
            });
        }
    };
    let trigger = div()
        .id("sidebar-more-trigger")
        .debug_selector(|| "sidebar-more".to_string())
        .flex()
        .flex_none()
        .justify_center()
        .pl(px(SIDEBAR_PADDING))
        .w_full()
        .child(
            div()
                .id("sidebar-more-button")
                .debug_selector(|| "sidebar-more-button".to_string())
                // The focus handle belongs to the actionable button, not the layout wrapper:
                // dismissal returns here and Enter/Space can reopen the menu immediately.
                .track_focus(focus)
                .size(px(SIDEBAR_RAIL_ITEM_SIZE))
                .flex_none()
                // The slot lays out its own glyph: the trigger's centring only centres the 28px
                // box, so without this the flex-none icon sits in the slot's top-left corner.
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme.radius(Radius::Sm))
                // The collapsed More loses its visible outline, but keeps a transparent border so
                // the box model, the 28px square and the keyboard focus ring are unchanged.
                .border_1()
                .border_color(transparent_black())
                .tab_index(0)
                .role(Role::Button)
                .aria_label("More")
                .cursor_pointer()
                .focus(interaction::focus_ring(cx))
                .hover(move |style| style.bg(colors.hover))
                .active(interaction::pressed_fill(cx))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(move |_, window, cx| toggle(window, cx))
                .child(
                    div()
                        .debug_selector(|| "more-icon".to_string())
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(IconName::Ellipsis)
                                .size(IconSize::Sm)
                                .color(colors.fg_muted),
                        ),
                )
                .tooltip(ui_tooltip("More")),
        )
        .text_color(colors.fg_muted);

    if !menu_open {
        return trigger.into_any_element();
    }

    let entries = [
        (
            "Notifications",
            IconName::Bell,
            Some(crate::workspace::Route::Notifications),
        ),
        (
            "Issues",
            IconName::CircleDot,
            Some(crate::workspace::Route::Issues),
        ),
        (
            "PRs",
            IconName::GitPullRequest,
            Some(crate::workspace::Route::PullRequests),
        ),
        (
            "Toggle theme",
            if theme.is_dark() {
                IconName::Sun
            } else {
                IconName::Moon
            },
            None,
        ),
        ("New", IconName::Plus, None),
    ];
    let row_height = theme.control_height(ely_core::theme::ControlSize::Md);
    let rows = entries
        .into_iter()
        .enumerate()
        .map(|(index, (label, icon, target))| {
            let active = target.as_ref().is_some_and(|target| route == target);
            let theme_toggle = index == 3;
            let disabled = target.is_none() && !theme_toggle;
            let highlighted = cursor == index && !disabled;
            let this = this.clone();
            let run = {
                let this = this.clone();
                let open = open.clone();
                let target = target.clone();
                move |window: &mut Window, cx: &mut App| {
                    open.set(false);
                    this.update(cx, |shell, cx| {
                        if theme_toggle {
                            shell.close_sidebar_menu(window, cx);
                            shell.toggle_theme(window, cx);
                        } else {
                            shell.pick_sidebar_menu(target.clone(), window, cx);
                        }
                    });
                }
            };
            let row = div()
                .id(("sidebar-menu-row", index))
                .debug_selector(move || format!("menu-row-{label}"))
                .flex()
                .items_center()
                .gap_2()
                .h(row_height)
                .w_full()
                .min_w_0()
                .px_2()
                .rounded(theme.radius(Radius::Md))
                .text_color(if disabled {
                    colors.fg_subtle
                } else {
                    colors.fg
                })
                .when(highlighted, |row| row.bg(colors.hover))
                .when(active && !disabled, |row| {
                    row.font_weight(FontWeight::MEDIUM)
                })
                .when(disabled, |row| row.opacity(0.45))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(14.0))
                        .child(Icon::new(icon).size(IconSize::Sm).color(if disabled {
                            colors.fg_subtle
                        } else {
                            colors.fg_muted
                        })),
                )
                .child(div().flex_1().min_w_0().child(Ellipsis::new(label)));
            if disabled {
                row.aria_description("Creating resources is not available in this round.")
                    .into_any_element()
            } else {
                row.role(Role::Button)
                    .aria_label(label)
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(move |_, window, cx| run(window, cx))
                    .when(active && !theme_toggle, |row| {
                        row.child(Icon::new(IconName::Check).size(IconSize::Xs))
                    })
                    .into_any_element()
            }
        })
        .collect::<Vec<_>>();

    let panel = div()
        .id("sidebar-menu-panel")
        .debug_selector(|| "menu-panel-0".to_string())
        .track_focus(menu_focus)
        .relative()
        .occlude()
        .w(theme.menu_width())
        .p_1()
        .flex()
        .flex_col()
        .gap_0p5()
        .rounded(theme.radius(Radius::Lg))
        .bg(colors.overlay)
        .border_1()
        .border_color(colors.border)
        .shadow(theme.elevation(ely_core::theme::Elevation::Floating))
        .text_size(theme.text_size(TextSize::Sm))
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_key_down({
            let this = this.clone();
            let open = open.clone();
            move |event, window, cx| {
                let key = event.keystroke.key.as_str();
                match key {
                    // Keep Tab inside the menu while it is open: the panel and its trigger are the
                    // only reachable stops, and the highlight stays the item keyboard Enter runs.
                    "tab" => {
                        cx.stop_propagation();
                    }
                    "escape" => {
                        open.set(false);
                        this.update(cx, |shell, cx| shell.close_sidebar_menu(window, cx));
                        cx.stop_propagation();
                    }
                    "down" | "up" => {
                        let by = if key == "down" { 1 } else { -1 };
                        this.update(cx, |shell, cx| {
                            shell.move_sidebar_menu_cursor(by, cx);
                        });
                        cx.stop_propagation();
                    }
                    "enter" | "space" if !event.keystroke.modifiers.modified() => {
                        this.update(cx, |shell, cx| {
                            shell.pick_sidebar_menu_cursor(window, cx);
                        });
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }
        })
        .children(rows);

    // One raised layer: the full-window dismissal shield first, then the panel above it. Sharing
    // the layer keeps their stacking together, so the press and its release both land on the
    // shield (or the panel) and never on the row underneath.
    let shield = {
        let this = this.clone();
        let open = open.clone();
        div()
            .id("sidebar-menu-dismiss")
            .debug_selector(|| "sidebar-menu-dismiss".to_string())
            .absolute()
            .top_0()
            .left_0()
            .w(viewport.width)
            .h(viewport.height)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_mouse_up(MouseButton::Left, move |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                open.set(false);
                this.update(cx, |shell, cx| shell.close_sidebar_menu(window, cx));
            })
    };
    trigger
        .child(
            gpui::deferred(
                gpui::anchored()
                    .position(gpui::Point::default())
                    .child(
                        div()
                            .relative()
                            .w(viewport.width)
                            .h(viewport.height)
                            .child(shield)
                            .child(
                                gpui::anchored()
                                    .position(gpui::Point::new(px(SIDEBAR_PADDING), px(0.0)))
                                    .anchor(gpui::Anchor::BottomLeft)
                                    .snap_to_window()
                                    .child(panel),
                            ),
                    )
                    .snap_to_window(),
            )
            .with_priority(1),
        )
        .into_any_element()
}

/// The repository scroll group: the only part of the sidebar that scrolls. A transparent overlay
/// routes wheel deltas through the shared smoothing instead of GPUI's per-event jump.
pub(super) fn repository_group(
    rows: Vec<AnyElement>,
    scroll: &ScrollHandle,
    smooth: Motion<ScrollHandle>,
    scrollbar: AnyElement,
    on_hover: impl Fn(bool, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let gap = cx.theme().control_height(ely_core::theme::ControlSize::Sm) / 12.0;
    div()
        .id("repo-scroll-region")
        .debug_selector(|| "repo-scroll-region".to_string())
        .on_hover(move |hovered, _, cx| on_hover(*hovered, cx))
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(
            div()
                .id("repo-scroll-list")
                .debug_selector(|| "repo-scroll".to_string())
                .flex()
                .flex_col()
                .gap(gap)
                .size_full()
                .overflow_y_scroll()
                .overflow_x_hidden()
                .track_scroll(scroll)
                .children(rows),
        )
        .child(scroll::wheel_overlay("repo", gpui::Axis::Vertical, smooth))
        // Painted last: the thumb keeps its own hit target above the transparent wheel listener.
        .child(scrollbar)
        .into_any_element()
}

/// A thin, low-contrast rule between the repository viewport and the fixed footer.
fn footer_divider(cx: &App) -> AnyElement {
    div()
        .debug_selector(|| "sidebar-footer-divider".to_string())
        .flex_none()
        .w_full()
        .flex()
        .flex_col()
        // Equal spacers on both sides of the rule. The column's own gap adds below the whole
        // band, so the lower spacer is shortened by exactly that much: the rendered space from
        // the list to the rule equals the space from the rule to the identity in both modes.
        .pt(px(FOOTER_DIVIDER_SPACE))
        .pb(px(FOOTER_DIVIDER_SPACE - SIDEBAR_ROW_GAP))
        // The rule uses the same lane as every row background: 8px from the client's left edge and
        // flush to the column's right edge, because the island gap supplies the matching right
        // margin. Insetting both sides by the left padding alone would centre the rule inside the
        // column and leave it ~4px left of the visible sidebar area's midpoint.
        .pl(px(SIDEBAR_PADDING))
        .pr(px(0.0))
        .child(
            div()
                .debug_selector(|| "sidebar-footer-divider-rule".to_string())
                .w_full()
                .h(px(FOOTER_DIVIDER_HEIGHT))
                .bg(cx.theme().colors.border),
        )
        .into_any_element()
}

/// The whole fixed column, from top navigation to the quick entries.
#[allow(clippy::too_many_arguments)]
pub(super) fn sidebar(
    active_layer: AnyElement,
    nav: AnyElement,
    // Loading, partial, failed, empty or pin-save state only. A healthy list has no fixed line
    // above its viewport: the counts live on the group titles that scroll with their rows.
    status: Option<AnyElement>,
    repositories: AnyElement,
    account: AnyElement,
    quarters: AnyElement,
    frame: SidebarFrame,
    cx: &App,
) -> AnyElement {
    div()
        .debug_selector(|| "sidebar".to_string())
        .relative()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(frame.width))
        .h_full()
        .min_h_0()
        .overflow_x_hidden()
        .gap(px(SIDEBAR_ROW_GAP))
        .pt(px(SIDEBAR_PADDING))
        .pb(px(SIDEBAR_PADDING))
        .child(active_layer)
        .child(nav)
        .when_some(
            status.filter(|_| frame.expansion > 0.0),
            |sidebar, status| {
                sidebar.child(
                    div()
                        .flex_none()
                        .overflow_hidden()
                        .opacity(frame.expansion)
                        .child(status),
                )
            },
        )
        .child(repositories)
        // The divider owns its full band; the column gap is cancelled for this child so the rule
        // has equal space above and below in both modes.
        .child(
            div()
                .flex_none()
                .mt(px(-SIDEBAR_ROW_GAP))
                .child(footer_divider(cx)),
        )
        .child(account)
        .child(quarters)
        .into_any_element()
}
