//! Waveforms: the one that scrolls under the needle and the overview of the whole track.

use crate::i18n::t;
use crate::theme::Palette;
use crate::wave_gl::{self, Look, Wave};
use eframe::egui::{self, Color32, Mesh, Pos2, Rect, Sense, Stroke, pos2, vec2};
use rust_dj_core::analysis::{Column, WAVE_RATE};
use rust_dj_core::deck::{HOT_CUES, LOOPS};
use rust_dj_core::engine::DeckState;

pub const CUE_COLORS: [&str; HOT_CUES] = ["red", "orange", "yellow", "green", "cyan", "indigo", "purple", "pink"];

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

/// `place` gives the box of a level from 0 to 1.
fn bar(mesh: &mut Mesh, colors: [Color32; 3], column: Column, place: impl Fn(f32) -> Rect) {
    // Lows behind, highs in front. The bands are quieter the higher they are.
    for ((level, boost), color) in column.iter().zip([1.0, 1.2, 1.0]).zip(colors) {
        if *level > 1 {
            mesh.add_colored_rect(place((f32::from(*level) / 255.0 * boost).min(1.0)), color);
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

/// How the waveforms of both decks are placed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum View {
    /// One over the other, across the window.
    #[default]
    Horizontal,
    /// Joined by the middle, to compare their beats.
    Stacked,
    /// As high as the library lets them.
    Extended,
    /// Upright, at both sides of the mixer.
    Vertical,
}

impl View {
    pub const ALL: [Self; 4] = [Self::Horizontal, Self::Stacked, Self::Extended, Self::Vertical];

    pub fn name(self) -> &'static str {
        match self {
            Self::Horizontal => "Horizontal",
            Self::Stacked => t("Stacked", "Apilada"),
            Self::Extended => t("Extended", "Extendida"),
            Self::Vertical => "Vertical",
        }
    }

    /// Height of each waveform, with `free` for both and the library.
    pub fn height(self, free: f32) -> f32 {
        const LIBRARY: f32 = 110.0;
        match self {
            Self::Horizontal => 62.0,
            Self::Stacked => 50.0,
            Self::Extended => ((free - LIBRARY) / 2.0).clamp(62.0, 160.0),
            Self::Vertical => 0.0,
        }
    }

    pub fn shape(self, deck: usize) -> Shape {
        match (self, deck) {
            (Self::Stacked, 0) => Shape::Upper,
            (Self::Stacked, _) => Shape::Lower,
            (Self::Vertical, _) => Shape::Upright,
            _ => Shape::Across,
        }
    }
}

/// Button in the corner of the waveforms, with their views.
pub fn view_menu(ui: &egui::Ui, p: &Palette, waveform: Rect, shown: [bool; 4], view: &mut View) {
    // With a single one there is nothing to choose.
    if shown.iter().filter(|on| **on).count() < 2 {
        return;
    }
    let rect = Rect::from_min_size(waveform.right_top() + vec2(-26.0, 4.0), vec2(22.0, 18.0));
    let button = ui.interact(rect, ui.scope_id().with("wave-view"), Sense::click());
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, t("Waveforms", "Ondas")));
    let ink = if button.hovered() || button.has_focus() {
        p.fg
    } else {
        p.muted
    };
    let painter = ui.painter();
    painter.rect(rect, 5, p.bg, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    for (i, half) in [2.0, 5.0, 3.0, 4.5, 2.0].into_iter().enumerate() {
        let x = rect.center().x + (i as f32 - 2.0) * 3.0;
        painter.vline(
            x,
            rect.center().y - half..=rect.center().y + half,
            Stroke::new(1.5, ink),
        );
    }
    let button = button.on_hover_text(t(
        "How to see the waveforms. The mouse wheel zooms them",
        "Cómo ver las ondas. La rueda del ratón las amplía",
    ));
    egui::Popup::menu(&button).show(|ui| {
        for (option, _) in View::ALL.into_iter().zip(shown).filter(|(_, on)| *on) {
            ui.radio_value(view, option, option.name());
        }
    });
}

/// The shader of the waveforms knows them by their number.
#[derive(Clone, Copy, PartialEq)]
pub enum Shape {
    Across,
    /// Grows up from its lower edge.
    Upper,
    /// Grows down from its upper edge.
    Lower,
    /// Time goes up.
    Upright,
}

/// Box of a waveform measured along the time, in pixels from its start, and across it, from 0 to 1.
struct Strip {
    rect: Rect,
    shape: Shape,
}

