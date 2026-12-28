mod accounts;
mod chat_panel;
mod chat_settings;
mod corner;
mod opening;
mod rewind;
mod tabs;
mod twitch_video;
mod updater;

use crate::chat::Chat;
use crate::config::{Config, parse_slug};
use crate::mpv::{Event, Mpv, ProcAddress};
use crate::voice::Voice;
use crate::twitch;
use crate::net::{self, Followed, Hit, Live, Msg, Net, Variant};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Key, Margin, Pos2, Rect,
    RichText, Sense, TextureHandle, Ui, UiBuilder, Vec2, ViewportCommand, pos2, vec2,
};
pub use chat_panel::Reply;
use chat_panel::{Compose, Sticker};
use rewind::Rewind;
use tabs::Tab;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const GREEN: Color32 = Color32::from_rgb(83, 252, 24);
/// Roxo da Twitch: cheio, para botões, e claro, para linhas e textos.
const PURPLE: Color32 = Color32::from_rgb(145, 70, 255);
const LILAC: Color32 = Color32::from_rgb(169, 112, 255);
const BG: Color32 = Color32::from_rgb(14, 16, 15);
const PANEL: Color32 = Color32::from_rgb(20, 23, 21);
const HOVER: Color32 = Color32::from_rgb(32, 37, 34);
const TEXT: Color32 = Color32::from_rgb(236, 240, 237);
const DIM: Color32 = Color32::from_rgb(140, 150, 144);

const SIDEBAR: f32 = 250.0;
const REFRESH: Duration = Duration::from_secs(60);
/// Idade em que a prévia de uma live na tela é renovada.
const THUMB_AGE: Duration = Duration::from_secs(55);
const HIDE_CONTROLS: Duration = Duration::from_millis(2500);
const MAX_RETRIES: u32 = 5;

/// As cores do site de um canal.
#[derive(Clone, Copy)]
struct Paint {
    /// Detalhes: linhas, bolinhas, textos curtos.
    line: Color32,
    /// Fundo de botão, e a letra em cima dele.
    fill: Color32,
    ink: Color32,
    /// Nome do canal nas listas.
    name: Color32,
}

impl Paint {
    fn of(slug: &str) -> Self {
        match twitch::login(slug) {
            Some(_) => Self { line: LILAC, fill: PURPLE, ink: Color32::WHITE, name: Color32::from_rgb(203, 172, 255) },
            None => Self { line: GREEN, fill: GREEN, ink: BG, name: Color32::from_rgb(176, 247, 150) },
        }
    }
}

#[derive(Default)]
struct Channel {
    name: String,
    avatar: String,
    live: Option<Live>,
    checked: bool,
    error: Option<String>,
}

enum Status {
    Loading,
    Playing,
    Message(String),
}

struct Player {
    slug: String,
    live: Live,
    variants: Vec<Variant>,
    current: usize,
    status: Status,
    generation: u64,
    retries: u32,
    retry_at: Option<Instant>,
    paused_at: Option<Instant>,
    dvr: Option<net::Dvr>,
    /// `None` = no ao vivo.
    rewind: Option<Rewind>,
    opening: Option<opening::Opening>,
}

