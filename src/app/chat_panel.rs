//! Painel do chat, com as medidas do chat do site da Kick: Inter 14/21,7 px,
//! nome em negrito, selos de 19 px e emotes de 30 px.
use super::{App, DIM, GREEN, Paint};
use crate::twitch;
use crate::chat::{Badge, Chat, EmoteInfo, Line, Part, Room};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Frame, Key, Margin, Pos2, Rect, RichText, ScrollArea,
    Sense, Shape, Stroke, TextureHandle, Ui, Vec2, pos2, text::LayoutJob, vec2,
};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub const BG: Color32 = Color32::from_rgb(9, 11, 15);
const EDGE: Color32 = Color32::from_rgb(69, 73, 80);
const SIZE: f32 = 14.0;
const LINE: f32 = 21.7;
const BADGE: f32 = 19.4;
const EMOTE: f32 = 30.0;
/// Casa de um emote na lista e nos recentes.
const CELL: f32 = 38.0;
/// Limite dos dois sites por mensagem.
const MAX_CHARS: usize = 500;

/// Emote ou selo; os animados têm os quadros empilhados numa textura só.
pub struct Sticker {
    pub texture: TextureHandle,
    /// Instante em que cada quadro termina, em segundos.
    pub ends: Vec<f32>,
}

impl Sticker {
    fn ratio(&self) -> f32 {
        let s = self.texture.resolution_vec2();
        s.x * self.ends.len() as f32 / s.y
    }

    fn paint(&self, ui: &Ui, rect: Rect, tint: Color32, still: bool) {
        let n = self.ends.len();
        let mut frame = 0;
        if n > 1 && !still {
            let total = f64::from(self.ends[n - 1]);
            let now = (ui.input(|i| i.time) % total) as f32;
            frame = self.ends.iter().position(|e| now < *e).unwrap_or(0);
            let wait = (self.ends[frame] - now).max(0.01);
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f32(wait));
        }
        let (a, b) = (frame as f32 / n as f32, (frame + 1) as f32 / n as f32);
        let uv = Rect::from_min_max(pos2(0.0, a), pos2(1.0, b));
        ui.painter().image(self.texture.id(), rect, uv, tint);
    }
}

#[derive(Clone)]
pub struct Reply {
    pub id: String,
    pub user: String,
    pub user_id: u64,
    pub content: String,
}

/// O que está sendo escrito no canal aberto.
#[derive(Default)]
pub struct Compose {
    pub text: String,
    pub reply: Option<Reply>,
    /// Texto e resposta a caminho; voltam para o campo se o site recusar.
    pub sending: Option<(String, Option<Reply>)>,
    pub note: String,
    pub emotes: Vec<(String, Vec<EmoteInfo>)>,
    picker: bool,
    filter: String,
    focus: bool,
    /// Texto entrou por fora do teclado: o cursor vai para o fim dele.
    to_end: bool,
}

impl Compose {
    pub fn spoken(&mut self, result: Result<String, String>) {
        match result {
            Ok(text) => {
                self.note.clear();
                self.append(&format!("{text} "));
            }
            Err(e) => self.note = e,
        }
    }

    fn append(&mut self, text: &str) {
        if !self.text.is_empty() && !self.text.ends_with(char::is_whitespace) {
            self.text.push(' ');
        }
        let room = MAX_CHARS.saturating_sub(self.text.chars().count());
        self.text.extend(text.chars().take(room));
        self.focus = true;
        self.to_end = true;
    }

    pub fn sent(&mut self, result: Result<(), String>, quick: bool) {
        if quick {
            if let Err(e) = result {
                self.note = e;
            }
            return;
        }
        let Some((text, reply)) = self.sending.take() else { return };
        self.note.clear();
        if let Err(e) = result {
            self.note = e;
            if self.text.is_empty() {
                self.text = text;
                self.reply = reply;
            }
        }
    }
}

