use std::sync::Arc;

use gpui::{
    App, ClickEvent, Div, FontWeight, Hsla, ParentElement, Pixels, SharedString, Stateful, Styled,
    Window, div, prelude::*, px,
};
use player::{AdStatus, PlaybackState, Status};

use crate::theme;
use crate::widgets::{self, Select, Slider, Tooltip, icon};

/// Formats raw quality variant names into `(value, display_label)` options for `Select`.
pub fn quality_options(names: &[String]) -> Vec<(SharedString, SharedString)> {
    names.iter().map(|q| (SharedString::from(q.clone()), SharedString::from(q.replace('_', " ")))).collect()
}

/// Shortens a quality display label for the closed selector.
pub fn quality_short_label(label: &str) -> SharedString {
    SharedString::from(label.replace(" (source)", ""))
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
    over_video: bool,
    on_select: impl Fn(SharedString, &mut Window, &mut App) + 'static,
) -> Option<Select> {
    let options = quality_options(qualities);
    if options.is_empty() {
        return None;
    }
    let current: SharedString = current.into();
    let short = options
        .iter()
        .find(|(value, _)| *value == current)
        .map(|(_, label)| quality_short_label(label))
        .unwrap_or_else(|| current.clone());
    let select = Select::new("quality", options, current, on_select).compact().quiet().trigger_label(short);
    Some(if over_video { select.over_video() } else { select })
}

fn status_ink(over_video: bool) -> Hsla {
    if over_video {
        theme::text()
    } else {
        theme::text_muted()
    }
}

/// Ad-block notice in the player bar's quiet status style.
pub fn ad_blocked_badge(ads: &AdStatus, detailed: bool, over_video: bool) -> Option<Div> {
    if !ads.showing_ad {
        return None;
    }
    let label = if !detailed {
        "ad blocked".to_string()
    } else if ads.all_backups_ad_laden {
        "Blocking ad (all backups have ads, waiting…)".to_string()
    } else {
        match (&ads.backup_player_type, ads.stripping_segments) {
            (Some(pt), _) => format!("Ad blocked (using {pt} stream)"),
            (None, true) => "Ad blocked (skipping ad segments)".to_string(),
            _ => "Blocking ad…".to_string(),
        }
    };
    let ink = status_ink(over_video);
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .text_color(ink)
            .child(icon("shield").size_3p5().text_color(ink))
            .child(widgets::mono(12.).child(label)),
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum LiveStatusText {
    State(&'static str),
    Latency(f64),
}

fn live_status_text(status: &Status) -> Option<LiveStatusText> {
    match status.state {
        PlaybackState::Loading => Some(LiveStatusText::State("Connecting…")),
        PlaybackState::Buffering => Some(LiveStatusText::State("Buffering…")),
        PlaybackState::Paused => Some(LiveStatusText::State("Paused")),
        _ => status.latency.map(LiveStatusText::Latency),
    }
}

const LATENCY_MIN_W: f32 = 44.;

fn latency_label(latency: f64, ink: Hsla) -> Stateful<Div> {
    let text = format!("{latency:.1}s");
    let tip: SharedString = format!("{text} behind live").into();
    widgets::mono(12.)
        .id("live-latency")
        .flex_none()
        .min_w(px(LATENCY_MIN_W))
        .text_color(ink)
        .child(text)
        .tooltip(move |_, cx| Tooltip::view(tip.clone(), cx))
}

/// Live stream status: latency or state text in a quiet style, plus optional ad-blocked notice.
pub fn live_status(status: &Status, compact: bool, over_video: bool) -> Div {
    let ink = status_ink(over_video);
    let content = match live_status_text(status) {
        Some(LiveStatusText::State(label)) => {
            Some(widgets::mono(12.).flex_none().text_color(ink).child(label).into_any_element())
        }
        Some(LiveStatusText::Latency(latency)) => Some(latency_label(latency, ink).into_any_element()),
        None => None,
    };
    let row = if compact {
        div().ml_2().flex().items_center().gap_1()
    } else {
        div().flex().flex_1().items_center().gap_3()
    };
    let row = row.children(content);
    if compact {
        row
    } else {
        row.children(ad_blocked_badge(&status.ads, false, over_video)).child(div().flex_1())
    }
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
            widgets::badge(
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

    use super::{LiveStatusText, live_status_text, quality_options, quality_short_label, vod_scrub_label, vod_time_range};
    use player::{PlaybackState, Status};

    fn status(state: PlaybackState, latency: Option<f64>) -> Status {
        Status {
            state,
            error: None,
            is_live: true,
            position: 0.0,
            duration: None,
            buffered: 0.0,
            qualities: Vec::new(),
            quality: None,
            ads: player::AdStatus::default(),
            latency,
            video_size: None,
            dropped_frames: 0,
            decoded_frames: 0,
            decoder: None,
            volume: 1.0,
            muted: false,
            muted_segments: std::sync::Arc::from([]),
        }
    }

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
    fn quality_short_label_drops_only_the_source_suffix() {
        assert_eq!(quality_short_label("1080p (source)").as_ref(), "1080p");
        assert_eq!(quality_short_label("1080p60 (source)").as_ref(), "1080p60");
        assert_eq!(quality_short_label("720p60").as_ref(), "720p60");
        assert_eq!(quality_short_label("audio only").as_ref(), "audio only");
    }

    #[test]
    fn live_status_shows_state_words_then_the_latency_number_alone() {
        assert_eq!(live_status_text(&status(PlaybackState::Loading, Some(0.8))), Some(LiveStatusText::State("Connecting…")));
        assert_eq!(live_status_text(&status(PlaybackState::Buffering, Some(0.8))), Some(LiveStatusText::State("Buffering…")));
        assert_eq!(live_status_text(&status(PlaybackState::Paused, Some(0.8))), Some(LiveStatusText::State("Paused")));
        assert_eq!(live_status_text(&status(PlaybackState::Playing, Some(0.8))), Some(LiveStatusText::Latency(0.8)));
        assert_eq!(live_status_text(&status(PlaybackState::Playing, Some(12.34))), Some(LiveStatusText::Latency(12.34)));
        assert_eq!(live_status_text(&status(PlaybackState::Playing, None)), None);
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
