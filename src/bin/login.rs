//! Janela de login: abre a página oficial da Kick, espera a pessoa entrar e
//! guarda a sessão. Fica num programa à parte para o player não carregar
//! navegador nenhum. A senha é digitada na página; este programa não a vê.
#![windows_subsystem = "windows"]

#[path = "../account.rs"]
mod account;
#[path = "../webprofile.rs"]
mod webprofile;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};
use wry::{WebContext, WebView, WebViewBuilder};

/// Janela com uma página oficial: o login da Twitch, no mesmo navegador do
/// player, para a conta ficar guardada nele, ou o canal a seguir. Fecha quando o programa manda, ou, na página de
/// login, assim que a conta entra.
struct Page {
    title: &'static str,
    /// Sessão da Kick para a página já abrir com a conta.
    kick: Option<String>,
    context: WebContext,
    webview: Option<WebView>,
    window: Option<Window>,
    url: String,
    stop: Arc<AtomicBool>,
    next_check: Instant,
    seen: u32,
}

impl ApplicationHandler for Page {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        // Estreita, a Kick mostra a versão de celular, que esconde o Seguir.
        let size = if self.title.starts_with("Seguir") { LogicalSize::new(1280.0, 860.0) } else { LogicalSize::new(980.0, 800.0) };
        let attrs = Window::default_attributes().with_title(self.title).with_inner_size(size);
        let Ok(window) = el.create_window(attrs) else { return el.exit() };
        match WebViewBuilder::new_with_web_context(&mut self.context).with_url("about:blank").build(&window) {
            Ok(w) => {
                if self.url != webprofile::LOGIN {
                    let _ = webprofile::mute(&w);
                }
                if let Some(token) = self.kick.take() {
                    let value = account::encode_cookie(&token);
                    let cookie = wry::cookie::Cookie::build(("session_token", value)).domain("kick.com").path("/").secure(true);
                    let _ = w.set_cookie(&cookie.build());
                } else {
                    let _ = webprofile::allow_account(&w);
                }
                let _ = w.load_url(&self.url);
                self.webview = Some(w);
            }
            Err(_) => window.set_title("Não consegui abrir: falta o WebView2 da Microsoft"),
        }
        self.window = Some(window);
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if matches!(event, WindowEvent::CloseRequested) {
            el.exit();
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.stop.load(Ordering::Relaxed) {
            return el.exit();
        }
        if self.url == webprofile::LOGIN && Instant::now() >= self.next_check {
            self.next_check = Instant::now() + Duration::from_secs(1);
            // Só importa se a conta existe; o conteúdo não é guardado.
            let cookies = self.webview.as_ref().and_then(|w| w.cookies_for_url("https://www.twitch.tv").ok());
            let inside = cookies.unwrap_or_default().iter().any(|c| c.name() == "auth-token" && !c.value().is_empty());
            self.seen = if inside { self.seen + 1 } else { 0 };
            if self.seen >= 3 {
                return el.exit();
            }
        }
        el.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(300)));
    }
}

fn show(title: &'static str, context: WebContext, url: String, kick: Option<String>) {
    let stop = Arc::new(AtomicBool::new(false));
    let end = stop.clone();
    // O programa segura a outra ponta: quando solta, ou fecha, esta janela sai.
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        end.store(true, Ordering::Relaxed);
    });
    let mut app = Page {
        title, kick, context, webview: None, window: None, url, stop,
        next_check: Instant::now() + Duration::from_secs(1), seen: 0,
    };
    if let Ok(el) = EventLoop::new() {
        let _ = el.run_app(&mut app);
    }
}

struct Login {
    context: WebContext,
    // A webview precisa ser destruída antes da janela.
    webview: Option<WebView>,
    window: Option<Window>,
    next_check: Instant,
    tried: String,
    checks: (Sender<Option<String>>, Receiver<Option<String>>),
}

impl ApplicationHandler for Login {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("Entrar na Kick")
            .with_inner_size(LogicalSize::new(980.0, 760.0));
        let Ok(window) = el.create_window(attrs) else { return el.exit() };
        let webview = WebViewBuilder::new_with_web_context(&mut self.context)
            .with_url("https://kick.com/login");
        #[cfg(feature = "ui-test")]
        let webview = webview.with_initialization_script(
            "setTimeout(() => document.cookie = 'session_token=1%7Cteste; path=/; secure', 5000)",
        );
        let webview = webview.build(&window);
        match webview {
            Ok(w) => self.webview = Some(w),
            Err(_) => window.set_title("Não consegui abrir: falta o WebView2 da Microsoft"),
        }
        self.window = Some(window);
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if matches!(event, WindowEvent::CloseRequested) {
            el.exit();
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if let Ok(Some(token)) = self.checks.1.try_recv() {
            account::save(&token);
            return el.exit();
        }
        if Instant::now() >= self.next_check {
            self.next_check = Instant::now() + Duration::from_secs(1);
            let cookies = self.webview.as_ref().and_then(|w| w.cookies_for_url("https://kick.com").ok());
            let token = cookies.unwrap_or_default().iter()
                .find(|c| c.name() == "session_token")
                .map(|c| account::decode_cookie(c.value()));
            // Só vale se a Kick confirmar que é de uma conta logada.
            if let Some(token) = token.filter(|t| !t.is_empty() && *t != self.tried) {
                self.tried = token.clone();
                let tx = self.checks.0.clone();
                std::thread::spawn(move || {
                    let ok = account::valid(&account::agent(), &token);
                    let _ = tx.send(ok.then_some(token));
                });
            }
        }
        el.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(300)));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let name = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b));
    match args[..] {
        ["twitch", url] if url.starts_with("https://www.twitch.tv/") => {
            return show("Entrar na Twitch", webprofile::context(), url.into(), None);
        }
        ["seguir", "twitch", login] if name(login) => {
            return show("Seguir na Twitch", webprofile::context(), format!("https://www.twitch.tv/{login}"), None);
        }
        ["seguir", "kick", slug] if name(slug) => {}
        [] => {}
        _ => return,
    }
    // Perfil temporário: nada do navegador fica no PC depois do login.
    let dir: PathBuf =
        std::env::temp_dir().join(format!("{}{}", account::PROFILE_PREFIX, std::process::id()));
    if let ["seguir", _, slug] = args[..] {
        show("Seguir na Kick", WebContext::new(Some(dir)), format!("https://kick.com/{slug}"), account::load());
        account::sweep_profiles_wait(Duration::from_secs(10));
        return;
    }
    let mut app = Login {
        context: WebContext::new(Some(dir.clone())),
        webview: None,
        window: None,
        next_check: Instant::now() + Duration::from_secs(2),
        tried: String::new(),
        checks: channel(),
    };
    if let Ok(el) = EventLoop::new() {
        let _ = el.run_app(&mut app);
    }
    drop(app);
    account::sweep_profiles_wait(Duration::from_secs(10));
}
