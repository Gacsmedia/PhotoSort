//! The import window: editable projects and files on the left, preview on the right.

use crate::config::{self, CardDetect, Config, ListDates, RangeStyle, SortColumn, YearFrom};
use crate::copy::{self, Job, JobItem};
use crate::library;
use crate::mpv::{Mpv, wide};
use crate::preview::Loader;
use crate::scan::{self, Item, Kind};
use crate::theme::{self, ACCENT, BAD, INFO, MUTED, WARN};
use chrono::{Datelike, NaiveDate};
use eframe::egui::{
    self, Align, Align2, Color32, ComboBox, FontId, Key, Layout, PopupCloseBehavior, Rect, RichText, Sense, Stroke, StrokeKind, TextEdit,
    TextureHandle, TextureOptions, UiBuilder, ViewportCommand, pos2, vec2,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

/// Secondary text in file rows (dates, sizes).
const SOFT: Color32 = Color32::from_rgb(0xB8, 0xBA, 0xBE);
/// Room for the checkbox before the Name column.
const CHECK_W: f32 = 30.0;
/// Room kept free on the right of a scrolling list, so the scroll bar never covers it.
const SCROLL_GAP: f32 = 16.0;
/// Copied shots shown in the progress window.
const THUMBS: usize = 18;
const SHORTCUTS: &str = "Click: select\nCtrl or Shift + click: select several\nRight-click: move, split, don't import\n\
                         Space: tick or untick\nArrow keys: browse\nClick a column title to sort";
/// Widths of the optional columns; Name takes the rest.
const COL_WIDTHS: [(SortColumn, f32); 5] = [
    (SortColumn::Date, 150.0),
    (SortColumn::Type, 55.0),
    (SortColumn::Format, 85.0),
    (SortColumn::Status, 110.0),
    (SortColumn::Size, 75.0),
];

pub fn run(card: PathBuf) -> eframe::Result {
    let title = format!("PhotoSort - {}", card.display());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(&title)
            .with_inner_size([1440.0, 880.0])
            .with_min_inner_size([980.0, 600.0])
            .with_decorations(false) // the top bar is the title bar, see top_bar
            .with_icon(egui::IconData { rgba: crate::icon_rgba(64), width: 64, height: 64 }),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(&title, options, Box::new(move |cc| Ok(Box::new(App::new(cc, card)))))
}

enum LibMsg {
    Found(usize, PathBuf),
    Done,
}

enum ScanMsg {
    Count(usize),
    Done(Vec<Item>),
}

struct Copying {
    rx: Receiver<copy::Msg>,
    cancel: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
    /// Since when the import is paused (the user is choosing how to go on).
    paused_at: Option<Instant>,
    /// Delete what was copied once the copy thread has stopped.
    delete: bool,
    /// Every file copied so far, and the main folder they are under.
    copied: Vec<PathBuf>,
    root: PathBuf,
    total: u64,
    done: u64,
    files_total: usize,
    files_done: usize,
    file: String,
    started: Instant,
    errors: Vec<String>,
}

struct Finished {
    copied: usize,
    bytes: u64,
    cancelled: bool,
    /// Copied files that were deleted again, at the user's choice.
    deleted: usize,
    errors: Vec<String>,
    folders: Vec<PathBuf>,
}

/// A copied shot in the progress window.
struct Thumb {
    id: usize,
    kind: Kind,
    name: String,
    /// None while loading; Err when there is no picture to show.
    image: Option<Result<TextureHandle, ()>>,
}

enum Phase {
    Scanning(Receiver<ScanMsg>),
    Ready,
    Copying(Copying),
    Done(Finished),
}

struct Group {
    /// First and last shoot day. They follow the files until the user types a date.
    from: NaiveDate,
    to: NaiveDate,
    range_auto: bool,
    /// The date boxes (in the chosen date format).
    from_text: String,
    to_text: String,
    brand: String,
    project: String,
    items: Vec<usize>,
}

impl Group {
    fn new(items: Vec<usize>) -> Self {
        Group {
            from: NaiveDate::default(),
            to: NaiveDate::default(),
            range_auto: true,
            from_text: String::new(),
            to_text: String::new(),
            brand: String::new(),
            project: String::new(),
            items,
        }
    }
}

/// The import window: a choice per project, and settings for this import only.
struct ImportDialog {
    /// One per project, in the order of `groups`.
    targets: Vec<DialogTarget>,
    override_on: bool,
    /// Import settings used when `override_on`.
    cfg: Config,
    /// Project folders in the main folder, newest first.
    recent: Vec<PathBuf>,
}

#[derive(Default)]
struct DialogTarget {
    /// Add to an existing folder instead of creating a new one.
    existing: bool,
    dir: Option<PathBuf>,
    /// What is already in `dir`.
    format: Option<copy::FolderFormat>,
    /// Year folder for a new folder (None: from the settings).
    year: Option<i32>,
    /// Whether that year folder is already there.
    year_note: String,
    /// Where the first photo and video would go.
    preview: Vec<String>,
    /// Inputs `format` and `preview` were made from.
    key: String,
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Import,
    Settings,
}

#[derive(PartialEq, Clone, Copy)]
enum SettingsTab {
    General,
    Dates,
    Folders,
    Import,
    Brands,
    List,
}

impl SettingsTab {
    const ALL: [SettingsTab; 6] = [Self::General, Self::Dates, Self::Folders, Self::Import, Self::Brands, Self::List];

    fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Dates => "Dates",
            Self::Folders => "Folders & file names",
            Self::Import => "Import",
            Self::Brands => "Brands",
            Self::List => "List & preview",
        }
    }
}

enum Action {
    Select { idx: usize, ctrl: bool, shift: bool },
    ToggleInclude(usize),
    SetInclude(bool),
    MoveTo(usize),
    MoveToNew,
    SplitAt(usize),
    MergeUp(usize),
    SelectAll,
}

pub struct App {
    ctx: egui::Context,
    card: PathBuf,
    cfg: Config,
    phase: Phase,
    scanned: usize,
    /// Sorted by capture time, so index order is time order.
    items: Vec<Item>,
    /// Capture time of each item, formatted like Explorer shows dates on this PC.
    dates: Vec<String>,
    /// Shoot day of each item (after midnight can still be the day before).
    days: Vec<NaiveDate>,
    /// Each item's name in lower case and its Format column text: what the list sorts by.
    names: Vec<String>,
    formats: Vec<String>,
    groups: Vec<Group>,
    selected: BTreeSet<usize>,
    cursor: Option<usize>,
    anchor: Option<usize>,
    scroll_to_cursor: bool,
    loader: Loader,
    textures: HashMap<usize, Result<TextureHandle, String>>,
    texture_order: VecDeque<usize>,
    requested_for: Option<usize>,
    hwnd: Option<isize>,
    mpv: Option<Mpv>,
    mpv_error: Option<String>,
    playing: Option<usize>,
    folders: Vec<PathBuf>,
    close_blocked: bool,
    tab: Tab,
    settings_tab: SettingsTab,
    dialog: Option<ImportDialog>,
    /// "Start with Windows", read from the registry when the Settings tab first opens.
    autostart: Option<bool>,
    /// A project's dates were changed: (project, from, to), applied after drawing.
    pending_range: Option<(usize, NaiveDate, NaiveDate)>,
    /// Text box for a new brand (Brands list and the brand dropdowns).
    new_brand: String,
    /// Seek-bar position while the user drags it.
    scrub: Option<f64>,
    /// Files already in the main folder, and where.
    existing: HashMap<usize, PathBuf>,
    /// Running search of the main folder for earlier imports.
    lib_rx: Option<Receiver<LibMsg>>,
    logo: TextureHandle,
    /// Thumbnails of copied shots, newest first.
    thumb_loader: Loader,
    thumbs: VecDeque<Thumb>,
    thumb_count: usize,
    /// The progress window is showing.
    progress_open: bool,
    /// "Multi-day shoot" is ticked: one project with a first and a last day.
    multi_day: bool,
    /// Which files the list shows.
    show: Show,
    /// The volume popup of the player is open; its bar is being dragged.
    volume_open: bool,
    volume_held: bool,
    /// Where the volume popup is, while it is open over the video.
    volume_hole: Option<Rect>,
    /// Year folders found in the main folder, and when each was looked up (see `year_dir`).
    year_dirs: HashMap<(PathBuf, i32), (Instant, PathBuf)>,
}

/// The list's filter.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Show {
    All,
    Ticked,
    Unticked,
}

