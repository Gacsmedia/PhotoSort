//! Settings and the import log, kept in %APPDATA%\PhotoSort.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone)]
pub struct Config {
    /// Main folder; by default projects go to <main>\YEAR\MM.DD.YYYY Project\PHOTOS|VIDEOS.
    #[serde(default)]
    pub library_root: String,
    /// A shoot continuing past midnight stays with its day unless there is a gap this long.
    #[serde(default = "default_gap")]
    pub gap_hours: f64,
    /// Saved brands to pick from for each project.
    #[serde(default)]
    pub brands: Vec<String>,
    /// File list order inside each project (click a column header). Numbering always
    /// follows capture time.
    #[serde(default)]
    pub sort_column: SortColumn,
    #[serde(default)]
    pub sort_desc: bool,
    /// Columns switched off (right-click the column header).
    #[serde(default)]
    pub hidden_columns: Vec<SortColumn>,
    /// Date in folder names: YYYY, YY, MM, MMM (Dec) and DD, e.g. MM.DD.YYYY.
    #[serde(default = "default_date_format")]
    pub date_format: String,
    /// Projects go into a year folder of the main folder; an existing one is reused.
    #[serde(default = "yes")]
    pub year_folders: bool,
    /// Which year that folder is for.
    #[serde(default)]
    pub year_from: YearFrom,
    /// Path of a project inside the main folder; \ makes a subfolder.
    /// Tokens: {year} {date} {project} {brand}.
    #[serde(default = "default_folder_pattern")]
    pub folder_pattern: String,
    /// Subfolders inside the project folder, outermost first. Each is a name with tokens:
    /// {type} {day} {format} {year} {month} {brand} {project}.
    #[serde(default = "default_subfolders")]
    pub subfolders: Vec<String>,
    #[serde(default = "default_photos")]
    pub photos_folder: String,
    #[serde(default = "default_videos")]
    pub videos_folder: String,
    /// A project over several days gets "first - last" day as {date}; off = first day only.
    #[serde(default = "yes")]
    pub date_range_in_name: bool,
    /// How first and last day are written: short (01.06-07.2026) or in full.
    #[serde(default)]
    pub range_style: RangeStyle,
    /// File names: {brand} {type} {number} {project} {date}; the extension is kept.
    #[serde(default = "default_file_pattern")]
    pub file_pattern: String,
    /// What {type} becomes for photos and videos.
    #[serde(default = "default_photo_letter")]
    pub photo_letter: String,
    #[serde(default = "default_video_letter")]
    pub video_letter: String,
    /// Digits in {number} (4 = 0001).
    #[serde(default = "default_digits")]
    pub number_digits: u8,
    /// How dates show in the app (Date column, preview): like Explorer or a custom pattern.
    #[serde(default)]
    pub list_dates: ListDates,
    /// Pattern for dates in the app: YYYY YY MMMM MMM MM DD dddd ddd HH hh mm ss A.
    #[serde(default = "default_app_date")]
    pub app_date_format: String,
    /// Files imported before start unticked.
    #[serde(default = "yes")]
    pub untick_imported: bool,
    /// Also look through the main folder for copies made by hand or other programs.
    #[serde(default = "yes")]
    pub search_library: bool,
    /// A selected video starts playing by itself.
    #[serde(default = "yes")]
    pub autoplay: bool,
    /// Videos start with the sound off.
    #[serde(default)]
    pub start_muted: bool,
    /// The tray app opens the import window when a card is inserted.
    #[serde(default = "yes")]
    pub auto_open: bool,
    /// Which inserted drives open the import window.
    #[serde(default)]
    pub detect: CardDetect,
    /// Video volume, 0-100, as last set in the player.
    #[serde(default = "full_volume")]
    pub volume: u8,
}

/// How the app shows capture times.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum ListDates {
    /// Like File Explorer on this PC.
    #[default]
    Windows,
    /// `app_date_format`.
    Custom,
}

pub const DEFAULT_FILE_PATTERN: &str = "{brand}-{type}-{number}";

fn default_app_date() -> String {
    "MM.DD.YYYY HH:mm:ss".into()
}

fn default_file_pattern() -> String {
    DEFAULT_FILE_PATTERN.into()
}
fn default_photo_letter() -> String {
    "P".into()
}
fn default_video_letter() -> String {
    "V".into()
}
fn default_digits() -> u8 {
    4
}

/// Which inserted drives the tray app opens an import window for.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum CardDetect {
    /// Drives with a camera's DCIM or PRIVATE\M4ROOT folder.
    #[default]
    Camera,
    /// Any SD card or USB drive.
    AnyRemovable,
}

/// How a shoot over several days is written in folder names.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum RangeStyle {
    /// What both days share is written once: 01.06-07.2026, 01.30-02.02.2026.
    #[default]
    Short,
    /// Both days in full: 01.06.2026 - 01.07.2026.
    Full,
}

/// The year a project's year folder is for.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum YearFrom {
    /// The year of the shoot's first day.
    #[default]
    Shoot,
    /// The year it is imported.
    Today,
}

/// Ready-made subfolders: (name in the list, pattern).
pub const SUBFOLDER_PRESETS: [(&str, &str); 7] = [
    ("Photos / videos", "{type}"),
    ("Day", "{day}"),
    ("File format", "{format}"),
    ("Year", "{year}"),
    ("Month", "{month}"),
    ("Brand", "{brand}"),
    ("Project", "{project}"),
];

fn default_subfolders() -> Vec<String> {
    vec!["{type}".into()]
}

pub const DEFAULT_DATE_FORMAT: &str = "MM.DD.YYYY";
pub const DEFAULT_FOLDER_PATTERN: &str = "{date} {project}";

