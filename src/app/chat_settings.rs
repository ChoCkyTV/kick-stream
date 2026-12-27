//! Configurações de Chat, com as mesmas seções do site da Kick.
use super::chat_panel::{Stickers, paint_badge};
use super::{App, DIM, HOVER, Paint, TEXT};
use crate::twitch;
use crate::config::TwitchChat;
use crate::net::Msg;
use crate::profile::{COLORS, Identity, MAX_BADGES, Muted, MyBadge};
use eframe::egui::{
    self, Align2, Button, Color32, CursorIcon, FontId, Frame, Margin, Rect, RichText, ScrollArea, Sense,
    Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use std::time::{Duration, Instant};

const CARD: Color32 = Color32::from_rgb(25, 27, 31);
const PAUSES: [&str; 4] = ["Rolagem apenas", "Mouse em cima", "Segurar a tecla Alt", "Mouse em cima ou Alt"];
const DARK: Color32 = Color32::from_rgb(11, 13, 16);
/// Espera cliques seguidos antes de mandar para a Kick.
const SAVE_AFTER: Duration = Duration::from_millis(700);

#[derive(Clone, Copy, PartialEq)]
pub enum Section {
    Main,
    Identity,
    Appearance,
    Muted,
    /// Estas três só existem na Twitch.
    Filters,
    Pause,
    Replies,
}

/// O que é da conta: como ela aparece no chat e quem ela silenciou.
#[derive(Default)]
pub struct Profile {
    identity: Option<Result<Identity, String>>,
    /// Canal da identidade pedida.
    channel: u64,
    changed: Option<Instant>,
    saving: bool,
    note: String,
    muted: Option<Result<Muted, String>>,
    mute_note: String,
    /// Cor do nome na Twitch, ou por que não veio.
    color: Option<Result<String, String>>,
    color_asked: bool,
}

impl Profile {
    pub fn forget_twitch(&mut self) {
        (self.color, self.color_asked) = (None, false);
    }

    pub fn is_muted(&self, user: u64) -> bool {
        matches!(&self.muted, Some(Ok(list)) if list.iter().any(|(id, _)| *id == user))
    }
}

impl App {
    /// A conta entrou, saiu ou foi trocada.
    pub(super) fn session_changed(&mut self) {
        self.profile = Profile::default();
        self.net.muted();
        self.net.me();
    }

    pub(super) fn profile_message(&mut self, msg: Msg) {
        let p = &mut self.profile;
        match msg {
            Msg::Identity { channel, result } if channel == p.channel => p.identity = Some(result),
            Msg::IdentitySaved { channel, result } => {
                p.saving = false;
                if channel != p.channel {
                    return;
                }
                match result {
                    Ok(()) => p.note.clear(),
                    Err(e) => {
                        // Volta a mostrar o que a Kick tem de verdade.
                        p.note = e;
                        p.changed = None;
                        self.net.identity(channel);
                    }
                }
            }
            Msg::TwitchColor(result) => p.color = Some(result),
            Msg::Muted { token, result } if self.net.token.as_ref() == Some(&token) => {
                p.muted = Some(result);
                self.hide_muted();
            }
            Msg::MuteDone { user, name, on, result } => {
                p.mute_note = match (&mut p.muted, result) {
                    (Some(Ok(list)), Ok(())) => {
                        list.retain(|(id, _)| *id != user);
                        if on {
                            list.push((user, name));
                        }
                        String::new()
                    }
                    (_, Ok(())) => {
                        self.net.muted();
                        String::new()
                    }
                    (_, Err(e)) => {
                        let what = if on { "mutar" } else { "desmutar" };
                        format!("Não consegui {what} {name}. {e}")
                    }
                };
                if on && !self.profile.mute_note.is_empty() {
                    self.compose.note = self.profile.mute_note.clone();
                }
                self.hide_muted();
            }
            _ => {}
        }
    }

    fn hide_muted(&mut self) {
        let Some(Ok(list)) = &self.profile.muted else { return };
        let ids: Vec<u64> = list.iter().map(|(id, _)| *id).collect();
        for chat in self.chats().filter(|c| twitch::login(&c.slug).is_none()) {
            chat.retain(|l| !ids.contains(&l.user_id));
        }
    }

    /// Muta ou desmuta no site da live aberta.
    pub(super) fn mute(&mut self, user: u64, name: String, on: bool) {
        if self.chat.as_ref().is_none_or(|c| twitch::login(&c.slug).is_none()) {
            self.net.mute(user, name, on);
            return;
        }
        self.cfg.twitch_muted.retain(|(id, _)| *id != user);
        if on {
            self.cfg.twitch_muted.push((user, name));
            for chat in self.chats().filter(|c| twitch::login(&c.slug).is_some()) {
                chat.retain(|l| l.user_id != user);
            }
        }
        self.cfg.save();
    }

    /// O canal da live aberta, que diz de qual site são as configurações.
    fn here(&self) -> &str {
        self.chat.as_ref().map_or("", |c| &c.slug)
    }

    /// Manda para a Kick o que mudou na identidade, quando os cliques param.
    pub(super) fn save_profile(&mut self, ctx: &egui::Context, now: bool) {
        let p = &mut self.profile;
        let Some(at) = p.changed.filter(|_| now || !p.saving) else { return };
        if !now && at.elapsed() < SAVE_AFTER {
            ctx.request_repaint_after(SAVE_AFTER - at.elapsed());
        } else if let Some(Ok(me)) = &mut p.identity {
            p.changed = None;
            p.saving = true;
            self.net.save_identity(me.changes());
            me.color_changed = false;
        }
    }

    pub(super) fn settings_button(&mut self, ui: &mut Ui) {
        let color = if self.settings.is_some() { Paint::of(self.here()).line } else { Color32::WHITE };
        let gear = Button::new(RichText::new("⚙").size(17.0).color(color)).frame(false);
        if ui.add(gear).on_hover_text("Configurações de Chat").clicked() {
            self.settings = if self.settings.is_some() { None } else { Some(Section::Main) };
        }
    }

    pub(super) fn settings_panel(&mut self, ui: &mut Ui, max: f32, wanted: &mut Vec<(String, String)>) {
        let Some(section) = self.settings else { return };
        let on_twitch = twitch::login(self.here()).is_some();
        // A outra aba pode ser do outro site.
        let own = matches!(section, Section::Filters | Section::Pause | Section::Replies);
        let section = if own && !on_twitch { Section::Main } else { section };
        let mut go = Some(section);
        let title = match section {
            Section::Main => "Configurações de Chat",
            Section::Identity if on_twitch => "Cor do nome",
            Section::Identity => "Identidade",
            Section::Filters => "Filtros de Chat",
            Section::Pause => "Pausar Chat",
            Section::Replies => "Respostas no Chat",
            Section::Appearance => "Aparência do Chat",
            Section::Muted => "Usuários Mutados",
        };
        Frame::new().fill(CARD).corner_radius(12.0).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
            ui.horizontal(|ui| {
                if section != Section::Main {
                    let (rect, r) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
                    let c = rect.center();
                    let line = Stroke::new(1.6, bright(&r));
                    ui.painter().line_segment([c - vec2(6.0, 0.0), c + vec2(6.0, 0.0)], line);
                    let head = vec![c + vec2(-1.5, -4.5), c - vec2(6.0, 0.0), c + vec2(-1.5, 4.5)];
                    ui.painter().add(Shape::line(head, line));
                    if r.on_hover_text("Voltar").clicked() {
                        go = Some(if section == Section::Replies { Section::Appearance } else { Section::Main });
                    }
                }
                ui.label(bold(title, 16.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if cross(ui).on_hover_text("Fechar").clicked() {
                        go = None;
                    }
                });
            });
            ScrollArea::vertical().id_salt(("ajustes", title)).max_height(max).min_scrolled_height(max).auto_shrink([false, true]).show(
                ui,
                |ui| {
                    // Deixa a barra de rolagem fora do conteúdo.
                    ui.set_max_width(ui.available_width() - 8.0);
                    match section {
                    Section::Main => {
                        let next = if on_twitch { self.twitch_main(ui) } else { self.main_section(ui) };
                        if let Some(next) = next {
                            go = next;
                        }
                    }
                    Section::Appearance if on_twitch => {
                        if self.twitch_appearance(ui) {
                            go = Some(Section::Replies);
                        }
                    }
                    Section::Appearance => self.appearance(ui),
                    Section::Filters => self.twitch_filters(ui),
                    Section::Pause => self.twitch_pause(ui),
                    Section::Replies => self.twitch_replies(ui),
                    Section::Muted if on_twitch => self.twitch_muted(ui),
                    Section::Identity | Section::Muted if !self.net.logged(self.here()) => {
                        ui.add_space(4.0);
                        let site = if on_twitch { "Twitch" } else { "Kick" };
                        ui.label(RichText::new(format!("Entre na {site} para usar esta opção.")).color(DIM));
                        ui.add_space(4.0);
                    }
                    Section::Identity if on_twitch => self.twitch_color(ui),
                    Section::Identity => self.identity_section(ui, wanted),
                    Section::Muted => self.muted_section(ui),
                    }
                },
            );
        });
        if go != self.settings {
            self.save_profile(ui.ctx(), true);
            self.settings = go;
            self.profile.note.clear();
            self.profile.mute_note.clear();
        }
    }

    /// `Some(None)` fecha as configurações.
    fn main_section(&mut self, ui: &mut Ui) -> Option<Option<Section>> {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut go = None;
        let muted = match (&self.profile.muted, twitch::login(self.here())) {
            (_, Some(_)) => Some(&self.cfg.twitch_muted),
            (Some(Ok(list)), None) => Some(list),
            _ => None,
        };
        let count = match muted {
            Some(list) if !list.is_empty() => list.len().to_string(),
            _ => String::new(),
        };
        if entry(ui, Icon::Person, "Identidade", "", true) {
            go = Some(Some(Section::Identity));
        }
        if entry(ui, Icon::Letters, "Aparência do Chat", "", true) {
            go = Some(Some(Section::Appearance));
        }
        if entry(ui, Icon::Muted, "Usuários Mutados", &count, true) {
            go = Some(Some(Section::Muted));
        }
        let (text, out) = if self.popout { ("Voltar o chat para o lado", false) } else { ("Exibir Pop-out do Chat", true) };
        if entry(ui, Icon::Out, text, "", false) {
            self.popout = out;
            go = Some(None);
        }
        go
    }

    fn appearance(&mut self, ui: &mut Ui) {
        let accent = Paint::of(self.here()).line;
        let c = &mut self.cfg;
        let before = (c.chat_size, c.chat_width, c.chat_spacing, c.chat_times, c.chat_slow, c.quick_emotes, c.activity);
        ui.add_space(4.0);
        looks(ui, c);
        ui.add_space(6.0);
        switch(ui, "Dados de Mensagens", "Mostra a hora de cada mensagem", &mut c.chat_times, accent);
        switch(ui, "Rolagem suave", "O chat anda mais devagar enquanto você lê com o mouse em cima", &mut c.chat_slow, accent);
        switch(ui, "Emotes Rápidos", "", &mut c.quick_emotes, accent);
        switch(ui, "Ilha de atividade", "Avisos de inscrições, presentes e hosts", &mut c.activity, accent);
        let after = (c.chat_size, c.chat_width, c.chat_spacing, c.chat_times, c.chat_slow, c.quick_emotes, c.activity);
        if after != before {
            c.save();
        }
    }

    fn identity_section(&mut self, ui: &mut Ui, wanted: &mut Vec<(String, String)>) {
        let channel = self.chat.as_ref().map_or(0, |c| c.room.channel);
        if channel != 0 && channel != self.profile.channel {
            self.save_profile(ui.ctx(), true);
            self.profile.channel = channel;
            self.profile.identity = None;
            self.profile.changed = None;
            self.net.identity(channel);
        }
        let Some(chat) = &self.chat else { return };
        let room = &chat.room;
        let p = &mut self.profile;
        let me = match &mut p.identity {
            Some(Ok(me)) if me.channel == room.channel => me,
            Some(Err(e)) => {
                ui.label(RichText::new(e.as_str()).color(DIM));
                if ui.button("Tentar de novo").clicked() {
                    p.identity = None;
                    self.net.identity(room.channel);
                }
                return;
            }
            _ => {
                ui.label(RichText::new("Carregando…").color(DIM));
                return;
            }
        };
        if !p.note.is_empty() {
            ui.label(RichText::new(&p.note).size(12.0).color(Color32::from_rgb(255, 120, 110)));
        }
        let mut stickers = Stickers::new(&self.stickers, &self.emotes);
        let color = Color32::from_hex(&me.color).unwrap_or(Color32::WHITE);

        Frame::new().fill(DARK).corner_radius(10.0).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Prévia").size(12.0).color(DIM));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.label(bold(&me.name, 14.0).color(color));
                    let mut shown: Vec<&MyBadge> = me.badges.iter().filter(|b| b.selected).collect();
                    shown.sort_by_key(|b| std::cmp::Reverse(b.order));
                    for b in shown {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(19.0), Sense::hover());
                        paint_badge(ui, rect, &b.badge, room, &mut stickers);
                    }
                });
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(bold("Distintivos", 15.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let n = me.badges.iter().filter(|b| b.selected).count().min(MAX_BADGES);
                Frame::new().fill(TEXT).corner_radius(4.0).inner_margin(Margin::symmetric(8, 1)).show(ui, |ui| {
                    ui.label(bold(&format!("{n}/{MAX_BADGES}"), 12.0).color(Color32::BLACK));
                });
            });
        });
        let mut changed = false;
        for of_channel in [false, true] {
            let (title, empty) = if of_channel {
                ("Distintivos do canal", "Inscreva-se ou presenteie inscrições em um canal para ganhar emblemas do canal.")
            } else {
                ("Distintivos globais", "Você ainda não tem distintivos globais.")
            };
            ui.label(RichText::new(title).size(13.0).color(DIM));
            let mine: Vec<usize> = (0..me.badges.len()).filter(|i| me.badges[*i].of_channel == of_channel).collect();
            if mine.is_empty() {
                ui.label(RichText::new(empty).size(12.0).color(DIM));
                continue;
            }
            ui.horizontal_wrapped(|ui| {
                for i in mine {
                    let (rect, r) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::click());
                    let b = &me.badges[i];
                    let free = me.can_toggle(i);
                    ui.painter().rect_filled(rect, 10.0, Color32::from_white_alpha(if r.hovered() && free { 26 } else { 12 }));
                    if b.selected {
                        ui.painter().rect_stroke(rect, 10.0, Stroke::new(1.2, TEXT), StrokeKind::Inside);
                    }
                    let mut over = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                    over.multiply_opacity(if b.selected || free { 1.0 } else { 0.4 });
                    let at = Rect::from_center_size(rect.center(), Vec2::splat(24.0));
                    paint_badge(&over, at, &b.badge, room, &mut stickers);
                    let tip = if b.locked { format!("{} (sempre aparece)", b.badge.title()) } else { b.badge.title() };
                    let r = if free { r.on_hover_cursor(CursorIcon::PointingHand) } else { r };
                    if r.on_hover_text(tip).clicked() {
                        changed |= me.toggle(i);
                    }
                }
            });
        }
        ui.add_space(4.0);
        ui.separator();
        ui.label(bold("Cor do nome", 15.0));
        ui.label(RichText::new("Escolha uma cor abaixo para seu nome de usuário").size(13.0).color(DIM));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for hex in COLORS {
                let chosen = me.color.eq_ignore_ascii_case(hex);
                if swatch(ui, Color32::from_hex(hex).unwrap(), chosen) {
                    me.color = hex.to_owned();
                    me.color_changed = true;
                    changed = true;
                }
            }
        });
        ui.add_space(2.0);
        if changed {
            p.changed = Some(Instant::now());
            p.note.clear();
        }
        wanted.append(&mut stickers.wanted);
    }

    fn muted_section(&mut self, ui: &mut Ui) {
        let p = &mut self.profile;
        if !p.mute_note.is_empty() {
            ui.label(RichText::new(&p.mute_note).size(12.0).color(Color32::from_rgb(255, 120, 110)));
        }
        let list = match &p.muted {
            Some(Ok(list)) => list,
            Some(Err(e)) => {
                ui.label(RichText::new(e.as_str()).color(DIM));
                if ui.button("Tentar de novo").clicked() {
                    p.muted = None;
                    self.net.muted();
                }
                return;
            }
            None => {
                ui.label(RichText::new("Carregando…").color(DIM));
                return;
            }
        };
        if let Some((id, name)) = muted_list(ui, list) {
            self.net.mute(id, name, false);
        }
    }

    /// A Twitch não tem esta lista: ela fica guardada só neste programa.
    fn twitch_muted(&mut self, ui: &mut Ui) {
        if let Some((id, name)) = muted_list(ui, &self.cfg.twitch_muted) {
            self.mute(id, name, false);
        }
    }

    /// O menu da Twitch, na ordem do site dela.
    fn twitch_main(&mut self, ui: &mut Ui) -> Option<Option<Section>> {
        ui.spacing_mut().item_spacing.y = 0.0;
        let t = self.cfg.twitch;
        let filters = if t.filter { "Ativado" } else { "Desativado" };
        let muted = match self.cfg.twitch_muted.len() {
            0 => String::new(),
            n => n.to_string(),
        };
        let mut go = None;
        for (icon, text, value, section) in [
            (Icon::Filter, "Filtros de Chat", filters, Section::Filters),
            (Icon::Pause, "Pausar Chat", PAUSES[usize::from(t.pause)], Section::Pause),
            (Icon::Letters, "Aparência do Chat", "", Section::Appearance),
            (Icon::Person, "Cor do nome", "", Section::Identity),
            (Icon::Muted, "Usuários Mutados", &muted, Section::Muted),
        ] {
            if entry(ui, icon, text, value, true) {
                go = Some(Some(section));
            }
        }
        if entry(ui, Icon::Hide, "Ocultar Chat", "", false) {
            self.popout = false;
            self.hide_chat = true;
            go = Some(None);
        }
        let (text, out) = if self.popout { ("Voltar o chat para o lado", false) } else { ("Chat em Popout", true) };
        if entry(ui, Icon::Out, text, "", false) {
            self.popout = out;
            go = Some(None);
        }
        go
    }

    /// Guarda as configurações da Twitch, se alguma mudou.
    fn keep(&mut self, new: TwitchChat) {
        if new != self.cfg.twitch {
            self.cfg.twitch = new;
            self.cfg.save();
        }
    }

    fn twitch_filters(&mut self, ui: &mut Ui) {
        let accent = Paint::of(self.here()).line;
        let mut t = self.cfg.twitch;
        ui.add_space(4.0);
        switch(ui, "Habilitar filtros no chat", "", &mut t.filter, accent);
        let about = "Selecione o que gostaria de esconder nos chats de todos os canais da Twitch.";
        ui.label(RichText::new(about).size(13.0).color(DIM));
        ui.add_space(4.0);
        ui.add_enabled_ui(t.filter, |ui| {
            let kinds = [
                ("Discriminação", "Linguagem ofensiva referente a raça, gênero, orientação ou similares"),
                ("Linguagem sexualmente explícita", "Referências a atos sexuais, conteúdo sexual e partes do corpo"),
                ("Assédio", "Linguagem agressiva ou sexualmente nociva com outras pessoas"),
                ("Linguagem vulgar", "Xingamentos, palavrões ou outras obscenidades"),
            ];
            for ((title, hint), on) in kinds.iter().zip(&mut t.hide) {
                switch(ui, title, hint, on, accent);
            }
        });
        self.keep(t);
    }

    fn twitch_pause(&mut self, ui: &mut Ui) {
        let accent = Paint::of(self.here()).line;
        let mut t = self.cfg.twitch;
        ui.add_space(4.0);
        ui.label(RichText::new("O chat sempre pausa quando você rola para cima.").size(13.0).color(DIM));
        for (i, text) in PAUSES.iter().enumerate() {
            if radio(ui, text, "", usize::from(t.pause) == i, accent) {
                t.pause = i as u8;
            }
        }
        self.keep(t);
    }

    fn twitch_replies(&mut self, ui: &mut Ui) {
        let accent = Paint::of(self.here()).line;
        let mut t = self.cfg.twitch;
        ui.add_space(4.0);
        let small = "Esconde a mensagem respondida. Ela só aparece nas respostas para você e nas que você enviar.";
        if radio(ui, "Mínimo", small, !t.replies, accent) {
            t.replies = false;
        }
        if radio(ui, "Ampliado", "Sempre mostra a mensagem respondida.", t.replies, accent) {
            t.replies = true;
        }
        self.keep(t);
    }

    /// `true` para abrir as respostas.
    fn twitch_appearance(&mut self, ui: &mut Ui) -> bool {
        let accent = Paint::of(self.here()).line;
        let mut t = self.cfg.twitch;
        let c = &mut self.cfg;
        let now = |c: &crate::config::Config| (c.chat_size, c.chat_width, c.chat_spacing, c.chat_times, c.quick_emotes, c.activity);
        let before = now(c);
        ui.add_space(4.0);
        looks(ui, c);
        ui.add_space(6.0);
        switch(ui, "Cores legíveis", "Clareia os nomes que somem no fundo escuro", &mut t.readable, accent);
        switch(ui, "Animações de emotes", "", &mut t.animate, accent);
        switch(ui, "Celebrações", "Avisos de inscrições, presentes, bits e raids", &mut c.activity, accent);
        switch(ui, "Marcação de Tempo para Mensagens", "", &mut c.chat_times, accent);
        switch(ui, "Emotes Rápidos", "", &mut c.quick_emotes, accent);
        if now(c) != before {
            c.save();
        }
        self.keep(t);
        entry(ui, Icon::Reply, "Respostas no Chat", if t.replies { "Ampliado" } else { "Mínimo" }, true)
    }

    fn twitch_color(&mut self, ui: &mut Ui) {
        let p = &mut self.profile;
        if !p.color_asked {
            p.color_asked = true;
            self.net.twitch_color(None);
        }
        let current = match &p.color {
            Some(Ok(color)) => Color32::from_hex(color).ok(),
            Some(Err(e)) => {
                ui.label(RichText::new(e.as_str()).size(12.0).color(Color32::from_rgb(255, 120, 110)));
                None
            }
            None => {
                ui.label(RichText::new("Carregando…").color(DIM));
                None
            }
        };
        let name = self.net.twitch.as_ref().map_or("", |t| &t.name);
        Frame::new().fill(DARK).corner_radius(10.0).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Prévia").size(12.0).color(DIM));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(bold(name, 14.0).color(current.unwrap_or(TEXT)));
                });
            });
        });
        ui.add_space(6.0);
        ui.label(bold("Cor do nome", 15.0));
        ui.label(RichText::new("Escolha uma cor abaixo para seu nome de usuário").size(13.0).color(DIM));
        let mut new = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for (name, color) in twitch::COLORS {
                if swatch(ui, color, current == Some(color)) {
                    new = Some((name, color));
                }
            }
        });
        if let Some((name, c)) = new {
            p.color = Some(Ok(format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())));
            self.net.twitch_color(Some(name));
        }
        ui.add_space(4.0);
        ui.label(RichText::new("Os distintivos da Twitch são escolhidos no site dela.").size(12.0).color(DIM));
    }
}

