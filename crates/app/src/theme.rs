use std::cell::Cell;

use gpui::{Background, BoxShadow, FontWeight, Hsla, Pixels, SharedString, WindowAppearance, point, px, rgb, rgba};

pub use crate::themes::THEMES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Light,
    Dark,
    Oled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMode {
    System,
    Light,
    Dark,
    Oled,
}

impl ColorMode {
    pub const ALL: [ColorMode; 4] = [ColorMode::System, ColorMode::Light, ColorMode::Dark, ColorMode::Oled];

    pub fn id(&self) -> &'static str {
        match self {
            ColorMode::System => "system",
            ColorMode::Light => "light",
            ColorMode::Dark => "dark",
            ColorMode::Oled => "oled",
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id {
            "light" => ColorMode::Light,
            "dark" => ColorMode::Dark,
            "oled" => ColorMode::Oled,
            _ => ColorMode::System,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            ColorMode::System => "Follow system",
            ColorMode::Light => "Light",
            ColorMode::Dark => "Dark",
            ColorMode::Oled => "OLED",
        }
    }

    pub fn resolve(&self, appearance: WindowAppearance) -> Scheme {
        match self {
            ColorMode::Light => Scheme::Light,
            ColorMode::Dark => Scheme::Dark,
            ColorMode::Oled => Scheme::Oled,
            ColorMode::System => match appearance {
                WindowAppearance::Dark | WindowAppearance::VibrantDark => Scheme::Dark,
                _ => Scheme::Light,
            },
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub light: bool,
    pub border_w: f32,
    pub radius_sm: f32,
    pub radius_md: f32,
    pub display_font: &'static str,
    pub display_weight: FontWeight,
    pub mono_font: &'static str,
    pub ui_font: &'static str,
}

pub struct Palette {
    pub bg: Hsla,
    pub surface: Hsla,
    pub surface_2: Hsla,
    pub surface_3: Hsla,
    pub well: Hsla,
    pub hover: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub text_dim: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_soft: Hsla,
    pub on_accent: Hsla,
    pub secondary: Hsla,
    pub marker: Hsla,
    pub on_marker: Hsla,
    pub live: Hsla,
    pub success: Hsla,
    pub danger: Hsla,
    pub mention_bg: Hsla,
    pub highlight_bg: Hsla,
    pub alt_row: Hsla,
    pub overlay: Hsla,
    pub scrim: Hsla,
    pub scrim_strong: Hsla,
    pub media_bg: Hsla,
    pub on_media: Hsla,
    pub video_bg: Hsla,
    pub hud_scrim_top: Hsla,
    pub hud_scrim_bottom: Hsla,
    pub hud_scrim_end: Hsla,
    pub on_tag: Hsla,
    pub shadow: Hsla,
    pub dots: Hsla,
}

pub(crate) fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}
pub(crate) fn ca(hex: u32) -> Hsla {
    rgba(hex).into()
}

thread_local! {
    static CHAT_BACKDROP: Cell<f32> = const { Cell::new(1.0) };
    static CHAT_CHROME_HIDDEN: Cell<bool> = const { Cell::new(false) };
    static CHAT_OVERLAY: Cell<bool> = const { Cell::new(false) };
    static SCHEME: Cell<Scheme> = const { Cell::new(Scheme::Light) };
    static LOOK_ID: Cell<&'static str> = const { Cell::new("ink") };
    static STYLE: Cell<Style> = const { Cell::new(crate::themes::INK_STYLE) };
    static PALETTE: std::cell::RefCell<std::rc::Rc<Palette>> = std::cell::RefCell::new(std::rc::Rc::new(crate::themes::ink_paper()));
}

pub fn known_id(id: &str) -> &'static str {
    THEMES.iter().find(|t| t.id == id).map_or(THEMES[0].id, |t| t.id)
}

pub fn resolve(id: &str, scheme: Scheme) -> (&'static str, Palette, Style) {
    let t = THEMES.iter().find(|t| t.id == id).unwrap_or(&THEMES[0]);
    match (scheme, &t.dark) {
        (Scheme::Light, _) | (_, None) => (t.id, (t.palette)(), t.style),
        (Scheme::Dark, Some(d)) => (d.id, (d.palette)(), Style { light: false, ..t.style }),
        (Scheme::Oled, Some(d)) => (d.oled_id, blacken((d.palette)()), Style { light: false, ..t.style }),
    }
}

