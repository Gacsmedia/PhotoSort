//! Finds card files that are already in the main folder: imported earlier by PhotoSort,
//! by hand or by another tool, even if they were renamed.
//! Match = same size, same capture time (photos), and the same last 256 KB.

use crate::meta;
use crate::scan::{Item, Kind};
use chrono::NaiveDateTime;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use xxhash_rust::xxh3::xxh3_64;

const TAIL: u64 = 256 * 1024;

fn tail_hash(path: &Path, size: u64) -> Option<u64> {
    let mut f = File::open(path).ok()?;
    let n = TAIL.min(size);
    f.seek(SeekFrom::Start(size - n)).ok()?;
    let mut buf = vec![0u8; n as usize];
    f.read_exact(&mut buf).ok()?;
    Some(xxh3_64(&buf))
}

/// Files under `dir` whose size is one of `sizes`, grouped by size.
fn walk(dir: &Path, depth: u32, sizes: &HashSet<u64>, out: &mut HashMap<u64, Vec<PathBuf>>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if depth < 5 {
                walk(&e.path(), depth + 1, sizes, out);
            }
        } else if ft.is_file() {
            if let Ok(m) = e.metadata() {
                if sizes.contains(&m.len()) {
                    out.entry(m.len()).or_default().push(e.path());
                }
            }
        }
    }
}

/// Looks for copies of `items` in `dirs` (the main folder, or its year folders);
/// calls `found` per match.
pub fn find_existing(dirs: &[PathBuf], items: &[Item], skip: &HashSet<usize>, found: &mut dyn FnMut(usize, PathBuf)) {
    let wanted: Vec<usize> = (0..items.len()).filter(|i| !skip.contains(i)).collect();
    if wanted.is_empty() {
        return;
    }
    let sizes: HashSet<u64> = wanted.iter().map(|&i| items[i].files[0].1).collect();
    let mut by_size = HashMap::new();
    for d in dirs {
        walk(d, 0, &sizes, &mut by_size);
    }
    if by_size.is_empty() {
        return;
    }
    let mut lib_time: HashMap<PathBuf, Option<NaiveDateTime>> = HashMap::new();
    let mut lib_tail: HashMap<PathBuf, Option<u64>> = HashMap::new();
    for i in wanted {
        let it = &items[i];
        let (src, size) = &it.files[0];
        let Some(candidates) = by_size.get(size) else { continue };
        let mut card_tail: Option<Option<u64>> = None;
        for c in candidates {
            if it.kind == Kind::Photo {
                let t = *lib_time.entry(c.clone()).or_insert_with(|| meta::photo_info(c).time);
                if t != Some(it.time) {
                    continue;
                }
            }
            let mine = *card_tail.get_or_insert_with(|| tail_hash(src, *size));
            let theirs = *lib_tail.entry(c.clone()).or_insert_with(|| tail_hash(c, *size));
            if mine.is_some() && mine == theirs {
                found(i, c.clone());
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn item(path: PathBuf, size: u64) -> Item {
        Item {
            files: vec![(path, size)],
            kind: Kind::Video,
            time: NaiveDate::from_ymd_opt(2026, 12, 5).unwrap().and_hms_opt(21, 36, 17).unwrap(),
            size,
            label: String::new(),
            key: String::new(),
            include: true,
            already: false,
        }
    }

    #[test]
    fn finds_renamed_copy_and_ignores_same_size_decoy() {
        let base = std::env::temp_dir().join(format!("photosort-lib-test-{}", std::process::id()));
        let card = base.join("card");
        let lib = base.join("lib").join("2026").join("12.05.2026 Party").join("VIDEOS");
        fs::create_dir_all(&card).unwrap();
        fs::create_dir_all(&lib).unwrap();

        let a: Vec<u8> = (0..400_000u32).map(|i| (i % 251) as u8).collect();
        let mut b = a.clone();
        *b.last_mut().unwrap() ^= 0xFF; // same size, different ending
        let c: Vec<u8> = vec![7u8; 300_000];

        fs::write(card.join("C0001.MP4"), &a).unwrap();
        fs::write(card.join("C0002.MP4"), &b).unwrap();
        fs::write(card.join("C0003.MP4"), &c).unwrap();
        fs::write(lib.join("Brand-V-0001.MP4"), &a).unwrap(); // copy of C0001, renamed

        let items = vec![
            item(card.join("C0001.MP4"), a.len() as u64),
            item(card.join("C0002.MP4"), b.len() as u64),
            item(card.join("C0003.MP4"), c.len() as u64),
        ];
        let mut hits = Vec::new();
        let dirs = [base.join("lib").join("2026")];
        find_existing(&dirs, &items, &HashSet::new(), &mut |i, p| hits.push((i, p)));
        let _ = fs::remove_dir_all(&base);

        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].0, 0);
        assert!(hits[0].1.ends_with("Brand-V-0001.MP4"));
    }
}