impl Show {
    const ALL: [Show; 3] = [Show::All, Show::Ticked, Show::Unticked];
    const LABELS: [&str; 3] = ["All", "Ticked", "Unticked"];
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, card: PathBuf) -> Self {
        theme::install(&cc.egui_ctx);
        let ctx = cc.egui_ctx.clone();
        let (tx, rx) = mpsc::channel();
        let root = card.clone();
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let items = scan::scan(&root, &|n| {
                if n % 25 == 0 {
                    let _ = tx.send(ScanMsg::Count(n));
                    wake.request_repaint();
                }
            });
            let _ = tx.send(ScanMsg::Done(items));
            wake.request_repaint();
        });
        let hwnd = cc.window_handle().ok().and_then(|h| match h.as_raw() {
            RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
            _ => None,
        });
        if let Some(h) = hwnd {
            use windows_sys::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
            let round = DWMWCP_ROUND;
            // SAFETY: `h` is this window's own handle, just taken from eframe; `round` is an i32 that outlives the call and 4 is its size.
            unsafe { DwmSetWindowAttribute(h as _, DWMWA_WINDOW_CORNER_PREFERENCE as u32, (&round as *const i32).cast(), 4) };
        }
        let logo =
            ctx.load_texture("logo", egui::ColorImage::from_rgba_unmultiplied([64, 64], &crate::icon_rgba(64)), TextureOptions::LINEAR);
        let thumb_loader = Loader::sized(400, {
            let c = ctx.clone();
            move || c.request_repaint()
        });
        let loader = Loader::new({
            let c = ctx.clone();
            move || c.request_repaint()
        });
        App {
            ctx,
            card,
            cfg: Config::load(),
            phase: Phase::Scanning(rx),
            scanned: 0,
            items: Vec::new(),
            dates: Vec::new(),
            days: Vec::new(),
            names: Vec::new(),
            formats: Vec::new(),
            groups: Vec::new(),
            selected: BTreeSet::new(),
            cursor: None,
            anchor: None,
            scroll_to_cursor: false,
            loader,
            textures: HashMap::new(),
            texture_order: VecDeque::new(),
            requested_for: None,
            hwnd,
            mpv: None,
            mpv_error: None,
            playing: None,
            folders: Vec::new(),
            close_blocked: false,
            tab: Tab::Import,
            settings_tab: SettingsTab::General,
            dialog: None,
            autostart: None,
            pending_range: None,
            new_brand: String::new(),
            scrub: None,
            existing: HashMap::new(),
            lib_rx: None,
            logo,
            thumb_loader,
            thumbs: VecDeque::new(),
            thumb_count: 0,
            progress_open: false,
            multi_day: false,
            show: Show::All,
            volume_open: false,
            volume_held: false,
            volume_hole: None,
            year_dirs: HashMap::new(),
        }
    }

    // ---------- background results ----------

    fn poll(&mut self) {
        let mut scan_done = None;
        let mut copy_done = None;
        let mut copied = Vec::new();
        match &mut self.phase {
            Phase::Scanning(rx) => {
                while let Ok(m) = rx.try_recv() {
                    match m {
                        ScanMsg::Count(n) => self.scanned = n,
                        ScanMsg::Done(items) => scan_done = Some(items),
                    }
                }
            }
            Phase::Copying(c) => {
                while let Ok(m) = c.rx.try_recv() {
                    match m {
                        copy::Msg::Progress { bytes_done, file } => {
                            c.done = bytes_done;
                            c.file = file;
                        }
                        copy::Msg::Copied { src, dst, main } => {
                            c.files_done += 1;
                            c.copied.push(dst.clone());
                            if main {
                                copied.push((src, dst));
                            }
                        }
                        copy::Msg::Error(e) => c.errors.push(e),
                        copy::Msg::Finished { copied, bytes, cancelled } => {
                            let delete = c.delete.then(|| (std::mem::take(&mut c.copied), c.root.clone()));
                            copy_done = Some((copied, bytes, cancelled, std::mem::take(&mut c.errors), delete))
                        }
                    }
                }
            }
            _ => {}
        }
        if let Some(items) = scan_done {
            self.finish_scan(items);
        }
        for (src, dst) in copied {
            self.add_thumb(&src, &dst);
        }
        while let Ok(l) = self.thumb_loader.rx.try_recv() {
            if let Some(t) = self.thumbs.iter_mut().find(|t| t.id == l.idx) {
                let image = l.image.map(|img| self.ctx.load_texture(format!("thumb-{}", l.idx), img, TextureOptions::LINEAR));
                t.image = Some(image.map_err(|_| ()));
            }
        }
        if let Some((copied, bytes, cancelled, errors, delete)) = copy_done {
            let mut deleted = 0;
            if let Some((files, root)) = delete {
                deleted = copy::delete_copied(&files, &root);
                config::forget_imported(&config::import_log_path(), &files);
                self.thumbs.clear();
                self.folders.retain(|f| f.exists());
            }
            self.mark_from_log();
            let folders = std::mem::take(&mut self.folders);
            self.phase = Phase::Done(Finished { copied, bytes, cancelled, deleted, errors, folders });
            self.close_blocked = false;
        }
        let mut lib_done = false;
        if let Some(rx) = &self.lib_rx {
            while let Ok(m) = rx.try_recv() {
                match m {
                    LibMsg::Found(i, path) => {
                        if let Some(it) = self.items.get_mut(i) {
                            if !it.already && self.cfg.untick_imported && matches!(self.phase, Phase::Ready) {
                                it.include = false;
                            }
                            it.already = true;
                        }
                        self.existing.insert(i, path);
                    }
                    LibMsg::Done => lib_done = true,
                }
            }
        }
        if lib_done {
            self.lib_rx = None;
        }
        while let Ok(l) = self.loader.rx.try_recv() {
            let tex = l.image.map(|img| self.ctx.load_texture(format!("preview-{}", l.idx), img, TextureOptions::LINEAR));
            self.textures.insert(l.idx, tex);
            self.texture_order.push_back(l.idx);
            while self.texture_order.len() > 16 {
                if let Some(old) = self.texture_order.pop_front()
                    && !self.texture_order.contains(&old)
                {
                    self.textures.remove(&old);
                }
            }
        }
    }

    fn finish_scan(&mut self, items: Vec<Item>) {
        self.items = items;
        self.names = self.items.iter().map(|it| it.label.to_lowercase()).collect();
        self.formats = self.items.iter().map(format_label).collect();
        self.refresh_list_dates();
        self.mark_from_log();
        self.start_library_check();
        self.regroup();
        if !self.items.is_empty() {
            self.cursor = Some(0);
            self.anchor = Some(0);
            self.selected.insert(0);
        }
        self.phase = Phase::Ready;
    }

    /// Marks shots that PhotoSort copied before (and whose copy still exists) and unticks them.
    fn mark_from_log(&mut self) {
        let log = config::load_imported();
        let untick = self.cfg.untick_imported;
        for (i, it) in self.items.iter_mut().enumerate() {
            if let Some(dest) = log.get(&it.key).filter(|d| d.exists()) {
                if !it.already && untick {
                    it.include = false;
                }
                it.already = true;
                self.existing.insert(i, dest.clone());
            }
        }
    }

    /// Searches the main folder for copies made earlier (also by hand or other tools).
    fn start_library_check(&mut self) {
        let root = PathBuf::from(self.cfg.library_root.trim());
        if self.items.is_empty() || !root.is_dir() || !self.cfg.search_library || self.lib_rx.is_some() {
            return;
        }
        let items = self.items.clone();
        let skip: HashSet<usize> = self.existing.keys().copied().collect();
        let mut years: Vec<i32> = self.items.iter().flat_map(|i| [i.time.year() - 1, i.time.year()]).collect();
        years.push(chrono::Local::now().year());
        years.sort_unstable();
        years.dedup();
        let dirs = copy::search_dirs(&self.cfg, &root, &years);
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            library::find_existing(&dirs, &items, &skip, &mut |i, p| {
                let _ = tx.send(LibMsg::Found(i, p));
                ctx.request_repaint();
            });
            let _ = tx.send(LibMsg::Done);
            ctx.request_repaint();
        });
        self.lib_rx = Some(rx);
    }

    /// Groups by day again; names typed for a day are kept.
    fn regroup(&mut self) {
        self.multi_day = false;
        let old: Vec<(NaiveDate, String, String)> = self.groups.iter().map(|g| (g.from, g.brand.clone(), g.project.clone())).collect();
        let by_day = scan::group_by_day(&self.items, self.cfg.gap_hours);
        self.days = vec![NaiveDate::default(); self.items.len()];
        for d in &by_day {
            for &i in &d.items {
                self.days[i] = d.date;
            }
        }
        self.groups = by_day
            .into_iter()
            .map(|d| {
                let mut g = Group::new(d.items);
                if let Some(o) = old.iter().find(|o| o.0 == d.date) {
                    g.brand = o.1.clone();
                    g.project = o.2.clone();
                }
                g
            })
            .collect();
        self.tidy();
    }

    /// Capture times for the Date column, as chosen in Settings.
    fn refresh_list_dates(&mut self) {
        self.dates = self.items.iter().map(|it| list_date(it.time, &self.cfg)).collect();
    }

    /// Shows each project's dates in the chosen date format.
    fn refresh_date_texts(&mut self) {
        for g in &mut self.groups {
            g.from_text = copy::format_date(g.from, &self.cfg);
            g.to_text = copy::format_date(g.to, &self.cfg);
        }
    }

    /// "Multi-day shoot" on the Import tab: one project with a first and a last day. Works for
    /// a card with one day too (the other days can be on other cards).
    fn multi_day_box(&mut self, ui: &mut egui::Ui, editable: bool) {
        let first = self.days.iter().min().copied();
        let last = self.days.iter().max().copied();
        let (Some(first), Some(last)) = (first, last) else { return };
        let mut on = self.multi_day;
        ui.horizontal(|ui| {
            let r = ui
                .add_enabled(editable, egui::Checkbox::new(&mut on, RichText::new("Multi-day shoot").font(theme::semibold(13.5))))
                .on_hover_text(
                    "One project with a first and a last day. Also for a shoot spread over several cards: \
                     set the days, then import the other cards into the same folder.",
                );
            let text = if on {
                "set the first and last day of the shoot below".to_string()
            } else if first != last {
                format!("this card has {} shoot days, one project each", (last - first).num_days() + 1)
            } else {
                "tick it when the shoot goes on over more days or cards".to_string()
            };
            let filter_w = theme::choice_width(ui, &Show::LABELS);
            let text_w = ui.painter().layout_no_wrap(text.clone(), FontId::proportional(13.5), MUTED).size().x;
            if ui.available_width() >= text_w + filter_w + 24.0 {
                ui.label(RichText::new(text).color(MUTED));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut i = Show::ALL.iter().position(|s| *s == self.show).unwrap_or(0);
                if theme::choice(ui, &mut i, &Show::LABELS, 26.0) {
                    self.show = Show::ALL[i];
                    let shown: HashSet<usize> = self.order().into_iter().collect();
                    self.selected.retain(|i| shown.contains(i));
                }
            })
            .response
            .on_hover_text("Show all files, only the ticked ones or only the unticked ones");
            if r.changed() {
                if on {
                    let brand = self.groups.iter().map(|g| g.brand.clone()).find(|b| !b.trim().is_empty()).unwrap_or_default();
                    let project = self.groups.iter().map(|g| g.project.clone()).find(|p| !p.trim().is_empty()).unwrap_or_default();
                    let mut g = Group::new((0..self.items.len()).collect());
                    g.brand = brand;
                    g.project = project;
                    if first == last {
                        // one day on this card: suggest the next day as the last, to change as needed
                        g.range_auto = false;
                        g.from = first;
                        g.to = first.succ_opt().unwrap_or(first);
                    }
                    self.groups = vec![g];
                    self.tidy();
                    self.multi_day = true;
                } else {
                    self.regroup();
                }
            }
        });
        ui.add_space(2.0);
    }

    /// Gives project `gi` every file shot from `from` to `to` (taken from other projects);
    /// its own files outside those days become projects of their own, one per day.
    fn set_range(&mut self, gi: usize, from: NaiveDate, to: NaiveDate) {
        let (from, to) = (from.min(to), from.max(to));
        let inside = |d: NaiveDate| d >= from && d <= to;
        if gi >= self.groups.len() || !self.days.iter().any(|&d| inside(d)) {
            self.refresh_date_texts(); // no files on those days: keep the old dates
            return;
        }
        let days = &self.days;
        let (mut taken, mut left) = (Vec::new(), Vec::new());
        for (gj, g) in self.groups.iter_mut().enumerate() {
            if gj == gi {
                for &i in &g.items {
                    if inside(days[i]) { taken.push(i) } else { left.push(i) }
                }
                g.items.clear();
            } else {
                let before = g.items.len();
                g.items.retain(|&i| {
                    let keep = !inside(days[i]);
                    if !keep {
                        taken.push(i);
                    }
                    keep
                });
                if g.items.len() != before {
                    g.range_auto = true;
                }
            }
        }
        let g = &mut self.groups[gi];
        g.items = taken;
        g.from = from;
        g.to = to;
        g.range_auto = false;
        left.sort_unstable();
        let mut chunk: Vec<usize> = Vec::new();
        for i in left {
            if chunk.last().is_some_and(|&l| days[l] != days[i]) {
                self.groups.push(Group::new(std::mem::take(&mut chunk)));
            }
            chunk.push(i);
        }
        if !chunk.is_empty() {
            self.groups.push(Group::new(chunk));
        }
        self.tidy();
    }

    // ---------- editing ----------

    /// A project's files in the chosen list order (numbering still follows capture time).
    fn display(&self, items: &[usize]) -> Vec<usize> {
        // items are already in capture-time order
        let mut v: Vec<usize> = match self.show {
            Show::All => items.to_vec(),
            Show::Ticked => items.iter().copied().filter(|&i| self.items[i].include).collect(),
            Show::Unticked => items.iter().copied().filter(|&i| !self.items[i].include).collect(),
        };
        let it = |i: usize| &self.items[i];
        match self.cfg.sort_column {
            SortColumn::Date => {}
            SortColumn::Name => v.sort_by(|&a, &b| self.names[a].cmp(&self.names[b])),
            SortColumn::Type => v.sort_by_key(|&i| (it(i).kind == Kind::Video, i)),
            SortColumn::Size => v.sort_by_key(|&i| (it(i).size, i)),
            SortColumn::Format => v.sort_by(|&a, &b| (&self.formats[a], a).cmp(&(&self.formats[b], b))),
            SortColumn::Status => v.sort_by_key(|&i| (it(i).already, i)),
        }
        if self.cfg.sort_desc {
            v.reverse();
        }
        v
    }

    /// All files in list order, as shown on screen.
    fn order(&self) -> Vec<usize> {
        self.groups.iter().flat_map(|g| self.display(&g.items)).collect()
    }

    fn group_of(&self, idx: usize) -> Option<usize> {
        self.groups.iter().position(|g| g.items.contains(&idx))
    }

    fn tidy(&mut self) {
        self.groups.retain(|g| !g.items.is_empty());
        for g in &mut self.groups {
            g.items.sort_unstable();
            g.items.dedup();
            let lo = g.items.iter().map(|&i| self.days[i]).min().unwrap_or_default();
            let hi = g.items.iter().map(|&i| self.days[i]).max().unwrap_or_default();
            if g.range_auto {
                (g.from, g.to) = (lo, hi);
            } else {
                (g.from, g.to) = (g.from.min(lo), g.to.max(hi));
            }
        }
        self.groups.sort_by_key(|g| g.items[0]);
        self.refresh_date_texts();
    }

    fn take_selected(&mut self) -> Vec<usize> {
        let sel = self.selected.clone();
        for g in &mut self.groups {
            g.items.retain(|i| !sel.contains(i));
        }
        sel.into_iter().collect()
    }

    fn apply(&mut self, action: Action) {
        match action {
            Action::Select { idx, ctrl, shift } => {
                match (shift, self.anchor) {
                    (true, Some(anchor)) => {
                        let order = self.order();
                        let a = order.iter().position(|&i| i == anchor).unwrap_or(0);
                        let b = order.iter().position(|&i| i == idx).unwrap_or(0);
                        if !ctrl {
                            self.selected.clear();
                        }
                        self.selected.extend(order[a.min(b)..=a.max(b)].iter().copied());
                    }
                    _ if ctrl => {
                        if !self.selected.remove(&idx) {
                            self.selected.insert(idx);
                        }
                        self.anchor = Some(idx);
                    }
                    _ => {
                        self.selected.clear();
                        self.selected.insert(idx);
                        self.anchor = Some(idx);
                    }
                }
                self.cursor = Some(idx);
            }
            Action::ToggleInclude(idx) => {
                let value = !self.items[idx].include;
                if self.selected.contains(&idx) {
                    for &i in &self.selected {
                        self.items[i].include = value;
                    }
                } else {
                    self.items[idx].include = value;
                }
            }
            Action::SetInclude(value) => {
                for &i in &self.selected {
                    self.items[i].include = value;
                }
            }
            Action::MoveTo(target) => {
                if target < self.groups.len() {
                    let moved = self.take_selected();
                    self.groups[target].items.extend(moved);
                    self.tidy();
                }
            }
            Action::MoveToNew => {
                let moved = self.take_selected();
                if !moved.is_empty() {
                    self.groups.push(Group::new(moved));
                    self.tidy();
                }
            }
            Action::SplitAt(idx) => {
                if let Some(gi) = self.group_of(idx) {
                    let pos = self.groups[gi].items.iter().position(|&i| i == idx).unwrap_or(0);
                    if pos > 0 {
                        let tail = self.groups[gi].items.split_off(pos);
                        self.groups.insert(gi + 1, Group::new(tail));
                        self.tidy();
                    }
                }
            }
            Action::MergeUp(gi) => {
                if gi > 0 && gi < self.groups.len() {
                    let g = self.groups.remove(gi);
                    let prev = &mut self.groups[gi - 1];
                    prev.items.extend(g.items);
                    if prev.brand.trim().is_empty() {
                        prev.brand = g.brand;
                    }
                    if prev.project.trim().is_empty() {
                        prev.project = g.project;
                    }
                    self.tidy();
                }
            }
            Action::SelectAll => self.selected = self.order().into_iter().collect(),
        }
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if ctx.memory(|m| m.focused().is_some())
            || matches!(self.phase, Phase::Scanning(_))
            || self.tab == Tab::Settings
            || self.dialog.is_some()
            || self.progress_open
        {
            return;
        }
        let (down, up, space, all, shift) = ctx.input(|i| {
            (
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::Space),
                i.modifiers.command && i.key_pressed(Key::A),
                i.modifiers.shift,
            )
        });
        if down || up {
            let order = self.order();
            if order.is_empty() {
                return;
            }
            let pos = self.cursor.and_then(|c| order.iter().position(|&i| i == c)).unwrap_or(0);
            let new = if down { (pos + 1).min(order.len() - 1) } else { pos.saturating_sub(1) };
            self.apply(Action::Select { idx: order[new], ctrl: false, shift });
            self.scroll_to_cursor = true;
        }
        if space
            && matches!(self.phase, Phase::Ready)
            && let Some(c) = self.cursor
        {
            self.apply(Action::ToggleInclude(c));
        }
        if all {
            self.apply(Action::SelectAll);
        }
    }

    // ---------- checks and copy ----------

    fn included(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|it| it.include)
    }

    /// Projects that have at least one ticked file.
    fn used_groups(&self) -> Vec<usize> {
        (0..self.groups.len()).filter(|&gi| self.groups[gi].items.iter().any(|&i| self.items[i].include)).collect()
    }

    /// The ticked files of project `gi` as a copy job (only the first photo and video when
    /// `first_only`, for showing where files will go).
    fn job_for(&self, gi: usize, target: copy::Target, year: Option<i32>, first_only: bool) -> Option<Job> {
        let g = &self.groups[gi];
        let mut items: Vec<JobItem> = g
            .items
            .iter()
            .filter(|&&i| self.items[i].include)
            .map(|&i| {
                let it = &self.items[i];
                JobItem { kind: it.kind, day: self.days[i], files: it.files.clone(), key: it.key.clone() }
            })
            .collect();
        if first_only {
            let mut seen = (false, false);
            items.retain(|it| {
                let s = match it.kind {
                    Kind::Photo => &mut seen.0,
                    Kind::Video => &mut seen.1,
                };
                !std::mem::replace(s, true)
            });
        }
        if items.is_empty() {
            return None;
        }
        Some(Job { target, year, from: g.from, to: g.to, brand: g.brand.trim().to_string(), project: g.project.trim().to_string(), items })
    }

    /// Where the first photo and video of project `gi` would go.
    fn preview_lines(&self, gi: usize, t: &DialogTarget, cfg: &Config) -> Vec<String> {
        let target = if t.existing {
            match &t.dir {
                Some(dir) => copy::Target::Existing { dir: dir.clone(), format: t.format.clone().unwrap_or_default() },
                None => return Vec::new(),
            }
        } else {
            copy::Target::New
        };
        let root = cfg.library_root.trim();
        let root = PathBuf::from(if root.is_empty() { "<main folder>" } else { root });
        let Some(job) = self.job_for(gi, target, t.year, true) else { return Vec::new() };
        copy::plan(&root, &[job], cfg).into_iter().filter(|p| p.key.is_some()).map(|p| p.dst.display().to_string()).collect()
    }

    /// What still has to be filled in before the import can start.
    fn import_problems(&self, d: &ImportDialog, cfg: &Config) -> Vec<String> {
        let mut p = Vec::new();
        let root = cfg.library_root.trim();
        let mut any_new = false;
        let mut dest = None;
        for gi in self.used_groups() {
            let g = &self.groups[gi];
            let n = gi + 1;
            let t = &d.targets[gi];
            if t.existing {
                match &t.dir {
                    None => p.push(format!("Project {n}: choose the folder to add the files to.")),
                    Some(dir) if !dir.is_dir() => p.push(format!("Project {n}: {} is not available.", dir.display())),
                    Some(dir) => dest = dest.or(Some(dir.display().to_string())),
                }
            } else {
                any_new = true;
                if cfg.uses("{project}") && copy::sanitize(&g.project).is_empty() {
                    p.push(format!("Project {n}: type a name for the new folder."));
                }
                if cfg.uses("{brand}") && copy::sanitize(&g.brand).is_empty() {
                    p.push(format!("Project {n}: choose a brand."));
                }
            }
        }
        if any_new {
            if root.is_empty() {
                p.insert(0, "Choose your main folder first (Settings > General).".to_string());
            } else if !Path::new(root).is_dir() {
                p.insert(0, format!("The main folder {root} is not available."));
            }
            dest = Some(root.to_string());
            if copy::chrono_format(&cfg.date_format).is_none() {
                p.push("The date format for folder names is not valid.".to_string());
            }
        }
        if p.is_empty() {
            let need: u64 = self.included().map(|it| it.size).sum();
            if let Some(free) = dest.as_deref().and_then(free_space)
                && need > free
            {
                p.push(format!("Not enough space: {} needed, {} free.", fmt_size(need), fmt_size(free)));
            }
        }
        p
    }

    fn open_import_dialog(&mut self) {
        self.stop_video();
        let mut years: Vec<i32> = self.groups.iter().flat_map(|g| [g.to.year(), g.from.year() - 1]).collect();
        years.push(chrono::Local::now().year());
        years.sort_unstable_by(|a, b| b.cmp(a));
        years.dedup();
        self.dialog = Some(ImportDialog {
            targets: (0..self.groups.len()).map(|_| DialogTarget::default()).collect(),
            override_on: false,
            cfg: self.cfg.clone(),
            recent: recent_folders(&self.cfg, &years),
        });
    }

    /// The import window (like an export dialog): where each project goes, and settings for
    /// this import only.
    fn import_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.dialog.take() else { return };
        if !matches!(self.phase, Phase::Ready) {
            return;
        }
        let cfg = if d.override_on { d.cfg.clone() } else { self.cfg.clone() };
        let cfg_key = serde_json::to_string(&cfg).unwrap_or_default();
        let root = cfg.library_root.trim().to_string();
        let used = self.used_groups();
        for &gi in &used {
            let g = &self.groups[gi];
            let t = &d.targets[gi];
            let year = t.year.unwrap_or_else(|| copy::default_year(&cfg, g.from));
            let key = format!("{}|{:?}|{}|{}|{}|{}|{}", t.existing, t.dir, cfg_key, g.project, g.brand, year, g.from);
            if key != t.key {
                let format = if t.existing { t.dir.as_ref().map(|dir| copy::detect_format(dir, &cfg)) } else { None };
                let note = if cfg.year_folders && !root.is_empty() {
                    let dir = copy::year_dir(Path::new(&root), year);
                    if dir.is_dir() { format!("{} is already there", dir.display()) } else { format!("{} will be created", dir.display()) }
                } else {
                    String::new()
                };
                let t = &mut d.targets[gi];
                t.key = key;
                t.format = format;
                t.year_note = note;
                d.targets[gi].preview = self.preview_lines(gi, &d.targets[gi], &cfg);
            }
        }
        let problems = self.import_problems(&d, &cfg);
        let n: usize = self.included().map(|it| it.files.len()).sum();
        let bytes: u64 = self.included().map(|it| it.size).sum();
        let brands = self.cfg.brands.clone();
        let sample = used.first().map(|&gi| self.groups[gi].from).unwrap_or_default();
        let (mut go, mut cancel, mut save_default) = (false, false, false);
        let mut added_brand: Option<(usize, String)> = None;
        let groups = &mut self.groups;
        let new_brand = &mut self.new_brand;
        let modal = egui::Modal::new(egui::Id::unique("photosort-import")).frame(dialog_frame(ctx)).show(ctx, |ui| {
            ui.set_width(780.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Import").font(theme::semibold(22.0)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(fmt_size(bytes)).font(theme::figures(15.0)).color(MUTED));
                    ui.label(RichText::new(format!("{n} files")).font(theme::figures(15.0)).color(theme::TEXT));
                });
            });
            ui.label(RichText::new("Choose where each project goes. Every file is checked after copying; the card is never changed.").color(MUTED));
            ui.add_space(14.0);
            egui::ScrollArea::vertical().max_height(540.0).auto_shrink([false, true]).show(ui, |ui| {
                ui.set_max_width(ui.available_width() - SCROLL_GAP);
                for (k, &gi) in used.iter().enumerate() {
                    let g = &mut groups[gi];
                    let t = &mut d.targets[gi];
                    if k > 0 {
                        ui.add_space(12.0);
                        ui.separator();
                        ui.add_space(12.0);
                    }
                    ui.horizontal(|ui| {
                        let title = if g.project.trim().is_empty() { format!("Project {}", gi + 1) } else { g.project.trim().to_string() };
                        ui.label(RichText::new(title).font(theme::semibold(15.5)));
                        ui.label(RichText::new(copy::date_label(g.from, g.to, &cfg)).font(theme::figures(13.5)).color(MUTED));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.push_id(("dialog-mode", gi), |ui| theme::segmented(ui, &mut t.existing, ["New folder", "Existing folder"]));
                        });
                    });
                    ui.add_space(8.0);
                    egui::Grid::new(("dialog-target", gi)).num_columns(2).spacing([18.0, 9.0]).min_col_width(92.0).show(ui, |ui| {
                        if !t.existing {
                            ui.label(RichText::new("Name").color(MUTED));
                            ui.add(TextEdit::singleline(&mut g.project).hint_text(format!("Project {}", gi + 1)).desired_width(320.0));
                            ui.end_row();
                            ui.label(RichText::new("Brand").color(MUTED));
                            if let Some(b) = brand_combo(ui, ("dialog-brand", gi), &mut g.brand, &brands, new_brand) {
                                added_brand = Some((gi, b));
                            }
                            ui.end_row();
                            if cfg.year_folders {
                                ui.label(RichText::new("Year folder").color(MUTED));
                                ui.horizontal(|ui| {
                                    let mut y = t.year.unwrap_or_else(|| copy::default_year(&cfg, g.from));
                                    if ui
                                        .add(egui::DragValue::new(&mut y).range(1970..=2100).speed(0.05))
                                        .on_hover_text("Drag or type to file this project under another year")
                                        .changed()
                                    {
                                        t.year = Some(y);
                                    }
                                    ui.label(RichText::new(&t.year_note).small().color(MUTED));
                                });
                                ui.end_row();
                            }
                        } else {
                            ui.label(RichText::new("Folder").color(MUTED));
                            ui.horizontal(|ui| {
                                let shown = t.dir.as_ref().map(|p| short_path(p, &root)).unwrap_or_else(|| "Choose a folder…".to_string());
                                ComboBox::from_id_salt(("dialog-existing", gi)).width(420.0).selected_text(shown).show_ui(ui, |ui| {
                                    for f in &d.recent {
                                        if ui.selectable_label(t.dir.as_ref() == Some(f), short_path(f, &root)).clicked() {
                                            t.dir = Some(f.clone());
                                        }
                                    }
                                    if d.recent.is_empty() {
                                        ui.label(RichText::new("No project folders in the main folder yet").color(MUTED));
                                    }
                                });
                                if ui.button("Browse…").clicked() {
                                    let mut picker = rfd::FileDialog::new().set_title("Choose the folder to add the files to");
                                    if !root.is_empty() {
                                        picker = picker.set_directory(&root);
                                    }
                                    if let Some(p) = picker.pick_folder() {
                                        t.dir = Some(p);
                                    }
                                }
                            });
                            ui.end_row();
                            if let (Some(_), Some(f)) = (&t.dir, &t.format) {
                                let photos = f.photo.as_ref().map_or(0, |k| k.found);
                                let videos = f.video.as_ref().map_or(0, |k| k.found);
                                let note = if photos + videos == 0 {
                                    "Nothing in this folder yet, so your import settings are used inside it.".to_string()
                                } else {
                                    format!("Follows the {photos} photos and {videos} videos already there: same subfolders, names and numbering.")
                                };
                                ui.label("");
                                ui.label(RichText::new(note).small().color(MUTED));
                                ui.end_row();
                            }
                        }
                        if !t.preview.is_empty() {
                            ui.label(RichText::new("First files").color(MUTED));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                for line in &t.preview {
                                    ui.label(RichText::new(line).small().color(MUTED));
                                }
                            });
                            ui.end_row();
                        }
                    });
                }
                ui.add_space(18.0);
                ui.checkbox(&mut d.override_on, RichText::new("Use different import settings for this import").font(theme::semibold(13.5)));
                if d.override_on {
                    ui.add_space(6.0);
                    egui::Frame::new().fill(theme::BG).corner_radius(4.0).inner_margin(egui::Margin::same(16)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new("Only for this import. A folder that already has files keeps its own names and subfolders.").color(MUTED));
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.label("Date in folder names");
                            date_format_editor(ui, &mut d.cfg, sample, "dialog");
                        });
                        range_editor(ui, &mut d.cfg, sample);
                        ui.add_space(10.0);
                        folders_editor(ui, &mut d.cfg, "dialog");
                        ui.add_space(10.0);
                        names_editor(ui, &mut d.cfg, "dialog");
                        ui.add_space(10.0);
                        if ui.button("Save as my import settings").clicked() {
                            save_default = true;
                        }
                    });
                } else {
                    ui.label(RichText::new(settings_summary(&cfg)).small().color(MUTED));
                }
            });
            ui.add_space(14.0);
            for p in problems.iter().take(4) {
                ui.label(RichText::new(p).color(WARN));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let b = theme::primary(format!("Import {n} files")).min_size(vec2(170.0, 36.0));
                    if ui.add_enabled(problems.is_empty(), b).clicked() {
                        go = true;
                    }
                    if ui.add(egui::Button::new("Cancel").min_size(vec2(92.0, 36.0)).corner_radius(4.0)).clicked() {
                        cancel = true;
                    }
                });
            });
        });
        if modal.should_close() {
            cancel = true;
        }
        if let Some((gi, name)) = added_brand
            && let Some(stored) = self.cfg.add_brand(&name)
        {
            self.groups[gi].brand = stored;
        }
        if save_default {
            let o = &d.cfg;
            self.cfg.date_format = o.date_format.clone();
            self.cfg.date_range_in_name = o.date_range_in_name;
            self.cfg.range_style = o.range_style;
            self.cfg.year_folders = o.year_folders;
            self.cfg.year_from = o.year_from;
            self.cfg.folder_pattern = o.folder_pattern.clone();
            self.cfg.subfolders = o.subfolders.clone();
            self.cfg.photos_folder = o.photos_folder.clone();
            self.cfg.videos_folder = o.videos_folder.clone();
            self.cfg.file_pattern = o.file_pattern.clone();
            self.cfg.photo_letter = o.photo_letter.clone();
            self.cfg.video_letter = o.video_letter.clone();
            self.cfg.number_digits = o.number_digits;
            self.cfg.save();
            self.refresh_date_texts();
            self.refresh_list_dates();
        }
        if go {
            self.start_copy(&d, &cfg);
        } else if !cancel {
            self.dialog = Some(d);
        }
    }

    fn start_copy(&mut self, d: &ImportDialog, cfg: &Config) {
        self.stop_video();
        let root = PathBuf::from(cfg.library_root.trim());
        let jobs: Vec<Job> = self
            .used_groups()
            .into_iter()
            .filter_map(|gi| {
                let t = &d.targets[gi];
                let target = if t.existing {
                    let dir = t.dir.clone()?;
                    let format = copy::detect_format(&dir, cfg); // look again right before copying
                    copy::Target::Existing { dir, format }
                } else {
                    copy::Target::New
                };
                self.job_for(gi, target, t.year, false)
            })
            .collect();
        self.folders = jobs.iter().map(|j| copy::job_folder(cfg, &root, j)).collect();
        self.folders.dedup();
        let planned = copy::plan(&root, &jobs, cfg);
        let total = planned.iter().map(|p| p.size).sum();
        let files_total = planned.len();
        let cancel = Arc::new(AtomicBool::new(false));
        let pause = Arc::new(AtomicBool::new(false));
        let ctx = self.ctx.clone();
        let rx = copy::start(planned, cancel.clone(), pause.clone(), move || ctx.request_repaint());
        self.thumbs.clear();
        self.progress_open = true;
        self.phase = Phase::Copying(Copying {
            rx,
            cancel,
            pause,
            paused_at: None,
            delete: false,
            copied: Vec::new(),
            root,
            total,
            done: 0,
            files_total,
            files_done: 0,
            file: String::new(),
            started: Instant::now(),
            errors: Vec::new(),
        });
    }

    /// A shot was copied: show it in the progress window.
    fn add_thumb(&mut self, src: &Path, dst: &Path) {
        let kind = scan::kind_of(dst).unwrap_or(Kind::Photo);
        let id = self.thumb_count;
        self.thumb_count += 1;
        let image = match thumb_source(src, dst, kind) {
            Some(p) => {
                self.thumb_loader.push(id, p, THUMBS);
                None
            }
            None => Some(Err(())),
        };
        let name = dst.file_name().unwrap_or_default().to_string_lossy().to_string();
        self.thumbs.push_front(Thumb { id, kind, name, image });
        self.thumbs.truncate(THUMBS);
    }

    /// Progress while copying (a contact sheet of what just landed), then a summary.
    fn progress_window(&mut self, ctx: &egui::Context) {
        if !self.progress_open || !matches!(self.phase, Phase::Copying(_) | Phase::Done(_)) {
            return;
        }
        let (mut close_app, mut back) = (false, false);
        // Some(true): pause and ask; Some(false): continue.
        let mut pause: Option<bool> = None;
        // Some(delete): stop the import, deleting what was copied or keeping it.
        let mut stop: Option<bool> = None;
        let mut open: Option<PathBuf> = None;
        let close_blocked = self.close_blocked;
        let modal = egui::Modal::new(egui::Id::unique("photosort-progress")).frame(dialog_frame(ctx)).show(ctx, |ui| {
            ui.set_width(760.0);
            let small = |s: String| RichText::new(s).font(theme::figures(15.0)).color(MUTED);
            match &self.phase {
                Phase::Copying(c) => {
                    let frac = if c.total > 0 { c.done as f32 / c.total as f32 } else { 0.0 };
                    let paused = c.paused_at.is_some();
                    let secs = c.paused_at.unwrap_or_else(Instant::now).duration_since(c.started).as_secs_f64().max(0.1);
                    let speed = c.done as f64 / secs;
                    let left = if speed > 1.0 { c.total.saturating_sub(c.done) as f64 / speed } else { 0.0 };
                    ui.label(RichText::new(if paused { "Import paused" } else { "Importing" }).font(theme::semibold(22.0)));
                    ui.add_space(10.0);
                    let y = figure_line(ui, &format!("{}/{}", c.files_done, c.files_total), "files copied");
                    let sizes = format!("{} of {}", fmt_size(c.done), fmt_size(c.total));
                    let sizes = ui.painter().layout_no_wrap(sizes, theme::figures(15.0), MUTED);
                    ui.painter().galley(egui::pos2(ui.max_rect().right() - sizes.size().x, y), sizes, MUTED);
                    ui.add_space(6.0);
                    theme::progress(ui, frac);
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.label(small(format!("{:.0} MB/s", speed / 1e6)));
                        ui.add_space(8.0);
                        ui.label(small(format!("{} left", fmt_duration(left))));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(&c.file).color(MUTED));
                        });
                    });
                    ui.add_space(16.0);
                    thumb_grid(ui, &self.thumbs);
                    ui.add_space(14.0);
                    if !c.errors.is_empty() {
                        ui.label(
                            RichText::new(format!("{} file(s) could not be copied. They are listed when the import ends.", c.errors.len()))
                                .color(BAD),
                        );
                    }
                    if close_blocked {
                        ui.label(RichText::new("PhotoSort closes once the import ends or is cancelled.").color(WARN));
                    }
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let plain = |text: &str, width: f32| egui::Button::new(text).min_size(vec2(width, 36.0)).corner_radius(4.0);
                            if !paused {
                                if ui.add(plain("Cancel import", 120.0)).clicked() {
                                    pause = Some(true);
                                }
                                return;
                            }
                            if ui.add(theme::primary("Continue").min_size(vec2(110.0, 36.0))).clicked() {
                                pause = Some(false);
                            }
                            if ui.add(plain("Stop", 80.0)).on_hover_text("The files copied so far stay where they are").clicked() {
                                stop = Some(false);
                            }
                            if ui
                                .add(plain("Stop and delete copied files", 0.0))
                                .on_hover_text("Removes the files this import copied. The card is not changed.")
                                .clicked()
                            {
                                stop = Some(true);
                            }
                            ui.label(RichText::new(format!("{} files copied so far.", c.files_done)).color(MUTED));
                        });
                    });
                }
                Phase::Done(d) => {
                    let title = if d.cancelled {
                        "Import cancelled"
                    } else if d.errors.is_empty() {
                        "Import complete"
                    } else {
                        "Import finished with problems"
                    };
                    ui.label(RichText::new(title).font(theme::semibold(22.0)));
                    ui.add_space(10.0);
                    if d.deleted > 0 {
                        figure_line(ui, &d.deleted.to_string(), "copied files deleted again");
                    } else {
                        figure_line(ui, &d.copied.to_string(), &format!("files copied and verified  {}", fmt_size(d.bytes)));
                    }
                    let note = if d.deleted > 0 {
                        "Nothing from this import is left in your folders. The card was not changed."
                    } else if d.cancelled {
                        "The files copied before you cancelled are complete and checked."
                    } else {
                        "The card was not changed, so you can take it out."
                    };
                    ui.label(RichText::new(note).color(MUTED));
                    ui.add_space(14.0);
                    if d.deleted == 0 {
                        thumb_grid(ui, &self.thumbs);
                    }
                    if !d.errors.is_empty() {
                        ui.add_space(10.0);
                        egui::ScrollArea::vertical().max_height(90.0).show(ui, |ui| {
                            for e in &d.errors {
                                ui.label(RichText::new(e).color(BAD));
                            }
                        });
                    }
                    ui.add_space(12.0);
                    ui.horizontal_wrapped(|ui| {
                        for f in &d.folders {
                            let name = f.file_name().unwrap_or_default().to_string_lossy().to_string();
                            if ui.button(format!("Open {name}")).on_hover_text(f.display().to_string()).clicked() {
                                open = Some(f.clone());
                            }
                        }
                    });
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(theme::primary("Close PhotoSort").min_size(vec2(150.0, 36.0))).clicked() {
                                close_app = true;
                            }
                            if ui.add(egui::Button::new("Back to the list").min_size(vec2(130.0, 36.0)).corner_radius(4.0)).clicked() {
                                back = true;
                            }
                        });
                    });
                }
                _ => {}
            }
        });
        if modal.should_close() && matches!(self.phase, Phase::Done(_)) {
            back = true;
        }
        if let Phase::Copying(c) = &mut self.phase {
            if let Some(p) = pause {
                c.pause.store(p, Ordering::Relaxed);
                if p {
                    c.paused_at = Some(Instant::now());
                } else if let Some(t) = c.paused_at.take() {
                    c.started += t.elapsed(); // the pause does not count for speed and time left
                }
            }
            if let Some(delete) = stop {
                c.delete = delete;
                c.cancel.store(true, Ordering::Relaxed);
            }
        }
        if let Some(f) = open {
            let _ = std::process::Command::new("explorer").arg(f).spawn();
        }
        if back {
            self.progress_open = false;
        }
        if close_app {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn stop_video(&mut self) {
        if let Some(m) = &mut self.mpv {
            if self.playing.is_some() {
                m.stop();
            }
            m.place(None);
        }
        self.playing = None;
    }

    // ---------- drawing ----------

    /// The window's title bar: logo, tabs, the card, and minimize / maximize / close.
    /// Drag it to move the window; double-click it to maximize.
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let bottom = ui.max_rect().bottom();
        let area = ui.max_rect();
        let area = Rect::from_min_max(pos2(area.left() - 16.0, area.top()), area.max);
        let title = ui.interact(area, egui::Id::unique("photosort-title-bar"), Sense::click_and_drag());
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if title.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        } else if title.drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        ui.style_mut().interaction.selectable_labels = false; // text in the bar moves the window too
        let mut pick_root = false;
        ui.horizontal_centered(|ui| {
            ui.add(egui::Image::new((self.logo.id(), vec2(20.0, 20.0))));
            ui.label(RichText::new("PhotoSort").font(theme::semibold(15.0)).color(theme::TEXT));
            ui.add_space(18.0);
            if theme::tab(ui, self.tab == Tab::Import, "Import", bottom).clicked() {
                self.tab = Tab::Import;
            }
            if theme::tab(ui, self.tab == Tab::Settings, "Settings", bottom).clicked() {
                self.tab = Tab::Settings;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if window_button(ui, WindowButton::Close).on_hover_text("Close").clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                let (size, tip) = if maximized { (WindowButton::Restore, "Restore down") } else { (WindowButton::Maximize, "Maximize") };
                if window_button(ui, size).on_hover_text(tip).clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                }
                if window_button(ui, WindowButton::Minimize).on_hover_text("Minimize").clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                }
                ui.add_space(14.0);
                ui.spacing_mut().item_spacing.x = 14.0;
                if self.cfg.library_root.trim().is_empty()
                    && ui.add(egui::Button::new(RichText::new("Choose main folder").color(WARN))).clicked()
                {
                    pick_root = true;
                }
                if !self.items.is_empty() {
                    let photos = self.items.iter().filter(|i| i.kind == Kind::Photo).count();
                    let videos = self.items.len() - photos;
                    let size: u64 = self.items.iter().map(|i| i.size).sum();
                    let fig = |s: String| RichText::new(s).font(theme::figures(13.5)).color(MUTED);
                    ui.label(fig(fmt_size(size)));
                    ui.label(fig(format!("{videos} videos")));
                    ui.label(fig(format!("{photos} photos")));
                }
                ui.label(RichText::new(format!("Card {}", self.card.display())).color(theme::TEXT));
                let already = self.items.iter().filter(|i| i.already).count();
                if already > 0 {
                    ui.label(RichText::new(format!("{already} imported before")).color(INFO));
                }
                if self.lib_rx.is_some() {
                    ui.label(RichText::new("Looking for earlier imports").color(MUTED));
                    ui.spinner();
                }
            });
        });
        if pick_root && let Some(p) = rfd::FileDialog::new().set_title("Choose your main photo folder").pick_folder() {
            self.cfg.library_root = p.display().to_string();
            self.cfg.save();
            if matches!(self.phase, Phase::Ready) {
                self.start_library_check();
            }
        }
    }

    fn group_header(&mut self, ui: &mut egui::Ui, gi: usize, editable: bool, action: &mut Option<Action>) {
        let root = self.cfg.library_root.clone();
        let (mut photos, mut videos, mut bytes, mut already) = (0, 0, 0u64, 0);
        for &i in &self.groups[gi].items {
            let it = &self.items[i];
            if it.already {
                already += 1;
            }
            if it.include {
                bytes += it.size;
                match it.kind {
                    Kind::Photo => photos += 1,
                    Kind::Video => videos += 1,
                }
            }
        }
        let cfg = self.cfg.clone();
        let single = !self.multi_day && self.groups[gi].from == self.groups[gi].to;
        let fig = |s: String| RichText::new(s).font(theme::figures(13.0)).color(MUTED);
        let counts = |ui: &mut egui::Ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.label(fig(fmt_size(bytes)));
            ui.label(fig(format!("{videos} videos")));
            ui.label(fig(format!("{photos} photos")));
            if already > 0 {
                ui.label(RichText::new(format!("{already} imported before")).color(INFO))
                    .on_hover_text("These are unticked, so they are not copied again");
            }
        };
        let counts_w = {
            let p = ui.painter();
            let w = |s: String, f: FontId| p.layout_no_wrap(s, f, MUTED).size().x + 12.0;
            let mut sum = w(fmt_size(bytes), theme::figures(13.0))
                + w(format!("{videos} videos"), theme::figures(13.0))
                + w(format!("{photos} photos"), theme::figures(13.0));
            if already > 0 {
                sum += w(format!("{already} imported before"), FontId::proportional(13.5));
            }
            sum
        };
        let mut counts_shown = false;
        let new_brand = &mut self.new_brand;
        let mut added: Option<String> = None;
        let mut new_from = None;
        let mut new_to = None;
        let g = &mut self.groups[gi];
        ui.add_space(if gi == 0 { 4.0 } else { 26.0 });
        ui.horizontal(|ui| {
            let merge = gi > 0 && editable;
            let w = (ui.available_width() - if merge { 96.0 } else { 0.0 }).max(160.0);
            let r = ui
                .add_enabled(
                    editable,
                    TextEdit::singleline(&mut g.project)
                        .hint_text({
                            let fmt = |font_id, color| egui::TextFormat { font_id, color, valign: Align::Center, ..Default::default() };
                            let mut job = egui::text::LayoutJob::default();
                            job.append(&format!("Project {}", gi + 1), 0.0, fmt(theme::semibold(18.0), MUTED));
                            if editable {
                                job.append("(Click to edit)", 8.0, fmt(FontId::proportional(13.0), Color32::from_rgb(0x6A, 0x6C, 0x72)));
                            }
                            job
                        })
                        .font(theme::semibold(18.0))
                        .text_color(theme::TEXT)
                        .frame(egui::Frame::NONE)
                        .desired_width(w),
                )
                .on_hover_text("Project name: click to type");
            if editable && (r.hovered() || r.has_focus()) {
                let c = if r.has_focus() { ACCENT } else { theme::LINE };
                ui.painter().hline(r.rect.x_range(), r.rect.bottom() + 1.0, Stroke::new(1.0, c));
            }
            if merge {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(theme::quiet("Merge up")).on_hover_text("Merge this project into the one above").clicked() {
                        *action = Some(Action::MergeUp(gi));
                    }
                });
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(editable, |ui| {
                if let Some(b) = brand_combo(ui, ("brand", gi), &mut g.brand, &cfg.brands, new_brand) {
                    added = Some(b);
                }
            });
            ui.add_space(8.0);
            if single {
                ui.label(RichText::new("Date").color(MUTED));
                new_from = date_box(ui, &mut g.from_text, editable, &cfg, "The shoot day, used in the folder name");
            } else {
                let tip = "First and last day of the shoot. Files on this card from those days join this project; \
                           the other days can be on other cards.";
                ui.label(RichText::new("Dates").color(MUTED));
                new_from = date_box(ui, &mut g.from_text, editable, &cfg, tip);
                ui.label(RichText::new("to").color(MUTED));
                new_to = date_box(ui, &mut g.to_text, editable, &cfg, tip);
                let n = (g.to - g.from).num_days() + 1;
                ui.label(RichText::new(if n == 1 { "1 day".to_string() } else { format!("{n} days") }).color(MUTED));
            }
            if ui.available_width() >= counts_w + 12.0 {
                ui.with_layout(Layout::right_to_left(Align::Center), counts);
                counts_shown = true;
            }
        });
        let dest = if copy::sanitize(&g.project).is_empty() {
            "Name the project to see where it is saved".to_string()
        } else {
            let base = if root.trim().is_empty() { PathBuf::from("<main folder>") } else { PathBuf::from(root.trim()) };
            let year = copy::default_year(&cfg, g.from);
            let start = if cfg.year_folders { year_dir(&mut self.year_dirs, &base, year) } else { base };
            let dir = copy::project_dir_in(&cfg, start, year, g.from, g.to, &g.brand, &g.project);
            format!("Saves to {}", dir.display())
        };
        // Too narrow for the counts next to the dates: next to "Saves to", or on a line of their own.
        let dest_w = ui.painter().layout_no_wrap(dest.clone(), FontId::proportional(11.5), MUTED).size().x;
        let dest = RichText::new(dest).small().color(MUTED);
        if counts_shown {
            ui.label(dest);
        } else if dest_w + counts_w + 24.0 <= ui.available_width() {
            ui.horizontal(|ui| {
                ui.label(dest);
                ui.with_layout(Layout::right_to_left(Align::Center), counts);
            });
        } else {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), counts);
            });
            ui.label(dest);
        }
        ui.add_space(8.0);
        let (from, to) = (self.groups[gi].from, self.groups[gi].to);
        match (new_from, new_to) {
            (Some(Some(f)), _) if single && f != from => self.pending_range = Some((gi, f, f)),
            (Some(Some(f)), _) if f != from => self.pending_range = Some((gi, f, to.max(f))),
            (_, Some(Some(t))) if t != to => self.pending_range = Some((gi, from.min(t), t)),
            (Some(_), _) | (_, Some(_)) => self.refresh_date_texts(), // not a date: show the old one
            _ => {}
        }
        if let Some(name) = added
            && let Some(stored) = self.cfg.add_brand(&name)
        {
            self.groups[gi].brand = stored;
        }
    }

    /// Left side of the Settings tab: the subtabs and "Reset to defaults".
    fn settings_nav(&mut self, ui: &mut egui::Ui) {
        ui.add_space(22.0);
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            ui.label(RichText::new("Settings").font(theme::semibold(20.0)));
        });
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            ui.label(RichText::new("Saved as you change them").small().color(MUTED));
        });
        ui.add_space(16.0);
        for t in SettingsTab::ALL {
            if theme::nav_item(ui, self.settings_tab == t, t.label()).clicked() {
                self.settings_tab = t;
            }
            ui.add_space(2.0);
        }
        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            ui.add_space(16.0);
            if ui
                .add(theme::quiet("Reset to defaults"))
                .on_hover_text("Dates, folders, file names and options go back to the defaults. Main folder, brands and columns stay.")
                .clicked()
            {
                self.cfg.reset_options();
                self.cfg.save();
                self.refresh_date_texts();
                self.refresh_list_dates();
            }
        });
    }

    /// Right side of the Settings tab: the options of the chosen subtab.
    fn settings_page(&mut self, ui: &mut egui::Ui) {
        let editable = matches!(self.phase, Phase::Ready);
        let sample = self.groups.first().map(|g| g.from).unwrap_or_else(|| NaiveDate::from_ymd_opt(2026, 12, 31).unwrap());
        let sample_time = self.items.first().map(|i| i.time).unwrap_or_else(|| sample.and_hms_opt(21, 36, 17).unwrap());
        if self.autostart.is_none() {
            self.autostart = Some(crate::tray::autostart_enabled());
        }
        let before = self.cfg.clone();
        let (mut regroup, mut recheck) = (false, false);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width((ui.available_width() - SCROLL_GAP).min(900.0));
            ui.add_space(22.0);
            ui.label(RichText::new(self.settings_tab.label()).font(theme::semibold(22.0)));
            match self.settings_tab {
                SettingsTab::General => {
                    section(ui, "Main folder", |ui| {
                        ui.horizontal(|ui| {
                            if self.cfg.library_root.trim().is_empty() {
                                ui.colored_label(WARN, "not set");
                            } else {
                                ui.label(RichText::new(&self.cfg.library_root).color(theme::TEXT));
                            }
                            if ui.button("Change…").clicked()
                                && let Some(p) = rfd::FileDialog::new().set_title("Choose your main photo folder").pick_folder() {
                                    self.cfg.library_root = p.display().to_string();
                                    recheck = true;
                                }
                            if !self.cfg.library_root.trim().is_empty() && ui.button("Open").clicked() {
                                let _ = std::process::Command::new("explorer").arg(self.cfg.library_root.trim()).spawn();
                            }
                        });
                        ui.label(RichText::new("Projects are saved here. PhotoSort also looks here for files imported before.").weak());
                    });
                    section(ui, "Card detection", |ui| {
                        ui.checkbox(&mut self.cfg.auto_open, "Open PhotoSort when a card is inserted");
                        ui.add_enabled_ui(self.cfg.auto_open, |ui| {
                            for (value, label, note) in [
                                (CardDetect::Camera, "Camera cards", "with a DCIM or PRIVATE folder"),
                                (CardDetect::AnyRemovable, "Any SD card or USB drive", ""),
                            ] {
                                ui.horizontal(|ui| {
                                    ui.add_space(24.0);
                                    ui.radio_value(&mut self.cfg.detect, value, label);
                                    ui.label(RichText::new(note).color(MUTED));
                                });
                            }
                        });
                        let mut on = self.autostart.unwrap_or(false);
                        if ui.checkbox(&mut on, "Start PhotoSort with Windows").changed() && crate::tray::set_autostart(on) {
                            self.autostart = Some(on);
                        }
                        ui.label(
                            RichText::new("Cards are noticed by the PhotoSort icon in the taskbar tray. Starting with Windows keeps it ready.")
                                .small()
                                .color(MUTED),
                        );
                    });
                }
                SettingsTab::Dates => {
                    section(ui, "Dates in the app", |ui| {
                        ui.label(RichText::new("The Date column and the line under the preview.").weak());
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut self.cfg.list_dates, ListDates::Windows, "Like File Explorer");
                            ui.label(RichText::new(windows_datetime(sample_time)).weak());
                        });
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut self.cfg.list_dates, ListDates::Custom, "Custom");
                            let cfg = &mut self.cfg;
                            ComboBox::from_id_salt("app-date").width(110.0).selected_text("Choose…").show_ui(ui, |ui| {
                                for f in copy::APP_DATE_FORMATS {
                                    let text = format!("{f}    {}", copy::format_app_date(sample_time, f));
                                    if ui.selectable_label(cfg.app_date_format == *f, text).clicked() {
                                        cfg.app_date_format = f.to_string();
                                        cfg.list_dates = ListDates::Custom;
                                    }
                                }
                            });
                            if ui.add(TextEdit::singleline(&mut cfg.app_date_format).desired_width(190.0)).changed() {
                                cfg.list_dates = ListDates::Custom;
                            }
                            ui.label(RichText::new(copy::format_app_date(sample_time, &cfg.app_date_format)).weak());
                        });
                        ui.label(
                            RichText::new(
                                "Year YYYY or YY, month MMMM, MMM or MM, day DD, weekday dddd or ddd, \
                                 hours HH (24-hour) or hh (12-hour), minutes mm, seconds ss, AM/PM A",
                            )
                            .small()
                            .weak(),
                        );
                    });
                    section(ui, "Dates in folder names", |ui| {
                        date_format_editor(ui, &mut self.cfg, sample, "settings");
                        ui.label(RichText::new("Also used for the Date boxes of each project.").weak());
                    });
                    section(ui, "Shoots over several days", |ui| range_editor(ui, &mut self.cfg, sample));
                    self.result_section(ui, sample);
                }
                SettingsTab::Folders => {
                    section(ui, "Folders", |ui| folders_editor(ui, &mut self.cfg, "settings"));
                    section(ui, "File names", |ui| names_editor(ui, &mut self.cfg, "settings"));
                    self.result_section(ui, sample);
                }
                SettingsTab::Import => {
                    section(ui, "Projects", |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("One project per day. After midnight it stays the same day unless a pause is longer than");
                            ui.add_enabled(
                                editable,
                                egui::DragValue::new(&mut self.cfg.gap_hours).range(0.5..=24.0).speed(0.25).suffix(" h"),
                            );
                            if ui
                                .add_enabled(editable, egui::Button::new("Regroup now"))
                                .on_hover_text("Group this card's files by day again (names typed for the same day are kept)")
                                .clicked()
                            {
                                regroup = true;
                            }
                        });
                        ui.label(
                            RichText::new("For a shoot over several days, tick \"Multi-day shoot\" on the Import tab, or change a project's last day.")
                                .weak(),
                        );
                    });
                    section(ui, "Already imported", |ui| {
                        ui.checkbox(&mut self.cfg.untick_imported, "Untick files that were imported before");
                        if ui
                            .checkbox(&mut self.cfg.search_library, "Also search the main folder for copies made by hand or by other programs")
                            .on_hover_text("Matches size, capture time and file content, so renamed copies are found too")
                            .changed()
                            && self.cfg.search_library
                        {
                            recheck = true;
                        }
                    });
                }
                SettingsTab::Brands => {
                    section(ui, "Saved brands", |ui| self.brands_editor(ui));
                }
                SettingsTab::List => {
                    section(ui, "Columns", |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.add_enabled(false, egui::Checkbox::new(&mut true, "Name"));
                            for c in SortColumn::OPTIONAL {
                                let mut on = !self.cfg.hidden_columns.contains(&c);
                                if ui.checkbox(&mut on, c.title()).changed() {
                                    if on {
                                        self.cfg.hidden_columns.retain(|&h| h != c);
                                    } else {
                                        self.cfg.hidden_columns.push(c);
                                        if self.cfg.sort_column == c {
                                            self.cfg.sort_column = SortColumn::Date;
                                            self.cfg.sort_desc = false;
                                        }
                                    }
                                }
                            }
                        });
                        ui.label(RichText::new("In the list: click a column title to sort, click again to reverse, right-click to pick columns.").weak());
                    });
                    section(ui, "Video preview", |ui| {
                        ui.checkbox(&mut self.cfg.autoplay, "Play a video as soon as it is selected");
                        ui.checkbox(&mut self.cfg.start_muted, "Start videos with the sound off");
                    });
                }
            }
            ui.add_space(20.0);
        });
        if self.cfg != before {
            self.cfg.save();
            self.refresh_date_texts();
            self.refresh_list_dates();
        }
        if regroup {
            self.regroup();
        }
        if recheck && matches!(self.phase, Phase::Ready) {
            self.start_library_check();
        }
    }

    /// Example paths for the current folder and name settings.
    fn result_section(&self, ui: &mut egui::Ui, sample: NaiveDate) {
        section(ui, "Result", |ui| {
            ui.label(RichText::new("A shoot over two days would be saved as:").weak());
            for line in self.example_paths(sample) {
                ui.label(RichText::new(line).color(theme::TEXT));
            }
        });
    }

    /// Where a photo from day 1 and a video from day 2 of a two-day project would go.
    fn example_paths(&self, day1: NaiveDate) -> Vec<String> {
        let day2 = day1.succ_opt().unwrap_or(day1);
        let root = self.cfg.library_root.trim();
        let root = PathBuf::from(if root.is_empty() { "<main folder>" } else { root });
        let brand = self.cfg.brands.first().map(String::as_str).unwrap_or("Brand");
        let project = copy::project_dir(&self.cfg, &root, None, day1, day2, brand, "Wedding");
        let b = copy::sanitize(brand);
        let photo = copy::example_name(&self.cfg, &b, "Wedding", Kind::Photo, day1, "ARW");
        let video = copy::example_name(&self.cfg, &b, "Wedding", Kind::Video, day2, "MP4");
        vec![
            copy::file_dir(
                &self.cfg,
                &project,
                &copy::FileInfo { kind: Kind::Photo, day: day1, ext: "ARW", brand: &b, project: "Wedding" },
            )
            .join(photo)
            .display()
            .to_string(),
            copy::file_dir(
                &self.cfg,
                &project,
                &copy::FileInfo { kind: Kind::Video, day: day2, ext: "MP4", brand: &b, project: "Wedding" },
            )
            .join(video)
            .display()
            .to_string(),
        ]
    }

    /// Visible columns of a file row (or the header) and where each one sits.
    fn columns(&self, rect: Rect) -> Vec<(SortColumn, Rect)> {
        let shown = |c: SortColumn| !self.cfg.hidden_columns.contains(&c);
        let fixed: f32 = COL_WIDTHS.iter().filter(|(c, _)| shown(*c)).map(|(_, w)| w).sum();
        let name_w = (rect.width() - CHECK_W - fixed).max(110.0);
        let mut x = rect.left() + CHECK_W;
        let mut out = vec![(SortColumn::Name, Rect::from_x_y_ranges(x..=x + name_w, rect.y_range()))];
        x += name_w;
        for (c, w) in COL_WIDTHS {
            if shown(c) {
                out.push((c, Rect::from_x_y_ranges(x..=x + w, rect.y_range())));
                x += w;
            }
        }
        out
    }

    /// Explorer-style column header above a project's files: click to sort, click again to
    /// reverse, right-click to choose the columns.
    fn column_header(&mut self, ui: &mut egui::Ui, gi: usize) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
        let mut clicked = None;
        let mut responses = Vec::new();
        for (col, cell) in self.columns(rect) {
            let hit = if col == SortColumn::Name { Rect::from_x_y_ranges(rect.left()..=cell.right(), rect.y_range()) } else { cell };
            let resp = ui.interact(hit, egui::Id::unique(("photosort-col", gi, col.title())), Sense::click());
            let v = ui.visuals();
            if resp.hovered() {
                ui.painter().rect_filled(cell, 2.0, theme::RAISED);
            }
            let p = ui.painter().with_clip_rect(cell);
            let active = self.cfg.sort_column == col;
            let color = if active { v.strong_text_color() } else { v.weak_text_color() };
            let font = FontId::proportional(12.5);
            let (anchor, pos) = if col == SortColumn::Size {
                (Align2::RIGHT_CENTER, pos2(cell.right() - 22.0, cell.center().y))
            } else {
                (Align2::LEFT_CENTER, pos2(cell.left() + 2.0, cell.center().y))
            };
            let text = p.text(pos, anchor, col.title(), font, color);
            if active {
                // small triangle: up = first to last, down = last to first
                let c = pos2(text.right() + 9.0, cell.center().y);
                let pts = if self.cfg.sort_desc {
                    vec![c + vec2(-4.0, -2.5), c + vec2(4.0, -2.5), c + vec2(0.0, 3.0)]
                } else {
                    vec![c + vec2(-4.0, 2.5), c + vec2(4.0, 2.5), c + vec2(0.0, -3.0)]
                };
                p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
            }
            if resp.clicked() {
                clicked = Some(col);
            }
            responses.push(resp);
        }
        ui.painter().hline(rect.x_range(), rect.bottom(), ui.visuals().widgets.noninteractive.bg_stroke);
        let hidden = self.cfg.hidden_columns.clone();
        let mut toggle = None;
        for resp in &responses {
            resp.context_menu(|ui| {
                ui.label(RichText::new("Show columns").weak());
                ui.add_enabled(false, egui::Checkbox::new(&mut true, "Name"));
                for c in SortColumn::OPTIONAL {
                    let mut on = !hidden.contains(&c);
                    if ui.checkbox(&mut on, c.title()).changed() {
                        toggle = Some(c);
                    }
                }
            });
        }
        if let Some(c) = toggle {
            if let Some(pos) = self.cfg.hidden_columns.iter().position(|&h| h == c) {
                self.cfg.hidden_columns.remove(pos);
            } else {
                self.cfg.hidden_columns.push(c);
                if self.cfg.sort_column == c {
                    self.cfg.sort_column = SortColumn::Date;
                    self.cfg.sort_desc = false;
                }
            }
            self.cfg.save();
        }
        if let Some(col) = clicked {
            if self.cfg.sort_column == col {
                self.cfg.sort_desc = !self.cfg.sort_desc;
            } else {
                self.cfg.sort_column = col;
                self.cfg.sort_desc = false;
            }
            self.cfg.save();
            self.requested_for = None;
        }
    }

    /// Saved brands: add or remove. Each project picks its brand from this list.
    fn brands_editor(&mut self, ui: &mut egui::Ui) {
        let mut remove = None;
        let mut add = false;
        ui.scope(|ui| {
            if self.cfg.brands.is_empty() {
                ui.label(RichText::new("No brands yet. Add the brands you shoot for; each project then picks one.").weak());
            }
            ui.horizontal_wrapped(|ui| {
                for (i, b) in self.cfg.brands.iter().enumerate() {
                    egui::Frame::new()
                        .fill(ui.visuals().widgets.inactive.weak_bg_fill)
                        .corner_radius(3.0)
                        .inner_margin(egui::Margin::symmetric(6, 2))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(b.as_str());
                                if ui.small_button("x").on_hover_text("Remove from the list").clicked() {
                                    remove = Some(i);
                                }
                            });
                        });
                }
            });
            ui.horizontal(|ui| {
                let r = ui.add(TextEdit::singleline(&mut self.new_brand).hint_text("New brand").desired_width(200.0));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if ui.button("Add").clicked() || enter {
                    add = true;
                }
            });
        });
        if let Some(i) = remove {
            self.cfg.brands.remove(i);
            self.cfg.save();
        }
        if add {
            let name = std::mem::take(&mut self.new_brand);
            self.cfg.add_brand(&name);
        }
    }

    /// Play/pause, seek bar, time and mute under the video.
    fn play_bar(&mut self, ui: &mut egui::Ui, rect: Rect) {
        self.volume_hole = None;
        let Some(m) = &self.mpv else { return };
        let st = m.state();
        let mut bar = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(6.0, 3.0))).layout(Layout::left_to_right(Align::Center)));
        let icon = if st.paused { Icon::Play } else { Icon::Pause };
        if icon_button(&mut bar, icon).on_hover_text("Play / pause (or click the video)").clicked() {
            m.toggle_pause();
        }
        let duration = st.duration.max(0.0);
        let value = self.scrub.unwrap_or(st.pos).clamp(0.0, duration);
        let clock = |s: f64| RichText::new(fmt_clock(s)).font(theme::figures(12.5)).color(SOFT);
        bar.label(clock(value));
        // from the right: sound, length, then the seek bar takes all the room left
        let mut right =
            bar.new_child(UiBuilder::new().max_rect(bar.available_rect_before_wrap()).layout(Layout::right_to_left(Align::Center)));
        let volume = self.cfg.volume.min(100);
        let sound = if st.muted || volume == 0 { Icon::Muted } else { Icon::Sound };
        let button = icon_button(&mut right, sound);
        if button.clicked() {
            m.toggle_mute();
        }
        right.label(clock(duration));
        let (rect, _) = right.allocate_exact_size(vec2(right.available_width().max(40.0), 26.0), Sense::hover());
        let fraction = if duration > 0.0 { (value / duration) as f32 } else { 0.0 };
        let (r, at) = theme::track(&mut right, rect, egui::Id::unique("photosort-seek"), fraction, duration > 0.0);
        let to_time = |f: f32| f as f64 * duration;
        if r.drag_stopped() || r.clicked() {
            m.seek(at.map(to_time).or(self.scrub).unwrap_or(value), true); // frame-accurate on release
            self.scrub = None;
        } else if let Some(f) = at {
            let t = to_time(f);
            if self.scrub != Some(t) {
                m.seek(t, false);
            }
            self.scrub = Some(t);
        } else if let Some(t) = self.scrub.take() {
            m.seek(t, true);
        }

        // Sound: click to mute; hover for the volume, which is kept for the next videos.
        let pop = Rect::from_min_max(
            pos2(button.rect.center().x - 18.0, button.rect.top() - 140.0),
            pos2(button.rect.center().x + 18.0, button.rect.top() - 4.0),
        );
        let near = ui.ctx().pointer_hover_pos().is_some_and(|p| pop.union(button.rect).expand(6.0).contains(p));
        if button.hovered() {
            self.volume_open = true;
        } else if !near && !self.volume_held {
            self.volume_open = false;
        }
        if !self.volume_open {
            return;
        }
        self.volume_hole = Some(pop);
        let ctx = ui.ctx().clone();
        egui::Area::new(egui::Id::unique("photosort-volume")).order(egui::Order::Foreground).fixed_pos(pop.min).show(&ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(pop.size(), Sense::hover());
            ui.painter().rect_filled(rect, 4.0, theme::RAISED);
            let shown = if st.muted { 0 } else { volume };
            let line = Rect::from_min_max(pos2(rect.left(), rect.top() + 28.0), pos2(rect.right(), rect.bottom() - 12.0));
            let (r, at) = theme::track_upright(ui, line, egui::Id::unique("photosort-volume-bar"), shown as f32 / 100.0);
            self.volume_held = r.is_pointer_button_down_on() || r.dragged();
            let mut level = shown;
            if let Some(f) = at {
                level = (f * 100.0).round() as u8;
                if level != shown {
                    m.set_volume(level);
                    if st.muted && level > 0 {
                        m.toggle_mute();
                    }
                    self.cfg.volume = level;
                }
            }
            if r.drag_stopped() || r.clicked() {
                self.cfg.save();
            }
            ui.painter().text(
                pos2(rect.center().x, rect.top() + 14.0),
                Align2::CENTER_CENTER,
                format!("{level}"),
                theme::figures(12.0),
                SOFT,
            );
        });
    }

    fn row(&mut self, ui: &mut egui::Ui, idx: usize, editable: bool, action: &mut Option<Action>) {
        let h = 26.0;
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
        if self.scroll_to_cursor && self.cursor == Some(idx) {
            ui.scroll_to_rect(rect, None);
            self.scroll_to_cursor = false;
        }
        if ui.is_rect_visible(rect) {
            let it = &self.items[idx];
            let painter = ui.painter();
            if self.selected.contains(&idx) {
                painter.rect_filled(rect, 3.0, theme::SELECT);
            } else if resp.hovered() {
                painter.rect_filled(rect, 3.0, theme::RAISED);
            }
            if self.cursor == Some(idx) {
                painter.rect_filled(Rect::from_min_size(rect.min + vec2(0.0, 6.0), vec2(2.5, h - 12.0)), 1.0, ACCENT);
            }
            let color = if it.include { theme::TEXT } else { MUTED };
            let soft = if it.include { SOFT } else { MUTED };
            let check = Rect::from_center_size(pos2(rect.left() + 15.0, rect.center().y), vec2(14.0, 14.0));
            if it.include {
                painter.rect_filled(check, 2.5, ACCENT);
                let a = check.left_center() + vec2(3.2, 0.3);
                let b = check.center_bottom() + vec2(-1.0, -3.6);
                let c = check.right_top() + vec2(-3.2, 3.6);
                let s = Stroke::new(1.8, theme::ON_ACCENT);
                painter.line_segment([a, b], s);
                painter.line_segment([b, c], s);
            } else {
                painter.rect_stroke(check, 2.5, Stroke::new(1.2, Color32::from_rgb(0x5C, 0x5E, 0x64)), StrokeKind::Inside);
            }
            let font = FontId::proportional(13.5);
            let figs = theme::figures(13.0);
            let y = rect.center().y;
            for (col, cell) in self.columns(rect) {
                let p = painter.with_clip_rect(Rect::from_min_max(cell.min, pos2(cell.max.x - 6.0, cell.max.y)));
                let left = pos2(cell.left() + 2.0, y);
                match col {
                    SortColumn::Name => {
                        p.text(left, Align2::LEFT_CENTER, &it.label, font.clone(), color);
                    }
                    SortColumn::Date => {
                        p.text(left, Align2::LEFT_CENTER, &self.dates[idx], figs.clone(), soft);
                    }
                    SortColumn::Type => {
                        let kind = match it.kind {
                            Kind::Photo => "Photo",
                            Kind::Video => "Video",
                        };
                        p.text(left, Align2::LEFT_CENTER, kind, font.clone(), MUTED);
                    }
                    SortColumn::Format => {
                        p.text(left, Align2::LEFT_CENTER, &self.formats[idx], font.clone(), MUTED);
                    }
                    SortColumn::Status => {
                        if it.already {
                            p.text(left, Align2::LEFT_CENTER, "Imported", FontId::proportional(12.5), INFO);
                        }
                    }
                    SortColumn::Size => {
                        p.text(pos2(cell.right() - 8.0, y), Align2::RIGHT_CENTER, fmt_size(it.size), figs.clone(), soft);
                    }
                }
            }
        }
        let resp = match self.existing.get(&idx) {
            Some(p) => resp.on_hover_text(format!("Already imported:\n{}", p.display())),
            None => resp,
        };
        if resp.clicked() {
            let on_check = resp.interact_pointer_pos().is_some_and(|p| p.x < rect.left() + 26.0);
            let m = ui.input(|i| i.modifiers);
            *action = Some(if on_check && editable {
                Action::ToggleInclude(idx)
            } else {
                Action::Select { idx, ctrl: m.command, shift: m.shift }
            });
        }
        if resp.secondary_clicked() && !self.selected.contains(&idx) {
            *action = Some(Action::Select { idx, ctrl: false, shift: false });
        }
        if editable {
            resp.context_menu(|ui| {
                let n = if self.selected.contains(&idx) { self.selected.len() } else { 1 };
                ui.label(RichText::new(if n == 1 { "1 file".to_string() } else { format!("{n} files") }).weak());
                if ui.button("Copy").clicked() {
                    *action = Some(Action::SetInclude(true));
                    ui.close();
                }
                if ui.button("Don't copy").clicked() {
                    *action = Some(Action::SetInclude(false));
                    ui.close();
                }
                ui.separator();
                ui.menu_button("Move to project", |ui| {
                    for (gi, g) in self.groups.iter().enumerate() {
                        let name = if g.project.trim().is_empty() {
                            format!("Project {} · {}", gi + 1, copy::date_label(g.from, g.to, &self.cfg))
                        } else {
                            format!("{} · {}", g.project.trim(), copy::date_label(g.from, g.to, &self.cfg))
                        };
                        if ui.button(name).clicked() {
                            *action = Some(Action::MoveTo(gi));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button("New project").clicked() {
                        *action = Some(Action::MoveToNew);
                        ui.close();
                    }
                });
                if ui
                    .button("Start a new project from this file")
                    .on_hover_text("This file and everything shot after it move to a new project")
                    .clicked()
                {
                    *action = Some(Action::SplitAt(idx));
                    ui.close();
                }
            });
        }
    }

    fn file_list(&mut self, ui: &mut egui::Ui) {
        if let Phase::Scanning(_) = self.phase {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.spinner();
                ui.label(format!("Reading the card… {} files", self.scanned));
            });
            return;
        }
        if self.items.is_empty() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| ui.label("No photos or videos found here."));
            return;
        }
        let editable = matches!(self.phase, Phase::Ready);
        self.multi_day_box(ui, editable);
        let mut action = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(ui.available_width() - SCROLL_GAP);
            for gi in 0..self.groups.len() {
                self.group_header(ui, gi, editable, &mut action);
                self.column_header(ui, gi);
                let shown = self.display(&self.groups[gi].items);
                if shown.is_empty() {
                    let msg = if self.show == Show::Ticked { "Nothing ticked in this project" } else { "Nothing unticked in this project" };
                    ui.add_space(6.0);
                    ui.label(RichText::new(msg).color(MUTED));
                }
                for idx in shown {
                    self.row(ui, idx, editable, &mut action);
                }
            }
        });
        if let Some((gi, from, to)) = self.pending_range.take() {
            if editable {
                self.set_range(gi, from, to);
            }
            if !matches!(action, Some(Action::Select { .. })) {
                action = None; // project numbers may have changed
            }
        }
        if let Some(a) = action
            && (editable || matches!(a, Action::Select { .. }))
        {
            self.apply(a);
        }
    }

    fn request_previews(&mut self, idx: usize) {
        if self.requested_for == Some(idx) {
            return;
        }
        self.requested_for = Some(idx);
        let order = self.order();
        let pos = order.iter().position(|&i| i == idx).unwrap_or(0);
        // lowest priority first: the selected photo is loaded first, then its neighbours
        let list = [pos + 3, pos + 2, pos.wrapping_sub(1), pos + 1, pos]
            .into_iter()
            .filter_map(|p| order.get(p).copied())
            .filter(|i| self.items[*i].kind == Kind::Photo && !self.textures.contains_key(i))
            .map(|i| (i, self.items[i].files[0].0.clone()))
            .collect();
        self.loader.request(list);
    }

    fn preview_panel(&mut self, ui: &mut egui::Ui) {
        let full = ui.available_rect_before_wrap();
        let area = Rect::from_min_max(full.min, pos2(full.max.x, full.max.y - 34.0));
        ui.painter().rect_filled(area, 4.0, theme::SUNKEN);
        let copying = matches!(self.phase, Phase::Copying(_));
        let mut video_area = None;
        let mut message: Option<String> = None;
        match self.cursor {
            Some(idx) if !copying => {
                let kind = self.items[idx].kind;
                match kind {
                    Kind::Photo => {
                        self.request_previews(idx);
                        match self.textures.get(&idx) {
                            Some(Ok(tex)) => {
                                let size = tex.resolution_vec2();
                                let scale = (area.width() / size.x).min(area.height() / size.y);
                                let r = Rect::from_center_size(area.center(), size * scale);
                                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                                ui.painter().image(tex.id(), r, uv, Color32::WHITE);
                            }
                            Some(Err(e)) => message = Some(e.clone()),
                            None => message = Some("Loading preview…".to_string()),
                        }
                    }
                    Kind::Video if self.dialog.is_some() || self.progress_open => {
                        message = Some(String::new()); // the video window would cover the import window
                    }
                    Kind::Video => {
                        if self.mpv.is_none() && self.mpv_error.is_none() {
                            let ctx = self.ctx.clone();
                            let started = self
                                .hwnd
                                .ok_or_else(|| "No window handle".to_string())
                                .and_then(|h| Mpv::start(h, move || ctx.request_repaint()));
                            match started {
                                Ok(m) => self.mpv = Some(m),
                                Err(e) => self.mpv_error = Some(e),
                            }
                        }
                        if let Some(e) = &self.mpv_error {
                            message = Some(e.clone());
                        } else {
                            if self.playing != Some(idx) {
                                if let Some(m) = &self.mpv {
                                    m.play(&self.items[idx].files[0].0, !self.cfg.autoplay, self.cfg.start_muted, self.cfg.volume);
                                }
                                self.playing = Some(idx);
                                self.scrub = None;
                            }
                            let bar = Rect::from_min_max(pos2(area.left(), area.bottom() - 34.0), area.max);
                            let video = Rect::from_min_max(area.min, pos2(area.right(), bar.top() - 2.0));
                            self.play_bar(ui, bar);
                            let click = ui.interact(video, egui::Id::unique("photosort-video-click"), Sense::click());
                            if click.clicked()
                                && let Some(m) = &self.mpv
                            {
                                m.toggle_pause();
                            }
                            video_area = Some(video);
                        }
                    }
                }
                let it = &self.items[idx];
                let y = full.bottom() - 15.0;
                let p = ui.painter();
                let name = p.text(pos2(full.left() + 2.0, y), Align2::LEFT_CENTER, &it.label, theme::semibold(13.5), theme::TEXT);
                let date = p.text(pos2(name.right() + 18.0, y), Align2::LEFT_CENTER, &self.dates[idx], theme::figures(13.0), MUTED);
                let size = p.text(pos2(date.right() + 18.0, y), Align2::LEFT_CENTER, fmt_size(it.size), theme::figures(13.0), MUTED);
                if !it.include {
                    p.text(pos2(size.right() + 18.0, y), Align2::LEFT_CENTER, "Not ticked for import", FontId::proportional(13.0), MUTED);
                }
            }
            _ if copying => message = Some("Preview is paused while copying, so the card is read at full speed.".to_string()),
            _ => message = Some("Select a file to preview".to_string()),
        }
        if let Some(m) = message {
            ui.painter().text(area.center(), Align2::CENTER_CENTER, m, FontId::proportional(15.0), ui.visuals().weak_text_color());
        }
        if video_area.is_none() && self.playing.is_some() {
            self.stop_video();
        }
        if let Some(m) = &mut self.mpv {
            let ppp = ui.ctx().pixels_per_point();
            m.place(video_area.map(|r| {
                [
                    (r.left() * ppp).round() as i32,
                    (r.top() * ppp).round() as i32,
                    (r.width() * ppp).round() as i32,
                    (r.height() * ppp).round() as i32,
                ]
            }));
            let hole = self.volume_hole.zip(video_area).and_then(|(h, v)| {
                let h = h.intersect(v);
                (h.width() > 0.0 && h.height() > 0.0).then(|| {
                    [
                        ((h.left() - v.left()) * ppp).floor() as i32,
                        ((h.top() - v.top()) * ppp).floor() as i32,
                        ((h.right() - v.left()) * ppp).ceil() as i32,
                        ((h.bottom() - v.top()) * ppp).ceil() as i32,
                    ]
                })
            });
            m.cut(hole);
        }
        ui.allocate_rect(full, Sense::hover());
    }

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        let (mut start, mut close, mut reopen) = (false, false, false);
        ui.horizontal_centered(|ui| match &self.phase {
            Phase::Scanning(_) => {
                ui.spinner();
                ui.label(RichText::new(format!("Reading the card: {} files so far", self.scanned)).color(MUTED));
            }
            Phase::Ready => {
                let n: usize = self.included().map(|it| it.files.len()).sum();
                let bytes: u64 = self.included().map(|it| it.size).sum();
                if n == 0 {
                    let msg = if self.items.iter().all(|i| i.already) {
                        "Everything on this card was imported before."
                    } else {
                        "Tick the files you want to import."
                    };
                    ui.label(RichText::new(msg).color(WARN));
                } else {
                    ui.label(RichText::new(format!("{n} files")).font(theme::figures(16.0)).color(theme::TEXT));
                    ui.label(RichText::new(fmt_size(bytes)).font(theme::figures(16.0)).color(MUTED));
                    ui.add_space(6.0);
                    ui.label(RichText::new("ticked for import").color(MUTED));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let b = theme::primary(format!("Import {n} files…")).min_size(vec2(190.0, 36.0));
                    if ui.add_enabled(n > 0, b).on_hover_text("Choose where the files go, then copy").clicked() {
                        start = true;
                    }
                    ui.add_space(10.0);
                    ui.label(RichText::new("Shortcuts").color(MUTED)).on_hover_text(SHORTCUTS);
                });
            }
            Phase::Copying(c) => {
                let pct = if c.total > 0 { c.done as f64 * 100.0 / c.total as f64 } else { 0.0 };
                ui.spinner();
                let what = if c.paused_at.is_some() { "Import paused" } else { "Importing" };
                ui.label(RichText::new(format!("{what}  {pct:.0}%")).color(MUTED));
            }
            Phase::Done(d) => {
                let msg = if d.deleted > 0 {
                    format!("Import cancelled. {} copied files were deleted again.", d.deleted)
                } else if d.cancelled {
                    format!("Import cancelled after {} files.", d.copied)
                } else if d.errors.is_empty() {
                    format!("{} files imported. The card was not changed.", d.copied)
                } else {
                    format!("{} files imported, {} problem(s).", d.copied, d.errors.len())
                };
                ui.label(RichText::new(msg).color(theme::TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(theme::primary("Close PhotoSort").min_size(vec2(150.0, 36.0))).clicked() {
                        close = true;
                    }
                    if ui.add(egui::Button::new("Show summary").min_size(vec2(0.0, 36.0)).corner_radius(4.0)).clicked() {
                        reopen = true;
                    }
                });
            }
        });
        if start {
            self.open_import_dialog();
        }
        if reopen {
            self.progress_open = true;
        }
        if close {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll();
        if ctx.input(|i| i.viewport().close_requested()) && matches!(self.phase, Phase::Copying(_)) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.close_blocked = true;
            self.progress_open = true;
        }
        let bar = |m: egui::Margin| egui::Frame::new().fill(theme::BG).inner_margin(m);
        let top = egui::Margin { left: 16, right: 0, top: 0, bottom: 0 };
        egui::Panel::top("top").exact_size(48.0).frame(bar(top)).show(ui, |ui| self.top_bar(ui));
        if self.tab == Tab::Settings {
            if self.playing.is_some() {
                self.stop_video(); // the video sits in its own window on top: hide it
            }
            egui::Panel::left("settings-nav")
                .resizable(false)
                .exact_size(240.0)
                .frame(bar(egui::Margin::symmetric(12, 0)))
                .show(ui, |ui| self.settings_nav(ui));
            egui::CentralPanel::default()
                .frame(bar(egui::Margin { left: 40, right: 24, top: 0, bottom: 0 }))
                .show(ui, |ui| self.settings_page(ui));
        } else {
            egui::Panel::bottom("bottom").exact_size(62.0).frame(bar(egui::Margin::symmetric(16, 0))).show(ui, |ui| self.bottom_bar(ui));
            egui::Panel::left("files")
                .resizable(true)
                .default_size(680.0)
                .min_size(540.0)
                .frame(bar(egui::Margin { left: 16, right: 14, top: 12, bottom: 0 }))
                .show(ui, |ui| self.file_list(ui));
            egui::CentralPanel::default().frame(bar(egui::Margin::same(14))).show(ui, |ui| self.preview_panel(ui));
        }
        self.import_dialog(&ctx);
        self.progress_window(&ctx);
        resize_edges(&ctx);
        self.keyboard(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Phase::Copying(c) = &self.phase {
            c.cancel.store(true, Ordering::Relaxed);
        }
        self.mpv = None; // stops the mpv process
    }
}