impl Strip {
    fn length(&self) -> f32 {
        if self.shape == Shape::Upright {
            self.rect.height()
        } else {
            self.rect.width()
        }
    }

    fn spot(&self, along: f32, across: f32) -> Pos2 {
        if self.shape == Shape::Upright {
            pos2(
                self.rect.left() + across * self.rect.width(),
                self.rect.bottom() - along,
            )
        } else {
            pos2(self.rect.left() + along, self.rect.top() + across * self.rect.height())
        }
    }

    fn area(&self, from: f32, to: f32, across: [f32; 2]) -> Rect {
        Rect::from_two_pos(self.spot(from, across[0]), self.spot(to, across[1]))
    }

    fn line(&self, painter: &egui::Painter, along: f32, stroke: Stroke) {
        painter.line_segment([self.spot(along, 0.0), self.spot(along, 1.0)], stroke);
    }

    /// Where a level from 0 to 1 is drawn.
    fn level(&self, level: f32) -> [f32; 2] {
        match self.shape {
            Shape::Across | Shape::Upright => [0.5 - level * 0.46, 0.5 + level * 0.46],
            Shape::Upper => [1.0 - level * 0.92, 1.0],
            Shape::Lower => [0.0, level * 0.92],
        }
    }

    fn along(&self, pointer: Pos2) -> f32 {
        if self.shape == Shape::Upright {
            self.rect.bottom() - pointer.y
        } else {
            pointer.x - self.rect.left()
        }
    }

    fn moved(&self, by: egui::Vec2) -> f32 {
        if self.shape == Shape::Upright { -by.y } else { by.x }
    }
}

/// Draws `count` columns of a waveform from `first` on.
fn columns(painter: &egui::Painter, strip: &Strip, wave: &Wave, first: f64, count: f64, colors: [Color32; 3]) {
    let look = Look {
        from: first,
        count,
        colors,
        shape: strip.shape as i32,
    };
    if let Some(shape) = wave_gl::shape(strip.rect, wave, look) {
        painter.add(shape);
        return;
    }
    let mut mesh = Mesh::default();
    let all = &wave.columns;
    let length = strip.length();
    let index = |px: usize| (first + px as f64 * count / f64::from(length)).floor() as i64;
    for px in 0..length as usize {
        let (from, to) = (index(px), index(px + 1));
        if from < 0 || from as usize >= all.len() {
            continue;
        }
        let to = (to.max(from + 1) as usize).min(all.len());
        bar(&mut mesh, colors, loudest(&all[from as usize..to]), |level| {
            strip.area(px as f32, px as f32 + 1.0, strip.level(level))
        });
    }
    painter.add(mesh);
}

/// Seconds on screen on each side of the needle at normal speed.
pub const REACH: f64 = 4.0;
const REACHES: std::ops::RangeInclusive<f64> = 1.0..=16.0;

/// What a waveform shows.
pub struct Scroll<'a> {
    pub color: Color32,
    pub wave: Option<&'a Wave>,
    pub deck: &'a DeckState,
    pub cue_names: Option<&'a [String; HOT_CUES]>,
    pub position: f64,
    pub editing: bool,
}

/// Hand on a waveform.
pub struct Drag {
    /// Seconds that it moved since the last frame, positive towards the end of the track.
    pub seconds: f64,
    /// Time of the track under the pointer.
    pub at: f64,
    pub done: bool,
}