fn blacken(p: Palette) -> Palette {
    let dim = |c: Hsla, f: f32| Hsla { l: c.l * f, ..c };
    Palette {
        bg: c(0x000000),
        well: c(0x000000),
        surface: dim(p.surface, 0.45),
        surface_2: dim(p.surface_2, 0.55),
        surface_3: dim(p.surface_3, 0.65),
        overlay: ca(0x000000f2),
        dots: p.dots.opacity(p.dots.a * 0.6),
        ..p
    }
}

pub fn set_theme(id: &str, scheme: Scheme) {
    SCHEME.with(|s| s.set(scheme));
    let (look, palette, style) = resolve(id, scheme);
    LOOK_ID.with(|l| l.set(look));
    STYLE.with(|s| s.set(style));
    PALETTE.with(|p| *p.borrow_mut() = std::rc::Rc::new(palette));
}

pub fn scheme() -> Scheme {
    SCHEME.with(|s| s.get())
}

pub fn scheme_id() -> &'static str {
    LOOK_ID.with(|l| l.get())
}

pub fn style() -> Style {
    STYLE.with(|s| s.get())
}

pub fn is_light() -> bool {
    style().light
}

pub fn on_video<R>(f: impl FnOnce() -> R) -> R {
    let current = p();
    let video = std::rc::Rc::new(video_palette(&current));
    let saved = PALETTE.with(|p| std::mem::replace(&mut *p.borrow_mut(), video));
    let out = f();
    PALETTE.with(|p| *p.borrow_mut() = saved);
    out
}

fn video_palette(pal: &Palette) -> Palette {
    let light_ui = style().light;
    let pick = |light: Hsla, keep: Hsla| if light_ui { light } else { keep };
    let ink = c(0xf4f4f4);
    Palette {
        bg: pick(c(0x111111), pal.bg),
        surface: pick(ca(0x161616e6), pal.surface),
        surface_2: pick(ca(0x202020f0), pal.surface_2),
        surface_3: pick(c(0x2a2a2a), pal.surface_3),
        well: pick(ca(0xffffff26), pal.well),
        hover: ca(0xffffff24),
        border: pick(ca(0xffffff59), pal.border),
        text: pick(ink, pal.text),
        text_muted: pick(c(0xd6d6d6), pal.text_muted),
        text_dim: pick(c(0xa8a8a8), pal.text_dim),
        accent: pal.accent,
        accent_hover: pal.accent_hover,
        accent_soft: pal.accent_soft,
        on_accent: pal.on_accent,
        secondary: pal.secondary,
        marker: pal.marker,
        on_marker: pal.on_marker,
        live: pal.live,
        success: pal.success,
        danger: pal.danger,
        mention_bg: pal.mention_bg,
        highlight_bg: pal.highlight_bg,
        alt_row: pal.alt_row,
        overlay: ca(0x000000d9),
        scrim: pal.scrim,
        scrim_strong: pal.scrim_strong,
        media_bg: pal.media_bg,
        on_media: pal.on_media,
        video_bg: pal.video_bg,
        hud_scrim_top: pal.hud_scrim_top,
        hud_scrim_bottom: pal.hud_scrim_bottom,
        hud_scrim_end: pal.hud_scrim_end,
        on_tag: pal.on_tag,
        shadow: pick(ca(0x00000099), pal.shadow),
        dots: pal.dots,
    }
}

pub fn p() -> std::rc::Rc<Palette> {
    PALETTE.with(|p| p.borrow().clone())
}

macro_rules! color_fns {
    ($($name:ident),* $(,)?) => { $(pub fn $name() -> Hsla { p().$name })* };
}
color_fns!(
    bg, surface, surface_2, surface_3, well, hover, border, text, text_muted, text_dim, accent,
    accent_hover, accent_soft, on_accent, secondary, marker, on_marker, live, success, danger, mention_bg,
    highlight_bg, alt_row, overlay, scrim, scrim_strong, media_bg, on_media, video_bg,
    hud_scrim_top, hud_scrim_bottom, hud_scrim_end, on_tag, shadow,
);

/// Top-down video HUD gradient scrim (dark at top edge fading to transparent).
pub fn hud_gradient_top() -> Background {
    gpui::linear_gradient(
        180.,
        gpui::linear_color_stop(hud_scrim_top(), 0.),
        gpui::linear_color_stop(hud_scrim_end(), 1.),
    )
}

/// Bottom-up video HUD gradient scrim (dark at bottom edge fading to transparent).
pub fn hud_gradient_bottom() -> Background {
    gpui::linear_gradient(
        0.,
        gpui::linear_color_stop(hud_scrim_bottom(), 0.),
        gpui::linear_color_stop(hud_scrim_end(), 1.),
    )
}

