//! Painted controls of the decks and the mixer.

use crate::theme::{self, Palette};
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Shape, Stroke, Vec2, pos2, vec2};
use std::f32::consts::{FRAC_PI_4, PI};

pub fn card<R>(ui: &mut egui::Ui, p: &Palette, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(12)
        .inner_margin(10)
        .show(ui, add)
        .inner
}

/// Text field in the look of the cards.
pub fn field(ui: &mut egui::Ui, p: &Palette, text: &mut String, hint: &str, width: f32) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(egui::RichText::new(hint).color(p.muted))
            .background_color(p.card)
            .margin(egui::Margin::symmetric(8, 4))
            .desired_width(width),
    )
}

/// Button that lights up in its own color.
pub struct Pad<'a> {
    pub text: &'a str,
    /// Small line under the text.
    pub note: &'a str,
    pub color: Color32,
    pub on: bool,
    pub enabled: bool,
    pub soft: bool,
}

impl<'a> Pad<'a> {
    pub fn new(text: &'a str, color: Color32, on: bool) -> Self {
        Self {
            text,
            note: "",
            color,
            on,
            enabled: true,
            soft: false,
        }
    }

    /// Tinted instead of filled when it is on, for what is on most of the time.
    pub fn soft(mut self) -> Self {
        self.soft = true;
        self
    }

    pub fn note(mut self, note: &'a str) -> Self {
        self.note = note;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Reports the press and the release too: CUE plays while it is held.
    pub fn show(self, ui: &mut egui::Ui, size: Vec2) -> egui::Response {
        let sense = if self.enabled { Sense::click() } else { Sense::hover() };
        let (rect, response) = ui.allocate_exact_size(size, sense);
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, self.enabled, self.on, self.text));
        let p = theme::palette(ui.ctx().theme());
        let held = response.is_pointer_button_down_on();
        // Color is for what is on or under the pointer: the rest stays quiet.
        let (fill, edge, text) = match (self.on, self.enabled) {
            (true, _) if self.soft => (self.color.gamma_multiply(0.22), self.color.gamma_multiply(0.8), p.fg),
            (true, _) => (self.color, self.color, contrast(self.color)),
            (false, true) if held => (self.color.gamma_multiply(0.45), self.color, p.fg),
            (false, true) if response.hovered() => (self.color.gamma_multiply(0.15), self.color, p.fg),
            (false, true) => (p.fg.gamma_multiply(0.04), p.border, p.fg),
            (false, false) => (Color32::TRANSPARENT, p.border, p.muted.gamma_multiply(0.5)),
        };
        let painter = ui.painter();
        painter.rect(rect, 6, fill, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
        if response.has_focus() {
            painter.rect_stroke(rect, 6, Stroke::new(2.0, p.fg), egui::StrokeKind::Inside);
        }
        let lines = if self.note.is_empty() {
            [(self.text, 11.0, 0.0), ("", 9.0, 0.0)]
        } else {
            [(self.text, 11.0, -6.0), (self.note, 9.0, 7.0)]
        };
        for (line, size, y) in lines {
            let at = rect.center() + vec2(0.0, y);
            painter.text(at, Align2::CENTER_CENTER, line, FontId::proportional(size), text);
        }
        response
    }
}

/// Draws in an exact place of the parent.
pub fn at<R>(ui: &mut egui::Ui, rect: Rect, layout: egui::Layout, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    // A scope would move the cursor of the parent.
    add(&mut ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout)))
}

/// Small line by the row that the pads of the board play now.
pub fn mark_pads(ui: &egui::Ui, row: Rect, color: Color32) {
    let height = row.y_range().shrink(row.height() / 4.0);
    ui.painter().vline(row.left() - 5.0, height, Stroke::new(2.0, color));
}

/// The fonts have no star and no check mark.
pub fn star(painter: &egui::Painter, center: Pos2, radius: f32, color: Color32) {
    let points: Vec<Pos2> = (0..10)
        .map(|i| {
            let far = if i % 2 == 0 { radius } else { radius * 0.45 };
            center + far * egui::Vec2::angled(std::f32::consts::PI * (i as f32 / 5.0 - 0.5))
        })
        .collect();
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(center, color);
    for (i, point) in points.iter().enumerate() {
        mesh.colored_vertex(*point, color);
        mesh.add_triangle(0, i as u32 + 1, (i as u32 + 1) % 10 + 1);
    }
    painter.add(mesh);
    // Smooths the border.
    painter.add(egui::Shape::closed_line(points, Stroke::new(1.0, color)));
}

