//! Animação de abrir uma live: a prévia cresce do lugar do clique até virar o
//! vídeo, e segura a imagem até o primeiro quadro chegar.
use super::{App, HOVER, Status, chat_panel, is_fullscreen};
use eframe::egui::{
    self, Color32, CornerRadius, Id, LayerId, Order, Painter, Rect, Sense, Ui, Vec2, vec2,
};
use std::time::{Duration, Instant};

const GROW: Duration = Duration::from_millis(320);
const FADE: Duration = Duration::from_millis(250);

pub struct Opening {
    /// De onde a prévia sai; sem isso, cresce um pouco no próprio lugar.
    from: Option<Rect>,
    /// Aberta a partir do início, que continua à vista enquanto ela cresce.
    over_home: bool,
    start: Instant,
    /// Quando o vídeo começou a tocar.
    playing: Option<Instant>,
}

/// Fração percorrida de `total`, chegando devagar ao fim.
fn eased(since: Instant, total: Duration) -> f32 {
    let x = (since.elapsed().as_secs_f32() / total.as_secs_f32()).min(1.0);
    1.0 - (1.0 - x).powi(3)
}

/// O maior 16:9 que cabe em `area`, onde o vídeo vai ficar.
fn fit(area: Rect) -> Rect {
    let w = area.width().min(area.height() * 16.0 / 9.0);
    Rect::from_center_size(area.center(), vec2(w, w * 9.0 / 16.0))
}

impl App {
    /// Abre a live com a animação saindo de `from`.
    pub(super) fn open_from(&mut self, slug: &str, from: Option<Rect>) {
        let before = self.player.as_ref().map(|p| p.slug.clone());
        let tab = self.active;
        self.open(slug);
        if before.as_deref() == Some(slug) || self.active != tab {
            return;
        }
        if let Some(p) = &mut self.player {
            let over_home = before.is_none();
            p.opening = Some(Opening { from, over_home, start: Instant::now(), playing: None });
        }
    }

    /// Ainda crescendo por cima do início?
    pub(super) fn growing_over_home(&self) -> bool {
        let opening = self.player.as_ref().and_then(|p| p.opening.as_ref());
        opening.is_some_and(|o| o.over_home && o.start.elapsed() < GROW)
    }

    /// A prévia ainda está crescendo?
    pub(super) fn growing(&self) -> bool {
        let opening = self.player.as_ref().and_then(|p| p.opening.as_ref());
        opening.is_some_and(|o| o.start.elapsed() < GROW)
    }

    /// Desenha a prévia crescendo, por cima da janela toda.
    pub(super) fn grow(&mut self, ctx: &egui::Context, window: Rect) {
        let Some(p) = &self.player else { return };
        let Some(o) = p.opening.as_ref().filter(|o| o.start.elapsed() < GROW) else { return };
        // O lugar do vídeo quando a animação acabar.
        let mut area = window;
        if !is_fullscreen(ctx) {
            if self.sidebar && !self.cfg.theater {
                area.min.x += super::SIDEBAR;
            }
            if self.tab_bar_visible() {
                area.min.y += super::tabs::BAR;
            }
        }
        let around = area;
        if self.chat_visible(ctx) {
            area.max.x -= self.cfg.chat_width;
        }
        let to = fit(area);
        let t = eased(o.start, GROW);
        let from = o.from.unwrap_or(Rect::from_center_size(to.center(), to.size() * 0.85));
        let rect = from.lerp_towards(&to, t);

        // Cliques não podem cair no que está sumindo por baixo.
        let shield = egui::Area::new(Id::unique("abrindo")).order(Order::Foreground).fixed_pos(window.min);
        shield.show(ctx, |ui| ui.allocate_exact_size(window.size(), Sense::click_and_drag()));
        let layer = LayerId::new(Order::Foreground, Id::unique("abrindo"));
        let painter = ctx.layer_painter(layer);
        if o.over_home {
            painter.rect_filled(around, 0.0, chat_panel::BG.gamma_multiply(t));
        }
        let alpha = if o.from.is_some() { 1.0 } else { t };
        self.paint_cover(&painter, &p.slug, rect, 10.0 * (1.0 - t), alpha);
        ctx.request_repaint();
    }

    /// Segura a prévia no lugar do vídeo e a desfaz quando ele começa.
    pub(super) fn cover(&mut self, ui: &Ui, area: Rect) {
        let Some(p) = &mut self.player else { return };
        let Some(o) = &mut p.opening else { return };
        if o.start.elapsed() < GROW {
            return;
        }
        let alpha = match p.status {
            Status::Loading => 1.0,
            Status::Playing => 1.0 - eased(*o.playing.get_or_insert_with(Instant::now), FADE),
            Status::Message(_) => 0.0,
        };
        if alpha <= 0.0 {
            p.opening = None;
            return;
        }
        if alpha < 1.0 || o.playing.is_some() {
            ui.ctx().request_repaint();
        }
        let p = self.player.as_ref().unwrap();
        self.paint_cover(ui.painter(), &p.slug, fit(area), 0.0, alpha);
    }

    /// O chat surge aos poucos quando a prévia termina de crescer.
    pub(super) fn chat_opacity(&self, ctx: &egui::Context) -> f32 {
        let opening = self.player.as_ref().and_then(|p| p.opening.as_ref());
        let Some(o) = opening.filter(|o| o.over_home) else { return 1.0 };
        let opacity = eased(o.start + GROW, FADE);
        if opacity < 1.0 {
            ctx.request_repaint();
        }
        opacity
    }

    fn paint_cover(&self, painter: &Painter, slug: &str, rect: Rect, radius: f32, alpha: f32) {
        let tint = Color32::WHITE.gamma_multiply(alpha);
        let draw = |texture: &egui::TextureHandle, rect: Rect, radius: f32| {
            let uv = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            let shape = egui::epaint::RectShape::filled(rect, CornerRadius::same(radius as u8), tint)
                .with_texture(texture.id(), uv);
            painter.add(shape);
        };
        if let Some(t) = self.images.get(&format!("t:{slug}")) {
            draw(t, rect, radius);
            return;
        }
        painter.rect_filled(rect, radius, HOVER.gamma_multiply(alpha));
        if let Some(t) = self.images.get(&format!("a:{slug}")) {
            let photo = Rect::from_center_size(rect.center(), Vec2::splat(64.0_f32.min(rect.height())));
            draw(t, photo, photo.width() / 2.0);
        }
    }
}
