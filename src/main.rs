#![windows_subsystem = "windows"]

mod account;
mod app;
mod chat;
mod config;
mod embed;
mod mpv;
mod net;
mod profile;
mod twitch;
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
            .with_title("Play Stream")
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
        "Play Stream",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, start)?))),
    )
}

/// Quadrado arredondado, metade verde e metade roxo, com um "play" ciano.
fn icon() -> egui::IconData {
    const N: i32 = 64;
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    for y in 0..N {
        for x in 0..N {
            let edge = |v: i32| (14 - v).max(v - (N - 15)).max(0);
            let inside = edge(x).pow(2) + edge(y).pow(2) <= 14 * 14;
            // Distância até cada lado do "play"; até 3 de folga é o contorno.
            let (dx, dy) = (x as f32 - 48.5, (y as f32 - 31.5).abs());
            let far = (20.5 - x as f32).max((dy * 28.0 + dx * 17.0) / 32.76);
            rgba.extend_from_slice(match (inside, x + y < N) {
                (false, _) => &[0, 0, 0, 0],
                _ if far <= 0.0 => &[0, 229, 255, 255],
                _ if far <= 3.2 => &[12, 14, 28, 255],
                (_, true) => &[83, 252, 24, 255],
                _ => &[145, 70, 255, 255],
            });
        }
    }
    egui::IconData { rgba, width: N as u32, height: N as u32 }
}
