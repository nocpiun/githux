//! Native title-bar adapter. AppWindow owns the Tall path; legacy DWM is a fallback.

use ely_core::theme::Theme;
use gpui::{Hsla, Window};
use windows::core::Result;

#[path = "caption_legacy.rs"]
mod legacy;
#[path = "caption_tall.rs"]
mod tall;

pub use legacy::CaptionArea;

pub fn install(window: &Window, background: gpui::Hsla, foreground: gpui::Hsla) -> Result<()> {
    match tall::install(window, background, foreground) {
        Ok(()) => Ok(()),
        Err(error) => {
            eprintln!("Tall caption unavailable; trying legacy DWM: {error}");
            legacy::install(window, background, foreground)
        }
    }
}

/// Applies Ely's resolved target immediately, while the client continues its theme fade.
pub fn set_theme(window: &Window, theme: &Theme) {
    let (background, foreground) = theme_colors(theme);
    tall::set_theme(window, background, foreground, theme.is_dark());
    legacy::set_theme(window, background, foreground, theme.is_dark());
}

fn theme_colors(theme: &Theme) -> (Hsla, Hsla) {
    // `theme.colors` still holds the previous frame when Shell calls this after `set_mode`.
    let target = theme.palette();
    (target.bg, target.fg)
}

pub fn area(window: &Window) -> Option<CaptionArea> {
    tall::area(window).or_else(|| legacy::area(window))
}

pub fn height(window: &Window) -> f32 {
    tall::area(window).map_or(crate::ui::geometry::TITLEBAR_HEIGHT, |area| area.bottom)
}

pub fn content_top_inset(window: &Window) -> f32 {
    if tall::area(window).is_some() {
        0.0
    } else {
        legacy::content_top_inset(window)
    }
}

pub fn shutdown() {
    tall::shutdown();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{app, ui::Shell};
    use ely_core::theme::{ActiveTheme, Mode, Palette};
    use gpui::TestAppContext;

    #[gpui::test]
    fn caption_colors_follow_rapid_shell_toggles_before_the_first_fade_frame(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            ely_core::init_for_tests(cx);
            app::theme::install(cx);
            Theme::set_high_contrast(true, cx);
        });
        let (shell, cx) = cx.add_window_view(Shell::new);
        shell.update_in(cx, |shell, window, cx| {
            let dark = app::theme::geek_neutral();
            let light = Palette::light(true);
            let startup = (dark.bg, dark.fg);
            assert_eq!(theme_colors(cx.theme()), startup);
            for (mode, expected) in [
                (Mode::Light, &light),
                (Mode::Dark, &dark),
                (Mode::Light, &light),
                (Mode::Dark, &dark),
            ] {
                shell.toggle_theme(window, cx);
                let theme = cx.theme();
                assert_eq!(theme.mode(), mode);
                assert_eq!((theme.colors.bg, theme.colors.fg), startup);
                assert_eq!(theme_colors(theme), (expected.bg, expected.fg));
            }
        });
    }
}
