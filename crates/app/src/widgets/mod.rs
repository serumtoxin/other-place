pub mod channel_search;
pub mod ink;
pub mod input;

mod controls;
mod popover;
mod primitives;
mod select;
mod slider;
mod text;
mod tooltip;

pub use controls::{
    ButtonStyle, button, color_mode_card, icon_button, icon_button_marked, icon_button_on_picture,
    icon_button_on_picture_tinted, icon_button_sm, icon_button_sm_tinted, icon_button_tinted,
    orb_button, tab, tabs, toggle, toggle_button,
};
pub use popover::{Popover, menu_item, menu_row, menu_row_selected, popover_surface};
pub use primitives::{
    avatar, badge, chip, display_text, empty_state, empty_state_with, figure, following_badge,
    framed_img, icon, img_id, label_text, lcd, link_chip, live_avatar, live_badge, media_label,
    mono, page_title, panel, pill, portrait, section_title, verified,
};
pub use select::Select;
pub use slider::Slider;
pub use text::{display_name, fit_name, fit_name_quiet, fit_quiet, fit_text, fit_text_as, shorten_name};
pub use tooltip::{ImageTooltip, Tooltip, tooltip_card};

pub fn format_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

pub fn format_duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

pub fn relative_time(rfc3339: &str) -> String {
    let Ok(t) = chrono::DateTime::parse_from_rfc3339(rfc3339) else { return String::new() };
    relative_from_unix(t.timestamp())
}

pub fn relative_from_unix(ts: i64) -> String {
    let secs = (chrono::Utc::now().timestamp() - ts).max(0);
    let (n, unit) = match secs {
        0..=59 => return "just now".into(),
        60..=3599 => (secs / 60, "minute"),
        3600..=86399 => (secs / 3600, "hour"),
        86400..=2_591_999 => (secs / 86400, "day"),
        2_592_000..=31_535_999 => (secs / 2_592_000, "month"),
        _ => (secs / 31_536_000, "year"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

pub fn uptime(started_at: &str) -> String {
    let Ok(t) = chrono::DateTime::parse_from_rfc3339(started_at) else { return String::new() };
    let secs = (chrono::Utc::now().timestamp() - t.timestamp()).max(0);
    format!("{}:{:02}", secs / 3600, (secs / 60) % 60)
}
