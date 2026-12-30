use gpui::{FontWeight, Hsla};

use crate::theme::{Palette, Style, c, ca};

pub struct ThemeDef {
    pub id: &'static str,
    pub name: &'static str,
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
        name: "Ink",
        palette: ink_paper,
        style: INK_STYLE,
        dark: Some(DarkVariant { id: "ink-night", oled_id: "ink-oled", palette: ink_night }),
    },
    ThemeDef {
        id: "patina",
        name: "Patina",
        palette: patina,
        style: INK_STYLE,
        dark: Some(DarkVariant { id: "patina-night", oled_id: "patina-oled", palette: patina_night }),
    },
    ThemeDef {
        id: "sanguine",
        name: "Sanguine",
        palette: sanguine,
        style: INK_STYLE,
        dark: Some(DarkVariant { id: "sanguine-night", oled_id: "sanguine-oled", palette: sanguine_night }),
    },
    ThemeDef {
        id: "quince",
        name: "Quince",
        palette: quince,
        style: INK_STYLE,
        dark: Some(DarkVariant { id: "quince-night", oled_id: "quince-oled", palette: quince_night }),
    },
    ThemeDef {
        id: "foxglove",
        name: "Foxglove",
        palette: foxglove,
        style: INK_STYLE,
        dark: Some(DarkVariant { id: "foxglove-night", oled_id: "foxglove-oled", palette: foxglove_night }),
    },
    ThemeDef {
        id: "ginkgo",
        name: "Ginkgo",
        palette: ginkgo,
        style: INK_STYLE,
        dark: Some(DarkVariant { id: "ginkgo-night", oled_id: "ginkgo-oled", palette: ginkgo_night }),
    },
    ThemeDef {
        id: "tomato",
        name: "Tomato",
        palette: tomato,
        style: INK_STYLE,
        dark: Some(DarkVariant { id: "tomato-night", oled_id: "tomato-oled", palette: tomato_night }),
    },
    ThemeDef {
        id: "delft",
        name: "Delft",
        palette: delft,
        style: INK_STYLE,
        dark: Some(DarkVariant { id: "delft-night", oled_id: "delft-oled", palette: delft_night }),
    },
    ThemeDef {
        id: "persimmon",
        name: "Persimmon",
        palette: persimmon,
        style: INK_STYLE,
        dark: Some(DarkVariant { id: "persimmon-night", oled_id: "persimmon-oled", palette: persimmon_night }),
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
        text_dim: c(0x8c8576),
        accent: c(0x86a25a),
        accent_hover: c(0x93ae66),
        on_accent: c(0x141312),
        secondary: c(0x9fb3c8),
        marker: c(0xc9a86a),
        on_marker: c(0x141312),
        live: c(0xe8603c),
        success: c(0x8fa58a),
        danger: c(0xe8603c),
        shadow: c(0x000000),
        dots: ca(0xe6dfcfff),
    })
}

fn patina() -> Palette {
    build(Base {
        light: true,
        bg: c(0xdde9e3),
        surface: c(0xe8f1ec),
        surface_2: c(0xf1f7f3),
        surface_3: c(0xf9fcfa),
        well: c(0xd0e0d7),
        border: c(0xa9c2b5),
        text: c(0x14201c),
        text_muted: c(0x3a4f48),
        text_dim: c(0x435951),
        accent: c(0x185f55),
        accent_hover: c(0x1e6d62),
        on_accent: c(0xf2f8f4),
        secondary: c(0x7a4626),
        marker: c(0xcf9564),
        on_marker: c(0x1a1512),
        live: c(0xc94a1e),
        success: c(0x1e503e),
        danger: c(0x7b1e68),
        shadow: c(0xc6d6cc),
        dots: ca(0x14201cff),
    })
}