/// Troca `:nome:` pelo código que a Kick espera, `[emote:id:nome]`.
fn encode(text: &str, sets: &[(String, Vec<EmoteInfo>)]) -> String {
    let find = |name: &str| sets.iter().flat_map(|(_, l)| l).find(|e| e.name == name);
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(':') {
        let after = &rest[start + 1..];
        if let Some((end, e)) = after.find(':').and_then(|end| Some((end, find(&after[..end])?))) {
            out.push_str(&rest[..start]);
            out.push_str(&format!("[emote:{}:{}]", e.id, e.name));
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[..=start]);
            rest = after;
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn format(size: f32, color: Color32, weight: f32) -> egui::TextFormat {
    egui::TextFormat {
        font_id: FontId::proportional(size),
        color,
        line_height: Some(size * LINE / SIZE),
        coords: egui::epaint::text::VariationCoords::new([(b"wght", weight)]),
        ..Default::default()
    }
}

/// Imagens do chat já prontas, e as que faltam pedir.
pub struct Stickers<'a> {
    ready: &'a HashMap<String, Sticker>,
    /// Animações desligadas: fica no primeiro quadro.
    pub still: bool,
    asked: &'a HashSet<String>,
    pub wanted: Vec<(String, String)>,
}

impl<'a> Stickers<'a> {
    pub fn new(ready: &'a HashMap<String, Sticker>, asked: &'a HashSet<String>) -> Self {
        Self { ready, still: false, asked, wanted: Vec::new() }
    }

    fn get(&mut self, key: &str, url: impl FnOnce() -> String) -> Option<&'a Sticker> {
        let found = self.ready.get(key);
        if found.is_none() && !self.asked.contains(key) {
            self.wanted.push((key.to_owned(), url()));
        }
        found
    }

    fn emote(&mut self, id: &str) -> Option<&'a Sticker> {
        self.get(id, || match id.strip_prefix("t/") {
            Some(id) => twitch::emote_url(id),
            None => format!("https://files.kick.com/emotes/{id}/fullsize"),
        })
    }
}