pub struct App {
    cfg: Config,
    net: Net,
    mpv: Mpv,
    get_proc: ProcAddress,
    tabs: Vec<Tab>,
    active: usize,
    /// Vídeos de abas fechadas, à espera de serem liberados.
    closing: Vec<Mpv>,
    tab_note: Option<(String, Instant)>,
    channels: HashMap<String, Channel>,
    images: HashMap<String, TextureHandle>,
    /// Quando cada foto ou prévia foi pedida pela última vez.
    asked: HashMap<String, Instant>,
    player: Option<Player>,
    chat: Option<Chat>,
    /// Em tela cheia o chat começa escondido.
    chat_fullscreen: bool,
    /// Emotes e selos já pedidos, para não baixar de novo.
    emotes: HashSet<String>,
    stickers: HashMap<String, Sticker>,
    compose: Compose,
    /// Ditado em andamento, no chat da live aberta.
    voice: Option<Voice>,
    /// O campo de mensagem estava com o foco no último quadro.
    typing: bool,
    generation: u64,
    /// Canais seguidos pelas contas, na ordem de cada site.
    followed: Vec<String>,
    /// A Kick manda os ao vivo primeiro? Se sim, dá para ler só o começo.
    live_first: bool,
    refreshes: u32,
    updater: updater::Updater,
    /// Seção aberta das configurações do chat.
    settings: Option<chat_settings::Section>,
    profile: chat_settings::Profile,
    /// O chat está numa janela só dele.
    popout: bool,
    /// Pedido das configurações para esconder o chat, feito no fim do quadro.
    hide_chat: bool,
    accounts: accounts::Accounts,
    twitch_video: twitch_video::TwitchVideo,
    corner: corner::Corner,
    #[cfg(feature = "ui-test")]
    script: Script,
    last_refresh: Instant,
    query: String,
    query_edited: Option<Instant>,
    /// Resultados da Kick e da Twitch, cada um quando chega.
    hits: [Option<Result<Vec<Hit>, String>>; 2],
    muted: bool,
    sidebar: bool,
    stats: bool,
    last_activity: Instant,
    awake: bool,
    title: String,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, start: Option<String>) -> Result<Self, String> {
        style(&cc.egui_ctx);
        let cfg = Config::load();
        let get_proc = cc.get_proc_address.clone().ok_or("OpenGL indisponível")?;
        let mpv = Mpv::new(&cc.egui_ctx, get_proc.clone(), cfg.volume)?;
        let mut app = Self {
            net: Net::new(cc.egui_ctx.clone()),
            mpv,
            get_proc,
            tabs: vec![Tab::default()],
            active: 0,
            closing: Vec::new(),
            tab_note: None,
            channels: HashMap::new(),
            images: HashMap::new(),
            asked: HashMap::new(),
            player: None,
            chat: None,
            chat_fullscreen: false,
            emotes: HashSet::new(),
            stickers: HashMap::new(),
            compose: Compose::default(),
            voice: None,
            typing: false,
            generation: 0,
            followed: Vec::new(),
            live_first: false,
            refreshes: 0,
            updater: updater::Updater::default(),
            settings: None,
            profile: Default::default(),
            popout: false,
            hide_chat: false,
            accounts: Default::default(),
            twitch_video: Default::default(),
            corner: Default::default(),
            #[cfg(feature = "ui-test")]
            script: Script::load(&cc.egui_ctx),
            last_refresh: Instant::now(),
            query: String::new(),
            query_edited: None,
            hits: [None, None],
            muted: false,
            sidebar: true,
            stats: false,
            last_activity: Instant::now(),
            awake: false,
            title: String::new(),
            cfg,
        };
        app.load_accounts();
        for slug in app.cfg.channels.clone() {
            app.net.profile(&slug);
        }
        app.net.check_update(true);
        app.refresh();
        if let Some(slug) = start {
            app.play(&slug);
        }
        Ok(app)
    }

    fn refresh(&mut self) {
        self.last_refresh = Instant::now();
        // De tempos em tempos relê tudo, para pegar canais recém-seguidos.
        let any = |on_twitch| self.followed.iter().any(|s| twitch::login(s).is_some() == on_twitch);
        let all = self.refreshes % 10 == 0;
        let full = !any(false) || !self.live_first || all;
        self.net.twitch_followed(!any(true) || all);
        self.refreshes += 1;
        // A cada três horas com o programa aberto.
        if self.refreshes % 180 == 0 {
            self.net.check_update(false);
        }
        self.net.followed(full);
        for slug in &self.cfg.channels {
            if !self.followed.contains(slug) {
                self.asked.insert(format!("t:{slug}"), Instant::now());
                self.net.live(slug);
            }
        }
        for i in 0..self.tabs.len() {
            if let Some(p) = self.tab_player(i) {
                self.net.live(&p.slug);
            }
        }
    }

    /// Já passou tempo bastante para pedir esta imagem (de novo)?
    fn due(&mut self, key: String) -> bool {
        let old = self.asked.get(&key).is_none_or(|t| t.elapsed() > THUMB_AGE);
        if old {
            self.asked.insert(key, Instant::now());
        }
        old
    }

    /// Seguidos + adicionados à mão, sem repetir.
    fn listed(&self) -> Vec<String> {
        let mut all = self.followed.clone();
        all.extend(self.cfg.channels.iter().filter(|c| !self.followed.contains(c)).cloned());
        all
    }

    /// `on_twitch` diz de qual site é a lista; a do outro não muda.
    fn receive_followed(&mut self, on_twitch: bool, full: bool, list: Vec<Followed>) {
        let seen: HashSet<String> = list.iter().map(|f| f.slug.clone()).collect();
        let other = |s: &String| twitch::login(s).is_some() != on_twitch;
        if full && on_twitch {
            self.followed.retain(other);
        } else if full {
            let first_offline = list.iter().position(|f| f.live.is_none()).unwrap_or(list.len());
            self.live_first = list[first_offline..].iter().all(|f| f.live.is_none());
            self.followed.retain(other);
        } else {
            for slug in self.followed.iter().filter(|s| !other(s) && !seen.contains(*s)) {
                if let Some(c) = self.channels.get_mut(slug) {
                    c.live = None;
                }
            }
        }
        self.merge_followed(list);
    }

    fn merge_followed(&mut self, list: Vec<Followed>) {
        for f in list {
            let ch = self.channels.entry(f.slug.clone()).or_default();
            if !f.name.is_empty() {
                ch.name = f.name;
            }
            if !f.avatar.is_empty() {
                ch.avatar = f.avatar;
            }
            ch.checked = true;
            ch.error = None;
            ch.live = f.live.map(|new| match ch.live.take() {
                Some(old) if new.title.is_empty() => {
                    Live { viewers: new.viewers, category: new.category, ..old }
                }
                _ => new,
            });
            if !self.followed.contains(&f.slug) {
                self.followed.push(f.slug);
            }
        }
    }

    fn add(&mut self, slug: &str) {
        if !self.listed().iter().any(|c| c == slug) {
            self.cfg.channels.push(slug.to_owned());
            self.cfg.save();
            self.net.profile(slug);
            self.net.live(slug);
        }
    }

    fn remove(&mut self, slug: &str) {
        self.cfg.channels.retain(|c| c != slug);
        self.channels.remove(slug);
        self.cfg.save();
    }

    fn name(&self, slug: &str) -> String {
        match self.channels.get(slug) {
            Some(c) if !c.name.is_empty() => c.name.clone(),
            _ => twitch::login(slug).unwrap_or(slug).to_owned(),
        }
    }

    fn play(&mut self, slug: &str) {
        self.generation += 1;
        let (retries, dvr, opening) = match self.player.take() {
            Some(p) if p.slug == slug => (p.retries, p.dvr, p.opening),
            _ => {
                self.mpv.stop();
                (0, None, None)
            }
        };
        self.mpv.set("pause", "no");
        // O vídeo da Twitch abre no player dela.
        if twitch::login(slug).is_none() {
            self.net.play(slug, self.generation);
        } else {
            self.net.twitch_recording(slug, self.generation);
            if !self.channels.get(slug).is_some_and(|c| c.live.is_some()) {
                self.net.live(slug);
            }
        }
        let live = self.channels.get(slug).and_then(|c| c.live.clone()).unwrap_or_default();
        self.player = Some(Player {
            slug: slug.to_owned(),
            live,
            variants: Vec::new(),
            current: 0,
            status: Status::Loading,
            generation: self.generation,
            retries,
            retry_at: None,
            paused_at: None,
            dvr,
            rewind: None,
            opening,
        });
        self.last_activity = Instant::now();
        self.sync_chat();
    }

    /// Mantém o chat ligado só enquanto há live e ele está habilitado.
    fn sync_chat(&mut self) {
        let want = self.player.as_ref().map(|p| p.slug.clone()).filter(|_| self.cfg.chat);
        if self.chat.as_ref().map(|c| &c.slug) != want.as_ref() {
            self.emotes.clear();
            self.stickers.clear();
            self.compose = Compose::default();
            if let Some(slug) = &want {
                self.net.emotes(slug);
            }
            self.chat = want.map(|slug| self.net.chat(&slug));
        }
    }

    fn chat_visible(&self, ctx: &egui::Context) -> bool {
        !self.popout && self.chat.is_some() && (self.chat_fullscreen || !is_fullscreen(ctx))
    }

    /// O chat numa janela separada, que acompanha a live aberta.
    fn chat_window(&mut self, ctx: &egui::Context) {
        let title = match &self.chat {
            Some(c) => format!("Chat de {} – Play Stream", self.name(&c.slug)),
            None => "Chat – Play Stream".into(),
        };
        static ICON: std::sync::OnceLock<std::sync::Arc<egui::IconData>> = std::sync::OnceLock::new();
        let window = egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size([self.cfg.chat_width, 640.0])
            .with_min_inner_size([280.0, 360.0])
            .with_icon(ICON.get_or_init(|| crate::icon().into()).clone());
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("chat separado"), window, |ui, _| {
            if ui.input(|i| i.viewport().close_requested()) {
                self.popout = false;
                self.settings = None;
            }
            let frame = Frame::new().fill(chat_panel::BG).inner_margin(Margin::symmetric(6, 10));
            egui::CentralPanel::default().frame(frame).show(ui, |ui| {
                if self.chat.is_some() {
                    self.chat_panel(ui);
                } else {
                    ui.centered_and_justified(|ui| ui.label(RichText::new("Abra uma live para ver o chat aqui").color(DIM)));
                }
            });
            open_links(ui.ctx());
        });
    }

    fn toggle_chat(&mut self, fullscreen: bool) {
        // Primeiro ele volta da janela separada.
        if std::mem::take(&mut self.popout) {
            self.chat_fullscreen = fullscreen;
            return;
        }
        if fullscreen {
            self.chat_fullscreen = !self.chat_fullscreen;
            if !self.chat_fullscreen {
                return;
            }
            self.cfg.chat = true;
        } else {
            self.cfg.chat = !self.cfg.chat;
        }
        self.cfg.save();
        self.sync_chat();
    }

    /// Live na janela toda com o chat ao lado; vale também para as próximas lives.
    fn toggle_theater(&mut self, ctx: &egui::Context) {
        let fullscreen = is_fullscreen(ctx);
        // Da tela cheia, vai sempre para o teatro.
        self.cfg.theater = fullscreen || !self.cfg.theater;
        if fullscreen {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
        if self.cfg.theater {
            self.cfg.chat = true;
        } else {
            self.sidebar = true;
        }
        self.cfg.save();
        self.sync_chat();
    }

    fn close_player(&mut self, ctx: &egui::Context) {
        self.mpv.stop();
        self.player = None;
        self.sync_chat();
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        self.refresh();
    }

    fn set_volume(&mut self, volume: f32) {
        self.cfg.volume = volume.clamp(0.0, 100.0);
        self.mpv.set("volume", &format!("{:.0}", self.cfg.volume));
        self.set_muted(false);
    }

    fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        self.mpv.set("mute", if muted { "yes" } else { "no" });
    }

    fn toggle_pause(&mut self) {
        if self.twitch_toggle() {
            return;
        }
        let Some(p) = &mut self.player else { return };
        match p.paused_at.take() {
            None => {
                p.paused_at = Some(Instant::now());
                self.mpv.set("pause", "yes");
            }
            Some(_) if p.rewind.is_some() => self.mpv.set("pause", "no"),
            // Pausa curta continua de onde parou; longa volta para o ao vivo.
            Some(t) if t.elapsed() < Duration::from_secs(10) => self.mpv.set("pause", "no"),
            Some(_) => {
                let slug = p.slug.clone();
                self.play(&slug);
            }
        }
    }

    fn receive(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.net.rx.try_recv() {
            let tab = self.owner(&msg);
            self.in_tab(tab, |app| app.handle(ctx, msg));
        }
    }

    fn handle(&mut self, ctx: &egui::Context, msg: Msg) {
        match msg {
            Msg::Profile { slug, name, avatar } => {
                let ch = self.channels.entry(slug).or_default();
                ch.name = name;
                ch.avatar = avatar;
            }
            Msg::FollowedPage { token, list } => {
                if self.net.token.as_ref() == Some(&token) {
                    self.merge_followed(list);
                }
            }
            Msg::Live { slug, live } => {
                // Pode ter sido removido enquanto a resposta vinha.
                let playing = (0..self.tabs.len())
                    .any(|i| self.tab_player(i).is_some_and(|p| p.slug == slug));
                if !playing && !self.listed().contains(&slug) {
                    return;
                }
                if let Ok(Some(l)) = &live {
                    if !l.thumbnail.is_empty() && self.player.is_none() {
                        self.net.image(format!("t:{slug}"), l.thumbnail.clone(), 640, 360);
                    }
                    let parked = self.tabs.iter_mut().filter_map(|t| t.player.as_mut());
                    for p in parked.chain(self.player.as_mut()).filter(|p| p.slug == slug) {
                        p.live = l.clone();
                    }
                }
                let ch = self.channels.entry(slug).or_default();
                ch.checked = true;
                match live {
                    Ok(l) => {
                        ch.live = l;
                        ch.error = None;
                    }
                    Err(e) => ch.error = Some(e),
                }
            }
            Msg::Play { generation, result } => {
                let max = self.cfg.max_height;
                let Some(p) = self.player.as_mut().filter(|p| p.generation == generation)
                else {
                    return;
                };
                match result {
                    Ok(Some((live, variants))) => {
                        p.current = net::pick(&variants, max).unwrap_or(0);
                        if p.rewind.is_none() {
                            self.mpv.load(&variants[p.current].url);
                        }
                        p.live = live;
                        p.variants = variants;
                    }
                    Ok(None) => p.status = Status::Message("Canal offline".into()),
                    Err(e) => retry(p, e),
                }
            }
            Msg::Dvr { generation, dvr } => {
                if let Some(p) = self.player.as_mut().filter(|p| p.generation == generation) {
                    p.dvr = Some(dvr);
                }
            }
            Msg::Twin { slug, url } => self.corner_found(&slug, &url),
            Msg::Release(release) => self.updater.found(release),
            Msg::Installer(result) => self.update_ready(ctx, result),
            Msg::Followed { .. } | Msg::TwitchFollowed { .. } | Msg::Me { .. } | Msg::TwitchCode { .. }
            | Msg::TwitchLogin(_) => self.account_message(ctx, msg),
            Msg::Search { query, twitch, hits } => {
                if query == self.query.trim() {
                    self.hits[usize::from(twitch)] = Some(hits);
                }
            }
            Msg::Identity { .. } | Msg::IdentitySaved { .. } | Msg::Muted { .. } | Msg::MuteDone { .. }
            | Msg::TwitchColor(_) => {
                self.profile_message(msg)
            }
            Msg::Chat { slug, mut event } => {
                let muted = |id| match twitch::login(&slug) {
                    Some(_) => self.cfg.twitch_muted.iter().any(|(m, _)| *m == id),
                    None => self.profile.is_muted(id),
                };
                match &mut event {
                    crate::chat::Event::Line(l) if muted(l.user_id) => return,
                    crate::chat::Event::History(lines) => lines.retain(|l| !muted(l.user_id)),
                    _ => {}
                }
                if let Some(chat) = self.chat.as_mut().filter(|c| c.slug == slug) {
                    chat.apply(event);
                }
            }
            Msg::Image { key, image } => {
                let tex = ctx.load_texture(&key, image, egui::TextureOptions::LINEAR);
                self.images.insert(key, tex);
            }
            // Pode ser de um chat que já foi fechado.
            Msg::Sticker { key, image, ends } => {
                if self.emotes.contains(&key) {
                    let texture = ctx.load_texture(&key, image, egui::TextureOptions::LINEAR);
                    self.stickers.insert(key, Sticker { texture, ends });
                }
            }
            Msg::Emotes { slug, sets } => {
                if self.chat.as_ref().is_some_and(|c| c.slug == slug) {
                    self.compose.emotes = sets;
                }
            }
            Msg::Voice { slug, result } => {
                self.voice = None;
                if self.chat.as_ref().is_some_and(|c| c.slug == slug) {
                    self.compose.spoken(result);
                }
            }
            Msg::Sent { slug, content, quick, result } => {
                // O clique num recente não muda a ordem: o próximo clique no
                // mesmo lugar tem de mandar o mesmo emote.
                if result.is_ok() && !quick {
                    self.cfg.used_emotes(crate::chat::emote_ids(&content));
                }
                if self.chat.as_ref().is_some_and(|c| c.slug == slug) {
                    self.compose.sent(result, quick);
                }
            }
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        self.tab_keys(ctx);
        // O Esc que sai do campo de mensagem não pode fechar também a live.
        if ctx.egui_wants_keyboard_input() || std::mem::take(&mut self.typing) {
            return;
        }
        let pressed = |k| ctx.input(|i| i.key_pressed(k) && !i.modifiers.any());
        let fullscreen = is_fullscreen(ctx);
        if pressed(Key::F5) {
            self.refresh();
        }
        if pressed(Key::B) {
            if self.cfg.theater && self.player.is_some() {
                self.toggle_theater(ctx);
            } else {
                self.sidebar = !self.sidebar;
            }
        }
        if self.player.is_none() {
            return;
        }
        // Com um menu aberto, o Esc é só dele.
        if pressed(Key::Escape) && !egui::Popup::is_any_open(ctx) {
            if fullscreen {
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
            } else {
                self.leave(ctx);
                return;
            }
        }
        if pressed(Key::F) {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!fullscreen));
        }
        if pressed(Key::T) {
            self.toggle_theater(ctx);
        }
        if pressed(Key::C) {
            self.toggle_chat(fullscreen);
        }
        if pressed(Key::Space) {
            self.toggle_pause();
        }
        if pressed(Key::M) {
            self.set_muted(!self.muted);
        }
        if pressed(Key::I) {
            self.stats = !self.stats;
        }
        if pressed(Key::R) {
            self.go_live();
        }
        let step = if pressed(Key::ArrowUp) { 5.0 } else { 0.0 }
            - if pressed(Key::ArrowDown) { 5.0 } else { 0.0 };
        if pressed(Key::ArrowLeft) {
            self.skip(false);
        }
        if pressed(Key::ArrowRight) {
            self.skip(true);
        }
        if step != 0.0 {
            self.set_volume(self.cfg.volume + step);
            self.last_activity = Instant::now();
        }
    }

    /// Guarda como a janela está, para reabrir igual. Tela cheia e minimizada
    /// não contam: vale o estado de antes.
    fn remember_window(&mut self, ctx: &egui::Context) {
        let (maximized, size) = ctx.input(|i| {
            let v = i.viewport();
            if v.fullscreen == Some(true) || v.minimized == Some(true) {
                return (None, None);
            }
            (v.maximized, v.inner_rect.map(|r| r.size()))
        });
        let Some(maximized) = maximized else { return };
        if let Some(size) = size.filter(|s| !maximized && s.x > 0.0 && s.y > 0.0) {
            self.cfg.window = size.into();
        }
        if maximized != self.cfg.maximized {
            self.cfg.maximized = maximized;
            self.cfg.save();
        }
    }

    /// Andamento do vídeo de uma aba.
    fn tick(&mut self, ctx: &egui::Context) {
        for ev in self.mpv.poll() {
            let Some(p) = &mut self.player else { continue };
            if twitch::login(&p.slug).is_some() {
                self.corner_event(&ev);
                continue;
            }
            match ev {
                Event::Playing => {
                    p.status = Status::Playing;
                    p.retries = 0;
                    self.last_activity = Instant::now();
                    self.recording_playing();
                }
                Event::Ended | Event::Failed => {
                    if !self.recording_ended(matches!(ev, Event::Failed)) {
                        retry(self.player.as_mut().unwrap(), "o vídeo parou".into());
                    }
                }
            }
        }
        self.track_recording();
        if let Some(at) = self.player.as_ref().and_then(|p| p.retry_at) {
            let now = Instant::now();
            if now >= at {
                let slug = self.player.as_ref().unwrap().slug.clone();
                self.play(&slug);
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
    }

    /// Reabre a live no ponto mais recente.
    fn go_live(&mut self) {
        if let Some(p) = &mut self.player {
            p.retries = 0;
            let slug = p.slug.clone();
            self.twitch_go_live(&slug);
            self.play(&slug);
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.add_space(2.0);
        let edit = egui::TextEdit::singleline(&mut self.query)
            .hint_text("Buscar ou adicionar canal")
            .margin(Margin::symmetric(10, 8))
            .desired_width(f32::INFINITY);
        let r = ui.add(edit);
        if r.changed() {
            self.query_edited = Some(Instant::now());
            self.hits = [None, None];
        }
        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            if let Some(slug) = parse_slug(&self.query) {
                let slug = self.best_match(slug);
                self.open_from_search(&slug);
            }
        }
        // Espera a digitação parar antes de buscar.
        if let Some(t) = self.query_edited {
            let wait = Duration::from_millis(400);
            if t.elapsed() >= wait {
                self.query_edited = None;
                if self.query.trim().chars().count() >= 2 {
                    self.net.search(self.query.trim());
                }
            } else {
                ui.ctx().request_repaint_after(wait - t.elapsed());
            }
        }
        ui.add_space(8.0);
        egui::Panel::bottom("conta")
            .show_separator_line(false)
            .frame(Frame::new().inner_margin(Margin { top: 8, ..Margin::ZERO }))
            .show(ui, |ui| self.account(ui));
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            if self.query.trim().is_empty() {
                self.channel_list(ui);
            } else {
                self.search_results(ui);
            }
        });
    }

    fn open_from_search(&mut self, slug: &str) {
        self.query.clear();
        self.query_edited = None;
        self.hits = [None, None];
        self.add(slug);
        self.open_from(slug, None);
    }

    /// O que o Enter abre: um endereço vale como está; um nome é procurado
    /// primeiro na Kick e depois na Twitch.
    fn best_match(&self, slug: String) -> String {
        let on_twitch = format!("{}{slug}", twitch::PREFIX);
        let has = |i: usize, slug: &str| matches!(&self.hits[i], Some(Ok(h)) if h.iter().any(|h| h.slug == slug));
        let other_site = matches!(&self.hits[0], Some(Ok(_))) && !has(0, &slug) && has(1, &on_twitch);
        if other_site { on_twitch } else { slug }
    }

    fn search_results(&mut self, ui: &mut Ui) {
        let mut chosen = None;
        for (site, hits) in [("Kick", &self.hits[0]), ("Twitch", &self.hits[1])] {
            let color = if site == "Kick" { GREEN } else { LILAC };
            ui.label(RichText::new(site).size(12.0).strong().color(color));
            let note = match hits {
                None => "Buscando…",
                Some(Err(e)) => e,
                Some(Ok(hits)) if hits.is_empty() => "Nenhum canal encontrado",
                Some(Ok(_)) => "",
            };
            if !note.is_empty() {
                ui.label(RichText::new(note).color(DIM));
            }
            for h in hits.iter().flatten().flatten() {
                let (rect, r) = ui.push_id(&h.slug, |ui| row(ui, 34.0, false)).inner;
                let dot = if h.live { color } else { HOVER };
                ui.painter().circle_filled(rect.left_center() + vec2(14.0, 0.0), 4.0, dot);
                let pos = rect.left_center() + vec2(28.0, -9.0);
                let name = if h.name.is_empty() { twitch::login(&h.slug).unwrap_or(&h.slug) } else { &h.name };
                clipped(ui, pos, name, 14.0, TEXT, rect.right() - pos.x - 8.0);
                if r.clicked() {
                    chosen = Some(h.slug.clone());
                }
            }
            ui.add_space(8.0);
        }
        if let Some(slug) = chosen {
            self.open_from_search(&slug);
        }
    }

    fn channel_list(&mut self, ui: &mut Ui) {
        // Ao vivo primeiro, por público; offline na ordem em que foi adicionado.
        let mut order = self.listed();
        order.sort_by_key(|s| {
            let live = self.channels.get(s).and_then(|c| c.live.as_ref());
            std::cmp::Reverse(live.map(|l| l.viewers + 1))
        });
        let playing = self.player.as_ref().map(|p| p.slug.clone());
        let (mut open, mut tab, mut remove) = (None, None, None);
        let mut photos = Vec::new();
        let mut fold = None;
        // Ao vivo na Kick, ao vivo na Twitch e, no fim, os offline na mesma ordem.
        let group = |s: &String| match self.channels.get(s).is_some_and(|c| c.live.is_some()) {
            true => usize::from(twitch::login(s).is_some()),
            false => SITES.len(),
        };
        let mut groups: [Vec<&String>; 3] = Default::default();
        for slug in &order {
            groups[group(slug)].push(slug);
        }
        groups[2].sort_by_key(|s| twitch::login(s).is_some());
        for (i, mine) in groups.into_iter().enumerate() {
            let (site, color) = SITES.get(i).copied().unwrap_or(("Offline", DIM));
            if mine.is_empty() {
                continue;
            }
            if site_header(ui, site, color, self.cfg.folded[i]) {
                fold = Some(i);
            }
            if self.cfg.folded[i] {
                continue;
            }
            for slug in mine {
                let empty = Channel::default();
                let ch = self.channels.get(slug).unwrap_or(&empty);
                // Id pelo canal: a lista se reordena, e o clique não pode cair em outro.
                let selected = playing.as_deref() == Some(slug);
                let (rect, r) = ui.push_id(slug, |ui| row(ui, 48.0, selected)).inner;
                let live = ch.live.as_ref();
                let paint = Paint::of(slug);
                let color = if live.is_some() { paint.name } else { paint.name.lerp_to_gamma(PANEL, 0.5) };
                let av = Rect::from_center_size(rect.left_center() + vec2(26.0, 0.0), Vec2::splat(34.0));
                match self.images.get(&format!("a:{slug}")) {
                    Some(t) => {
                        let tint = if live.is_some() { Color32::WHITE } else { Color32::from_gray(110) };
                        egui::Image::from_texture(t).corner_radius(17).tint(tint).paint_at(ui, av);
                    }
                    None => {
                        ui.painter().circle_filled(av.center(), 17.0, HOVER);
                        if !ch.avatar.is_empty() && ui.is_rect_visible(rect) {
                            photos.push((format!("a:{slug}"), ch.avatar.clone()));
                        }
                    }
                }
                if live.is_some() {
                    let c = av.right_bottom() - vec2(4.0, 4.0);
                    ui.painter().circle_filled(c, 6.0, PANEL);
                    ui.painter().circle_filled(c, 4.0, paint.line);
                }
                let hovered = ui.rect_contains_pointer(rect);
                let x = av.right() + 10.0;
                let mut right = rect.right() - 10.0;
                let removable = !self.followed.contains(slug);
                if hovered && removable {
                    let b = Rect::from_center_size(pos2(rect.right() - 18.0, rect.center().y), Vec2::splat(24.0));
                    let rb = ui.interact(b, ui.scope_id().with(("x", slug)), Sense::click());
                    let c = if rb.hovered() { TEXT } else { DIM };
                    ui.painter().text(b.center(), Align2::CENTER_CENTER, "✕", FontId::proportional(13.0), c);
                    if rb.on_hover_text("Tirar da lista").clicked() {
                        remove = Some(slug.clone());
                    }
                    right = b.left() - 4.0;
                } else if let Some(l) = live {
                    let g = ui.painter().text(
                        pos2(right, rect.top() + 9.0), Align2::RIGHT_TOP, viewers(l.viewers),
                        FontId::proportional(12.0), DIM,
                    );
                    right = g.left() - 6.0;
                }
                let sub = match (live, &ch.error) {
                    (Some(l), _) => l.category.as_str(),
                    (None, Some(e)) => e,
                    (None, None) if !ch.checked => "…",
                    _ => "offline",
                };
                clipped(ui, pos2(x, rect.top() + 7.0), &self.name(slug), 14.0, color, right - x);
                let sub_w = if hovered && removable { right } else { rect.right() - 10.0 } - x;
                clipped(ui, pos2(x, rect.top() + 26.0), sub, 12.0, DIM, sub_w);
                if new_tab(ui, &r) {
                    tab = Some(slug.clone());
                } else if r.clicked() && remove.is_none() {
                    open = Some((slug.clone(), Rect::from_center_size(av.center(), vec2(48.0, 27.0))));
                }
            }
            ui.add_space(10.0);
        }
        if let Some(i) = fold {
            self.cfg.folded[i] = !self.cfg.folded[i];
            self.cfg.save();
        }
        for (key, url) in photos {
            if self.due(key.clone()) {
                self.net.avatar(key, url);
            }
        }
        if let Some(slug) = remove {
            self.remove(&slug);
        } else if let Some(slug) = tab {
            self.open_tab(&slug, ui.ctx());
        } else if let Some((slug, from)) = open {
            self.open_from(&slug, Some(from));
        }
    }

    fn home(&mut self, ui: &mut Ui) {
        let mut live: Vec<(String, Live)> = self
            .listed()
            .into_iter()
            .filter_map(|s| {
                let live = self.channels.get(&s)?.live.clone()?;
                Some((s, live))
            })
            .collect();
        live.sort_by_key(|(_, l)| std::cmp::Reverse(l.viewers));
        if live.is_empty() {
            let known = |s: &String| self.channels.get(s).is_some_and(|c| c.checked);
            let all = self.listed();
            let msg = if all.is_empty() && self.net.token.is_none() && self.net.twitch.is_none() {
                "Entre na Kick ou na Twitch, ou busque um canal ao lado"
            } else if all.is_empty() && self.refreshes > 1 {
                "Você ainda não segue nenhum canal"
            } else if !all.is_empty() && all.iter().all(known) {
                "Ninguém ao vivo agora"
            } else {
                "Vendo quem está ao vivo…"
            };
            ui.painter().text(
                ui.max_rect().center(), Align2::CENTER_CENTER, msg, FontId::proportional(18.0), DIM,
            );
            return;
        }
        let (mut open, mut tab) = (None, None);
        let mut seen = Vec::new();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let gap = 18.0;
            let width = ui.available_width();
            let cols = ((width + gap) / (300.0 + gap)).floor().max(1.0);
            let w = ((width - gap * (cols - 1.0)) / cols).min(460.0);
            let size = vec2(w, w * 9.0 / 16.0 + 58.0);
            ui.spacing_mut().item_spacing = Vec2::splat(gap);
            for (i, (site, color)) in SITES.into_iter().enumerate() {
                let mine: Vec<_> = live.iter().filter(|(s, _)| twitch::login(s).is_some() == (i == 1)).collect();
                if mine.is_empty() {
                    continue;
                }
                ui.label(RichText::new(site).size(18.0).strong().color(color));
                ui.horizontal_wrapped(|ui| {
                    for (slug, l) in mine {
                        let (rect, r) = ui.allocate_exact_size(size, Sense::click());
                        if !ui.is_rect_visible(rect) {
                            continue;
                        }
                        seen.push(slug.clone());
                        let paint = Paint::of(slug);
                        let thumb = Rect::from_min_size(rect.min, vec2(w, w * 9.0 / 16.0));
                        ui.painter().rect_filled(thumb, 10.0, HOVER);
                        if let Some(t) = self.images.get(&format!("t:{slug}")) {
                            egui::Image::from_texture(t).corner_radius(10).paint_at(ui, thumb);
                        } else if let Some(t) = self.images.get(&format!("a:{slug}")) {
                            // A foto do canal segura o lugar enquanto a prévia não chega.
                            let r = Rect::from_center_size(thumb.center(), Vec2::splat(64.0));
                            egui::Image::from_texture(t).corner_radius(32).paint_at(ui, r);
                        }
                        if r.hovered() {
                            ui.painter().rect_stroke(
                                thumb, 10.0, egui::Stroke::new(2.0, paint.line), egui::StrokeKind::Inside,
                            );
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                        let badge = ui.painter().layout_no_wrap(
                            viewers(l.viewers), FontId::proportional(12.0), Color32::WHITE,
                        );
                        let b = Rect::from_min_size(
                            thumb.left_bottom() + vec2(8.0, -28.0), badge.size() + vec2(22.0, 6.0),
                        );
                        ui.painter().rect_filled(b, 5.0, Color32::from_black_alpha(190));
                        ui.painter().circle_filled(b.left_center() + vec2(9.0, 0.0), 3.0, paint.line);
                        ui.painter().galley(b.min + vec2(16.0, 3.0), badge, Color32::WHITE);
                        let y = thumb.bottom() + 8.0;
                        clipped(ui, pos2(rect.left(), y), &l.title, 15.0, TEXT, w);
                        let used = clipped(ui, pos2(rect.left(), y + 21.0), &self.name(slug), 13.0, paint.name, w);
                        let sub = format!("  ·  {}", l.category);
                        clipped(ui, pos2(rect.left() + used, y + 21.0), &sub, 13.0, DIM, w - used);
                        if new_tab(ui, &r) {
                            tab = Some(slug.clone());
                        } else if r.clicked() {
                            open = Some((slug.clone(), thumb));
                        }
                    }
                });
            }
        });
        // Só o que está na tela é baixado, e renovado a cada minuto.
        for slug in seen {
            if self.due(format!("t:{slug}")) {
                self.net.live(&slug);
            }
        }
        if let Some(slug) = tab {
            self.open_tab(&slug, ui.ctx());
        } else if let Some((slug, from)) = open {
            self.open_from(&slug, Some(from));
        }
    }

    fn player(&mut self, ui: &mut Ui) {
        if self.player.as_ref().is_some_and(|p| twitch::login(&p.slug).is_some()) {
            return self.twitch_player(ui);
        }
        let ctx = ui.ctx().clone();
        let rect = ui.max_rect();
        let video = ui.allocate_rect(rect, Sense::click());
        ui.painter().add(self.mpv.shape(rect));
        self.cover(ui, rect);

        if video.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!is_fullscreen(&ctx)));
        }
        let hovering = ui.rect_contains_pointer(rect);
        if ctx.input(|i| i.pointer.delta() != Vec2::ZERO || i.pointer.any_down()) {
            self.last_activity = Instant::now();
        }
        if hovering {
            let wheel = ctx.input(|i| i.smooth_scroll_delta().y);
            if wheel != 0.0 {
                self.set_volume(self.cfg.volume + wheel * 0.1);
                self.last_activity = Instant::now();
            }
        }

        let Some(p) = &self.player else { return };
        let accent = Paint::of(&p.slug).line;
        let mut resume = false;
        match &p.status {
            Status::Loading => {
                let r = Rect::from_center_size(rect.center(), Vec2::splat(36.0));
                egui::Spinner::new().size(36.0).color(accent).paint_at(ui, r);
            }
            Status::Message(m) => {
                ui.painter().text(
                    rect.center() - vec2(0.0, 22.0), Align2::CENTER_CENTER, m,
                    FontId::proportional(18.0), TEXT,
                );
                let b = Rect::from_center_size(rect.center() + vec2(0.0, 18.0), vec2(150.0, 32.0));
                resume = ui.put(b, egui::Button::new("Tentar de novo")).clicked();
            }
            Status::Playing => {}
        }
        let playing = matches!(p.status, Status::Playing);

        if self.stats {
            let get = |k| self.mpv.get(k).unwrap_or_else(|| "–".into());
            let cache: f32 = get("demuxer-cache-duration").parse().unwrap_or(0.0);
            let s = format!(
                "{}x{} @ {} fps\ndecodificação: {}\nquadros perdidos: {}\nbuffer: {cache:.1} s",
                get("width"), get("height"), get("container-fps"), get("hwdec-current"),
                get("frame-drop-count"),
            );
            #[cfg(feature = "ui-test")]
            let s = format!("{s}\nsom: {} faixa {}", get("audio-codec-name"), get("aid"));
            let g = ui.painter().layout_no_wrap(s, FontId::monospace(12.0), TEXT);
            let at = rect.min + vec2(12.0, 64.0);
            let bg = Rect::from_min_size(at, g.size()).expand(8.0);
            ui.painter().rect_filled(bg, 6.0, Color32::from_black_alpha(180));
            ui.painter().galley(at, g, TEXT);
        }

        let idle = self.last_activity.elapsed();
        let keep = !playing || p.paused_at.is_some() || egui::Popup::is_any_open(&ctx);
        if keep || idle < HIDE_CONTROLS {
            if !keep {
                ctx.request_repaint_after(HIDE_CONTROLS - idle);
            }
            self.controls(ui, rect);
        } else if hovering {
            ctx.set_cursor_icon(CursorIcon::None);
        }
        if resume {
            self.go_live();
        }
    }

    fn controls(&mut self, ui: &mut Ui, rect: Rect) {
        let ctx = ui.ctx().clone();
        let Some(p) = &self.player else { return };
        let accent = Paint::of(&p.slug).line;
        let paused = p.paused_at.is_some();
        let behind = p.behind();
        let live = !paused && behind.is_none() && matches!(p.status, Status::Playing);
        let top = Rect::from_min_size(rect.min, vec2(rect.width(), 54.0));
        let bar = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 52.0), rect.max);
        gradient(ui, top.with_max_y(top.max.y + 26.0), true);
        gradient(ui, bar.with_min_y(bar.min.y - 26.0), false);

        let name = self.name(&p.slug);
        let head = format!("{name}  ·  {}  ·  {}", viewers(p.live.viewers), p.live.category);
        let left = rect.left() + 52.0;
        let width = rect.right() - left - 112.0;
        clipped(ui, pos2(left, top.top() + 9.0), &p.live.title, 15.0, Color32::WHITE, width);
        clipped(ui, pos2(left, top.top() + 30.0), &head, 12.0, Color32::from_gray(200), width);

        let qualities: Vec<(String, u32)> =
            p.variants.iter().map(|v| (v.name.clone(), v.height)).collect();
        let current = p.current;

        // Painel transparente por cima do vídeo, sem interceptar o resto dele.
        let back = Rect::from_center_size(pos2(rect.left() + 28.0, top.center().y), Vec2::splat(34.0));
        if ui.put(back, icon_button("⏴")).on_hover_text("Voltar (Esc)").clicked() {
            self.leave(&ctx);
            return;
        }
        let slug = self.player.as_ref().map(|p| p.slug.clone()).unwrap_or_default();
        self.follow_button(ui, top, &slug);

        self.seek_bar(ui, bar, false);
        let mut quality = None;
        let inner = bar.shrink2(vec2(12.0, 8.0));
        let left_ui = UiBuilder::new().max_rect(inner)
            .layout(egui::Layout::left_to_right(egui::Align::Center));
        ui.scope_builder(left_ui, |ui| {
            let (icon, tip) = if paused { ("▶", "Continuar") } else { ("⏸", "Pausar") };
            if ui.add(icon_button(icon)).on_hover_text(format!("{tip} (espaço)")).clicked() {
                self.toggle_pause();
            }
            let icon = if self.muted || self.cfg.volume < 1.0 { "🔇" } else { "🔊" };
            if ui.add(icon_button(icon)).on_hover_text("Mudo (M)").clicked() {
                self.set_muted(!self.muted);
            }
            let mut v = if self.muted { 0.0 } else { self.cfg.volume };
            ui.spacing_mut().slider_width = 110.0;
            let slider = egui::Slider::new(&mut v, 0.0..=100.0).show_value(false).trailing_fill(true);
            if ui.add(slider).changed() {
                self.set_volume(v);
            }
            ui.add_space(8.0);
            if let Some(behind) = &behind {
                ui.label(RichText::new(behind).size(12.0).color(Color32::WHITE));
            }
            let label = if behind.is_some() { "● VOLTAR AO VIVO" } else { "● AO VIVO" };
            let label = RichText::new(label).size(12.0).color(if live { accent } else { DIM });
            if ui.add(egui::Button::new(label).frame(false))
                .on_hover_text("Ir para o momento atual (R)").clicked()
            {
                self.go_live();
            }
        });
        let right_ui = UiBuilder::new().max_rect(inner)
            .layout(egui::Layout::right_to_left(egui::Align::Center));
        ui.scope_builder(right_ui, |ui| {
            if ui.add(icon_button("⛶")).on_hover_text("Tela cheia (F)").clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!is_fullscreen(&ctx)));
            }
            let theater = ui.add(icon_button("")).on_hover_text("Modo teatro (T)");
            let color = if self.cfg.theater { accent } else { Color32::WHITE };
            theater_icon(ui, theater.rect.center(), color);
            if theater.clicked() {
                self.toggle_theater(&ctx);
            }
            if ui.add(icon_button("💬")).on_hover_text("Chat (C)").clicked() {
                self.toggle_chat(is_fullscreen(&ctx));
            }
            if let Some((name, _)) = qualities.get(current) {
                ui.menu_button(RichText::new(name).size(13.0).color(Color32::WHITE), |ui| {
                    for (i, (name, height)) in qualities.iter().enumerate() {
                        if ui.selectable_label(i == current, name).clicked() {
                            // A primeira é "a melhor que houver", em qualquer canal.
                            quality = Some(if i == 0 { 0 } else { *height });
                            ui.close();
                        }
                    }
                });
            }
        });
        if let Some(h) = quality {
            self.cfg.max_height = h;
            self.cfg.save();
            let at = self.player.as_mut().and_then(|p| {
                p.current = net::pick(&p.variants, h).unwrap_or(0);
                p.rewind.as_ref().map(|r| r.pos)
            });
            match at {
                Some(at) => self.load_recording(at),
                None => self.go_live(),
            }
        }
    }
}