pub fn check(painter: &egui::Painter, center: Pos2, color: Color32) {
    let points = [(-4.0, 0.0), (-1.0, 3.0), (4.0, -3.0)].map(|(x, y)| center + vec2(x, y));
    painter.add(egui::Shape::line(points.to_vec(), Stroke::new(1.5, color)));
}

/// Black or white, whatever reads better on `color`.
pub fn contrast(color: Color32) -> Color32 {
    let luma = 0.299 * f32::from(color.r()) + 0.587 * f32::from(color.g()) + 0.114 * f32::from(color.b());
    if luma > 140.0 { Color32::BLACK } else { Color32::WHITE }
}

fn arc(center: Pos2, radius: f32, from: f32, to: f32) -> Vec<Pos2> {
    (0..=24)
        .map(|i| center + radius * Vec2::angled(from + (to - from) * i as f32 / 24.0))
        .collect()
}

/// Marks printed along a control in `parts` equal pieces: place, color and if it is a long one, at the ends and the middle.
fn marks(p: &Palette, parts: usize) -> impl Iterator<Item = (f32, Color32, bool)> {
    let (long, short) = (p.muted, p.muted.gamma_multiply(0.5));
    (0..=parts).filter(move |_| parts > 0).map(move |i| {
        let main = i * 2 % parts == 0;
        (i as f32 / parts as f32, if main { long } else { short }, main)
    })
}

/// Knob from 0 to 1, neutral at `home`: the middle, or the end for a volume. Drag to turn, double click to reset.
/// Returns the new value.
pub fn knob(ui: &mut egui::Ui, p: &Palette, label: &str, value: f32, home: f32, color: Color32) -> Option<f32> {
    const RADIUS: f32 = 12.0;
    let (rect, response) = ui.allocate_exact_size(vec2(44.0, 46.0), Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::slider(true, f64::from(value), label));
    let center = pos2(rect.center().x, rect.top() + RADIUS + 5.0);
    let angle = |v: f32| 3.0 * FRAC_PI_4 + v * 1.5 * PI;
    let painter = ui.painter();
    for (v, ink, long) in marks(p, 8) {
        let way = Vec2::angled(angle(v));
        let end = RADIUS + if long { 5.5 } else { 4.5 };
        painter.line_segment(
            [center + way * (RADIUS + 2.5), center + way * end],
            Stroke::new(1.0, ink),
        );
    }
    painter.add(Shape::line(
        arc(center, RADIUS, angle(0.0), angle(1.0)),
        Stroke::new(3.0, p.border),
    ));
    let from = if home == 1.0 { 0.0 } else { home };
    if (value - from).abs() > 0.004 {
        painter.add(Shape::line(
            arc(center, RADIUS, angle(from), angle(value)),
            Stroke::new(3.0, color),
        ));
    }
    let hand = Vec2::angled(angle(value));
    let ink = if response.hovered() || response.dragged() {
        p.fg
    } else {
        p.muted
    };
    painter.line_segment(
        [center + hand * 4.0, center + hand * (RADIUS - 3.0)],
        Stroke::new(2.0, ink),
    );
    painter.text(
        rect.center_bottom(),
        Align2::CENTER_BOTTOM,
        label,
        FontId::proportional(10.0),
        p.muted,
    );
    if response.double_clicked() {
        return Some(home);
    }
    let turned = -response.drag_delta().y / 150.0;
    (turned != 0.0).then(|| (value + turned).clamp(0.0, 1.0))
}

/// One choice out of a few, in a row of equal cells `width` wide.
pub fn segments<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    p: &Palette,
    name: &str,
    options: &[(T, &str)],
    value: &mut T,
    width: f32,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 22.0), Sense::hover());
    ui.painter().rect_filled(rect, 7, p.fg.gamma_multiply(0.07));
    let cell = vec2(width / options.len() as f32, rect.height());
    for (i, (option, text)) in options.iter().enumerate() {
        let place = Rect::from_min_size(rect.min + vec2(cell.x * i as f32, 0.0), cell);
        let response = ui.interact(place, ui.scope_id().with((name, i)), Sense::click());
        let on = *value == *option;
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, *text));
        let painter = ui.painter();
        let (fill, ink) = match (on, response.hovered()) {
            (true, _) => (p.fg, p.bg),
            (false, true) => (p.fg.gamma_multiply(0.1), p.fg),
            (false, false) => (Color32::TRANSPARENT, p.muted),
        };
        painter.rect_filled(place.shrink(2.0), 5, fill);
        if response.has_focus() {
            painter.rect_stroke(place, 7, Stroke::new(2.0, p.fg), egui::StrokeKind::Inside);
        }
        painter.text(
            place.center(),
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(11.0),
            ink,
        );
        if response.clicked() {
            *value = *option;
        }
    }
}

