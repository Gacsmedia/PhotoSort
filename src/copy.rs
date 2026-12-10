//! Destination naming and verified copying. The card is only ever read.

use crate::config::{self, Config};
use crate::scan::Kind;
use chrono::{Datelike, NaiveDate};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File, FileTimes};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use xxhash_rust::xxh3::Xxh3;

/// Files are copied in blocks of this size. Up to five blocks are in memory at once (one being
/// read, three waiting, one being written). Measured: 8 MB blocks were no faster than 2 MB ones,
/// from an SD card or between SSDs, and needed 30 MB more memory.
const CHUNK: usize = 2 * 1024 * 1024;

/// Where a project's files go.
#[derive(Clone, Debug)]
#[expect(clippy::large_enum_variant, reason = "one per project in an import, never kept in bulk")]
pub enum Target {
    /// A new project folder named by the import settings.
    New,
    /// A folder chosen by the user; files follow what is already in it.
    Existing { dir: PathBuf, format: FolderFormat },
}

/// How a folder already arranges and names its photos and videos.
/// None for a kind: nothing to go by, so the import settings are used inside the folder.
#[derive(Clone, Debug, Default)]
pub struct FolderFormat {
    pub photo: Option<KindFormat>,
    pub video: Option<KindFormat>,
}

/// One level below the chosen folder: a fixed name, or a day folder in a date pattern.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    Name(String),
    Day(String),
}

#[derive(Clone, Debug)]
pub struct KindFormat {
    pub subdir: Vec<Part>,
    /// Text before and after the number, and the number of digits; None = no numbered names.
    pub naming: Option<(String, String, usize)>,
    /// Files of this kind already there (0 = guessed from the other kind).
    pub found: usize,
}

impl FolderFormat {
    pub fn get(&self, kind: Kind) -> Option<&KindFormat> {
        match kind {
            Kind::Photo => self.photo.as_ref(),
            Kind::Video => self.video.as_ref(),
        }
    }
}

impl KindFormat {
    pub fn dir(&self, base: &Path, day: NaiveDate) -> PathBuf {
        let mut d = base.to_path_buf();
        for p in &self.subdir {
            match p {
                Part::Name(n) => d.push(n),
                Part::Day(pattern) => d.push(format_with(day, pattern)),
            }
        }
        d
    }
}

fn format_with(d: NaiveDate, pattern: &str) -> String {
    chrono_format(pattern).map(|f| d.format(&f).to_string()).unwrap_or_else(|| d.to_string())
}

/// The date pattern a folder name is written in (the user's own format first).
fn day_pattern(name: &str, cfg: &Config) -> Option<String> {
    std::iter::once(cfg.date_format.as_str())
        .chain(DATE_FORMATS.iter().copied())
        .find(|f| chrono_format(f).is_some_and(|c| NaiveDate::parse_from_str(name.trim(), &c).is_ok()))
        .map(str::to_string)
}

/// "Hotel-P-0123" -> ("Hotel-P-", "0123", ""): the last run of digits is the number.
fn split_number(stem: &str) -> Option<(String, String, String)> {
    let b = stem.as_bytes();
    let end = b.iter().rposition(|c| c.is_ascii_digit())? + 1;
    let start = b[..end].iter().rposition(|c| !c.is_ascii_digit()).map_or(0, |i| i + 1);
    Some((stem[..start].to_string(), stem[start..end].to_string(), stem[end..].to_string()))
}

const PHOTO_WORDS: &[&str] = &["photos", "photo", "fotos", "foto", "images", "pictures", "stills", "raw"];
const VIDEO_WORDS: &[&str] = &["videos", "video", "clips", "footage", "movies", "film"];

/// The other kind's folder name, written in the same case ("PHOTOS" -> "VIDEOS").
fn counterpart(name: &str, kind: Kind, cfg: &Config) -> Option<String> {
    let (words, own) = match kind {
        Kind::Photo => (PHOTO_WORDS, type_folder(Kind::Photo, cfg)),
        Kind::Video => (VIDEO_WORDS, type_folder(Kind::Video, cfg)),
    };
    let lower = name.to_lowercase();
    if !(words.contains(&lower.as_str()) || lower == own.to_lowercase()) {
        return None;
    }
    let other = type_folder(if kind == Kind::Photo { Kind::Video } else { Kind::Photo }, cfg);
    Some(if name.chars().all(|c| !c.is_lowercase()) {
        other.to_uppercase()
    } else if name.chars().all(|c| !c.is_uppercase()) {
        other.to_lowercase()
    } else {
        let mut c = other.to_lowercase().chars().collect::<Vec<_>>();
        if let Some(f) = c.first_mut() {
            *f = f.to_ascii_uppercase();
        }
        c.into_iter().collect()
    })
}

/// Swaps a stand-alone type letter ("Hotel-P-" -> "Hotel-V-").
fn swap_letter(s: &str, from: &str, to: &str) -> Option<String> {
    if from.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut swapped = false;
    let mut token = String::new();
    let flush = |token: &mut String, out: &mut String, swapped: &mut bool| {
        if !*swapped && token == from {
            out.push_str(to);
            *swapped = true;
        } else {
            out.push_str(token);
        }
        token.clear();
    };
    for c in s.chars() {
        if c.is_alphanumeric() {
            token.push(c);
        } else {
            flush(&mut token, &mut out, &mut swapped);
            out.push(c);
        }
    }
    flush(&mut token, &mut out, &mut swapped);
    swapped.then_some(out)
}

fn collect(dir: &Path, rel: &mut Vec<String>, depth: u32, out: &mut Vec<(Vec<String>, String, Kind)>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if ft.is_dir() && depth < 3 {
            rel.push(name);
            collect(&e.path(), rel, depth + 1, out);
            rel.pop();
        } else if ft.is_file() {
            let path = e.path();
            if let Some(kind) = crate::scan::kind_of(&path) {
                let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
                out.push((rel.clone(), stem, kind));
            }
        }
    }
}

