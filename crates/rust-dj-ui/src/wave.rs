//! Waveforms: the one that scrolls under the needle and the overview of the whole track.

use crate::i18n::t;
use crate::theme::Palette;
use eframe::egui::{self, Color32, Mesh, Rect, Sense, Shape, Stroke, pos2, vec2};
use rust_dj_core::analysis::{Column, WAVE_RATE};
use rust_dj_core::deck::{Grid, HOT_CUES, LOOPS};
use rust_dj_core::engine::DeckState;

pub const CUE_COLORS: [&str; HOT_CUES] = ["red", "orange", "yellow", "green"];

/// Columns of the overview.
const OVERVIEW: usize = 800;

/// Loudest value of each band in a stretch of columns.
fn loudest(columns: &[Column]) -> Column {
    columns
        .iter()
        .fold([0; 3], |a, b| [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])])
}

pub fn overview(wave: &[Column]) -> Vec<Column> {
    let n = wave.len();
    (0..OVERVIEW.min(n))
        .map(|i| {
            let count = OVERVIEW.min(n);
            loudest(&wave[i * n / count..((i + 1) * n / count).max(i * n / count + 1)])
        })
        .collect()
}

fn bar(mesh: &mut Mesh, colors: [Color32; 3], x: f32, width: f32, middle: f32, half: f32, column: Column) {
    // Lows behind, highs in front. The bands are quieter the higher they are.
    for ((level, boost), color) in column.iter().zip([1.0, 1.2, 1.0]).zip(colors) {
        let h = (f32::from(*level) / 255.0 * boost).min(1.0) * half;
        if h > 0.2 {
            let rect = Rect::from_min_max(pos2(x, middle - h), pos2(x + width, middle + h));
            mesh.add_colored_rect(rect, color);
        }
    }
}

fn colors(p: &Palette, deck: Color32) -> [Color32; 3] {
    [
        deck.gamma_multiply(0.55),
        deck,
        if p.dark { Color32::WHITE } else { p.fg },
    ]
}

const HEIGHT: f32 = 62.0;
/// Seconds on screen on each side of the needle at normal speed.
const REACH: f64 = 4.0;

/// Hand on a waveform.
pub struct Drag {
    /// Seconds that it moved since the last frame, positive towards the end of the track.
    pub seconds: f64,
    /// Time of the track under the pointer.
    pub at: f64,
    pub done: bool,
}

/// The track around `position`.
pub fn scrolling(
    ui: &mut egui::Ui,
    p: &Palette,
    color: Color32,
    wave: &[Column],
    deck: &DeckState,
    position: f64,
    editing: bool,
) -> Option<Drag> {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 8, p.card);
    let tempo = deck.tempo.get();
    // Both decks scroll at the same speed once their tempos match.
    let per_px = REACH * 2.0 * tempo / f64::from(rect.width());
    let x_of = |t: f64| rect.center().x + ((t - position) / per_px) as f32;
    let left = position - per_px * f64::from(rect.width()) / 2.0;

    if let Some((start, end)) = deck.bounds() {
        let area = Rect::from_x_y_ranges(x_of(start)..=x_of(end), rect.y_range());
        let strength = if deck.looping.get() { 0.30 } else { 0.08 };
        painter.rect_filled(area, 0, p.tint("green").gamma_multiply(strength));
    }
    if let Some(grid) = deck.grid() {
        lines(
            &painter,
            p,
            rect,
            grid,
            left,
            left + per_px * f64::from(rect.width()),
            x_of,
        );
    }
    for (start, end) in (0..LOOPS).filter_map(|i| deck.saved_loop(i)) {
        let area = Rect::from_x_y_ranges(x_of(start)..=x_of(end), rect.bottom() - 4.0..=rect.bottom());
        painter.rect_filled(area, 1, p.tint("green"));
    }
    let mut mesh = Mesh::default();
    let colors = colors(p, color);
    let index = |x: f64| ((left + x * per_px) * WAVE_RATE as f64) as i64;
    for x in 0..rect.width() as usize {
        let (from, to) = (index(x as f64), index(x as f64 + 1.0));
        if from < 0 || from as usize >= wave.len() {
            continue;
        }
        let to = (to.max(from + 1) as usize).min(wave.len());
        let column = loudest(&wave[from as usize..to]);
        let half = rect.height() * 0.46;
        bar(
            &mut mesh,
            colors,
            rect.left() + x as f32,
            1.0,
            rect.center().y,
            half,
            column,
        );
    }
    painter.add(Shape::mesh(mesh));
    for (i, name) in CUE_COLORS.iter().enumerate() {
        if let Some(at) = deck.cue(i) {
            let x = x_of(at);
            painter.vline(x, rect.y_range(), Stroke::new(1.5, p.tint(name)));
            let flag = Rect::from_min_size(pos2(x, rect.top()), vec2(12.0, 12.0));
            painter.rect_filled(flag, 0, p.tint(name));
            painter.text(
                flag.center(),
                egui::Align2::CENTER_CENTER,
                i + 1,
                egui::FontId::proportional(9.0),
                crate::widgets::contrast(p.tint(name)),
            );
        }
    }
    painter.vline(rect.center().x, rect.y_range(), Stroke::new(2.0, p.tint("red")));
    if editing {
        let help = t(
            "Grid: drag to move the beats, Shift + drag to stretch them",
            "Rejilla: arrastrar mueve los beats, Shift + arrastrar los estira",
        );
        painter.rect_stroke(rect, 8, Stroke::new(1.5, p.tint("yellow")), egui::StrokeKind::Inside);
        let text = painter.layout_no_wrap(help.into(), egui::FontId::proportional(10.0), p.fg);
        let place = rect.left_bottom() + vec2(8.0, -6.0 - text.size().y);
        painter.rect_filled(Rect::from_min_size(place, text.size()).expand(3.0), 3, p.card);
        painter.galley(place, text, p.fg);
    }
    let pointer = response.interact_pointer_pos()?;
    Some(Drag {
        seconds: f64::from(response.drag_delta().x) * per_px,
        at: position + f64::from(pointer.x - rect.center().x) * per_px,
        done: response.drag_stopped(),
    })
}