/// The frame of the import and progress dialogs: room between the edge and the content.
fn dialog_frame(ctx: &egui::Context) -> egui::Frame {
    egui::Frame::popup(&ctx.global_style()).inner_margin(egui::Margin::same(24))
}

/// A big figure and the words after it, standing on the same baseline. The words start where the
/// widest figure of that length would end, so they stay put while the digits change.
/// Returns the top at which more small text sits on that baseline too.
fn figure_line(ui: &mut egui::Ui, figure: &str, words: &str) -> f32 {
    let big = |s: String| ui.painter().layout_no_wrap(s, theme::figures(36.0), theme::TEXT);
    let ascent = |g: &egui::Galley| g.rows.first().and_then(|r| r.glyphs.first()).map_or(0.0, |g| g.font_ascent);
    let digit = ('0'..='9').map(|c| big(c.to_string()).size().x).fold(0.0, f32::max);
    let widest: f32 = figure.chars().map(|c| if c.is_ascii_digit() { digit } else { big(c.to_string()).size().x }).sum();
    let number = big(figure.to_string());
    let words = ui.painter().layout_no_wrap(words.to_string(), theme::figures(15.0), MUTED);
    let (rect, _) = ui.allocate_exact_size(vec2(widest + 8.0 + words.size().x, number.size().y), egui::Sense::hover());
    // The font's own drop grows with its size and is not part of the ascent.
    let y = rect.top() + ascent(&number) - ascent(&words) + (36.0 - 15.0) * theme::FIGURES_DROP;
    ui.painter().galley(rect.min, number, theme::TEXT);
    ui.painter().galley(egui::pos2(rect.left() + widest + 8.0, y), words, MUTED);
    y
}

