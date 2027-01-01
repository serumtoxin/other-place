use gpui::{FontWeight, Hsla};

use crate::theme::{Palette, Style, c, ca};

pub struct ThemeDef {
    pub id: &'static str,
    pub palette: fn() -> Palette,
    pub style: Style,
    pub dark: Option<DarkVariant>,
}

pub struct DarkVariant {
    pub id: &'static str,
    pub oled_id: &'static str,
    pub palette: fn() -> Palette,
}

struct Base {
    light: bool,
    bg: Hsla,
    surface: Hsla,
    surface_2: Hsla,
    surface_3: Hsla,
    well: Hsla,
    border: Hsla,
    text: Hsla,
    text_muted: Hsla,
    text_dim: Hsla,
    accent: Hsla,
    accent_hover: Hsla,
    on_accent: Hsla,
    secondary: Hsla,
    marker: Hsla,
    on_marker: Hsla,
    live: Hsla,
    success: Hsla,
    danger: Hsla,
    alarm_bright: Hsla,
    alarm_dim: Hsla,
    shadow: Hsla,
    dots: Hsla,
}

fn build(b: Base) -> Palette {
    let (hover, mention, highlight, alt) = if b.light { (0.07, 0.35, 0.10, 0.03) } else { (0.08, 0.18, 0.13, 0.025) };
    Palette {
        bg: b.bg,
        surface: b.surface,
        surface_2: b.surface_2,
        surface_3: b.surface_3,
        well: b.well,
        hover: b.text.opacity(hover),
        border: b.border,
        text: b.text,
        text_muted: b.text_muted,
        text_dim: b.text_dim,
        accent: b.accent,
        accent_hover: b.accent_hover,
        accent_soft: b.accent.opacity(0.16),
        on_accent: b.on_accent,
        secondary: b.secondary,
        marker: b.marker,
        on_marker: b.on_marker,
        live: b.live,
        success: b.success,
        danger: b.danger,
        alarm_bright: b.alarm_bright,
        alarm_dim: b.alarm_dim,
        mention_bg: b.marker.opacity(mention),
        highlight_bg: b.secondary.opacity(highlight),
        alt_row: b.text.opacity(alt),
        overlay: b.bg.opacity(0.95),
        scrim: ca(0x00000073),
        scrim_strong: ca(0x00000099),
        media_bg: ca(0x000000c7),
        on_media: c(0xffffff),
        video_bg: c(0x000000),
        hud_scrim_top: ca(0x000000aa),
        hud_scrim_bottom: ca(0x000000d9),
        hud_scrim_end: ca(0x00000000),
        on_tag: c(0x000000),
        shadow: b.shadow,
        dots: b.dots,
    }
}

pub const INK_STYLE: Style = Style {
    light: true,
    border_w: 1.,
    radius_sm: 4.,
    radius_md: 6.,
    display_font: DISPLAY_FONT,
    display_weight: FontWeight::BOLD,
    mono_font: MONO_FONT,
    ui_font: MONO_FONT,
};

#[cfg(target_os = "macos")]
const MONO_FONT: &str = "Menlo";
#[cfg(not(target_os = "macos"))]
const MONO_FONT: &str = "DejaVu Sans Mono";

#[cfg(target_os = "macos")]
const DISPLAY_FONT: &str = "Hiragino Mincho ProN";
#[cfg(target_os = "windows")]
const DISPLAY_FONT: &str = "Georgia";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const DISPLAY_FONT: &str = "Noto Serif";

pub fn register_fonts(cx: &gpui::App) {
    #[cfg(not(target_os = "macos"))]
    {
        use std::borrow::Cow;
        let fonts = vec![
            Cow::Borrowed(&include_bytes!("../assets/fonts/DejaVuSansMono.ttf")[..]),
            Cow::Borrowed(&include_bytes!("../assets/fonts/DejaVuSansMono-Bold.ttf")[..]),
        ];
        if let Err(e) = cx.text_system().add_fonts(fonts) {
            log::warn!("couldn't load the bundled fonts: {e}");
        }
    }
    #[cfg(target_os = "macos")]
    let _ = cx;
}

pub static THEMES: &[ThemeDef] = &[
    ThemeDef {
        id: "ink",
        palette: ink_paper,
        style: INK_STYLE,
        dark: Some(DarkVariant { id: "ink-night", oled_id: "ink-oled", palette: ink_night }),
    },
];

pub(crate) fn ink_paper() -> Palette {
    build(Base {
        light: true,
        bg: c(0xede6d6),
        surface: c(0xf4efe3),
        surface_2: c(0xf8f4ea),
        surface_3: c(0xfbf8f1),
        well: c(0xe4dcca),
        border: c(0xc7c0b1),
        text: c(0x1c1b19),
        text_muted: c(0x575246),
        text_dim: c(0x5c574b),
        accent: c(0x485e2b),
        accent_hover: c(0x4e6630),
        on_accent: c(0xf4efe3),
        secondary: c(0x3d5a80),
        marker: c(0xc9a86a),
        on_marker: c(0x1c1b19),
        live: c(0xc63d1c),
        success: c(0x485e2b),
        danger: c(0xab3418),
        alarm_bright: c(0xd4aa00),
        alarm_dim: c(0x6f570c),
        shadow: c(0xd5cebf),
        dots: ca(0x1c1b19ff),
    })
}

fn ink_night() -> Palette {
    build(Base {
        light: false,
        bg: c(0x141312),
        surface: c(0x1b1917),
        surface_2: c(0x22201d),
        surface_3: c(0x2a2723),
        well: c(0x100f0e),
        border: c(0x34302b),
        text: c(0xe6dfcf),
        text_muted: c(0xa8a090),
        text_dim: c(0x948d7d),
        accent: c(0x86a25a),
        accent_hover: c(0x93ae66),
        on_accent: c(0x141312),
        secondary: c(0x9fb3c8),
        marker: c(0xc9a86a),
        on_marker: c(0x141312),
        live: c(0xe8603c),
        success: c(0x8fa58a),
        danger: c(0xe8603c),
        alarm_bright: c(0xffd633),
        alarm_dim: c(0x816a0e),
        shadow: c(0x000000),
        dots: ca(0xe6dfcfff),
    })
}
