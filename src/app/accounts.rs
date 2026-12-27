//! As duas contas, Kick e Twitch: entrar, sair e as fotos embaixo da lateral.
use super::{App, BG, DIM, HOVER, Paint, TEXT, clipped};
use crate::account;
use crate::net::{FollowError, Msg};
use crate::{twitch, webprofile};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Ui, Vec2,
    ViewportCommand, pos2, vec2,
};
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Accounts {
    /// Janela de login da Kick aberta.
    kick: Option<Child>,
    /// Esperando a autorização da Twitch no navegador; o sinal cancela.
    twitch: Option<Arc<AtomicBool>>,
    /// Janela em que a pessoa entra na Twitch; fecha quando soltamos a entrada dela.
    window: Option<Child>,
    /// Página de um canal aberta para seguir.
    follow: Option<Follow>,
    /// Página e código dessa autorização.
    code: Option<(String, String)>,
    /// Nome e foto da conta da Kick.
    me: (String, String),
    note: String,
}

struct Follow {
    window: Child,
    slug: String,
    /// Já seguia quando a página abriu.
    before: bool,
    next: Instant,
}

impl App {
    /// Seguir só vale na página de cada site: a Kick recusa o pedido de fora
    /// dela, e a Twitch não tem um para programas.
    pub(super) fn follow_page(&mut self, slug: &str) {
        if !self.net.logged(slug) {
            if !self.logging_in(slug) {
                self.start_login(slug);
            }
            return;
        }
        self.close_follow();
        let (site, name) = match twitch::login(slug) {
            Some(login) => ("twitch", login),
            None => ("kick", slug),
        };
        let exe = std::env::current_exe().unwrap_or_default().with_file_name("KickLogin.exe");
        match std::process::Command::new(exe).args(["seguir", site, name]).stdin(Stdio::piped()).spawn() {
            Ok(window) => {
                let before = self.followed.iter().any(|s| s == slug);
                let next = Instant::now() + Duration::from_secs(6);
                self.accounts.follow = Some(Follow { window, slug: slug.to_owned(), before, next });
            }
            Err(_) => self.accounts.note = "Não achei o KickLogin.exe".into(),
        }
    }

    fn close_follow(&mut self) {
        if let Some(mut f) = self.accounts.follow.take() {
            drop(f.window.stdin.take());
            std::thread::spawn(move || f.window.wait());
        }
    }

