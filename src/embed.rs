//! Player oficial da Twitch. Ela só entrega o vídeo ao próprio player, então
//! ele roda aqui, num navegador embutido que só existe com uma live dela aberta.
use eframe::egui::{Context, OpenUrl, Rect};
use std::sync::mpsc::{Receiver, channel};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::raw_window_handle::HasWindowHandle;
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows};

/// Pasta do navegador embutido, ao lado do programa.
const FOLDER: &str = "twitch-player";
const ORIGIN: &str = "https://kick.localhost/";

#[derive(Debug, PartialEq)]
pub enum Event {
    Playing,
    Paused,
    Offline,
    /// O script da Twitch não carregou.
    Failed,
    /// Onde está a gravação, em segundos, e o fim dela.
    Time(f64),
    Ended,
    /// Qual está em uso, e o nome de cada uma.
    Qualities(Option<usize>, Vec<String>),
}

pub struct Embed {
    view: WebView,
    events: Receiver<Event>,
    pub playing: bool,
    shown: bool,
    bounds: Option<wry::Rect>,
    pub qualities: Vec<String>,
    pub quality: Option<usize>,
    /// A resolução preferida já foi aplicada.
    pub chosen: bool,
    /// Último som mandado para a página.
    sound: (f32, bool),
}

/// Se o programa cair, o navegador dele ainda segura a pasta por um tempo:
/// a `spare` serve até lá.
pub fn context(spare: bool) -> WebContext {
    let name = if spare { "2" } else { "1" };
    let dir = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join(FOLDER).join(name)));
    WebContext::new(dir)
}

fn page(login: &str, volume: f32, muted: bool) -> String {
    let login: String = login.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    include_str!("embed.html")
        .replace("%CANAL%", &login)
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
        let (wake, links) = (ctx.clone(), ctx.clone());
        let view = WebViewBuilder::new_with_web_context(web)
            .with_https_scheme(true)
            .with_custom_protocol("kick".into(), move |_, _| {
                let html = html.clone().into_bytes();
                wry::http::Response::builder().header("Content-Type", "text/html; charset=utf-8").body(html.into()).unwrap()
            })
            .with_url("kick://localhost/")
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
                    return NewWindowResponse::Allow;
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
        Ok(Self { view, events, playing: false, shown: false, bounds: None, qualities: Vec::new(), quality: None, chosen: false, sound })
    }

    pub fn poll(&mut self) -> Vec<Event> {
        let events: Vec<Event> = self.events.try_iter().collect();
        for event in &events {
            match event {
                Event::Playing => self.playing = true,
                Event::Paused => self.playing = false,
                Event::Qualities(current, list) => (self.quality, self.qualities) = (*current, list.clone()),
                _ => {}
            }
        }
        events
    }

    /// Aparece em `rect`; sem ele, some e pausa.
    pub fn place(&mut self, rect: Option<Rect>, scale: f32) {
        if let Some(rect) = rect {
            let rect = rect * scale;
            let bounds = wry::Rect {
                position: PhysicalPosition::new(rect.min.x.round() as i32, rect.min.y.round() as i32).into(),
                size: PhysicalSize::new(rect.width().round() as u32, rect.height().round() as u32).into(),
            };
            if self.bounds != Some(bounds) {
                let _ = self.view.set_bounds(bounds);
                self.bounds = Some(bounds);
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

    /// Abre a página de login da Twitch, para a conta valer no player.
    pub fn sign_in(&self) {
        self.run("entrar()");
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