pub fn fmt_size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.0} MB", b / 1e6)
    } else {
        format!("{:.0} KB", b / 1e3)
    }
}

fn fmt_duration(secs: f64) -> String {
    let s = secs.round() as u64;
    if s >= 3600 {
        format!("{} h {} min", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{} min", s.div_ceil(60))
    } else {
        format!("{s} s")
    }
}

fn free_space(dir: &str) -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let w = wide(dir);
    let mut free = 0u64;
    // SAFETY: `w` is a NUL-terminated path that outlives the call; `free` is a valid u64 to write to; the other outputs may be null.
    let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

#[derive(Clone, Copy)]
enum Icon {
    Play,
    Pause,
    Sound,
    Muted,
    Up,
    Down,
    Remove,
}

/// Small button with a drawn icon (the built-in fonts have no media symbols).
#[derive(Clone, Copy)]
enum WindowButton {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// Minimize, maximize and close, drawn like Windows' own.
fn window_button(ui: &mut egui::Ui, kind: WindowButton) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(46.0, ui.available_height()), Sense::click());
    let close = matches!(kind, WindowButton::Close);
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, 0.0, if close { Color32::from_rgb(0xC4, 0x2B, 0x1C) } else { theme::HOVER });
    }
    let c = match (resp.hovered(), close) {
        (true, true) => Color32::WHITE,
        (true, false) => theme::TEXT,
        _ => Color32::from_rgb(0xC4, 0xC6, 0xCA),
    };
    let s = Stroke::new(1.0, c);
    let m = pos2(rect.center().x.round() + 0.5, rect.center().y.round() + 0.5); // on a pixel: sharp 1 px lines
    match kind {
        WindowButton::Minimize => {
            p.line_segment([m + vec2(-5.0, 0.0), m + vec2(5.0, 0.0)], s);
        }
        WindowButton::Maximize => {
            p.rect_stroke(Rect::from_min_max(m - vec2(5.0, 5.0), m + vec2(5.0, 5.0)), 1.0, s, StrokeKind::Middle);
        }
        WindowButton::Restore => {
            p.rect_stroke(Rect::from_min_max(m + vec2(-5.0, -3.0), m + vec2(3.0, 5.0)), 1.0, s, StrokeKind::Middle);
            p.line_segment([m + vec2(-3.0, -5.0), m + vec2(5.0, -5.0)], s);
            p.line_segment([m + vec2(5.0, -5.0), m + vec2(5.0, 3.0)], s);
        }
        WindowButton::Close => {
            p.line_segment([m + vec2(-5.0, -5.0), m + vec2(5.0, 5.0)], s);
            p.line_segment([m + vec2(-5.0, 5.0), m + vec2(5.0, -5.0)], s);
        }
    }
    resp
}

