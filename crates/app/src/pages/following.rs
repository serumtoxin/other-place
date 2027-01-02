use std::collections::HashMap;

use gpui::{
    AnyElement, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px,
};
use twitch::helix::Stream;

use super::cards;
use crate::nav::{self, NavRequest};
use crate::player_view::WatchInfo;
use crate::settings::FollowSection;
use crate::state::{AppState, FeedTrouble, LoginState};
use crate::theme;
use crate::userdata::HistoryKind;
use crate::widgets::input::{InputEvent, TextInput, text_field};
use crate::widgets::{self, ButtonStyle, button, icon, icon_button, tabs};

#[derive(Clone)]
struct DraggedChannel {
    id: String,
    name: String,
    avatar: String,
}

impl Render for DraggedChannel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_2p5()
            .h(px(theme::spacing::CONTROL_H))
            .rounded_full()
            .bg(theme::marker())
            .shadow(theme::popover_shadow())
            .font_family(theme::mono_font())
            .text_size(px(theme::text::LG))
            .text_color(theme::on_marker())
            .child(widgets::avatar(self.avatar.clone(), px(22.)))
            .child(self.name.clone())
    }
}

#[derive(Clone)]
struct Channel {
    id: String,
    login: String,
    name: String,
    avatar: String,
    live: Option<Stream>,
}

pub struct FollowingPage {
    app_state: Entity<AppState>,
    filter: Entity<TextInput>,
    renaming: Option<(u64, Entity<TextInput>, Subscription)>,
    menu: Option<cards::StreamerMenu>,
    _subs: Vec<Subscription>,
}

