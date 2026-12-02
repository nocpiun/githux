use ely_core::{
    buttons::{Button, ButtonVariant},
    forms::PasswordInput,
    overlays::Dialog,
    theme::{ActiveTheme, AvatarSize, ControlSize, Radius, TextSize},
    typography::Ellipsis,
};
use gpui::{
    AnyElement, App, Entity, Focusable, FontWeight, Hsla, IntoElement, ParentElement, Styled, div,
    prelude::*, px,
};

use super::{
    SettingsBinding,
    binding::{FormMode, SettingsAction},
};
use crate::{
    domain::AccountSummary,
    domain::account::AuthorizationState,
    ui::{
        accounts::StatusTone,
        avatar::{AvatarShape, AvatarSlot, AvatarView, avatar},
    },
};

/// What a saved account row says about the stored credential, and how loudly.
///
/// `PendingVerification` only means the saved identity was restored and this run has not verified
/// it yet. That is the ordinary state right after a restart, not a problem: the automatic
/// repository read may use the credential successfully, but a cached or unrelated read is not
/// verification evidence and must never be presented as one. So it stays neutral (muted copy) and
/// the explicit `Revalidate` control remains the way to prove current access. Warning colour is
/// reserved for states the user can act on because access is actually missing or rejected.
pub(super) fn authorization(state: &AuthorizationState) -> (&'static str, StatusTone) {
    use crate::domain::error::GitHubError;
    match state {
        AuthorizationState::Verified => ("Verified in this session", StatusTone::Success),
        // Deliberately not "Revalidate to check": the row already carries a Revalidate button, and
        // an unverified restored credential is not an error to warn about.
        AuthorizationState::PendingVerification => {
            ("Not verified in this session", StatusTone::Info)
        }
        AuthorizationState::MissingCredential => {
            ("Credential missing · Replace PAT", StatusTone::Warning)
        }
        AuthorizationState::CredentialUnavailable => (
            "Credential unavailable · Revalidate or replace PAT",
            StatusTone::Warning,
        ),
        AuthorizationState::VerificationFailed(GitHubError::Unauthorized) => (
            "Authorization expired or rejected · Replace PAT",
            StatusTone::Warning,
        ),
        AuthorizationState::VerificationFailed(
            GitHubError::Network { .. } | GitHubError::Timeout { .. },
        ) => (
            "Could not connect · Revalidate when connected",
            StatusTone::Warning,
        ),
        AuthorizationState::VerificationFailed(_) => (
            "Verification failed · Revalidate or replace PAT",
            StatusTone::Warning,
        ),
    }
}

fn tone_color(tone: StatusTone, cx: &App) -> Hsla {
    let colors = &cx.theme().colors;
    match tone {
        StatusTone::Info => colors.fg_muted,
        StatusTone::Success => colors.success,
        StatusTone::Warning => colors.warning,
        StatusTone::Error => colors.danger,
    }
}

/// One hairline. Drawn as its own element rather than as a row/form border so a closed form leaves
/// no trailing rule and an open one adds exactly one rule between the list and the form instead of
/// stacking a row border and a form border on top of each other.
fn divider(selector: impl Fn() -> String + 'static, cx: &App) -> AnyElement {
    div()
        .debug_selector(selector)
        .w_full()
        .flex_none()
        .h(px(1.0))
        .bg(cx.theme().colors.border)
        .into_any_element()
}

fn name(summary: &AccountSummary) -> String {
    summary
        .identity
        .display_name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(&summary.identity.login)
        .to_owned()
}

fn identity(
    summary: &AccountSummary,
    current: bool,
    image: Option<gpui::ImageSource>,
    cx: &App,
) -> AnyElement {
    let id = summary.identity.key.id;
    let display = name(summary);
    div()
        .flex()
        .items_center()
        .gap_3()
        .min_w_0()
        .flex_1()
        .child(avatar(
            AvatarView {
                id: &format!("settings-face-{id}"),
                selector: &format!("settings-face-{id}"),
                image,
                name: &display,
                slot: AvatarSlot::Size(AvatarSize::Sm),
                shape: AvatarShape::Circle,
            },
            cx,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .font_weight(FontWeight::MEDIUM)
                                .child(Ellipsis::new(display)),
                        )
                        .when(current, |row| {
                            row.child(
                                div()
                                    .flex_none()
                                    .text_size(px(12.0))
                                    .debug_selector(move || format!("settings-current-{id}"))
                                    .text_color(cx.theme().colors.success)
                                    .child("✓ Current"),
                            )
                        }),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(12.0))
                        .text_color(cx.theme().colors.fg_muted)
                        .child(Ellipsis::new(format!("@{}", summary.identity.login))),
                ),
        )
        .into_any_element()
}