fn retry(p: &mut Player, reason: String) {
    if p.retries < MAX_RETRIES {
        p.retries += 1;
        p.status = Status::Loading;
        p.retry_at = Some(Instant::now() + Duration::from_secs(u64::from(p.retries)));
    } else {
        p.status = Status::Message(format!("Não deu para abrir: {reason}"));
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.receive(ctx);
        self.poll_login(ctx);
        self.poll_follow(ctx);
        self.remember_window(ctx);
        self.save_profile(ctx, false);
        for i in 0..self.tabs.len() {
            self.in_tab(i, |app| app.tick(ctx));
        }
        if self.last_refresh.elapsed() >= REFRESH {
            self.refresh();
        }
        ctx.request_repaint_after(REFRESH.saturating_sub(self.last_refresh.elapsed()));
        self.keys(ctx);
        // O microfone nunca fica ligado sem o botão dele à vista.
        if let Some(v) = &self.voice {
            let here = self.chat.as_ref().is_some_and(|c| c.slug == v.slug);
            let shown = here && self.chat.as_ref().is_some_and(|c| self.net.logged(&c.slug)) && (self.popout || self.chat_visible(ctx));
            if !shown && !v.thinking() {
                self.voice = None;
            }
        }

        let watching = self.player.as_ref()
            .is_some_and(|p| matches!(p.status, Status::Playing) && p.paused_at.is_none());
        if watching != self.awake {
            self.awake = watching;
            keep_awake(watching);
        }
        let title = match &self.player {
            Some(p) => format!("{} – Play Stream", self.name(&p.slug)),
            None => "Play Stream".into(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        #[cfg(feature = "ui-test")]
        {
            self.script.frames += 1;
            if self.script.frames % 100 == 0 {
                use std::io::Write as _;
                let mut log = std::fs::File::options().create(true).append(true).open("som.txt").unwrap();
                let current = self.active;
                for i in 0..self.tabs.len() {
                    self.in_tab(i, |app| {
                        let get = |k| app.mpv.get(k).unwrap_or_default();
                        let slug = app.player.as_ref().map_or("início", |p| &p.slug);
                        let _ = write!(log, "{}{slug} mudo={} perdidos={}/{}  ", if i == current { "*" } else { "" },
                            get("mute").as_str().to_owned() + " tempo=" + &get("time-pos") + " fim=" + &get("duration"), get("frame-drop-count"), get("decoder-frame-drop-count"));
                    });
                }
                let _ = writeln!(log);
            }
        }
        let window = ui.max_rect();
        // Enquanto a prévia cresce, o início continua por baixo dela.
        let watching = self.player.is_some() && !self.growing_over_home();
        let theater = self.cfg.theater && watching;
        if self.sidebar && !theater && !is_fullscreen(ui.ctx()) {
            egui::Panel::left("canais")
                .exact_size(SIDEBAR)
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::new().fill(PANEL).inner_margin(10))
                .show(ui, |ui| self.sidebar(ui));
        }
        if !is_fullscreen(ui.ctx()) {
            self.tab_bar(ui);
        }
        self.release_closed(ui);
        if watching && self.chat_visible(ui.ctx()) {
            let opacity = self.chat_opacity(ui.ctx());
            egui::Panel::right("chat")
                .exact_size(self.cfg.chat_width)
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::new().fill(chat_panel::BG).inner_margin(Margin::symmetric(6, 10)))
                .show(ui, |ui| {
                    ui.multiply_opacity(opacity);
                    self.chat_panel(ui);
                });
        }
        let back = if watching {
            Frame::new().fill(Color32::BLACK)
        } else {
            Frame::new().fill(BG).inner_margin(22)
        };
        egui::CentralPanel::default().frame(back).show(ui, |ui| {
            if watching { self.player(ui) } else { self.home(ui) }
        });
        self.grow(ui.ctx(), window);
        if self.popout {
            self.chat_window(ui.ctx());
        }
        if std::mem::take(&mut self.hide_chat) {
            let fullscreen = is_fullscreen(ui.ctx());
            self.toggle_chat(fullscreen);
        }
        self.sync_twitch(ui.ctx(), frame);
        self.sync_corner(ui.ctx());
        open_links(ui.ctx());
    }

    #[cfg(feature = "ui-test")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.script.run(ctx, raw);
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.cfg.save();
        self.end_login();
        let parked = self.tabs.iter().filter_map(|t| t.mpv.as_ref());
        for mpv in parked.chain(&self.closing).chain([&self.mpv]) {
            mpv.shutdown(gl);
        }
    }
}

