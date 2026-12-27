//! Lives da Twitch na tela. O player dela é uma janela por cima da nossa, em
//! que não dá para desenhar: os nossos botões ficam em faixas em volta dele.
use super::{App, BG, DIM, HIDE_CONTROLS, Paint, Status, TEXT, clipped, icon_button, is_fullscreen, theater_icon, viewers};
use crate::embed::{Embed, Event};
use crate::{twitch, webprofile};
use eframe::egui::{self, Align, Color32, Layout, Pos2, Rect, RichText, Ui, UiBuilder, ViewportCommand, pos2, vec2};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const TOP: f32 = 46.0;
const BAR: f32 = 54.0;

/// `1080p60 (source)` em `1080p60`.
fn short(name: &str) -> &str {
    name.split(" (").next().unwrap_or(name)
}

/// Altura no nome da qualidade; 0 = automática.
fn height(name: &str) -> u32 {
    name.split('p').next().and_then(|h| h.trim().parse().ok()).unwrap_or(0)
}

#[derive(Default)]
pub struct TwitchVideo {
    web: Option<wry::WebContext>,
    /// Apagando a conta que saiu; até acabar, nenhum player abre.
    erasing: Option<std::thread::JoinHandle<bool>>,
    /// Um player para cada canal aberto numa aba.
    open: HashMap<String, Embed>,
    /// Onde ele fica neste quadro.
    area: Option<Rect>,
    /// Última posição do mouse.
    mouse: Option<Pos2>,
    /// Escolhendo a resolução.
    choosing: bool,
}

/// Há uma live da Twitch à vista, com o player recebendo o mouse.
static WATCHING: AtomicBool = AtomicBool::new(false);

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
struct Point(i32, i32);

#[link(name = "user32")]
unsafe extern "system" {
    fn GetCursorPos(p: *mut Point) -> i32;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn GetForegroundWindow() -> isize;
    fn GetWindowThreadProcessId(window: isize, process: *mut u32) -> u32;
    fn ScreenToClient(window: isize, p: *mut Point) -> i32;
    fn WindowFromPoint(p: Point) -> isize;
    fn GetAncestor(window: isize, which: u32) -> isize;
}

fn ours(window: isize) -> bool {
    let mut owner = 0;
    // SAFETY: só lê, numa variável local; uma janela que não existe dá zero.
    unsafe { GetWindowThreadProcessId(window, &mut owner) };
    owner == std::process::id()
}

/// O player recebe o mouse e o teclado; o Windows conta onde está o mouse, se
/// for sobre a nossa janela, e se o Esc foi apertado com ela na frente.
fn outside() -> (Option<Point>, bool) {
    const ROOT: u32 = 2;
    // SAFETY: só lê estado do sistema, em variáveis locais.
    unsafe {
        let esc = GetAsyncKeyState(0x1B) < 0 && ours(GetForegroundWindow());
        let mut p = Point(0, 0);
        if GetCursorPos(&mut p) == 0 {
            return (None, esc);
        }
        let window = GetAncestor(WindowFromPoint(p), ROOT);
        let here = ours(window) && ScreenToClient(window, &mut p) != 0;
        (here.then_some(p), esc)
    }
}

/// Acorda a nossa tela só quando o mouse anda ou o Esc é apertado: sobre o
/// player, nada disso chega até ela.
fn watch(ctx: &egui::Context) {
    static ONCE: std::sync::Once = std::sync::Once::new();
    WATCHING.store(true, Ordering::Relaxed);
    ONCE.call_once(|| {
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let mut last = None;
            loop {
                std::thread::sleep(Duration::from_millis(60));
                if !WATCHING.load(Ordering::Relaxed) {
                    continue;
                }
                let (mouse, esc) = outside();
                if esc || mouse != last {
                    ctx.request_repaint();
                }
                last = mouse;
            }
        });
    });
}

/// O vídeo cabe entre as faixas sem diminuir?
fn fits(rect: Rect) -> bool {
    rect.width() * 9.0 / 16.0 <= rect.height() - TOP - BAR
}