    /// Com a página aberta, relê a lista até o canal entrar nela ou sair.
    pub(super) fn poll_follow(&mut self, ctx: &egui::Context) {
        let Some(f) = &mut self.accounts.follow else { return };
        if self.followed.contains(&f.slug) != f.before {
            self.close_follow();
            come_back(ctx);
            return;
        }
        let closed = !matches!(f.window.try_wait(), Ok(None));
        if closed || Instant::now() >= f.next {
            f.next = Instant::now() + Duration::from_secs(6);
            if twitch::login(&f.slug).is_some() { self.net.twitch_followed(true) } else { self.net.followed(true) }
        }
        if closed {
            self.accounts.follow = None;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    /// Seguir ou Seguindo, à direita do nome da live.
    pub(super) fn follow_button(&mut self, ui: &mut Ui, top: Rect, slug: &str) {
        let paint = Paint::of(slug);
        let on = self.followed.iter().any(|s| s == slug);
        let (text, fill, ink, tip) = if on {
            ("Seguindo", HOVER, TEXT, "Abre a página do canal, para deixar de seguir")
        } else {
            ("Seguir", paint.fill, paint.ink, "Abre a página do canal: clique em Seguir nela")
        };
        let size = vec2(if on { 84.0 } else { 68.0 }, 30.0);
        let rect = Rect::from_min_size(pos2(top.right() - size.x - 12.0, top.center().y - 15.0), size);
        let button = egui::Button::new(RichText::new(text).size(13.0).color(ink)).fill(fill).corner_radius(6);
        if ui.put(rect, button).on_hover_text(tip).clicked() {
            self.follow_page(slug);
        }
    }

    pub(super) fn load_accounts(&mut self) {
        self.net.token = account::load();
        self.net.twitch = twitch::Session::load().map(Arc::new);
        self.session_changed();
    }

    pub(super) fn logging_in(&self, slug: &str) -> bool {
        if twitch::login(slug).is_some() { self.accounts.twitch.is_some() } else { self.accounts.kick.is_some() }
    }

    /// Entra no site do canal `slug`.
    pub(super) fn start_login(&mut self, slug: &str) {
        self.accounts.note.clear();
        if twitch::login(slug).is_some() {
            self.accounts.code = None;
            self.accounts.twitch = Some(self.net.twitch_login());
            return;
        }
        let exe = std::env::current_exe().unwrap_or_default().with_file_name("KickLogin.exe");
        match std::process::Command::new(exe).spawn() {
            Ok(child) => self.accounts.kick = Some(child),
            Err(_) => self.accounts.note = "Não achei o KickLogin.exe".into(),
        }
    }

    pub(super) fn poll_login(&mut self, ctx: &egui::Context) {
        let Some(child) = &mut self.accounts.kick else { return };
        // A sessão é gravada antes de a janela terminar de fechar.
        let token = account::load();
        let closed = !matches!(child.try_wait(), Ok(None));
        if token.is_some() || closed {
            if token.is_some() {
                come_back(ctx);
            } else {
                self.accounts.note = "O login não foi concluído".into();
            }
            self.accounts.kick = None;
            self.net.token = token;
            self.session_changed();
            self.refreshes = 0;
            self.refresh();
        } else {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    /// Abre a página oficial numa janela com o mesmo navegador do player: entrando
    /// ali uma vez, a conta vale para os canais, o chat e o vídeo.
    pub(super) fn twitch_window(&mut self, url: &str) {
        self.close_twitch_window();
        let exe = std::env::current_exe().unwrap_or_default().with_file_name("KickLogin.exe");
        let child = std::process::Command::new(exe).args(["twitch", url]).stdin(Stdio::piped()).spawn();
        match child {
            Ok(child) => self.accounts.window = Some(child),
            Err(_) => self.accounts.note = "Não achei o KickLogin.exe".into(),
        }
    }

    /// Fechar com calma: o navegador grava a conta no disco ao sair.
    fn close_twitch_window(&mut self) {
        if let Some(mut child) = self.accounts.window.take() {
            drop(child.stdin.take());
            std::thread::spawn(move || child.wait());
        }
    }

    fn cancel_login(&mut self) {
        if let Some(mut child) = self.accounts.kick.take() {
            let _ = child.kill();
            std::thread::spawn(|| account::sweep_profiles_wait(Duration::from_secs(10)));
        }
        if let Some(cancel) = self.accounts.twitch.take() {
            cancel.store(true, Ordering::Relaxed);
            self.accounts.code = None;
            self.close_twitch_window();
        }
    }

    pub(super) fn end_login(&mut self) {
        if let Some(mut child) = self.accounts.kick.take() {
            let _ = child.kill();
            account::sweep_profiles_wait(Duration::from_secs(3));
        }
    }

    pub(super) fn logout(&mut self) {
        account::clear();
        self.net.token = None;
        self.accounts.me = Default::default();
        self.session_changed();
        self.followed.retain(|s| twitch::login(s).is_some());
        self.refresh();
    }

    fn logout_twitch(&mut self) {
        self.twitch_expired();
        self.twitch_forget();
    }

    /// A sessão acabou, mas a conta do player pode continuar valendo.
    fn twitch_expired(&mut self) {
        self.net.twitch_logout();
        self.profile.forget_twitch();
        self.followed.retain(|s| twitch::login(s).is_none());
        self.refresh();
    }

    pub(super) fn account_message(&mut self, ctx: &egui::Context, msg: Msg) {
        match msg {
            Msg::Me { token, name, avatar } if self.net.token.as_ref() == Some(&token) => {
                self.accounts.me = (name, avatar);
            }
            Msg::Followed { token, full, list } if self.net.token.as_ref() == Some(&token) => {
                self.accounts.note.clear();
                match list {
                    Ok(list) => self.receive_followed(false, full, list),
                    Err(FollowError::Expired) => {
                        self.logout();
                        self.accounts.note = "A sessão da Kick expirou, entre de novo".into();
                    }
                    Err(FollowError::Other(e)) => self.accounts.note = e,
                }
            }
            Msg::TwitchFollowed { id, full, list } if self.net.twitch.as_ref().is_some_and(|t| t.id == id) => {
                match list {
                    Ok(list) => self.receive_followed(true, full, list),
                    Err(FollowError::Expired) => {
                        self.twitch_expired();
                        self.accounts.note = "A sessão da Twitch expirou, entre de novo".into();
                    }
                    Err(FollowError::Other(e)) => self.accounts.note = e,
                }
            }
            Msg::TwitchCode { url, code } if self.accounts.twitch.is_some() => {
                self.twitch_window(&url);
                self.accounts.code = Some((url, code));
            }
            Msg::TwitchLogin(result) => {
                // Um login cancelado responde depois; o novo ainda está em andamento.
                if matches!(result, Ok(None)) {
                    return;
                }
                self.accounts.twitch = None;
                self.accounts.code = None;
                self.close_twitch_window();
                match result {
                    Ok(me) => {
                        self.net.twitch = me;
                        self.profile.forget_twitch();
                        self.net.twitch_followed(true);
                        let open: Vec<String> = self.chats().map(|c| c.slug.clone()).collect();
                        for slug in open.iter().filter(|s| twitch::login(s).is_some()) {
                            self.net.emotes(slug);
                        }
                        come_back(ctx);
                    }
                    Err(e) => self.accounts.note = e,
                }
            }
            _ => {}
        }
    }

    pub(super) fn account(&mut self, ui: &mut Ui) {
        self.update_button(ui);
        let a = &self.accounts;
        if !a.note.is_empty() {
            ui.label(RichText::new(&a.note).size(12.0).color(DIM));
        }
        if a.kick.is_some() || a.twitch.is_some() {
            let mut open = None;
            let wait = match (&a.code, a.kick.is_some()) {
                (_, true) => "Aguardando o login na Kick…".to_owned(),
                (Some((url, code)), _) => {
                    open = Some(url.clone());
                    format!("Entre na janela da Twitch e autorize.\nCódigo: {code}")
                }
                _ => "Abrindo o login da Twitch…".into(),
            };
            ui.label(RichText::new(wait).size(12.0).color(DIM));
            if let Some(url) = open {
                if ui.link(RichText::new("Abrir a janela de novo").size(12.0)).clicked() {
                    self.twitch_window(&url);
                }
            }
            let button = egui::Button::new(RichText::new("Cancelar login").color(TEXT));
            if ui.add(button.fill(HOVER).min_size(vec2(230.0, 34.0))).clicked() {
                self.cancel_login();
            }
            return;
        }
        let kick = self.net.token.is_some().then(|| self.accounts.me.clone());
        let tw = self.net.twitch.as_ref().map(|t| (t.name.clone(), t.avatar.clone()));
        // Só aparece se o player estiver aberto sem a conta.
        let lost = self.twitch_in_player() == Some(false);
        let (mut enter, mut leave, mut in_player) = (None, None, false);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let width = (ui.available_width() - 8.0) / 2.0;
            for (site, slug, me) in [("Kick", "", kick), ("Twitch", twitch::PREFIX, tw)] {
                let (rect, r) = ui.allocate_exact_size(vec2(width, 42.0), Sense::click());
                let r = r.on_hover_cursor(CursorIcon::PointingHand);
                let paint = Paint::of(slug);
                let Some((name, avatar)) = me else {
                    let fill = if r.hovered() { paint.fill.gamma_multiply(0.85) } else { paint.fill };
                    ui.painter().rect_filled(rect, 8.0, fill);
                    let font = FontId::proportional(13.0);
                    let text = format!("Entrar na {site}");
                    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, font, paint.ink);
                    if r.clicked() {
                        enter = Some(slug);
                    }
                    continue;
                };
                if r.hovered() || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&r)) {
                    ui.painter().rect_filled(rect, 8.0, HOVER);
                }
                let photo = Rect::from_center_size(rect.left_center() + vec2(21.0, 0.0), Vec2::splat(32.0));
                let key = format!("me:{avatar}");
                match self.images.get(&key) {
                    Some(t) => egui::Image::from_texture(t).corner_radius(16).paint_at(ui, photo),
                    None => {
                        ui.painter().circle_filled(photo.center(), 16.0, HOVER);
                        let first: String = name.chars().take(1).collect::<String>().to_uppercase();
                        let font = FontId::proportional(15.0);
                        ui.painter().text(photo.center(), Align2::CENTER_CENTER, first, font, TEXT);
                        if !avatar.is_empty() && self.due(key.clone()) {
                            self.net.avatar(key, avatar);
                        }
                    }
                }
                ui.painter().circle_stroke(photo.center(), 17.0, Stroke::new(1.6, paint.line));
                logo(ui, Rect::from_center_size(photo.right_bottom() - vec2(3.0, 3.0), Vec2::splat(15.0)), slug);
                let shown = if name.is_empty() { site } else { &name };
                let x = photo.right() + 10.0;
                clipped(ui, pos2(x, rect.center().y - 8.0), shown, 12.5, TEXT, rect.right() - x - 2.0);
                // Alinhado à direita, para não passar por baixo do player da Twitch.
                let side = if slug.is_empty() { egui::RectAlign::TOP_START } else { egui::RectAlign::TOP_END };
                egui::Popup::menu(&r).align(side).show(|ui| {
                    ui.set_min_width(150.0);
                    ui.label(RichText::new(shown).strong().color(paint.line));
                    if !slug.is_empty() && lost && ui.button("Entrar também no player").clicked() {
                        in_player = true;
                    }
                    if ui.button(format!("Sair da {site}")).clicked() {
                        leave = Some(slug);
                    }
                });
                r.on_hover_text(format!("{shown} na {site}"));
            }
        });
        if in_player {
            self.twitch_window(webprofile::LOGIN);
        }
        match (enter, leave) {
            (Some(slug), _) => self.start_login(slug),
            (_, Some(twitch::PREFIX)) => self.logout_twitch(),
            (_, Some(_)) => self.logout(),
            _ => {}
        }
    }
}