fn patina_night() -> Palette {
    build(Base {
        light: false,
        bg: c(0x0d1614),
        surface: c(0x131f1c),
        surface_2: c(0x192824),
        surface_3: c(0x20332d),
        well: c(0x091110),
        border: c(0x2a403a),
        text: c(0xe2ebe5),
        text_muted: c(0xa1b4ab),
        text_dim: c(0x8da299),
        accent: c(0x5db3a2),
        accent_hover: c(0x6fc2b1),
        on_accent: c(0x0b1412),
        secondary: c(0xd08e62),
        marker: c(0xcf9564),
        on_marker: c(0x17120e),
        live: c(0xc24a28),
        success: c(0x45c48a),
        danger: c(0xe594b3),
        shadow: c(0x000000),
        dots: ca(0xe2ebe5ff),
    })
}

fn sanguine() -> Palette {
    build(Base {
        light: true,
        bg: c(0xede1dd),
        surface: c(0xf5ebe7),
        surface_2: c(0xfaf3f0),
        surface_3: c(0xfdf8f6),
        well: c(0xe1d1cc),
        border: c(0xc7afa7),
        text: c(0x231a1b),
        text_muted: c(0x594647),
        text_dim: c(0x624e50),
        accent: c(0x8a2f3d),
        accent_hover: c(0x9a3947),
        on_accent: c(0xfcf5f2),
        secondary: c(0x4b5573),
        marker: c(0xd6a89a),
        on_marker: c(0x231a1b),
        live: c(0xc94a1e),
        success: c(0x225b42),
        danger: c(0x7b1e68),
        shadow: c(0xd6c5c0),
        dots: ca(0x231a1bff),
    })
}

fn sanguine_night() -> Palette {
    build(Base {
        light: false,
        bg: c(0x1d1216),
        surface: c(0x27181d),
        surface_2: c(0x322026),
        surface_3: c(0x3e282f),
        well: c(0x150d10),
        border: c(0x523a40),
        text: c(0xefdfe2),
        text_muted: c(0xc0a8ab),
        text_dim: c(0xad9599),
        accent: c(0xe58b7a),
        accent_hover: c(0xef9d8d),
        on_accent: c(0x1a1113),
        secondary: c(0x9ba3cf),
        marker: c(0xcf9c8f),
        on_marker: c(0x1a1113),
        live: c(0xc24a28),
        success: c(0x7fbf8f),
        danger: c(0xe594b3),
        shadow: c(0x000000),
        dots: ca(0xefdfe2ff),
    })
}

fn quince() -> Palette {
    build(Base {
        light: true,
        bg: c(0xeeeed0),
        surface: c(0xf6f6e0),
        surface_2: c(0xfbfbea),
        surface_3: c(0xfefdf4),
        well: c(0xe2e3be),
        border: c(0xc0c093),
        text: c(0x22260f),
        text_muted: c(0x4a5028),
        text_dim: c(0x535a2e),
        accent: c(0x566414),
        accent_hover: c(0x64731b),
        on_accent: c(0xf8f9ea),
        secondary: c(0x6f4510),
        marker: c(0xe4dc9a),
        on_marker: c(0x22260f),
        live: c(0xc94a1e),
        success: c(0x26665e),
        danger: c(0x671329),
        shadow: c(0xd5d5b2),
        dots: ca(0x22260fff),
    })
}

fn quince_night() -> Palette {
    build(Base {
        light: false,
        bg: c(0x141a0c),
        surface: c(0x1d2512),
        surface_2: c(0x262f18),
        surface_3: c(0x2d381f),
        well: c(0x0d1208),
        border: c(0x3c4a2c),
        text: c(0xe9ebd2),
        text_muted: c(0xb4b99a),
        text_dim: c(0xa3aa8a),
        accent: c(0xd2cf5c),
        accent_hover: c(0xdfdc6d),
        on_accent: c(0x14170d),
        secondary: c(0xd69a62),
        marker: c(0xe4dc9a),
        on_marker: c(0x14170d),
        live: c(0xc24a22),
        success: c(0x8fc06a),
        danger: c(0xe594b3),
        shadow: c(0x000000),
        dots: ca(0xe9ebd2ff),
    })
}

