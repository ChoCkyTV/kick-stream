//! Abas de live. O conteúdo da aba ativa fica direto no `App`; as outras
//! esperam aqui, ao vivo e sem som, para a troca ser imediata.
use super::{App, BG, DIM, HOVER, PANEL, Paint, Player, Sticker, TEXT, clipped};
use crate::app::chat_panel::Compose;
use crate::chat::Chat;
use crate::mpv::Mpv;
use crate::net::Msg;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Key, Modifiers, Rect, Sense,
    Ui, Vec2, pos2, vec2,
};
use std::collections::{HashMap, HashSet};
use std::mem::{replace, take};
use std::time::{Duration, Instant};

/// Cada aba é um vídeo inteiro sendo baixado e decodificado.
const MAX_TABS: usize = 6;
pub const BAR: f32 = 38.0;
const NOTE_TIME: Duration = Duration::from_secs(4);

/// Conteúdo de uma aba que não está na tela; na posição da ativa, fica vazio.
#[derive(Default)]
pub struct Tab {
    pub mpv: Option<Mpv>,
    pub player: Option<Player>,
    chat: Option<Chat>,
    compose: Compose,
    emotes: HashSet<String>,
    stickers: HashMap<String, Sticker>,
}

impl App {
    /// Coloca o conteúdo da aba `i` no `App`, sem mexer em som nem imagem.
    pub(super) fn exchange(&mut self, i: usize) {
        if i == self.active {
            return;
        }
        let Some(mut new) = self.tabs.get_mut(i).map(take) else { return };
        let Some(mpv) = new.mpv.take() else { return };
        self.tabs[self.active] = Tab {
            mpv: Some(replace(&mut self.mpv, mpv)),
            player: replace(&mut self.player, new.player),
            chat: replace(&mut self.chat, new.chat),
            compose: replace(&mut self.compose, new.compose),
            emotes: replace(&mut self.emotes, new.emotes),
            stickers: replace(&mut self.stickers, new.stickers),
        };
        self.active = i;
    }

    /// Executa algo como se a aba `i` fosse a ativa.
    pub(super) fn in_tab(&mut self, i: usize, f: impl FnOnce(&mut Self)) {
        let current = self.active;
        self.exchange(i);
        f(self);
        self.exchange(current);
    }

    fn switch(&mut self, i: usize) {
        if i == self.active || i >= self.tabs.len() {
            return;
        }
        self.stop_corner();
        self.mpv.set("mute", "yes");
        self.mpv.set_visible(false);
        self.exchange(i);
        self.mpv.set_visible(true);
        self.mpv.set("volume", &format!("{:.0}", self.cfg.volume));
        self.mpv.set("mute", if self.muted { "yes" } else { "no" });
        self.typing = false;
        self.last_activity = Instant::now();
        // O chat pode ter sido ligado ou desligado enquanto a aba esperava.
        self.sync_chat();
    }

    /// Os chats de todas as abas.
    pub(super) fn chats(&mut self) -> impl Iterator<Item = &mut Chat> {
        self.tabs.iter_mut().filter_map(|t| t.chat.as_mut()).chain(self.chat.as_mut())
    }

    pub(super) fn tab_player(&self, i: usize) -> Option<&Player> {
        if i == self.active { self.player.as_ref() } else { self.tabs[i].player.as_ref() }
    }

    fn tab_with(&self, slug: &str) -> Option<usize> {
        (0..self.tabs.len()).find(|i| self.tab_player(*i).is_some_and(|p| p.slug == slug))
    }

    /// A aba a que uma resposta da rede pertence.
    pub(super) fn owner(&self, msg: &Msg) -> usize {
        let parked = |f: &dyn Fn(&Tab) -> bool| {
            self.tabs.iter().enumerate().position(|(i, t)| i != self.active && f(t))
        };
        let found = match msg {
            Msg::Play { generation, .. } | Msg::Dvr { generation, .. } => {
                parked(&|t| t.player.as_ref().is_some_and(|p| p.generation == *generation))
            }
            Msg::Chat { slug, .. } | Msg::Emotes { slug, .. } | Msg::Sent { slug, .. }
            | Msg::Voice { slug, .. } => {
                parked(&|t| t.chat.as_ref().is_some_and(|c| c.slug == *slug))
            }
            Msg::Sticker { key, .. } => {
                let mine = self.emotes.contains(key) && !self.stickers.contains_key(key);
                parked(&|t| !mine && t.emotes.contains(key) && !t.stickers.contains_key(key))
            }
            _ => None,
        };
        found.unwrap_or(self.active)
    }

    /// Clique comum: usa a aba atual, ou vai para a que já tem o canal.
    pub(super) fn open(&mut self, slug: &str) {
        match self.tab_with(slug) {
            Some(i) if i != self.active => self.switch(i),
            _ => self.play(slug),
        }
    }

    /// Botão do meio: abre ao lado sem sair da live atual.
    pub(super) fn open_tab(&mut self, slug: &str, ctx: &egui::Context) {
        if let Some(i) = self.tab_with(slug) {
            self.switch(i);
            return;
        }
        if self.tabs.len() >= MAX_TABS {
            self.tab_note = Some((format!("Máximo de {MAX_TABS} abas"), Instant::now()));
            return;
        }
        match Mpv::new(ctx, self.get_proc.clone(), self.cfg.volume) {
            Ok(mpv) => {
                mpv.set("mute", "yes");
                mpv.set_visible(false);
                self.tabs.push(Tab { mpv: Some(mpv), ..Default::default() });
                self.in_tab(self.tabs.len() - 1, |app| app.play(slug));
            }
            Err(e) => self.tab_note = Some((e, Instant::now())),
        }
    }