/// Letra, largura e espaço: valem para os dois sites.
fn looks(ui: &mut Ui, c: &mut crate::config::Config) {
    ui.label(bold("Tamanho da fonte", 14.0));
    choice(ui, &[("Aa", 14.0, 12.0), ("Aa", 16.0, 14.0), ("Aa", 18.0, 16.0), ("Aa", 20.0, 18.0)], &mut c.chat_size);
    ui.add_space(6.0);
    ui.label(bold("Largura da janela de chat", 14.0));
    choice(ui, &[("280px", 280.0, 13.5), ("340px", 340.0, 13.5), ("420px", 420.0, 13.5)], &mut c.chat_width);
    ui.add_space(6.0);
    ui.label(bold("Espaçamento entre mensagens", 14.0));
    choice(ui, &[("Justo", 4.0, 13.5), ("Médio", 8.0, 13.5), ("Folgado", 12.0, 13.5)], &mut c.chat_spacing);
}

/// Opção de escolha única; `true` se foi clicada.
fn radio(ui: &mut Ui, title: &str, hint: &str, on: bool, accent: Color32) -> bool {
    ui.add_space(6.0);
    let start = ui.cursor().min;
    let width = ui.available_width();
    let text = Rect::from_min_size(start + vec2(30.0, 0.0), vec2(width - 30.0, 20.0));
    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(text));
    inner.spacing_mut().item_spacing.y = 1.0;
    inner.add(egui::Label::new(bold(title, 14.5)).selectable(false));
    if !hint.is_empty() {
        inner.add(egui::Label::new(RichText::new(hint).size(12.0).color(DIM)).selectable(false));
    }
    let row = Rect::from_min_size(start, vec2(width, inner.min_rect().height().max(22.0)));
    ui.allocate_rect(row, Sense::hover());
    let r = ui.interact(row, ui.scope_id().with(title), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let c = start + vec2(12.0, 10.0);
    ui.painter().circle_stroke(c, 8.0, Stroke::new(1.8, if on { accent } else { DIM }));
    if on {
        ui.painter().circle_filled(c, 4.5, accent);
    }
    r.clicked()
}

