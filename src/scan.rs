//! Finds photos and videos on a card and groups them into shooting days.

use crate::meta;
use chrono::{NaiveDate, NaiveDateTime, TimeDelta};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Photo,
    Video,
}

/// One shot. RAW+JPEG pairs (same name, same folder) are one item and get the same number.
#[derive(Clone, Debug)]
pub struct Item {
    /// Main file first (video, then RAW, then JPEG/HEIF).
    pub files: Vec<(PathBuf, u64)>,
    pub kind: Kind,
    pub time: NaiveDateTime,
    pub size: u64,
    pub label: String,
    /// Identifies the shot in the import log, so a card inserted twice is not copied twice.
    pub key: String,
    pub include: bool,
    pub already: bool,
}

const PHOTO_EXT: &[&str] = &[
    "arw", "srf", "sr2", "cr2", "cr3", "crw", "nef", "nrw", "raf", "orf", "rw2", "pef", "dng",
    "srw", "3fr", "iiq", "x3f", "jpg", "jpeg", "hif", "heif", "heic", "tif", "tiff", "png",
];
const PLAIN_PHOTO_EXT: &[&str] = &["jpg", "jpeg", "hif", "heif", "heic", "tif", "tiff", "png"];
const VIDEO_EXT: &[&str] = &["mp4", "mov", "mts", "m2ts", "mxf", "avi", "m4v"];
/// Camera folders holding thumbnails, proxies or databases, not originals.
const SKIP_DIRS: &[&str] = &[
    "THMBNL", "SUB", "GENERAL", "DATABASE", "AVF_INFO", "MISC", "CLIPINF", "PLAYLIST",
    "SYSTEM VOLUME INFORMATION", "$RECYCLE.BIN",
];

fn ext_of(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Photo or video, judged by the file extension.
pub fn kind_of(p: &Path) -> Option<Kind> {
    let e = ext_of(p);
    if VIDEO_EXT.contains(&e.as_str()) {
        Some(Kind::Video)
    } else if PHOTO_EXT.contains(&e.as_str()) {
        Some(Kind::Photo)
    } else {
        None
    }
}

pub fn is_video(p: &Path) -> bool {
    VIDEO_EXT.contains(&ext_of(p).as_str())
}

fn rank(p: &Path) -> u8 {
    let e = ext_of(p);
    if VIDEO_EXT.contains(&e.as_str()) {
        0
    } else if PLAIN_PHOTO_EXT.contains(&e.as_str()) {
        2
    } else {
        1
    }
}

fn walk(dir: &Path, depth: u32, out: &mut BTreeMap<(PathBuf, String), Vec<PathBuf>>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            let upper = name.to_uppercase();
            if depth < 8 && !name.starts_with('.') && !SKIP_DIRS.contains(&upper.as_str()) {
                walk(&path, depth + 1, out);
            }
        } else if ft.is_file() && !name.starts_with('.') {
            let e = ext_of(&path);
            if PHOTO_EXT.contains(&e.as_str()) || VIDEO_EXT.contains(&e.as_str()) {
                let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
                out.entry((dir.to_path_buf(), stem)).or_default().push(path);
            }
        }
    }
}

/// Reads every photo/video on the card, sorted by capture time.
pub fn scan(root: &Path, progress: &dyn Fn(usize)) -> Vec<Item> {
    let mut by_stem = BTreeMap::new();
    walk(root, 0, &mut by_stem);
    let mut items = Vec::with_capacity(by_stem.len());
    for (_, mut paths) in by_stem {
        paths.sort_by_key(|p| (rank(p), p.clone()));
        let kind = if is_video(&paths[0]) { Kind::Video } else { Kind::Photo };
        let time = match kind {
            Kind::Video => meta::video_time(&paths[0]),
            Kind::Photo => paths.iter().find_map(|p| meta::photo_info(p).time),
        }
        .unwrap_or_else(|| meta::file_time(&paths[0]));
        let files: Vec<(PathBuf, u64)> = paths
            .into_iter()
            .map(|p| {
                let len = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                (p, len)
            })
            .collect();
        let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().to_string();
        let mut label = name(&files[0].0);
        for (p, _) in &files[1..] {
            label.push_str(&format!(" + {}", ext_of(p).to_uppercase()));
        }
        let key = format!(
            "{}|{}|{}",
            name(&files[0].0).to_lowercase(),
            files[0].1,
            time.format("%Y%m%d%H%M%S")
        );
        items.push(Item {
            size: files.iter().map(|f| f.1).sum(),
            files,
            kind,
            time,
            label,
            key,
            include: true,
            already: false,
        });
        progress(items.len());
    }
    items.sort_by(|a, b| a.time.cmp(&b.time).then_with(|| a.label.cmp(&b.label)));
    items
}

pub struct DayGroup {
    pub date: NaiveDate,
    pub items: Vec<usize>,
}

/// Groups items (sorted by time) by shooting day. A shoot that runs past midnight stays
/// with the day it started, as long as there is no gap longer than `gap_hours`.
pub fn group_by_day(items: &[Item], gap_hours: f64) -> Vec<DayGroup> {
    let gap = TimeDelta::seconds((gap_hours * 3600.0) as i64);
    let mut groups: Vec<DayGroup> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        let start_new = match groups.last() {
            None => true,
            Some(g) => {
                let prev = &items[*g.items.last().unwrap()];
                it.time.date() != g.date && it.time - prev.time > gap
            }
        };
        if start_new {
            groups.push(DayGroup { date: it.time.date(), items: vec![i] });
        } else {
            groups.last_mut().unwrap().items.push(i);
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(t: &str) -> Item {
        Item {
            files: vec![],
            kind: Kind::Photo,
            time: NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M").unwrap(),
            size: 0,
            label: String::new(),
            key: String::new(),
            include: true,
            already: false,
        }
    }

    #[test]
    fn party_past_midnight_stays_with_its_day() {
        let items: Vec<Item> = [
            "2026-12-05 14:00", // day 1 shoot
            "2026-12-05 23:30",
            "2026-12-06 00:40", // party continues past midnight
            "2026-12-06 01:55",
            "2026-12-06 10:00", // next morning: new project
            "2026-12-06 18:00", // same day, later: same project
            "2026-12-08 09:00",
        ]
        .iter()
        .map(|t| item(t))
        .collect();
        let g = group_by_day(&items, 3.0);
        let sizes: Vec<usize> = g.iter().map(|g| g.items.len()).collect();
        assert_eq!(sizes, vec![4, 2, 1]);
        assert_eq!(g[0].date.to_string(), "2026-12-05");
        assert_eq!(g[1].date.to_string(), "2026-12-06");
    }
}