impl App {
    pub(super) fn chat_panel(&mut self, ui: &mut Ui) {
        ui.visuals_mut().override_text_color = Some(Color32::WHITE);
        let connected = self.chat.as_ref().is_some_and(|c| c.connected);
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(RichText::new("Chat").size(16.0).variation(b"wght", 600.0));
            if !connected {
                ui.label(RichText::new("conectando…").size(12.0).color(DIM));
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| self.settings_button(ui));
        });
        ui.add_space(6.0);
        self.corner_view(ui);
        let mut wanted = Vec::new();
        egui::Panel::bottom("escrever")
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().inner_margin(Margin { left: 6, right: 6, top: 6, bottom: 0 }))
            .show(ui, |ui| self.composer(ui, &mut wanted));
        if self.settings.is_some() {
            let max = (ui.available_height() - 170.0).clamp(120.0, 470.0);
            egui::Panel::bottom("ajustes do chat")
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::new().inner_margin(Margin { top: 6, ..Margin::ZERO }))
                .show(ui, |ui| self.settings_panel(ui, max, &mut wanted));
        }
        self.messages(ui, &mut wanted);
        for (key, url) in wanted {
            if self.emotes.insert(key.clone()) {
                self.net.sticker(key, url);
            }
        }
    }

    fn messages(&mut self, ui: &mut Ui, wanted: &mut Vec<(String, String)>) {
        let Some(chat) = &mut self.chat else { return };
        let paint = Paint::of(&chat.slug);
        if self.cfg.activity {
            island(ui, chat, paint.line);
        } else {
            chat.activity.clear();
        }
        let mut stickers = Stickers::new(&self.stickers, &self.emotes);
        let logged = self.net.logged(&chat.slug);
        // Na Twitch a lista de mutados é deste programa e não precisa de conta.
        let menu = logged || twitch::login(&chat.slug).is_some();
        let (mut reply, mut mute) = (None, None);
        let on_twitch = twitch::login(&chat.slug).is_some();
        let own = self.cfg.twitch;
        stickers.still = on_twitch && !own.animate;
        let hide = if on_twitch { own.mask() } else { 0 };
        let look = Look {
            hide,
            readable: on_twitch && own.readable,
            // O texto citado vem sem as marcas dos filtros.
            replies: if hide != 0 { Replies::Name } else if on_twitch && !own.replies { Replies::Mine } else { Replies::All },
            me: self.net.twitch.as_ref().filter(|_| on_twitch).map(|t| t.name.clone()).unwrap_or_default(),
            size: self.cfg.chat_size, times: self.cfg.chat_times, menu, reply: logged,
        };
        let space = self.cfg.chat_spacing;
        let measured = [look.size, space, f32::from(look.times), ui.available_width(), f32::from(hide), look.replies as u8 as f32];
        if chat.measured != measured {
            chat.measured = measured;
            chat.lines.iter_mut().for_each(|l| l.height = None);
        }
        let area = ui.available_rect_before_wrap();
        // Lido antes: a área de rolagem consome a rolagem.
        let up = ui.input(|i| i.smooth_scroll_delta().y > 0.0);
        let over = ui.rect_contains_pointer(area);
        let hold = on_twitch && (own.pause & 1 != 0 && over || own.pause & 2 != 0 && ui.input(|i| i.modifiers.alt));
        let held = chat.read_slowly(hold || !on_twitch && self.cfg.chat_slow && over, hold);
        if held > 0 {
            ui.ctx().request_repaint_after(Chat::SLOW_STEP);
        }
        if hold && !chat.paused {
            // Só um aviso: o clique passa para o que estiver embaixo.
            let at = Rect::from_center_size(area.center_bottom() - vec2(0.0, 24.0), vec2(200.0, 28.0));
            let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("chat segurado")));
            p.rect_filled(at, 14.0, Color32::from_black_alpha(215));
            let text = if held > 0 { format!("Chat pausado  ·  +{held}") } else { "Chat pausado".into() };
            p.text(at.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.0), Color32::WHITE);
        }
        let moving = ui.rect_contains_pointer(area) && (up || ui.input(|i| i.pointer.any_down()));
        let mut jump = false;
        if chat.paused {
            let news = match chat.waiting.len() {
                0 => "Chat pausado".to_owned(),
                1 => "Chat pausado  ·  1 nova".into(),
                n => format!("Chat pausado  ·  {n} novas"),
            };
            let at = Rect::from_center_size(area.center_bottom() - vec2(0.0, 24.0), vec2(220.0, 32.0));
            let place = egui::Area::new(egui::Id::unique("chat pausado")).fixed_pos(at.min).show(ui.ctx(), |ui| {
                let text = RichText::new(format!("⬇  {news}")).size(13.0).color(paint.ink);
                ui.add(egui::Button::new(text).fill(paint.fill).corner_radius(16).min_size(at.size())).clicked()
            });
            if place.inner {
                chat.resume();
                jump = true;
            }
        }
        let scroll = ScrollArea::vertical().id_salt(&chat.slug).auto_shrink(false).stick_to_bottom(true)
            .min_scrolled_height(0.0);
        let out = scroll.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for line in &mut chat.lines {
                let width = ui.available_width();
                // Fora da vista só reserva o espaço.
                if let Some(h) = line.height {
                    let rect = Rect::from_min_size(ui.cursor().min, vec2(width, h));
                    if !ui.is_rect_visible(rect) {
                        ui.allocate_space(rect.size());
                        continue;
                    }
                }
                let back = ui.painter().add(Shape::Noop);
                let r = Frame::new().inner_margin(Margin::symmetric(6, space as i8)).show(ui, |ui| {
                    ui.set_width(width - 12.0);
                    message(ui, line, &chat.room, &mut stickers, &look)
                });
                let rect = r.response.rect;
                line.height = Some(rect.height());
                if ui.rect_contains_pointer(rect) {
                    let tint = Color32::from_white_alpha(14);
                    ui.painter().set(back, Shape::rect_filled(rect, 8.0, tint));
                    if logged && reply_button(ui, rect, &line.id) {
                        reply = Some(line.reply_to());
                    }
                }
                match r.inner {
                    Some(NameMenu::Reply) => reply = Some(line.reply_to()),
                    Some(NameMenu::Mute) => mute = Some((line.user_id, line.user.clone())),
                    None => {}
                }
            }
            if jump {
                let still = egui::style::ScrollAnimation::none();
                ui.scroll_to_cursor_animation(Some(Align::BOTTOM), still);
            }
        });
        let bottom = out.state.clamped_offset().y + out.inner_rect.height() >= out.content_size.y - 4.0;
        if !bottom && moving && !jump {
            chat.pause();
        } else if bottom && chat.paused && !moving {
            chat.resume();
            ui.ctx().request_repaint();
        }
        wanted.append(&mut stickers.wanted);
        if reply.is_some() {
            self.compose.reply = reply;
            self.compose.focus = true;
        }
        if let Some((user, name)) = mute {
            self.mute(user, name, true);
        }
    }

    fn composer(&mut self, ui: &mut Ui, wanted: &mut Vec<(String, String)>) {
        ui.spacing_mut().item_spacing.y = 6.0;
        let Some(slug) = self.chat.as_ref().map(|c| c.slug.clone()) else { return };
        let paint = Paint::of(&slug);
        let on_twitch = twitch::login(&slug).is_some();
        if !self.net.logged(&slug) {
            self.typing = false;
            let text = format!("Entre na {} para conversar", if on_twitch { "Twitch" } else { "Kick" });
            let text = RichText::new(text).color(paint.ink).strong();
            let button = egui::Button::new(text).fill(paint.fill).min_size(vec2(ui.available_width(), 40.0));
            if ui.add_enabled(!self.logging_in(&slug), button).clicked() {
                self.start_login(&slug);
            }
            return;
        }
        let Some(chat) = &self.chat else { return };
        let room = &chat.room;
        let c = &mut self.compose;
        if c.picker {
            let mut stickers = Stickers::new(&self.stickers, &self.emotes);
            picker(ui, c, &mut stickers);
            wanted.append(&mut stickers.wanted);
        }
        if !c.note.is_empty() {
            let color = Color32::from_rgb(255, 120, 110);
            ui.label(RichText::new(&c.note).size(12.0).color(color));
        }
        let mode = room.mode();
        if !mode.is_empty() {
            ui.label(RichText::new(mode).size(12.0).color(DIM));
        }
        if let Some(r) = &c.reply {
            let text = format!("Respondendo a @{}", r.user);
            let mut cancel = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new(text).size(12.0).color(DIM));
                let x = RichText::new("cancelar").size(12.0).underline();
                cancel = ui.add(egui::Button::new(x).frame(false)).clicked();
            });
            if cancel {
                c.reply = None;
            }
        }
        let mut stickers = Stickers::new(&self.stickers, &self.emotes);
        let recent = if self.cfg.quick_emotes { &self.cfg.recent_emotes[..] } else { &[] };
        let quick = recent_emotes(ui, recent, &c.emotes, &mut stickers);
        wanted.append(&mut stickers.wanted);
        if let Some(e) = quick.filter(|_| room.id != 0) {
            c.note.clear();
            let content = format!("[emote:{}:{}]", e.id, e.name);
            self.net.send_chat(&chat.slug, room.id, content, None, true);
            // Quem estava escrevendo continua no campo.
            c.focus |= !c.text.is_empty();
        }

        let id = egui::Id::unique("mensagem");
        let mut submit = false;
        Frame::new()
            .fill(Color32::from_black_alpha(102))
            .stroke(Stroke::new(1.0, EDGE))
            .corner_radius(8.0)
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let hint = match &self.voice {
                        Some(v) if v.thinking() => "Escrevendo o que você falou…",
                        Some(_) => "Ouvindo… pode falar",
                        None => "Envie uma mensagem",
                    };
                    if std::mem::take(&mut c.to_end) {
                        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                        let end = egui::text::CCursor::new(c.text.chars().count());
                        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                        state.store(ui.ctx(), id);
                    }
                    let edit = egui::TextEdit::multiline(&mut c.text)
                        .id(id)
                        .frame(Frame::NONE.inner_margin(Margin::symmetric(4, 7)))
                        .font(FontId::proportional(SIZE))
                        .hint_text(RichText::new(hint).color(DIM))
                        .desired_rows(1)
                        .desired_width(ui.available_width() - 82.0)
                        .char_limit(MAX_CHARS)
                        .return_key(None);
                    let r = ui.add(edit);
                    // Na janela separada, os atalhos da live continuam valendo na principal.
                    self.typing = r.has_focus() && ui.input(|i| i.viewport().focused != Some(false));
                    submit = r.has_focus()
                        && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.any());
                    let (rect, r) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
                    let tip = match &self.voice {
                        Some(v) if v.thinking() => {
                            let at = Rect::from_center_size(rect.center(), Vec2::splat(18.0));
                            egui::Spinner::new().size(18.0).color(paint.line).paint_at(ui, at);
                            "Escrevendo…"
                        }
                        Some(v) => {
                            // O círculo acompanha a voz.
                            let size = 11.0 + 5.0 * v.level();
                            ui.painter().circle_filled(rect.center(), size, paint.line.gamma_multiply(0.3));
                            microphone(ui, rect.center(), paint.line);
                            ui.ctx().request_repaint_after(Duration::from_millis(33));
                            "Terminar de falar"
                        }
                        None => {
                            microphone(ui, rect.center(), Color32::WHITE);
                            "Falar em vez de digitar"
                        }
                    };
                    if r.on_hover_text(tip).clicked() {
                        match &self.voice {
                            Some(v) => v.finish(),
                            None => {
                                c.note.clear();
                                self.voice = Some(self.net.listen(&chat.slug));
                            }
                        }
                        c.focus = true;
                    }
                    let (rect, r) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
                    let color = if c.picker { paint.line } else { Color32::WHITE };
                    smile(ui, rect.center(), color);
                    if r.on_hover_text("Emotes").clicked() {
                        c.picker = !c.picker;
                        c.focus = true;
                    }
                });
            });
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 32.0),
            egui::Layout::right_to_left(Align::Center),
            |ui| {
                let ready = !c.text.trim().is_empty() && c.sending.is_none();
                let label = RichText::new("Chat").color(paint.ink).variation(b"wght", 700.0);
                let button = egui::Button::new(label).fill(paint.fill).min_size(vec2(58.0, 32.0));
                submit |= ui.add_enabled(ready, button).clicked();
                submit &= ready;
                let left = MAX_CHARS.saturating_sub(c.text.chars().count());
                if left < 100 {
                    ui.label(RichText::new(left.to_string()).size(12.0).color(DIM));
                }
            },
        );
        if std::mem::take(&mut c.focus) || submit {
            ui.ctx().memory_mut(|m| m.request_focus(id));
        }
        if submit && room.id != 0 {
            let content = encode(&c.text, &c.emotes);
            c.note.clear();
            // Na Twitch vai só o nome do emote, que é mais curto.
            let sent = if on_twitch { twitch::plain(&content) } else { content.clone() };
            if sent.chars().count() > MAX_CHARS {
                c.note = "Mensagem longa demais".into();
                return;
            }
            let reply = c.reply.take();
            self.net.send_chat(&chat.slug, room.id, content, reply.clone(), false);
            c.sending = Some((std::mem::take(&mut c.text), reply));
        }
    }
}

