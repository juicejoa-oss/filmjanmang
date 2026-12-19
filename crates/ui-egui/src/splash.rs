//! The launch splash: a small always-on-top window the desktop host shows
//! in a child process while the main window, its graphics device and the
//! project are still coming up, so a double-click gets an answer at once
//! instead of a silent desktop. The host closes it once the main window
//! has painted; it also closes itself when its stdin pipe closes (the
//! host died) or after a minute, so it can never linger.
//!
//! The text is English on purpose: the splash runs before the app's font
//! catalog installs the fonts that cover Korean and the other interface
//! languages, and a loading window full of tofu boxes would be worse.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// How long the splash stays at most, whatever the host does.
const MAX_SECONDS: f64 = 60.0;

const BG: egui::Color32 = egui::Color32::from_rgb(0x1c, 0x1a, 0x17);
const CARD: egui::Color32 = egui::Color32::from_rgb(0x26, 0x23, 0x1f);
const CREAM: egui::Color32 = egui::Color32::from_rgb(0xf5, 0xef, 0xe6);
const MUTED: egui::Color32 = egui::Color32::from_rgb(0xb8, 0xad, 0x9d);
/// The video icon's green, used for the progress bar.
const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x35, 0xd6, 0x35);

/// The dots after "Loading", cycling so the window visibly lives.
fn loading_dots(elapsed: f64) -> &'static str {
    match (elapsed.max(0.0) * 2.0) as u64 % 4 {
        0 => "",
        1 => ".",
        2 => "..",
        _ => "...",
    }
}

/// Where the indeterminate bar's moving segment sits, 0..1 across its track.
fn bar_phase(elapsed: f64) -> f32 {
    let cycle = (elapsed.max(0.0) / 1.4).fract() as f32;
    // ease in and out so the segment does not jump at the wrap
    cycle * cycle * (3.0 - 2.0 * cycle)
}

/// The splash window's app. `closed` flips when the host's pipe closes.
pub struct SplashApp {
    version: String,
    closed: Arc<AtomicBool>,
    started: Option<f64>,
    centered: bool,
    icon: Option<egui::TextureHandle>,
}

impl SplashApp {
    pub fn new(version: String, closed: Arc<AtomicBool>) -> Self {
        Self { version, closed, started: None, centered: false, icon: None }
    }
}

impl eframe::App for SplashApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        let started = *self.started.get_or_insert(now);
        let elapsed = (now - started).max(0.0);
        if self.closed.load(Ordering::Relaxed) || elapsed > MAX_SECONDS {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if !self.centered {
            self.centered = true;
            if let Some(monitor) = ctx.input(|i| i.viewport().monitor_size) {
                let size = egui::vec2(560.0, 340.0);
                let pos = ((monitor - size) / 2.0).max(egui::Vec2::ZERO).to_pos2();
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            }
        }
        ctx.request_repaint();

        let rect = ui.max_rect();
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, BG);
        let card = rect.shrink(18.0);
        painter.rect_filled(card, 18.0, CARD);
        painter.rect_stroke(card, 18.0, egui::Stroke::new(1.0, egui::Color32::from_rgb(0x3a, 0x35, 0x2e)), egui::StrokeKind::Inside);

        let cx = rect.center().x;
        // The FilmJanMang icon itself (play button in a speech bubble
        // on green), decoded once from the embedded 256 px render.
        if self.icon.is_none() {
            self.icon = decode_icon(&ctx);
        }
        let icon_rect = egui::Rect::from_center_size(egui::pos2(cx, rect.top() + 104.0), egui::vec2(112.0, 112.0));
        match &self.icon {
            Some(icon) => {
                painter.image(icon.id(), icon_rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
            }
            None => {
                painter.rect_filled(icon_rect, 24.0, ACCENT);
            }
        }

        painter.text(
            egui::pos2(cx, rect.top() + 182.0),
            egui::Align2::CENTER_CENTER,
            "FilmJanMang",
            egui::FontId::proportional(34.0),
            CREAM,
        );
        painter.text(
            egui::pos2(cx, rect.top() + 216.0),
            egui::Align2::CENTER_CENTER,
            "Click to point. Chat to instruct.",
            egui::FontId::proportional(15.0),
            MUTED,
        );
        painter.text(
            egui::pos2(cx, rect.top() + 258.0),
            egui::Align2::CENTER_CENTER,
            format!("Loading{}", loading_dots(elapsed)),
            egui::FontId::proportional(15.0),
            CREAM,
        );

        // Indeterminate progress bar.
        let track = egui::Rect::from_center_size(egui::pos2(cx, rect.top() + 288.0), egui::vec2(280.0, 6.0));
        painter.rect_filled(track, 3.0, egui::Color32::from_rgb(0x3a, 0x35, 0x2e));
        let segment_w = 84.0;
        let x = track.left() + (track.width() - segment_w) * bar_phase(elapsed);
        let segment = egui::Rect::from_min_size(egui::pos2(x, track.top()), egui::vec2(segment_w, track.height()));
        painter.rect_filled(segment, 3.0, ACCENT);

        if !self.version.is_empty() {
            painter.text(
                egui::pos2(rect.right() - 30.0, rect.bottom() - 28.0),
                egui::Align2::RIGHT_CENTER,
                &self.version,
                egui::FontId::proportional(12.0),
                MUTED,
            );
        }
    }
}

/// Decode the embedded FilmJanMang icon into a texture, once.
fn decode_icon(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let bytes = include_bytes!("../../../assets/app-icon/clickchat-256.png");
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
    Some(ctx.load_texture("clickchat-video-icon", color, egui::TextureOptions::LINEAR))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loading_dots_cycle_and_the_bar_stays_on_its_track() {
        assert_eq!(loading_dots(0.0), "");
        assert_eq!(loading_dots(0.6), ".");
        assert_eq!(loading_dots(1.1), "..");
        assert_eq!(loading_dots(1.6), "...");
        assert_eq!(loading_dots(2.1), "");
        for t in [0.0, 0.35, 0.7, 1.05, 1.39, 5.0, 59.0] {
            let phase = bar_phase(t);
            assert!((0.0..=1.0).contains(&phase), "phase {phase} at {t}");
        }
        assert!(bar_phase(0.7) > bar_phase(0.1), "the segment moves across the track");
    }
}