/// The submit action when pressing it cannot do anything yet.
///
/// Ely's disabled button dims the whole control to 45% opacity, which leaves the primary label at
/// roughly 1.6:1 over its own fill in both palettes — unreadable. The unavailable state therefore
/// uses the same control metrics as a button but draws full-opacity `fg_muted` on `sunken`, keeps
/// the primary-fill accent only for the actionable state, and is not a tab stop (exactly like
/// Ely's disabled button). It still exposes its name and the reason to assistive technology.
fn unavailable_submit(label: &'static str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let colors = &theme.colors;
    div()
        .id("settings-submit-unavailable-control")
        .role(gpui::Role::Button)
        .aria_label(label)
        .aria_description("Paste a Classic PAT before verifying.")
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(theme.control_height(ControlSize::Md))
        .px(theme.control_padding(ControlSize::Md))
        .rounded(theme.radius(Radius::Md))
        .border_1()
        .border_color(colors.border)
        .bg(colors.sunken)
        .text_size(theme.text_size(TextSize::Base))
        .font_weight(FontWeight::MEDIUM)
        .text_color(colors.fg_muted)
        .cursor_not_allowed()
        .child(label)
        .into_any_element()
}

/// One operation message: under the list while idle, inside the open dialog while it acts.
/// Suppress only the controller's informational startup line until this page has done something.
/// Errors and warnings are real state (an automatic read may already have failed) and must never
/// be hidden merely because the user has not acted yet.
fn status_message(binding: &Entity<SettingsBinding>, cx: &App) -> Option<AnyElement> {
    let activity = binding.read(cx).activity;
    let controller = binding.read(cx).controller.clone();
    let snapshot = controller.read(cx).snapshot();
    let status = snapshot.status.as_ref()?;
    if !activity && status.tone == StatusTone::Info {
        return None;
    }
    Some(
        div()
            .id("settings-status")
            .debug_selector(|| "settings-status".into())
            .role(gpui::Role::Status)
            .text_size(px(12.0))
            .text_color(tone_color(status.tone, cx))
            .child(status.text.clone())
            .into_any_element(),
    )
}