/// Abre no navegador padrão os links clicados neste quadro.
fn open_links(ctx: &egui::Context) {
    let mut urls = Vec::new();
    ctx.output_mut(|o| o.commands.retain(|c| match c {
        egui::OutputCommand::OpenUrl(open) => {
            urls.push(open.url.clone());
            false
        }
        _ => true,
    }));
    for url in urls {
        // Sem esperar: o Windows pode demorar para abrir o navegador.
        std::thread::spawn(move || open_link(&url));
    }
}

fn open_link(url: &str) -> bool {
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            window: isize, verb: *const u16, file: *const u16, args: *const u16, dir: *const u16, show: i32,
        ) -> isize;
    }
    // Só páginas: o mesmo comando abriria também um programa.
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return false;
    }
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, file) = (wide("open"), wide(url));
    // SAFETY: textos terminados em zero, vivos durante a chamada.
    unsafe { ShellExecuteW(0, verb.as_ptr(), file.as_ptr(), std::ptr::null(), std::ptr::null(), 1) > 32 }
}

fn is_fullscreen(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
}

/// Botão do meio ou Ctrl + clique, como no navegador.
fn new_tab(ui: &Ui, r: &egui::Response) -> bool {
    r.middle_clicked() || (r.clicked() && ui.input(|i| i.modifiers.command))
}

