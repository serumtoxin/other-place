use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext, AsyncApp, Context, Entity, Focusable, InteractiveElement, IntoElement, KeyBinding, MouseButton,
    MouseDownEvent, ParentElement, Render, StatefulInteractiveElement, Styled, WeakEntity, Window, actions, div,
    prelude::*, px,
};

use super::{AddTo, MAX_STREAMS, Parked, Slot, Tab, WatchEvent, WatchPage};
use crate::chat::dock::ChatDock;
use crate::frog;
use crate::player_view::WatchInfo;
use crate::settings::{MultistreamLayout, SavedStream, SavedWatchTab, WatchTabs};
use crate::userdata::HistoryKind;
use crate::widgets::{self, ImageTooltip, Tooltip};
use crate::{runtime, theme};
use player::PlaybackState;

actions!(
    watch,
    [
        NextStreamTab,
        PrevStreamTab,
        CloseStreamTab,
        ReopenStreamTab,
        StreamTab1,
        StreamTab2,
        StreamTab3,
        StreamTab4,
        StreamTab5,
        StreamTab6,
        StreamTab7,
        StreamTab8,
        LastStreamTab
    ]
);

const CLOSED_KEPT: usize = 10;
const HIDDEN_REFRESH: Duration = Duration::from_secs(180);

pub fn bind_keys(cx: &mut App) {
    let ctx = Some("Root");
    cx.bind_keys([
        crate::key_binding("secondary-shift-]", NextStreamTab, ctx, cx),
        crate::key_binding("secondary-}", NextStreamTab, ctx, cx),
        KeyBinding::new("ctrl-pagedown", NextStreamTab, ctx),
        crate::key_binding("secondary-shift-[", PrevStreamTab, ctx, cx),
        crate::key_binding("secondary-{", PrevStreamTab, ctx, cx),
        KeyBinding::new("ctrl-pageup", PrevStreamTab, ctx),
        crate::key_binding("secondary-w", CloseStreamTab, ctx, cx),
        crate::key_binding("secondary-shift-t", ReopenStreamTab, ctx, cx),
        crate::key_binding("secondary-1", StreamTab1, ctx, cx),
        crate::key_binding("secondary-2", StreamTab2, ctx, cx),
        crate::key_binding("secondary-3", StreamTab3, ctx, cx),
        crate::key_binding("secondary-4", StreamTab4, ctx, cx),
        crate::key_binding("secondary-5", StreamTab5, ctx, cx),
        crate::key_binding("secondary-6", StreamTab6, ctx, cx),
        crate::key_binding("secondary-7", StreamTab7, ctx, cx),
        crate::key_binding("secondary-8", StreamTab8, ctx, cx),
        crate::key_binding("secondary-9", LastStreamTab, ctx, cx),
    ]);
}

pub fn tab_actions<E: InteractiveElement>(el: E, watch: Entity<WatchPage>) -> E {
    fn on<A: gpui::Action>(watch: &Entity<WatchPage>, f: fn(&mut WatchPage, &mut Window, &mut Context<WatchPage>)) -> impl Fn(&A, &mut Window, &mut App) + 'static {
        let watch = watch.clone();
        move |_, window, cx| watch.update(cx, |w, cx| f(w, window, cx))
    }
    el.on_action(on::<NextStreamTab>(&watch, |w, window, cx| w.cycle_tab(true, window, cx)))
        .on_action(on::<PrevStreamTab>(&watch, |w, window, cx| w.cycle_tab(false, window, cx)))
        .on_action(on::<CloseStreamTab>(&watch, |w, window, cx| w.close_tab(w.tab, window, cx)))
        .on_action(on::<ReopenStreamTab>(&watch, |w, window, cx| w.reopen_closed_tab(window, cx)))
        .on_action(on::<StreamTab1>(&watch, |w, window, cx| w.switch_tab(0, window, cx)))
        .on_action(on::<StreamTab2>(&watch, |w, window, cx| w.switch_tab(1, window, cx)))
        .on_action(on::<StreamTab3>(&watch, |w, window, cx| w.switch_tab(2, window, cx)))
        .on_action(on::<StreamTab4>(&watch, |w, window, cx| w.switch_tab(3, window, cx)))
        .on_action(on::<StreamTab5>(&watch, |w, window, cx| w.switch_tab(4, window, cx)))
        .on_action(on::<StreamTab6>(&watch, |w, window, cx| w.switch_tab(5, window, cx)))
        .on_action(on::<StreamTab7>(&watch, |w, window, cx| w.switch_tab(6, window, cx)))
        .on_action(on::<StreamTab8>(&watch, |w, window, cx| w.switch_tab(7, window, cx)))
        .on_action(on::<LastStreamTab>(&watch, |w, window, cx| w.switch_tab(w.tab_count() - 1, window, cx)))
}

fn keys(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") { mac } else { other }
}

#[derive(Clone)]
struct DraggedTab {
    pos: usize,
    label: String,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        widgets::mono(11.)
            .px_2p5()
            .py_1()
            .rounded_full()
            .bg(theme::surface_2())
            .shadow(theme::popover_shadow())
            .text_color(theme::text())
            .child(self.label.clone())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Drop {
    Before,
    Merge,
    After,
}

type TabAction = Rc<dyn Fn(&mut WatchPage, &mut Window, &mut Context<WatchPage>)>;

struct TabLook {
    key: String,
    names: Vec<String>,
    live: Option<bool>,
    tip: (String, String, String),
}

impl Parked {
    pub(super) fn live(login: &str) -> Self {
        Self { info: WatchInfo::live(login), stream: None, channel: None, links: Vec::new() }
    }

    fn from_saved(s: &SavedStream) -> Self {
        let info = WatchInfo {
            kind: s.kind,
            id: s.id.clone(),
            channel_login: s.channel_login.clone(),
            channel_name: s.channel_name.clone(),
            channel_id: None,
            title: s.title.clone(),
            game: String::new(),
            thumbnail: String::new(),
            start: s.start,
        };
        Self { info, stream: None, channel: None, links: Vec::new() }
    }

    fn saved(&self) -> SavedStream {
        let i = &self.info;
        SavedStream { kind: i.kind, id: i.id.clone(), channel_login: i.channel_login.clone(), channel_name: i.channel_name.clone(), title: i.title.clone(), start: i.start }
    }

