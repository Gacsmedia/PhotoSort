//! Settings and the import log, kept in %APPDATA%\PhotoSort.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, PartialEq)]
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
        fs::read_to_string(app_dir().join("config.json")).ok().and_then(|text| Config::parse(&text)).unwrap_or_default()
    }

    /// Reads settings from the text of config.json (settings of older versions too).
    /// None when it is not valid.
    fn parse(text: &str) -> Option<Self> {
        let mut cfg = serde_json::from_str::<Config>(text).ok()?;
        // Older settings had the year folder inside the folder pattern ({year}\...).
        let json = serde_json::from_str::<serde_json::Value>(text).unwrap_or_default();
        // Older settings picked subfolders from a fixed list.
        if json.get("subfolders").is_none()
            && let Some(old) = json.get("layout").and_then(|v| v.as_str())
        {
            cfg.subfolders = match old {
                "AllInOne" => vec![],
                "ByDay" => vec!["{day}".into()],
                "DayThenType" => vec!["{day}".into(), "{type}".into()],
                "TypeThenDay" => vec!["{type}".into(), "{day}".into()],
                _ => default_subfolders(),
            };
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
        Some(cfg)
    }

    pub fn save(&self) {
        self.save_in(&app_dir());
    }

    /// Writes config.json in `dir`. The text goes to a temporary file that then replaces the old
    /// one, so neither a crash in the middle nor the tray icon reading at that moment can meet
    /// half a settings file (which would read as "no settings").
    fn save_in(&self, dir: &Path) {
        let _ = fs::create_dir_all(dir);
        let Ok(s) = serde_json::to_string_pretty(self) else { return };
        let file = dir.join("config.json");
        let tmp = dir.join(format!("config.json.{}.tmp", std::process::id()));
        if fs::write(&tmp, &s).and_then(|()| fs::rename(&tmp, &file)).is_err() {
            let _ = fs::remove_file(&tmp);
            let _ = fs::write(&file, s);
        }
    }
}

pub fn import_log_path() -> PathBuf {
    app_dir().join("imported.tsv")
}

/// Every shot PhotoSort copied before: key -> where the copy went.
pub fn load_imported() -> HashMap<String, PathBuf> {
    read_imported(&import_log_path())
}