/// Os sites, na ordem em que aparecem nas listas.
const SITES: [(&str, Color32); 2] = [("Kick", GREEN), ("Twitch", LILAC)];

/// Título de um grupo na lateral; o clique recolhe ou abre os canais dele.
fn site_header(ui: &mut Ui, site: &str, color: Color32, folded: bool) -> bool {
    let (rect, r) = ui.push_id(site, |ui| row(ui, 26.0, false)).inner;
    clipped(ui, rect.left_top() + vec2(9.0, 5.0), site, 13.0, color, rect.width());
    let c = rect.right_center() - vec2(16.0, 0.0);
    let tip = if folded { vec2(3.0, 0.0) } else { vec2(0.0, 3.0) };
    let side = vec2(tip.y, tip.x) * 1.4;
    ui.painter().line(vec![c - side - tip * 0.5, c + tip, c + side - tip * 0.5], egui::Stroke::new(1.5, DIM));
    r.on_hover_text(if folded { "Mostrar" } else { "Recolher" }).clicked()
}

fn row(ui: &mut Ui, height: f32, selected: bool) -> (Rect, egui::Response) {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    if selected || ui.rect_contains_pointer(rect) {
        ui.painter().rect_filled(rect, 8.0, HOVER);
    }
    (rect, r)
}