/// Flutua no canto da mensagem. Não usa `ui.put`, que mudaria o ponto onde a
/// próxima mensagem começa e faria o chat tremer debaixo do mouse.
fn reply_button(ui: &mut Ui, message: Rect, id: &str) -> bool {
    let at = Rect::from_min_size(message.right_top() + vec2(-74.0, 2.0), vec2(72.0, 22.0));
    let place = egui::UiBuilder::new()
        .scope_id(egui::Id::unique(("responder", id)))
        .max_rect(at)
        .layout(egui::Layout::centered_and_justified(egui::Direction::TopDown));
    let button = egui::Button::new(RichText::new("Responder").size(11.0)).fill(Color32::from_rgb(36, 40, 47));
    ui.new_child(place).add(button).clicked()
}

/// Aviso do momento, com uma barra que mostra o tempo dele.
fn island(ui: &mut Ui, chat: &mut Chat, accent: Color32) {
    let Some(a) = chat.activity.front() else { return };
    let since = *chat.activity_since.get_or_insert_with(Instant::now);
    let left = 1.0 - since.elapsed().as_secs_f32() / a.seconds;
    if left <= 0.0 {
        chat.activity.pop_front();
        chat.activity_since = None;
        ui.ctx().request_repaint();
        return;
    }
    let frame = Frame::new().fill(Color32::from_rgb(25, 27, 31)).corner_radius(12.0);
    let r = frame.inner_margin(Margin { left: 12, right: 12, top: 9, bottom: 12 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let mut job = LayoutJob::default();
        job.append("★  ", 0.0, format(SIZE, accent, 700.0));
        job.append(&a.user, 0.0, format(SIZE, Color32::WHITE, 700.0));
        job.append(&format!(" {}", a.text), 0.0, format(SIZE, Color32::WHITE, 400.0));
        ui.add(egui::Label::new(job).selectable(false));
    });
    let rect = r.response.rect;
    let bar = Rect::from_min_size(rect.left_bottom() + vec2(12.0, -6.0), vec2((rect.width() - 24.0) * left, 2.5));
    ui.painter().rect_filled(bar, 1.0, accent);
    ui.add_space(6.0);
    ui.ctx().request_repaint_after(Duration::from_millis(50));
}