/// The window has no Windows frame, so its edges are made to resize it here.
fn resize_edges(ctx: &egui::Context) {
    use egui::{CursorIcon, ResizeDirection as D};
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)) {
        return;
    }
    let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    let r = ctx.content_rect();
    let edge = 5.0;
    let (west, east) = (p.x - r.left() < edge, r.right() - p.x < edge);
    let (north, south) = (p.y - r.top() < edge, r.bottom() - p.y < edge);
    let direction = match (north, south, west, east) {
        (true, _, true, _) => D::NorthWest,
        (true, _, _, true) => D::NorthEast,
        (_, true, true, _) => D::SouthWest,
        (_, true, _, true) => D::SouthEast,
        (true, ..) => D::North,
        (_, true, ..) => D::South,
        (_, _, true, _) => D::West,
        (_, _, _, true) => D::East,
        _ => return,
    };
    ctx.set_cursor_icon(match direction {
        D::North | D::South => CursorIcon::ResizeVertical,
        D::West | D::East => CursorIcon::ResizeHorizontal,
        D::NorthWest | D::SouthEast => CursorIcon::ResizeNwSe,
        D::NorthEast | D::SouthWest => CursorIcon::ResizeNeSw,
    });
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}

fn icon_button(ui: &mut egui::Ui, icon: Icon) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 26.0), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, 3.0, theme::HOVER);
    }
    let c = if resp.hovered() { theme::TEXT } else { Color32::from_rgb(0xC4, 0xC6, 0xCA) };
    let m = rect.center();
    let poly = |pts: &[egui::Vec2]| egui::Shape::convex_polygon(pts.iter().map(|d| m + *d).collect(), c, Stroke::NONE);
    let s = Stroke::new(1.6, c);
    match icon {
        Icon::Play => {
            p.add(poly(&[vec2(-4.0, -6.5), vec2(6.0, 0.0), vec2(-4.0, 6.5)]));
        }
        Icon::Pause => {
            p.rect_filled(Rect::from_center_size(m - vec2(3.5, 0.0), vec2(3.0, 12.0)), 1.0, c);
            p.rect_filled(Rect::from_center_size(m + vec2(3.5, 0.0), vec2(3.0, 12.0)), 1.0, c);
        }
        Icon::Sound | Icon::Muted => {
            p.rect_filled(Rect::from_min_max(m + vec2(-8.0, -3.0), m + vec2(-4.0, 3.0)), 0.0, c);
            p.add(poly(&[vec2(-4.0, -3.0), vec2(1.0, -7.0), vec2(1.0, 7.0), vec2(-4.0, 3.0)]));
            if matches!(icon, Icon::Muted) {
                p.line_segment([m + vec2(3.5, -3.5), m + vec2(9.5, 3.5)], s);
                p.line_segment([m + vec2(3.5, 3.5), m + vec2(9.5, -3.5)], s);
            } else {
                p.add(egui::Shape::line(vec![m + vec2(3.5, -3.0), m + vec2(5.0, 0.0), m + vec2(3.5, 3.0)], s));
                p.add(egui::Shape::line(vec![m + vec2(6.0, -6.0), m + vec2(8.5, 0.0), m + vec2(6.0, 6.0)], s));
            }
        }
        Icon::Up => {
            p.add(egui::Shape::line(vec![m + vec2(-4.5, 2.5), m + vec2(0.0, -2.0), m + vec2(4.5, 2.5)], s));
        }
        Icon::Down => {
            p.add(egui::Shape::line(vec![m + vec2(-4.5, -2.0), m + vec2(0.0, 2.5), m + vec2(4.5, -2.0)], s));
        }
        Icon::Remove => {
            p.line_segment([m + vec2(-4.0, -4.0), m + vec2(4.0, 4.0)], s);
            p.line_segment([m + vec2(-4.0, 4.0), m + vec2(4.0, -4.0)], s);
        }
    }
    resp
}

