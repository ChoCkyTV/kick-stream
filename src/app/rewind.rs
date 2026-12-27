//! Voltar no tempo: a gravação que o site faz da própria live, com uma barra
//! embaixo do vídeo para escolher o ponto.
use super::{App, Paint, Player, Status};
use crate::net::{self, Dvr};
use eframe::egui::{Align2, Color32, CursorIcon, FontId, Rect, Sense, Ui, pos2, vec2};
use std::time::Instant;

/// Mais perto do fim do que isto, é o ao vivo.
const EDGE: f64 = 30.0;
/// Passo das setas, em segundos.
const STEP: f64 = 10.0;

/// Assistindo à gravação. Tempos em segundos desde o começo da live.
pub struct Rewind {
    /// Onde este carregamento começou.
    from: f64,
    pub pos: f64,
    /// Até onde a gravação ia ao ser carregada; 0 enquanto carrega.
    length: f64,
}

impl Dvr {
    fn total(&self) -> f64 {
        self.length + self.at.elapsed().as_secs_f64()
    }
}

/// `1:02:03` ou `2:03`.
fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

impl Player {
    /// Quanto está atrás do ao vivo, para mostrar.
    pub(super) fn behind(&self) -> Option<String> {
        let (r, d) = (self.rewind.as_ref()?, self.dvr.as_ref()?);
        Some(format!("-{}", clock(d.total() - r.pos)))
    }
}

impl Rewind {
    pub(super) fn at(t: f64) -> Self {
        Self { from: t, pos: t, length: 0.0 }
    }
}

impl App {
    pub(super) fn rewind_to(&mut self, t: f64) {
        let Some(p) = &mut self.player else { return };
        let Some(d) = &p.dvr else { return };
        self.last_activity = Instant::now();
        if d.total() - t < EDGE {
            if p.rewind.is_some() {
                self.go_live();
            }
            return;
        }
        let t = t.max(0.0);
        match &mut p.rewind {
            Some(r) if t < r.length - 1.0 => {
                r.pos = t;
                p.status = Status::Loading;
                self.mpv.seek(t);
            }
            _ => self.load_recording(t),
        }
    }

    /// Setas: para trás a partir do ao vivo ou de onde estiver.
    pub(super) fn skip(&mut self, forward: bool) {
        let Some(p) = &self.player else { return };
        match (&p.rewind, &p.dvr) {
            (Some(r), _) => self.rewind_to(r.pos + if forward { STEP } else { -STEP }),
            (None, Some(d)) if !forward => self.rewind_to(d.total() - EDGE - STEP),
            _ => {}
        }
    }

    /// (Re)abre a gravação em `t`; cada abertura traz o que foi gravado até ali.
    pub(super) fn load_recording(&mut self, t: f64) {
        let Some(p) = &mut self.player else { return };
        let Some(d) = &p.dvr else { return };
        if crate::twitch::login(&p.slug).is_some() {
            self.twitch_rewind(t);
            return;
        }
        let Some(i) = net::pick(&d.variants, self.cfg.max_height) else { return };
        self.mpv.set("pause", "no");
        self.mpv.load_at(&d.variants[i].url, t);
        p.paused_at = None;
        p.retry_at = None;
        p.status = Status::Loading;
        p.rewind = Some(Rewind::at(t));
    }

    /// O vídeo começou, ou voltou depois de um salto.
    pub(super) fn recording_playing(&mut self) {
        let Some(p) = &mut self.player else { return };
        let (Some(r), Some(d)) = (&mut p.rewind, &mut p.dvr) else { return };
        if r.length == 0.0 {
            r.length = self.mpv.number("duration").unwrap_or(0.0);
            if r.length > 0.0 {
                (d.length, d.at) = (r.length, Instant::now());
            }
        }
    }