/// Como as mensagens são desenhadas.
struct Look {
    /// Filtros ligados, como em `Part::Flagged`.
    hide: u8,
    readable: bool,
    replies: Replies,
    /// Nome da conta neste site.
    me: String,
    size: f32,
    times: bool,
    /// Clicar no nome abre um menu.
    menu: bool,
    /// Dá para responder, porque há conta.
    reply: bool,
}

/// O que mostrar em cima de uma resposta.
#[derive(Clone, Copy, PartialEq)]
enum Replies {
    All,
    /// Só nas que envolvem a própria conta.
    Mine,
    /// Só quem foi respondido.
    Name,
}

enum NameMenu {
    Reply,
    Mute,
}

impl Line {
    fn reply_to(&self) -> Reply {
        let (id, user, content) = (self.id.clone(), self.user.clone(), self.content.clone());
        Reply { id, user, user_id: self.user_id, content }
    }
}

pub fn paint_badge(ui: &Ui, rect: Rect, badge: &Badge, room: &Room, stickers: &mut Stickers) {
    let url = match badge {
        Badge::Image { url, .. } => Some(url.as_str()),
        Badge::Subscriber(months) => room.sub_badge(*months),
        Badge::Kind(_) => None,
    };
    match (url, badge) {
        (Some(url), _) => {
            if let Some(s) = stickers.get(url, || url.to_owned()) {
                s.paint(ui, rect, Color32::WHITE, stickers.still);
            }
        }
        (None, Badge::Kind(kind)) => draw_badge(ui, rect, kind),
        (None, _) => draw_badge(ui, rect, "subscriber"),
    }
}

