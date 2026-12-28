//! Player oficial da Twitch. Ela só entrega o vídeo ao próprio player, então
//! ele roda aqui, num navegador embutido que só existe com uma live dela aberta.
use eframe::egui::{Context, OpenUrl, Rect};
use std::sync::mpsc::{Receiver, channel};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::raw_window_handle::HasWindowHandle;
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateRectRgn(left: i32, top: i32, right: i32, bottom: i32) -> isize;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowRgn(window: isize, region: isize, redraw: i32) -> i32;
}

/// Dentro do player: avisa se há uma conta nele, e quando isso muda. Só olha se o
/// cookie existe, nunca o que tem nele.
const WATCH: &str = r#"if (location.hostname === "player.twitch.tv") {
  const tem = () => /(^|; )auth-token=/.test(document.cookie);
  let antes = null;
  const olha = () => { if (tem() !== antes) { antes = tem(); parent.postMessage(antes ? "conta 1" : "conta 0", "https://kick.localhost"); } };
  olha();
  setInterval(olha, 1000);
}"#;

const ORIGIN: &str = "https://kick.localhost/";

#[derive(Debug, PartialEq)]
pub enum Event {
    /// O player aceita comandos.
    Ready,
    /// Começou ou acabou um anúncio.
    Ad(bool),
    /// Um minuto sem sair do lugar.
    Stuck,
    /// Há uma conta da Twitch conectada no player.
    Account(bool),
    Playing,
    Paused,
    Offline,
    /// O script da Twitch não carregou.
    Failed,
    /// Onde está a gravação, em segundos, e o fim dela.
    Time(f64),
    Ended,
    /// Clicaram em "entrar" dentro do player.
    SignIn,
    /// Qual está em uso, e o nome de cada uma.
    Qualities(Option<usize>, Vec<String>),
}

pub struct Embed {
    view: WebView,
    events: Receiver<Event>,
    pub playing: bool,
    /// A Twitch está passando um anúncio.
    pub ad: bool,
    ready: bool,
    /// Conta conectada dentro do player; `None` = ainda não se sabe.
    pub account: Option<bool>,
    shown: bool,
    bounds: Option<wry::Rect>,
    /// Quanto está cortado em cima e embaixo, em pixels.
    cut: (i32, i32),
    pub qualities: Vec<String>,
    pub quality: Option<usize>,
    /// A resolução preferida já foi aplicada.
    pub chosen: bool,
    /// Último som mandado para a página.
    sound: (f32, bool),
}

fn clean(login: &str) -> String {
    login.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect()
}

fn page(login: &str, volume: f32, muted: bool) -> String {
    let html = include_str!("embed.html").to_owned();
    // Nos testes o diário marca quando a tela de anúncio entra e sai.
    #[cfg(feature = "ui-test")]
    let html = html + r#"<script>let ad = null; setInterval(() => {
        if (!pronto || !tocou || player.isPaused()) return;
        const s = player.getPlaybackStats() || {}, sim = player.getDuration() !== Infinity;
        if (sim !== ad) { ad = sim; avisa((sim ? "ANUNCIO " : "LIVE atraso ") + s.hlsLatencyBroadcaster + " t=" + player.getCurrentTime()); }
    }, 500)</script>"#;
    html
        .replace("%CANAL%", &clean(login))
        .replace("%VOLUME%", &format!("{:.2}", volume / 100.0))
        .replace("%MUDO%", if muted { "true" } else { "false" })
}

/// Diário dos testes da interface.
fn log(_text: &str) {
    #[cfg(feature = "ui-test")]
    if let Ok(mut f) = std::fs::File::options().create(true).append(true).open("player.txt") {
        use std::io::Write as _;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() % 1_000_000;
        let _ = writeln!(f, "{now} {_text}");
    }
}

fn is_login(url: &str) -> bool {
    let path = url.strip_prefix("https://www.twitch.tv/").or_else(|| url.strip_prefix("https://id.twitch.tv/"));
    path.and_then(|p| p.split(['?', '/', '#']).next()).is_some_and(|p| matches!(p, "login" | "signup"))
}