fn default_date_format() -> String {
    DEFAULT_DATE_FORMAT.into()
}
fn default_folder_pattern() -> String {
    DEFAULT_FOLDER_PATTERN.into()
}
fn default_photos() -> String {
    "PHOTOS".into()
}
fn default_videos() -> String {
    "VIDEOS".into()
}
fn full_volume() -> u8 {
    100
}

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum SortColumn {
    Name,
    #[default]
    Date,
    Type,
    Format,
    Status,
    Size,
}

impl SortColumn {
    /// Columns that can be hidden (Name always shows), in screen order.
    pub const OPTIONAL: [SortColumn; 5] = [Self::Date, Self::Type, Self::Format, Self::Status, Self::Size];

    pub fn title(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Date => "Date",
            Self::Type => "Type",
            Self::Format => "Format",
            Self::Status => "Status",
            Self::Size => "Size",
        }
    }
}

fn default_gap() -> f64 {
    3.0
}

impl Default for Config {
    fn default() -> Self {
        Config {
            library_root: String::new(),
            gap_hours: default_gap(),
            brands: Vec::new(),
            sort_column: SortColumn::Date,
            sort_desc: false,
            hidden_columns: Vec::new(),
            date_format: default_date_format(),
            year_folders: true,
            year_from: YearFrom::Shoot,
            folder_pattern: default_folder_pattern(),
            subfolders: default_subfolders(),
            photos_folder: default_photos(),
            videos_folder: default_videos(),
            date_range_in_name: true,
            range_style: RangeStyle::Short,
            file_pattern: default_file_pattern(),
            photo_letter: default_photo_letter(),
            video_letter: default_video_letter(),
            number_digits: default_digits(),
            list_dates: ListDates::Windows,
            app_date_format: default_app_date(),
            untick_imported: true,
            search_library: true,
            autoplay: true,
            start_muted: false,
            auto_open: true,
            detect: CardDetect::Camera,
            volume: 100,
        }
    }
}

impl Config {
    /// Whether a folder or file name uses `token` (e.g. "{brand}"), so it must be filled in.
    pub fn uses(&self, token: &str) -> bool {
        let folder = if self.folder_pattern.trim().is_empty() { DEFAULT_FOLDER_PATTERN } else { &self.folder_pattern };
        let file = if self.file_pattern.trim().is_empty() { DEFAULT_FILE_PATTERN } else { &self.file_pattern };
        folder.contains(token) || file.contains(token) || self.subfolders.iter().any(|s| s.contains(token))
    }

    /// Puts every naming and behaviour option back to its default; the main folder,
    /// brands and list columns stay.
    pub fn reset_options(&mut self) {
        let keep = (
            std::mem::take(&mut self.library_root),
            std::mem::take(&mut self.brands),
            std::mem::take(&mut self.hidden_columns),
            self.sort_column,
            self.sort_desc,
            self.volume,
        );
        *self = Config::default();
        (self.library_root, self.brands, self.hidden_columns, self.sort_column, self.sort_desc, self.volume) = keep;
    }

    /// Adds a brand (ignores blanks and case-insensitive duplicates). Returns the stored name.
    pub fn add_brand(&mut self, name: &str) -> Option<String> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        if let Some(existing) = self.brands.iter().find(|b| b.eq_ignore_ascii_case(name)) {
            return Some(existing.clone());
        }
        self.brands.push(name.to_string());
        self.brands.sort_by_key(|b| b.to_lowercase());
        self.save();
        Some(name.to_string())
    }
}

pub fn app_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("PhotoSort")
}

impl Config {
    pub fn load() -> Self {
        let Ok(text) = fs::read_to_string(app_dir().join("config.json")) else { return Config::default() };
        let Ok(mut cfg) = serde_json::from_str::<Config>(&text) else { return Config::default() };
        // Older settings had the year folder inside the folder pattern ({year}\...).
        let json = serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default();
        // Older settings picked subfolders from a fixed list.
        if json.get("subfolders").is_none() {
            if let Some(old) = json.get("layout").and_then(|v| v.as_str()) {
                cfg.subfolders = match old {
                    "AllInOne" => vec![],
                    "ByDay" => vec!["{day}".into()],
                    "DayThenType" => vec!["{day}".into(), "{type}".into()],
                    "TypeThenDay" => vec!["{type}".into(), "{day}".into()],
                    _ => default_subfolders(),
                };
            }
        }
        let had_option = json.get("year_folders").is_some();
        if !had_option {
            let p = cfg.folder_pattern.trim_start();
            match p.strip_prefix("{year}\\").or_else(|| p.strip_prefix("{year}/")) {
                Some(rest) => {
                    cfg.folder_pattern = rest.to_string();
                    cfg.year_folders = true;
                }
                None => cfg.year_folders = false,
            }
        }
        cfg
    }

    pub fn save(&self) {
        let _ = fs::create_dir_all(app_dir());
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = fs::write(app_dir().join("config.json"), s);
        }
    }
}

pub fn import_log_path() -> PathBuf {
    app_dir().join("imported.tsv")
}

/// Every shot PhotoSort copied before: key -> where the copy went.
pub fn load_imported() -> HashMap<String, PathBuf> {
    fs::read_to_string(import_log_path())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (key, dest) = l.split_once('\t')?;
            (!key.is_empty()).then(|| (key.to_string(), PathBuf::from(dest)))
        })
        .collect()
}

pub fn append_imported(log: &Path, key: &str, dest: &Path) {
    if let Some(dir) = log.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(log) {
        let _ = writeln!(f, "{key}\t{}", dest.display());
    }
}