fn message(ui: &mut Ui, line: &Line, room: &Room, stickers: &mut Stickers, look: &Look) -> Option<NameMenu> {
    let size = look.size;
    let mut chosen = None;
    // Selos e emotes acompanham o tamanho da letra.
    let scale = size / SIZE;
    let (row, badge_size, emote) = (LINE * scale, BADGE * scale, EMOTE * scale);
    let mine = |user: &str| !look.me.is_empty() && user.eq_ignore_ascii_case(&look.me);
    let quoted = line.reply.as_ref().filter(|(to, _)| look.replies != Replies::Mine || mine(to) || mine(&line.user));
    if let Some((user, text)) = quoted {
        let text = if look.replies == Replies::Name { String::new() } else { format!(": {text}") };
        let mut job = LayoutJob::single_section(
            format!("Respondendo a @{user}{text}"),
            format(12.0 * scale, DIM, 400.0),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(ui.available_width());
        ui.add(egui::Label::new(job).selectable(false));
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
        if look.times && !line.time.is_empty() {
            ui.label(LayoutJob::single_section(line.time.clone(), format(size - 2.0, DIM, 600.0)));
        }
        for badge in &line.badges {
            let (rect, r) = ui.allocate_exact_size(vec2(badge_size, row), Sense::hover());
            let rect = Rect::from_center_size(rect.center(), Vec2::splat(badge_size));
            paint_badge(ui, rect, badge, room, stickers);
            r.on_hover_text(badge.title());
        }
        let color = if look.readable { twitch::readable(line.color) } else { line.color };
        let mut name = LayoutJob::default();
        name.append(&line.user, 0.0, format(size, color, 700.0));
        name.append(":", 0.0, format(size, Color32::WHITE, 700.0));
        let name = ui.label(name);
        if look.menu && line.user_id != 0 {
            // Id da mensagem: o menu continua aberto quando o chat anda.
            let r = ui.interact(name.rect, egui::Id::unique(("nome", &line.id)), Sense::click());
            egui::Popup::menu(&r).show(|ui| {
                ui.set_min_width(150.0);
                ui.label(RichText::new(&line.user).strong().color(color));
                if look.reply && ui.button("Responder").clicked() {
                    chosen = Some(NameMenu::Reply);
                }
                if ui.button("Mutar usuário").on_hover_text("As mensagens da pessoa somem só para você").clicked() {
                    chosen = Some(NameMenu::Mute);
                }
            });
            r.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        for part in &line.parts {
            match part {
                Part::Flagged(kinds, _) if kinds & look.hide != 0 => {
                    let label = LayoutJob::single_section("***".into(), format(size, DIM, 700.0));
                    ui.label(label).on_hover_text("Escondido pelos filtros de chat");
                }
                Part::Text(t) | Part::Flagged(_, t) => {
                    ui.label(LayoutJob::single_section(t.clone(), format(size, Color32::WHITE, 400.0)));
                }
                Part::Link(url) => {
                    let mut f = format(size, Color32::WHITE, 400.0);
                    f.underline = Stroke::new(1.0, Color32::WHITE);
                    let label = egui::Label::new(LayoutJob::single_section(url.clone(), f));
                    let r = ui.add(label.sense(Sense::click()));
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                }
                Part::Emote { id, name } => {
                    let sticker = stickers.emote(id);
                    let width = emote * sticker.map_or(1.0, Sticker::ratio);
                    // Como no site, o emote passa um pouco da altura da linha.
                    let (rect, r) = ui.allocate_exact_size(vec2(width, row), Sense::hover());
                    if let Some(s) = sticker {
                        let rect = Rect::from_center_size(rect.center(), vec2(width, emote));
                        s.paint(ui, rect, Color32::WHITE, stickers.still);
                    }
                    r.on_hover_text(name);
                }
            }
        }
    });
    chosen
}

/// Uma fileira com os últimos emotes enviados que valem neste canal; devolve o
/// clicado. As casas têm largura fixa, para nada andar enquanto as imagens chegam.
fn recent_emotes<'a>(
    ui: &mut Ui, recent: &[String], sets: &'a [(String, Vec<EmoteInfo>)], stickers: &mut Stickers,
) -> Option<&'a EmoteInfo> {
    const GAP: f32 = 3.0;
    let find = |id: &String| sets.iter().flat_map(|(_, l)| l).find(|e| e.id == *id);
    let fit = ((ui.available_width() + GAP) / (CELL + GAP)) as usize;
    let shown: Vec<_> = recent.iter().filter_map(find).take(fit).collect();
    if shown.is_empty() {
        return None;
    }
    let mut clicked = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        for e in shown {
            let r = ui.push_id(&e.id, |ui| emote_cell(ui, e, 255, stickers)).inner;
            if r.on_hover_text(format!("Enviar {}", e.name)).clicked() {
                clicked = Some(e);
            }
        }
    });
    clicked
}