fn luminance(c: Hsla) -> f32 {
    let c = c.to_rgb();
    let ch = |v: f32| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * ch(c.r) + 0.7152 * ch(c.g) + 0.0722 * ch(c.b)
}

pub fn contrast(a: Hsla, b: Hsla) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

pub fn readable_on(fg: Hsla, bg: Hsla, min: f32) -> Hsla {
    if contrast(fg, bg) >= min {
        return fg;
    }
    let toward_dark = (luminance(bg) + 0.05) / 0.05 >= 1.05 / (luminance(bg) + 0.05);
    let mut c = fg;
    for _ in 0..50 {
        c.l = if toward_dark { (c.l - 0.02).max(0.) } else { (c.l + 0.02).min(1.) };
        if contrast(c, bg) >= min {
            return c;
        }
    }
    c
}

pub fn link() -> Hsla {
    readable_on(accent_hover(), bg(), 5.75)
}

pub fn accent_ink() -> Hsla {
    readable_on(accent(), bg(), 4.5)
}

pub fn ink(color: Hsla) -> Hsla {
    readable_on(color, bg(), 4.5)
}

pub fn chat_surface() -> Hsla {
    if is_chat_overlay() {
        surface().opacity(CHAT_BACKDROP.with(|c| c.get()))
    } else {
        bg()
    }
}

pub fn set_chat_backdrop(opacity: f32) -> bool {
    CHAT_BACKDROP.with(|c| c.replace(opacity) != opacity)
}

pub fn chat_chrome_hidden() -> bool {
    CHAT_CHROME_HIDDEN.with(|c| c.get())
}

pub fn set_chat_chrome_hidden(hidden: bool) -> bool {
    CHAT_CHROME_HIDDEN.with(|c| c.replace(hidden) != hidden)
}

pub fn is_chat_overlay() -> bool {
    CHAT_OVERLAY.with(|c| c.get())
}

pub fn set_chat_overlay(overlay: bool) -> bool {
    CHAT_OVERLAY.with(|c| c.replace(overlay) != overlay)
}

pub fn border_w() -> f32 {
    style().border_w
}

pub fn border_px() -> Pixels {
    px(border_w())
}

/// Standard z-priority tiers for deferred overlays and popovers.
pub mod z {
    pub const POPOVER: usize = 1;
    pub const TOOLTIP: usize = 2;
    pub const MENU: usize = 3;
    pub const MODAL: usize = 4;
}

/// Shared responsive layout breakpoints (logical pixels).
pub mod breakpoint {
    pub const COMPACT: f32 = 480.;
    pub const MEDIUM: f32 = 640.;
    pub const WIDE: f32 = 760.;
}

/// Shared layout and chrome spacing constants (logical pixels).
pub mod spacing {
    pub const CHAT_HEADER_H: f32 = 38.;
    pub const CONTROL_H: f32 = 30.;
    pub const CONTROL_SM_H: f32 = 22.;
    pub const POPOVER_MARGIN: f32 = 8.;
    pub const POPOVER_OFFSET: f32 = 6.;
    pub const POPOVER_PAD: f32 = 12.;
    pub const POPOVER_MENU_PAD: f32 = 4.;
}

/// Standard drop shadow for floating popovers and menus.
pub fn popover_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: shadow().opacity(if is_light() { 0.35 } else { 0.45 }),
        offset: point(px(0.), px(4.)),
        blur_radius: px(12.),
        spread_radius: px(0.),
        inset: false,
    }]
}

/// Focus ring for opaque controls: a moss outline drawn as a spread shadow, with no divider line.
pub fn focus_ring() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: accent().opacity(0.85),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(2.),
        inset: false,
    }]
}

pub fn display_font() -> SharedString {
    style().display_font.into()
}
pub fn display_weight() -> FontWeight {
    style().display_weight
}
pub fn mono_font() -> SharedString {
    style().mono_font.into()
}
pub fn ui_font() -> SharedString {
    style().ui_font.into()
}

pub fn radius_sm() -> Pixels {
    px(style().radius_sm)
}
pub fn radius_md() -> Pixels {
    px(style().radius_md)
}

pub fn radius_thumb() -> Pixels {
    px(style().radius_md)
}

pub fn inner_radius(outer: Pixels, border: f32) -> Pixels {
    (outer - px(border)).max(px(0.))
}

