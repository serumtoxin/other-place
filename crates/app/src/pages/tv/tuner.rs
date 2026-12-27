use std::time::{Duration, Instant};

use gpui::{AppContext, AsyncWindowContext, Context, Focusable, WeakEntity, Window};
use twitch::gql::StreamCard;

use super::{MIN_LOAD_GAP, REFILL_COOLDOWN, SETTLE_MS, STATIC_MS, TvMode, TvPage};
use crate::chat::dock::ChatDock;
use crate::player_view::WatchInfo;
use crate::runtime;
use crate::state::AppState;
use crate::widgets::input::{InputEvent, TextInput};

impl TvPage {
    pub(super) fn toggle_auto(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.auto_paused = !self.auto_paused;
        self.schedule_flip(window, cx);
        cx.notify();
    }

    pub(super) fn set_mode(&mut self, mode: TvMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            self.pool.clear();
            self.category = None;
            self.flip(window, cx);
        }
    }

    pub(super) fn pick_category(&mut self, name: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = TvMode::Category;
        self.chosen_category = name;
        self.pool.clear();
        self.category = None;
        self.history.truncate(self.history_pos + 1);
        self.flip(window, cx);
        cx.notify();
    }

    pub(super) fn open_category_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cat_input.is_none() {
            let input = cx.new(|cx| TextInput::new("search categories…", cx));
            let sub = cx.subscribe_in(&input, window, |this: &mut TvPage, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Changed => {
                    let q = input.read(cx).text().to_string();
                    this.search_categories(q, cx);
                }
                InputEvent::Submit => {
                    let empty = input.read(cx).text().trim().is_empty();
                    let pick = if empty {
                        Some(None)
                    } else {
                        this.cat_results.first().map(|(n, _)| Some(n.clone()))
                    };
                    if let Some(pick) = pick {
                        this.close_category_picker(window, cx);
                        this.pick_category(pick, window, cx);
                    }
                }
                InputEvent::Escape => this.close_category_picker(window, cx),
                _ => {}
            });
            self.cat_input = Some((input, sub));
        }
        if let Some((input, _)) = &self.cat_input {
            input.update(cx, |i, cx| i.set_text("", cx));
            let fh = input.focus_handle(cx);
            window.focus(&fh, cx);
        }
        self.cat_results.clear();
        self.cat_searching = false;
        self.cat_search_failed = false;
        self.cat_needs_sign_in = false;
        self.cat_open = true;
        cx.notify();
    }

    pub(super) fn close_category_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cat_open = false;
        self.cat_search = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn search_categories(&mut self, text: String, cx: &mut Context<Self>) {
        let q = text.trim().to_lowercase();
        if q.is_empty() {
            self.cat_results.clear();
            self.cat_searching = false;
            self.cat_search_failed = false;
            self.cat_needs_sign_in = false;
            self.cat_search = None;
            cx.notify();
            return;
        }
        let state = AppState::global(cx);
        let helix = state.read(cx).helix.clone();
        let known: Vec<(String, Option<u64>)> = state
            .read(cx)
            .top_games
            .iter()
            .filter(|g| g.name.to_lowercase().contains(&q))
            .map(|g| (g.name.clone(), Some(g.viewers)))
            .collect();
        self.cat_results = known.clone();
        self.cat_search_failed = false;
        self.cat_needs_sign_in = helix.is_none();
        if helix.is_none() {
            self.cat_searching = false;
            self.cat_search = None;
            cx.notify();
            return;
        }
        self.cat_searching = true;
        cx.notify();
        self.cat_search = Some(cx.spawn(async move |this: WeakEntity<TvPage>, cx: &mut gpui::AsyncApp| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let outcome = runtime::spawn(async move { crate::search::search_categories(helix, q).await }).await;
            let status = crate::search::SearchStatus::of(&outcome);
            let found: Vec<twitch::gql::Game> = match outcome {
                crate::search::SearchOutcome::Results(list) => list,
                crate::search::SearchOutcome::NeedsSignIn | crate::search::SearchOutcome::Failed => Vec::new(),
            };
            this.update(cx, |this, cx| {
                let mut results = known;
                for g in found {
                    if !results.iter().any(|(n, _)| n.eq_ignore_ascii_case(&g.name)) {
                        results.push((g.name, None));
                    }
                }
                results.sort_by_key(|(_, v)| std::cmp::Reverse(*v));
                this.cat_results = results;
                this.cat_searching = false;
                this.cat_search_failed = status == crate::search::SearchStatus::Failed;
                this.cat_needs_sign_in = status == crate::search::SearchStatus::NeedsSignIn;
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn flip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history_pos + 1 < self.history.len() {
            self.history_pos += 1;
            let (s, no) = self.history[self.history_pos].clone();
            self.channel_no = no;
            self.tune(s, window, cx);
            return;
        }
        if self.pool.is_empty() {
            self.refill(window, cx);
            return;
        }
        let recent: Vec<String> = self.history.iter().rev().take(20).map(|(s, _)| s.login.clone()).collect();
        let candidates: Vec<usize> = (0..self.pool.len()).filter(|i| !recent.contains(&self.pool[*i].login)).collect();
        let ix = if candidates.is_empty() {
            rand::random_range(0..self.pool.len())
        } else {
            candidates[rand::random_range(0..candidates.len())]
        };
        let stream = self.pool.swap_remove(ix);
        let no = loop {
            let n = rand::random_range(2..100);
            if n != self.channel_no {
                break n;
            }
        };
        self.channel_no = no;
        self.history.push((stream.clone(), no));
        if self.history.len() > 50 {
            self.history.remove(0);
        }
        self.history_pos = self.history.len() - 1;
        self.tune(stream, window, cx);
    }

    pub(super) fn prev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history_pos > 0 {
            self.history_pos -= 1;
            let (s, no) = self.history[self.history_pos].clone();
            self.channel_no = no;
            self.tune(s, window, cx);
        }
    }

    fn refill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        if let Some(left) = self.last_refill.map(|t| REFILL_COOLDOWN.saturating_sub(t.elapsed())).filter(|d| !d.is_zero()) {
            self.loading = true;
            cx.spawn_in(window, async move |this: WeakEntity<TvPage>, cx: &mut AsyncWindowContext| {
                cx.background_executor().timer(left).await;
                this.update_in(cx, |this, window, cx| {
                    this.loading = false;
                    if this.active && this.pool.is_empty() {
                        this.refill(window, cx);
                    }
                })
                .ok();
            })
            .detach();
            cx.notify();
            return;
        }
        self.last_refill = Some(Instant::now());
        self.loading = true;
        self.error = None;
        let mode = self.mode;
        let chosen = self.chosen_category.clone();
        cx.spawn_in(window, async move |this: WeakEntity<TvPage>, cx: &mut AsyncWindowContext| {
            let pick: u64 = rand::random();
            let result = runtime::spawn(async move {
                let http = runtime::http();
                match mode {
                    TvMode::Top => twitch::gql::top_100(&http).await.map(|l| (None, l)),
                    TvMode::Anything => twitch::gql::random_streams(&http).await.map(|l| (None, l)),
                    TvMode::Category => match chosen {
                        Some(name) => {
                            let sort = ["VIEWER_COUNT_ASC", "VIEWER_COUNT", "RECENT"][(pick % 3) as usize];
                            twitch::gql::game_streams(&http, &name, 100, Some(sort)).await.map(|(g, l)| (Some(g.name), l))
                        }
                        None => twitch::gql::random_category_streams(&http, pick).await.map(|(g, l)| (Some(g.name), l)),
                    },
                    TvMode::NoPixel => match twitch::gql::event_streams(&http, "nopixel-v").await {
                        Ok(l) if !l.is_empty() => Ok((None, l)),
                        other => {
                            if let Err(e) = other {
                                log::warn!("nopixel event list: {e:#}");
                            }
                            twitch::gql::tagged_streams(&http, "Grand Theft Auto V", "NoPixel", 100).await.map(|l| (None, l))
                        }
                    },
                }
            })
            .await;
            this.update_in(cx, |this, window, cx| {
                this.loading = false;
                match result {
                    Ok((category, list)) if !list.is_empty() => {
                        this.pool = list;
                        this.category = category;
                        this.flip(window, cx);
                    }
                    Ok(_) => this.error = Some("No streams found, try again".into()),
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn tune(&mut self, stream: StreamCard, window: &mut Window, cx: &mut Context<Self>) {
        if !self.active {
            return;
        }
        let st = self.player.read(cx).player().status();
        crate::sound::play_static_at(st.volume, st.muted, self.channel_no);
        self.switched_at = Instant::now();
        let info = WatchInfo {
            channel_name: stream.display_name.clone(),
            title: stream.title.clone(),
            game: stream.game.clone(),
            thumbnail: stream.thumbnail.clone(),
            ..WatchInfo::live(&stream.login)
        };
        let mut wait = Duration::from_millis(SETTLE_MS);
        if let Some(t) = self.last_load {
            wait = wait.max(MIN_LOAD_GAP.saturating_sub(t.elapsed()));
        }
        self.pending_load = Some(cx.spawn_in(window, async move |this: WeakEntity<TvPage>, cx: &mut AsyncWindowContext| {
            cx.background_executor().timer(wait).await;
            this.update_in(cx, |this, window, cx| {
                if !this.active {
                    return;
                }
                this.last_load = Some(Instant::now());
                this.player.update(cx, |p, cx| p.open(info.clone(), cx));
                let player = this.player.read(cx).player();
                ChatDock::global(cx).update(cx, |d, cx| d.set_watching(Some(&info), Some(player), window, cx));
            })
            .ok();
        }));
        self.schedule_flip(window, cx);
        cx.spawn_in(window, async move |this: WeakEntity<TvPage>, cx: &mut AsyncWindowContext| {
            for _ in 0..(STATIC_MS / 33 + 2) {
                cx.background_executor().timer(Duration::from_millis(33)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn schedule_flip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.next_flip = None;
        self.flip_at = None;
        if self.interval == 0 || self.auto_paused || !self.active {
            return;
        }
        let at = Instant::now() + Duration::from_secs(self.interval);
        self.flip_at = Some(at);
        self.next_flip = Some(cx.spawn_in(window, async move |this: WeakEntity<TvPage>, cx: &mut AsyncWindowContext| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let done = Instant::now() >= at;
            let ok = this
                .update_in(cx, |this, window, cx| {
                    if done {
                        this.flip(window, cx);
                    } else {
                        cx.notify();
                    }
                })
                .is_ok();
            if done || !ok {
                break;
            }
        }));
    }
}