pub(super) fn content(binding: Entity<SettingsBinding>, cx: &mut App) -> AnyElement {
    let controller = binding.read(cx).controller.clone();
    let snapshot = controller.read(cx).snapshot().clone();
    let busy = controller.read(cx).busy();
    let mode = binding.read(cx).mode.clone();
    let add = SettingsBinding::action(binding.clone(), |this, window, cx| {
        this.open(FormMode::Add, window, cx)
    });
    let add_focus = binding.read(cx).add_focus.clone();
    let muted = cx.theme().colors.fg_muted;
    let header = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .justify_between()
                .gap_3()
                .child(
                    div().min_w_0().flex_1().child(
                        div()
                            .text_size(px(18.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Accounts"),
                    ),
                )
                .child(
                    div()
                        .debug_selector(|| "settings-add-account".into())
                        .flex_none()
                        .child(
                            Button::new("settings-add", "Add account")
                                .focus_handle(&add_focus)
                                .disabled(busy)
                                .primary()
                                .on_click(move |_, window, cx| add(window, cx)),
                        ),
                ),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .text_color(muted)
                .child("Choose the account used for GitHub reads, or add another identity."),
        );
    let mut list = div().w_full().min_w_0().flex().flex_col().child(
        div()
            .pb_2()
            .font_weight(FontWeight::SEMIBOLD)
            .child("Saved accounts"),
    );
    if snapshot.accounts.is_empty() {
        list = list.child(
            div()
                .py_2p5()
                .child("No saved accounts. Add an account to get started."),
        );
    }
    for (index, summary) in snapshot.accounts.iter().enumerate() {
        let key = summary.identity.key.clone();
        let id = key.id;
        let current = snapshot.active.as_ref() == Some(&key);
        let replace_focus = binding.update(cx, |this, cx| {
            this.replace_focus
                .entry(key.clone())
                .or_insert_with(|| cx.focus_handle().tab_stop(true))
                .clone()
        });
        let replace_key = key.clone();
        let replace_binding = binding.clone();
        let select_binding = binding.clone();
        let select_key = key.clone();
        let revalidate_binding = binding.clone();
        let revalidate_key = key.clone();
        let image = crate::ui::avatar::account_key(&summary.identity).and_then(|key| {
            match controller.update(cx, |this, _| this.avatar(key)) {
                crate::app::avatar::AvatarState::Ready(image) => {
                    Some(gpui::ImageSource::Image(image))
                }
                _ => None,
            }
        });
        let (state, tone) = authorization(&summary.authorization);
        let identity = identity(summary, current, image, cx);
        let actions = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .min_w_0()
            .max_w_full()
            .when(!current, |row| {
                row.child(
                    div()
                        .debug_selector(move || format!("settings-switch-{id}"))
                        .child(
                            Button::new(("settings-switch", id), "Switch")
                                .size(ControlSize::Sm)
                                .disabled(busy)
                                .on_click(move |_, _, cx| {
                                    select_binding
                                        .update(cx, |this, cx| this.select(select_key.clone(), cx))
                                }),
                        ),
                )
            })
            .child(
                Button::new(("settings-revalidate", id), "Revalidate")
                    .size(ControlSize::Sm)
                    .disabled(busy)
                    .on_click(move |_, _, cx| {
                        revalidate_binding
                            .update(cx, |this, cx| this.revalidate(revalidate_key.clone(), cx))
                    }),
            )
            .child(
                Button::new(("settings-replace", id), "Replace PAT")
                    .size(ControlSize::Sm)
                    .disabled(busy)
                    .focus_handle(&replace_focus)
                    .on_click(move |_, window, cx| {
                        replace_binding.update(cx, |this, cx| {
                            this.open(FormMode::Replace(replace_key.clone()), window, cx)
                        })
                    }),
            );
        if index > 0 {
            list = list.child(divider(move || format!("settings-account-rule-{id}"), cx));
        }
        list = list.child(
            div()
                .id(("settings-account", id))
                .debug_selector(move || format!("settings-account-{id}"))
                .role(gpui::Role::Group)
                .aria_label(format!("{} (@{})", name(summary), summary.identity.login))
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1p5()
                .py_2p5()
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .gap_3()
                        .items_center()
                        .justify_between()
                        .child(identity)
                        .child(actions),
                )
                .child(
                    div()
                        .debug_selector(move || format!("settings-account-status-{id}"))
                        .w_full()
                        .min_w_0()
                        .text_size(px(12.0))
                        .text_color(tone_color(tone, cx))
                        .child(state),
                ),
        );
    }
    let mut body = div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_4()
        .child(list);
    // The operation message belongs to the open dialog. With no dialog it stays under the list,
    // because an automatic read may already have failed before the user acted.
    if mode.is_none() {
        body = body.children(status_message(&binding, cx));
    }
    div()
        .id("settings-accounts-content")
        .debug_selector(|| "settings-accounts-content".into())
        .w_full()
        .min_w_0()
        .max_w(px(720.0))
        .flex()
        .flex_col()
        .gap_5()
        .child(header)
        .child(body)
        .into_any_element()
}