/// Quadrado de cor; `true` se a pessoa acabou de escolher.
fn swatch(ui: &mut Ui, color: Color32, chosen: bool) -> bool {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::click());
    let inner = if chosen { rect.shrink(4.0) } else if r.hovered() { rect } else { rect.shrink(1.0) };
    ui.painter().rect_filled(inner, 9.0, color);
    if chosen {
        ui.painter().rect_stroke(rect, 11.0, Stroke::new(1.6, TEXT), StrokeKind::Inside);
    }
    r.on_hover_cursor(CursorIcon::PointingHand).clicked() && !chosen
}

/// Lista de mutados; devolve quem é para desmutar.
fn muted_list(ui: &mut Ui, list: &Muted) -> Option<(u64, String)> {
    let mut out = None;
    if list.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space(14.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
            Icon::Muted.paint(ui, rect, DIM, 2.2);
            ui.add_space(6.0);
            ui.label(bold("Nenhum usuário silenciado", 15.0));
            ui.label(RichText::new("As mensagens de pessoas que você silenciar ficam ocultas para você.").size(13.0).color(DIM));
            ui.add_space(4.0);
            ui.label(RichText::new("Para mutar alguém, clique no nome da pessoa no chat.").size(13.0).color(DIM));
            ui.add_space(10.0);
        });
        return None;
    }
    for (id, name) in list {
        ui.horizontal(|ui| {
            ui.set_height(30.0);
            ui.label(RichText::new(name).size(14.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.push_id(id, cross).inner.on_hover_text("Desmutar").clicked() {
                    out = Some((*id, name.clone()));
                }
            });
        });
    }
    let n = list.len();
    let text = if n == 1 { "1 usuário mutado".to_owned() } else { format!("{n} usuários mutados") };
    ui.vertical_centered(|ui| ui.label(RichText::new(text).size(12.0).color(DIM)));
    out
}