/// O mouse aqui traz os controles? Quando eles diminuem o vídeo, só perto do
/// alto e de baixo.
fn calls(rect: Rect, mouse: Pos2) -> bool {
    rect.contains(mouse) && (fits(rect) || mouse.y < rect.top() + TOP || mouse.y > rect.bottom() - BAR)
}

impl App {
    fn twitch_open(&self) -> Option<&str> {
        self.player.as_ref().map(|p| p.slug.as_str()).filter(|s| twitch::login(s).is_some())
    }

    fn twitch_embed(&mut self) -> Option<&mut Embed> {
        let slug = &self.player.as_ref()?.slug;
        self.twitch_video.open.get_mut(slug)
    }

    /// A live aberta, se a Twitch está passando um anúncio nela.
    pub(super) fn twitch_in_ad(&self) -> Option<String> {
        let slug = self.twitch_open()?;
        // Nos testes dá para simular o aviso, sem esperar um anúncio.
        let fake = cfg!(feature = "ui-test") && std::env::var_os("KICK_FAKE_AD").is_some();
        self.twitch_video.open.get(slug).filter(|e| e.ad || fake && e.playing).map(|_| slug.to_owned())
    }

    /// `true` se a live aberta é da Twitch, e o comando era para ela.
    pub(super) fn twitch_toggle(&mut self) -> bool {
        if self.twitch_open().is_none() {
            return false;
        }
        let pause = self.player.as_ref().is_some_and(|p| p.paused_at.is_none());
        if let Some(e) = self.twitch_embed() {
            e.pause(pause);
        }
        true
    }

    /// Volta ao momento atual no mesmo player: abrir outro traria novo anúncio.
    pub(super) fn twitch_go_live(&mut self, slug: &str) {
        if let Some(e) = self.twitch_video.open.get(slug) {
            e.go_live();
        }
    }

    pub(super) fn twitch_rewind(&mut self, t: f64) {
        let Some(p) = &mut self.player else { return };
        let Some(video) = p.dvr.as_ref().and_then(|d| d.variants.first()).map(|v| v.url.clone()) else { return };
        p.rewind = Some(super::rewind::Rewind::at(t));
        if let Some(e) = self.twitch_embed() {
            e.rewind(&video, t);
        }
    }

    /// Há conta no player? `None` = nenhum aberto para saber.
    pub(super) fn twitch_in_player(&self) -> Option<bool> {
        self.twitch_video.open.values().find_map(|e| e.account)
    }

    /// Tira a conta também do player.
    pub(super) fn twitch_forget(&mut self) {
        let v = &mut self.twitch_video;
        v.open.clear();
        v.web = None;
        v.erasing = Some(std::thread::spawn(webprofile::erase));
    }