/// The track around its position. The mouse wheel changes `reach`.
pub fn scrolling(
    ui: &mut egui::Ui,
    p: &Palette,
    s: &Scroll<'_>,
    size: egui::Vec2,
    shape: Shape,
    reach: &mut f64,
) -> (Rect, Option<Drag>) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::drag());
    if response.hovered() {
        let wheel = ui.input(|i| i.smooth_scroll_delta.y);
        *reach = (*reach * f64::from(-wheel * 0.004).exp()).clamp(*REACHES.start(), *REACHES.end());
    }
    let strip = Strip { rect, shape };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 8, p.card);
    let (deck, position, length) = (s.deck, s.position, strip.length());
    // An upright one is shorter: it shows less time instead of squeezing it.
    let reach = if shape == Shape::Upright { *reach * 0.5 } else { *reach };
    // Both decks scroll at the same speed once their tempos match.
    let per_px = reach * 2.0 * deck.tempo.get() / f64::from(length);
    let along = |t: f64| length / 2.0 + ((t - position) / per_px) as f32;
    let left = position - per_px * f64::from(length) / 2.0;

    if let Some((start, end)) = deck.bounds() {
        let strength = if deck.looping.get() { 0.30 } else { 0.08 };
        let area = strip.area(along(start), along(end), [0.0, 1.0]);
        painter.rect_filled(area, 0, p.tint("green").gamma_multiply(strength));
    }
    // The wave would cover them if they were drawn with their lines.
    let mut numbers = vec![];
    if let Some(grid) = deck.grid() {
        let last = grid.beats_at(left + per_px * f64::from(length)).floor() as i64;
        // Far away only the bars fit.
        let bars = grid.beat() / per_px < 12.0;
        for beat in grid.beats_at(left).ceil() as i64..=last {
            if bars && beat % 4 != 0 {
                continue;
            }
            let strength = if beat % 4 == 0 { 0.9 } else { 0.35 };
            let time = grid.first + beat as f64 * grid.beat();
            let at = along(time);
            if let Some(number) = bar_number(beat).filter(|_| time < deck.seconds.get()) {
                numbers.push((at, number));
            }
            strip.line(&painter, at, Stroke::new(1.0, p.muted.gamma_multiply(strength)));
        }
    }
    for (start, end) in (0..LOOPS).filter_map(|i| deck.saved_loop(i)) {
        let thin = 4.0 / rect.width().min(rect.height());
        let area = strip.area(along(start), along(end), [1.0 - thin, 1.0]);
        painter.rect_filled(area, 1, p.tint("green"));
    }
    if let Some(wave) = s.wave {
        let rate = WAVE_RATE as f64;
        let count = per_px * f64::from(length) * rate;
        columns(&painter, &strip, wave, left * rate, count, colors(p, s.color));
    }
    for (at, number) in numbers {
        let text = painter.layout_no_wrap(number.to_string(), egui::FontId::proportional(10.0), p.muted);
        let place = if shape == Shape::Upright {
            strip.spot(at, 1.0) - text.size() - vec2(3.0, 0.0)
        } else {
            // Under the flag of a cue on the same beat.
            let flag = (0..HOT_CUES).any(|i| deck.cue(i).is_some_and(|cue| (along(cue) - at).abs() < 12.0));
            strip.spot(at, 0.0) + vec2(3.0, if flag { 12.0 } else { 0.0 })
        };
        label(&painter, p, place, text);
    }
    for (i, name) in CUE_COLORS.iter().enumerate() {
        if let Some(at) = deck.cue(i).map(along) {
            strip.line(&painter, at, Stroke::new(1.5, p.tint(name)));
            let corner = strip.spot(at, 0.0);
            let flag = if shape == Shape::Upright {
                Rect::from_min_size(corner - vec2(0.0, 12.0), vec2(12.0, 12.0))
            } else {
                Rect::from_min_size(corner, vec2(12.0, 12.0))
            };
            cue_flag(&painter, p, flag, i);
            if let Some(name) = s.cue_names.map(|n| &n[i]).filter(|n| !n.is_empty()) {
                let font = egui::FontId::proportional(10.0);
                let text = painter.layout_no_wrap(name.clone(), font, p.fg);
                label(&painter, p, flag.right_top() + vec2(3.0, 0.0), text);
            }
        }
    }
    strip.line(&painter, length / 2.0, Stroke::new(2.0, p.tint("red")));
    if s.editing {
        let help = t(
            "Grid: drag to move the beats, Shift + drag to stretch them",
            "Rejilla: arrastrar mueve los beats, Shift + arrastrar los estira",
        );
        painter.rect_stroke(rect, 8, Stroke::new(1.5, p.tint("yellow")), egui::StrokeKind::Inside);
        let font = egui::FontId::proportional(10.0);
        let text = painter.layout(help.into(), font, p.fg, rect.width() - 16.0);
        let place = rect.left_bottom() + vec2(8.0, -6.0 - text.size().y);
        painter.rect_filled(Rect::from_min_size(place, text.size()).expand(3.0), 3, p.card);
        painter.galley(place, text, p.fg);
    }
    let drag = response.interact_pointer_pos().map(|pointer| Drag {
        seconds: f64::from(strip.moved(response.drag_delta())) * per_px,
        at: left + f64::from(strip.along(pointer)) * per_px,
        done: response.drag_stopped(),
    });
    (rect, drag)
}

/// Number of the bar that starts on this beat, from 1.
fn bar_number(beat: i64) -> Option<i64> {
    (beat >= 0 && beat % 4 == 0).then_some(beat / 4 + 1)
}

/// Text that can be read over a waveform.
fn label(painter: &egui::Painter, p: &Palette, at: Pos2, text: std::sync::Arc<egui::Galley>) {
    let back = Rect::from_min_size(at, text.size()).expand2(vec2(2.0, 0.0));
    painter.rect_filled(back, 2, p.card.gamma_multiply(0.8));
    painter.galley(at, text, p.fg);
}