    /// Acabou o trecho carregado (ou caiu): continua dali, ou vai para o ao vivo.
    /// `false` = não estava na gravação.
    pub(super) fn recording_ended(&mut self, failed: bool) -> bool {
        let Some(p) = &mut self.player else { return false };
        let (Some(r), Some(d)) = (&p.rewind, &p.dvr) else { return false };
        let at = if failed { r.pos } else { r.length.max(r.pos) };
        // Sem nada novo desde a última abertura, a gravação parou.
        let stuck = !failed && at < r.from + 5.0;
        if failed {
            p.retries += 1;
        }
        if stuck || p.retries > 3 || d.total() - at < EDGE {
            let slug = p.slug.clone();
            self.play(&slug);
        } else {
            self.load_recording(at);
        }
        true
    }

    pub(super) fn track_recording(&mut self) {
        let Some(p) = &mut self.player else { return };
        if let (Some(r), Status::Playing) = (&mut p.rewind, &p.status) {
            r.pos = self.mpv.number("time-pos").unwrap_or(r.pos);
        }
    }

    /// Barra do tempo da live, na borda de cima dos controles. Com `below`, o
    /// tempo apontado aparece embaixo dela, e não em cima do vídeo.
    pub(super) fn seek_bar(&mut self, ui: &mut Ui, bar: Rect, below: bool) {
        let Some(p) = &self.player else { return };
        let Some(d) = &p.dvr else { return };
        let accent = Paint::of(&p.slug).line;
        let total = d.total().max(1.0);
        let line = Rect::from_min_max(
            pos2(bar.left() + 16.0, bar.top() - 2.0), pos2(bar.right() - 16.0, bar.top() + 2.0),
        );
        let r = ui.interact(line.expand2(vec2(8.0, 8.0)), ui.scope_id().with("tempo"), Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::PointingHand);
        let pointer = r.interact_pointer_pos().or(r.hover_pos());
        let aim = pointer.map(|at| f64::from(((at.x - line.left()) / line.width()).clamp(0.0, 1.0)));
        let now = p.rewind.as_ref().map_or(1.0, |r| (r.pos / total).clamp(0.0, 1.0));
        let at = if r.dragged() { aim.unwrap_or(now) } else { now };

        let active = r.hovered() || r.dragged();
        let line = if active { line.expand2(vec2(0.0, 1.0)) } else { line };
        let x = line.left() + line.width() * at as f32;
        let painter = ui.painter();
        painter.rect_filled(line, 3.0, Color32::from_white_alpha(70));
        painter.rect_filled(line.with_max_x(x), 3.0, accent);
        painter.circle_filled(pos2(x, line.center().y), if active { 7.0 } else { 5.0 }, accent);
        if let (true, Some(aim)) = (active, aim) {
            let left = total * (1.0 - aim);
            let text = if left < EDGE { "Ao vivo".into() } else { format!("-{}", clock(left)) };
            let g = painter.layout_no_wrap(text, FontId::proportional(13.0), Color32::WHITE);
            let half = g.size().x / 2.0 + 8.0;
            let x = (line.left() + line.width() * aim as f32)
                .clamp(bar.left() + half + 4.0, (bar.right() - half - 4.0).max(bar.left() + half + 4.0));
            let back = Rect::from_center_size(pos2(x, if below { line.bottom() + 22.0 } else { line.top() - 22.0 }), g.size() + vec2(16.0, 8.0));
            painter.rect_filled(back, 6.0, Color32::from_black_alpha(if below { 255 } else { 210 }));
            painter.galley(Align2::CENTER_CENTER.anchor_size(back.center(), g.size()).min, g, Color32::WHITE);
        }
        if let (true, Some(aim)) = (r.clicked() || r.drag_stopped(), aim) {
            self.rewind_to(total * aim);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::clock;

    #[test]
    fn clocks() {
        assert_eq!([clock(-3.0), clock(65.9), clock(3723.0)], ["0:00", "1:05", "1:02:03"]);
    }
}
