use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, ClickEvent, Div, ElementId, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Point, RenderOnce, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, anchored, deferred, div, prelude::*, px,
};

use crate::theme;

use super::icon;

/// Where a floating popover is positioned relative to its trigger or the window.
#[derive(Clone, Copy)]
enum PopoverPlacement {
    Anchor(Anchor),
    Position(Point<Pixels>),
}

/// Base styled surface for floating popovers, dropdowns, and context menus.
pub fn popover_surface(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .flex()
        .flex_col()
        .rounded(theme::radius_md())
        .bg(theme::surface_2())
        .shadow(theme::popover_shadow())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// Reusable floating popover shell wrapping `deferred(anchored()...)`, occlusion,
/// standardized surface styling, and outside-click dismissal with click-reopen guards.
#[derive(IntoElement)]
pub struct Popover {
    id: ElementId,
    placement: PopoverPlacement,
    priority: usize,
    width: Option<Pixels>,
    padding: Option<Pixels>,
    offset_top: Option<Pixels>,
    offset_bottom: Option<Pixels>,
    defer: bool,
    dismiss_key: Option<String>,
    on_dismiss: Option<Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>>,
    content: AnyElement,
}

impl Popover {
    pub fn new(id: impl Into<ElementId>, content: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            placement: PopoverPlacement::Anchor(Anchor::TopLeft),
            priority: theme::z::POPOVER,
            width: None,
            padding: Some(px(theme::spacing::POPOVER_PAD)),
            offset_top: None,
            offset_bottom: None,
            defer: true,
            dismiss_key: None,
            on_dismiss: None,
            content: content.into_any_element(),
        }
    }

    pub fn anchor(mut self, anchor: Anchor) -> Self {
        self.placement = PopoverPlacement::Anchor(anchor);
        self
    }

    pub fn position(mut self, position: Point<Pixels>) -> Self {
        self.placement = PopoverPlacement::Position(position);
        self
    }

    pub fn priority(mut self, priority: usize) -> Self {
        self.priority = priority;
        self
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    pub fn padding(mut self, padding: Pixels) -> Self {
        self.padding = Some(padding);
        self
    }

    pub fn offset_top(mut self, offset: Pixels) -> Self {
        self.offset_top = Some(offset);
        self
    }

    pub fn offset_bottom(mut self, offset: Pixels) -> Self {
        self.offset_bottom = Some(offset);
        self
    }

    pub fn deferred(mut self, defer: bool) -> Self {
        self.defer = defer;
        self
    }

    pub fn dismiss_key(mut self, key: impl Into<String>) -> Self {
        self.dismiss_key = Some(key.into());
        self
    }

    pub fn on_dismiss(mut self, f: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Popover {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let mut surface = popover_surface(self.id)
            .when_some(self.width, |d, w| d.w(w))
            .when_some(self.padding, |d, p| d.p(p))
            .when_some(self.offset_top, |d, m| d.mt(m))
            .when_some(self.offset_bottom, |d, m| d.mb(m))
            .child(self.content);

        if let Some(on_dismiss) = self.on_dismiss {
            let dismiss_key = self.dismiss_key;
            surface = surface.on_mouse_down_out(move |ev, window, cx| {
                if let Some(key) = &dismiss_key {
                    crate::clicks::dismissed(key.clone());
                }
                on_dismiss(ev, window, cx);
            });
        }

        let positioned = match self.placement {
            PopoverPlacement::Anchor(anchor) => anchored().anchor(anchor),
            PopoverPlacement::Position(pos) => anchored().position(pos),
        }
        .snap_to_window_with_margin(px(theme::spacing::POPOVER_MARGIN))
        .child(surface);

        if self.defer {
            deferred(positioned).with_priority(self.priority).into_any_element()
        } else {
            positioned.into_any_element()
        }
    }
}

fn menu_row_frame(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .h(px(theme::spacing::CONTROL_H))
        .px_2()
        .rounded(theme::radius_sm())
        .cursor_pointer()
        .font_family(theme::mono_font())
        .text_size(px(theme::text::MD))
        .text_color(theme::text())
}

/// Shared row geometry for every menu, dropdown option and suggestion list.
pub fn menu_row(id: impl Into<ElementId>) -> Stateful<Div> {
    menu_row_frame(id).hover(|s| s.bg(theme::accent_soft()))
}

/// Shared row geometry for the selected row of a dropdown or picker: hover must
/// not replace its solid accent background with the soft hover tint.
pub fn menu_row_selected(id: impl Into<ElementId>) -> Stateful<Div> {
    menu_row_frame(id)
}

/// Standardized row item for context menus and dropdown action lists.
pub fn menu_item(
    id: impl Into<ElementId>,
    icon_name: &str,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id: ElementId = id.into();
    let hovered = crate::hover::is(&id);
    crate::hover::track(menu_row(id.clone()), id)
        .when(hovered, |d| d.bg(theme::accent_soft()).text_color(theme::text()))
        .child(icon(icon_name).size_3p5().text_color(if hovered { theme::accent_ink() } else { theme::text_muted() }))
        .child(label.into())
        .on_click(on_click)
}