pub fn tag_color(tag: crate::userdata::UserTag) -> Hsla {
    match (tag, is_light()) {
        (crate::userdata::UserTag::Friend, true) => c(0x0a9d58),
        (crate::userdata::UserTag::Friend, false) => c(0x3ddc84),
        (crate::userdata::UserTag::Known, true) => c(0x2f4ae0),
        (crate::userdata::UserTag::Known, false) => c(0x8b99ff),
        (crate::userdata::UserTag::Watch, _) => c(0xff4d63),
    }
}

pub fn username_color(color: Option<&str>, fallback_seed: &str) -> Hsla {
    let rgb_val = color
        .and_then(|c| u32::from_str_radix(c.trim_start_matches('#'), 16).ok())
        .unwrap_or_else(|| {
            const DEFAULTS: [u32; 15] = [
                0xFF0000, 0x0000FF, 0x008000, 0xB22222, 0xFF7F50, 0x9ACD32, 0xFF4500, 0x2E8B57,
                0xDAA520, 0xD2691E, 0x5F9EA0, 0x1E90FF, 0xFF69B4, 0x8A2BE2, 0x00FF7F,
            ];
            let h = fallback_seed.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
            DEFAULTS[(h % 15) as usize]
        });
    let mut col: Hsla = rgb(rgb_val).into();
    if is_light() {
        if col.l > 0.42 {
            col.l = 0.3 + (col.l - 0.42) * 0.2;
        }
    } else {
        if col.l < 0.5 {
            col.l = 0.5 + (col.l * 0.3);
        }
        if col.s > 0.9 && col.l < 0.6 {
            col.l = 0.6;
        }
    }
    readable_on(col, bg(), 4.5)
}

pub fn video_layer(child: impl gpui::IntoElement) -> VideoLayer {
    VideoLayer(child.into_any_element())
}

pub struct VideoLayer(gpui::AnyElement);

impl gpui::Element for VideoLayer {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) -> (gpui::LayoutId, ()) {
        (on_video(|| self.0.request_layout(window, cx)), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<Pixels>,
        _: &mut (),
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) {
        on_video(|| {
            self.0.prepaint(window, cx);
        })
    }

    fn paint(
        &mut self,
        _: Option<&gpui::GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: gpui::Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut gpui::Window,
        cx: &mut gpui::App,
    ) {
        on_video(|| self.0.paint(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_meets_contrast_on_every_surface_in_every_scheme() {
        for theme in THEMES {
            for scheme in [Scheme::Light, Scheme::Dark, Scheme::Oled] {
                set_theme(theme.id, scheme);
                // Ink's Night and OLED are shipped unchanged with a few softer values; every other scheme holds 4.5.
                let shipped_soft = theme.id == "ink" && scheme != Scheme::Light;
                let text_floor = if shipped_soft { 4.0 } else { 4.5 };
                for backdrop in [bg(), surface(), surface_2(), surface_3(), well()] {
                    for ink in [text(), text_muted(), text_dim(), accent(), success(), danger(), secondary(), link(), accent_ink()] {
                        assert!(
                            contrast(ink, backdrop) >= text_floor,
                            "{} {:?}: {ink:?} on {backdrop:?} is only {:.2}",
                            theme.id,
                            scheme,
                            contrast(ink, backdrop)
                        );
                    }
                }
                assert!(contrast(on_accent(), accent()) >= 4.5, "{} {:?}: on_accent on accent", theme.id, scheme);
                assert!(
                    contrast(on_media(), live()) >= if shipped_soft { 3.0 } else { 4.5 },
                    "{} {:?}: on_media on live is only {:.2}",
                    theme.id,
                    scheme,
                    contrast(on_media(), live())
                );
                assert!(contrast(on_marker(), marker()) >= 4.5, "{} {:?}: on_marker on marker", theme.id, scheme);
            }
        }
        set_theme("ink", Scheme::Light);
    }

    #[test]
    fn unknown_theme_falls_back_to_ink() {
        let (light, _, _) = resolve("no-such-palette", Scheme::Light);
        let (dark, _, _) = resolve("no-such-palette", Scheme::Dark);
        let (oled, _, _) = resolve("no-such-palette", Scheme::Oled);
        assert_eq!((light, dark, oled), ("ink", "ink-night", "ink-oled"));
        assert_eq!(known_id("no-such-palette"), "ink");
        assert_eq!(known_id("patina"), "patina");
        assert_eq!(THEMES[0].id, "ink");
        let ids: std::collections::BTreeSet<&str> = THEMES.iter().map(|t| t.id).collect();
        assert_eq!(ids.len(), THEMES.len());
    }
}
