use gpui::{AsyncApp, Context, Entity, Focusable, WeakEntity, Window};

use super::{MAX_STREAMS, Parked, WatchEvent, WatchPage};
use crate::chat::dock::ChatDock;
use crate::player_view::{PlayerView, WatchInfo};
use crate::runtime;
use crate::state::AppState;
use crate::userdata::HistoryKind;

impl WatchPage {
    pub(super) fn sync_players(&mut self, cx: &mut Context<Self>) {
        let single = self.slots.len() == 1;
        self.spotlight &= !single;
        let pip = self.pip.as_ref().map(|(_, p)| p.clone());
        let title_overlay = single && self.fullscreen && pip.is_none();
        let overlay = if self.fullscreen {
            Some(self.overlay_fullscreen)
        } else if self.theater {
            Some(self.overlay_theater)
        } else {
            None
        };
        for (i, slot) in self.slots.iter().enumerate() {
            let in_pip = pip.as_ref() == Some(&slot.player);
            let started = slot.stream.as_ref().map(|s| s.started_at.clone()).filter(|s| !s.is_empty());
            slot.player.update(cx, |p, cx| {
                p.on_video_controls = true;
                p.title_overlay = title_overlay && !in_pip;
                p.started_at = started;
                p.in_pip = in_pip;
                p.overlay_chat = overlay;
                p.persist_settings = single || i == 0;
                p.compact = !single || in_pip;
                cx.notify();
            });
        }
    }

    pub fn add_stream(&mut self, login: &str, window: &mut Window, cx: &mut Context<Self>) {
        let login = login.trim().trim_start_matches('#').to_lowercase();
        if login.is_empty() || self.slots.len() >= MAX_STREAMS {
            return;
        }
        if let Some(i) = self
            .slots
            .iter()
            .position(|s| s.player.read(cx).info().is_some_and(|i| i.channel_login.eq_ignore_ascii_case(&login)))
        {
            self.focus_stream(i, window, cx);
            return;
        }
        self.add_parked(Parked::live(&login), window, cx);
        self.tabs_changed(cx);
    }

    pub fn remove_stream(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.slots.len() <= 1 || ix >= self.slots.len() {
            return;
        }
        let slot = self.slots.remove(ix);
        slot.player.update(cx, |p, cx| p.stop(cx));
        let had_focus = self.active == ix;
        let fix = |i: usize| if i > ix { i - 1 } else { i.min(self.slots.len() - 1) };
        self.active = fix(self.active);
        if had_focus {
            self.focus_stream(self.active, window, cx);
        }
        self.sync_players(cx);
        self.update_chat(window, cx);
        self.tabs_changed(cx);
    }

    pub fn focus_stream(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.slots.len() {
            return;
        }
        let changed = self.active != ix;
        self.active = ix;
        if changed {
            self.update_chat(window, cx);
        }
        if self.slots.len() > 1 && changed {
            for (i, slot) in self.slots.iter().enumerate() {
                slot.player.read(cx).player().set_muted(i != ix);
            }
            self.save_tabs(cx);
        }
        cx.notify();
    }

    pub(super) fn set_spotlight(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = ix {
            self.focus_stream(ix, window, cx);
        }
        self.spotlight = ix.is_some() && self.slots.len() > 1;
        self.tabs_changed(cx);
    }

    /// Switch between side by side and stacked (top/bottom) tiles, remembering the choice per tab.
    pub(super) fn toggle_split(&mut self, cx: &mut Context<Self>) {
        self.split = self.split.flipped();
        self.tabs_changed(cx);
    }

    pub(super) fn drop_tile(&mut self, from: usize, onto: usize, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.slots.len();
        if from == onto || from >= n || onto >= n {
            return;
        }
        if self.spotlight && (from == self.active || onto == self.active) {
            self.focus_stream(if from == self.active { onto } else { from }, window, cx);
            return;
        }
        self.slots.swap(from, onto);
        if self.active == from {
            self.active = onto;
        } else if self.active == onto {
            self.active = from;
        }
        self.tabs_changed(cx);
    }

    pub fn open(&mut self, info: WatchInfo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((pos, slot_ix, _)) = self.find_watch_tab(&info, cx) {
            self.activate_existing_tab(pos, slot_ix, &info, window, cx);
            return;
        }
        self.show_main_tab(cx);
        self.open_here(info, true, window, cx);
    }

    pub(super) fn open_here(&mut self, info: WatchInfo, main: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.main = main;
        if let Some((handle, _)) = self.pip.take() {
            handle.update(cx, |_, window, _| window.remove_window()).ok();
        }
        while self.slots.len() > 1 {
            let slot = self.slots.pop().unwrap();
            slot.player.update(cx, |p, cx| p.stop(cx));
        }
        self.active = 0;
        self.adding = None;
        self.add_search.clear();
        self.parked = None;
        let channel = info.channel_login.to_lowercase();
        let source_live = info.kind == HistoryKind::Stream;
        if self.slots[0].player.read(cx).info().is_none_or(|i| i.channel_login.to_lowercase() != channel) {
            self.slots[0].channel = None;
            self.slots[0].links.clear();
        }
        self.slots[0].stream = None;
        self.sync_players(cx);
        let player = self.primary().clone();
        player.update(cx, |p, cx| {
            p.open(info.clone(), cx);
            let muted = p_muted_default(cx);
            p.set_muted(muted, cx);
        });
        ChatDock::global(cx).update(cx, |d, _| d.jump_to_playing());
        self.update_chat(window, cx);
        let fh = player.read(cx).focus_handle(cx);
        window.focus(&fh, cx);
        self.load_metadata(player, channel, source_live, cx);
        self.tabs_changed(cx);
    }