fn lines(painter: &egui::Painter, p: &Palette, rect: Rect, grid: Grid, from: f64, to: f64, x_of: impl Fn(f64) -> f32) {
    let (first, last) = (grid.beats_at(from).ceil() as i64, grid.beats_at(to).floor() as i64);
    for beat in first..=last {
        let x = x_of(grid.first + beat as f64 * grid.beat());
        let strength = if beat % 4 == 0 { 0.9 } else { 0.35 };
        painter.vline(x, rect.y_range(), Stroke::new(1.0, p.muted.gamma_multiply(strength)));
    }
}

/// Whole track. Click to jump. Returns the seconds to go to.
pub fn whole(
    ui: &mut egui::Ui,
    p: &Palette,
    color: Color32,
    overview: &[Column],
    deck: &DeckState,
    position: f64,
) -> Option<f64> {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4, p.bg);
    let seconds = deck.seconds.get();
    if seconds <= 0.0 {
        return None;
    }
    let x_of = |t: f64| rect.left() + (t / seconds) as f32 * rect.width();
    let mut mesh = Mesh::default();
    let width = rect.width() / overview.len().max(1) as f32;
    let colors = colors(p, color);
    for (i, column) in overview.iter().enumerate() {
        let x = rect.left() + i as f32 * width;
        bar(
            &mut mesh,
            colors,
            x,
            width,
            rect.center().y,
            rect.height() * 0.46,
            *column,
        );
    }
    painter.add(Shape::mesh(mesh));
    // What has been played is dimmed.
    let played = Rect::from_x_y_ranges(rect.left()..=x_of(position), rect.y_range());
    painter.rect_filled(played, 0, p.bg.gamma_multiply(0.6));
    for (i, name) in CUE_COLORS.iter().enumerate() {
        if let Some(at) = deck.cue(i) {
            painter.vline(x_of(at), rect.y_range(), Stroke::new(2.0, p.tint(name)));
        }
    }
    for (start, end) in (0..LOOPS).filter_map(|i| deck.saved_loop(i)) {
        let area = Rect::from_x_y_ranges(x_of(start)..=x_of(end), rect.bottom() - 3.0..=rect.bottom());
        painter.rect_filled(area, 0, p.tint("green"));
    }
    painter.vline(x_of(position), rect.y_range(), Stroke::new(2.0, p.tint("red")));
    let to = response.interact_pointer_pos()?;
    (response.clicked() || response.dragged())
        .then(|| f64::from((to.x - rect.left()) / rect.width()).clamp(0.0, 1.0) * seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_keeps_the_peaks() {
        let mut wave = vec![[1, 2, 3]; 10_000];
        wave[5000] = [200, 0, 90];
        let small = overview(&wave);
        assert_eq!(small.len(), OVERVIEW);
        assert_eq!(small[400], [200, 2, 90]);
        assert_eq!(overview(&wave[..3]).len(), 3);
        assert!(overview(&[]).is_empty());
    }
}