impl FollowingPage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let app_state = AppState::global(cx);
        let filter = cx.new(|cx| TextInput::new("Filter followed channels", cx));
        let subs = vec![
            cx.observe(&app_state, |_, _, cx| cx.notify()),
            cx.observe(&filter, |_, _, cx| cx.notify()),
        ];
        Self { app_state, filter, renaming: None, menu: None, _subs: subs }
    }

    fn update_following(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut crate::settings::FollowingSettings)) {
        self.app_state.update(cx, |s, cx| s.update_settings(cx, |st| f(&mut st.following)));
    }

    fn start_rename(&mut self, id: u64, current: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            let mut i = TextInput::new("Folder name", cx);
            i.max_len = Some(40);
            i.set_text(current, cx);
            i
        });
        let sub = cx.subscribe_in(&input, window, move |this: &mut FollowingPage, input, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Submit | InputEvent::Blurred | InputEvent::Escape) {
                let name = input.read(cx).text().trim().to_string();
                if !name.is_empty() && *ev != InputEvent::Escape {
                    this.update_following(cx, |f| {
                        if let Some(folder) = f.folder_mut(id) {
                            folder.name = name;
                        }
                    });
                }
                this.renaming = None;
                cx.notify();
            }
        });
        let fh = input.focus_handle(cx);
        window.focus(&fh, cx);
        self.renaming = Some((id, input, sub));
        cx.notify();
    }

    fn drop_target(&self, el: gpui::Stateful<gpui::Div>, section: FollowSection, before: Option<String>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        el.drag_over::<DraggedChannel>(|s, _, _, _| s.bg(theme::accent_soft()))
            .on_drop(cx.listener(move |this, d: &DraggedChannel, _, cx| {
                let before = before.clone();
                this.update_following(cx, |f| f.move_to(&d.id, section, before.as_deref()));
            }))
    }

    fn channel_item(&self, ix: usize, ch: &Channel, section: FollowSection, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let favorite = section == FollowSection::Favorites;
        let dragged = DraggedChannel { id: ch.id.clone(), name: ch.name.clone(), avatar: ch.avatar.clone() };
        let menu_login = ch.login.clone();
        let menu_name = ch.name.clone();
        let menu_uid = ch.id.clone();
        let (base, menu_live) = if let Some(s) = &ch.live {
            let info = WatchInfo {
                kind: HistoryKind::Stream,
                id: s.user_login.clone(),
                channel_login: s.user_login.clone(),
                channel_name: s.user_name.clone(),
                channel_id: Some(s.user_id.clone()),
                title: s.title.clone(),
                game: s.game_name.clone(),
                thumbnail: s.thumbnail(440, 248),
                start: 0.0,
            };
            let menu_info = info.clone();
            let star_id = ch.id.clone();
            let star_focus = window
                .use_keyed_state(SharedStr::from(format!("picture-star-focus-{}", ch.id)), cx, |_, cx| cx.focus_handle().tab_stop(true))
                .read(cx)
                .clone();
            let star = widgets::icon_button_on_picture_tinted(
                SharedStr::from(format!("star-{}", ch.id)),
                "star",
                if favorite { theme::on_marker() } else { theme::text() },
                favorite,
                star_focus,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let id = star_id.clone();
                    this.update_following(cx, |f| f.toggle_favorite(&id));
                }),
            )
            .rounded_full()
            .tooltip(move |_, cx| widgets::Tooltip::view(if favorite { "Unpin from favorites" } else { "Pin to favorites" }, cx));
            let bell_focus = window
                .use_keyed_state(SharedStr::from(format!("picture-bell-focus-{}", ch.id)), cx, |_, cx| cx.focus_handle().tab_stop(true))
                .read(cx)
                .clone();
            let bell = crate::notify::bell_on_picture(SharedStr::from(format!("bell-{}", ch.id)), &ch.login, &ch.name, bell_focus, cx).rounded_full();
            (
                div()
                    .id(SharedStr::from(format!("follow-live-{}", ch.id)))
                    .relative()
                    .p_1()
                    .rounded(theme::radius_sm())
                    .child(cards::stream_card(("live-card", ix), info, s.viewer_count, widgets::uptime(&s.started_at)))
                    .child(div().absolute().top(px(theme::spacing::GAP_MD)).right(px(theme::spacing::GAP_MD)).flex().gap_1().child(bell).child(star)),
                Some(menu_info),
            )
        } else {
            let login = ch.login.clone();
            let star_id = ch.id.clone();
            let on_star = cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let id = star_id.clone();
                this.update_following(cx, |f| f.toggle_favorite(&id));
            });
            let star_key = SharedStr::from(format!("star-{}", ch.id));
            let star = if favorite {
                widgets::icon_button_marked(star_key, "star", theme::on_marker(), on_star)
            } else {
                widgets::icon_button_tinted(star_key, "star", theme::text(), on_star).bg(theme::overlay())
            }
            .rounded_full()
            .tooltip(move |_, cx| widgets::Tooltip::view(if favorite { "Unpin from favorites" } else { "Pin to favorites" }, cx));
            (
                div()
                    .id(SharedStr::from(format!("follow-off-{}", ch.id)))
                    .w(px(cards::fit_column(230.)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_1p5()
                    .pr_2()
                    .rounded_full()
                    .cursor_pointer()
                    .font_family(theme::mono_font())
                    .hover(|s| s.bg(theme::hover()))
                    .child(widgets::avatar(ch.avatar.clone(), px(28.)).opacity(0.75))
                    .child(widgets::fit_name("name", ch.name.clone()).flex_1().min_w_0().text_size(px(theme::text::LG)).text_color(theme::text_muted()))
                    .child(crate::notify::bell(SharedStr::from(format!("bell-{}", ch.id)), &ch.login, &ch.name, cx))
                    .child(star)
                    .on_click(move |_, _, cx| nav::navigate(cx, NavRequest::Profile(login.clone()))),
                None,
            )
        };
        self.drop_target(base, section, Some(ch.id.clone()), cx)
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.menu = Some(cards::StreamerMenu {
                    position: ev.position,
                    login: menu_login.clone(),
                    name: menu_name.clone(),
                    live: menu_live.clone(),
                    user_id: Some(menu_uid.clone()),
                });
                cx.notify();
            }))
            .on_drag(dragged, |d, _, _, cx| cx.new(|_| d.clone()))
            .into_any_element()
    }

    fn section(
        &self,
        section: FollowSection,
        title: String,
        channels: Vec<Channel>,
        empty_hint: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let following = self.app_state.read(cx).settings.following.clone();
        let collapsed = match section {
            FollowSection::Folder(id) => following.folders.iter().find(|f| f.id == id).is_some_and(|f| f.collapsed),
            _ => false,
        };
        let live_n = channels.iter().filter(|c| c.live.is_some()).count();
        let key = match section {
            FollowSection::Favorites => "fav".to_string(),
            FollowSection::Rest => "rest".to_string(),
            FollowSection::Folder(id) => format!("folder-{id}"),
        };

        let mut head = div()
            .id(SharedStr::from(format!("section-head-{key}")))
            .flex()
            .items_center()
            .gap_2()
            .pt_1()
            .pb_0p5()
            .px_1();
        head = match section {
            FollowSection::Favorites => head.child(icon("star").size_4().text_color(theme::readable_on(theme::marker(), theme::bg(), 3.))),
            FollowSection::Folder(id) => head.child(widgets::icon_button_sm(
                SharedStr::from(format!("collapse-{id}")),
                if collapsed { "chevron-right" } else { "chevron-down" },
                cx.listener(move |this, _, _, cx| {
                    this.update_following(cx, |f| {
                        if let Some(folder) = f.folder_mut(id) {
                            folder.collapsed = !folder.collapsed;
                        }
                    })
                }),
            )),
            FollowSection::Rest => head,
        };
        let renaming = match (section, &self.renaming) {
            (FollowSection::Folder(id), Some((rid, input, _))) if id == *rid => Some(input.clone()),
            _ => None,
        };
        head = match renaming {
            Some(input) => head.child(text_field(&input, window, cx).w(px(220.))),
            None => head.child(widgets::section_title(format!("{title} · {live_n} live / {}", channels.len()))),
        };
        if let FollowSection::Folder(id) = section {
            let name = title.clone();
            head = head
                .child(icon_button(SharedStr::from(format!("rename-{id}")), "note", cx.listener(move |this, _, window, cx| {
                    this.start_rename(id, name.clone(), window, cx)
                })))
                .child(icon_button(SharedStr::from(format!("delete-{id}")), "trash", cx.listener(move |this, _, _, cx| {
                    this.update_following(cx, |f| f.delete_folder(id))
                })));
        }
        let head = self.drop_target(head, section, None, cx);

        let (live, offline): (Vec<_>, Vec<_>) = channels.into_iter().partition(|c| c.live.is_some());
        let mut body = div().flex().flex_col().gap_4();
        if live.is_empty() && offline.is_empty() {
            body = body.child(
                self.drop_target(
                    div()
                        .id(SharedStr::from(format!("section-empty-{key}")))
                        .p_4()
                        .rounded(theme::radius_md())
                        .bg(theme::hover())
                        .text_size(px(theme::text::LG))
                        .text_color(theme::text_dim())
                        .child(empty_hint),
                    section,
                    None,
                    cx,
                ),
            );
        }
        if !live.is_empty() {
            let items: Vec<AnyElement> = live.iter().enumerate().map(|(i, c)| self.channel_item(i, c, section, window, cx)).collect();
            body = body.child(div().flex().flex_wrap().gap_3().children(items));
        }
        if !offline.is_empty() {
            let items: Vec<AnyElement> = offline.iter().enumerate().map(|(i, c)| self.channel_item(i, c, section, window, cx)).collect();
            body = body.child(div().flex().flex_wrap().gap_2().children(items));
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(head)
            .when(!collapsed, |d| d.child(body))
            .into_any_element()
    }
}