/// Uma linha de texto, cortada com "…" em `width`; devolve quanto ela ocupou.
fn clipped(ui: &Ui, pos: Pos2, text: &str, size: f32, color: Color32, width: f32) -> f32 {
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(), FontId::proportional(size), color,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    let galley = ui.painter().layout_job(job);
    let used = galley.size().x;
    ui.painter().galley(pos, galley, color);
    used
}

fn icon_button(icon: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(icon).size(18.0).color(Color32::WHITE))
        .frame(false)
        .min_size(Vec2::splat(34.0))
}

/// Uma tela com a coluna do chat preenchida.
fn theater_icon(ui: &Ui, center: Pos2, color: Color32) {
    let r = Rect::from_center_size(center, vec2(20.0, 14.0));
    ui.painter().rect_stroke(r, 2.0, egui::Stroke::new(1.8, color), egui::StrokeKind::Inside);
    ui.painter().rect_filled(r.with_min_x(r.right() - 7.0), 2.0, color);
}

fn gradient(ui: &Ui, rect: Rect, dark_top: bool) {
    let (dark, clear) = (Color32::from_black_alpha(200), Color32::TRANSPARENT);
    let (t, b) = if dark_top { (dark, clear) } else { (clear, dark) };
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), t);
    mesh.colored_vertex(rect.right_top(), t);
    mesh.colored_vertex(rect.right_bottom(), b);
    mesh.colored_vertex(rect.left_bottom(), b);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(mesh);
}