fn parse(message: &str) -> Option<Event> {
    let (kind, rest) = message.split_once(' ').unwrap_or((message, ""));
    Some(match kind {
        "pronto" => Event::Ready,
        "anuncio" => Event::Ad(rest == "1"),
        "travou" => Event::Stuck,
        "conta" => Event::Account(rest == "1"),
        "tocando" => Event::Playing,
        "pausado" => Event::Paused,
        "offline" => Event::Offline,
        "falhou" => Event::Failed,
        "fim" => Event::Ended,
        "tempo" => Event::Time(rest.parse().ok().filter(|t: &f64| t.is_finite() && *t >= 0.0)?),
        "qualidades" => {
            let mut words = rest.split('|');
            let current = words.next()?.parse().ok();
            Event::Qualities(current, words.map(|w| w.chars().take(24).collect()).collect())
        }
        _ => return None,
    })
}

impl Embed {
    pub fn new(
        web: &mut WebContext, window: &impl HasWindowHandle, ctx: &Context, login: &str, sound: (f32, bool),
    ) -> Result<Self, String> {
        let html = page(login, sound.0, sound.1);
        let (tx, events) = channel();
        log(login);
        let (wake, links, asked) = (ctx.clone(), ctx.clone(), tx.clone());
        let view = WebViewBuilder::new_with_web_context(web)
            .with_https_scheme(true)
            .with_custom_protocol("kick".into(), move |_, _| {
                let html = html.clone().into_bytes();
                wry::http::Response::builder().header("Content-Type", "text/html; charset=utf-8").body(html.into()).unwrap()
            })
            .with_url("kick://localhost/")
            .with_initialization_script_for_main_only(WATCH, false)
            .with_background_color((0, 0, 0, 255))
            .with_visible(false)
            .with_focused(false)
            .with_ipc_handler(move |request| {
                // Só a nossa página fala com o programa.
                if request.uri().to_string().starts_with(ORIGIN) {
                    log(request.body());
                    if let Some(event) = parse(request.body()) {
                        let _ = tx.send(event);
                        wake.request_repaint();
                    }
                }
            })
            // Entrar na conta tem de ser aqui, na página da Twitch, para valer no
            // player; qualquer outro link abre no navegador da pessoa.
            .with_new_window_req_handler(move |url, _| {
                log(&url);
                if is_login(&url) {
                    let _ = asked.send(Event::SignIn);
                    links.request_repaint();
                    return NewWindowResponse::Deny;
                }
                if url.starts_with("https://") {
                    links.open_url(OpenUrl::new_tab(url));
                    links.request_repaint();
                }
                NewWindowResponse::Deny
            })
            .with_download_started_handler(|_, _| false)
            .build_as_child(window)
            .map_err(|e| {
                log(&e.to_string());
                "o WebView2 da Microsoft não respondeu".to_owned()
            })?;
        if let Err(e) = crate::webprofile::allow_account(&view) {
            log(&e.to_string());
        }
        Ok(Self { view, events, playing: false, ad: false, ready: false, account: None, shown: false, bounds: None, cut: (0, 0), qualities: Vec::new(), quality: None, chosen: false, sound })
    }

    pub fn poll(&mut self) -> Vec<Event> {
        let events: Vec<Event> = self.events.try_iter().collect();
        for event in &events {
            match event {
                Event::Ready => self.ready = true,
                Event::Account(on) => self.account = Some(*on),
                Event::Ad(on) => self.ad = *on,
                Event::Playing => self.playing = true,
                Event::Paused => self.playing = false,
                Event::Qualities(current, list) => (self.quality, self.qualities) = (*current, list.clone()),
                _ => {}
            }
        }
        events
    }

