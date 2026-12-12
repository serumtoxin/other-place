use gpui::{App, ClickEvent, Div, ElementId, ParentElement, Styled, Window, div, px};

use crate::theme;
use crate::widgets::{self, ButtonStyle};

/// Unified Picture-in-Picture placeholder shown in Watch tiles and TV mode while video
/// is detached into a floating PiP window.
pub fn pip_placeholder(
    id: impl Into<ElementId>,
    button_style: ButtonStyle,
    on_return: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::well())
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .px_6()
                .py_5()
                .rounded(theme::radius_md())
                .bg(theme::surface())
                .border(theme::border_px())
                .border_color(theme::border())
                .child(widgets::icon("pip").size(px(32.)).text_color(theme::text_muted()))
                .child(widgets::display_text("Playing in picture in picture", 15.).text_color(theme::text()))
                .child(widgets::button(id, "Bring it back", button_style, on_return)),
        )
}