fn bold(text: &str, size: f32) -> RichText {
    RichText::new(text).size(size).variation(b"wght", 600.0).color(TEXT)
}

fn bright(r: &egui::Response) -> Color32 {
    if r.hovered() { Color32::WHITE } else { Color32::from_gray(200) }
}

fn cross(ui: &mut Ui) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
    let (c, line) = (rect.center(), Stroke::new(1.6, bright(&r)));
    for d in [vec2(5.0, 5.0), vec2(5.0, -5.0)] {
        ui.painter().line_segment([c - d, c + d], line);
    }
    r
}

/// Opções lado a lado: texto, valor e tamanho da letra.
fn choice(ui: &mut Ui, options: &[(&str, f32, f32)], value: &mut f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
    ui.painter().rect_filled(rect, 10.0, DARK);
    let width = (rect.width() - 8.0) / options.len() as f32;
    for (i, (text, v, size)) in options.iter().enumerate() {
        let at = Rect::from_min_size(rect.min + vec2(4.0 + width * i as f32, 4.0), vec2(width, 32.0));
        let r = ui.interact(at, ui.scope_id().with((options[0].0, options[0].1 as i32, i)), Sense::click());
        let on = (*value - v).abs() < 0.5;
        if on || r.hovered() {
            ui.painter().rect_filled(at, 8.0, if on { Color32::from_rgb(38, 41, 47) } else { Color32::from_white_alpha(10) });
        }
        let color = if on { Color32::WHITE } else { DIM };
        let font = FontId::proportional(*size);
        ui.painter().text(at.center(), Align2::CENTER_CENTER, text, font, color);
        if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            *value = *v;
        }
    }
}

