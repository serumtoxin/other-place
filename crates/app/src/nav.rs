use gpui::{App, AppContext, Entity, EventEmitter, Global, InteractiveElement, MouseButton, ParentElement};

use crate::frog;
use crate::player_view::WatchInfo;

#[derive(Clone, Debug, PartialEq)]
pub enum NavRequest {
    Browse,
    Category(String),
    Following,
    Tv,
    ToggleChat,
    ToggleVertical,
    History,
    Settings,
    Profile(String),
    Watch(WatchInfo),
    WatchInNewTab(WatchInfo),
    ResumeWatch,
    AddStream(String),
    OpenChatTab(String),
    Back,
}

pub struct Nav;
impl EventEmitter<NavRequest> for Nav {}

struct GlobalNav(Entity<Nav>);
impl Global for GlobalNav {}

pub fn init(cx: &mut App) -> Entity<Nav> {
    let nav = cx.new(|_| Nav);
    cx.set_global(GlobalNav(nav.clone()));
    nav
}

pub fn navigate(cx: &mut App, req: NavRequest) {
    let nav = cx.global::<GlobalNav>().0.clone();
    nav.update(cx, |_, cx| cx.emit(req));
}

pub fn middle_click_new_tab<E: InteractiveElement + ParentElement>(el: E, info: WatchInfo) -> E {
    frog::source(el, &info, frog::Lift::Card).on_mouse_down(MouseButton::Middle, move |_, _, cx| {
        cx.stop_propagation();
        navigate(cx, NavRequest::WatchInNewTab(info.clone()));
    })
}