/// What to show for a copied shot: the copied photo, or the camera's own thumbnail of a clip
/// (Sony cards keep them in M4ROOT\THMBNL as <clip>T01.JPG).
fn thumb_source(src: &Path, dst: &Path, kind: Kind) -> Option<PathBuf> {
    match kind {
        Kind::Photo => Some(dst.to_path_buf()),
        Kind::Video => {
            let stem = src.file_stem()?.to_string_lossy().to_string();
            let p = src.parent()?.parent()?.join("THMBNL").join(format!("{stem}T01.JPG"));
            p.is_file().then_some(p)
        }
    }
}

/// The last copied shots, newest first, as a contact sheet of 6 x 3.
fn thumb_grid(ui: &mut egui::Ui, thumbs: &VecDeque<Thumb>) {
    let (cols, gap) = (6usize, 8.0);
    let w = (ui.available_width() - gap * (cols as f32 - 1.0)) / cols as f32;
    let h = (w * 2.0 / 3.0).round();
    let rows = THUMBS.div_ceil(cols);
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), rows as f32 * h + (rows as f32 - 1.0) * gap), Sense::hover());
    let p = ui.painter();
    for i in 0..THUMBS {
        let r = Rect::from_min_size(area.min + vec2((i % cols) as f32 * (w + gap), (i / cols) as f32 * (h + gap)), vec2(w, h));
        let Some(t) = thumbs.get(i) else {
            p.rect_filled(r, 3.0, theme::BG);
            continue;
        };
        p.rect_filled(r, 3.0, theme::SUNKEN);
        match &t.image {
            Some(Ok(tex)) => {
                // fill the tile, cropping the longer side
                let s = tex.resolution_vec2();
                let (tile, img) = (w / h, s.x / s.y.max(1.0));
                let uv = if img > tile {
                    let u = tile / img;
                    Rect::from_min_max(pos2((1.0 - u) / 2.0, 0.0), pos2((1.0 + u) / 2.0, 1.0))
                } else {
                    let v = img / tile;
                    Rect::from_min_max(pos2(0.0, (1.0 - v) / 2.0), pos2(1.0, (1.0 + v) / 2.0))
                };
                egui::Image::new((tex.id(), s)).uv(uv).corner_radius(3.0).paint_at(ui, r);
            }
            Some(Err(())) => {
                let name = p.with_clip_rect(r.shrink(6.0));
                name.text(r.center(), Align2::CENTER_CENTER, &t.name, FontId::proportional(11.5), MUTED);
            }
            None => {}
        }
        if t.kind == Kind::Video {
            let c = r.left_bottom() + vec2(15.0, -15.0);
            p.circle_filled(c, 10.0, Color32::from_black_alpha(150));
            let tri = vec![c + vec2(-3.0, -5.0), c + vec2(5.5, 0.0), c + vec2(-3.0, 5.0)];
            p.add(egui::Shape::convex_polygon(tri, Color32::WHITE, Stroke::NONE));
        }
    }
    if thumbs.is_empty() {
        p.text(area.center(), Align2::CENTER_CENTER, "Copied photos appear here", FontId::proportional(13.5), MUTED);
    }
}

