use gpui::{
    AnyView, App, FontWeight, IntoElement, ParentElement, Pixels, Render, SharedString, Styled,
    Window, div, prelude::*, px,
};

use crate::theme;

use super::{img_id, text};

const TOOLTIP_W: f32 = 320.;
const TOOLTIP_TEXT_W: f32 = TOOLTIP_W - 2. - 2. - 16.;
const CARD_TEXT_W: f32 = 280. - 16. - 2.;

pub struct Tooltip {
    text: SharedString,
    subtitle: Option<SharedString>,
}

impl Tooltip {
    pub fn view(text: impl Into<SharedString>, cx: &mut App) -> AnyView {
        let text = text.into();
        cx.new(|_| Tooltip { text, subtitle: None }).into()
    }

    pub fn with_subtitle(text: impl Into<SharedString>, subtitle: impl Into<SharedString>, cx: &mut App) -> AnyView {
        let text = text.into();
        let subtitle = Some(subtitle.into());
        cx.new(|_| Tooltip { text, subtitle }).into()
    }
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(TOOLTIP_W))
            .flex()
            .rounded(theme::radius_sm())
            .bg(theme::bg())
            .border(theme::border_px())
            .border_color(theme::border())
            .overflow_hidden()
            .child(div().w(px(2.)).flex_none().bg(theme::accent()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .px_2()
                    .py_1()
                    .font_family(theme::mono_font())
                    .text_size(px(11.))
                    .text_color(theme::text())
                    .child(text::wrapped(self.text.clone(), px(TOOLTIP_TEXT_W)))
                    .when_some(self.subtitle.clone(), |d, s| {
                        d.child(div().text_color(theme::text_dim()).child(text::wrapped(s, px(TOOLTIP_TEXT_W))))
                    }),
            )
    }
}

pub struct ImageTooltip {
    pub url: SharedString,
    pub title: SharedString,
    pub subtitle: SharedString,
    pub height: Pixels,
}

impl ImageTooltip {
    pub fn view(
        url: impl Into<SharedString>,
        title: impl Into<SharedString>,
        subtitle: impl Into<SharedString>,
        height: Pixels,
        cx: &mut App,
    ) -> AnyView {
        let (url, title, subtitle) = (url.into(), title.into(), subtitle.into());
        cx.new(|_| ImageTooltip { url, title, subtitle, height }).into()
    }
}

impl Render for ImageTooltip {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        tooltip_card(Some(self.url.to_string()), self.title.to_string(), self.subtitle.to_string(), self.height)
    }
}

pub fn tooltip_card(image: Option<String>, title: String, subtitle: String, height: Pixels) -> gpui::AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .p_2()
        .max_w(px(280.))
        .rounded(theme::radius_sm())
        .bg(theme::surface_2())
        .border(theme::border_px())
        .border_color(theme::border())
        .when_some(image, |d, url| {
            let id = img_id("tooltip-image", &url);
            d.child(crate::images::img(url).id(id).h(height))
        })
        .child(div().text_sm().font_weight(FontWeight::BOLD).text_color(theme::text()).text_center().child(text::wrapped(title, px(CARD_TEXT_W))))
        .child(div().text_xs().text_color(theme::text_muted()).text_center().child(text::wrapped(subtitle, px(CARD_TEXT_W))))
        .into_any_element()
}