    pub(super) fn twitch_player(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let mut rect = ui.max_rect();
        watch(&ctx);
        let (mouse, esc) = outside();
        let mouse = mouse.map(|p| pos2(p.0 as f32, p.1 as f32) / ctx.pixels_per_point());
        #[cfg(feature = "ui-test")]
        let mouse = ctx.input(|i| i.pointer.latest_pos()).or(mouse);
        if esc && is_fullscreen(&ctx) {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
        let moved = mouse != std::mem::replace(&mut self.twitch_video.mouse, mouse);
        // Arrastando o volume, o mouse pode sair da faixa.
        let near = mouse.is_some_and(|m| calls(rect, m));
        let dragging = ctx.input(|i| i.pointer.any_down()) && self.last_activity.elapsed() < HIDE_CONTROLS;
        if near && moved || dragging {
            self.last_activity = Instant::now();
        }
        let playing = self.player.as_ref().is_some_and(|p| matches!(p.status, Status::Playing) && p.paused_at.is_none());
        let keep = !playing || self.twitch_video.choosing;
        let idle = self.last_activity.elapsed();
        let controls = keep || idle < HIDE_CONTROLS;
        if controls && !keep {
            ctx.request_repaint_after(HIDE_CONTROLS - idle);
        }
        let bar = rect.with_min_y(rect.bottom() - BAR);
        let top = rect.with_max_y(rect.top() + TOP);
        // Onde o vídeo cabe entre as faixas ele nem se mexe quando elas somem.
        if controls || fits(rect) {
            rect = Rect::from_min_max(top.left_bottom(), bar.right_top());
        }
        if controls {
            self.twitch_bar(ui, bar);
            if self.twitch_title(ui, top) {
                return;
            }
        } else {
            ui.painter().rect_filled(top, 0.0, Color32::BLACK);
            ui.painter().rect_filled(bar, 0.0, Color32::BLACK);
        }
        self.cover(ui, rect);
        let Some(p) = &self.player else { return };
        let Status::Message(text) = &p.status else {
            // A prévia crescendo passaria por baixo dele.
            self.twitch_video.area = Some(rect).filter(|_| !self.growing());
            return;
        };
        let font = egui::FontId::proportional(18.0);
        ui.painter().text(rect.center() - vec2(0.0, 22.0), egui::Align2::CENTER_CENTER, text, font, TEXT);
        let b = Rect::from_center_size(rect.center() + vec2(0.0, 18.0), vec2(150.0, 32.0));
        if ui.put(b, egui::Button::new("Tentar de novo")).clicked() {
            self.go_live();
        }
    }

    /// Voltar, e o nome da live. `true` se a pessoa saiu dela.
    fn twitch_title(&mut self, ui: &mut Ui, top: Rect) -> bool {
        let Some(p) = &self.player else { return true };
        ui.painter().rect_filled(top, 0.0, BG);
        let mut sub = self.name(&p.slug);
        if p.live.viewers > 0 {
            sub += &format!("  ·  {}  ·  {}", viewers(p.live.viewers), p.live.category);
        }
        let (first, second) = if p.live.title.is_empty() { (sub.as_str(), "") } else { (p.live.title.as_str(), sub.as_str()) };
        let left = top.left() + 52.0;
        let width = top.right() - left - 112.0;
        clipped(ui, pos2(left, top.top() + 5.0), first, 15.0, Color32::WHITE, width);
        clipped(ui, pos2(left, top.top() + 25.0), second, 12.0, Color32::from_gray(200), width);
        let back = Rect::from_center_size(pos2(top.left() + 28.0, top.center().y), vec2(34.0, 34.0));
        if ui.put(back, icon_button("⏴")).clicked() {
            let ctx = ui.ctx().clone();
            self.leave(&ctx);
            return true;
        }
        let slug = self.player.as_ref().map(|p| p.slug.clone()).unwrap_or_default();
        self.follow_button(ui, top, &slug);
        false
    }

    /// Os mesmos botões das lives da Kick, embaixo do vídeo.
    fn twitch_bar(&mut self, ui: &mut Ui, bar: Rect) {
        let ctx = ui.ctx().clone();
        let Some(p) = &self.player else { return };
        let accent = Paint::of(&p.slug).line;
        let paused = p.paused_at.is_some();
        let behind = p.behind();
        let live = !paused && behind.is_none() && matches!(p.status, Status::Playing);
        let (names, current) = match self.twitch_video.open.get(&p.slug) {
            Some(e) => (e.qualities.clone(), e.quality),
            None => (Vec::new(), None),
        };
        ui.painter().rect_filled(bar, 0.0, BG);
        // As dicas ficam na faixa: uma caixinha sumiria atrás do player.
        let mut hint = None;
        let inner = bar.shrink2(vec2(10.0, 0.0)).with_min_y(bar.top() + 6.0);
        let layout = Layout::left_to_right(Align::Center);
        let left = ui.scope_builder(UiBuilder::new().max_rect(inner).layout(layout), |ui| {
            let mut button = |ui: &mut Ui, icon: &str, text| {
                let r = ui.add(icon_button(icon));
                if r.hovered() {
                    hint = Some(text);
                }
                r.clicked()
            };
            let (icon, tip) = if paused { ("▶", "Continuar (espaço)") } else { ("⏸", "Pausar (espaço)") };
            if button(ui, icon, tip) {
                self.toggle_pause();
            }
            if button(ui, if self.muted || self.cfg.volume < 1.0 { "🔇" } else { "🔊" }, "Mudo (M)") {
                self.set_muted(!self.muted);
            }
            let mut v = if self.muted { 0.0 } else { self.cfg.volume };
            ui.visuals_mut().selection.bg_fill = accent;
            ui.spacing_mut().slider_width = 100.0;
            if ui.add(egui::Slider::new(&mut v, 0.0..=100.0).show_value(false).trailing_fill(true)).changed() {
                self.set_volume(v);
            }
            ui.add_space(6.0);
            if let Some(behind) = &behind {
                ui.label(RichText::new(behind).size(12.0).color(Color32::WHITE));
            }
            let label = if behind.is_some() { "● VOLTAR AO VIVO" } else { "● AO VIVO" };
            let label = RichText::new(label).size(12.0).color(if live { accent } else { DIM });
            let r = ui.add(egui::Button::new(label).frame(false));
            if r.hovered() {
                hint = Some("Ir para o momento atual (R)");
            }
            if r.clicked() {
                self.go_live();
            }
            ui.min_rect().right()
        });
        let mut quality = None;
        let layout = Layout::right_to_left(Align::Center);
        let right = ui.scope_builder(UiBuilder::new().max_rect(inner.with_min_x(left.inner)).layout(layout), |ui| {
            // A lista abre na própria faixa; um menu ficaria atrás do player.
            if self.twitch_video.choosing {
                ui.visuals_mut().selection.bg_fill = Paint::of(twitch::PREFIX).fill;
                if ui.add(icon_button("✕")).clicked() {
                    self.twitch_video.choosing = false;
                }
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.spacing_mut().button_padding.x = 5.0;
                for (i, name) in names.iter().enumerate().rev() {
                    let text = RichText::new(short(name)).size(12.0);
                    if ui.selectable_label(current == Some(i), text).clicked() {
                        quality = Some(i);
                    }
                }
                return ui.min_rect().left();
            }
            let mut button = |ui: &mut Ui, icon: &str, text| {
                let r = ui.add(icon_button(icon));
                if r.hovered() {
                    hint = Some(text);
                }
                r
            };
            if button(ui, "⛶", "Tela cheia (F)").clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!is_fullscreen(&ctx)));
            }
            let theater = button(ui, "", "Modo teatro (T)");
            theater_icon(ui, theater.rect.center(), if self.cfg.theater { accent } else { Color32::WHITE });
            if theater.clicked() {
                self.toggle_theater(&ctx);
            }
            if button(ui, "💬", "Chat (C)").clicked() {
                self.toggle_chat(is_fullscreen(&ctx));
            }
            if let Some(name) = names.get(current.unwrap_or(0)) {
                let text = RichText::new(short(name)).size(13.0).color(Color32::WHITE);
                let r = ui.add(egui::Button::new(text).frame(false));
                if r.hovered() {
                    hint = Some("Resolução");
                }
                self.twitch_video.choosing = r.clicked();
            }
            ui.min_rect().left()
        });
        if let Some(text) = hint {
            let width = right.inner - left.inner - 20.0;
            clipped(ui, pos2(left.inner + 12.0, inner.center().y - 8.0), text, 12.0, DIM, width);
        }
        self.seek_bar(ui, bar.with_min_y(bar.top() + 4.0), true);
        if let Some(i) = quality {
            self.twitch_video.choosing = false;
            self.cfg.max_height = height(&names[i]);
            self.cfg.save();
            if let Some(e) = self.twitch_embed() {
                e.set_quality(i);
            }
        }
    }

    /// Cria, move e fecha os players conforme as abas, no fim de cada quadro.
    pub(super) fn sync_twitch(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let area = self.twitch_video.area.take();
        if area.is_none() {
            WATCHING.store(false, Ordering::Relaxed);
        }
        let wanted: Vec<String> = (0..self.tabs.len())
            .filter_map(|i| self.tab_player(i))
            .filter(|p| twitch::login(&p.slug).is_some() && p.retry_at.is_none() && !matches!(p.status, Status::Message(_)))
            .map(|p| p.slug.clone())
            .collect();
        let here = self.twitch_open().map(str::to_owned);
        // Trocar de live na mesma aba aproveita o player que já está aberto.
        if let Some(new) = here.as_ref().filter(|s| wanted.contains(s) && !self.twitch_video.open.contains_key(*s)) {
            let v = &mut self.twitch_video;
            let old = v.open.keys().find(|s| !wanted.contains(s)).cloned();
            if let Some(mut e) = old.and_then(|s| v.open.remove(&s)) {
                if e.switch(twitch::login(new).unwrap_or_default()) {
                    v.open.insert(new.clone(), e);
                }
            }
        }
        self.twitch_video.open.retain(|slug, _| wanted.contains(slug));
        if self.twitch_video.erasing.as_ref().is_some_and(|t| t.is_finished()) {
            self.twitch_video.erasing = None;
        }
        let erasing = self.twitch_video.erasing.is_some();
        if erasing {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        let sound = (self.cfg.volume, self.muted);

        // Só a aba à vista cria o player: a Twitch não toca escondida.
        if let (Some(slug), Some(_)) = (&here, area) {
            if !erasing && !self.twitch_video.open.contains_key(slug) && wanted.contains(slug) {
                let v = &mut self.twitch_video;
                let web = v.web.get_or_insert_with(webprofile::context);
                match Embed::new(web, frame, ctx, twitch::login(slug).unwrap_or_default(), sound) {
                    Ok(e) => drop(v.open.insert(slug.clone(), e)),
                    Err(e) => {
                        v.web = None;
                        if let Some(p) = &mut self.player {
                            super::retry(p, e);
                        }
                    }
                }
            }
        }
        let clicked = ctx.input(|i| i.pointer.any_pressed());
        let mut news = Vec::new();
        for (slug, e) in &mut self.twitch_video.open {
            let mine = here.as_ref() == Some(slug);
            e.set_sound(sound.0, sound.1);
            e.place(area.filter(|_| mine), ctx.pixels_per_point());
            // Um clique na nossa parte traz o teclado de volta, para dar para escrever.
            if mine && clicked {
                e.unfocus();
            }
            for event in e.poll() {
                news.push((slug.clone(), mine, event));
            }
        }
        for (slug, mine, event) in news {
            match event {
                Event::Offline => self.twitch_status(&slug, Status::Message("Canal offline".into())),
                Event::SignIn => self.twitch_window(webprofile::LOGIN),
                Event::Stuck => {
                    self.twitch_status(&slug, Status::Message("A live da Twitch não carregou".into()));
                }
                Event::Failed => {
                    self.twitch_status(&slug, Status::Message("Não consegui carregar o player da Twitch".into()));
                }
                Event::Time(t) if mine => {
                    if let Some(r) = self.player.as_mut().and_then(|p| p.rewind.as_mut()) {
                        r.pos = t;
                    }
                }
                Event::Ended if mine => self.go_live(),
                Event::Qualities(_, names) => {
                    // A preferência da pessoa vale assim que a lista chega.
                    let max = self.cfg.max_height;
                    let i = names.iter().position(|n| height(n) > 0 && height(n) <= max);
                    if let Some(e) = self.twitch_video.open.get_mut(&slug) {
                        if !std::mem::replace(&mut e.chosen, true) {
                            if let Some(i) = i {
                                e.set_quality(i);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        // Tocando ou pausado, conforme o player.
        if let Some(p) = &mut self.player {
            if let Some(e) = self.twitch_video.open.get(&p.slug) {
                if e.playing {
                    p.status = Status::Playing;
                    p.retries = 0;
                    p.paused_at = None;
                } else if matches!(p.status, Status::Playing) {
                    p.paused_at.get_or_insert_with(Instant::now);
                }
            }
        }
    }

    fn twitch_status(&mut self, slug: &str, status: Status) {
        let parked = self.tabs.iter_mut().filter_map(|t| t.player.as_mut());
        if let Some(p) = parked.chain(self.player.as_mut()).find(|p| p.slug == slug) {
            p.status = status;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_come_with_the_mouse() {
        let theater = Rect::from_min_size(pos2(0.0, 0.0), vec2(1580.0, 1040.0));
        assert!(calls(theater, pos2(800.0, 500.0)));
        let full = Rect::from_min_size(pos2(0.0, 0.0), vec2(1920.0, 1080.0));
        assert!(!calls(full, pos2(900.0, 500.0)));
        assert!(calls(full, pos2(900.0, 1070.0)) && calls(full, pos2(900.0, 10.0)));
        // No chat ao lado ou no outro monitor.
        assert!(!calls(theater, pos2(1700.0, 1030.0)) && !calls(full, pos2(2500.0, 1070.0)));
    }
}