/// The import settings in one line (shown in the import window).
fn settings_summary(cfg: &Config) -> String {
    let year = if cfg.year_folders { "a folder per year, " } else { "" };
    format!(
        "Your import settings: {year}project folder \"{}\", subfolders {}, file names \"{}\", dates {}.",
        cfg.folder_pattern,
        subfolder_summary(cfg),
        cfg.file_pattern,
        cfg.date_format
    )
}

fn subfolder_summary(cfg: &Config) -> String {
    let levels: Vec<String> = cfg
        .subfolders
        .iter()
        .filter(|s| !s.trim().is_empty())
        .map(|s| match config::SUBFOLDER_PRESETS.iter().find(|p| p.1 == s.as_str()) {
            Some(p) => p.0.to_lowercase(),
            None => format!("\"{s}\""),
        })
        .collect();
    if levels.is_empty() { "none".to_string() } else { levels.join(" > ") }
}

/// Project folders in the main folder to add files to, newest first.
fn recent_folders(cfg: &Config, years: &[i32]) -> Vec<PathBuf> {
    let root = PathBuf::from(cfg.library_root.trim());
    if cfg.library_root.trim().is_empty() || !root.is_dir() {
        return Vec::new();
    }
    let mut dirs: Vec<(Option<std::time::SystemTime>, PathBuf)> = Vec::new();
    let mut add = |p: &Path| {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    let modified = e.metadata().and_then(|m| m.modified()).ok();
                    dirs.push((modified, e.path()));
                }
            }
        }
    };
    if copy::year_first(cfg) {
        for y in years {
            add(&root.join(format!("{y:04}")));
        }
    } else {
        add(&root);
    }
    dirs.sort_by_key(|d| std::cmp::Reverse(d.0));
    dirs.into_iter().take(60).map(|d| d.1).collect()
}

/// `copy::year_dir`, looked up on the disk at most once a second per folder. The list asks for it
/// every time it is drawn, and the main folder can be on a slow, sleeping or network drive.
fn year_dir(known: &mut HashMap<(PathBuf, i32), (Instant, PathBuf)>, root: &Path, year: i32) -> PathBuf {
    let key = (root.to_path_buf(), year);
    if let Some((at, dir)) = known.get(&key)
        && at.elapsed() < Duration::from_secs(1)
    {
        return dir.clone();
    }
    if known.len() >= 64 {
        known.clear();
    }
    let dir = copy::year_dir(root, year);
    known.insert(key, (Instant::now(), dir.clone()));
    dir
}

/// A path shown from the main folder on, when it is inside it.
fn short_path(p: &Path, root: &str) -> String {
    match p.strip_prefix(root) {
        Ok(rel) if !root.is_empty() && !rel.as_os_str().is_empty() => rel.display().to_string(),
        _ => p.display().to_string(),
    }
}