/// Number of a hot cue on its color.
fn cue_flag(painter: &egui::Painter, p: &Palette, flag: Rect, cue: usize) {
    let color = p.tint(CUE_COLORS[cue]);
    painter.rect_filled(flag, 0, color);
    painter.text(
        flag.center(),
        egui::Align2::CENTER_CENTER,
        cue + 1,
        egui::FontId::proportional(9.0),
        crate::widgets::contrast(color),
    );
}

/// Place of a loop in the whole track, wide enough to be seen.
fn loop_span(from: f32, to: f32) -> egui::Rangef {
    let extra = ((4.0 - (to - from)) / 2.0).max(0.0);
    egui::Rangef::new(from - extra, to + extra)
}

/// Whole track. Click to jump. Returns the seconds to go to.
pub fn whole(
    ui: &mut egui::Ui,
    p: &Palette,
    color: Color32,
    overview: Option<&Wave>,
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
    if let Some(wave) = overview {
        let shape = Shape::Across;
        let count = wave.columns.len() as f64;
        columns(&painter, &Strip { rect, shape }, wave, 0.0, count, colors(p, color));
    }
    // What has been played is dimmed.
    let played = Rect::from_x_y_ranges(rect.left()..=x_of(position), rect.y_range());
    painter.rect_filled(played, 0, p.bg.gamma_multiply(0.6));
    let strength = if deck.looping.get() { 1.0 } else { 0.4 };
    let green = p.tint("green").gamma_multiply(strength);
    let around = deck
        .bounds()
        .map(|(start, end)| Rect::from_x_y_ranges(loop_span(x_of(start), x_of(end)), rect.y_range()));
    if let Some(area) = around {
        painter.rect_filled(area, 0, green.gamma_multiply(0.5));
    }
    for (i, name) in CUE_COLORS.iter().enumerate() {
        if let Some(x) = deck.cue(i).map(x_of) {
            painter.vline(x, rect.y_range(), Stroke::new(2.0, p.tint(name)));
            // At the end of the track it goes to the other side.
            let left = if x + 11.0 > rect.right() { x - 11.0 } else { x };
            let flag = Rect::from_min_size(pos2(left, rect.top()), vec2(11.0, 11.0));
            cue_flag(&painter, p, flag, i);
        }
    }
    for (start, end) in (0..LOOPS).filter_map(|i| deck.saved_loop(i)) {
        let area = Rect::from_x_y_ranges(x_of(start)..=x_of(end), rect.bottom() - 3.0..=rect.bottom());
        painter.rect_filled(area, 0, p.tint("green"));
    }
    if let Some(area) = around {
        // Over the cues: a loop is often thinner than their flags.
        painter.rect_stroke(area, 0, Stroke::new(1.5, green), egui::StrokeKind::Outside);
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
    fn short_loops_can_be_seen() {
        assert_eq!(loop_span(10.0, 30.0), egui::Rangef::new(10.0, 30.0));
        assert_eq!(loop_span(10.0, 11.0), egui::Rangef::new(8.5, 12.5));
    }

    #[test]
    fn bars_count_from_the_first_one() {
        assert_eq!(
            [-4, 0, 3, 4, 128].map(bar_number),
            [None, Some(1), None, Some(2), Some(33)]
        );
    }

    #[test]
    fn upright_time_goes_up() {
        let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(60.0, 300.0));
        let upright = Strip {
            rect,
            shape: Shape::Upright,
        };
        assert_eq!(upright.spot(0.0, 0.0), rect.left_bottom());
        assert_eq!(upright.along(upright.spot(120.0, 0.5)), 120.0);
        assert_eq!(upright.moved(vec2(5.0, -8.0)), 8.0);
        let upper = Strip {
            rect,
            shape: Shape::Upper,
        };
        assert_eq!(upper.along(upper.spot(12.0, 0.5)), 12.0);
        // Stacked, both start from the edge that they share.
        assert_eq!(upper.level(0.5)[1], 1.0);
        assert_eq!(
            Strip {
                rect,
                shape: Shape::Lower
            }
            .level(0.5)[0],
            0.0
        );
    }

    #[test]
    fn extended_view_leaves_room_for_the_library() {
        assert_eq!(View::Extended.height(200.0), 62.0);
        assert_eq!(View::Extended.height(310.0), 100.0);
        assert_eq!(View::Extended.height(2000.0), 160.0);
    }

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