    fn same(&self, other: &Parked) -> bool {
        matches_watch(&self.info, &other.info)
    }
}

pub(super) fn matches_watch(a: &WatchInfo, b: &WatchInfo) -> bool {
    if a.kind != b.kind {
        return false;
    }
    match a.kind {
        HistoryKind::Stream => a.channel_login.eq_ignore_ascii_case(&b.channel_login),
        HistoryKind::Vod | HistoryKind::Clip => a.id.eq_ignore_ascii_case(&b.id),
    }
}

fn merge_watch_info(dst: &mut WatchInfo, src: &WatchInfo) {
    if !src.channel_name.is_empty() && (dst.channel_name.is_empty() || dst.channel_name.eq_ignore_ascii_case(&dst.channel_login)) {
        dst.channel_name = src.channel_name.clone();
    }
    if dst.channel_id.is_none() && src.channel_id.is_some() {
        dst.channel_id = src.channel_id.clone();
    }
    if !src.title.is_empty() && (dst.kind == HistoryKind::Stream || dst.title.is_empty()) {
        dst.title = src.title.clone();
    }
    if !src.game.is_empty() && (dst.kind == HistoryKind::Stream || dst.game.is_empty()) {
        dst.game = src.game.clone();
    }
    if !src.thumbnail.is_empty() && (dst.kind == HistoryKind::Stream || dst.thumbnail.is_empty()) {
        dst.thumbnail = src.thumbnail.clone();
    }
    if dst.kind == HistoryKind::Vod {
        dst.start = src.start;
    }
}

fn find_matching_tab<'a, I>(current_tab: usize, tabs: I, info: &WatchInfo) -> Option<(usize, usize, bool)>
where
    I: IntoIterator<Item = (usize, Vec<&'a WatchInfo>)>,
{
    let mut solo: Option<(usize, usize)> = None;
    let mut multi: Option<(usize, usize)> = None;
    for (pos, streams) in tabs {
        let Some(slot_ix) = streams.iter().position(|s| matches_watch(s, info)) else {
            continue;
        };
        let is_solo = streams.len() == 1;
        let target = if is_solo { &mut solo } else { &mut multi };
        match *target {
            None => *target = Some((pos, slot_ix)),
            Some((prev_pos, _)) if pos == current_tab && prev_pos != current_tab => *target = Some((pos, slot_ix)),
            _ => {}
        }
    }
    if let Some((pos, slot_ix)) = solo {
        Some((pos, slot_ix, true))
    } else {
        multi.map(|(pos, slot_ix)| (pos, slot_ix, false))
    }
}

impl WatchPage {
    pub fn tab_count(&self) -> usize {
        self.tabs.len() + 1
    }

    pub fn has_tabs(&self, cx: &App) -> bool {
        self.parked.is_some() || !self.tabs.is_empty() || self.pip.is_some() || self.slots[0].player.read(cx).info().is_some()
    }

    fn hidden_index(&self, pos: usize) -> usize {
        if pos < self.tab { pos } else { pos - 1 }
    }

    fn insert_tab(&mut self, pos: usize, tab: Tab) {
        if pos <= self.tab {
            self.tabs.insert(pos, tab);
            self.tab += 1;
        } else {
            self.tabs.insert((pos - 1).min(self.tabs.len()), tab);
        }
    }

    fn remove_hidden(&mut self, pos: usize) -> Tab {
        let tab = self.tabs.remove(self.hidden_index(pos));
        if pos < self.tab {
            self.tab -= 1;
        }
        tab
    }

    fn streams_in(&self, pos: usize, cx: &App) -> usize {
        if pos == self.tab {
            self.slots.iter().filter(|s| s.player.read(cx).info().is_some()).count()
        } else {
            self.tabs[self.hidden_index(pos)].streams.len()
        }
    }

    fn snapshot(slot: &Slot, cx: &App) -> Option<Parked> {
        let mut info = slot.player.read(cx).info().cloned()?;
        if info.kind != HistoryKind::Stream {
            let at = slot.player.read(cx).player().status().position;
            if at > 0.0 {
                info.start = at;
            }
        }
        Some(Parked { info, stream: slot.stream.clone(), channel: slot.channel.clone(), links: slot.links.clone() })
    }

    fn snapshot_shown(&self, cx: &App) -> Option<Tab> {
        let mut streams = Vec::new();
        let mut active = 0;
        for (i, slot) in self.slots.iter().enumerate() {
            let Some(p) = Self::snapshot(slot, cx) else { continue };
            if i == self.active {
                active = streams.len();
            }
            streams.push(p);
        }
        (!streams.is_empty()).then_some(Tab { streams, active, spotlight: self.spotlight, main: self.main, split: self.split })
    }

    pub(super) fn park_shown(&mut self, cx: &mut Context<Self>) -> Option<Tab> {
        if let Some((handle, _)) = self.pip.take() {
            handle.update(cx, |_, window, _| window.remove_window()).ok();
        }
        let tab = self.snapshot_shown(cx);
        for slot in &mut self.slots {
            slot.metadata = None;
            slot.stream = None;
            slot.channel = None;
            slot.links.clear();
            slot.player.update(cx, |p, cx| p.stop(cx));
        }
        self.slots.truncate(1);
        self.active = 0;
        self.spotlight = false;
        self.split = MultistreamLayout::default();
        self.main = false;
        tab
    }

    fn show_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        let n = tab.streams.len();
        while self.slots.len() < n {
            let slot = self.new_slot(window, cx);
            self.slots.push(slot);
        }
        self.active = tab.active.min(n.saturating_sub(1));
        self.spotlight = tab.spotlight;
        self.split = tab.split;
        self.main = tab.main;
        self.sync_players(cx);
        for (i, parked) in tab.streams.into_iter().enumerate() {
            let login = parked.info.channel_login.to_lowercase();
            let live = parked.info.kind == HistoryKind::Stream;
            let slot = &mut self.slots[i];
            slot.stream = parked.stream;
            slot.channel = parked.channel;
            slot.links = parked.links;
            let player = slot.player.clone();
            player.update(cx, |p, cx| p.open(parked.info, cx));
            if n > 1 {
                player.read(cx).player().set_muted(i != self.active);
            }
            self.load_metadata(player, login, live, cx);
        }
        if self.app_state.read(cx).settings.chat.follow_watch_tab {
            ChatDock::global(cx).update(cx, |d, _| d.jump_to_playing());
            self.update_chat(window, cx);
        }
        let fh = self.slots[self.active].player.read(cx).focus_handle(cx);
        window.focus(&fh, cx);
    }

    pub fn switch_tab(&mut self, pos: usize, window: &mut Window, cx: &mut Context<Self>) {
        if pos == self.tab || pos >= self.tab_count() {
            return;
        }
        self.adding = None;
        let shown = self.park_shown(cx).or_else(|| self.parked.take());
        let target = self.tabs.remove(self.hidden_index(pos));
        match shown {
            Some(shown) => {
                self.tabs.insert(if pos < self.tab { self.tab - 1 } else { self.tab }, shown);
                self.tab = pos;
            }
            None => self.tab = if pos > self.tab { pos - 1 } else { pos },
        }
        self.show_tab(target, window, cx);
        self.tabs_changed(cx);
        if !cx.reduce_motion()
            && !self.fullscreen
            && !self.theater
            && let Some((key, preview)) = self.shown_stream(cx)
        {
            frog::touch(key, preview);
        }
    }

    pub(super) fn find_watch_tab(&self, info: &WatchInfo, cx: &App) -> Option<(usize, usize, bool)> {
        let playing = self.slots[0].player.read(cx).info().is_some();
        let current_streams: Vec<WatchInfo> = if playing {
            self.slots.iter().filter_map(|s| s.player.read(cx).info().cloned()).collect()
        } else if let Some(parked) = &self.parked {
            parked.streams.iter().map(|p| p.info.clone()).collect()
        } else {
            Vec::new()
        };
        let mut all: Vec<(usize, Vec<&WatchInfo>)> = Vec::with_capacity(self.tab_count());
        for pos in 0..self.tab_count() {
            if pos == self.tab {
                if !current_streams.is_empty() {
                    all.push((pos, current_streams.iter().collect()));
                }
            } else {
                let h = self.hidden_index(pos);
                all.push((pos, self.tabs[h].streams.iter().map(|p| &p.info).collect()));
            }
        }
        find_matching_tab(self.tab, all, info)
    }

    pub(super) fn activate_existing_tab(
        &mut self,
        pos: usize,
        slot_ix: usize,
        info: &WatchInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.adding = None;
        self.add_search.clear();
        if pos == self.tab {
            let playing = self.slots[0].player.read(cx).info().is_some();
            if playing {
                let slot_ix = slot_ix.min(self.slots.len().saturating_sub(1));
                if self.pip.is_some() {
                    if slot_ix == self.active {
                        self.exit_pip(cx);
                    } else if let Some((handle, _)) = self.pip.take() {
                        handle.update(cx, |_, window, _| window.remove_window()).ok();
                        self.sync_players(cx);
                    }
                }
                let player_view = self.slots[slot_ix].player.clone();
                player_view.update(cx, |p, cx| p.update_info(|cur| merge_watch_info(cur, info), cx));
                if info.kind == HistoryKind::Vod {
                    let player = player_view.read(cx).player();
                    if (player.status().position - info.start).abs() > 2.0 {
                        player.seek(info.start);
                    }
                }
                self.focus_stream(slot_ix, window, cx);
                ChatDock::global(cx).update(cx, |d, _| d.jump_to_playing());
                self.update_chat(window, cx);
                let fh = self.slots[self.active].player.read(cx).focus_handle(cx);
                window.focus(&fh, cx);
                cx.notify();
                return;
            }
            if let Some(mut tab) = self.parked.take() {
                let slot_ix = slot_ix.min(tab.streams.len().saturating_sub(1));
                tab.active = slot_ix;
                if let Some(stream) = tab.streams.get_mut(slot_ix) {
                    merge_watch_info(&mut stream.info, info);
                }
                self.show_tab(tab, window, cx);
                ChatDock::global(cx).update(cx, |d, _| d.jump_to_playing());
                self.update_chat(window, cx);
                self.tabs_changed(cx);
                return;
            }
        }
        if pos >= self.tab_count() {
            return;
        }
        let shown = self.park_shown(cx).or_else(|| self.parked.take());
        let mut target = self.tabs.remove(self.hidden_index(pos));
        let slot_ix = slot_ix.min(target.streams.len().saturating_sub(1));
        target.active = slot_ix;
        if let Some(stream) = target.streams.get_mut(slot_ix) {
            merge_watch_info(&mut stream.info, info);
        }
        match shown {
            Some(shown) => {
                self.tabs.insert(if pos < self.tab { self.tab - 1 } else { self.tab }, shown);
                self.tab = pos;
            }
            None => self.tab = if pos > self.tab { pos - 1 } else { pos },
        }
        self.show_tab(target, window, cx);
        ChatDock::global(cx).update(cx, |d, _| d.jump_to_playing());
        self.update_chat(window, cx);
        self.tabs_changed(cx);
    }

    fn cycle_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.tab_count();
        if n > 1 {
            self.switch_tab(if forward { (self.tab + 1) % n } else { (self.tab + n - 1) % n }, window, cx);
        }
    }