    /// Aparece em `rect`, menos as faixas `cut` do alto e de baixo; sem ele, some
    /// e pausa. Cortar não muda o tamanho do vídeo, que por isso não se mexe.
    pub fn place(&mut self, rect: Option<Rect>, cut: (f32, f32), scale: f32) {
        if let Some(rect) = rect {
            let rect = rect * scale;
            let bounds = wry::Rect {
                position: PhysicalPosition::new(rect.min.x.round() as i32, rect.min.y.round() as i32).into(),
                size: PhysicalSize::new(rect.width().round() as u32, rect.height().round() as u32).into(),
            };
            let cut = ((cut.0 * scale).round() as i32, (cut.1 * scale).round() as i32);
            let moved = self.bounds != Some(bounds);
            if moved {
                log(&format!("lugar {rect:?}"));
                let _ = self.view.set_bounds(bounds);
                self.bounds = Some(bounds);
            }
            if self.cut != cut || moved && cut != (0, 0) {
                log(&format!("corte {cut:?}"));
                self.clip(cut, rect.width().round() as i32, rect.height().round() as i32);
                self.cut = cut;
            }
        }
        if rect.is_some() != self.shown {
            self.shown = rect.is_some();
            if !self.shown {
                let _ = self.view.focus_parent();
            }
            let _ = self.view.set_visible(self.shown);
            self.run(if self.shown { "mostrar()" } else { "esconder()" });
        }
    }

    fn clip(&self, cut: (i32, i32), width: i32, height: i32) {
        let mut window = Default::default();
        // SAFETY: a janela é a do nosso player, viva enquanto `self` existir; o
        // Windows fica com a região depois de recebê-la.
        unsafe {
            if self.view.controller().ParentWindow(&mut window).is_err() {
                return;
            }
            let region = if cut == (0, 0) { 0 } else { CreateRectRgn(0, cut.0, width, height - cut.1) };
            SetWindowRgn(window.0 as isize, region, 1);
        }
    }

    pub fn set_sound(&mut self, volume: f32, muted: bool) {
        if self.sound != (volume, muted) {
            self.sound = (volume, muted);
            self.run(&format!("som({:.2},{muted})", volume / 100.0));
        }
    }

    pub fn pause(&self, on: bool) {
        self.run(&format!("pausar({on})"));
    }

    pub fn go_live(&self) {
        self.run("aoVivo()");
    }

    /// Abre a gravação `video` no segundo `t`.
    pub fn rewind(&self, video: &str, t: f64) {
        if video.bytes().all(|b| b.is_ascii_digit()) {
            self.run(&format!("volta('{video}',{t:.1})"));
        }
    }

    pub fn set_quality(&mut self, i: usize) {
        self.quality = Some(i);
        self.run(&format!("qualidade({i})"));
    }

    /// Passa para outra live no mesmo player; `false` = ele ainda não abriu.
    pub fn switch(&mut self, login: &str) -> bool {
        if !self.ready {
            return false;
        }
        self.events.try_iter().for_each(drop);
        self.playing = false;
        self.ad = false;
        self.chosen = false;
        self.quality = None;
        self.qualities.clear();
        self.run(&format!("troca('{}')", clean(login)));
        true
    }

    /// Devolve o teclado ao programa.
    pub fn unfocus(&self) {
        let _ = self.view.focus_parent();
    }

    fn run(&self, js: &str) {
        log(js);
        let _ = self.view.evaluate_script(js);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_and_page() {
        assert_eq!(parse("tocando"), Some(Event::Playing));
        assert_eq!(parse("conta 1"), Some(Event::Account(true)));
        assert_eq!(parse("tempo 12.5"), Some(Event::Time(12.5)));
        assert_eq!(parse("tempo NaN"), None);
        let names = vec!["Auto".to_owned(), "720p60".to_owned()];
        assert_eq!(parse("qualidades 1|Auto|720p60"), Some(Event::Qualities(Some(1), names)));
        assert_eq!(parse("outra coisa"), None);
        assert!(is_login("https://www.twitch.tv/login?x=1") && is_login("https://www.twitch.tv/signup"));
        assert!(!is_login("https://www.twitch.tv/gaules") && !is_login("https://www.twitch.tv.exemplo.com/login"));
        let html = page("a_1\"</script>", 40.0, true);
        assert!(html.contains("\"a_1script\"") && html.contains("0.40") && !html.contains("%VOLUME%") && !html.contains("%MUDO%"));
    }
}