/// Headphones, as printed on the board. The fonts do not have them.
pub fn headphones(ui: &egui::Ui, center: Pos2, color: Color32) {
    let painter = ui.painter();
    let band = arc(center + vec2(0.0, 1.0), 6.0, PI, 2.0 * PI);
    painter.add(Shape::line(band, Stroke::new(1.5, color)));
    for side in [-1.0, 1.0] {
        let cup = Rect::from_center_size(center + vec2(side * 5.0, 3.5), vec2(3.5, 6.0));
        painter.rect_filled(cup, 1, color);
    }
}

/// Icons of the menu, painted: the fonts do not have them.
#[derive(Clone, Copy)]
pub enum Icon {
    Record,
    Assistant,
    Library,
    Settings,
    Midi,
    Video,
    Fullscreen,
    Window,
}

impl Icon {
    fn paint(self, painter: &egui::Painter, center: Pos2, color: Color32) {
        let stroke = Stroke::new(1.5, color);
        let at = |x: f32, y: f32| center + vec2(x, y);
        match self {
            Self::Record => {
                painter.circle_filled(center, 4.5, theme::palette(painter.ctx().theme()).tint("red"));
            }
            // A big and a small spark.
            Self::Assistant => {
                for (middle, size) in [(at(-1.0, 1.0), 5.5), (at(4.5, -4.5), 2.5)] {
                    for (far, near) in [
                        (vec2(0.0, size), vec2(size * 0.3, 0.0)),
                        (vec2(size, 0.0), vec2(0.0, size * 0.3)),
                    ] {
                        let points = vec![middle + far, middle + near, middle - far, middle - near];
                        painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
                    }
                }
            }
            // Two notes.
            Self::Library => {
                painter.add(Shape::line(
                    vec![at(-2.5, 4.0), at(-2.5, -4.5), at(5.0, -5.5), at(5.0, 3.0)],
                    stroke,
                ));
                painter.circle_filled(at(-4.0, 4.0), 2.2, color);
                painter.circle_filled(at(3.5, 3.0), 2.2, color);
            }
            // Three faders.
            Self::Settings => {
                for (x, y) in [(-4.5, 2.0), (0.0, -2.5), (4.5, 1.0)] {
                    painter.line_segment([at(x, -6.0), at(x, 6.0)], stroke);
                    painter.circle_filled(at(x, y), 2.2, color);
                }
            }
            // The plug.
            Self::Midi => {
                painter.circle_stroke(center, 6.5, stroke);
                for angle in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let away = egui::Vec2::angled(PI * angle) * vec2(3.6, -3.0);
                    painter.circle_filled(center + away + vec2(0.0, 0.5), 1.0, color);
                }
            }
            // A screen that plays.
            Self::Video => {
                let screen = Rect::from_center_size(center, vec2(14.0, 10.0));
                painter.rect_stroke(screen, 2, stroke, egui::StrokeKind::Inside);
                let play = vec![at(-1.5, -2.5), at(2.5, 0.0), at(-1.5, 2.5)];
                painter.add(Shape::convex_polygon(play, color, Stroke::NONE));
            }
            // Four corners that point out, or in to go back to the window.
            Self::Fullscreen | Self::Window => {
                let (from, to) = if matches!(self, Self::Window) {
                    (2.0, 5.5)
                } else {
                    (5.5, 2.0)
                };
                for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                    let corner = [(to, from), (from, from), (from, to)].map(|(dx, dy)| at(x * dx, y * dy));
                    painter.add(Shape::line(corner.to_vec(), stroke));
                }
            }
        }
    }
}

/// Button of the menu, with its icon before the name.
pub fn menu(ui: &mut egui::Ui, icon: Icon, name: &str, on: bool) -> egui::Response {
    let place = egui::IdSalt::new("icon");
    let button = egui::Button::new((egui::Atom::custom(place, Vec2::splat(14.0)), name)).selected(on);
    let button = button.atom_ui(ui);
    if let Some(rect) = button.rect(place) {
        let color = ui.style().interact_selectable(&button.response, on).text_color();
        icon.paint(ui.painter(), rect.center(), color);
    }
    button.response
}

