//! Window with the videos of the decks, for a second screen.

use crate::i18n::t;
use eframe::egui::{
    self, Color32, ColorImage, Key, Rect, Sense, TextureHandle, TextureOptions, ViewportBuilder, ViewportCommand,
    ViewportId, pos2, vec2,
};
use rust_dj_core::engine::DECKS;
use rust_dj_core::video::{Player, SIZE};
use std::path::Path;

/// File, second and level from 0 to 1.
pub type Source<'a> = (&'a Path, f64, f32);

#[derive(Default)]
pub struct VideoView {
    pub open: bool,
    /// They only exist while the window is open.
    players: Option<[Player; DECKS]>,
    pictures: [Option<TextureHandle>; DECKS],
}

/// Tints of both pictures, the second one drawn over the first.
fn mix([a, b]: [f32; DECKS]) -> [Color32; DECKS] {
    let over = if b > 0.0 { b / (a + b) } else { 0.0 };
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let light = byte(b * over);
    [
        Color32::from_gray(byte(a)),
        Color32::from_rgba_premultiplied(light, light, light, byte(over)),
    ]
}

impl VideoView {
    pub fn show(&mut self, ctx: &egui::Context, sources: [Option<Source<'_>>; DECKS]) {
        if !self.open {
            self.players = None;
            self.pictures = Default::default();
            return;
        }
        let players = self.players.get_or_insert_with(|| {
            std::array::from_fn(|_| {
                let ctx = ctx.clone();
                Player::new(move || ctx.request_repaint())
            })
        });
        for (d, player) in players.iter().enumerate() {
            player.follow(sources[d].map(|(path, at, _)| (path, at)));
            let picture = player.picture();
            if sources[d].is_none() {
                self.pictures[d] = None;
            } else if let Some(pixels) = picture {
                let image = ColorImage::from_rgb(SIZE, &pixels);
                match &mut self.pictures[d] {
                    Some(texture) => texture.set(image, TextureOptions::LINEAR),
                    none => *none = Some(ctx.load_texture(format!("video{d}"), image, TextureOptions::LINEAR)),
                }
            }
        }
        // A deck without a picture must not darken the other one.
        let level = |d: usize| {
            let source = sources[d].filter(|_| self.pictures[d].is_some());
            source.map_or(0.0, |s| s.2)
        };
        let tints = mix([level(0), level(1)]);
        let builder = ViewportBuilder::default()
            .with_title("Rust DJ Deck - Video")
            .with_inner_size([960.0, 540.0]);
        let close = ctx.show_viewport_immediate(ViewportId::from_hash_of("video"), builder, |ui, _| {
            let screen = ui.max_rect();
            ui.painter().rect_filled(screen, 0, Color32::BLACK);
            let shape = vec2(SIZE[0] as f32, SIZE[1] as f32);
            let scale = (screen.size() / shape).min_elem();
            let place = Rect::from_center_size(screen.center(), shape * scale);
            let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            for (picture, tint) in self.pictures.iter().zip(tints) {
                if let Some(picture) = picture {
                    ui.painter().image(picture.id(), place, whole, tint);
                }
            }
            let full = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
            let area = ui.interact(screen, ui.scope_id().with("video"), Sense::click());
            let leave = full && ui.input(|i| i.key_pressed(Key::Escape));
            if area.double_clicked() || leave {
                ui.ctx().send_viewport_cmd(ViewportCommand::Fullscreen(!full));
            }
            if !full {
                area.on_hover_text(t("Double click: full screen", "Doble clic: pantalla completa"));
            }
            ui.input(|i| i.viewport().close_requested())
        });
        self.open = !close;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_follow_the_faders() {
        assert_eq!(mix([1.0, 0.0]), [Color32::WHITE, Color32::TRANSPARENT]);
        // Alone, the second one hides the black below.
        assert_eq!(mix([0.0, 1.0]), [Color32::BLACK, Color32::WHITE]);
        assert_eq!(mix([0.0, 0.5])[1].r(), 128);
        let half = mix([1.0, 1.0])[1];
        assert_eq!((half.r(), half.a()), (128, 128));
    }
}
