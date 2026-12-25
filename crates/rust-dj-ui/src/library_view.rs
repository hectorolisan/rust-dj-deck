//! Playlists and tracks.

use crate::i18n::t;
use crate::theme::Palette;
use crate::{files, widgets};
use eframe::egui::{self, Align, Align2, FontId, Key as Press, Rect, RichText, Sense, pos2, vec2};
use rust_dj_core::analysis::Key;
use rust_dj_core::controller::Event;
use rust_dj_core::deck::Grid;
use rust_dj_core::library::{Library, Playlist, Row};
use std::collections::HashSet;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Title,
    Artist,
    Bpm,
    Key,
    Time,
}

/// What plays now, to look for tracks that go with it.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Playing {
    pub key: Option<Key>,
    /// As it sounds, with the tempo fader.
    pub bpm: Option<f64>,
}

pub enum Action {
    Load(usize, i64),
    Show(PathBuf),
    Remove(i64),
    /// Out of the library and to the trash.
    Delete(i64, PathBuf),
    AddFiles,
    AddFolder,
}

pub struct LibraryView {
    rows: Vec<Row>,
    /// Title and artist of each row as they are searched and sorted: working them out is slow.
    folded: Vec<[String; 2]>,
    playlists: Vec<Playlist>,
    /// Shown playlist, everything if none.
    playlist: Option<i64>,
    members: Vec<i64>,
    /// Indexes of `rows` on screen.
    shown: Vec<usize>,
    pub search: String,
    sort: (Sort, bool),
    selected: Option<i64>,
    /// The knob of the board moves through the playlists instead of the tracks.
    side: bool,
    reveal: bool,
    new_playlist: String,
    revision: u64,
    filtered_for: Option<(Playing, f64)>,
    focus_search: bool,
}

/// Lowercase without accents, to compare what people type.
fn fold(text: &str) -> String {
    let plain = |c| match c {
        'á' | 'à' | 'ä' | 'â' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        c => c,
    };
    text.chars().flat_map(char::to_lowercase).map(plain).collect()
}

fn matches(folded: &[String], words: &[String]) -> bool {
    words
        .iter()
        .all(|w| folded.iter().any(|text| text.contains(w.as_str())))
}

/// The tempo fader reaches from one tempo to the other, also at half or double time.
fn reaches(ours: f64, theirs: f64, range: f64) -> bool {
    [0.5, 1.0, 2.0]
        .iter()
        .any(|m| (theirs / (ours * m) - 1.0).abs() <= range)
}

/// Same key, or next to it on the Camelot wheel.
fn mix_color(playing: Key, other: Key) -> Option<&'static str> {
    if playing == other {
        Some("green")
    } else {
        playing.mixes_with(other).then_some("yellow")
    }
}

fn goes_with(row: &Row, playing: Playing, range: f64) -> bool {
    let key = playing.key.zip(row.key).is_some_and(|(a, b)| a.mixes_with(b));
    let tempo = playing
        .bpm
        .zip(row.grid)
        .is_some_and(|(a, Grid { bpm, .. })| reaches(bpm, a, range));
    key && tempo
}

fn order(rows: &[Row], folded: &[[String; 2]], shown: &mut [usize], (by, down): (Sort, bool)) {
    // Tracks without the value go last in both directions.
    let number = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (Some(a), Some(b)) if down => b.total_cmp(&a),
        (Some(a), Some(b)) => a.total_cmp(&b),
        (a, b) => b.is_some().cmp(&a.is_some()),
    };
    shown.sort_by(|&a, &b| {
        let ([title, artist], [other_title, other_artist]) = (&folded[a], &folded[b]);
        let (a, b) = (&rows[a], &rows[b]);
        let words = match by {
            Sort::Title => title.cmp(other_title),
            Sort::Artist => artist.cmp(other_artist).then_with(|| title.cmp(other_title)),
            Sort::Bpm => return number(a.grid.map(|g| g.bpm), b.grid.map(|g| g.bpm)),
            Sort::Time => return number(a.seconds, b.seconds),
            Sort::Key => {
                let wheel = |r: &Row| r.key.map(|k| f64::from(k.hour()) + if k.0 < 12 { 0.5 } else { 0.0 });
                return number(wheel(a), wheel(b));
            }
        };
        if down { words.reverse() } else { words }
    });
}