fn viewers(n: u64) -> String {
    if n >= 1000 {
        format!("{:.1} mil", n as f64 / 1000.0).replace('.', ",")
    } else {
        n.to_string()
    }
}

fn style(ctx: &egui::Context) {
    // A mesma fonte do site da Kick (licença em fonts/OFL.txt).
    let mut fonts = egui::FontDefinitions::default();
    let inter = egui::FontData::from_static(include_bytes!("../fonts/Inter.ttf"));
    fonts.font_data.insert("Inter".into(), inter.into());
    fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "Inter".into());
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        v.panel_fill = BG;
        v.extreme_bg_color = Color32::from_rgb(10, 12, 11);
        v.selection.bg_fill = Color32::from_rgb(45, 130, 15);
        v.widgets.inactive.corner_radius = CornerRadius::same(8);
        v.widgets.hovered.corner_radius = CornerRadius::same(8);
        v.widgets.active.corner_radius = CornerRadius::same(8);
    });
}

/// Impede a tela de apagar enquanto a live toca.
fn keep_awake(on: bool) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetThreadExecutionState(flags: u32) -> u32;
    }
    const CONTINUOUS: u32 = 0x8000_0000;
    const SYSTEM_AND_DISPLAY: u32 = 0x1 | 0x2;
    unsafe { SetThreadExecutionState(CONTINUOUS | if on { SYSTEM_AND_DISPLAY } else { 0 }) };
}

