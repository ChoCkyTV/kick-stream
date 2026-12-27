//! Botão "Atualizar", que só aparece quando há versão nova.
use super::{App, BG, DIM, GREEN, HOVER, TEXT};
use crate::update::{self, Release};
use eframe::egui::{Button, ProgressBar, RichText, Ui, ViewportCommand, vec2};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Default)]
pub struct Updater {
    release: Option<Release>,
    /// Porcentagem já baixada; existe enquanto baixa ou instala.
    progress: Option<Arc<AtomicU32>>,
    note: String,
}

impl Updater {
    pub fn found(&mut self, release: Release) {
        if self.progress.is_none() {
            self.release = Some(release);
        }
    }
}

impl App {
    pub(super) fn update_button(&mut self, ui: &mut Ui) {
        let u = &mut self.updater;
        let Some(release) = &u.release else { return };
        if let Some(p) = &u.progress {
            let p = p.load(Ordering::Relaxed);
            let text = if p < 100 { format!("Baixando a atualização… {p}%") } else { "Instalando…".into() };
            ui.label(RichText::new(text).size(12.0).color(TEXT));
            ui.add(ProgressBar::new(p as f32 / 100.0).desired_width(230.0).desired_height(6.0).fill(GREEN));
        } else {
            if !u.note.is_empty() {
                ui.label(RichText::new(&u.note).size(12.0).color(DIM));
            }
            let text = RichText::new(format!("Atualizar para a versão {}", release.version));
            // Verde cheio fica só para o "Entrar na Kick".
            let (color, fill) = if self.net.token.is_some() { (BG, GREEN) } else { (TEXT, HOVER) };
            let button = Button::new(text.color(color).strong()).fill(fill).min_size(vec2(230.0, 34.0));
            let tip = "Baixa e instala sozinho. O programa fecha e abre de novo.";
            if ui.add(button).on_hover_text(tip).clicked() {
                u.note.clear();
                let progress = Arc::new(AtomicU32::new(0));
                self.net.download_update(release.clone(), progress.clone());
                u.progress = Some(progress);
            }
        }
        ui.add_space(6.0);
    }

    pub(super) fn update_ready(&mut self, ctx: &eframe::egui::Context, result: Result<PathBuf, String>) {
        let failed = match result {
            Ok(path) if update::install(&path) => {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
            Ok(_) => "O Windows não deixou abrir o instalador".into(),
            Err(e) => e,
        };
        self.updater.progress = None;
        self.updater.note = failed;
    }
}