type SharedStr = gpui::SharedString;

impl Render for FollowingPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.app_state.read(cx);
        let logged_in = state.is_logged_in() || !state.follows.is_empty();
        let filter = self.filter.read(cx).text().to_lowercase();
        let following = state.settings.following.clone();
        let organized = !following.sort_by_viewers;
        let loading = state.follows_loading;
        let trouble = state.feed_trouble.clone();
        let validating = state.login == LoginState::Validating;
        let live_by_id: HashMap<String, Stream> = state.live.iter().map(|s| (s.user_id.clone(), s.clone())).collect();
        let channels: Vec<Channel> = state
            .follows
            .iter()
            .map(|f| Channel {
                id: f.broadcaster_id.clone(),
                login: f.broadcaster_login.clone(),
                name: live_by_id.get(&f.broadcaster_id).map(|s| s.user_name.clone()).unwrap_or_else(|| f.broadcaster_name.clone()),
                avatar: state.users.get(&f.broadcaster_id).map(|u| u.profile_image_url.clone()).unwrap_or_default(),
                live: live_by_id.get(&f.broadcaster_id).cloned(),
            })
            .filter(|c| {
                filter.is_empty()
                    || c.name.to_lowercase().contains(&filter)
                    || c.live.as_ref().is_some_and(|s| s.game_name.to_lowercase().contains(&filter))
            })
            .collect();
        let viewers: HashMap<String, u64> = live_by_id.iter().map(|(k, s)| (k.clone(), s.viewer_count)).collect();
        let app_state = self.app_state.clone();
        let is_logged_in = state.is_logged_in();
        let follow_count = state.follows.len();
        let all_ids: Vec<String> = state.follows.iter().map(|f| f.broadcaster_id.clone()).collect();

        if organized {
            let mut missing: Vec<String> = all_ids
                .iter()
                .filter(|id| following.section_of(id) == FollowSection::Rest && !following.order.contains(id))
                .cloned()
                .collect();
            if !missing.is_empty() {
                missing.sort_by_key(|id| std::cmp::Reverse(viewers.get(id).copied().unwrap_or(0)));
                let app_state = app_state.clone();
                cx.defer(move |cx| app_state.update(cx, |s, cx| s.update_settings(cx, |st| st.following.order.extend(missing))));
            }
        }

        let this = cx.entity();
        let mode = tabs(
            "follow-mode",
            vec![(false, "Organized".into()), (true, "By viewers".into())],
            following.sort_by_viewers,
            move |v, _, cx| {
                this.update(cx, |p, cx| p.update_following(cx, |f| f.sort_by_viewers = v));
            },
            window,
            cx,
        );
        let live_count = live_by_id.len();
        let header = cards::header(
            "Following",
            if trouble.is_some() && logged_in {
                "loading…".to_string()
            } else {
                format!("{live_count} of {follow_count} live")
            },
        );
        let controls = div()
            .flex()
            .flex_wrap()
            .min_w_0()
            .items_center()
            .gap_x_4()
            .gap_y_2()
            .child(text_field(&self.filter, window, cx).w(px(cards::fit_column(250.))))
            .when(logged_in, |d| d.child(mode))
            .when(logged_in && organized, |d| {
                d.child(button("new-folder", "New folder", ButtonStyle::Secondary, cx.listener(|this, _, window, cx| {
                    let mut id = 0;
                    this.update_following(cx, |f| id = f.add_folder("New folder"));
                    this.start_rename(id, "New folder".into(), window, cx);
                })))
            })
            .when(is_logged_in, |d| {
                d.child(widgets::icon_button("refresh", "refresh", move |_, _, cx| {
                    app_state.update(cx, |s, cx| s.refresh_follows(cx));
                    crate::images::refresh_live_previews(cx);
                }))
            });
        let header = header.child(controls);

        let mut body = div().flex().flex_col().gap_8();
        if !logged_in {
            body = body.child(
                widgets::panel()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_3()
                    .py_4()
                    .child(widgets::display_text(if validating { "Signing in…" } else { "Sign in to see who you follow" }, 13.).text_color(theme::text()))
                    .child(div().text_size(px(theme::text::LG)).text_color(theme::text_muted()).child("Browse works without an account, and you can watch any channel and read its chat. Searching channels and categories needs a Twitch sign-in."))
                    .child(button("to-settings", "Open account settings", ButtonStyle::Primary, |_, _, cx| nav::navigate(cx, NavRequest::Settings))),
            );
        }
        if let Some(trouble) = trouble.filter(|_| logged_in) {
            let (what, next) = match trouble {
                FeedTrouble::Renewing => ("your twitch login ran out.".to_string(), "renewing it, then refreshing your channels…".to_string()),
                FeedTrouble::Waiting { reason, at } => (reason, format!("refreshing again in {}s…", at.saturating_duration_since(std::time::Instant::now()).as_secs_f32().ceil() as u64)),
                FeedTrouble::Retrying { reason } => (reason, "refreshing your channels now…".to_string()),
            };
            let app_state = self.app_state.clone();
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_2()
                    .py_6()
                    .child(widgets::display_text("reconnecting to twitch", 13.).text_color(theme::text()))
                    .child(widgets::mono(theme::text::MD).text_color(theme::text_muted()).child(what))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(6.)).rounded_full().bg(theme::accent()))
                            .child(widgets::mono(theme::text::MD).text_color(theme::accent_ink()).child(next)),
                    )
                    .child(
                        div().pt_2().child(button("feed-retry", "refresh now", ButtonStyle::Secondary, move |_, _, cx| {
                            app_state.update(cx, |s, cx| s.refresh_follows(cx));
                            crate::images::refresh_live_previews(cx);
                        })),
                    ),
            );
        } else if logged_in && !organized {
            body = body.child(self.plain(channels, loading, window, cx));
        } else if logged_in {
            if !following.intro_seen {
                body = body.child(
                    div()
                        .flex()
                        .items_start()
                        .gap_4()
                        .py_2()
                        .px_1()
                        .child(icon("star").size_5().text_color(theme::accent_ink()))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .text_size(px(theme::text::LG))
                                .text_color(theme::text_muted())
                                .child(widgets::display_text("Organize who you follow", 13.).text_color(theme::text()))
                                .child("Channels start out sorted by viewers. From here the order is yours and it stays put:")
                                .child("★  Click the star on a channel to pin it to Favorites at the top.")
                                .child("⇅  Drag channels to reorder them, or onto a section header to move them.")
                                .child("▣  Use New folder to group channels; folders can be renamed and collapsed.")
                                .child("Prefer a plain list? Switch to By viewers in the header."),
                        )
                        .child(button("intro-ok", "Got it", ButtonStyle::Secondary, cx.listener(|this, _, _, cx| {
                            this.update_following(cx, |f| f.intro_seen = true)
                        }))),
                );
            }
            let mut favorites = Vec::new();
            let mut folders: HashMap<u64, Vec<Channel>> = HashMap::new();
            let mut rest = Vec::new();
            for c in channels {
                match following.section_of(&c.id) {
                    FollowSection::Favorites => favorites.push(c),
                    FollowSection::Folder(id) => folders.entry(id).or_default().push(c),
                    FollowSection::Rest => rest.push(c),
                }
            }
            let arrange = |section: FollowSection, list: Vec<Channel>| -> Vec<Channel> {
                let mut ids: Vec<String> = list.iter().map(|c| c.id.clone()).collect();
                following.arrange(section, &mut ids, &|id| viewers.get(id).copied().unwrap_or(0));
                let mut by_id: HashMap<String, Channel> = list.into_iter().map(|c| (c.id.clone(), c)).collect();
                ids.into_iter().filter_map(|id| by_id.remove(&id)).collect()
            };
            let favorites = arrange(FollowSection::Favorites, favorites);
            body = body.child(self.section(FollowSection::Favorites, "Favorites".into(), favorites, "Click ☆ on a channel or drag it here to pin it.", window, cx));
            for folder in &following.folders {
                let members = arrange(FollowSection::Folder(folder.id), folders.remove(&folder.id).unwrap_or_default());
                body = body.child(self.section(FollowSection::Folder(folder.id), folder.name.clone(), members, "Drag channels here.", window, cx));
            }
            let rest = arrange(FollowSection::Rest, rest);
            let title = if following.folders.is_empty() { "Channels" } else { "Everything else" };
            body = body.child(self.section(FollowSection::Rest, title.into(), rest, if loading { "Loading…" } else { "Nothing here." }, window, cx));
        }

        let page_entity = cx.entity();
        let menu = self.menu.clone().map(|m| {
            cards::render_streamer_menu(
                "following-streamer-menu",
                m,
                move |cx| {
                    page_entity.update(cx, |p, cx| {
                        p.menu = None;
                        cx.notify();
                    });
                },
                cx,
            )
        });
        cards::page("following-page", cards::content().child(header).child(body)).children(menu)
    }
}

impl FollowingPage {
    fn plain(&self, channels: Vec<Channel>, loading: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (mut live, mut offline): (Vec<_>, Vec<_>) = channels.into_iter().partition(|c| c.live.is_some());
        live.sort_by_key(|c| std::cmp::Reverse(c.live.as_ref().map_or(0, |s| s.viewer_count)));
        offline.sort_by_key(|c| c.name.to_lowercase());
        let live_items: Vec<AnyElement> = live.iter().enumerate().map(|(i, c)| self.channel_item(i, c, FollowSection::Rest, window, cx)).collect();
        let offline_items: Vec<AnyElement> = offline.iter().enumerate().map(|(i, c)| self.channel_item(i, c, FollowSection::Rest, window, cx)).collect();
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(widgets::section_title(format!("Live now ({})", live_items.len())))
                    .child(if live_items.is_empty() {
                        widgets::empty_state(if loading { "Loading…" } else { "No followed channels are live right now." }).into_any_element()
                    } else {
                        div().flex().flex_wrap().gap_2().children(live_items).into_any_element()
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(widgets::section_title(format!("Offline ({})", offline_items.len())))
                    .child(div().flex().flex_wrap().gap_2().children(offline_items)),
            )
            .into_any_element()
    }
}