/// Brand dropdown with an inline "New brand" box. Returns a brand the user added.
fn brand_combo(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    brand: &mut String,
    brands: &[String],
    new_brand: &mut String,
) -> Option<String> {
    let mut added = None;
    let shown = if brand.is_empty() { RichText::new("Choose brand").color(WARN) } else { RichText::new(brand.as_str()) };
    ComboBox::from_id_salt(id).width(140.0).selected_text(shown).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show_ui(
        ui,
        |ui| {
            for b in brands {
                if ui.selectable_value(brand, b.clone(), b.as_str()).clicked() {
                    ui.close();
                }
            }
            if brands.is_empty() {
                ui.label(RichText::new("No brands saved yet").weak());
            }
            ui.separator();
            ui.horizontal(|ui| {
                let r = ui.add(TextEdit::singleline(new_brand).hint_text("New brand").desired_width(120.0));
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if (ui.button("Add").clicked() || enter) && !new_brand.trim().is_empty() {
                    added = Some(std::mem::take(new_brand));
                    ui.close();
                }
            });
        },
    );
    added
}

/// Date format for folder names: presets, own pattern and an example.
fn date_format_editor(ui: &mut egui::Ui, cfg: &mut Config, sample: NaiveDate, salt: &str) {
    ui.horizontal(|ui| {
        let current = cfg.date_format.clone();
        ComboBox::from_id_salt((salt, "date-format")).width(110.0).selected_text("Choose…").show_ui(ui, |ui| {
            for f in copy::DATE_FORMATS {
                let mut c = cfg.clone();
                c.date_format = f.to_string();
                let text = format!("{f}    {}", copy::format_date(sample, &c));
                if ui.selectable_label(current == *f, text).clicked() {
                    cfg.date_format = f.to_string();
                }
            }
        });
        let ok = copy::chrono_format(&cfg.date_format).is_some();
        ui.add(TextEdit::singleline(&mut cfg.date_format).desired_width(110.0).text_color_opt((!ok).then_some(BAD)))
            .on_hover_text("Type your own: YYYY or YY = year, MM or MMM (Dec) = month, DD = day");
        if copy::chrono_format(&cfg.date_format).is_some() {
            ui.label(RichText::new(format!("e.g. {}", copy::format_date(sample, cfg))).weak());
        } else {
            ui.colored_label(BAD, "needs YYYY (or YY), MM (or MMM) and DD");
        }
    });
}

/// How a shoot over several days is named: its first and last day, short or in full.
fn range_editor(ui: &mut egui::Ui, cfg: &mut Config, sample: NaiveDate) {
    let last = sample.succ_opt().unwrap_or(sample);
    ui.checkbox(&mut cfg.date_range_in_name, "Show the first and last day in the folder name");
    ui.add_enabled_ui(cfg.date_range_in_name, |ui| {
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            for (style, label) in [(RangeStyle::Short, "Short"), (RangeStyle::Full, "Full")] {
                let mut c = cfg.clone();
                c.range_style = style;
                c.date_range_in_name = true;
                let example = copy::date_label(sample, last, &c);
                ui.radio_value(&mut cfg.range_style, style, format!("{label}   {example}"));
                ui.add_space(12.0);
            }
        });
    });
    ui.label(RichText::new("Off: a project over several days is named after its first day.").small().color(MUTED));
}

/// Year folders, the project folder pattern, its subfolders and the photo/video folder names.
fn folders_editor(ui: &mut egui::Ui, cfg: &mut Config, salt: &str) {
    egui::Grid::new((salt, "folders")).num_columns(2).spacing([20.0, 12.0]).min_col_width(130.0).show(ui, |ui| {
        ui.label("Year folders");
        ui.vertical(|ui| {
            ui.checkbox(&mut cfg.year_folders, "Put projects in a folder per year");
            ui.add_enabled_ui(cfg.year_folders, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Year of").color(MUTED));
                    ui.radio_value(&mut cfg.year_from, YearFrom::Shoot, "the shoot");
                    ui.radio_value(&mut cfg.year_from, YearFrom::Today, "the import");
                });
            });
            ui.label(
                RichText::new(
                    "A year folder that is already there is used, also one named like \"2026 Photos\". A missing one is created.",
                )
                .small()
                .color(MUTED),
            );
        });
        ui.end_row();

        ui.label("Project folder");
        ui.vertical(|ui| {
            ui.add(TextEdit::singleline(&mut cfg.folder_pattern).desired_width(260.0).hint_text(config::DEFAULT_FOLDER_PATTERN));
            ui.label(RichText::new("Use {date} {project} {brand} {year}. A \\ makes a folder inside a folder.").small().color(MUTED));
        });
        ui.end_row();

        ui.label("Subfolders");
        ui.vertical(|ui| subfolders_editor(ui, cfg, salt));
        ui.end_row();

        if cfg.subfolders.iter().any(|s| s.contains("{type}")) {
            ui.label("Photo / video folders");
            ui.horizontal(|ui| {
                ui.label(RichText::new("Photos").color(MUTED));
                ui.add(TextEdit::singleline(&mut cfg.photos_folder).desired_width(110.0));
                ui.add_space(6.0);
                ui.label(RichText::new("Videos").color(MUTED));
                ui.add(TextEdit::singleline(&mut cfg.videos_folder).desired_width(110.0));
            });
            ui.end_row();
        }
    });
}

/// The folders made inside each project, outermost first: add, remove, reorder; each one is
/// picked from a list or typed (Custom).
fn subfolders_editor(ui: &mut egui::Ui, cfg: &mut Config, salt: &str) {
    let n = cfg.subfolders.len();
    let (mut remove, mut swap) = (None, None);
    if n == 0 {
        ui.label(RichText::new("None: files go straight into the project folder.").color(MUTED));
    }
    for (i, level) in cfg.subfolders.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.label(RichText::new((i + 1).to_string()).font(theme::figures(13.0)).color(MUTED))
                .on_hover_text("Folders are made in this order, each inside the one above");
            let preset = config::SUBFOLDER_PRESETS.iter().find(|p| p.1 == level.as_str()).copied();
            let shown = preset.map_or("Custom", |p| p.0);
            ComboBox::from_id_salt((salt, "subfolder", i)).width(170.0).selected_text(shown).show_ui(ui, |ui| {
                for (label, pattern) in config::SUBFOLDER_PRESETS {
                    let hint = match pattern {
                        "{type}" => "PHOTOS, VIDEOS",
                        "{day}" => "one folder per shoot day",
                        "{format}" => "ARW, JPG, MP4…",
                        "{year}" => "2026",
                        "{month}" => "12",
                        _ => "",
                    };
                    let on = preset.is_some_and(|p| p.1 == pattern);
                    let r = ui.selectable_label(on, label);
                    let r = if hint.is_empty() { r } else { r.on_hover_text(hint) };
                    if r.clicked() {
                        *level = pattern.to_string();
                    }
                }
                ui.separator();
                if ui.selectable_label(preset.is_none(), "Custom…").on_hover_text("Type a name, with or without {tokens}").clicked()
                    && preset.is_some()
                {
                    level.clear();
                }
            });
            if preset.is_none() {
                ui.add(TextEdit::singleline(level).hint_text("Name or {tokens}").desired_width(190.0));
            }
            if i > 0 && icon_button(ui, Icon::Up).on_hover_text("Move up").clicked() {
                swap = Some(i - 1);
            }
            if i + 1 < n && icon_button(ui, Icon::Down).on_hover_text("Move down").clicked() {
                swap = Some(i);
            }
            if icon_button(ui, Icon::Remove).on_hover_text("Remove this subfolder").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = swap {
        cfg.subfolders.swap(i, i + 1);
    }
    if let Some(i) = remove {
        cfg.subfolders.remove(i);
    }
    if ui.button("+ Add subfolder").clicked() {
        let next = config::SUBFOLDER_PRESETS.iter().map(|p| p.1).find(|p| !cfg.subfolders.iter().any(|s| s == p)).unwrap_or("{day}");
        cfg.subfolders.push(next.to_string());
    }
    ui.label(
        RichText::new("A custom name can mix text and {type} {day} {format} {year} {month} {brand} {project}, e.g. \"Day {day}\".")
            .small()
            .color(MUTED),
    );
}

/// File name pattern, the {type} letters and the number of digits.
fn names_editor(ui: &mut egui::Ui, cfg: &mut Config, salt: &str) {
    egui::Grid::new((salt, "names")).num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
        ui.label("File name");
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut cfg.file_pattern).desired_width(220.0).hint_text(config::DEFAULT_FILE_PATTERN));
            ui.label(RichText::new("{brand} {type} {number} {project} {date}").weak());
        });
        ui.end_row();

        ui.label("{type}");
        ui.horizontal(|ui| {
            ui.label("Photos");
            ui.add(TextEdit::singleline(&mut cfg.photo_letter).desired_width(60.0));
            ui.label("Videos");
            ui.add(TextEdit::singleline(&mut cfg.video_letter).desired_width(60.0));
        });
        ui.end_row();

        ui.label("{number}");
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut cfg.number_digits).range(1..=8));
            ui.label(RichText::new("digits; continues after the highest number already in the folder").weak());
        });
        ui.end_row();
    });
}

/// A capture time for the Date column.
fn list_date(t: chrono::NaiveDateTime, cfg: &Config) -> String {
    match cfg.list_dates {
        ListDates::Windows => windows_datetime(t),
        ListDates::Custom => copy::format_app_date(t, &cfg.app_date_format),
    }
}

/// A titled block on the Settings page.
fn section(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(28.0);
    theme::section_title(ui, title);
    ui.add_space(8.0);
    add(ui);
}

/// File extensions of a shot, e.g. "ARW" or "ARW + JPG".
fn format_label(it: &Item) -> String {
    it.files
        .iter()
        .map(|(p, _)| p.extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(" + ")
}

/// A date box in the chosen format. Some(Some(date)) when the user finished typing a valid
/// date, Some(None) when they left something that is not a date.
fn date_box(ui: &mut egui::Ui, text: &mut String, editable: bool, cfg: &Config, tip: &str) -> Option<Option<NaiveDate>> {
    let parsed = copy::parse_date(text, cfg);
    let r = ui
        .add_enabled(
            editable,
            TextEdit::singleline(text)
                .desired_width(92.0)
                .hint_text(cfg.date_format.as_str())
                .text_color_opt(parsed.is_none().then_some(BAD)),
        )
        .on_hover_text(tip);
    r.lost_focus().then_some(parsed)
}

/// Date and time in the user's Windows format (same as Explorer's Date column).
fn windows_datetime(t: chrono::NaiveDateTime) -> String {
    use chrono::{Datelike, Timelike};
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::Globalization::{DATE_SHORTDATE, GetDateFormatEx, GetTimeFormatEx};
    let st = SYSTEMTIME {
        wYear: t.year() as u16,
        wMonth: t.month() as u16,
        wDayOfWeek: 0,
        wDay: t.day() as u16,
        wHour: t.hour() as u16,
        wMinute: t.minute() as u16,
        wSecond: t.second() as u16,
        wMilliseconds: 0,
    };
    let (mut d, mut h) = ([0u16; 80], [0u16; 80]);
    // SAFETY: `st` is a filled-in SYSTEMTIME; `d` holds the 80 characters passed as its size; null means the user's locale and default format.
    let nd = unsafe { GetDateFormatEx(std::ptr::null(), DATE_SHORTDATE, &st, std::ptr::null(), d.as_mut_ptr(), 80, std::ptr::null()) };
    // SAFETY: as above, with `h` and its 80 characters.
    let nt = unsafe { GetTimeFormatEx(std::ptr::null(), 0, &st, std::ptr::null(), h.as_mut_ptr(), 80) };
    if nd <= 1 || nt <= 1 {
        return t.format("%m.%d.%Y %H:%M:%S").to_string();
    }
    format!("{} {}", String::from_utf16_lossy(&d[..nd as usize - 1]), String::from_utf16_lossy(&h[..nt as usize - 1]))
}

fn fmt_clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{self, FontId};

    #[test]
    fn label_symbols_are_in_the_built_in_fonts() {
        let ctx = egui::Context::default();
        let _ = ctx.run_ui(Default::default(), |_| {});
        let missing: Vec<&str> =
            ["·", "…", "x"].into_iter().filter(|s| !ctx.fonts_mut(|f| f.has_glyphs(&FontId::proportional(15.0), s))).collect();
        assert!(missing.is_empty(), "missing glyphs: {missing:?}");
    }

    #[test]
    fn sizes_and_times_as_text() {
        let sizes = [(0, "0 KB"), (499, "0 KB"), (1_500, "2 KB"), (999_499, "999 KB"), (1_000_000, "1 MB"), (25_400_000, "25 MB")];
        for (bytes, text) in sizes {
            assert_eq!(fmt_size(bytes), text);
        }
        assert_eq!(fmt_size(999_999_999), "1000 MB");
        assert_eq!(fmt_size(1_000_000_000), "1.0 GB");
        assert_eq!(fmt_size(94_260_000_000), "94.3 GB");

        let durations = [(0.0, "0 s"), (0.4, "0 s"), (59.4, "59 s"), (59.6, "1 min"), (61.0, "2 min"), (3599.0, "60 min")];
        for (secs, text) in durations {
            assert_eq!(fmt_duration(secs), text);
        }
        assert_eq!(fmt_duration(3600.0), "1 h 0 min");
        assert_eq!(fmt_duration(7384.0), "2 h 3 min");
        assert_eq!(fmt_duration(-5.0), "0 s");

        let clocks =
            [(0.0, "0:00"), (-3.0, "0:00"), (9.9, "0:09"), (75.0, "1:15"), (3599.0, "59:59"), (3600.0, "1:00:00"), (3725.0, "1:02:05")];
        for (secs, text) in clocks {
            assert_eq!(fmt_clock(secs), text);
        }
    }

    #[test]
    fn paths_and_formats_as_text() {
        let root = r"D:\Photos";
        assert_eq!(short_path(Path::new(r"D:\Photos\2026\12.05.2026 A\PHOTOS"), root), r"2026\12.05.2026 A\PHOTOS");
        assert_eq!(short_path(Path::new(r"D:\Photos"), root), r"D:\Photos", "the main folder itself is shown in full");
        assert_eq!(short_path(Path::new(r"E:\Other\A"), root), r"E:\Other\A");
        assert_eq!(short_path(Path::new(r"E:\Other\A"), ""), r"E:\Other\A");

        let item = |names: &[&str]| Item {
            files: names.iter().map(|n| (PathBuf::from(n), 1)).collect(),
            kind: Kind::Photo,
            time: Default::default(),
            size: 0,
            label: String::new(),
            key: String::new(),
            include: true,
            already: false,
        };
        assert_eq!(format_label(&item(&[r"F:\DCIM\DSC0001.arw", r"F:\DCIM\DSC0001.JPG"])), "ARW + JPG");
        assert_eq!(format_label(&item(&[r"F:\CLIP\C0001.MP4"])), "MP4");
        assert_eq!(format_label(&item(&[r"F:\DCIM\noext"])), "");
    }

    #[test]
    fn import_settings_in_one_line() {
        let mut cfg = Config::default();
        assert_eq!(
            settings_summary(&cfg),
            "Your import settings: a folder per year, project folder \"{date} {project}\", subfolders photos / videos, \
             file names \"{brand}-{type}-{number}\", dates MM.DD.YYYY."
        );
        cfg.year_folders = false;
        cfg.subfolders = vec!["{day}".into(), " ".into(), "Cam {format}".into()];
        cfg.date_format = "YYYY-MM-DD".into();
        assert_eq!(
            settings_summary(&cfg),
            "Your import settings: project folder \"{date} {project}\", subfolders day > \"Cam {format}\", \
             file names \"{brand}-{type}-{number}\", dates YYYY-MM-DD."
        );
        cfg.subfolders.clear();
        assert!(settings_summary(&cfg).contains("subfolders none,"));
    }
}