    pub(super) fn load_metadata(&mut self, player: Entity<PlayerView>, login: String, is_live: bool, cx: &mut Context<Self>) {
        self.load_links(player.clone(), login.clone(), cx);
        let refresh = player.clone();
        let task = cx.spawn(async move |this: WeakEntity<WatchPage>, cx: &mut AsyncApp| loop {
            let l = login.clone();
            let result = runtime::spawn(async move { twitch::gql::stream_info(&runtime::http(), &l).await }).await;
            let still_here = this
                .update(cx, |this, cx| {
                    let Some(ix) = this.slots.iter().position(|s| s.player == player) else { return false };
                    let current = player.read(cx).info().map(|i| i.channel_login.to_lowercase());
                    if current.as_deref() != Some(login.as_str()) {
                        return false;
                    }
                    if let Ok((profile, stream)) = result {
                        if let Some(s) = stream.as_ref().filter(|_| is_live) {
                            let (title, game, thumb) = (s.title.clone(), s.game.clone(), s.thumbnail.clone());
                            let id = profile.as_ref().map(|p| p.id.clone());
                            player.update(cx, |p, cx| {
                                p.update_info(
                                    |i| {
                                        i.title = title;
                                        i.game = game;
                                        i.channel_id = id.or(i.channel_id.take());
                                        if i.thumbnail.is_empty() {
                                            i.thumbnail = thumb;
                                        }
                                    },
                                    cx,
                                )
                            });
                        }
                        if let Some(p) = profile.as_ref() {
                            let name = p.display_name.clone();
                            let dock = ChatDock::global(cx);
                            dock.update(cx, |d, cx| d.set_watching_name(&login, &name, cx));
                            player.update(cx, |pv, cx| pv.update_info(|i| i.channel_name = name, cx));
                        }
                        if let Some(info) = player.read(cx).info().cloned() {
                            let avatar_thumb = profile.as_ref().map(|p| p.avatar.clone()).unwrap_or_default();
                            this.app_state.update(cx, |st, cx| {
                                let position = st.history.position(info.kind, &info.id).unwrap_or(info.start);
                                st.record_history(
                                    crate::userdata::HistoryEntry {
                                        kind: info.kind,
                                        id: info.id.clone(),
                                        channel_login: info.channel_login.clone(),
                                        channel_name: info.channel_name.clone(),
                                        title: info.title.clone(),
                                        thumbnail: if info.thumbnail.is_empty() { avatar_thumb } else { info.thumbnail.clone() },
                                        game: info.game.clone(),
                                        watched_at: chrono::Utc::now().timestamp(),
                                        position,
                                        duration: None,
                                        watched_until: None,
                                    },
                                    cx,
                                )
                            });
                        }
                        this.slots[ix].stream = stream.filter(|_| is_live);
                        this.slots[ix].channel = profile;
                        let started = this.slots[ix].stream.as_ref().map(|s| s.started_at.clone()).filter(|s| !s.is_empty());
                        this.slots[ix].player.update(cx, |p, cx| {
                            p.started_at = started;
                            cx.notify();
                        });
                        cx.notify();
                    }
                    true
                })
                .unwrap_or(false);
            if !still_here || !is_live {
                break;
            }
            cx.background_executor().timer(std::time::Duration::from_secs(60)).await;
        });
        if let Some(slot) = self.slots.iter_mut().find(|s| s.player == refresh) {
            slot.metadata = Some(task);
        }
    }

    fn load_links(&mut self, player: Entity<PlayerView>, login: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<WatchPage>, cx: &mut AsyncApp| {
            let l = login.clone();
            let Ok(links) = runtime::spawn(async move { twitch::gql::social_links(&runtime::http(), &l).await }).await else { return };
            this.update(cx, |this, cx| {
                let current = player.read(cx).info().map(|i| i.channel_login.to_lowercase());
                if let Some(slot) = this
                    .slots
                    .iter_mut()
                    .find(|s| s.player == player)
                    .filter(|_| current.as_deref() == Some(login.as_str()))
                {
                    slot.links = links;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_fullscreen(false, window, cx);
        if let Some((handle, _)) = self.pip.take() {
            handle.update(cx, |_, window, _| window.remove_window()).ok();
        }
        self.theater = false;
        if let Some(tab) = self.park_shown(cx) {
            self.parked = Some(tab);
        }
        ChatDock::global(cx).update(cx, |d, cx| d.player_stopped(cx));
        self.adding = None;
        self.add_search.clear();
        self.sync_players(cx);
        self.save_tabs(cx);
        cx.emit(WatchEvent::TabsChanged);
        cx.notify();
    }
}

fn p_muted_default(cx: &gpui::App) -> bool {
    AppState::global(cx).read(cx).settings.player.muted
}
