use gpui::{
    App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Render, Styled, TitlebarOptions, WeakEntity, Window, WindowBounds, WindowHandle,
    WindowKind, WindowOptions, div, point, prelude::*, px, size,
};

use super::tv::TvPage;
use super::watch::WatchPage;
use crate::player_view::PlayerView;
use crate::theme;
use crate::widgets::{self, Tooltip};

#[derive(Clone)]
pub enum PipOwner {
    Watch(WeakEntity<WatchPage>),
    Tv(WeakEntity<TvPage>),
}

impl PipOwner {
    fn exit(&self, cx: &mut App) {
        match self {
            PipOwner::Watch(w) => w.update(cx, |w, cx| w.exit_pip(cx)).ok(),
            PipOwner::Tv(t) => t.update(cx, |t, cx| t.exit_pip(cx)).ok(),
        };
    }

    fn closed(&self, cx: &mut App) {
        match self {
            PipOwner::Watch(w) => w.update(cx, |w, cx| w.pip_closed(cx)).ok(),
            PipOwner::Tv(t) => t.update(cx, |t, cx| t.pip_closed(cx)).ok(),
        };
    }
}

pub struct PipView {
    pub player: Entity<PlayerView>,
    owner: PipOwner,
    aspect: Option<(u32, u32)>,
    return_focus: FocusHandle,
}

pub fn open(
    player: Entity<PlayerView>,
    owner: PipOwner,
    main: &Window,
    cx: &mut App,
) -> gpui::Task<anyhow::Result<WindowHandle<PipView>>> {
    let display = main.display(cx);
    let area = display.as_ref().map(|d| d.bounds()).unwrap_or(Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(900.))));
    let sz = size(px(480.), px(270.));
    let origin = point(area.right() - sz.width - px(24.), area.bottom() - sz.height - px(64.));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, sz))),
        titlebar: Some(TitlebarOptions { title: Some("Other Place".into()), appears_transparent: true, traffic_light_position: Some(point(px(8.), px(8.))) }),
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: true,
        focus: false,
        display_id: display.map(|d| d.id()),
        window_min_size: Some(size(px(240.), px(135.))),
        app_id: Some("dev.otherplace.OtherPlace".into()),
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        window.set_window_title("Picture in picture · Other Place");
        let on_close = owner.clone();
        window.on_window_should_close(cx, move |_, cx| {
            on_close.closed(cx);
            true
        });
        cx.new(|cx| PipView { player, owner, aspect: None, return_focus: cx.focus_handle().tab_stop(true) })
    })
}

fn takes_keyboard_focus(window_active: bool, already_focused: bool) -> bool {
    window_active && !already_focused
}

impl Render for PipView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if takes_keyboard_focus(window.is_window_active(), window.focused(cx).is_some()) {
            let focus = self.player.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        let owner = self.owner.clone();
        let return_focus = self.return_focus.clone();
        let return_focused = return_focus.is_focused(window);
        let video = self.player.read(cx).player().status().video_size.filter(|(w, h)| *w > 0 && *h > 0);
        if let Some((w, h)) = video.filter(|v| Some(*v) != self.aspect) {
            self.aspect = Some((w, h));
            crate::mac::lock_aspect(window, w as f64, h as f64);
            let width = window.bounds().size.width;
            window.resize(size(width, width * (h as f32 / w as f32)));
        }
        div()
            .id("pip")
            .capture_any_mouse_down(|ev, _, _| crate::clicks::record(ev))
            .child(crate::hover::commit_layer())
            .group("pip")
            .relative()
            .size_full()
            .bg(theme::video_bg())
            .child(self.player.clone())
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(70.))
                    .right(px(40.))
                    .h(px(28.))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
            )
            .child(
                div()
                    .absolute()
                    .top_1()
                    .right_1()
                    .when(!return_focused, |d| d.invisible())
                    .group_hover("pip", |s| s.visible())
                    .child(
                        widgets::icon_button_on_picture("pip-return", "maximize", return_focus, move |_, window, cx| {
                            owner.exit(cx);
                            window.remove_window();
                        })
                        .tooltip(|_, cx| Tooltip::view("Back to Other Place", cx)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::takes_keyboard_focus;

    #[test]
    fn pip_takes_the_keyboard_only_while_active_and_unfocused() {
        assert!(takes_keyboard_focus(true, false));
        assert!(!takes_keyboard_focus(false, false));
        assert!(!takes_keyboard_focus(false, true));
        assert!(!takes_keyboard_focus(true, true));
    }
}