fn read_imported(log: &Path) -> HashMap<String, PathBuf> {
    fs::read_to_string(log)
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

/// Takes copies that were deleted again out of the log.
pub fn forget_imported(log: &Path, dests: &[PathBuf]) {
    let Ok(text) = fs::read_to_string(log) else { return };
    let gone: std::collections::HashSet<String> = dests.iter().map(|d| d.display().to_string()).collect();
    let kept: String =
        text.lines().filter(|l| l.split_once('\t').is_none_or(|(_, d)| !gone.contains(d))).map(|l| format!("{l}\n")).collect();
    let tmp = log.with_extension(format!("tsv.{}.tmp", std::process::id()));
    if fs::write(&tmp, kept).is_ok() && fs::rename(&tmp, log).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Tests must never call Config::save or Config::add_brand: they write the real settings file.

    #[test]
    fn deleted_copies_leave_the_import_log() {
        let dir = std::env::temp_dir().join(format!("photosort-forget-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let log = dir.join("imported.tsv");
        let (a, b, c) = (PathBuf::from(r"D:\Lib\a.ARW"), PathBuf::from(r"D:\Lib\b.ARW"), PathBuf::from(r"D:\Lib\c.ARW"));
        append_imported(&log, "key-a", &a);
        append_imported(&log, "key-b", &b);
        append_imported(&log, "key-c", &c);
        forget_imported(&log, &[b]);
        assert_eq!(fs::read_to_string(&log).unwrap(), "key-a\tD:\\Lib\\a.ARW\nkey-c\tD:\\Lib\\c.ARW\n");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1); // no temporary file left
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_settings_file_is_unchanged() {
        let expected = r#"{
  "library_root": "",
  "gap_hours": 3.0,
  "brands": [],
  "sort_column": "Date",
  "sort_desc": false,
  "hidden_columns": [],
  "date_format": "MM.DD.YYYY",
  "year_folders": true,
  "year_from": "Shoot",
  "folder_pattern": "{date} {project}",
  "subfolders": [
    "{type}"
  ],
  "photos_folder": "PHOTOS",
  "videos_folder": "VIDEOS",
  "date_range_in_name": true,
  "range_style": "Short",
  "file_pattern": "{brand}-{type}-{number}",
  "photo_letter": "P",
  "video_letter": "V",
  "number_digits": 4,
  "list_dates": "Windows",
  "app_date_format": "MM.DD.YYYY HH:mm:ss",
  "untick_imported": true,
  "search_library": true,
  "autoplay": true,
  "start_muted": false,
  "auto_open": true,
  "detect": "Camera",
  "volume": 100
}"#;
        assert_eq!(serde_json::to_string_pretty(&Config::default()).unwrap(), expected);
        // and it reads back to the same settings
        let back = Config::parse(expected).unwrap();
        assert_eq!(serde_json::to_string_pretty(&back).unwrap(), expected);
    }

    #[test]
    fn a_saved_file_reads_back() {
        let text = r#"{"library_root":"D:\\Photos","gap_hours":4.5,"brands":["Acme","Zed"],"sort_column":"Size","sort_desc":true,
            "hidden_columns":["Status","Type"],"date_format":"YYYY-MM-DD","year_folders":false,"year_from":"Today",
            "folder_pattern":"{brand}\\{date} {project}","subfolders":["{day}","Day {format}"],"photos_folder":"Stills",
            "videos_folder":"Clips","date_range_in_name":false,"range_style":"Full","file_pattern":"{project}_{number}",
            "photo_letter":"IMG","video_letter":"MOV","number_digits":6,"list_dates":"Custom","app_date_format":"HH:mm",
            "untick_imported":false,"search_library":false,"autoplay":false,"start_muted":true,"auto_open":false,
            "detect":"AnyRemovable","volume":35}"#;
        let c = Config::parse(text).unwrap();
        assert_eq!(c.library_root, r"D:\Photos");
        assert_eq!(c.gap_hours, 4.5);
        assert_eq!(c.brands, ["Acme", "Zed"]);
        assert_eq!((c.sort_column, c.sort_desc), (SortColumn::Size, true));
        assert_eq!(c.hidden_columns, [SortColumn::Status, SortColumn::Type]);
        assert_eq!(c.date_format, "YYYY-MM-DD");
        assert_eq!((c.year_folders, c.year_from), (false, YearFrom::Today));
        assert_eq!(c.folder_pattern, r"{brand}\{date} {project}");
        assert_eq!(c.subfolders, ["{day}", "Day {format}"]);
        assert_eq!((c.photos_folder.as_str(), c.videos_folder.as_str()), ("Stills", "Clips"));
        assert_eq!((c.date_range_in_name, c.range_style), (false, RangeStyle::Full));
        assert_eq!(c.file_pattern, "{project}_{number}");
        assert_eq!((c.photo_letter.as_str(), c.video_letter.as_str(), c.number_digits), ("IMG", "MOV", 6));
        assert_eq!((c.list_dates, c.app_date_format.as_str()), (ListDates::Custom, "HH:mm"));
        assert_eq!((c.untick_imported, c.search_library, c.autoplay, c.start_muted, c.auto_open), (false, false, false, true, false));
        assert_eq!((c.detect, c.volume), (CardDetect::AnyRemovable, 35));
    }

    #[test]
    fn settings_of_older_versions_still_load() {
        // the fixed list of layouts became free subfolders
        let layouts = [
            ("AllInOne", vec![]),
            ("ByDay", vec!["{day}"]),
            ("DayThenType", vec!["{day}", "{type}"]),
            ("TypeThenDay", vec!["{type}", "{day}"]),
            ("SomethingElse", vec!["{type}"]),
        ];
        for (old, want) in layouts {
            let c = Config::parse(&format!(r#"{{"layout":"{old}","year_folders":true}}"#)).unwrap();
            assert_eq!(c.subfolders, want, "{old}");
        }
        // "subfolders" wins over an old "layout"
        let c = Config::parse(r#"{"layout":"ByDay","subfolders":["{format}"],"year_folders":true}"#).unwrap();
        assert_eq!(c.subfolders, ["{format}"]);

        // the year folder used to be part of the folder pattern
        for sep in [r"\\", "/"] {
            let c = Config::parse(&format!(r#"{{"folder_pattern":"{{year}}{sep}{{date}} {{project}}"}}"#)).unwrap();
            assert_eq!((c.folder_pattern.as_str(), c.year_folders), ("{date} {project}", true));
        }
        // no year in the old pattern: no year folders
        let c = Config::parse(r#"{"folder_pattern":"{date} {project}"}"#).unwrap();
        assert_eq!((c.folder_pattern.as_str(), c.year_folders), ("{date} {project}", false));
        let c = Config::parse("{}").unwrap();
        assert!(!c.year_folders);
        // a file that has the option keeps its pattern as it is
        let c = Config::parse(r#"{"folder_pattern":"{year}\\{date}","year_folders":false}"#).unwrap();
        assert_eq!((c.folder_pattern.as_str(), c.year_folders), (r"{year}\{date}", false));

        // missing keys get their defaults
        let c = Config::parse(r#"{"library_root":"D:\\Photos","year_folders":true}"#).unwrap();
        assert_eq!(c.library_root, r"D:\Photos");
        assert_eq!((c.gap_hours, c.number_digits, c.volume), (3.0, 4, 100));
        assert_eq!((c.date_format.as_str(), c.file_pattern.as_str()), (DEFAULT_DATE_FORMAT, DEFAULT_FILE_PATTERN));
        assert!(c.auto_open && c.autoplay && c.untick_imported && c.search_library && !c.start_muted);
    }

    #[test]
    fn a_broken_settings_file_is_not_read() {
        for text in ["", "not json", "[1,2]", r#"{"gap_hours":"three"}"#, "\u{feff}{}"] {
            assert!(Config::parse(text).is_none(), "{text:?}");
        }
        // unknown keys are ignored
        assert!(Config::parse(r#"{"no_such_option":1}"#).is_some());
    }

    #[test]
    fn reset_keeps_folder_brands_columns_and_volume() {
        let mut c = Config::parse(
            r#"{"library_root":"D:\\Photos","brands":["Acme"],"hidden_columns":["Size"],"sort_column":"Name","sort_desc":true,
                "volume":40,"date_format":"YYYY-MM-DD","year_folders":false,"auto_open":false,"file_pattern":"x{number}"}"#,
        )
        .unwrap();
        c.reset_options();
        assert_eq!((c.library_root.as_str(), c.brands.len(), c.hidden_columns.len()), (r"D:\Photos", 1, 1));
        assert_eq!((c.sort_column, c.sort_desc, c.volume), (SortColumn::Name, true, 40));
        assert_eq!((c.date_format.as_str(), c.file_pattern.as_str()), (DEFAULT_DATE_FORMAT, DEFAULT_FILE_PATTERN));
        assert!(c.year_folders && c.auto_open);
    }

    #[test]
    fn saving_replaces_the_file_and_leaves_nothing_else() {
        let dir = std::env::temp_dir().join(format!("photosort-save-test-{}", std::process::id())).join("PhotoSort");
        let _ = fs::remove_dir_all(&dir);
        let mut c = Config::default();
        c.save_in(&dir); // makes the folder
        c.library_root = r"D:\Photos".into();
        c.brands = vec!["Acme".into()];
        c.save_in(&dir); // replaces the file
        let text = fs::read_to_string(dir.join("config.json")).unwrap();
        let names: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        let _ = fs::remove_dir_all(dir.parent().unwrap());
        assert_eq!(text, serde_json::to_string_pretty(&c).unwrap());
        assert_eq!(names, ["config.json"]);
    }

    #[test]
    fn tokens_in_use() {
        let mut c = Config::default();
        assert!(c.uses("{brand}") && c.uses("{project}") && c.uses("{type}") && !c.uses("{day}"));
        c.file_pattern = "IMG_{number}".into();
        assert!(!c.uses("{brand}"));
        c.subfolders = vec!["{brand} {day}".into()];
        assert!(c.uses("{brand}") && c.uses("{day}"));
        // empty patterns mean the default patterns
        c.subfolders.clear();
        c.file_pattern = "  ".into();
        c.folder_pattern = String::new();
        assert!(c.uses("{brand}") && c.uses("{project}") && c.uses("{date}"));
    }

    #[test]
    fn import_log_lines() {
        let dir = std::env::temp_dir().join(format!("photosort-log-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let log = dir.join("sub").join("imported.tsv");
        assert!(read_imported(&log).is_empty(), "no file yet");
        append_imported(&log, "dsc0001.arw|7|20261205213617", Path::new(r"D:\Photos\2026\A\Acme-P-0001.ARW"));
        append_imported(&log, "c0001.mp4|5|20261205220000", Path::new(r"D:\Photos\2026\A\Acme-V-0001.MP4"));
        assert_eq!(
            fs::read_to_string(&log).unwrap(),
            "dsc0001.arw|7|20261205213617\tD:\\Photos\\2026\\A\\Acme-P-0001.ARW\nc0001.mp4|5|20261205220000\tD:\\Photos\\2026\\A\\Acme-V-0001.MP4\n"
        );
        // a shot imported again: the last line counts; lines without a key or a tab are skipped
        append_imported(&log, "dsc0001.arw|7|20261205213617", Path::new(r"E:\Again\X-P-0009.ARW"));
        fs::write(&log, fs::read_to_string(&log).unwrap() + "no tab here\n\tno key\n\n").unwrap();
        let map = read_imported(&log);
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(map.len(), 2);
        assert_eq!(map["dsc0001.arw|7|20261205213617"], Path::new(r"E:\Again\X-P-0009.ARW"));
        assert_eq!(map["c0001.mp4|5|20261205220000"], Path::new(r"D:\Photos\2026\A\Acme-V-0001.MP4"));
    }
}
