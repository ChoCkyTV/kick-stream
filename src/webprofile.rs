//! Pasta do navegador embutido da Twitch: a janela de login e o player usam a
//! mesma, e é nela que a conta continua conectada depois de fechar o programa.
#![allow(dead_code)] // compartilhado entre o app e a janela de login
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows_core::Interface;
use wry::{WebContext, WebView, WebViewExtWindows};

pub const LOGIN: &str = "https://www.twitch.tv/login";

fn dir() -> PathBuf {
    std::env::current_exe().unwrap_or_default().with_file_name("twitch-player")
}

pub fn context() -> WebContext {
    WebContext::new(Some(dir().join("1")))
}

/// O WebView2 esconde da Twitch os cookies dela quando o player está dentro de
/// outra página, e aí o login não vale. Isto só muda a pasta da Twitch.
pub fn allow_account(view: &WebView) -> windows_core::Result<()> {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    // SAFETY: chamadas COM na mesma thread que criou o navegador.
    unsafe {
        let profile = view.webview().cast::<ICoreWebView2_13>()?.Profile()?;
        profile.cast::<ICoreWebView2Profile3>()?.SetPreferredTrackingPreventionLevel(COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_NONE)
    }
}

/// A live toca no programa; a página não precisa de som.
pub fn mute(view: &WebView) -> windows_core::Result<()> {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    // SAFETY: como em `allow_account`.
    unsafe { view.webview().cast::<ICoreWebView2_8>()?.SetIsMuted(true) }
}

/// Apaga a conta e tudo que o navegador guardou. Ele leva um instante para
/// soltar os arquivos depois de fechado.
pub fn erase() -> bool {
    let start = Instant::now();
    while dir().exists() {
        if std::fs::remove_dir_all(dir()).is_ok() {
            break;
        }
        if start.elapsed() > Duration::from_secs(10) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    true
}
