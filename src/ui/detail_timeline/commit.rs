//! The author, subject and signature status inside a committed timeline row.

use ely_core::{
    data_display::Tone,
    theme::{ActiveTheme, AvatarSize, TextSize},
};
use gpui::{AnyElement, App, Div, ParentElement, SharedString, Styled, div, prelude::*};

use crate::app::{avatar::AvatarKey, pages::PageAvatars};
use crate::domain::issue_detail::{IssueAuthor, TimelineEvent};
use crate::ui::{
    avatar::{AvatarShape, AvatarSlot},
    badge::Badge,
    script_runs,
    tooltip::ui_tooltip,
};

pub(super) fn render(
    id: &str,
    event: &TimelineEvent,
    timestamp: Option<AnyElement>,
    avatars: &PageAvatars,
    cx: &mut App,
) -> Div {
    let theme = cx.theme();
    let text_size = theme.text_size(TextSize::Xs);
    let mono = theme.mono_family.clone();
    // The CJK half of a subject must come from the bundled app family itself, not from the
    // theme's UI family name resolved against the system collection.
    let ui = gpui::SharedString::from(crate::platform::fonts::UI_FAMILY);
    let muted = theme.colors.fg_muted;
    let foreground = theme.colors.fg;
    // Older snapshots only have the Git author name and subject.
    let author = event.commit.as_ref().and(event.actor.as_ref());
    let name = author
        .map(|author| author.login.as_str())
        .or(event.actor_name.as_deref())
        .unwrap_or("Unknown author");
    let key = author
        .and_then(|author| author.id.zip(author.avatar_url.as_ref()))
        .map(|(id, url)| AvatarKey::new("github.com", id, url.clone()));
    let avatar_id = format!("{id}-avatar");
    let shape = if author.is_some_and(IssueAuthor::is_bot) {
        AvatarShape::RoundedSquare
    } else {
        AvatarShape::Circle
    };
    let avatar = avatars.element_with_shape(
        &avatar_id,
        &avatar_id,
        name,
        key,
        AvatarSlot::Size(AvatarSize::Xs),
        shape,
        cx,
    );
    let subject = event.detail.as_deref().unwrap_or("Commit");
    // A commit subject is code-styled, but GitHub subjects mix Latin and Chinese. GPUI's Windows
    // fallback list only reads the system collection, so Chinese would come from an installed OS
    // face instead of the bundled UI font. Shape each script with its own explicit run: Google
    // Sans Code for Latin/code text, Githux UI for Han and CJK punctuation. The surrounding text
    // style still supplies size, line height and native truncation.
    let runs = script_runs::runs(subject, &ui, &mono, foreground);
    let subject_id = format!("{id}-subject");
    let verified_id = format!("{id}-verified");
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .text_size(text_size)
        .text_color(muted)
        .child(
            div()
                .id(SharedString::from(format!("{id}-author")))
                .flex_none()
                .tooltip(ui_tooltip(name.to_owned()))
                .child(avatar),
        )
        .child(
            div()
                .id(SharedString::from(subject_id.clone()))
                .debug_selector(move || subject_id.clone())
                .min_w_0()
                .truncate()
                .font_family(mono)
                .text_color(foreground)
                .tooltip(ui_tooltip(subject.to_owned()))
                .child(gpui::StyledText::new(subject.to_owned()).with_runs(runs)),
        )
        .when(
            event.commit.as_ref().and_then(|commit| commit.verified) == Some(true),
            |row| {
                row.child(
                    div()
                        .debug_selector(move || verified_id.clone())
                        .flex_none()
                        .child(Badge::new("Verified").tone(Tone::Success).outline()),
                )
            },
        )
        .children(timestamp.map(|time| div().flex_none().child(time)))
}