impl LibraryView {
    pub fn new() -> Self {
        Self {
            rows: vec![],
            folded: vec![],
            playlists: vec![],
            playlist: None,
            members: vec![],
            shown: vec![],
            search: String::new(),
            sort: (Sort::Artist, false),
            selected: None,
            side: false,
            reveal: false,
            new_playlist: String::new(),
            revision: 0,
            filtered_for: None,
            focus_search: false,
        }
    }

    pub fn selected(&self) -> Option<&Row> {
        self.rows.iter().find(|r| Some(r.id) == self.selected)
    }

    /// Reads the database again when `revision` moves.
    pub fn refresh(&mut self, library: &Library, revision: u64) -> rust_dj_core::Result<()> {
        if revision == self.revision {
            return Ok(());
        }
        self.revision = revision;
        self.set_rows(library.tracks()?);
        self.playlists = library.playlists()?;
        self.members = self
            .playlist
            .map(|id| library.playlist(id))
            .transpose()?
            .unwrap_or_default();
        self.filter();
        Ok(())
    }

    fn set_rows(&mut self, rows: Vec<Row>) {
        self.folded = rows.iter().map(|r| [fold(&r.title), fold(&r.artist)]).collect();
        self.rows = rows;
    }

    /// Only tracks that go with this one, or all of them.
    pub fn assist(&mut self, playing: Option<(Playing, f64)>) {
        if self.filtered_for != playing {
            self.filtered_for = playing;
            self.filter();
        }
    }

    fn filter(&mut self) {
        let words: Vec<String> = fold(&self.search).split_whitespace().map(String::from).collect();
        let members: HashSet<i64> = self.members.iter().copied().collect();
        self.shown = (0..self.rows.len())
            .filter(|&i| {
                let row = &self.rows[i];
                (self.playlist.is_none() || members.contains(&row.id))
                    && matches(&self.folded[i], &words)
                    && self.filtered_for.is_none_or(|(p, range)| goes_with(row, p, range))
            })
            .collect();
        order(&self.rows, &self.folded, &mut self.shown, self.sort);
    }

    fn move_by(&mut self, steps: i32) {
        if self.shown.is_empty() {
            return;
        }
        let at = self.shown.iter().position(|&i| Some(self.rows[i].id) == self.selected);
        let last = self.shown.len() as i32 - 1;
        let to = at.map_or(0, |at| (at as i32 + steps).clamp(0, last));
        self.selected = Some(self.rows[self.shown[to as usize]].id);
        self.reveal = true;
    }

    fn open(&mut self, playlist: Option<i64>) {
        self.playlist = playlist;
        // Reads the members in the next `refresh`.
        self.revision = 0;
    }

    fn move_side(&mut self, steps: i32) {
        // Everything comes before the playlists.
        let at = self
            .playlists
            .iter()
            .position(|l| Some(l.id) == self.playlist)
            .map_or(0, |i| i as i32 + 1);
        let to = (at + steps).clamp(0, self.playlists.len() as i32);
        self.open((to > 0).then(|| self.playlists[to as usize - 1].id));
    }

    /// Turns of the knob of the board.
    pub fn control(&mut self, event: Event) {
        match event {
            Event::Browse(steps) if self.side => self.move_side(steps),
            Event::Browse(steps) => self.move_by(steps),
            Event::Page(steps) => self.move_by(steps * 10),
            Event::Focus => self.side = !self.side,
            _ => {}
        }
    }