/// The token dialog. It is an application modal: Ely's `Dialog` paints a full-window scrim, traps
/// Tab, owns Escape and hands focus back. The saved-account list stays exactly where it was; no
/// part of the token form is laid out inline.
pub(super) fn dialog(binding: Entity<SettingsBinding>, cx: &mut App) -> Option<AnyElement> {
    let mode = binding.read(cx).mode.clone()?;
    let controller = binding.read(cx).controller.clone();
    let snapshot = controller.read(cx).snapshot().clone();
    let busy = controller.read(cx).busy();
    let replacing = matches!(mode, FormMode::Replace(_));
    let input = binding.read(cx).input.clone();
    if input.read(cx).is_disabled() != busy {
        input.update(cx, |input, cx| input.set_disabled(busy, cx));
    }
    let has_value = !input.read(cx).text().trim().is_empty();
    let help = binding.read(cx).help;
    let help_focus = binding.read(cx).help_focus.clone();
    let help_binding = binding.clone();
    let submit =
        SettingsBinding::action(binding.clone(), |this, window, cx| this.submit(window, cx));
    let help_controller = controller.clone();
    let mut form = div()
        .id("settings-pat-form")
        .debug_selector(|| "settings-pat-form".into())
        .flex()
        .flex_col()
        .gap_2p5()
        .min_w_0()
        .w_full();
    if let FormMode::Replace(key) = &mode
        && let Some(target) = snapshot
            .accounts
            .iter()
            .find(|summary| &summary.identity.key == key)
    {
        form = form.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(identity(target, false, None, cx))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(cx.theme().colors.fg_muted)
                        .child("Replacing this account only."),
                ),
        );
    }
    form = form
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .w_full()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(cx.theme().colors.fg_muted)
                        .child("Classic personal access token"),
                )
                .child(
                    div()
                        .id("settings-token-field")
                        .debug_selector(|| "settings-token-field".into())
                        .w_full()
                        .min_w_0()
                        .child(PasswordInput::new(&input)),
                )
                .when_some(binding.read(cx).field_error, |form, error| {
                    form.child(
                        div()
                            .debug_selector(|| "settings-field-error".into())
                            .text_size(px(12.0))
                            .text_color(cx.theme().colors.danger)
                            .child(error),
                    )
                })
                .children(status_message(&binding, cx)),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(cx.theme().colors.fg_muted)
                .child("Verified before it is saved. The token stays masked and is not written to logs."),
        )
        // A link is only as wide as its label, so it lines up with the form's left edge instead of
        // being stretched and centred by a column layout.
        .child(
            div().flex().w_full().child(
                div()
                    .debug_selector(|| "settings-help-link".into())
                    .flex()
                    .flex_none()
                    .child(
                        Button::new("settings-help", "About Classic PAT and permissions")
                            .variant(ButtonVariant::Link)
                            .focus_handle(&help_focus)
                            .on_click(move |_, _, cx| {
                                help_binding.update(cx, |this, cx| {
                                    this.help = !this.help;
                                    cx.notify();
                                })
                            }),
                    ),
            ),
        )
        .when(help, |form| {
            form.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_size(px(12.0))
                    .text_color(cx.theme().colors.fg_muted)
                    .child("Public repositories need no extra scope. Private repositories need repo, which also grants write access. Notifications and organization SSO may require additional authorization.")
                    .child(
                        div().flex().w_full().child(
                            div()
                                .debug_selector(|| "settings-create-pat-link".into())
                                .flex()
                                .flex_none()
                                .child(
                                    Button::new("settings-create-pat", "Create a Classic PAT on GitHub")
                                        .variant(ButtonVariant::Link)
                                        .on_click(move |_, _, cx| {
                                            help_controller
                                                .update(cx, |this, cx| this.open_pat_help(cx))
                                        }),
                                ),
                        ),
                    ),
            )
        });
    let title = if replacing {
        "Replace personal access token"
    } else {
        "Add account"
    };
    let cancel_label = if replacing {
        "Cancel replacement"
    } else {
        "Cancel"
    };
    let submit_label = if busy {
        "Verifying…"
    } else if replacing {
        "Verify and replace"
    } else {
        "Verify and add"
    };
    let submit_control = submit_control(submit_label, has_value, busy, submit, cx);
    let on_close =
        SettingsBinding::action(binding.clone(), |this, window, cx| this.close(window, cx));
    Some(
        Dialog::new("settings-account-dialog", title, move |window, cx| {
            on_close(window, cx)
        })
        .focus_first(input.read(cx).focus_handle(cx))
        .child(form)
        .action(move |close| {
            div()
                .debug_selector(|| "settings-cancel".into())
                .flex()
                .flex_none()
                .child(
                    Button::new("settings-cancel", cancel_label)
                        .on_click(move |_, window, cx| close(window, cx)),
                )
        })
        .action(move |_| submit_control)
        .into_any_element(),
    )
}

/// The form's submit control. Only a pressable submit keeps the primary fill; a busy or not-yet-
/// valid one stays readable instead of being dimmed to Ely's 45% disabled opacity.
fn submit_control(
    label: &'static str,
    has_value: bool,
    busy: bool,
    submit: SettingsAction,
    cx: &App,
) -> AnyElement {
    if busy {
        return div()
            .debug_selector(|| "settings-submit-busy".into())
            .flex()
            .flex_none()
            .child(
                Button::new("settings-submit", label)
                    .primary()
                    .loading(true)
                    .on_click(move |_, window, cx| submit(window, cx)),
            )
            .into_any_element();
    }
    if !has_value {
        return div()
            .debug_selector(|| "settings-submit-unavailable".into())
            .flex()
            .flex_none()
            .child(unavailable_submit(label, cx))
            .into_any_element();
    }
    div()
        .debug_selector(|| "settings-submit-ready".into())
        .flex()
        .flex_none()
        .child(
            Button::new("settings-submit", label)
                .primary()
                .on_click(move |_, window, cx| submit(window, cx)),
        )
        .into_any_element()
}