    pub(super) fn close_tab(&mut self, i: usize) {
        if self.tabs.len() < 2 || i >= self.tabs.len() {
            return;
        }
        if i == self.active {
            self.switch(if i + 1 < self.tabs.len() { i + 1 } else { i - 1 });
        }
        let tab = self.tabs.remove(i);
        if i < self.active {
            self.active -= 1;
        }
        if let Some(mpv) = tab.mpv {
            mpv.stop();
            self.closing.push(mpv);
        }
        if self.player.is_none() {
            self.refresh();
        }
    }

    /// Sair da live atual: volta à aba de início, se houver uma.
    pub(super) fn leave(&mut self, ctx: &egui::Context) {
        let home = (0..self.tabs.len())
            .find(|i| *i != self.active && self.tab_player(*i).is_none());
        match home {
            Some(home) => {
                let old = self.active;
                self.switch(home);
                self.close_tab(old);
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
            None => self.close_player(ctx),
        }
    }

    pub(super) fn tab_keys(&mut self, ctx: &egui::Context) {
        let n = self.tabs.len();
        if n < 2 {
            return;
        }
        let hit = |m, k| ctx.input_mut(|i| i.consume_key(m, k));
        // Com Shift primeiro: o atalho sem Shift também casaria com ele.
        if hit(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab) {
            self.switch((self.active + n - 1) % n);
        } else if hit(Modifiers::CTRL, Key::Tab) {
            self.switch((self.active + 1) % n);
        } else if hit(Modifiers::CTRL, Key::W) {
            self.close_tab(self.active);
        }
    }

    pub(super) fn tab_bar_visible(&self) -> bool {
        self.tabs.len() > 1 || self.tab_note.as_ref().is_some_and(|(_, at)| at.elapsed() < NOTE_TIME)
    }

    pub(super) fn tab_bar(&mut self, ui: &mut Ui) {
        if !self.tab_bar_visible() {
            return;
        }
        let note = self.tab_note.as_ref().filter(|(_, at)| at.elapsed() < NOTE_TIME);
        let note = note.map(|(text, _)| text.clone());
        let (mut go, mut close) = (None, None);
        egui::Panel::top("abas")
            .exact_size(BAR)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(BG))
            .show(ui, |ui| {
                let area = ui.max_rect();
                let mut room = area.width() - 8.0;
                if let Some(text) = note {
                    let at = area.right_center() - vec2(10.0, 0.0);
                    let font = FontId::proportional(12.0);
                    let r = ui.painter().text(at, Align2::RIGHT_CENTER, text, font, DIM);
                    room -= r.width() + 20.0;
                    ui.ctx().request_repaint_after(Duration::from_secs(1));
                }
                let n = self.tabs.len();
                let width = (room / n as f32).clamp(60.0, 210.0);
                for i in 0..n {
                    let at = area.min + vec2(4.0 + width * i as f32, 5.0);
                    let rect = Rect::from_min_size(at, vec2(width - 4.0, 33.0));
                    let slug = self.tab_player(i).map(|p| p.slug.clone());
                    let key = slug.as_deref().unwrap_or("início");
                    let r = ui.interact(rect, ui.scope_id().with(("aba", key)), Sense::click());
                    let x = Rect::from_center_size(
                        pos2(rect.right() - 16.0, rect.center().y), Vec2::splat(22.0),
                    );
                    let rx = ui.interact(x, ui.scope_id().with(("fechar", key)), Sense::click());
                    let active = i == self.active;
                    let hovered = r.hovered() || rx.hovered();
                    let fill = if active { HOVER } else if hovered { PANEL } else { BG };
                    let corners = CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 };
                    ui.painter().rect_filled(rect, corners, fill);
                    if active {
                        let line = rect.with_min_y(rect.bottom() - 2.0);
                        ui.painter().rect_filled(line, 0.0, Paint::of(slug.as_deref().unwrap_or_default()).line);
                    }
                    let mut left = rect.left() + 10.0;
                    let photo = slug.as_ref().and_then(|s| self.images.get(&format!("a:{s}")));
                    if let Some(t) = photo {
                        let c = pos2(left + 9.0, rect.center().y);
                        let photo = Rect::from_center_size(c, Vec2::splat(20.0));
                        egui::Image::from_texture(t).corner_radius(10).paint_at(ui, photo);
                        left += 26.0;
                    }
                    let name = slug.as_deref().map_or("Início".into(), |s| self.name(s));
                    let color = if active { TEXT } else { DIM };
                    clipped(ui, pos2(left, rect.top() + 7.0), &name, 13.0, color, x.left() - left - 2.0);
                    if rx.hovered() {
                        ui.painter().circle_filled(x.center(), 9.0, Color32::from_white_alpha(28));
                    }
                    let color = if rx.hovered() { TEXT } else { DIM };
                    let font = FontId::proportional(11.0);
                    ui.painter().text(x.center(), Align2::CENTER_CENTER, "✕", font, color);
                    if rx.on_hover_text("Fechar aba (Ctrl+W)").clicked() || r.middle_clicked() {
                        close = Some(i);
                    } else if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        go = Some(i);
                    }
                }
            });
        if let Some(i) = close {
            self.close_tab(i);
        } else if let Some(i) = go {
            self.switch(i);
        }
    }

    /// Libera os vídeos das abas fechadas, já dentro do desenho do OpenGL.
    pub(super) fn release_closed(&mut self, ui: &Ui) {
        self.closing.retain(|mpv| !mpv.closed());
        for mpv in &self.closing {
            ui.painter().add(mpv.release(ui.max_rect()));
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
    }
}