fn foxglove() -> Palette {
    build(Base {
        light: true,
        bg: c(0xf0e7ef),
        surface: c(0xf7f0f6),
        surface_2: c(0xfbf6fa),
        surface_3: c(0xfefbfd),
        well: c(0xe5d9e5),
        border: c(0xcab6c9),
        text: c(0x241726),
        text_muted: c(0x55425c),
        text_dim: c(0x5e4a65),
        accent: c(0x78285f),
        accent_hover: c(0x88326e),
        on_accent: c(0xfcf4fb),
        secondary: c(0x29674c),
        marker: c(0xd9a7cf),
        on_marker: c(0x241726),
        live: c(0xc94a1e),
        success: c(0x26665e),
        danger: c(0x671329),
        shadow: c(0xd7c8d6),
        dots: ca(0x241726ff),
    })
}

fn foxglove_night() -> Palette {
    build(Base {
        light: false,
        bg: c(0x0c1917),
        surface: c(0x122523),
        surface_2: c(0x182f2c),
        surface_3: c(0x1f3d39),
        well: c(0x081211),
        border: c(0x2b4c47),
        text: c(0xe8e6ea),
        text_muted: c(0xb2acb8),
        text_dim: c(0xa8a1b2),
        accent: c(0xdf8bc2),
        accent_hover: c(0xea9ccc),
        on_accent: c(0x171018),
        secondary: c(0x86c4b4),
        marker: c(0xcf9cc8),
        on_marker: c(0x171018),
        live: c(0xc24a2c),
        success: c(0x5dc08c),
        danger: c(0xe9a5c7),
        shadow: c(0x000000),
        dots: ca(0xe8e6eaff),
    })
}

fn ginkgo() -> Palette {
    build(Base {
        light: true,
        bg: c(0xdce7ec),
        surface: c(0xe8f0f4),
        surface_2: c(0xf1f6f9),
        surface_3: c(0xf9fbfc),
        well: c(0xcfdde3),
        border: c(0xa6bcc4),
        text: c(0x131b1e),
        text_muted: c(0x37474c),
        text_dim: c(0x405055),
        accent: c(0x6c5807),
        accent_hover: c(0x7c670d),
        on_accent: c(0xf8f8f0),
        secondary: c(0x2a6568),
        marker: c(0xd9b64a),
        on_marker: c(0x151b1d),
        live: c(0xc94a1e),
        success: c(0x225b42),
        danger: c(0x7b1e56),
        shadow: c(0xc2d2d7),
        dots: ca(0x151b1dff),
    })
}

fn ginkgo_night() -> Palette {
    build(Base {
        light: false,
        bg: c(0x0f1e20),
        surface: c(0x15292c),
        surface_2: c(0x1c3538),
        surface_3: c(0x244246),
        well: c(0x0a1517),
        border: c(0x32575c),
        text: c(0xe5ecec),
        text_muted: c(0xaebebe),
        text_dim: c(0x9eb0b0),
        accent: c(0xd9bf48),
        accent_hover: c(0xe6cd58),
        on_accent: c(0x14181a),
        secondary: c(0x86bcc6),
        marker: c(0xb7c98d),
        on_marker: c(0x14181a),
        live: c(0xc24a2a),
        success: c(0x5dc094),
        danger: c(0xe9a5c9),
        shadow: c(0x000000),
        dots: ca(0xe5ececff),
    })
}

fn tomato() -> Palette {
    build(Base {
        light: true,
        bg: c(0xe6ebd8),
        surface: c(0xeff3e4),
        surface_2: c(0xf6f8ee),
        surface_3: c(0xfbfcf6),
        well: c(0xdbe2ca),
        border: c(0xb9c4a3),
        text: c(0x1b2013),
        text_muted: c(0x454d32),
        text_dim: c(0x4e573a),
        accent: c(0xa82e2c),
        accent_hover: c(0xba3836),
        on_accent: c(0xfdf6ef),
        secondary: c(0x2c5a34),
        marker: c(0xec9c8c),
        on_marker: c(0x1b2013),
        live: c(0xc94a1e),
        success: c(0x1e503e),
        danger: c(0x7b1e68),
        shadow: c(0xc8d0b5),
        dots: ca(0x1b2013ff),
    })
}