/// Looks at the photos and videos already in `dir` (up to 3 levels down): which subfolder
/// they are in (day folders included) and how they are named and numbered.
pub fn detect_format(dir: &Path, cfg: &Config) -> FolderFormat {
    let mut files = Vec::new();
    collect(dir, &mut Vec::new(), 0, &mut files);
    let mut out = FolderFormat::default();
    for kind in [Kind::Photo, Kind::Video] {
        let mut by_dir: BTreeMap<Vec<Part>, Vec<&String>> = BTreeMap::new();
        let mut found = 0;
        for (rel, stem, k) in &files {
            if *k != kind {
                continue;
            }
            found += 1;
            let parts = rel
                .iter()
                .map(|c| match day_pattern(c, cfg) {
                    Some(p) => Part::Day(p),
                    None => Part::Name(c.clone()),
                })
                .collect();
            by_dir.entry(parts).or_default().push(stem);
        }
        let Some((subdir, stems)) = by_dir.into_iter().max_by_key(|(_, v)| v.len()) else { continue };
        let mut shapes: BTreeMap<(String, String, usize), usize> = BTreeMap::new();
        for s in stems {
            if let Some((pre, digits, suf)) = split_number(s) {
                *shapes.entry((pre, suf, digits.len())).or_default() += 1;
            }
        }
        let naming = shapes.into_iter().max_by_key(|(_, n)| *n).map(|(k, _)| k);
        let f = Some(KindFormat { subdir, naming, found });
        match kind {
            Kind::Photo => out.photo = f,
            Kind::Video => out.video = f,
        }
    }
    // a kind with nothing there yet follows the other one
    let guess = |have: &KindFormat, have_kind: Kind| {
        let subdir = have
            .subdir
            .iter()
            .map(|p| match p {
                Part::Name(n) => Part::Name(counterpart(n, have_kind, cfg).unwrap_or_else(|| n.clone())),
                d => d.clone(),
            })
            .collect();
        let (from, to) = match have_kind {
            Kind::Photo => (cfg.photo_letter.trim(), cfg.video_letter.trim()),
            Kind::Video => (cfg.video_letter.trim(), cfg.photo_letter.trim()),
        };
        let naming = have.naming.as_ref().map(|(pre, suf, w)| match swap_letter(pre, from, to) {
            Some(p) => (p, suf.clone(), *w),
            None => (pre.clone(), swap_letter(suf, from, to).unwrap_or_else(|| suf.clone()), *w),
        });
        KindFormat { subdir, naming, found: 0 }
    };
    match (&out.photo, &out.video) {
        (Some(p), None) => out.video = Some(guess(p, Kind::Photo)),
        (None, Some(v)) => out.photo = Some(guess(v, Kind::Video)),
        _ => {}
    }
    out
}

/// The folder a job's files go to (for "Open" after copying).
pub fn job_folder(cfg: &Config, root: &Path, job: &Job) -> PathBuf {
    match &job.target {
        Target::New => project_dir(cfg, root, job.year, job.from, job.to, &job.brand, &job.project),
        Target::Existing { dir, .. } => dir.clone(),
    }
}

pub struct Job {
    pub target: Target,
    /// Year folder for a new project (None: from the settings).
    pub year: Option<i32>,
    /// First and last day of the project (the same for a one-day shoot).
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub brand: String,
    pub project: String,
    pub items: Vec<JobItem>,
}

pub struct JobItem {
    pub kind: Kind,
    /// Shoot day (a shot after midnight can belong to the day before).
    pub day: NaiveDate,
    pub files: Vec<(PathBuf, u64)>,
    pub key: String,
}

#[derive(Debug, Clone)]
pub struct Planned {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub size: u64,
    /// Set on the main file of a shot: logged once it is copied.
    pub key: Option<String>,
}

/// Removes characters Windows does not allow in file names.
pub fn sanitize(s: &str) -> String {
    let cleaned: String = s.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    cleaned.trim().trim_end_matches(['.', ' ']).to_string()
}

/// Ready-made date formats offered in the settings.
pub const DATE_FORMATS: &[&str] = &[
    "MM.DD.YYYY",
    "DD.MM.YYYY",
    "YYYY.MM.DD",
    "YYYY-MM-DD",
    "MM-DD-YYYY",
    "DD-MM-YYYY",
    "YYYY_MM_DD",
    "YYYYMMDD",
    "YYMMDD",
    "DD MMM YYYY",
];

/// Turns a pattern like MM.DD.YYYY into a chrono format. None if it lacks a year, month
/// or day, or has a character Windows does not allow in folder names.
pub fn chrono_format(pattern: &str) -> Option<String> {
    let pieces = date_pieces(pattern)?;
    Some(pieces.into_iter().map(|(token, s)| if token { s } else { s.replace('%', "%%") }).collect())
}

/// A date pattern split into its parts: (true, chrono format) for a year, month or day, and
/// (false, text) for what is between them. None when it is not a valid folder-name date.
fn date_pieces(pattern: &str) -> Option<Vec<(bool, String)>> {
    const TOKENS: [(&str, &str, u8); 5] = [("YYYY", "%Y", 1), ("YY", "%y", 1), ("MMM", "%b", 2), ("MM", "%m", 2), ("DD", "%d", 4)];
    let mut out: Vec<(bool, String)> = Vec::new();
    let mut seen = 0u8;
    let mut rest = pattern.trim();
    while let Some(c) = rest.chars().next() {
        let upper = rest.to_ascii_uppercase();
        if let Some((tok, fmt, bit)) = TOKENS.iter().find(|(t, _, _)| upper.starts_with(t)) {
            out.push((true, fmt.to_string()));
            seen |= bit;
            rest = &rest[tok.len()..];
            continue;
        }
        if c.is_control() || "<>:\"/\\|?*".contains(c) {
            return None;
        }
        match out.last_mut() {
            Some((false, text)) => text.push(c),
            _ => out.push((false, c.to_string())),
        }
        rest = &rest[c.len_utf8()..];
    }
    (seen == 7).then_some(out)
}

/// First and last day with what they share written once: 01.06-07.2026, 01.30-02.02.2026,
/// 12.30.2026-01.02.2027 (or 06-07.01.2026 for DD.MM.YYYY).
fn short_range(from: NaiveDate, to: NaiveDate, cfg: &Config) -> String {
    let pieces = date_pieces(&cfg.date_format).or_else(|| date_pieces(config::DEFAULT_DATE_FORMAT)).unwrap_or_default();
    let render = |d: NaiveDate| -> Vec<String> {
        pieces.iter().map(|(token, s)| if *token { d.format(s).to_string() } else { s.clone() }).collect()
    };
    let (a, b) = (render(from), render(to));
    let differ: Vec<usize> = (0..pieces.len()).filter(|&i| pieces[i].0 && a[i] != b[i]).collect();
    match (differ.first(), differ.last()) {
        (Some(&first), Some(&last)) => format!("{}-{}", a[..=last].concat(), b[first..].concat()),
        _ => format_date(from, cfg),
    }
}

