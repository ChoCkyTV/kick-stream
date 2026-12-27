//! Quadradinho em cima do chat: enquanto a Twitch passa um anúncio, que segue
//! inteiro no player dela, mostra a live que o mesmo streamer faz na Kick.
//! Usa o player da Kick desta aba, que fica parado numa live da Twitch.
use super::{App, DIM, GREEN, twitch};
use crate::mpv::Event;
use eframe::egui::{self, Button, Color32, CursorIcon, RichText, Sense, Ui, Vec2, vec2};

#[derive(Default, PartialEq)]
enum Step {
    /// Procurando a live na Kick, ou não há nenhuma.
    #[default]
    Waiting,
    Opening,
    Playing,
    /// A pessoa fechou, até o próximo anúncio.
    Closed,
}

#[derive(Default)]
pub struct Corner {
    /// Live da Twitch que está em anúncio.
    slug: Option<String>,
    step: Step,
}

impl App {
    /// Acompanha o começo e o fim do anúncio, no fim de cada quadro.
    pub(super) fn sync_corner(&mut self, ctx: &egui::Context) {
        let shown = self.chat_visible(ctx);
        let wanted = self.twitch_in_ad().filter(|_| shown);
        if self.corner.slug == wanted {
            return;
        }
        self.stop_corner();
        if let (Some(slug), Some(p)) = (&wanted, &self.player) {
            self.net.twin(slug, &p.live.title);
        }
        self.corner.slug = wanted;
    }

    pub(super) fn stop_corner(&mut self) {
        if matches!(self.corner.step, Step::Opening | Step::Playing) {
            self.mpv.stop();
            self.mpv.set("aid", "auto");
        }
        self.corner = Corner::default();
    }

    /// A live foi achada na Kick.
    pub(super) fn corner_found(&mut self, slug: &str, url: &str) {
        if self.corner.slug.as_deref() == Some(slug) && self.corner.step == Step::Waiting {
            // Sem som: o que se ouve é o player da Twitch.
            self.mpv.set("aid", "no");
            self.mpv.load(url);
            self.corner.step = Step::Opening;
        }
    }

    pub(super) fn corner_event(&mut self, event: &Event) {
        match event {
            Event::Playing if self.corner.step == Step::Opening => self.corner.step = Step::Playing,
            Event::Playing => {}
            Event::Ended | Event::Failed => self.close_corner(),
        }
    }

    fn close_corner(&mut self) {
        let slug = self.corner.slug.clone();
        self.stop_corner();
        self.corner = Corner { slug, step: Step::Closed };
    }

    pub(super) fn corner_view(&mut self, ui: &mut Ui) {
        if self.corner.step != Step::Playing || self.popout {
            return;
        }
        let Some(kick) = self.corner.slug.as_deref().and_then(twitch::login).map(twitch::on_kick) else { return };
        let width = ui.available_width();
        let (rect, r) = ui.allocate_exact_size(vec2(width, width * 9.0 / 16.0), Sense::click());
        ui.painter().rect_filled(rect, 0.0, Color32::BLACK);
        ui.painter().add(self.mpv.shape(rect));
        let mut go = r.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Assistir na Kick").clicked();
        let mut close = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Ao vivo na Kick, sem som").size(12.0).color(DIM));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let x = Button::new(RichText::new("✕").size(12.0).color(DIM)).frame(false).min_size(Vec2::splat(20.0));
                close = ui.add(x).on_hover_text("Fechar até o próximo anúncio").clicked();
                go |= ui.add(Button::new(RichText::new("Ver na Kick").size(12.0).color(GREEN)).frame(false)).clicked();
            });
        });
        ui.add_space(6.0);
        if go {
            self.stop_corner();
            self.open(&kick);
        } else if close {
            self.close_corner();
        }
    }
}
