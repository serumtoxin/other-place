#![cfg_attr(windows, windows_subsystem = "windows")]

mod app_icon;
mod assets;
mod ax_art;
mod chat;
mod clicks;
mod components;
mod emote_store;
mod frog;
mod hover;
mod http;
mod images;
mod logging;
mod mac;
mod motion;
mod nav;
mod notify;
mod pages;
mod palette;
mod player_view;
mod root;
mod runtime;
mod search;
mod secrets;
mod settings;
mod sound;
mod sidebar;
mod session;
mod state;
mod storage;
mod topbar;
mod theme;
mod updates;
mod themes;
mod userdata;
mod widgets;

use gpui::App;

fn main() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("{}", updates::version_line());
        return;
    }
    logging::init();
    runtime::rt();

    let app = gpui_platform::application()
        .with_assets(assets::Assets)
        .with_http_client(http::ReqwestClient::new());
    app.on_reopen(|_| session::command(mac::MenuBarCommand::Open));
    app.run(|cx: &mut App| {
        motion::init(cx);
        themes::register_fonts(cx);
        widgets::input::bind_keys(cx);
        chat::view::bind_keys(cx);
        chat::history::init(cx);
        player_view::bind_keys(cx);
        root::bind_keys(cx);
        pages::tv::bind_keys(cx);
        pages::watch::tabs::bind_keys(cx);

        state::AppState::init(cx);
        mac::set_dock_icon(app_icon::dock_png());
        let notifier = notify::init(cx);
        notifier.update(cx, |n, cx| {
            for problem in storage::take_problems() {
                n.app_notice(problem.title, problem.body, None, cx);
            }
        });
        updates::init(cx);

        session::init(cx);
        session::open(cx);
    });
}

/// Builds a `KeyBinding` that resolves `secondary-` for the host OS (`cmd` on
/// macOS, `ctrl` elsewhere) using `KeyBinding::load`.
pub fn key_binding<A: gpui::Action>(
    keystrokes: &str,
    action: A,
    context: Option<&str>,
    cx: &App,
) -> gpui::KeyBinding {
    let predicate = context.map(|ctx| gpui::KeyBindingContextPredicate::parse(ctx).unwrap().into());
    gpui::KeyBinding::load(keystrokes, Box::new(action), predicate, false, None, cx).unwrap()
}