    pub fn focus_search(&mut self) {
        self.focus_search = true;
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, p: &Palette, library: &Library) -> rust_dj_core::Result<Option<Action>> {
        let mut action = None;
        let mut open = None;
        let mut delete = None;
        egui::ScrollArea::vertical()
            .id_salt("playlists")
            .max_height((ui.available_height() - 66.0).max(40.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let all = RichText::new(format!("{} ({})", t("All", "Todas"), self.rows.len()));
                if ui.selectable_label(self.playlist.is_none(), all).clicked() {
                    open = Some(None);
                }
                for list in &self.playlists {
                    let label = ui.selectable_label(self.playlist == Some(list.id), &list.name);
                    if label.clicked() {
                        open = Some(Some(list.id));
                    }
                    label.context_menu(|ui| {
                        if ui.button(t("Delete playlist", "Eliminar playlist")).clicked() {
                            delete = Some(list.id);
                        }
                    });
                }
            });
        if let Some(playlist) = open {
            self.open(playlist);
        }
        if let Some(id) = delete {
            library.delete_playlist(id)?;
            self.open(self.playlist.filter(|p| *p != id));
        }
        let hint = t("New playlist", "Nueva playlist");
        let field = widgets::field(ui, p, &mut self.new_playlist, hint, ui.available_width() - 16.0);
        if field.lost_focus() && ui.input(|i| i.key_pressed(Press::Enter)) {
            let name = self.new_playlist.trim();
            if !name.is_empty() {
                let id = library.create_playlist(name)?;
                self.new_playlist.clear();
                self.open(Some(id));
            }
        }
        ui.horizontal(|ui| {
            if ui.button(t("+ Folder", "+ Carpeta")).clicked() {
                action = Some(Action::AddFolder);
            }
            if ui.button(t("+ Files", "+ Archivos")).clicked() {
                action = Some(Action::AddFiles);
            }
        });
        Ok(action)
    }

