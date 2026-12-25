//! Playlists and tracks.

use crate::i18n::t;
use crate::theme::Palette;
use crate::{files, widgets};
use eframe::egui::{self, Align, Align2, FontId, Key as Press, Rect, RichText, Sense, pos2, vec2};
use rust_dj_core::analysis::Key;
use rust_dj_core::controller::Event;
use rust_dj_core::deck::Grid;
use rust_dj_core::jobs::Jobs;
use rust_dj_core::library::{Library, Playlist, Row};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const STARS: u8 = 5;
/// Width of a star.
const STAR: f32 = 13.0;
/// Seconds that a track is marked as played: a night.
const NIGHT: i64 = 12 * 3600;

#[derive(Clone, Copy, PartialEq)]
pub enum Sort {
    /// The order of the playlist, or of the history.
    Manual,
    Title,
    Artist,
    Genre,
    Year,
    Rating,
    Bpm,
    Key,
    Time,
}

/// Columns that can be hidden, in the order of the table.
pub const COLUMNS: [Sort; 6] = [
    Sort::Artist,
    Sort::Genre,
    Sort::Year,
    Sort::Rating,
    Sort::Bpm,
    Sort::Key,
];

impl Sort {
    pub fn name(self) -> &'static str {
        match self {
            Self::Manual => "#",
            Self::Title => t("Title", "Título"),
            Self::Artist => t("Artist", "Artista"),
            Self::Genre => t("Genre", "Género"),
            Self::Year => t("Year", "Año"),
            Self::Rating => t("Rating", "Nota"),
            Self::Bpm => "BPM",
            Self::Key => t("Key", "Tono"),
            Self::Time => t("Time", "Tiempo"),
        }
    }

    /// The title and the artist share what is left.
    fn width(self) -> f32 {
        match self {
            Self::Title | Self::Artist => 0.0,
            Self::Manual => 34.0,
            Self::Genre => 120.0,
            Self::Year => 50.0,
            Self::Rating => f32::from(STARS) * STAR + 15.0,
            Self::Bpm | Self::Key => 70.0,
            Self::Time => 60.0,
        }
    }
}

