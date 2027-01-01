use std::sync::Arc;

use gpui::{
    App, ClickEvent, Div, FontWeight, Hsla, ParentElement, Pixels, SharedString, Stateful, Styled,
    Window, div, prelude::*, px,
};
use player::{AdStatus, PlaybackState, Status};

use crate::theme;
use crate::widgets::{self, Select, Slider, Tooltip, icon};

/// The player bar keeps its compact 17px status pill; shared chips and badges
/// are 22px pills. Pinned here so a shared widget change never alters the bar.
fn bar_badge(lead: Option<gpui::AnyElement>, text: impl Into<SharedString>, color: impl Into<Hsla>) -> Div {
    let color: Hsla = color.into();
    let tint = if color.s < 0.15 { theme::text_muted() } else { theme::readable_on(color, theme::bg(), 5.4) };
    widgets::mono(10.)
        .flex()
        .flex_none()
        .items_center()
        .when(lead.is_some(), |d| d.gap(px(4.)))
        .px(px(7.))
        .h(px(17.))
        .rounded_full()
        .bg(tint.opacity(if theme::is_light() { 0.12 } else { 0.18 }))
        .text_color(tint)
        .children(lead)
        .child(SharedString::from(text.into().to_lowercase()))
}

fn bar_live_badge() -> Div {
    bar_badge(Some(div().size(px(5.)).rounded_full().bg(theme::live()).into_any_element()), "live", theme::live())
}

/// Formats raw quality variant names into `(value, display_label)` options for `Select`.
pub fn quality_options(names: &[String]) -> Vec<(SharedString, SharedString)> {
    names.iter().map(|q| (SharedString::from(q.clone()), SharedString::from(q.replace('_', " ")))).collect()
}

/// Mute icon button paired with a horizontal volume slider.
pub fn volume_control(
    muted: bool,
    volume: f32,
    slider_width: Pixels,
    gap: Pixels,
    on_mute: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_volume: impl Fn(f32, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(gap)
        .child(
            widgets::icon_button("mute", if muted || volume == 0.0 { "volume-x" } else { "volume" }, on_mute)
                .tooltip(|_, cx| Tooltip::view("Mute (M)", cx)),
        )
        .child(Slider::new("volume", if muted { 0.0 } else { volume }, 0.0, 1.0, on_volume).width(slider_width))
}

/// Compact quality selector dropdown when multiple stream qualities are available.
pub fn quality_select(
    qualities: &[String],
    current: impl Into<SharedString>,
    on_select: impl Fn(SharedString, &mut Window, &mut App) + 'static,
) -> Option<Select> {
    let options = quality_options(qualities);
    if options.is_empty() {
        return None;
    }
    Some(Select::new("quality", options, current, on_select).compact())
}

/// Ad-block indicator badge (detailed shield pill for compact HUD, concise marker pill for console).
pub fn ad_blocked_badge(ads: &AdStatus, detailed: bool) -> Option<Div> {
    if !ads.showing_ad {
        return None;
    }
    if !detailed {
        return Some(bar_badge(None, "Ad blocked", theme::marker()));
    }
    let label = if ads.all_backups_ad_laden {
        "Blocking ad (all backups have ads, waiting…)".to_string()
    } else {
        match (&ads.backup_player_type, ads.stripping_segments) {
            (Some(pt), _) => format!("Ad blocked (using {pt} stream)"),
            (None, true) => "Ad blocked (skipping ad segments)".to_string(),
            _ => "Blocking ad…".to_string(),
        }
    };
    Some(
        div()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_0p5()
            .rounded(theme::radius_sm())
            .bg(theme::accent_soft())
            .text_xs()
            .text_color(theme::text())
            .child(icon("shield").size_3p5().text_color(theme::success()))
            .child(label),
    )
}

/// Live stream status indicator (`live` badge + latency/state text + optional ad-blocked pill).
pub fn live_status(status: &Status, compact: bool) -> Div {
    if compact {
        return div()
            .ml_2()
            .flex()
            .items_center()
            .gap_1()
            .child(bar_live_badge())
            .when_some(status.latency, |d, l| {
                d.child(div().text_xs().text_color(theme::text_muted()).child(format!("{l:.1}s delay")))
            });
    }
    let behind = status.latency.unwrap_or(0.0);
    let text = match status.state {
        PlaybackState::Loading => "Connecting…".into(),
        PlaybackState::Buffering => "Buffering…".into(),
        PlaybackState::Paused => "Paused".into(),
        _ if status.latency.is_some() => format!("{behind:.1}s behind"),
        _ => String::new(),
    };
    div()
        .flex()
        .flex_1()
        .items_center()
        .gap_3()
        .child(bar_live_badge())
        .child(widgets::mono(12.).flex_none().font_weight(FontWeight::BOLD).text_color(theme::text()).child(text))
        .children(ad_blocked_badge(&status.ads, false))
        .child(div().flex_1())
}

/// Converts VOD muted `(start, end)` ranges into seekbar highlight spans.
pub fn vod_muted_spans(muted: &[(f64, f64)]) -> Vec<(f32, f32, Hsla)> {
    let color = theme::danger().opacity(0.85);
    muted.iter().map(|&(a, b)| (a as f32, b as f32, color)).collect()
}

/// Scrub-bubble formatter that appends `"· muted"` when scrubbing over a muted VOD segment.
pub fn vod_scrub_label(muted: Arc<[(f64, f64)]>) -> impl Fn(f32) -> String + 'static {
    move |v| {
        let pos = v as f64;
        let t = widgets::format_duration(pos);
        if muted.iter().any(|&(a, b)| pos >= a && pos < b) {
            format!("{t} · muted")
        } else {
            t
        }
    }
}