    fn remember_closed(&mut self, tab: Tab) {
        self.closed.push(tab);
        if self.closed.len() > CLOSED_KEPT {
            self.closed.remove(0);
        }
    }

    pub fn close_tab(&mut self, pos: usize, window: &mut Window, cx: &mut Context<Self>) {
        if pos >= self.tab_count() {
            return;
        }
        if pos != self.tab {
            let tab = self.remove_hidden(pos);
            self.remember_closed(tab);
        } else if self.tabs.is_empty() {
            self.close_all(cx);
            return;
        } else {
            self.adding = None;
            if let Some(tab) = self.park_shown(cx) {
                self.remember_closed(tab);
            }
            if self.tab == self.tabs.len() {
                self.tab -= 1;
            }
            let next = self.tabs.remove(self.tab);
            self.show_tab(next, window, cx);
        }
        self.tabs_changed(cx);
    }

    fn close_all(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.park_shown(cx).or_else(|| self.parked.take()) {
            self.remember_closed(tab);
        }
        self.parked = None;
        self.tabs.clear();
        self.tab = 0;
        ChatDock::global(cx).update(cx, |d, cx| d.player_stopped(cx));
        self.tabs_changed(cx);
        cx.emit(WatchEvent::Closed);
    }

    fn close_other_tabs(&mut self, pos: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.switch_tab(pos, window, cx);
        for tab in std::mem::take(&mut self.tabs) {
            self.remember_closed(tab);
        }
        self.tab = 0;
        self.tabs_changed(cx);
    }

