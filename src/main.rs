#![windows_subsystem = "windows"]

mod account;
mod app;
mod chat;
mod config;
mod mpv;
mod net;
mod profile;
mod update;
mod voice;

use eframe::egui;

fn main() -> eframe::Result {
    // Versão anterior que uma atualização feita com o app aberto deixou para trás.
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.to_owned())) {
        for file in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            if name.starts_with("Kick") && name.ends_with(".old") {
                let _ = std::fs::remove_file(file.path());
            }
        }
    }
    let cfg = config::Config::load();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Kick Stream")
            .with_inner_size(cfg.window)
            .with_maximized(cfg.maximized)
            .with_min_inner_size([560.0, 320.0])
            .with_icon(icon()),
        renderer: eframe::Renderer::Glow,
        centered: true,
        system_font_fallback: true,
        ..Default::default()
    };
    // `KickStream.exe canal` já abre direto na live.
    let start = std::env::args().nth(1).and_then(|a| config::parse_slug(&a));
    eframe::run_native(
        "Kick Stream",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, start)?))),
    )
}

/// Quadrado verde arredondado com um "play".
fn icon() -> egui::IconData {
    const N: i32 = 64;
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    for y in 0..N {
        for x in 0..N {
            let edge = |v: i32| (14 - v).max(v - (N - 15)).max(0);
            let inside = edge(x).pow(2) + edge(y).pow(2) <= 14 * 14;
            let play = (22..=48).contains(&x) && (y - 32).abs() * 26 <= (48 - x) * 16;
            rgba.extend_from_slice(match (inside, play) {
                (false, _) => &[0, 0, 0, 0],
                (_, true) => &[14, 16, 15, 255],
                _ => &[83, 252, 24, 255],
            });
        }
    }
    egui::IconData { rgba, width: N as u32, height: N as u32 }
}