/// Emote clicável, encaixado num quadrado.
fn emote_cell(ui: &mut Ui, e: &EmoteInfo, alpha: u8, stickers: &mut Stickers) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(CELL), Sense::click());
    if !ui.is_rect_visible(rect) {
        return r;
    }
    if r.hovered() {
        let tint = if r.is_pointer_button_down_on() { 60 } else { 24 };
        ui.painter().rect_filled(rect, 6.0, Color32::from_white_alpha(tint));
    }
    if let Some(s) = stickers.emote(&e.id) {
        let ratio = s.ratio();
        let size = if ratio > 1.0 { vec2(32.0, 32.0 / ratio) } else { vec2(32.0 * ratio, 32.0) };
        let tint = Color32::from_white_alpha(alpha);
        s.paint(ui, Rect::from_center_size(rect.center(), size), tint, stickers.still);
    }
    r
}

fn picker(ui: &mut Ui, c: &mut Compose, stickers: &mut Stickers) {
    let search = egui::TextEdit::singleline(&mut c.filter)
        .hint_text("Buscar emote")
        .margin(Margin::symmetric(10, 7))
        .desired_width(f32::INFINITY);
    ui.add(search);
    if c.emotes.is_empty() {
        ui.label(RichText::new("Carregando emotes…").size(12.0).color(DIM));
    }
    let filter = c.filter.trim().to_lowercase();
    let mut picked = None;
    ScrollArea::vertical().id_salt("emotes").max_height(230.0).auto_shrink([false, true]).show(ui, |ui| {
        for (title, emotes) in &c.emotes {
            let mut shown = emotes.iter().filter(|e| e.name.to_lowercase().contains(&filter)).peekable();
            if shown.peek().is_none() {
                continue;
            }
            ui.label(RichText::new(title).size(12.0).color(DIM));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
                for e in shown {
                    let alpha = if e.subs_only { 130 } else { 255 };
                    let r = emote_cell(ui, e, alpha, stickers);
                    let tip = if e.subs_only { format!("{} (só inscritos)", e.name) } else { e.name.clone() };
                    if r.on_hover_text(tip).clicked() {
                        picked = Some(e.name.clone());
                    }
                }
            });
        }
    });
    if let Some(name) = picked {
        c.append(&format!(":{name}: "));
    }
}

fn microphone(ui: &Ui, at: Pos2, color: Color32) {
    let p = ui.painter();
    let line = Stroke::new(1.6, color);
    let body = Rect::from_center_size(at - vec2(0.0, 3.0), vec2(6.4, 11.0));
    p.rect_stroke(body, 3.2, line, egui::StrokeKind::Middle);
    let arc = (0..=10).map(|i| {
        let a = std::f32::consts::PI * i as f32 / 10.0;
        at + vec2(a.cos() * 6.2, a.sin() * 6.2 - 1.0)
    });
    p.add(Shape::line(arc.collect(), line));
    p.line_segment([at + vec2(0.0, 5.2), at + vec2(0.0, 8.4)], line);
}

fn smile(ui: &Ui, at: Pos2, color: Color32) {
    let p = ui.painter();
    p.circle_stroke(at, 8.5, Stroke::new(1.7, color));
    p.circle_filled(at + vec2(-3.0, -2.0), 1.3, color);
    p.circle_filled(at + vec2(3.0, -2.0), 1.3, color);
    let arc = (0..=8).map(|i| {
        let a = 0.35 + (std::f32::consts::PI - 0.7) * i as f32 / 8.0;
        at + vec2(a.cos() * 4.6, a.sin() * 4.6)
    });
    p.add(Shape::line(arc.collect(), Stroke::new(1.6, color)));
}