    fn close_tabs_right(&mut self, pos: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab > pos {
            self.switch_tab(pos, window, cx);
        }
        let right: Vec<Tab> = self.tabs.drain(pos.min(self.tabs.len())..).collect();
        for tab in right {
            self.remember_closed(tab);
        }
        self.tabs_changed(cx);
    }

    fn reopen_closed_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut tab) = self.closed.pop() else { return };
        tab.main &= !self.has_main();
        self.insert_tab(self.tab + 1, tab);
        self.switch_tab(self.tab + 1, window, cx);
    }

    fn duplicate_tab(&mut self, pos: usize, cx: &mut Context<Self>) {
        let copy = if pos == self.tab { self.snapshot_shown(cx) } else { Some(self.tabs[self.hidden_index(pos)].clone()) };
        if let Some(mut copy) = copy {
            copy.main = false;
            self.insert_tab(pos + 1, copy);
            self.tabs_changed(cx);
        }
    }

    fn has_main(&self) -> bool {
        self.main || self.parked.as_ref().is_some_and(|t| t.main) || self.tabs.iter().any(|t| t.main)
    }

    fn is_main(&self, pos: usize) -> bool {
        if pos == self.tab { self.main || self.parked.as_ref().is_some_and(|t| t.main) } else { self.tabs.get(self.hidden_index(pos)).is_some_and(|t| t.main) }
    }

    fn set_main_tab(&mut self, pos: usize, cx: &mut Context<Self>) {
        if pos >= self.tab_count() {
            return;
        }
        self.main = pos == self.tab;
        for t in self.tabs.iter_mut().chain(self.parked.as_mut()) {
            t.main = false;
        }
        if pos != self.tab {
            let h = self.hidden_index(pos);
            self.tabs[h].main = true;
        }
        self.tabs_changed(cx);
    }

    pub(super) fn show_main_tab(&mut self, cx: &mut Context<Self>) {
        let playing = self.slots[0].player.read(cx).info().is_some();
        let shown_main = if playing { Some(self.main) } else { self.parked.as_ref().map(|t| t.main) };
        match shown_main {
            Some(true) => return,
            Some(false) => {
                let own = if playing { self.park_shown(cx) } else { self.parked.take() };
                if let Some(own) = own {
                    self.tabs.insert(self.tab.min(self.tabs.len()), own);
                }
                self.tab = 0;
            }
            None => {}
        }
        if let Some(m) = self.tabs.iter().position(|t| t.main) {
            let main = self.tabs.remove(m);
            self.split = main.split;
            self.tab = m;
        }
    }

    fn split_tab(&mut self, pos: usize, window: &mut Window, cx: &mut Context<Self>) {
        if pos == self.tab {
            if self.slots.len() < 2 {
                return;
            }
            let keep = self.active;
            let others: Vec<Parked> = self.slots.iter().enumerate().filter(|(i, _)| *i != keep).filter_map(|(_, s)| Self::snapshot(s, cx)).collect();
            let kept = self.slots.remove(keep);
            for slot in self.slots.drain(..) {
                slot.player.update(cx, |p, cx| p.stop(cx));
            }
            self.slots.push(kept);
            self.active = 0;
            self.sync_players(cx);
            self.update_chat(window, cx);
            for (k, p) in others.into_iter().enumerate() {
                self.insert_tab(self.tab + 1 + k, Tab::one(p));
            }
        } else {
            let tab = self.remove_hidden(pos);
            for (k, p) in tab.streams.into_iter().enumerate() {
                self.insert_tab(pos + k, Tab::one(p));
            }
        }
        self.tabs_changed(cx);
    }

    fn move_stream_to_tab(&mut self, pos: usize, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if pos == self.tab {
            if self.slots.len() < 2 || ix >= self.slots.len() {
                return;
            }
            let Some(p) = Self::snapshot(&self.slots[ix], cx) else { return };
            self.remove_stream(ix, window, cx);
            self.insert_tab(self.tab + 1, Tab::one(p));
        } else {
            let h = self.hidden_index(pos);
            let tab = &mut self.tabs[h];
            if tab.streams.len() < 2 || ix >= tab.streams.len() {
                return;
            }
            let p = tab.streams.remove(ix);
            if tab.active > ix || tab.active >= tab.streams.len() {
                tab.active = tab.active.saturating_sub(1);
            }
            self.insert_tab(pos + 1, Tab::one(p));
        }
        self.tabs_changed(cx);
    }

    fn merge_tabs(&mut self, from: usize, into: usize, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.tab_count();
        if from == into || from >= n || into >= n || self.streams_in(from, cx) + self.streams_in(into, cx) > MAX_STREAMS {
            return;
        }
        if from == self.tab {
            self.switch_tab(into, window, cx);
        }
        let into_shown = into == self.tab;
        let moved = self.remove_hidden(from);
        if into_shown {
            if moved.main {
                self.main = true;
            }
            for p in moved.streams {
                self.add_parked(p, window, cx);
            }
        } else {
            let h = self.hidden_index(if from < into { into - 1 } else { into });
            if moved.main {
                self.tabs[h].main = true;
            }
            for p in moved.streams {
                if !self.tabs[h].streams.iter().any(|q| q.same(&p)) {
                    self.tabs[h].streams.push(p);
                }
            }
        }
        self.tabs_changed(cx);
    }

    fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let mut all: Vec<Option<Tab>> = std::mem::take(&mut self.tabs).into_iter().map(Some).collect();
        all.insert(self.tab, None);
        let tab = all.remove(from);
        all.insert(to.min(all.len()), tab);
        self.tab = all.iter().position(Option::is_none).unwrap_or(0);
        self.tabs = all.into_iter().flatten().collect();
        self.tabs_changed(cx);
    }

    fn drop_tab(&mut self, from: usize, onto: usize, at: Drop, window: &mut Window, cx: &mut Context<Self>) {
        if from == onto {
            return;
        }
        match at {
            Drop::Before => self.move_tab(from, if from < onto { onto - 1 } else { onto }, cx),
            Drop::After => self.move_tab(from, if from < onto { onto } else { onto + 1 }, cx),
            Drop::Merge => self.merge_tabs(from, onto, window, cx),
        }
    }

    pub(super) fn add_parked(&mut self, p: Parked, window: &mut Window, cx: &mut Context<Self>) {
        if self.slots.len() >= MAX_STREAMS || self.slots.iter().any(|s| Self::snapshot(s, cx).is_some_and(|q| q.same(&p))) {
            return;
        }
        let empty = self.slots.len() == 1 && self.slots[0].player.read(cx).info().is_none();
        if !empty {
            let slot = self.new_slot(window, cx);
            self.slots.push(slot);
        }
        let slot = self.slots.last_mut().unwrap();
        slot.stream = p.stream;
        slot.channel = p.channel;
        slot.links = p.links;
        let player = slot.player.clone();
        let (login, live) = (p.info.channel_login.to_lowercase(), p.info.kind == HistoryKind::Stream);
        player.update(cx, |pv, cx| {
            if !empty {
                pv.persist_settings = false;
            }
            pv.open(p.info, cx);
        });
        if !empty {
            player.read(cx).player().set_muted(true);
        }
        self.load_metadata(player, login, live, cx);
        self.sync_players(cx);
        self.update_chat(window, cx);
    }

    pub fn open_in_new_tab(&mut self, info: WatchInfo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((pos, slot_ix, true)) = self.find_watch_tab(&info, cx) {
            self.activate_existing_tab(pos, slot_ix, &info, window, cx);
            return;
        }
        if let Some(shown) = self.park_shown(cx).or_else(|| self.parked.take()) {
            self.tabs.insert(self.tab.min(self.tabs.len()), shown);
            self.tab += 1;
        }
        let main = !self.has_main() && self.tabs.is_empty();
        self.open_here(info, main, window, cx);
    }

    pub fn resume(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pip.is_some() {
            self.exit_pip(cx);
            return;
        }
        if self.slots[0].player.read(cx).info().is_some() {
            return;
        }
        let tab = match self.parked.take() {
            Some(tab) => tab,
            None if !self.tabs.is_empty() => {
                self.tab = self.tab.min(self.tabs.len() - 1);
                self.tabs.remove(self.tab)
            }
            None => return,
        };
        ChatDock::global(cx).update(cx, |d, _| d.jump_to_playing());
        self.show_tab(tab, window, cx);
        self.update_chat(window, cx);
        self.tabs_changed(cx);
    }

    pub(super) fn tabs_changed(&mut self, cx: &mut Context<Self>) {
        self.save_tabs(cx);
        cx.emit(WatchEvent::TabsChanged);
        cx.notify();
    }

    pub(super) fn save_tabs(&mut self, cx: &mut Context<Self>) {
        let shown = self.snapshot_shown(cx).or_else(|| self.parked.clone());
        let mut tabs = Vec::new();
        let mut shown_at = 0;
        for pos in 0..self.tab_count() {
            let tab = if pos == self.tab {
                let Some(tab) = shown.as_ref() else { continue };
                shown_at = tabs.len();
                tab
            } else {
                &self.tabs[self.hidden_index(pos)]
            };
            tabs.push(SavedWatchTab { streams: tab.streams.iter().map(Parked::saved).collect(), active: tab.active, spotlight: tab.spotlight, main: tab.main, split: tab.split });
        }
        let saved = WatchTabs { tabs, shown: shown_at };
        if self.app_state.read(cx).settings.watch_tabs != saved {
            self.app_state.update(cx, |s, cx| s.update_settings(cx, |st| st.watch_tabs = saved));
        }
    }

    pub(super) fn restore_tabs(&mut self, cx: &App) {
        let saved = self.app_state.read(cx).settings.watch_tabs.clone();
        let mut tabs: Vec<Tab> = saved
            .tabs
            .iter()
            .filter(|t| !t.streams.is_empty())
            .map(|t| Tab {
                streams: t.streams.iter().map(Parked::from_saved).collect(),
                active: t.active.min(t.streams.len() - 1),
                spotlight: t.spotlight,
                main: t.main,
                split: t.split,
            })
            .collect();
        if tabs.is_empty() {
            return;
        }
        let shown = saved.shown.min(tabs.len() - 1);
        self.parked = Some(tabs.remove(shown));
        self.tab = shown;
        self.tabs = tabs;
    }

    pub(super) fn refresh_hidden_tabs(cx: &mut Context<Self>) -> gpui::Task<()> {
        cx.spawn(async move |this: WeakEntity<WatchPage>, cx: &mut AsyncApp| loop {
            let Ok(logins) = this.update(cx, |this, _| this.hidden_live_logins()) else { return };
            for login in logins {
                let l = login.clone();
                let Ok((_, stream)) = runtime::spawn(async move { twitch::gql::stream_info(&runtime::http(), &l).await }).await else { continue };
                if this
                    .update(cx, |this, cx| {
                        for p in this.tabs.iter_mut().chain(this.parked.as_mut()).flat_map(|t| t.streams.iter_mut()) {
                            if p.info.kind == HistoryKind::Stream && p.info.channel_login.eq_ignore_ascii_case(&login) {
                                if let Some(s) = &stream {
                                    p.info.title = s.title.clone();
                                    p.info.game = s.game.clone();
                                }
                                p.stream = stream.clone();
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            cx.background_executor().timer(HIDDEN_REFRESH).await;
        })
    }

    fn hidden_live_logins(&self) -> Vec<String> {
        let mut logins: Vec<String> = self
            .tabs
            .iter()
            .chain(self.parked.as_ref())
            .flat_map(|t| t.streams.iter())
            .filter(|p| p.info.kind == HistoryKind::Stream)
            .map(|p| p.info.channel_login.to_lowercase())
            .collect();
        logins.sort();
        logins.dedup();
        logins
    }

    fn tab_label(names: &[String]) -> String {
        let first = widgets::shorten_name(names.first().map(String::as_str).unwrap_or(""));
        match names.len() {
            0 | 1 => first.into_owned(),
            n => format!("{first} +{}", n - 1),
        }
    }

    fn tab_look(&self, pos: usize, cx: &App) -> TabLook {
        let mut streams: Vec<(WatchInfo, Option<twitch::gql::StreamCard>)> = if pos == self.tab {
            let mut v: Vec<_> = self.slots.iter().filter_map(|s| s.player.read(cx).info().map(|i| (i.clone(), s.stream.clone()))).collect();
            if self.active < v.len() {
                let a = v.remove(self.active);
                v.insert(0, a);
            }
            v
        } else {
            Vec::new()
        };
        let resting = if pos == self.tab { self.parked.as_ref().filter(|_| streams.is_empty()) } else { Some(&self.tabs[self.hidden_index(pos)]) };
        if let Some(t) = resting {
            let mut v: Vec<_> = t.streams.iter().map(|p| (p.info.clone(), p.stream.clone())).collect();
            if t.active < v.len() {
                let a = v.remove(t.active);
                v.insert(0, a);
            }
            streams = v;
        }
        let key = streams.iter().map(|(i, _)| frog::key_of(i)).collect::<Vec<_>>().join("+");
        let names: Vec<String> = streams.iter().map(|(i, _)| if i.channel_name.is_empty() { i.channel_login.clone() } else { i.channel_name.clone() }).collect();
        let lives: Vec<bool> = streams.iter().filter(|(i, _)| i.kind == HistoryKind::Stream).map(|(_, s)| s.is_some()).collect();
        let live = (!lives.is_empty()).then(|| lives.iter().any(|l| *l));
        let others = (names.len() > 1).then(|| format!(" · with {}", names[1..].join(", "))).unwrap_or_default();
        let tip = match streams.first_mut() {
            Some((_, Some(s))) => (s.thumbnail.clone(), s.title.clone(), format!("{} · {} · {} watching{others}", names[0], s.game, widgets::format_count(s.viewers))),
            Some((i, None)) if i.kind == HistoryKind::Stream => (String::new(), names[0].clone(), format!("offline{others}")),
            Some((i, None)) => (
                i.thumbnail.clone(),
                i.title.clone(),
                format!("{} · {}{others}", names[0], if i.kind == HistoryKind::Vod { "past broadcast" } else { "clip" }),
            ),
            None => (String::new(), "Empty tab".into(), String::new()),
        };
        TabLook { key, names, live, tip }
    }

    pub(super) fn render_tab_strip(
        &self,
        popover: Option<AnyElement>,
        grid_popover: Option<AnyElement>,
        floating: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = self.tab_count();
        let dragging = cx.has_active_drag();
        let handles: Vec<gpui::FocusHandle> = (0..count)
            .map(|pos| {
                window
                    .use_keyed_state(("watch-tab-focus", pos), cx, |_, cx| cx.focus_handle())
                    .read(cx)
                    .clone()
                    .tab_stop(true)
            })
            .collect();
        let looks: Vec<TabLook> = (0..count).map(|pos| self.tab_look(pos, cx)).collect();
        if self.strip_shown.replace(Some((self.tab, count))) != Some((self.tab, count)) {
            self.strip_scroll.scroll_to_item(self.tab);
        }
        let moving = if floating { None } else { frog::strip(looks.iter().map(|l| l.key.clone()).collect(), self.tab) };
        let tabs: Vec<AnyElement> = looks
            .into_iter()
            .enumerate()
            .map(|(pos, look)| {
                let shown = pos == self.tab;
                let label = Self::tab_label(&look.names).to_lowercase();
                let (thumb, title, mut sub) = look.tip;
                let main = count > 1 && self.is_main(pos);
                if main {
                    sub = if sub.is_empty() { "streams you click play here".into() } else { format!("{sub} · streams you click play here") };
                }
                let zone = |at: Drop, cx: &mut Context<Self>| {
                    let (left, width) = match at {
                        Drop::Before => (0., 0.3),
                        Drop::Merge => (0.3, 0.4),
                        Drop::After => (0.7, 0.3),
                    };
                    div()
                        .id(("tab-drop", pos * 3 + at as usize))
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(gpui::relative(left))
                        .w(gpui::relative(width))
                        .drag_over::<DraggedTab>(move |s, _, _, _| match at {
                            Drop::Before => s.border_l_2().border_color(theme::accent()),
                            Drop::After => s.border_r_2().border_color(theme::accent()),
                            Drop::Merge => s.bg(theme::accent_soft()),
                        })
                        .on_drop(cx.listener(move |this, d: &DraggedTab, window, cx| this.drop_tab(d.pos, pos, at, window, cx)))
                };
                let handle = handles[pos].clone();
                let (click_handle, key_handle) = (handle.clone(), handle);
                let entity = cx.entity();
                let motion = moving.as_ref().map(|(strip, tabs)| (*strip, tabs[pos]));
                let dx = motion.map_or(0., |(_, t)| t.dx);
                let label_opacity = motion.filter(|_| shown).map_or(1., |(s, _)| s.label);
                let pill = motion.map(|(s, t)| {
                    let q = if shown { s.squash } else { 0. };
                    div()
                        .absolute()
                        .top(px(30. * q - 2.))
                        .bottom(px(-(-q).max(0.) * 4. - 2.))
                        .left(px(-2.))
                        .right(px(-2.))
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(gpui::relative(-q * 0.25))
                                .w(gpui::relative(t.width * (1. + q * 0.5)))
                                .rounded_full()
                                .when(shown, |d| d.bg(theme::accent_soft())),
                        )
                });
                div()
                    .id(("watch-tab", pos))
                    .track_focus(&handles[pos])
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .h(px(30.))
                    .px_2p5()
                    .rounded_full()
                    .border(px(2.))
                    .border_color(gpui::transparent_black())
                    .bg(if shown && motion.is_none() { theme::accent_soft() } else { gpui::transparent_black() })
                    .when_some(motion, |d, (_, t)| d.left(px(dx)).opacity(t.opacity))
                    .children(pill)
                    .when(!floating, |d| {
                        d.child(gpui::canvas(move |b, _, _| frog::set_tab(pos, b, dx), |_, _, _, _| {}).absolute().top(px(-2.)).left(px(-2.)).right(px(-2.)).bottom(px(-2.)))
                    })
                    .text_color(if shown { theme::text() } else { theme::text_muted() })
                    .cursor_pointer()
                    .when(!shown, |d| d.hover(|s| s.bg(theme::hover()).text_color(theme::text())))
                    .focus_visible(|s| s.border_color(theme::accent()))
                    .when_some(look.live, |d, on| {
                        d.child(div().flex_none().size(px(6.)).rounded_full().opacity(label_opacity).bg(if on { theme::live() } else { theme::text_dim().opacity(0.5) }))
                    })
                    .when(main, |d| d.child(widgets::icon("play").size_3().opacity(label_opacity).text_color(if shown { theme::accent_ink() } else { theme::text_muted() })))
                    .when(look.names.len() > 1, |d| d.child(widgets::icon("grid").size_3().opacity(label_opacity).text_color(if shown { theme::accent_ink() } else { theme::text_muted() })))
                    .child(
                        widgets::mono(11.)
                            .max_w(px(160.))
                            .opacity(label_opacity)
                            .when(shown, |d| d.font_weight(gpui::FontWeight::BOLD))
                            .child(widgets::fit_quiet(label.clone())),
                    )
                    .child(
                        div()
                            .id(("close-watch-tab", pos))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(16.))
                            .opacity(label_opacity)
                            .rounded_full()
                            .text_color(if shown { theme::text_muted() } else { theme::text_dim() })
                            .hover(|s| s.text_color(theme::text()).bg(theme::hover()))
                            .child(widgets::icon("x").size_3())
                            .tooltip(|_, cx| Tooltip::view(format!("Close tab ({}, or middle-click)", keys("⌘W", "Ctrl+W")), cx))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(pos, window, cx);
                            })),
                    )
                    .tooltip(move |_, cx| {
                        if thumb.is_empty() {
                            Tooltip::with_subtitle(title.clone(), sub.clone(), cx)
                        } else {
                            ImageTooltip::view(thumb.clone(), title.clone(), sub.clone(), px(140.), cx)
                        }
                    })
                    .when(dragging, |d| d.child(zone(Drop::Before, cx)).child(zone(Drop::Merge, cx)).child(zone(Drop::After, cx)))
                    .on_drag(DraggedTab { pos, label }, |d, _, _, cx| cx.new(|_| d.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&click_handle, cx);
                        this.switch_tab(pos, window, cx);
                    }))
                    .on_key_down(move |ev, window, cx| {
                        if ev.keystroke.key == "enter" || ev.keystroke.key == "space" {
                            cx.stop_propagation();
                            window.focus(&key_handle, cx);
                            entity.update(cx, |this, cx| this.switch_tab(pos, window, cx));
                        }
                    })
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, window, cx| this.close_tab(pos, window, cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        this.tab_menu = Some((pos, e.position));
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        div()
            .id("watch-tab-bar")
            .flex()
            .when(!floating, |d| d.flex_none())
            .when(floating, |d| d.max_w_full().rounded_full().bg(theme::surface_2()).shadow(theme::popover_shadow()))
            .items_center()
            .gap_1()
            .p_1()
            .px_2()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.strip_hovered = *hovered;
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(floating, |d| d.occlude())
            .child(
                div()
                    .id("watch-tabs-scroll")
                    .flex()
                    .map(|d| if floating { d.flex_initial() } else { d.flex_1() })
                    .min_w_0()
                    .gap_1()
                    .overflow_x_scroll()
                    .track_scroll(&self.strip_scroll)
                    .children(tabs),
            )
            .when(floating, |d| {
                let can_add = self.slots.len() < MAX_STREAMS;
                let can_split = self.slots.len() > 1 && !self.spotlight;
                let (split_icon, split_tip) = match self.split.flipped() {
                    MultistreamLayout::Stacked => ("rows", "Stack the streams: one above the other"),
                    MultistreamLayout::SideBySide => ("columns", "Put the streams side by side"),
                };
                d.child(
                    div()
                        .relative()
                        .child(
                            widgets::icon_button("add-stream-floating", "grid", cx.listener(|this, _, window, cx| this.toggle_add(AddTo::Grid, window, cx)))
                                .when(!can_add, |b| b.opacity(0.4))
                                .tooltip(move |_, cx| Tooltip::view(if can_add { "Add another stream to this tab" } else { "Up to 6 streams per tab" }, cx)),
                        )
                        .children(grid_popover),
                )
                .when(can_split, |d| {
                    d.child(
                        widgets::icon_button("split-tiles-floating", split_icon, cx.listener(|this, _, _, cx| this.toggle_split(cx)))
                            .tooltip(move |_, cx| Tooltip::view(split_tip, cx)),
                    )
                })
            })
            .child(
                div()
                    .relative()
                    .when_some(moving.as_ref(), |d, (s, _)| d.opacity(s.rest))
                    .child(
                        widgets::icon_button("new-watch-tab", "plus", cx.listener(|this, _, window, cx| this.toggle_add(AddTo::NewTab, window, cx)))
                            .tooltip(|_, cx| Tooltip::view("New tab (or middle-click a stream anywhere)", cx)),
                    )
                    .children(popover),
            )
            .children(self.render_tab_menu(floating, cx))
            .map(|d| match moving {
                Some((s, _)) => gpui::deferred(d.opacity(s.opacity)).into_any_element(),
                None => d.into_any_element(),
            })
    }

    /// The strip on its own, while the page it belonged to has already gone.
    pub fn left_strip(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.render_tab_strip(None, None, false, window, cx)
    }

    /// The stream in front: its key and preview picture.
    pub fn shown_stream(&self, cx: &App) -> Option<(String, String)> {
        let slot = &self.slots[self.active.min(self.slots.len() - 1)];
        let info = slot.player.read(cx).info()?;
        let preview = slot.stream.as_ref().map(|s| s.thumbnail.clone()).filter(|t| !t.is_empty());
        Some((frog::key_of(info), preview.unwrap_or_else(|| info.thumbnail.clone())))
    }

    pub fn current_frame(&self, cx: &App) -> Option<frog::Frame> {
        self.slots[self.active.min(self.slots.len() - 1)].player.read(cx).current_frame()
    }

    /// Set once the stream in front has something to show; true when that is an error or an offline message.
    pub fn arrival(&self, cx: &App) -> Option<bool> {
        let view = self.slots[self.active.min(self.slots.len() - 1)].player.read(cx);
        if view.current_frame().is_some() {
            return Some(false);
        }
        let status = view.player().status();
        match status.state {
            PlaybackState::Error | PlaybackState::Ended => Some(true),
            PlaybackState::Playing if status.quality.is_some_and(|q| q.to_lowercase().contains("audio")) => Some(false),
            _ => None,
        }
    }

    fn render_tab_menu(&self, in_floating_strip: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (pos, at) = self.tab_menu?;
        if pos >= self.tab_count() {
            return None;
        }
        let count = self.tab_count();
        let names = self.tab_look(pos, cx).names;
        let mut items: Vec<(&'static str, String, Option<&'static str>, TabAction)> = Vec::new();
        items.push(("x", "Close tab".into(), (pos == self.tab).then(|| keys("⌘W", "Ctrl+W")), Rc::new(move |w, window, cx| w.close_tab(pos, window, cx))));
        if count > 1 {
            items.push(("x", "Close other tabs".into(), None, Rc::new(move |w, window, cx| w.close_other_tabs(pos, window, cx))));
        }
        if pos + 1 < count {
            items.push(("x", "Close tabs to the right".into(), None, Rc::new(move |w, window, cx| w.close_tabs_right(pos, window, cx))));
        }
        items.push(("plus", "Duplicate tab".into(), None, Rc::new(move |w, _, cx| w.duplicate_tab(pos, cx))));
        if count > 1 && !self.is_main(pos) {
            items.push(("play", "Play clicked streams here".into(), None, Rc::new(move |w, _, cx| w.set_main_tab(pos, cx))));
        }
        if names.len() > 1 {
            items.push(("grid", "Split into tabs".into(), None, Rc::new(move |w, window, cx| w.split_tab(pos, window, cx))));
            let order: Vec<String> = if pos == self.tab {
                self.slots.iter().filter_map(|s| s.player.read(cx).info().map(|i| i.channel_name.clone())).collect()
            } else {
                self.tabs[self.hidden_index(pos)].streams.iter().map(|p| p.info.channel_name.clone()).collect()
            };
            for (ix, name) in order.into_iter().enumerate() {
                items.push(("external", format!("Move {} to a new tab", widgets::shorten_name(&name)), None, Rc::new(move |w, window, cx| w.move_stream_to_tab(pos, ix, window, cx))));
            }
        }
        if !self.closed.is_empty() {
            items.push(("refresh", "Reopen closed tab".into(), Some(keys("⌘⇧T", "Ctrl+Shift+T")), Rc::new(|w, window, cx| w.reopen_closed_tab(window, cx))));
        }
        let content = div()
            .min_w(px(220.))
            .flex()
            .flex_col()
            .children(items.into_iter().enumerate().map(|(i, (icon_name, label, hint, action))| {
                let id = gpui::ElementId::from(("watch-tab-menu-item", i));
                let hovered = crate::hover::is(&id);
                widgets::menu_item(
                    id,
                    icon_name,
                    label,
                    cx.listener(move |this, _, window, cx| {
                        this.tab_menu = None;
                        action(this, window, cx);
                        cx.notify();
                    }),
                )
                .when_some(hint, |d, h| {
                    let hint_color = if hovered {
                        if theme::is_light() { theme::text_muted() } else { theme::on_accent() }
                    } else {
                        theme::text_dim()
                    };
                    d.child(div().flex_1())
                        .child(widgets::mono(12.).text_color(hint_color).child(h))
                })
            }));
        Some(
            widgets::Popover::new("watch-tab-menu", content)
                .position(at)
                .priority(theme::z::MENU)
                .deferred(!in_floating_strip)
                .padding(px(theme::spacing::POPOVER_MENU_PAD))
                .on_dismiss(cx.listener(|this, _, _, cx| {
                    this.tab_menu = None;
                    cx.notify();
                }))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vod(id: &str, login: &str, start: f64) -> WatchInfo {
        WatchInfo { kind: HistoryKind::Vod, id: id.into(), start, ..WatchInfo::live(login) }
    }

    fn clip(slug: &str, login: &str) -> WatchInfo {
        WatchInfo { kind: HistoryKind::Clip, id: slug.into(), ..WatchInfo::live(login) }
    }

    #[test]
    fn matches_live_case_insensitively_and_separates_vods_and_clips() {
        let live_a = WatchInfo::live("StreamerA");
        let live_a_upper = WatchInfo { channel_login: "STREAMERA".into(), id: "other".into(), ..WatchInfo::live("streamera") };
        let vod_a = vod("12345", "streamera", 0.0);
        let clip_a = clip("CoolClip", "streamera");

        assert!(matches_watch(&live_a, &live_a_upper));
        assert!(!matches_watch(&live_a, &vod_a));
        assert!(!matches_watch(&live_a, &clip_a));
        assert!(matches_watch(&vod_a, &vod("12345", "streamera", 90.0)));
        assert!(!matches_watch(&vod_a, &vod("99999", "streamera", 0.0)));
        assert!(matches_watch(&clip_a, &clip("coolclip", "streamera")));
    }

    #[test]
    fn find_matching_tab_prefers_solo_tab_over_multistream_and_current_over_hidden() {
        let a = WatchInfo::live("alice");
        let b = WatchInfo::live("bob");
        let c = WatchInfo::live("carol");

        // Multistream at pos 0, solo tab at pos 1 -> picks solo tab 1.
        let found = find_matching_tab(0, vec![(0, vec![&a, &b]), (1, vec![&a])], &a);
        assert_eq!(found, Some((1, 0, true)));

        // Only multistream contains bob -> picks multistream tab 0, slot 1.
        let found = find_matching_tab(1, vec![(0, vec![&a, &b]), (1, vec![&c])], &b);
        assert_eq!(found, Some((0, 1, false)));

        // Duplicate solo tabs -> prefers currently active tab.
        let found = find_matching_tab(2, vec![(0, vec![&a]), (2, vec![&a])], &a);
        assert_eq!(found, Some((2, 0, true)));

        // Missing stream -> None.
        let found = find_matching_tab(0, vec![(0, vec![&a])], &c);
        assert_eq!(found, None);
    }

    #[test]
    fn merge_watch_info_updates_vod_timestamp_and_fills_missing_metadata() {
        let mut existing = WatchInfo::live("alice");
        let incoming = WatchInfo {
            title: "Playing games".into(),
            game: "Chess".into(),
            channel_name: "Alice".into(),
            channel_id: Some("42".into()),
            thumbnail: "https://example.com/thumb.jpg".into(),
            ..WatchInfo::live("alice")
        };
        merge_watch_info(&mut existing, &incoming);
        assert_eq!(existing.title, "Playing games");
        assert_eq!(existing.game, "Chess");
        assert_eq!(existing.channel_name, "Alice");
        assert_eq!(existing.channel_id.as_deref(), Some("42"));

        let mut existing_vod = vod("123", "alice", 10.0);
        let bookmark = vod("123", "alice", 420.0);
        merge_watch_info(&mut existing_vod, &bookmark);
        assert_eq!(existing_vod.start, 420.0);
    }
}