/// Linha com um interruptor; a linha inteira é clicável.
fn switch(ui: &mut Ui, title: &str, hint: &str, on: &mut bool, accent: Color32) {
    let start = ui.cursor().min;
    let width = ui.available_width();
    let r = ui.scope(|ui| {
        ui.set_width(width - 52.0);
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.add(egui::Label::new(bold(title, 14.5)).selectable(false));
        if !hint.is_empty() {
            ui.add(egui::Label::new(RichText::new(hint).size(12.0).color(DIM)).selectable(false));
        }
    });
    let height = r.response.rect.height().max(24.0);
    let row = Rect::from_min_size(start, vec2(width, height));
    ui.allocate_rect(row, Sense::hover());
    let r = ui.interact(row, ui.scope_id().with(title), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    if r.clicked() {
        *on = !*on;
    }
    let t = ui.ctx().animate_bool(r.id, *on);
    let pill = Rect::from_min_size(pos2(row.right() - 40.0, row.top()), vec2(38.0, 22.0));
    let back = DARK.lerp_to_gamma(accent, t);
    ui.painter().rect(pill, 11.0, back, Stroke::new(1.0, HOVER.lerp_to_gamma(accent, t)), StrokeKind::Inside);
    let x = egui::lerp(pill.left() + 11.0..=pill.right() - 11.0, t);
    ui.painter().circle_filled(pos2(x, pill.center().y), 8.0, Color32::WHITE.lerp_to_gamma(DARK, t));
    ui.add_space(5.0);
}

fn entry(ui: &mut Ui, icon: Icon, text: &str, count: &str, arrow: bool) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
    if r.hovered() {
        ui.painter().rect_filled(rect, 8.0, Color32::from_white_alpha(12));
    }
    let y = rect.center().y;
    icon.paint(ui, Rect::from_center_size(pos2(rect.left() + 16.0, y), Vec2::splat(18.0)), Color32::from_gray(200), 1.5);
    ui.painter().text(pos2(rect.left() + 36.0, y), Align2::LEFT_CENTER, text, FontId::proportional(15.0), TEXT);
    if arrow {
        let x = rect.right() - 12.0;
        let points = vec![pos2(x - 4.0, y - 5.0), pos2(x + 1.0, y), pos2(x - 4.0, y + 5.0)];
        ui.painter().add(Shape::line(points, Stroke::new(1.5, DIM)));
    }
    ui.painter().text(pos2(rect.right() - 28.0, y), Align2::RIGHT_CENTER, count, FontId::proportional(13.0), DIM);
    r.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

#[derive(Clone, Copy)]
enum Icon {
    Person,
    Letters,
    Muted,
    Out,
    Filter,
    Pause,
    Hide,
    Reply,
}

impl Icon {
    /// Desenhado numa grade de 18 por 18.
    fn paint(self, ui: &Ui, rect: Rect, color: Color32, width: f32) {
        let k = rect.width() / 18.0;
        let at = |x: f32, y: f32| rect.min + vec2(x, y) * k;
        let line = Stroke::new(width, color);
        let p = ui.painter();
        let path = |points: &[(f32, f32)]| {
            p.add(Shape::line(points.iter().map(|(x, y)| at(*x, *y)).collect(), line));
        };
        match self {
            Self::Person => {
                p.circle_stroke(at(9.0, 5.5), 3.2 * k, line);
                path(&[(3.0, 16.0), (3.6, 13.0), (6.0, 11.6), (12.0, 11.6), (14.4, 13.0), (15.0, 16.0), (3.0, 16.0)]);
            }
            Self::Letters => {
                path(&[(1.5, 14.5), (6.0, 3.5), (10.5, 14.5)]);
                path(&[(3.2, 10.8), (8.8, 10.8)]);
                p.circle_stroke(at(13.6, 11.8), 2.6 * k, line);
                path(&[(16.4, 8.8), (16.4, 14.5)]);
            }
            Self::Muted => {
                path(&[(1.5, 2.5), (16.5, 2.5), (16.5, 13.0), (8.0, 13.0), (4.5, 16.0), (4.5, 13.0), (1.5, 13.0), (1.5, 2.5)]);
                path(&[(2.0, 17.0), (16.0, 0.8)]);
            }
            Self::Filter => {
                path(&[(2.0, 3.0), (16.0, 3.0), (10.8, 9.5), (10.8, 15.5), (7.2, 13.5), (7.2, 9.5), (2.0, 3.0)]);
            }
            Self::Pause => {
                p.circle_stroke(at(9.0, 9.0), 7.0 * k, line);
                path(&[(7.0, 6.2), (7.0, 11.8)]);
                path(&[(11.0, 6.2), (11.0, 11.8)]);
            }
            Self::Hide => {
                path(&[(2.0, 3.0), (16.0, 3.0), (16.0, 15.0), (2.0, 15.0), (2.0, 3.0)]);
                path(&[(11.0, 3.0), (11.0, 15.0)]);
                path(&[(5.0, 6.5), (7.5, 9.0), (5.0, 11.5)]);
            }
            Self::Reply => {
                path(&[(7.0, 3.5), (2.5, 8.0), (7.0, 12.5)]);
                path(&[(2.5, 8.0), (11.0, 8.0), (14.5, 10.0), (15.5, 15.0)]);
            }
            Self::Out => {
                path(&[(8.0, 3.0), (2.5, 3.0), (2.5, 15.5), (15.0, 15.5), (15.0, 10.0)]);
                path(&[(8.0, 10.0), (15.5, 2.5)]);
                path(&[(10.8, 2.5), (15.5, 2.5), (15.5, 7.2)]);
            }
        }
    }
}