fn date_fmt(cfg: &Config) -> String {
    chrono_format(&cfg.date_format).unwrap_or_else(|| chrono_format(config::DEFAULT_DATE_FORMAT).unwrap())
}

pub fn format_date(d: NaiveDate, cfg: &Config) -> String {
    d.format(&date_fmt(cfg)).to_string()
}

pub fn parse_date(s: &str, cfg: &Config) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.trim(), &date_fmt(cfg)).ok()
}

/// {date} in folder names: one day, or first - last day.
pub fn date_label(from: NaiveDate, to: NaiveDate, cfg: &Config) -> String {
    let (from, to) = (from.min(to), from.max(to));
    if from == to || !cfg.date_range_in_name {
        return format_date(from, cfg);
    }
    match cfg.range_style {
        config::RangeStyle::Short => short_range(from, to, cfg),
        config::RangeStyle::Full => format!("{} - {}", format_date(from, cfg), format_date(to, cfg)),
    }
}

/// Folder name made safe; runs of spaces left by an empty token are closed up.
fn clean(s: &str) -> String {
    sanitize(&s.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The year folder for `year` in the main folder: one that already exists ("2026", or a
/// folder named like "2026 Photos"), otherwise <main>\2026, made when copying.
pub fn year_dir(root: &Path, year: i32) -> PathBuf {
    let plain = root.join(format!("{year:04}"));
    if plain.is_dir() {
        return plain;
    }
    let y = year.to_string();
    let mut found: Vec<PathBuf> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| {
            // the year must be the only number in the name ("2026 Photos", not "2026-12-05 Trip")
            let name = e.file_name().to_string_lossy().to_string();
            let numbers: Vec<&str> = name.split(|c: char| !c.is_ascii_digit()).filter(|t| !t.is_empty()).collect();
            numbers == [y.as_str()]
        })
        .map(|e| e.path())
        .collect();
    found.sort_by_key(|p| p.as_os_str().len());
    found.into_iter().next().unwrap_or(plain)
}

/// The year a new project is filed under when the import does not say otherwise.
pub fn default_year(cfg: &Config, from: NaiveDate) -> i32 {
    match cfg.year_from {
        config::YearFrom::Shoot => from.year(),
        config::YearFrom::Today => chrono::Local::now().year(),
    }
}

/// Folders to look through for earlier imports of shots from `years`.
pub fn search_dirs(cfg: &Config, root: &Path, years: &[i32]) -> Vec<PathBuf> {
    if !year_first(cfg) {
        return vec![root.to_path_buf()];
    }
    let mut dirs: Vec<PathBuf> = years.iter().map(|&y| year_dir(root, y)).collect();
    dirs.sort();
    dirs.dedup();
    dirs
}

/// The project folder: main folder, its year folder (when on), then the folder pattern.
pub fn project_dir(cfg: &Config, root: &Path, year: Option<i32>, from: NaiveDate, to: NaiveDate, brand: &str, project: &str) -> PathBuf {
    let year_n = year.unwrap_or_else(|| default_year(cfg, from));
    let base = if cfg.year_folders { year_dir(root, year_n) } else { root.to_path_buf() };
    project_dir_in(cfg, base, year_n, from, to, brand, project)
}

/// `project_dir` below a folder that is already known: `dir` is the year folder (`year_dir`),
/// or the main folder when there are no year folders. Does not touch the disk.
pub fn project_dir_in(cfg: &Config, mut dir: PathBuf, year_n: i32, from: NaiveDate, to: NaiveDate, brand: &str, project: &str) -> PathBuf {
    let pattern = if cfg.folder_pattern.trim().is_empty() { config::DEFAULT_FOLDER_PATTERN } else { cfg.folder_pattern.as_str() };
    let (year, date) = (format!("{year_n:04}"), date_label(from, to, cfg));
    let mut parts: Vec<&str> = pattern.split(['\\', '/']).collect();
    if cfg.year_folders && parts.first().is_some_and(|p| p.trim() == "{year}") {
        parts.remove(0); // already in a year folder
    }
    for part in parts {
        let name =
            part.replace("{year}", &year).replace("{date}", &date).replace("{project}", project.trim()).replace("{brand}", brand.trim());
        let name = clean(&name);
        if !name.is_empty() {
            dir.push(name);
        }
    }
    dir
}

/// Whether project folders start with a year folder (the library search then only looks there).
pub fn year_first(cfg: &Config) -> bool {
    let p = cfg.folder_pattern.trim();
    cfg.year_folders || p.starts_with("{year}\\") || p.starts_with("{year}/")
}

pub fn type_folder(kind: Kind, cfg: &Config) -> String {
    let (name, fallback) = match kind {
        Kind::Photo => (&cfg.photos_folder, "PHOTOS"),
        Kind::Video => (&cfg.videos_folder, "VIDEOS"),
    };
    let name = clean(name);
    if name.is_empty() { fallback.to_string() } else { name }
}

/// What a file is, for its subfolders.
pub struct FileInfo<'a> {
    pub kind: Kind,
    pub day: NaiveDate,
    /// The file's extension ("ARW").
    pub ext: &'a str,
    pub brand: &'a str,
    pub project: &'a str,
}

impl<'a> FileInfo<'a> {
    pub fn of(src: &'a Path, kind: Kind, day: NaiveDate, brand: &'a str, project: &'a str) -> Self {
        let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("");
        FileInfo { kind, day, ext, brand, project }
    }
}

/// One subfolder name: the pattern with its tokens filled in.
pub fn subfolder_name(cfg: &Config, pattern: &str, f: &FileInfo) -> String {
    let format = if f.ext.is_empty() { "OTHER".to_string() } else { f.ext.to_uppercase() };
    let s = pattern
        .replace("{type}", &type_folder(f.kind, cfg))
        .replace("{day}", &format_date(f.day, cfg))
        .replace("{format}", &format)
        .replace("{year}", &format!("{:04}", f.day.year()))
        .replace("{month}", &format!("{:02}", f.day.month()))
        .replace("{brand}", f.brand.trim())
        .replace("{project}", f.project.trim());
    clean(&s).trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string()
}

/// Where a file goes inside its project folder (empty subfolders are left out).
pub fn file_dir(cfg: &Config, project: &Path, f: &FileInfo) -> PathBuf {
    let mut dir = project.to_path_buf();
    for pattern in &cfg.subfolders {
        let name = subfolder_name(cfg, pattern, f);
        if !name.is_empty() {
            dir.push(name);
        }
    }
    dir
}

/// Replaces characters Windows does not allow, keeping spaces at the ends.
fn safe_chars(s: &str) -> String {
    s.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect()
}

/// The parts of a file name before and after its number, e.g. ("Acme-P-", "").
pub fn name_parts(cfg: &Config, brand: &str, project: &str, kind: Kind, day: NaiveDate) -> (String, String) {
    let pattern = cfg.file_pattern.trim();
    let pattern = if pattern.is_empty() {
        config::DEFAULT_FILE_PATTERN.to_string()
    } else if pattern.contains("{number}") {
        pattern.to_string()
    } else {
        format!("{pattern}-{{number}}")
    };
    let letter = match kind {
        Kind::Photo => cfg.photo_letter.trim(),
        Kind::Video => cfg.video_letter.trim(),
    };
    let fill = |s: &str| {
        safe_chars(
            &s.replace("{brand}", brand.trim())
                .replace("{type}", letter)
                .replace("{project}", project.trim())
                .replace("{date}", &format_date(day, cfg)),
        )
    };
    let (before, after) = pattern.split_once("{number}").unwrap_or((&pattern, ""));
    (fill(before), fill(after))
}

pub fn digits(cfg: &Config) -> usize {
    cfg.number_digits.clamp(1, 8) as usize
}

/// Ready-made patterns for dates shown in the app.
pub const APP_DATE_FORMATS: &[&str] = &[
    "MM.DD.YYYY HH:mm:ss",
    "DD.MM.YYYY HH:mm:ss",
    "YYYY-MM-DD HH:mm:ss",
    "DD/MM/YYYY HH:mm",
    "MM/DD/YYYY hh:mm:ss A",
    "MMM DD, YYYY hh:mm A",
    "ddd DD MMM YYYY HH:mm",
    "HH:mm:ss",
];

/// Turns an in-app date pattern into a chrono format (tokens are case-sensitive:
/// MM = month, mm = minutes). Other characters are kept as they are.
pub fn app_chrono_format(pattern: &str) -> String {
    const TOKENS: [(&str, &str); 14] = [
        ("YYYY", "%Y"),
        ("YY", "%y"),
        ("MMMM", "%B"),
        ("MMM", "%b"),
        ("MM", "%m"),
        ("dddd", "%A"),
        ("ddd", "%a"),
        ("DD", "%d"),
        ("HH", "%H"),
        ("hh", "%I"),
        ("mm", "%M"),
        ("ss", "%S"),
        ("A", "%p"),
        ("%", "%%"),
    ];
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(c) = rest.chars().next() {
        if let Some((tok, fmt)) = TOKENS.iter().find(|(t, _)| rest.starts_with(t)) {
            out.push_str(fmt);
            rest = &rest[tok.len()..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

pub fn format_app_date(t: chrono::NaiveDateTime, pattern: &str) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    // a bad pattern must not panic the window
    if write!(s, "{}", t.format(&app_chrono_format(pattern))).is_err() {
        s = t.format("%m.%d.%Y %H:%M:%S").to_string();
    }
    s
}

/// Highest number already used in `dir` for names starting with `prefix` (lowercase).
fn highest_number(dir: &Path, prefix: &str) -> u32 {
    let Ok(rd) = fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_lowercase();
            let rest = name.strip_prefix(prefix)?;
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<u32>().ok()
        })
        .max()
        .unwrap_or(0)
}

fn file_name(prefix: &str, suffix: &str, n: u32, width: usize, src: &Path) -> String {
    let ext = src.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
    format!("{prefix}{n:0width$}{suffix}.{ext}")
}

/// A sample file name for the settings page.
pub fn example_name(cfg: &Config, brand: &str, project: &str, kind: Kind, day: NaiveDate, ext: &str) -> String {
    let (before, after) = name_parts(cfg, brand, project, kind, day);
    format!("{before}{:0w$}{after}.{ext}", 1, w = digits(cfg))
}

/// Works out every destination path. Numbering continues after the highest number
/// already in the folder, in capture order; P and V are counted separately.
pub fn plan(root: &Path, jobs: &[Job], cfg: &Config) -> Vec<Planned> {
    let mut counters: HashMap<(PathBuf, String), u32> = HashMap::new();
    let mut out = Vec::new();
    for job in jobs {
        let project = project_dir(cfg, root, job.year, job.from, job.to, &job.brand, &job.project);
        for it in &job.items {
            let (parts_pre, parts_suf) = name_parts(cfg, &job.brand, &job.project, it.kind, it.day);
            let info = |src: &'_ Path| -> PathBuf {
                let f = FileInfo::of(src, it.kind, it.day, &job.brand, &job.project);
                match &job.target {
                    Target::New => file_dir(cfg, &project, &f),
                    Target::Existing { dir, format } => match format.get(it.kind) {
                        Some(k) => k.dir(dir, it.day),
                        None => file_dir(cfg, dir, &f),
                    },
                }
            };
            // every file of a shot gets the same number, also when formats go to their own folders
            let dirs: Vec<PathBuf> = it.files.iter().map(|(src, _)| info(src)).collect();
            let (prefix, suffix, width) = match &job.target {
                Target::Existing { format, .. } => match format.get(it.kind).and_then(|k| k.naming.clone()) {
                    Some((pre, suf, w)) => (pre, suf, w),
                    None => (parts_pre, parts_suf, digits(cfg)),
                },
                Target::New => (parts_pre, parts_suf, digits(cfg)),
            };
            let Some(main_dir) = dirs.first().cloned() else { continue };
            let lower = prefix.to_lowercase();
            let counter = counters.entry((main_dir.clone(), lower.clone())).or_insert_with(|| highest_number(&main_dir, &lower));
            loop {
                *counter += 1;
                let n = *counter;
                let free = it.files.iter().zip(&dirs).all(|((src, _), d)| !d.join(file_name(&prefix, &suffix, n, width, src)).exists());
                if free {
                    break;
                }
            }
            for (k, ((src, size), dir)) in it.files.iter().zip(&dirs).enumerate() {
                out.push(Planned {
                    src: src.clone(),
                    dst: dir.join(file_name(&prefix, &suffix, *counter, width, src)),
                    size: *size,
                    key: (k == 0).then(|| it.key.clone()),
                });
            }
        }
    }
    out
}

pub enum Msg {
    Progress {
        bytes_done: u64,
        file: String,
    },
    /// A file was copied and verified (`main`: the first file of a shot).
    Copied {
        src: PathBuf,
        dst: PathBuf,
        main: bool,
    },
    Error(String),
    Finished {
        copied: usize,
        bytes: u64,
        cancelled: bool,
    },
}

/// Copies everything on a background thread. `wake` is called whenever a message is sent.
/// While `pause` is set the copy waits (after the block it is writing); `cancel` ends the wait.
pub fn start(files: Vec<Planned>, cancel: Arc<AtomicBool>, pause: Arc<AtomicBool>, wake: impl Fn() + Send + 'static) -> Receiver<Msg> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let log = config::import_log_path();
        let (mut copied, mut bytes_done) = (0usize, 0u64);
        // None: nothing reported yet. (Subtracting from Instant::now() can panic right after boot.)
        let mut last_report: Option<Instant> = None;
        for p in &files {
            wait_while_paused(&pause, &cancel);
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let name = p.dst.file_name().unwrap_or_default().to_string_lossy().to_string();
            let before = bytes_done;
            let result = copy_verified(&p.src, &p.dst, &cancel, &mut |n| {
                bytes_done += n;
                if last_report.is_none_or(|t| t.elapsed() > Duration::from_millis(100)) {
                    last_report = Some(Instant::now());
                    let _ = tx.send(Msg::Progress { bytes_done, file: name.clone() });
                    wake();
                }
                wait_while_paused(&pause, &cancel);
            });
            match result {
                Ok(()) => {
                    copied += 1;
                    if let Some(key) = &p.key {
                        config::append_imported(&log, key, &p.dst);
                    }
                    let _ = tx.send(Msg::Copied { src: p.src.clone(), dst: p.dst.clone(), main: p.key.is_some() });
                    wake();
                }
                Err(e) => {
                    bytes_done = before + p.size; // keep the progress bar honest
                    if !cancel.load(Ordering::Relaxed) {
                        let _ = tx.send(Msg::Error(format!("{}: {e}", p.src.display())));
                    }
                }
            }
        }
        let _ = tx.send(Msg::Finished { copied, bytes: bytes_done, cancelled: cancel.load(Ordering::Relaxed) });
        wake();
    });
    rx
}