fn tomato_night() -> Palette {
    build(Base {
        light: false,
        bg: c(0x101c14),
        surface: c(0x16261b),
        surface_2: c(0x1d3223),
        surface_3: c(0x253e2c),
        well: c(0x0b130e),
        border: c(0x304d39),
        text: c(0xe8eede),
        text_muted: c(0xb0c0ac),
        text_dim: c(0x9daf99),
        accent: c(0xf08a6c),
        accent_hover: c(0xf89c80),
        on_accent: c(0x1a1110),
        secondary: c(0x8fc09a),
        marker: c(0xe8a08a),
        on_marker: c(0x1b1412),
        live: c(0xc24a2c),
        success: c(0x5dc08c),
        danger: c(0xe9a5c7),
        shadow: c(0x000000),
        dots: ca(0xe8eedeff),
    })
}

fn delft() -> Palette {
    build(Base {
        light: true,
        bg: c(0xe3e8f4),
        surface: c(0xedf1f8),
        surface_2: c(0xf4f7fb),
        surface_3: c(0xfafbfd),
        well: c(0xd5dfee),
        border: c(0xaebcd2),
        text: c(0x131829),
        text_muted: c(0x38445c),
        text_dim: c(0x414e67),
        accent: c(0x253a96),
        accent_hover: c(0x2e46ae),
        on_accent: c(0xf5f8fc),
        secondary: c(0x6b3f7a),
        marker: c(0xcfa668),
        on_marker: c(0x151b26),
        live: c(0xc94a1e),
        success: c(0x26665e),
        danger: c(0x671329),
        shadow: c(0xc2cfdf),
        dots: ca(0x151b26ff),
    })
}

fn delft_night() -> Palette {
    build(Base {
        light: false,
        bg: c(0x0f1f45),
        surface: c(0x16295a),
        surface_2: c(0x1e3470),
        surface_3: c(0x223a7a),
        well: c(0x0a1533),
        border: c(0x3653a0),
        text: c(0xf0f3fa),
        text_muted: c(0xb8c5e0),
        text_dim: c(0xacbad6),
        accent: c(0xe8b06a),
        accent_hover: c(0xf3c078),
        on_accent: c(0x121a2c),
        secondary: c(0xcba6e8),
        marker: c(0xb9c9e8),
        on_marker: c(0x101a30),
        live: c(0xc44a2c),
        success: c(0x63c49c),
        danger: c(0xe9a5c5),
        shadow: c(0x000000),
        dots: ca(0xf0f3faff),
    })
}

fn persimmon() -> Palette {
    build(Base {
        light: true,
        bg: c(0xf9e0cf),
        surface: c(0xfdeee2),
        surface_2: c(0xfef6ef),
        surface_3: c(0xfffbf7),
        well: c(0xf0d3bd),
        border: c(0xd8b096),
        text: c(0x281a12),
        text_muted: c(0x5e4130),
        text_dim: c(0x674837),
        accent: c(0x99420b),
        accent_hover: c(0xab4e12),
        on_accent: c(0xfdf6ef),
        secondary: c(0x2f5f4a),
        marker: c(0xeca052),
        on_marker: c(0x281a12),
        live: c(0xc94a1e),
        success: c(0x26665e),
        danger: c(0x671329),
        shadow: c(0xe2c5ae),
        dots: ca(0x281a12ff),
    })
}

fn persimmon_night() -> Palette {
    build(Base {
        light: false,
        bg: c(0x171226),
        surface: c(0x201a34),
        surface_2: c(0x2a2245),
        surface_3: c(0x322950),
        well: c(0x100c1b),
        border: c(0x443a6b),
        text: c(0xebe5ef),
        text_muted: c(0xb2a9bd),
        text_dim: c(0xa69cb3),
        accent: c(0xe88e48),
        accent_hover: c(0xf49e5a),
        on_accent: c(0x1a1310),
        secondary: c(0x9dbfa0),
        marker: c(0xd9a36a),
        on_marker: c(0x1a1310),
        live: c(0xc4472e),
        success: c(0x5dc08c),
        danger: c(0xe594c3),
        shadow: c(0x000000),
        dots: ca(0xebe5efff),
    })
}
