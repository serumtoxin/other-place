use std::sync::Mutex;

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{App, AppContext, Bounds, Global, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions, px, size};

use crate::chat::dock::ChatDock;
use crate::chat::hub::ChatHub;
use crate::emote_store::EmoteStore;
use crate::mac::{self, MenuBarCommand};
use crate::nav::{self, NavRequest};
use crate::player_view::WatchInfo;
use crate::root::Root;
use crate::state::AppState;
use crate::{app_icon, images};

#[derive(Default)]
struct Session {
    main: Option<WindowHandle<Root>>,
    opening: bool,
    pending_nav: Option<NavRequest>,
    started: bool,
    in_menu_bar: bool,
}

impl Global for Session {}

enum Command {
    MenuBar(MenuBarCommand),
    Watch(String),
}

static COMMANDS: Mutex<Option<mpsc::UnboundedSender<Command>>> = Mutex::new(None);

fn send(command: Command) {
    if let Some(tx) = &*COMMANDS.lock().unwrap() {
        let _ = tx.unbounded_send(command);
    }
}

pub fn command(command: MenuBarCommand) {
    send(Command::MenuBar(command));
}

pub fn init(cx: &mut App) {
    let (tx, mut rx) = mpsc::unbounded();
    *COMMANDS.lock().unwrap() = Some(tx);
    cx.set_global(Session::default());
    crate::notify::init_system(|login| send(Command::Watch(login)));
    cx.spawn(async move |cx| {
        while let Some(command) = rx.next().await {
            let _ = cx.update(|cx| match command {
                Command::MenuBar(MenuBarCommand::Open) => open(cx),
                Command::MenuBar(MenuBarCommand::Quit) => cx.quit(),
                Command::Watch(login) => {
                    open_with(cx, Some(NavRequest::Watch(WatchInfo::live(&login))));
                }
            });
        }
    })
    .detach();

    sync_menu_bar(cx);
    cx.observe(&AppState::global(cx), |_, cx| sync_menu_bar(cx)).detach();
    cx.on_window_closed(|cx, _| {
        if !cx.windows().is_empty() {
            return;
        }
        if keep_in_menu_bar(cx) {
            to_menu_bar(cx);
        } else {
            cx.quit();
        }
    })
    .detach();
}

fn keep_in_menu_bar(cx: &App) -> bool {
    cfg!(target_os = "macos") && AppState::global(cx).read(cx).settings.notifications.menu_bar
}

fn sync_menu_bar(cx: &mut App) {
    let want = keep_in_menu_bar(cx);
    let session = cx.global_mut::<Session>();
    if session.in_menu_bar == want {
        return;
    }
    session.in_menu_bar = want;
    if want {
        mac::show_status_item(app_icon::menu_bar_png(), command);
    } else {
        mac::hide_status_item();
    }
}

pub fn open(cx: &mut App) {
    open_with(cx, None);
}

fn open_with(cx: &mut App, nav_req: Option<NavRequest>) {
    let main = cx.global::<Session>().main;
    if let Some(main) = main
        && main.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        cx.activate(true);
        if let Some(req) = nav_req {
            nav::navigate(cx, req);
        }
        return;
    }
    if cx.global::<Session>().opening {
        if let Some(req) = nav_req {
            cx.global_mut::<Session>().pending_nav = Some(req);
        }
        return;
    }
    if !cx.global::<Session>().started {
        images::init(cx);
        EmoteStore::init(cx);
        ChatHub::init(cx);
        crate::chat::live::init(cx);
        AppState::global(cx).update(cx, |s, cx| s.set_background(false, cx));
        cx.global_mut::<Session>().started = true;
    }
    {
        let session = cx.global_mut::<Session>();
        session.opening = true;
        if let Some(req) = nav_req {
            session.pending_nav = Some(req);
        }
    }
    mac::set_dock_shown(true);
    let bounds = Bounds::centered(None, size(px(1440.), px(880.)), cx);
    let opening = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Other Place".into()),
                appears_transparent: true,
                traffic_light_position: Some(gpui::point(px(14.), px(17.))),
            }),
            window_min_size: Some(size(px(440.), px(500.))),
            app_id: Some("dev.otherplace.OtherPlace".into()),
            ..Default::default()
        },
        |window, cx| {
            window.set_window_title("Other Place");
            mac::manual_window_drag(window);
            cx.new(|cx| Root::new(window, cx))
        },
    );
    cx.spawn(async move |cx| {
        let result = opening.await;
        cx.update(|cx| {
            let pending = {
                let session = cx.global_mut::<Session>();
                session.opening = false;
                session.pending_nav.take()
            };
            match result {
                Ok(window) => {
                    cx.global_mut::<Session>().main = Some(window);
                    cx.activate(true);
                    if let Some(req) = pending {
                        nav::navigate(cx, req);
                    }
                }
                Err(error) => {
                    log::error!("failed to open window: {error:#}");
                }
            }
        });
    })
    .detach();
}

fn to_menu_bar(cx: &mut App) {
    let session = cx.global_mut::<Session>();
    session.main = None;
    if !std::mem::take(&mut session.started) {
        return;
    }
    ChatDock::stop(cx);
    ChatHub::stop(cx);
    EmoteStore::stop(cx);
    images::stop();
    AppState::global(cx).update(cx, |s, cx| s.set_background(true, cx));
    mac::set_dock_shown(false);
    log::info!("closed to the menu bar");
}