fn come_back(ctx: &egui::Context) {
    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(ViewportCommand::Focus);
}

/// Marca pequena de cada site.
fn logo(ui: &Ui, rect: Rect, slug: &str) {
    let p = ui.painter();
    p.rect(rect, 4.0, Paint::of(slug).fill, Stroke::new(2.0, super::PANEL), StrokeKind::Outside);
    let at = |x: f32, y: f32| rect.min + vec2(x, y) * (rect.width() / 15.0);
    if twitch::login(slug).is_none() {
        let line = Stroke::new(2.4, BG);
        p.line_segment([at(5.0, 3.0), at(5.0, 12.0)], line);
        p.line_segment([at(10.8, 3.2), at(6.2, 7.5)], line);
        p.line_segment([at(6.2, 7.5), at(10.8, 11.8)], line);
    } else {
        let line = Stroke::new(1.3, Color32::WHITE);
        let balloon = [(3.0, 3.0), (12.0, 3.0), (12.0, 8.6), (9.6, 11.0), (7.6, 11.0), (5.8, 12.8), (5.8, 11.0), (3.0, 11.0)];
        p.add(Shape::closed_line(balloon.iter().map(|(x, y)| at(*x, *y)).collect(), line));
        p.line_segment([at(6.6, 5.2), at(6.6, 8.0)], line);
        p.line_segment([at(9.4, 5.2), at(9.4, 8.0)], line);
    }
}