    fn header(&mut self, ui: &mut egui::Ui, p: &Palette, columns: &[(Sort, &str, f32)]) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
        let mut x = rect.left() + 8.0;
        for &(sort, name, width) in columns {
            let area = Rect::from_min_size(pos2(x, rect.top()), vec2(width, rect.height()));
            let r = ui.interact(area, ui.scope_id().with(name), Sense::click());
            let on = self.sort.0 == sort;
            let arrow = match (on, self.sort.1) {
                (false, _) => "",
                (true, false) => " ↑",
                (true, true) => " ↓",
            };
            ui.painter_at(area).text(
                area.left_center(),
                Align2::LEFT_CENTER,
                format!("{name}{arrow}"),
                FontId::proportional(11.0),
                if on || r.hovered() { p.fg } else { p.muted },
            );
            if r.clicked() {
                self.sort = (sort, on && !self.sort.1);
                self.filter();
            }
            x += width;
        }
    }

    fn table(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        library: &Library,
        playing: Playing,
    ) -> rust_dj_core::Result<Option<Action>> {
        const ROW: f32 = 30.0;
        let mut result = Ok(());
        let mut action = None;
        let free = ui.available_width() - 210.0;
        let columns = [
            (Sort::Title, t("Title", "Título"), free * 0.58),
            (Sort::Artist, t("Artist", "Artista"), free * 0.42),
            (Sort::Bpm, "BPM", 70.0),
            (Sort::Key, t("Key", "Tono"), 70.0),
            (Sort::Time, t("Time", "Tiempo"), 60.0),
        ];
        self.header(ui, p, &columns);
        // Stripes touch each other.
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut scroll = egui::ScrollArea::vertical().id_salt("tracks").auto_shrink(false);
        if std::mem::take(&mut self.reveal) {
            let at = self.shown.iter().position(|&i| Some(self.rows[i].id) == self.selected);
            let middle = ui.available_height() / 2.0;
            scroll = scroll.vertical_scroll_offset((at.unwrap_or(0) as f32 * ROW - middle).max(0.0));
        }
        let mut changed = false;
        scroll.show_rows(ui, ROW, self.shown.len(), |ui, range| {
            for at in range {
                let row = &self.rows[self.shown[at]];
                let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                r.widget_info(|| {
                    let on = Some(row.id) == self.selected;
                    egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, on, &row.title)
                });
                let fill = if Some(row.id) == self.selected {
                    p.brand.gamma_multiply(0.25)
                } else if r.hovered() {
                    p.border.gamma_multiply(0.6)
                } else if at % 2 == 0 {
                    p.fg.gamma_multiply(0.05)
                } else {
                    egui::Color32::TRANSPARENT
                };
                ui.painter().rect_filled(rect, 6, fill);
                let mixes = playing.key.zip(row.key).and_then(|(a, b)| mix_color(a, b));
                let broken = row.seconds == Some(0.0);
                let cells = [
                    row.title.clone(),
                    row.artist.clone(),
                    row.grid.map_or("-".into(), |g| format!("{:.1}", g.bpm)),
                    row.key.map_or("-".into(), |k| format!("{} {}", k.camelot(), k.name())),
                    match row.seconds {
                        Some(s) if s > 0.0 => widgets::time(s, false),
                        Some(_) => "error".into(),
                        None => "...".into(),
                    },
                ];
                let mut x = rect.left() + 8.0;
                for (n, (text, (_, _, width))) in cells.into_iter().zip(columns).enumerate() {
                    let area = Rect::from_min_size(pos2(x, rect.top()), vec2(width - 6.0, ROW));
                    let color = match n {
                        _ if broken => p.muted.gamma_multiply(0.6),
                        0 => p.fg,
                        3 => mixes.map_or(p.muted, |c| p.tint(c)),
                        _ => p.muted,
                    };
                    ui.painter_at(area).text(
                        area.left_center(),
                        Align2::LEFT_CENTER,
                        text,
                        FontId::proportional(12.0),
                        color,
                    );
                    x += width;
                }
                if r.clicked() || r.secondary_clicked() {
                    self.selected = Some(row.id);
                    self.side = false;
                }
                r.context_menu(|ui| {
                    for (deck, name) in ["A", "B"].iter().enumerate() {
                        if ui.button(format!("{} {name}", t("Load on", "Cargar en"))).clicked() {
                            action = Some(Action::Load(deck, row.id));
                        }
                    }
                    ui.menu_button(t("Add to", "Añadir a"), |ui| {
                        if self.playlists.is_empty() {
                            ui.label(t("No playlists", "No hay playlists"));
                        }
                        for list in &self.playlists {
                            if ui.button(&list.name).clicked() {
                                result = library.add_to_playlist(list.id, row.id);
                                changed = true;
                            }
                        }
                    });
                    if let Some(list) = self.playlist
                        && ui.button(t("Remove from playlist", "Quitar de la playlist")).clicked()
                    {
                        result = library.remove_from_playlist(list, row.id);
                        changed = true;
                    }
                    if ui.button(files::show_name()).clicked() {
                        action = Some(Action::Show(row.path.clone()));
                    }
                    let forget = t(
                        "Remove from library (keeps the file)",
                        "Quitar de la librería (conserva el archivo)",
                    );
                    if ui.button(forget).clicked() {
                        action = Some(Action::Remove(row.id));
                    }
                    let delete = RichText::new(t(
                        "Delete file (moves it to the trash)",
                        "Eliminar archivo (va a la papelera)",
                    ))
                    .color(p.tint("red"));
                    if ui.button(delete).clicked() {
                        action = Some(Action::Delete(row.id, row.path.clone()));
                    }
                });
            }
        });
        if changed {
            self.revision = 0;
        }
        result.map(|()| action)
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        library: &Library,
        playing: Playing,
    ) -> rust_dj_core::Result<Option<Action>> {
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            let side = ui.allocate_ui_with_layout(vec2(190.0, height), egui::Layout::top_down(Align::Min), |ui| {
                self.sidebar(ui, p, library)
            });
            let tracks = ui.vertical(|ui| {
                let hint = t("Search (Ctrl+F)", "Buscar (Ctrl+F)");
                let search = widgets::field(ui, p, &mut self.search, hint, ui.available_width() - 16.0);
                if search.changed() {
                    self.filter();
                }
                if std::mem::take(&mut self.focus_search) {
                    search.request_focus();
                }
                if self.rows.is_empty() {
                    ui.add_space(20.0);
                    ui.label(t(
                        "Drop your music here or add a folder",
                        "Arrastrar música aquí o añadir una carpeta",
                    ));
                    return Ok(None);
                }
                if self.shown.is_empty() && self.filtered_for.is_some() {
                    ui.label(t(
                        "No track matches the key and tempo of the one playing",
                        "Ninguna canción encaja en tono y tempo con la que suena",
                    ));
                }
                self.table(ui, p, library, playing)
            });
            Ok(side.inner?.or(tracks.inner?))
        })
        .inner
    }

    /// Arrow keys, when no text field has the keyboard.
    pub fn keys(&mut self, ctx: &egui::Context) {
        let steps =
            ctx.input(|i| i32::from(i.key_pressed(Press::ArrowDown)) - i32::from(i.key_pressed(Press::ArrowUp)));
        if steps != 0 {
            self.move_by(steps);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: i64, title: &str, artist: &str, bpm: Option<f64>, key: Option<u8>) -> Row {
        Row {
            id,
            path: format!("{id}.mp3").into(),
            title: title.into(),
            artist: artist.into(),
            seconds: Some(200.0),
            grid: bpm.map(|bpm| Grid { bpm, first: 0.0 }),
            key: key.and_then(Key::new),
            ..Default::default()
        }
    }

    fn view() -> LibraryView {
        let mut v = LibraryView::new();
        v.set_rows(vec![
            row(1, "Canción", "Zoé", Some(128.0), Some(0)),
            row(2, "Árbol", "Ana", None, None),
            row(3, "Beat", "Ana", Some(64.5), Some(21)),
            row(4, "Drop", "Bob", Some(150.0), Some(0)),
        ]);
        v.filter();
        v
    }

    fn ids(v: &LibraryView) -> Vec<i64> {
        v.shown.iter().map(|&i| v.rows[i].id).collect()
    }

    #[test]
    fn search_ignores_accents_and_order() {
        let mut v = view();
        v.search = "zoe cancion".into();
        v.filter();
        assert_eq!(ids(&v), [1]);
        v.search = "ana".into();
        v.filter();
        assert_eq!(ids(&v), [2, 3]);
    }

    #[test]
    fn sorts_with_missing_values_last() {
        let mut v = view();
        assert_eq!(ids(&v), [2, 3, 4, 1]);
        v.sort = (Sort::Bpm, false);
        v.filter();
        assert_eq!(ids(&v), [3, 1, 4, 2]);
        v.sort = (Sort::Bpm, true);
        v.filter();
        assert_eq!(ids(&v), [4, 1, 3, 2]);
        v.sort = (Sort::Title, true);
        v.filter();
        assert_eq!(ids(&v), [4, 1, 3, 2]);
    }

    #[test]
    fn assistant_wants_key_and_tempo() {
        let mut v = view();
        let playing = Playing {
            key: Key::new(0),
            bpm: Some(126.0),
        };
        v.assist(Some((playing, 0.08)));
        // Same key at 128, and the relative minor at half time. 150 is too far.
        assert_eq!(ids(&v), [3, 1]);
        v.assist(None);
        assert_eq!(v.shown.len(), 4);
    }

    #[test]
    fn keys_are_colored_like_the_wheel() {
        let from = Key::new(0).unwrap();
        let of = |color| {
            let keys = (0..24).filter_map(Key::new).filter(|k| mix_color(from, *k) == color);
            keys.map(Key::camelot).collect::<Vec<_>>()
        };
        assert_eq!(of(Some("green")), ["8B"]);
        let mut near = of(Some("yellow"));
        near.sort();
        assert_eq!(near, ["7B", "8A", "9B"]);
        assert_eq!(of(None).len(), 20);
    }

    #[test]
    fn knob_moves_the_selection() {
        let mut v = view();
        v.control(Event::Browse(1));
        assert_eq!(v.selected, Some(2));
        v.control(Event::Browse(1));
        v.control(Event::Page(1));
        assert_eq!(v.selected, Some(1));
        v.control(Event::Browse(-1));
        assert_eq!(v.selected, Some(4));
        v.playlists = vec![Playlist {
            id: 9,
            name: "Friday".into(),
        }];
        v.control(Event::Focus);
        v.control(Event::Browse(1));
        v.control(Event::Browse(1));
        assert_eq!(v.playlist, Some(9));
        v.control(Event::Browse(-1));
        assert_eq!(v.playlist, None);
    }
}