/// Active indicator shown while VOD playback is inside a Twitch copyright-muted segment.
pub fn vod_muted_badge(status: &Status, detailed: bool) -> Option<Stateful<Div>> {
    if status.is_live || !status.is_in_muted_segment() {
        return None;
    }
    let tip = "Audio for this portion of the VOD is muted by Twitch due to copyrighted content";
    if !detailed {
        let tint = theme::readable_on(theme::danger(), theme::bg(), 4.5);
        return Some(
            bar_badge(
                Some(icon("volume-x").size(px(10.)).text_color(tint).into_any_element()),
                "muted",
                theme::danger(),
            )
            .id("vod-muted-badge")
            .tooltip(move |_, cx| Tooltip::view(tip, cx)),
        );
    }
    Some(
        div()
            .id("vod-muted-badge-hud")
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_0p5()
            .rounded(theme::radius_sm())
            .bg(theme::danger().opacity(0.22))
            .border(theme::border_px())
            .border_color(theme::danger().opacity(0.6))
            .text_xs()
            .text_color(theme::text())
            .child(icon("volume-x").size_3p5().text_color(theme::danger()))
            .child("Audio muted")
            .tooltip(move |_, cx| Tooltip::view(tip, cx)),
    )
}

/// Formats a VOD position and optional duration as `"m:ss / h:mm:ss"` (or `"--:--"`).
pub fn vod_time_range(position: f64, duration: Option<f64>) -> String {
    format!(
        "{} / {}",
        widgets::format_duration(position),
        duration.map(widgets::format_duration).unwrap_or_else(|| "--:--".into())
    )
}

/// Bold monospace VOD timestamp label (`"--:--"` when `None`).
pub fn vod_time_label(secs: Option<f64>) -> Div {
    let text = secs.map(widgets::format_duration).unwrap_or_else(|| "--:--".into());
    widgets::mono(12.).flex_none().font_weight(FontWeight::BOLD).text_color(theme::text()).child(text)
}

/// Toggle button for showing/hiding the chat overlay on top of video.
pub fn overlay_chat_button(on: bool, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    widgets::icon_button_tinted(
        "overlay-chat",
        "message",
        if on { theme::accent_ink() } else { theme::text() },
        on_click,
    )
    .tooltip(move |_, cx| {
        Tooltip::view(if on { "Hide chat overlay (C)" } else { "Show chat over the video (C)" }, cx)
    })
}

/// Picture-in-Picture mode button.
pub fn pip_button(on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    widgets::icon_button("pip", "pip", on_click).tooltip(|_, cx| Tooltip::view("Picture in picture (P)", cx))
}

/// Theater mode button.
pub fn theater_button(on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    widgets::icon_button("theater", "theater", on_click).tooltip(|_, cx| Tooltip::view("Theater mode (T)", cx))
}

/// Fullscreen toggle button.
pub fn fullscreen_button(on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    widgets::icon_button("fullscreen", "maximize", on_click)
        .tooltip(|_, cx| Tooltip::view("Fullscreen (F / double-click)", cx))
}

/// Standard cluster of display-mode buttons (optional overlay chat + PiP + theater + fullscreen).
pub fn mode_buttons(
    overlay_chat: Option<bool>,
    gap: Pixels,
    on_overlay_chat: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_pip: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_theater: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_fullscreen: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(gap)
        .when_some(overlay_chat, |d, on| d.child(overlay_chat_button(on, on_overlay_chat)))
        .child(pip_button(on_pip))
        .child(theater_button(on_theater))
        .child(fullscreen_button(on_fullscreen))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{quality_options, vod_scrub_label, vod_time_range};

    #[test]
    fn quality_options_replaces_underscores() {
        let opts = quality_options(&["1080p60".into(), "audio_only".into()]);
        assert_eq!(opts.len(), 2);
        assert_eq!(opts[0].0.as_ref(), "1080p60");
        assert_eq!(opts[0].1.as_ref(), "1080p60");
        assert_eq!(opts[1].0.as_ref(), "audio_only");
        assert_eq!(opts[1].1.as_ref(), "audio only");
    }

    #[test]
    fn vod_time_range_formats_known_and_unknown_duration() {
        assert_eq!(vod_time_range(65.0, Some(3661.0)), "1:05 / 1:01:01");
        assert_eq!(vod_time_range(12.0, None), "0:12 / --:--");
    }

    #[test]
    fn vod_scrub_label_marks_muted_positions() {
        let label = vod_scrub_label(Arc::from([(60.0, 120.0)]));
        assert_eq!(label(59.0), "0:59");
        assert_eq!(label(60.0), "1:00 · muted");
        assert_eq!(label(119.5), "1:59 · muted");
        assert_eq!(label(120.0), "2:00");
    }
}