/// Fader from 0 to 1, across the longest side of `size`. Double click goes to `home`. Returns the new value.
pub fn fader(
    ui: &mut egui::Ui,
    p: &Palette,
    label: &str,
    value: f32,
    home: f32,
    size: Vec2,
    parts: usize,
) -> Option<f32> {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::slider(true, f64::from(value), label));
    let upright = size.y > size.x;
    let cap = if upright {
        vec2(size.x.min(24.0), 10.0)
    } else {
        vec2(10.0, size.y.min(24.0))
    };
    let travel = rect.shrink2(cap / 2.0);
    let painter = ui.painter();
    for (v, ink, long) in marks(p, parts) {
        for side in [-1.0, 1.0] {
            let (from, to) = (side * 5.0, side * if long { 12.0 } else { 9.0 });
            let line = if upright {
                let y = travel.bottom() - v * travel.height();
                [pos2(travel.center().x + from, y), pos2(travel.center().x + to, y)]
            } else {
                let x = travel.left() + v * travel.width();
                [pos2(x, travel.center().y + from), pos2(x, travel.center().y + to)]
            };
            painter.line_segment(line, Stroke::new(1.0, ink));
        }
    }
    let at = if upright {
        painter.line_segment(
            [travel.center_top(), travel.center_bottom()],
            Stroke::new(3.0, p.border),
        );
        pos2(travel.center().x, travel.bottom() - value * travel.height())
    } else {
        painter.line_segment(
            [travel.left_center(), travel.right_center()],
            Stroke::new(3.0, p.border),
        );
        pos2(travel.left() + value * travel.width(), travel.center().y)
    };
    let active = response.hovered() || response.dragged();
    let handle = Rect::from_center_size(at, cap);
    painter.rect(
        handle,
        3,
        if active { p.fg } else { p.muted },
        Stroke::new(1.0, p.border),
        egui::StrokeKind::Inside,
    );
    if parts > 0 {
        // Shows which mark it is on.
        let half = if upright {
            vec2(cap.x / 2.0 - 3.0, 0.0)
        } else {
            vec2(0.0, cap.y / 2.0 - 3.0)
        };
        painter.line_segment([at - half, at + half], Stroke::new(1.0, p.bg));
    }
    if response.double_clicked() {
        return Some(home);
    }
    let to = response.interact_pointer_pos().filter(|_| response.dragged())?;
    let v = if upright {
        (travel.bottom() - to.y) / travel.height()
    } else {
        (to.x - travel.left()) / travel.width()
    };
    Some(v.clamp(0.0, 1.0))
}

/// Upright level meter, in decibels.
pub fn meter(ui: &mut egui::Ui, p: &Palette, peak: f32, size: Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 2, p.border);
    let level = level(peak);
    // Green up to -9 dB, yellow up to -1.5 dB, red above.
    let steps = [(0.0, 0.8, "green"), (0.8, 0.967, "yellow"), (0.967, 1.0, "red")];
    for (from, to, color) in steps {
        if level > from {
            let top = rect.bottom() - rect.height() * level.min(to);
            let bottom = rect.bottom() - rect.height() * from;
            let bar = Rect::from_min_max(pos2(rect.left(), top), pos2(rect.right(), bottom));
            painter.rect_filled(bar, CornerRadius::ZERO, p.tint(color));
        }
    }
}

/// -45 dB is empty and full scale is full.
fn level(peak: f32) -> f32 {
    (1.0 + 20.0 * peak.max(1e-6).log10() / 45.0).clamp(0.0, 1.0)
}

/// `3:07.4`, or `3:07` without tenths.
pub fn time(seconds: f64, tenths: bool) -> String {
    let t = (seconds.max(0.0) * 10.0) as u64;
    let (minutes, seconds, tenth) = (t / 600, t / 10 % 60, t % 10);
    if tenths {
        format!("{minutes}:{seconds:02}.{tenth}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// `1/4`, `16`...
pub fn beats(n: f64) -> String {
    if n == 0.75 {
        "3/4".into()
    } else if n < 1.0 {
        format!("1/{}", (1.0 / n).round())
    } else {
        format!("{n}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(time(187.45, true), "3:07.4");
        assert_eq!(time(59.99, false), "0:59");
        assert_eq!(time(-1.0, false), "0:00");
        assert_eq!([0.125, 0.75, 1.0, 16.0].map(beats), ["1/8", "3/4", "1", "16"]);
    }

    #[test]
    fn meter_scale() {
        assert_eq!(level(0.0), 0.0);
        assert_eq!(level(1.0), 1.0);
        assert!((level(10f32.powf(-9.0 / 20.0)) - 0.8).abs() < 1e-3);
    }

    #[test]
    fn text_reads_on_any_pad() {
        assert_eq!(contrast(Color32::YELLOW), Color32::BLACK);
        assert_eq!(contrast(Color32::DARK_BLUE), Color32::WHITE);
    }
}