/// The columns that are on, and the place, the title and the time, which always are.
fn columns(on: [bool; COLUMNS.len()], roomy: bool) -> Vec<Sort> {
    let fits = |c: &Sort| match c {
        Sort::Genre | Sort::Year | Sort::Rating => roomy,
        _ => true,
    };
    let chosen = COLUMNS.into_iter().zip(on).filter(|(_, on)| *on).map(|(c, _)| c);
    let fixed = [Sort::Manual, Sort::Title].into_iter();
    fixed.chain(chosen.filter(fits)).chain([Sort::Time]).collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Shelf {
    All,
    History,
    List(i64),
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
    /// Look for new files in the folders.
    Rescan,
    /// Look for the files that are gone.
    FindLost,
    /// The user says where the file of a track is.
    Locate(i64),
}

pub struct LibraryView {
    rows: Vec<Row>,
    /// Title, artist and genre of each row as they are searched and sorted: working them out is slow.
    folded: Vec<[String; 3]>,
    playlists: Vec<Playlist>,
    shelf: Shelf,
    /// Tracks of the shelf in their order.
    members: Vec<i64>,
    /// Tracks whose file is gone.
    missing: HashSet<i64>,
    /// There are folders to look at again.
    folders: bool,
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

/// The track at `from` goes before the one at `to`.
fn reorder(ids: &mut Vec<i64>, from: usize, to: usize) {
    let id = ids.remove(from);
    ids.insert(if from < to { to - 1 } else { to }, id);
}

/// `members` is the order of the shelf.
fn order(rows: &[Row], folded: &[[String; 3]], members: &[i64], shown: &mut [usize], (by, down): (Sort, bool)) {
    let places: HashMap<i64, usize> = members.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    // Tracks without the value go last in both directions.
    let number = |a: Option<f64>, b: Option<f64>| match (a, b) {
        (Some(a), Some(b)) if down => b.total_cmp(&a),
        (Some(a), Some(b)) => a.total_cmp(&b),
        (a, b) => b.is_some().cmp(&a.is_some()),
    };
    shown.sort_by(|&a, &b| {
        let ([title, artist, genre], [other_title, other_artist, other_genre]) = (&folded[a], &folded[b]);
        let (a, b) = (&rows[a], &rows[b]);
        let words = match by {
            Sort::Manual => places.get(&a.id).cmp(&places.get(&b.id)),
            Sort::Genre => genre.cmp(other_genre).then_with(|| artist.cmp(other_artist)),
            Sort::Year => return number(a.year.map(f64::from), b.year.map(f64::from)),
            // The best ones first.
            Sort::Rating => b.rating.cmp(&a.rating),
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

/// Scroll that leaves a row in the middle, without going past the ends of the list: egui does not stop there by itself.
fn centered(at: usize, rows: usize, row: f32, view: f32) -> f32 {
    let last = (rows as f32 * row - view).max(0.0);
    (at as f32 * row - view / 2.0).clamp(0.0, last)
}

impl LibraryView {
    pub fn new() -> Self {
        Self {
            rows: vec![],
            folded: vec![],
            playlists: vec![],
            shelf: Shelf::All,
            members: vec![],
            missing: HashSet::new(),
            folders: false,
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
    pub fn refresh(&mut self, jobs: &Jobs) -> rust_dj_core::Result<()> {
        let (library, revision) = (&jobs.library, jobs.revision());
        if revision == self.revision {
            return Ok(());
        }
        self.revision = revision;
        self.set_rows(library.tracks()?);
        self.playlists = library.playlists()?;
        self.missing = jobs.missing();
        self.folders = !library.folders()?.is_empty();
        self.members = match self.shelf {
            Shelf::All => vec![],
            Shelf::History => library.history()?,
            Shelf::List(id) => library.playlist(id)?,
        };
        self.filter();
        Ok(())
    }

    fn set_rows(&mut self, rows: Vec<Row>) {
        let genre = |r: &Row| fold(r.genre.as_deref().unwrap_or_default());
        self.folded = rows
            .iter()
            .map(|r| [fold(&r.title), fold(&r.artist), genre(r)])
            .collect();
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
                (self.shelf == Shelf::All || members.contains(&row.id))
                    && matches(&self.folded[i], &words)
                    && self.filtered_for.is_none_or(|(p, range)| goes_with(row, p, range))
            })
            .collect();
        order(&self.rows, &self.folded, &self.members, &mut self.shown, self.sort);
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

    /// The playlist that can be put in order by hand: all of it is on screen, as it is.
    fn sortable(&self) -> Option<i64> {
        let whole = self.sort == (Sort::Manual, false) && self.shown.len() == self.members.len();
        match self.shelf {
            Shelf::List(id) if whole => Some(id),
            _ => None,
        }
    }

    /// Moves a track of the playlist before another place.
    fn place(&mut self, library: &Library, from: usize, to: usize) -> rust_dj_core::Result<()> {
        if let Some(list) = self.sortable() {
            reorder(&mut self.members, from, to);
            library.set_playlist(list, &self.members)?;
            self.filter();
        }
        Ok(())
    }

    fn open(&mut self, shelf: Shelf) {
        if shelf != self.shelf {
            // Everything has no order of its own.
            let own = if shelf == Shelf::All {
                Sort::Artist
            } else {
                Sort::Manual
            };
            self.sort = (own, false);
        }
        self.shelf = shelf;
        // Reads the members in the next `refresh`.
        self.revision = 0;
    }

    fn move_side(&mut self, steps: i32) {
        let lists = self.playlists.iter().map(|l| Shelf::List(l.id));
        let shelves: Vec<Shelf> = [Shelf::All, Shelf::History].into_iter().chain(lists).collect();
        let at = shelves.iter().position(|s| *s == self.shelf).unwrap_or(0) as i32;
        let to = (at + steps).clamp(0, shelves.len() as i32 - 1);
        self.open(shelves[to as usize]);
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
            .max_height(
                (ui.available_height()
                    - if self.folders || !self.missing.is_empty() {
                        96.0
                    } else {
                        66.0
                    })
                .max(40.0),
            )
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let all = RichText::new(format!("{} ({})", t("All", "Todas"), self.rows.len()));
                if ui.selectable_label(self.shelf == Shelf::All, all).clicked() {
                    open = Some(Shelf::All);
                }
                let history = ui.selectable_label(self.shelf == Shelf::History, t("History", "Historial"));
                if history.clicked() {
                    open = Some(Shelf::History);
                }
                for list in &self.playlists {
                    let label = ui.selectable_label(self.shelf == Shelf::List(list.id), &list.name);
                    if label.clicked() {
                        open = Some(Shelf::List(list.id));
                    }
                    label.context_menu(|ui| {
                        if ui.button(t("Delete playlist", "Eliminar playlist")).clicked() {
                            delete = Some(list.id);
                        }
                    });
                }
            });
        if let Some(shelf) = open {
            self.open(shelf);
        }
        if let Some(id) = delete {
            library.delete_playlist(id)?;
            let gone = self.shelf == Shelf::List(id);
            self.open(if gone { Shelf::All } else { self.shelf });
        }
        let hint = t("New playlist", "Nueva playlist");
        let field = widgets::field(ui, p, &mut self.new_playlist, hint, ui.available_width() - 16.0);
        if field.lost_focus() && ui.input(|i| i.key_pressed(Press::Enter)) {
            let name = self.new_playlist.trim();
            if !name.is_empty() {
                let id = library.create_playlist(name)?;
                self.new_playlist.clear();
                self.open(Shelf::List(id));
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
        ui.horizontal(|ui| {
            let help = t(
                "Look for new files in the folders",
                "Busca archivos nuevos en las carpetas",
            );
            if self.folders && ui.button(t("Rescan", "Reescanear")).on_hover_text(help).clicked() {
                action = Some(Action::Rescan);
            }
            let help = t(
                "Files that are not where they were: choose the folder to look for them",
                "Archivos que ya no están donde estaban: elegir la carpeta donde buscarlos",
            );
            let lost = format!("{} ({})", t("Lost", "Perdidas"), self.missing.len());
            if !self.missing.is_empty() && ui.button(lost).on_hover_text(help).clicked() {
                action = Some(Action::FindLost);
            }
        });
        Ok(action)
    }

    fn header(&mut self, ui: &mut egui::Ui, p: &Palette, columns: &[(Sort, f32)]) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
        let mut x = rect.left() + 8.0;
        for &(sort, width) in columns {
            let name = sort.name();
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
        on: [bool; COLUMNS.len()],
    ) -> rust_dj_core::Result<Option<Action>> {
        const ROW: f32 = 30.0;
        let mut result = Ok(());
        let mut action = None;
        let room = ui.available_width();
        let columns = columns(on, room > 800.0);
        let free = room - 10.0 - columns.iter().map(|c| c.width()).sum::<f32>();
        let title = if columns.contains(&Sort::Artist) { 0.58 } else { 1.0 };
        let columns: Vec<(Sort, f32)> = columns
            .into_iter()
            .map(|c| match c {
                Sort::Title => (c, free * title),
                Sort::Artist => (c, free * (1.0 - title)),
                _ => (c, c.width()),
            })
            .collect();
        self.header(ui, p, &columns);
        // Stripes touch each other.
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut scroll = egui::ScrollArea::vertical().id_salt("tracks").auto_shrink(false);
        if std::mem::take(&mut self.reveal) {
            let at = self.shown.iter().position(|&i| Some(self.rows[i].id) == self.selected);
            let offset = centered(at.unwrap_or(0), self.shown.len(), ROW, ui.available_height());
            scroll = scroll.vertical_scroll_offset(offset);
        }
        let mut changed = false;
        // From where to where a track of the playlist goes.
        let mut moved = None;
        let sense = if self.sortable().is_some() {
            Sense::click_and_drag()
        } else {
            Sense::click()
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        scroll.show_rows(ui, ROW, self.shown.len(), |ui, range| {
            for at in range {
                let row = &self.rows[self.shown[at]];
                let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), sense);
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
                let missing = self.missing.contains(&row.id);
                let broken = missing || row.seconds == Some(0.0);
                let played = row.played.is_some_and(|at| now - at < NIGHT);
                let mut x = rect.left() + 8.0;
                let mut stars = Rect::NOTHING;
                for &(sort, width) in &columns {
                    let area = Rect::from_min_size(pos2(x, rect.top()), vec2(width - 6.0, ROW));
                    x += width;
                    let text = match sort {
                        Sort::Manual => (at + 1).to_string(),
                        Sort::Title => row.title.clone(),
                        Sort::Artist => row.artist.clone(),
                        Sort::Genre => row.genre.clone().unwrap_or_default(),
                        Sort::Year => row.year.map_or(String::new(), |y| y.to_string()),
                        Sort::Rating => {
                            stars = area;
                            String::new()
                        }
                        Sort::Bpm => row.grid.map_or("-".into(), |g| format!("{:.1}", g.bpm)),
                        Sort::Key => row.key.map_or("-".into(), |k| format!("{} {}", k.camelot(), k.name())),
                        Sort::Time => match row.seconds {
                            _ if missing => t("lost", "perdida").into(),
                            Some(s) if s > 0.0 => widgets::time(s, false),
                            Some(_) => "error".into(),
                            None => "...".into(),
                        },
                    };
                    let color = match sort {
                        _ if broken => p.muted.gamma_multiply(0.6),
                        Sort::Title if !played => p.fg,
                        Sort::Key => mixes.map_or(p.muted, |c| p.tint(c)),
                        _ => p.muted,
                    };
                    let mut from = area.left_center();
                    if sort == Sort::Title && played {
                        widgets::check(ui.painter(), from + vec2(5.0, 0.0), p.tint("green"));
                        from.x += 15.0;
                    }
                    let font = FontId::proportional(12.0);
                    ui.painter_at(area).text(from, Align2::LEFT_CENTER, text, font, color);
                }
                // The empty ones only show under the pointer.
                let count = if r.hovered() { STARS } else { row.rating };
                for i in 0..count.min(STARS) {
                    let full = i < row.rating;
                    let color = if full { p.tint("amber") } else { p.border };
                    let center = stars.left_center() + vec2((f32::from(i) + 0.5) * STAR, 0.0);
                    widgets::star(&ui.painter_at(stars), center, 5.0, color);
                }
                if let Some(at) = r.interact_pointer_pos().filter(|at| r.clicked() && stars.contains(*at)) {
                    let star = ((at.x - stars.left()) / STAR).min(f32::from(STARS - 1)) as u8 + 1;
                    // The same one again takes them all away.
                    result = library.set_rating(row.id, if star == row.rating { 0 } else { star });
                    changed = true;
                }
                r.dnd_set_drag_payload(at);
                if r.dnd_hover_payload::<usize>().is_some() {
                    let below = ui
                        .input(|i| i.pointer.hover_pos())
                        .is_some_and(|at| at.y > rect.center().y);
                    let y = if below { rect.bottom() } else { rect.top() };
                    ui.painter().hline(rect.x_range(), y, egui::Stroke::new(2.0, p.brand));
                    if let Some(from) = r.dnd_release_payload::<usize>() {
                        moved = Some((*from, at + usize::from(below)));
                    }
                }
                if r.clicked() || r.secondary_clicked() || r.drag_started() {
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
                    if let Shelf::List(list) = self.shelf
                        && ui.button(t("Remove from playlist", "Quitar de la playlist")).clicked()
                    {
                        result = library.remove_from_playlist(list, row.id);
                        changed = true;
                    }
                    if missing && ui.button(t("Locate file", "Localizar archivo")).clicked() {
                        action = Some(Action::Locate(row.id));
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
        if let Some((from, to)) = moved {
            self.place(library, from, to)?;
        }
        result.map(|()| action)
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        p: &Palette,
        library: &Library,
        playing: Playing,
        columns: [bool; COLUMNS.len()],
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
                self.table(ui, p, library, playing, columns)
            });
            Ok(side.inner?.or(tracks.inner?))
        })
        .inner
    }

    /// Arrow keys, when no text field has the keyboard. With Alt they move the track in its playlist.
    pub fn keys(&mut self, ctx: &egui::Context, library: &Library) -> rust_dj_core::Result<()> {
        let steps =
            ctx.input(|i| i32::from(i.key_pressed(Press::ArrowDown)) - i32::from(i.key_pressed(Press::ArrowUp)));
        if steps == 0 {
            return Ok(());
        }
        if !ctx.input(|i| i.modifiers.alt) {
            self.move_by(steps);
            return Ok(());
        }
        let at = self.members.iter().position(|id| Some(*id) == self.selected);
        if let Some(at) = at.filter(|at| (0..self.members.len() as i32).contains(&(*at as i32 + steps))) {
            self.reveal = true;
            self.place(library, at, if steps > 0 { at + 2 } else { at - 1 })?;
        }
        Ok(())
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
        assert!(v.shelf == Shelf::History);
        v.control(Event::Browse(1));
        v.control(Event::Browse(1));
        assert!(v.shelf == Shelf::List(9) && v.sort.0 == Sort::Manual);
        v.control(Event::Browse(-2));
        assert!(v.shelf == Shelf::All && v.sort.0 == Sort::Artist);
    }

    #[test]
    fn some_columns_are_always_there() {
        let all = columns([true; COLUMNS.len()], true);
        assert!(all.len() == 9 && all[..3] == [Sort::Manual, Sort::Title, Sort::Artist]);
        assert!(columns([false; COLUMNS.len()], true) == [Sort::Manual, Sort::Title, Sort::Time]);
        // Only what fits is there.
        let few = [
            Sort::Manual,
            Sort::Title,
            Sort::Artist,
            Sort::Bpm,
            Sort::Key,
            Sort::Time,
        ];
        assert!(columns([true; COLUMNS.len()], false) == few);
    }

    #[test]
    fn list_stops_at_its_ends() {
        // All of them fit: it stays where it is.
        assert_eq!(centered(6, 7, 30.0, 240.0), 0.0);
        assert_eq!(centered(2, 100, 30.0, 240.0), 0.0);
        assert_eq!(centered(50, 100, 30.0, 240.0), 1380.0);
        assert_eq!(centered(99, 100, 30.0, 240.0), 2760.0);
    }

    #[test]
    fn playlists_have_their_order() {
        let mut v = view();
        v.shelf = Shelf::List(9);
        v.sort = (Sort::Manual, false);
        v.members = vec![3, 1, 4];
        v.filter();
        assert_eq!((ids(&v), v.sortable()), (vec![3, 1, 4], Some(9)));
        reorder(&mut v.members, 0, 2);
        assert_eq!(v.members, [1, 3, 4]);
        reorder(&mut v.members, 2, 0);
        assert_eq!(v.members, [4, 1, 3]);
        reorder(&mut v.members, 1, 3);
        assert_eq!(v.members, [4, 3, 1]);
        // With some of them out of sight it would lose them.
        v.search = "ana".into();
        v.filter();
        assert_eq!((ids(&v), v.sortable()), (vec![3], None));
    }

    #[test]
    fn sorts_by_stars_and_finds_genres() {
        let mut v = view();
        let mut rows = std::mem::take(&mut v.rows);
        rows[0].rating = 3;
        rows[3].rating = 5;
        rows[1].genre = Some("Música House".into());
        v.set_rows(rows);
        v.sort = (Sort::Rating, false);
        v.filter();
        assert_eq!(ids(&v)[..2], [4, 1]);
        v.search = "musica house".into();
        v.filter();
        assert_eq!(ids(&v), [2]);
    }
}