/// Selos que a Kick não oferece como imagem.
fn draw_badge(ui: &Ui, rect: Rect, kind: &str) {
    let p = ui.painter();
    let at = |x: f32, y: f32| rect.min + vec2(x, y) * (rect.width() / 20.0);
    let square = |color| p.rect_filled(rect.shrink(1.0), 2.5, color);
    let letters = |t: &str, color| {
        p.text(rect.center(), Align2::CENTER_CENTER, t, FontId::proportional(9.5), color);
    };
    match kind {
        "verified" => {
            p.circle_filled(rect.center(), rect.width() * 0.44, Color32::from_rgb(20, 250, 80));
            let check = vec![at(6.0, 10.4), at(9.0, 13.2), at(14.2, 7.2)];
            p.add(Shape::line(check, Stroke::new(2.4, BG)));
        }
        "moderator" => {
            square(Color32::from_rgb(0, 174, 255));
            p.line_segment([at(5.0, 15.0), at(11.5, 8.5)], Stroke::new(2.4, BG));
            p.line_segment([at(8.6, 6.4), at(13.8, 11.6)], Stroke::new(4.6, BG));
        }
        "broadcaster" => {
            let pink = Color32::from_rgb(232, 40, 224);
            p.rect_filled(Rect::from_min_max(at(6.8, 1.5), at(13.2, 13.0)), 3.2, pink);
            let arc = (0..=8).map(|i| {
                let a = std::f32::consts::PI * i as f32 / 8.0;
                at(10.0 + a.cos() * 5.6, 10.0 + a.sin() * 5.6)
            });
            p.add(Shape::line(arc.collect(), Stroke::new(1.5, pink)));
            p.line_segment([at(10.0, 15.6), at(10.0, 18.2)], Stroke::new(1.5, pink));
            p.line_segment([at(6.4, 18.2), at(13.6, 18.2)], Stroke::new(1.5, pink));
        }
        "vip" => {
            let gem = vec![at(5.0, 3.5), at(15.0, 3.5), at(19.0, 8.5), at(10.0, 17.5), at(1.0, 8.5)];
            p.add(Shape::convex_polygon(gem, Color32::from_rgb(255, 170, 20), Stroke::NONE));
        }
        "sub_gifter" => {
            let teal = Color32::from_rgb(46, 250, 209);
            p.rect_filled(Rect::from_min_max(at(3.0, 6.0), at(17.0, 17.0)), 1.5, teal);
            p.line_segment([at(3.0, 10.2), at(17.0, 10.2)], Stroke::new(1.6, Color32::from_rgb(0, 161, 141)));
            p.line_segment([at(10.0, 6.0), at(6.6, 3.0)], Stroke::new(2.0, teal));
            p.line_segment([at(10.0, 6.0), at(13.4, 3.0)], Stroke::new(2.0, teal));
        }
        "subscriber" => {
            square(GREEN);
            letters("★", BG);
        }
        "og" => {
            square(Color32::from_rgb(0, 200, 190));
            letters("OG", BG);
        }
        "founder" => {
            square(Color32::from_rgb(255, 200, 40));
            letters("1", BG);
        }
        "staff" => {
            square(GREEN);
            letters("K", BG);
        }
        other => {
            square(EDGE);
            letters(&other.chars().take(1).collect::<String>().to_uppercase(), Color32::WHITE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_known_emotes() {
        let e = EmoteInfo { id: "12".into(), name: "KEKW".into(), subs_only: false };
        let sets = [("Global".to_owned(), vec![e])];
        assert_eq!(encode("oi :KEKW::KEKW: às 15:30:", &sets), "oi [emote:12:KEKW][emote:12:KEKW] às 15:30:");
        assert_eq!(encode(" https://x.com\n:nada: ", &sets), "https://x.com :nada:");
    }

    #[test]
    fn refused_message_comes_back() {
        let mut c = Compose { sending: Some(("oi".into(), None)), ..Default::default() };
        c.sent(Err("modo lento".into()), false);
        assert_eq!((c.text.as_str(), c.note.as_str()), ("oi", "modo lento"));
        c.sending = Some(("outra".into(), None));
        c.sent(Err("calma".into()), true);
        assert_eq!((c.note.as_str(), c.sending.is_some()), ("calma", true));
        c.sent(Ok(()), false);
        assert_eq!((c.text.as_str(), c.note.as_str()), ("oi", ""));
    }

    #[test]
    fn reply_button_does_not_move_the_chat() {
        egui::__run_test_ui(|ui| {
            let message = ui.allocate_space(vec2(300.0, 60.0)).1;
            let next = ui.cursor();
            reply_button(ui, message, "a");
            assert_eq!(ui.cursor(), next);
        });
    }
}