/// Entradas simuladas para teste: linhas `segundos click x y`,
/// `segundos move x y`, `segundos text abc`, `segundos key Nome` ou
/// `segundos shot nome` (grava nome.png e quantos quadros já foram feitos).
#[cfg(feature = "ui-test")]
struct Script {
    start: Instant,
    steps: std::collections::VecDeque<(f32, Vec<egui::Event>)>,
    shots: std::collections::VecDeque<(f32, String)>,
    frames: u32,
}

#[cfg(feature = "ui-test")]
impl Script {
    fn load(ctx: &egui::Context) -> Self {
        let file = std::env::var("KICK_TEST_SCRIPT").unwrap_or_default();
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let mut steps = std::collections::VecDeque::new();
        let mut shots = std::collections::VecDeque::new();
        for line in text.lines() {
            let w: Vec<&str> = line.split_whitespace().collect();
            let at: f32 = w[0].parse().unwrap();
            let pos = || pos2(w[2].parse().unwrap(), w[3].parse().unwrap());
            let which = if w[1] == "middle" { egui::PointerButton::Middle } else { egui::PointerButton::Primary };
            let button = |pressed| egui::Event::PointerButton {
                pos: pos(), button: which, pressed,
                modifiers: Default::default(),
            };
            match w[1] {
                "shot" => shots.push_back((at, w[2].to_owned())),
                "move" => steps.push_back((at, vec![egui::Event::PointerMoved(pos())])),
                "click" | "middle" => {
                    steps.push_back((at, vec![egui::Event::PointerMoved(pos())]));
                    steps.push_back((at + 0.1, vec![button(true)]));
                    steps.push_back((at + 0.2, vec![button(false)]));
                }
                "scroll" => steps.push_back((at, vec![egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, w[2].parse().unwrap()),
                    phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Default::default(),
                }])),
                "text" => steps.push_back((at, vec![egui::Event::Text(w[2].into())])),
                "key" => {
                    let ev = |pressed| egui::Event::Key {
                        key: Key::from_name(w[2]).unwrap(), physical_key: None, pressed, repeat: false,
                        modifiers: if w.len() > 3 { egui::Modifiers::CTRL } else { Default::default() },
                    };
                    steps.push_back((at, vec![ev(true), ev(false)]));
                }
                other => panic!("passo desconhecido: {other}"),
            }
        }
        // Acorda a janela só na hora de cada passo; no resto do tempo ela
        // precisa se redesenhar sozinha, como no uso real.
        let start = Instant::now();
        let mut times: Vec<f32> = steps.iter().map(|s| s.0).chain(shots.iter().map(|s| s.0)).collect();
        times.sort_by(f32::total_cmp);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for t in times {
                let at = start + Duration::from_secs_f32(t + 0.02);
                std::thread::sleep(at.saturating_duration_since(Instant::now()));
                ctx.request_repaint();
            }
        });
        Self { start, steps, shots, frames: 0 }
    }

    fn run(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.steps.is_empty() && self.shots.is_empty() {
            return;
        }
        // Mouse e teclado de verdade não podem interferir no teste.
        raw.events.clear();
        raw.focused = true;
        if self.shots.front().is_some_and(|(at, _)| self.start.elapsed().as_secs_f32() >= *at) {
            let (at, name) = self.shots.pop_front().unwrap();
            use std::io::Write as _;
            let mut log = std::fs::File::options().create(true).append(true).open("quadros.txt").unwrap();
            writeln!(log, "{at}s {name}: {} quadros", self.frames).unwrap();
            ctx.request_screenshot(move |image| {
                let rgba: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
                let (w, h) = (image.resolution()[0] as u32, image.resolution()[1] as u32);
                image::save_buffer(format!("{name}.png"), &rgba, w, h, image::ColorType::Rgba8).unwrap();
            });
        }
        if let Some((at, _)) = self.steps.front() {
            if self.start.elapsed().as_secs_f32() >= *at {
                raw.events.extend(self.steps.pop_front().unwrap().1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn links() {
        assert!(!super::open_link("C:/Windows/notepad.exe") && !super::open_link("file:///C:/"));
    }

    #[test]
    fn viewer_count() {
        assert_eq!(super::viewers(898), "898");
        assert_eq!(super::viewers(78112), "78,1 mil");
    }
}