fn wait_while_paused(pause: &AtomicBool, cancel: &AtomicBool) {
    while pause.load(Ordering::Relaxed) && !cancel.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Removes files this import copied, then the folders that are empty because of it (never `root`
/// itself or anything outside it). Returns how many files were removed.
pub fn delete_copied(files: &[PathBuf], root: &Path) -> usize {
    let mut removed = 0;
    let mut dirs = BTreeSet::new();
    for f in files {
        if fs::remove_file(f).is_ok() {
            removed += 1;
        }
        let mut dir = f.parent();
        while let Some(d) = dir.filter(|d| *d != root && d.starts_with(root)) {
            dirs.insert(d.to_path_buf());
            dir = d.parent();
        }
    }
    for d in dirs.iter().rev() {
        let _ = fs::remove_dir(d); // deepest first; a folder that still holds something stays
    }
    removed
}

fn read_full(f: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// Copies to `<dst>.part` while hashing, reads the copy back to compare, then renames.
/// Reading the card and writing the drive overlap (separate reader thread).
pub fn copy_verified(src: &Path, dst: &Path, cancel: &AtomicBool, on_bytes: &mut dyn FnMut(u64)) -> Result<(), String> {
    if dst.exists() {
        return Err(format!("{} already exists, not overwriting", dst.display()));
    }
    let parent = dst.parent().ok_or("bad destination")?;
    fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    let part = PathBuf::from(format!("{}.part", dst.display()));
    let result = (|| -> Result<(), String> {
        let mut input = File::open(src).map_err(|e| format!("cannot read: {e}"))?;
        let modified = input.metadata().and_then(|m| m.modified()).ok();
        let mut out = File::create(&part).map_err(|e| format!("cannot write: {e}"))?;
        let mut hasher = Xxh3::new();
        let (tx, rx) = mpsc::sync_channel::<io::Result<Vec<u8>>>(3);
        std::thread::scope(|s| {
            s.spawn(move || {
                loop {
                    let mut buf = vec![0u8; CHUNK];
                    match read_full(&mut input, &mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            buf.truncate(n);
                            if tx.send(Ok(buf)).is_err() {
                                break;
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            break;
                        }
                    }
                }
            });
            for chunk in rx {
                if cancel.load(Ordering::Relaxed) {
                    return Err("cancelled".to_string());
                }
                let chunk = chunk.map_err(|e| format!("read error on card: {e}"))?;
                hasher.update(&chunk);
                out.write_all(&chunk).map_err(|e| format!("write error: {e}"))?;
                on_bytes(chunk.len() as u64);
            }
            Ok(())
        })?;
        if let Some(t) = modified {
            let _ = out.set_times(FileTimes::new().set_modified(t));
        }
        out.sync_all().map_err(|e| format!("write error: {e}"))?;
        drop(out);

        let mut check = File::open(&part).map_err(|e| format!("cannot verify: {e}"))?;
        let mut verify = Xxh3::new();
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = read_full(&mut check, &mut buf).map_err(|e| format!("cannot verify: {e}"))?;
            if n == 0 {
                break;
            }
            verify.update(&buf[..n]);
        }
        drop(check);
        if verify.digest128() != hasher.digest128() {
            return Err("verification failed: the copy differs from the card".to_string());
        }
        if dst.exists() {
            return Err(format!("{} appeared during copy, not overwriting", dst.display()));
        }
        fs::rename(&part, dst).map_err(|e| format!("cannot rename: {e}"))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleting_copied_files_keeps_everything_else() {
        let root = std::env::temp_dir().join(format!("photosort-delete-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let new = root.join("2026").join("12.05.2026 New").join("PHOTOS");
        let old = root.join("2026").join("12.01.2026 Old").join("PHOTOS");
        fs::create_dir_all(&new).unwrap();
        fs::create_dir_all(&old).unwrap();
        let copied = vec![new.join("A-P-0001.ARW"), new.join("A-P-0002.ARW"), old.join("A-P-0007.ARW")];
        for f in &copied {
            fs::write(f, b"x").unwrap();
        }
        fs::write(old.join("A-P-0006.ARW"), b"earlier").unwrap();

        assert_eq!(delete_copied(&copied, &root), 3);
        assert!(!root.join("2026").join("12.05.2026 New").exists()); // empty folders go
        assert!(old.join("A-P-0006.ARW").exists() && !old.join("A-P-0007.ARW").exists());
        assert!(root.exists());
        assert_eq!(delete_copied(&copied, &root), 0); // already gone: nothing else is touched
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn names_and_continued_numbering() {
        let root = std::env::temp_dir().join(format!("photosort-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let src_dir = root.join("card");
        fs::create_dir_all(&src_dir).unwrap();
        let mk = |n: &str, data: &[u8]| {
            let p = src_dir.join(n);
            fs::write(&p, data).unwrap();
            (p, data.len() as u64)
        };
        let a = mk("DSC0001.ARW", b"raw-one");
        let a_jpg = mk("DSC0001.JPG", b"jpg-one");
        let b = mk("DSC0002.ARW", b"raw-two");
        let v = mk("C0001.MP4", b"video");
        let lib = root.join("lib");
        let date = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        // a file from an earlier import already sits in the project
        let cfg = Config::default();
        let photos = project_dir(&cfg, &lib, None, date, date, "Acme", "Winter: Campaign").join("PHOTOS");
        fs::create_dir_all(&photos).unwrap();
        fs::write(photos.join("Acme-P-0007.ARW"), b"old").unwrap();

        let job = Job {
            year: None,
            target: Target::New,
            from: date,
            to: date,
            brand: "Acme".into(),
            project: "Winter: Campaign".into(),
            items: vec![
                JobItem { kind: Kind::Photo, day: date, files: vec![a, a_jpg], key: "k1".into() },
                JobItem { kind: Kind::Photo, day: date, files: vec![b], key: "k2".into() },
                JobItem { kind: Kind::Video, day: date, files: vec![v], key: "k3".into() },
            ],
        };
        let planned = plan(&lib, &[job], &cfg);
        let names: Vec<String> = planned.iter().map(|p| p.dst.strip_prefix(&lib).unwrap().display().to_string()).collect();
        assert_eq!(
            names,
            vec![
                r"2026\12.05.2026 Winter_ Campaign\PHOTOS\Acme-P-0008.ARW",
                r"2026\12.05.2026 Winter_ Campaign\PHOTOS\Acme-P-0008.JPG",
                r"2026\12.05.2026 Winter_ Campaign\PHOTOS\Acme-P-0009.ARW",
                r"2026\12.05.2026 Winter_ Campaign\VIDEOS\Acme-V-0001.MP4",
            ]
        );
        let cancel = AtomicBool::new(false);
        for p in &planned {
            copy_verified(&p.src, &p.dst, &cancel, &mut |_| {}).unwrap();
            assert_eq!(fs::read(&p.src).unwrap(), fs::read(&p.dst).unwrap());
        }
        // never overwrites
        assert!(copy_verified(&planned[0].src, &planned[0].dst, &cancel, &mut |_| {}).is_err());
        assert!(src_dir.join("DSC0001.ARW").exists(), "source untouched");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn short_date_ranges() {
        let d = |y, m, day| NaiveDate::from_ymd_opt(y, m, day).unwrap();
        let mut cfg = Config::default();
        assert_eq!(date_label(d(2026, 1, 6), d(2026, 1, 7), &cfg), "01.06-07.2026");
        assert_eq!(date_label(d(2026, 1, 7), d(2026, 1, 6), &cfg), "01.06-07.2026", "order does not matter");
        assert_eq!(date_label(d(2026, 1, 30), d(2026, 2, 2), &cfg), "01.30-02.02.2026");
        assert_eq!(date_label(d(2026, 12, 30), d(2027, 1, 2), &cfg), "12.30.2026-01.02.2027");
        assert_eq!(date_label(d(2026, 1, 6), d(2026, 1, 6), &cfg), "01.06.2026");
        cfg.date_format = "DD.MM.YYYY".into();
        assert_eq!(date_label(d(2026, 1, 6), d(2026, 1, 7), &cfg), "06-07.01.2026");
        cfg.date_format = "YYYY-MM-DD".into();
        assert_eq!(date_label(d(2026, 1, 6), d(2026, 1, 7), &cfg), "2026-01-06-07");
        cfg.date_format = "DD MMM YYYY".into();
        assert_eq!(date_label(d(2026, 1, 6), d(2026, 1, 7), &cfg), "06-07 Jan 2026");
        cfg.range_style = config::RangeStyle::Full;
        assert_eq!(date_label(d(2026, 1, 6), d(2026, 1, 7), &cfg), "06 Jan 2026 - 07 Jan 2026");
        cfg.date_range_in_name = false;
        assert_eq!(date_label(d(2026, 1, 6), d(2026, 1, 7), &cfg), "06 Jan 2026");
    }

    #[test]
    fn date_formats_round_trip() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        let mut cfg = Config::default();
        assert_eq!(format_date(d, &cfg), "12.05.2026");
        for f in DATE_FORMATS {
            cfg.date_format = f.to_string();
            assert!(chrono_format(f).is_some(), "{f}");
            let s = format_date(d, &cfg);
            assert_eq!(parse_date(&s, &cfg), Some(d), "{f} -> {s}");
        }
        cfg.date_format = "dd.mm.yyyy".into(); // lower case works too
        assert_eq!(format_date(d, &cfg), "05.12.2026");
        assert!(chrono_format("MM/DD/YYYY").is_none(), "slash is not allowed in folder names");
        assert!(chrono_format("MM.YYYY").is_none(), "needs a day");
    }

    #[test]
    fn folder_layouts_and_multi_day_names() {
        let d1 = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        let d2 = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let root = Path::new(r"D:\Lib");
        let mut cfg = Config::default();
        let rel = |cfg: &Config, kind, day| {
            let p = project_dir(cfg, root, None, d1, d2, "Acme", "Wedding");
            let ext = if kind == Kind::Photo { "ARW" } else { "MP4" };
            let f = FileInfo { kind, day, ext, brand: "Acme", project: "Wedding" };
            file_dir(cfg, &p, &f).strip_prefix(root).unwrap().display().to_string()
        };
        let set = |cfg: &mut Config, levels: &[&str]| cfg.subfolders = levels.iter().map(|s| s.to_string()).collect();
        assert_eq!(rel(&cfg, Kind::Photo, d2), r"2026\12.05-07.2026 Wedding\PHOTOS");
        cfg.range_style = config::RangeStyle::Full;
        assert_eq!(rel(&cfg, Kind::Photo, d2), r"2026\12.05.2026 - 12.07.2026 Wedding\PHOTOS");
        cfg.date_range_in_name = false;
        assert_eq!(rel(&cfg, Kind::Video, d2), r"2026\12.05.2026 Wedding\VIDEOS");
        set(&mut cfg, &[]);
        assert_eq!(rel(&cfg, Kind::Video, d2), r"2026\12.05.2026 Wedding");
        set(&mut cfg, &["{day}"]);
        assert_eq!(rel(&cfg, Kind::Video, d2), r"2026\12.05.2026 Wedding\12.07.2026");
        set(&mut cfg, &["{day}", "{type}"]);
        assert_eq!(rel(&cfg, Kind::Photo, d1), r"2026\12.05.2026 Wedding\12.05.2026\PHOTOS");
        set(&mut cfg, &["{type}", "{day}"]);
        cfg.videos_folder = "Clips".into();
        assert_eq!(rel(&cfg, Kind::Video, d1), r"2026\12.05.2026 Wedding\Clips\12.05.2026");
        set(&mut cfg, &["{type}", "{format}", "", "Edit me/{month}"]);
        assert_eq!(rel(&cfg, Kind::Photo, d1), r"2026\12.05.2026 Wedding\PHOTOS\ARW\Edit me_12");
        set(&mut cfg, &["Day {day} - {brand}"]);
        assert_eq!(rel(&cfg, Kind::Video, d1), r"2026\12.05.2026 Wedding\Day 12.05.2026 - Acme");
        set(&mut cfg, &["{type}"]);
        cfg.date_format = "YYYY-MM-DD".into();
        cfg.year_folders = false;
        cfg.folder_pattern = r"{brand}\{year}\{date} {project}".into();
        assert_eq!(rel(&cfg, Kind::Photo, d1), r"Acme\2026\2026-12-05 Wedding\PHOTOS");
        assert!(!year_first(&cfg));
        cfg.folder_pattern = r"..\..\{project}".into(); // cannot climb out of the main folder
        assert_eq!(rel(&cfg, Kind::Photo, d1), r"Wedding\PHOTOS");
    }

    #[test]
    fn custom_file_names() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        let mut cfg = Config::default();
        assert_eq!(example_name(&cfg, "Acme", "Wedding", Kind::Photo, d, "ARW"), "Acme-P-0001.ARW");
        cfg.file_pattern = "{date}_{project}_{type}{number}".into();
        cfg.date_format = "YYYY-MM-DD".into();
        cfg.video_letter = "CLIP".into();
        cfg.number_digits = 3;
        assert_eq!(example_name(&cfg, "Acme", "Wedding", Kind::Video, d, "MP4"), "2026-12-05_Wedding_CLIP001.MP4");
        cfg.file_pattern = "{brand} {project}".into(); // no {number}: added at the end
        assert_eq!(example_name(&cfg, "Acme", "Wed: Day", Kind::Photo, d, "ARW"), "Acme Wed_ Day-001.ARW");

        // numbering continues after files already in the folder, also with a suffix
        let root = std::env::temp_dir().join(format!("photosort-names-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let card = root.join("card");
        fs::create_dir_all(&card).unwrap();
        fs::write(card.join("DSC1.ARW"), b"x").unwrap();
        cfg.file_pattern = "{number}_{brand}".into();
        cfg.subfolders.clear();
        let lib = root.join("lib");
        let proj = project_dir(&cfg, &lib, None, d, d, "Acme", "Wedding");
        fs::create_dir_all(&proj).unwrap();
        fs::write(proj.join("012_Acme.ARW"), b"old").unwrap();
        let job = Job {
            year: None,
            target: Target::New,
            from: d,
            to: d,
            brand: "Acme".into(),
            project: "Wedding".into(),
            items: vec![JobItem { kind: Kind::Photo, day: d, files: vec![(card.join("DSC1.ARW"), 1)], key: "k".into() }],
        };
        let planned = plan(&lib, &[job], &cfg);
        assert_eq!(planned[0].dst.file_name().unwrap().to_string_lossy(), "013_Acme.ARW");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn existing_folder_keeps_its_own_format() {
        let d1 = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        let d2 = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        let root = std::env::temp_dir().join(format!("photosort-existing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let card = root.join("card");
        fs::create_dir_all(&card).unwrap();
        for n in ["DSC1.ARW", "DSC2.ARW", "C1.MP4"] {
            fs::write(card.join(n), n).unwrap();
        }
        let cfg = Config::default();
        let item = |name: &str, kind, day| JobItem { kind, day, files: vec![(card.join(name), 3)], key: name.into() };

        // photos in PHOTOS named Hotel-P-0001..; no videos yet
        let a = root.join("lib").join("Hotel Jansen");
        fs::create_dir_all(a.join("Photos")).unwrap();
        for n in ["Hotel-P-0007.ARW", "Hotel-P-0012.ARW", "Hotel-P-0003.JPG"] {
            fs::write(a.join("Photos").join(n), b"x").unwrap();
        }
        let format = detect_format(&a, &cfg);
        assert_eq!(format.photo.as_ref().unwrap().found, 3);
        assert_eq!(format.video.as_ref().unwrap().found, 0, "videos are guessed");
        let job = Job {
            year: None,
            target: Target::Existing { dir: a.clone(), format },
            from: d1,
            to: d1,
            brand: "Other".into(),
            project: "Ignored".into(),
            items: vec![item("DSC1.ARW", Kind::Photo, d1), item("C1.MP4", Kind::Video, d1)],
        };
        let names: Vec<String> = plan(&root, &[job], &cfg).iter().map(|p| p.dst.strip_prefix(&a).unwrap().display().to_string()).collect();
        assert_eq!(names, vec![r"Photos\Hotel-P-0013.ARW", r"Videos\Hotel-V-0001.MP4"]);

        // day folders and camera names: new days get their own folder, same date style
        let b = root.join("lib").join("Trip");
        fs::create_dir_all(b.join("2026-12-05")).unwrap();
        fs::write(b.join("2026-12-05").join("IMG_0042.ARW"), b"x").unwrap();
        let format = detect_format(&b, &cfg);
        let job = Job {
            year: None,
            target: Target::Existing { dir: b.clone(), format },
            from: d1,
            to: d2,
            brand: String::new(),
            project: String::new(),
            items: vec![item("DSC1.ARW", Kind::Photo, d1), item("DSC2.ARW", Kind::Photo, d2)],
        };
        let names: Vec<String> = plan(&root, &[job], &cfg).iter().map(|p| p.dst.strip_prefix(&b).unwrap().display().to_string()).collect();
        assert_eq!(names, vec![r"2026-12-05\IMG_0043.ARW", r"2026-12-06\IMG_0001.ARW"]);

        // an empty folder uses the import settings inside it
        let c = root.join("lib").join("Empty");
        fs::create_dir_all(&c).unwrap();
        let format = detect_format(&c, &cfg);
        assert!(format.photo.is_none() && format.video.is_none());
        let job = Job {
            year: None,
            target: Target::Existing { dir: c.clone(), format },
            from: d1,
            to: d1,
            brand: "Acme".into(),
            project: "X".into(),
            items: vec![item("DSC1.ARW", Kind::Photo, d1)],
        };
        let names: Vec<String> = plan(&root, &[job], &cfg).iter().map(|p| p.dst.strip_prefix(&c).unwrap().display().to_string()).collect();
        assert_eq!(names, vec![r"PHOTOS\Acme-P-0001.ARW"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn format_folders_keep_one_number_per_shot() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        let root = std::env::temp_dir().join(format!("photosort-format-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let card = root.join("card");
        fs::create_dir_all(&card).unwrap();
        for n in ["DSC1.ARW", "DSC1.JPG"] {
            fs::write(card.join(n), n).unwrap();
        }
        let cfg = Config { year_folders: false, subfolders: vec!["{format}".into()], ..Config::default() };
        let lib = root.join("lib");
        let job = Job {
            year: None,
            target: Target::New,
            from: d,
            to: d,
            brand: "Acme".into(),
            project: "W".into(),
            items: vec![JobItem {
                kind: Kind::Photo,
                day: d,
                files: vec![(card.join("DSC1.ARW"), 1), (card.join("DSC1.JPG"), 1)],
                key: "k".into(),
            }],
        };
        let planned = plan(&lib, &[job], &cfg);
        let rel: Vec<String> = planned.iter().map(|p| p.dst.strip_prefix(&lib).unwrap().display().to_string()).collect();
        assert_eq!(rel, [r"12.05.2026 W\ARW\Acme-P-0001.ARW", r"12.05.2026 W\JPG\Acme-P-0001.JPG"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn year_folders_reuse_what_exists() {
        let root = std::env::temp_dir().join(format!("photosort-years-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["2025", "2026 Photos", "2026-12-05 Trip"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        assert_eq!(year_dir(&root, 2025), root.join("2025"));
        assert_eq!(year_dir(&root, 2026), root.join("2026 Photos"));
        assert_eq!(year_dir(&root, 2027), root.join("2027"), "a missing year is made");
        let d = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        let mut cfg = Config::default();
        assert_eq!(project_dir(&cfg, &root, None, d, d, "", "Wedding"), root.join("2026 Photos").join("12.05.2026 Wedding"));
        assert_eq!(project_dir(&cfg, &root, Some(2027), d, d, "", "Wedding"), root.join("2027").join("12.05.2026 Wedding"));
        cfg.folder_pattern = r"{year}\{date} {project}".into(); // old style: no second year folder
        assert_eq!(project_dir(&cfg, &root, None, d, d, "", "W"), root.join("2026 Photos").join("12.05.2026 W"));
        cfg.year_folders = false;
        assert_eq!(project_dir(&cfg, &root, None, d, d, "", "W"), root.join("2026").join("12.05.2026 W"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn in_app_dates() {
        let t = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap().and_hms_opt(21, 7, 9).unwrap();
        assert_eq!(format_app_date(t, "MM.DD.YYYY HH:mm:ss"), "12.05.2026 21:07:09");
        assert_eq!(format_app_date(t, "DD/MM/YYYY hh:mm A"), "05/12/2026 09:07 PM");
        assert_eq!(format_app_date(t, "ddd DD MMM YYYY"), "Sat 05 Dec 2026");
        assert_eq!(format_app_date(t, "100% HH:mm"), "100% 21:07");
        for f in APP_DATE_FORMATS {
            assert!(!format_app_date(t, f).is_empty(), "{f}");
        }
    }

    #[test]
    fn copies_whole_files_and_keeps_their_date() {
        let root = std::env::temp_dir().join(format!("photosort-copy-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let cancel = AtomicBool::new(false);
        let when = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_506_577);
        // empty, small, exactly one block, and a little more than two blocks
        for (n, len) in [0usize, 1, 4096, CHUNK, 2 * CHUNK + 5].into_iter().enumerate() {
            let data: Vec<u8> = (0..len).map(|i| (i.wrapping_mul(31) >> 3) as u8).collect();
            let src = root.join(format!("src-{n}.bin"));
            fs::write(&src, &data).unwrap();
            File::options().write(true).open(&src).unwrap().set_modified(when).unwrap();
            let dst = root.join("deep").join("er").join(format!("dst-{n}.bin"));
            let mut seen = Vec::new();
            copy_verified(&src, &dst, &cancel, &mut |b| seen.push(b)).unwrap();
            assert!(fs::read(&dst).unwrap() == data, "length {len}");
            assert_eq!(fs::metadata(&dst).unwrap().modified().unwrap(), when, "the copy keeps the file's date");
            assert_eq!(seen.iter().sum::<u64>(), len as u64);
            assert!(seen.iter().all(|&b| b > 0 && b <= CHUNK as u64));
            assert!(!PathBuf::from(format!("{}.part", dst.display())).exists());
            assert!(fs::read(&src).unwrap() == data, "the source is not touched");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_copy_leaves_nothing_behind() {
        let root = std::env::temp_dir().join(format!("photosort-copyfail-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let src = root.join("a.bin");
        fs::write(&src, vec![7u8; 100_000]).unwrap();
        let none = AtomicBool::new(false);

        // the file is already there
        let taken = root.join("taken.bin");
        fs::write(&taken, b"mine").unwrap();
        let err = copy_verified(&src, &taken, &none, &mut |_| {}).unwrap_err();
        assert_eq!(err, format!("{} already exists, not overwriting", taken.display()));
        assert_eq!(fs::read(&taken).unwrap(), b"mine");

        // stopped by the user
        let dst = root.join("out").join("b.bin");
        let err = copy_verified(&src, &dst, &AtomicBool::new(true), &mut |_| {}).unwrap_err();
        assert_eq!(err, "cancelled");
        assert!(!dst.exists() && !PathBuf::from(format!("{}.part", dst.display())).exists());

        // no such source file
        let err = copy_verified(&root.join("missing.bin"), &dst, &none, &mut |_| {}).unwrap_err();
        assert!(err.starts_with("cannot read: "), "{err}");
        assert!(!dst.exists() && !PathBuf::from(format!("{}.part", dst.display())).exists());

        // the folder cannot be made (a file is in the way)
        let err = copy_verified(&src, &taken.join("sub").join("c.bin"), &none, &mut |_| {}).unwrap_err();
        assert!(err.starts_with(&format!("cannot create {}: ", taken.join("sub").display())), "{err}");
        let _ = fs::remove_dir_all(&root);
    }
}
