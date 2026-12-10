//! Reads capture time, orientation and embedded preview JPEGs from camera files.
//! Only small header reads are done (no RAW decoding), so scanning a card stays fast.

use chrono::{DateTime, Local, NaiveDateTime};
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Default, Debug, Clone)]
pub struct TiffInfo {
    pub time: Option<NaiveDateTime>,
    /// EXIF orientation (1 = normal, 6 = rotate 90° CW, 8 = rotate 90° CCW, ...). 0 = unknown.
    pub orientation: u16,
    /// Embedded JPEGs as (absolute file offset, length).
    pub jpegs: Vec<(u64, u64)>,
}

struct Entry {
    tag: u16,
    typ: u16,
    count: u32,
    raw: [u8; 4],
}

struct Tiff<R> {
    r: R,
    le: bool,
    base: u64,
}

impl<R: Read + Seek> Tiff<R> {
    fn open(mut r: R, base: u64) -> Option<Self> {
        r.seek(SeekFrom::Start(base)).ok()?;
        let mut h = [0u8; 2];
        r.read_exact(&mut h).ok()?;
        let le = match &h {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        Some(Tiff { r, le, base })
    }

    fn u16(&self, b: [u8; 2]) -> u16 {
        if self.le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) }
    }

    fn u32(&self, b: [u8; 4]) -> u32 {
        if self.le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) }
    }

    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Option<()> {
        self.r.seek(SeekFrom::Start(self.base + off)).ok()?;
        self.r.read_exact(buf).ok()
    }

    fn ifd(&mut self, off: u64) -> Option<(Vec<Entry>, u64)> {
        let mut b2 = [0u8; 2];
        self.read_at(off, &mut b2)?;
        let n = self.u16(b2) as usize;
        if n == 0 || n > 1000 {
            return None;
        }
        let mut buf = vec![0u8; n * 12 + 4];
        self.read_at(off + 2, &mut buf)?;
        let entries = buf[..n * 12]
            .as_chunks::<12>()
            .0
            .iter()
            .map(|e| Entry {
                tag: self.u16([e[0], e[1]]),
                typ: self.u16([e[2], e[3]]),
                count: self.u32([e[4], e[5], e[6], e[7]]),
                raw: [e[8], e[9], e[10], e[11]],
            })
            .collect();
        let t = &buf[n * 12..];
        let next = self.u32([t[0], t[1], t[2], t[3]]) as u64;
        Some((entries, next))
    }

    fn value(&self, e: &Entry) -> u32 {
        match e.typ {
            3 | 8 => self.u16([e.raw[0], e.raw[1]]) as u32,
            _ => self.u32(e.raw),
        }
    }

    fn string(&mut self, e: &Entry) -> Option<String> {
        let n = e.count as usize;
        if n > 256 {
            return None;
        }
        let bytes = if n <= 4 {
            e.raw[..n].to_vec()
        } else {
            let mut b = vec![0u8; n];
            let off = self.value(e) as u64;
            self.read_at(off, &mut b)?;
            b
        };
        Some(String::from_utf8_lossy(&bytes).trim_end_matches('\0').trim().to_string())
    }

    fn offsets(&mut self, e: &Entry) -> Vec<u64> {
        if e.count <= 1 {
            return vec![self.value(e) as u64];
        }
        let n = (e.count as usize).min(16);
        let mut b = vec![0u8; n * 4];
        let off = self.value(e) as u64;
        if self.read_at(off, &mut b).is_none() {
            return vec![];
        }
        b.as_chunks::<4>().0.iter().map(|c| self.u32([c[0], c[1], c[2], c[3]]) as u64).collect()
    }

    fn walk(&mut self) -> TiffInfo {
        let mut info = TiffInfo::default();
        let mut b4 = [0u8; 4];
        if self.read_at(4, &mut b4).is_none() {
            return info;
        }
        let mut todo = vec![(self.u32(b4) as u64, true)];
        let mut seen: Vec<u64> = Vec::new();
        let (mut date_time, mut date_original) = (None, None);
        while let Some((off, is_ifd0)) = todo.pop() {
            if off == 0 || seen.contains(&off) || seen.len() > 32 {
                continue;
            }
            seen.push(off);
            let Some((entries, next)) = self.ifd(off) else { continue };
            let (mut jpeg_off, mut jpeg_len) = (0u64, 0u64);
            let (mut strip_off, mut strip_len) = (None, None);
            let (mut compression, mut subfile) = (0u32, 0u32);
            for e in &entries {
                match e.tag {
                    0x0112 if info.orientation == 0 => info.orientation = self.value(e) as u16,
                    0x0132 if date_time.is_none() => date_time = self.string(e),
                    0x9003 => date_original = self.string(e),
                    0x0201 => jpeg_off = self.value(e) as u64,
                    0x0202 => jpeg_len = self.value(e) as u64,
                    0x0111 if e.count == 1 => strip_off = Some(self.value(e) as u64),
                    0x0117 if e.count == 1 => strip_len = Some(self.value(e) as u64),
                    0x0103 => compression = self.value(e),
                    0x00FE => subfile = self.value(e),
                    0x8769 => todo.push((self.value(e) as u64, false)),
                    0x014A => {
                        for o in self.offsets(e) {
                            todo.push((o, false));
                        }
                    }
                    _ => {}
                }
            }
            if jpeg_off > 0 && jpeg_len > 0 {
                info.jpegs.push((self.base + jpeg_off, jpeg_len));
            }
            if let (Some(o), Some(l)) = (strip_off, strip_len) {
                let jpeg_strip = (compression == 6 || compression == 7) && subfile == 1;
                if l > 0 && (jpeg_strip || (is_ifd0 && compression == 6)) {
                    info.jpegs.push((self.base + o, l));
                }
            }
            if next != 0 {
                todo.push((next, false));
            }
        }
        info.time = date_original.or(date_time).and_then(|s| parse_exif_time(&s));
        info
    }
}

fn parse_exif_time(s: &str) -> Option<NaiveDateTime> {
    let t = NaiveDateTime::parse_from_str(s.get(..19)?, "%Y:%m:%d %H:%M:%S").ok()?;
    (t.and_utc().timestamp() > 631_152_000).then_some(t) // after 1990: ignore unset camera clocks
}

/// Offset of the TIFF header inside a JPEG's EXIF block.
fn jpeg_exif_offset<R: Read + Seek>(r: &mut R) -> Option<u64> {
    let mut b = [0u8; 4];
    r.seek(SeekFrom::Start(0)).ok()?;
    r.read_exact(&mut b[..2]).ok()?;
    if b[..2] != [0xFF, 0xD8] {
        return None;
    }
    let mut pos = 2u64;
    for _ in 0..32 {
        r.seek(SeekFrom::Start(pos)).ok()?;
        r.read_exact(&mut b).ok()?;
        if b[0] != 0xFF || b[1] == 0xDA {
            return None;
        }
        let len = u16::from_be_bytes([b[2], b[3]]) as u64;
        if b[1] == 0xE1 {
            let mut h = [0u8; 6];
            r.read_exact(&mut h).ok()?;
            if &h == b"Exif\0\0" {
                return Some(pos + 10);
            }
        }
        pos += 2 + len;
    }
    None
}

/// Metadata of a photo: TIFF-based RAW (ARW, NEF, DNG, CR2, ...) or JPEG.
pub fn photo_info(path: &Path) -> TiffInfo {
    let Ok(f) = File::open(path) else { return TiffInfo::default() };
    let mut r = BufReader::with_capacity(16 * 1024, f);
    if let Some(mut t) = Tiff::open(&mut r, 0) {
        return t.walk();
    }
    if let Some(base) = jpeg_exif_offset(&mut r)
        && let Some(mut t) = Tiff::open(&mut r, base)
    {
        let mut info = t.walk();
        info.jpegs.clear(); // only the EXIF thumbnail; the file itself is the preview
        return info;
    }
    TiffInfo::default()
}

/// Recording start of a video: Sony XML sidecar first, then the MP4/MOV header.
pub fn video_time(path: &Path) -> Option<NaiveDateTime> {
    sony_xml_time(path).or_else(|| mp4_time(path))
}

fn sony_xml_time(path: &Path) -> Option<NaiveDateTime> {
    let stem = path.file_stem()?.to_str()?;
    let xml = fs::read_to_string(path.parent()?.join(format!("{stem}M01.XML"))).ok()?;
    let i = xml.find("<CreationDate value=\"")? + 21;
    NaiveDateTime::parse_from_str(xml.get(i..i + 19)?, "%Y-%m-%dT%H:%M:%S").ok()
}

fn find_box<R: Read + Seek>(r: &mut R, mut pos: u64, end: u64, name: &[u8; 4]) -> Option<(u64, u64)> {
    while pos + 8 <= end {
        r.seek(SeekFrom::Start(pos)).ok()?;
        let mut h = [0u8; 8];
        r.read_exact(&mut h).ok()?;
        let mut size = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
        let mut header = 8;
        if size == 1 {
            let mut l = [0u8; 8];
            r.read_exact(&mut l).ok()?;
            size = u64::from_be_bytes(l);
            header = 16;
        } else if size == 0 {
            size = end - pos;
        }
        if size < header {
            return None;
        }
        // a damaged file can claim any size: stop instead of wrapping around
        let next = pos.checked_add(size)?;
        if &h[4..8] == name {
            return Some((pos + header, next));
        }
        pos = next;
    }
    None
}

fn mp4_time(path: &Path) -> Option<NaiveDateTime> {
    let f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut r = BufReader::with_capacity(4096, f);
    let (start, end) = find_box(&mut r, 0, len, b"moov")?;
    let (mvhd, _) = find_box(&mut r, start, end, b"mvhd")?;
    r.seek(SeekFrom::Start(mvhd)).ok()?;
    let mut v = [0u8; 12];
    r.read_exact(&mut v).ok()?;
    let secs = if v[0] == 1 {
        u64::from_be_bytes([v[4], v[5], v[6], v[7], v[8], v[9], v[10], v[11]])
    } else {
        u32::from_be_bytes([v[4], v[5], v[6], v[7]]) as u64
    };
    const MAC_TO_UNIX: u64 = 2_082_844_800;
    if secs < MAC_TO_UNIX + 631_152_000 {
        return None;
    }
    let utc = DateTime::from_timestamp((secs - MAC_TO_UNIX) as i64, 0)?;
    Some(utc.with_timezone(&Local).naive_local())
}

/// Last-modified time of a file, in local time (used when nothing better exists).
pub fn file_time(path: &Path) -> NaiveDateTime {
    fs::metadata(path).and_then(|m| m.modified()).map(|t| DateTime::<Local>::from(t).naive_local()).unwrap_or_default()
}

pub fn read_range(path: &Path, offset: u64, len: u64) -> std::io::Result<Vec<u8>> {
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; len as usize];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

/// Small made-up camera files for tests.
#[cfg(test)]
pub mod samples {
    fn entry(tag: u16, typ: u16, count: u32, value: u32) -> Vec<u8> {
        let mut e = Vec::new();
        e.extend(tag.to_le_bytes());
        e.extend(typ.to_le_bytes());
        e.extend(count.to_le_bytes());
        e.extend(value.to_le_bytes());
        e
    }

    /// A little-endian TIFF (the start of a RAW file): orientation, DateTime, an EXIF block
    /// with DateTimeOriginal, and an embedded JPEG (`jpeg`, placed at offset 200).
    pub fn tiff(orientation: u16, date_time: &str, original: &str, jpeg: &[u8]) -> Vec<u8> {
        let mut t = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
        t.extend(5u16.to_le_bytes()); // IFD0 at 8
        t.extend(entry(0x0112, 3, 1, orientation as u32));
        t.extend(entry(0x0132, 2, 20, 80));
        t.extend(entry(0x8769, 4, 1, 100));
        t.extend(entry(0x0201, 4, 1, 200));
        t.extend(entry(0x0202, 4, 1, jpeg.len() as u32));
        t.extend(0u32.to_le_bytes());
        t.resize(80, 0);
        t.extend(date_time.as_bytes());
        t.resize(100, 0);
        t.extend(1u16.to_le_bytes()); // EXIF IFD at 100
        t.extend(entry(0x9003, 2, 20, 120));
        t.extend(0u32.to_le_bytes());
        t.resize(120, 0);
        t.extend(original.as_bytes());
        t.resize(200, 0);
        t.extend(jpeg);
        t
    }

    /// The start of a JPEG whose EXIF block holds `tiff`.
    pub fn jpeg_with_exif(tiff: &[u8]) -> Vec<u8> {
        let mut j = vec![0xFF, 0xD8, 0xFF, 0xE1];
        j.extend(((tiff.len() + 8) as u16).to_be_bytes());
        j.extend(b"Exif\0\0");
        j.extend(tiff);
        j.extend([0xFF, 0xDA, 0, 2]);
        j
    }

    fn mp4_box(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        b.extend(name);
        b.extend(body);
        b
    }

    /// The header of an MP4 recorded at `mac_seconds` (seconds since 1904, as MP4 counts).
    pub fn mp4(mac_seconds: u64, version: u8) -> Vec<u8> {
        let mut mvhd = vec![version, 0, 0, 0];
        if version == 1 {
            mvhd.extend(mac_seconds.to_be_bytes());
        } else {
            mvhd.extend((mac_seconds as u32).to_be_bytes());
        }
        mvhd.resize(32, 0);
        let mut f = mp4_box(b"ftyp", b"isom\0\0\0\0");
        // a box with a 64-bit size before the one looked for
        f.extend(1u32.to_be_bytes());
        f.extend(b"free");
        f.extend(24u64.to_be_bytes());
        f.extend([0u8; 8]);
        f.extend(mp4_box(b"moov", &mp4_box(b"mvhd", &mvhd)));
        f
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, mi, s).unwrap()
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("photosort-meta-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn exif_times() {
        assert_eq!(parse_exif_time("2026:12:05 21:36:17"), Some(at(2026, 12, 5, 21, 36, 17)));
        assert_eq!(parse_exif_time("2026:12:05 21:36:17\0junk"), Some(at(2026, 12, 5, 21, 36, 17)));
        assert_eq!(parse_exif_time("1980:01:01 00:00:00"), None, "an unset camera clock");
        assert_eq!(parse_exif_time("0000:00:00 00:00:00"), None);
        assert_eq!(parse_exif_time("2026:12:05"), None);
        assert_eq!(parse_exif_time(""), None);
    }

    #[test]
    fn raw_header() {
        let p = temp("a.ARW");
        fs::write(&p, samples::tiff(6, "2026:12:05 21:36:17", "2026:12:06 01:02:03", &[1, 2, 3, 4, 5])).unwrap();
        let info = photo_info(&p);
        assert_eq!(info.time, Some(at(2026, 12, 6, 1, 2, 3)), "the time it was shot wins over the file's date");
        assert_eq!(info.orientation, 6);
        assert_eq!(info.jpegs, vec![(200, 5)]);
        assert_eq!(read_range(&p, 200, 5).unwrap(), [1, 2, 3, 4, 5]);
        assert!(read_range(&p, 200, 6).is_err(), "past the end of the file");

        // as it works today: an empty shot time is not replaced by the file's own date field
        fs::write(&p, samples::tiff(1, "2026:12:05 21:36:17", "", &[])).unwrap();
        let info = photo_info(&p);
        assert_eq!(info.time, None);
        assert!(info.jpegs.is_empty());
    }

    #[test]
    fn jpeg_header() {
        let p = temp("a.JPG");
        let tiff = samples::tiff(8, "2026:12:05 21:36:17", "2026:12:05 21:36:18", &[9; 40]);
        fs::write(&p, samples::jpeg_with_exif(&tiff)).unwrap();
        let info = photo_info(&p);
        assert_eq!(info.time, Some(at(2026, 12, 5, 21, 36, 18)));
        assert_eq!(info.orientation, 8);
        assert!(info.jpegs.is_empty(), "a JPEG is its own preview");
    }

    #[test]
    fn files_without_a_header() {
        let p = temp("junk.ARW");
        for data in [&b""[..], b"I", b"II", b"II\x2a\x00\xff\xff\xff\xff", b"not a photo at all", b"\xff\xd8\xff\xe1"] {
            fs::write(&p, data).unwrap();
            let info = photo_info(&p);
            assert_eq!((info.time, info.orientation, info.jpegs.len()), (None, 0, 0), "{data:?}");
        }
        let info = photo_info(&temp("missing.ARW"));
        assert_eq!((info.time, info.orientation), (None, 0));
    }

    #[test]
    fn video_times() {
        const MAC_TO_UNIX: u64 = 2_082_844_800;
        let unix = 1_796_506_577i64;
        let local = DateTime::from_timestamp(unix, 0).unwrap().with_timezone(&Local).naive_local();
        let p = temp("C0001.MP4");
        for version in [0, 1] {
            fs::write(&p, samples::mp4(MAC_TO_UNIX + unix as u64, version)).unwrap();
            assert_eq!(mp4_time(&p), Some(local), "version {version}");
            assert_eq!(video_time(&p), Some(local));
        }
        fs::write(&p, samples::mp4(MAC_TO_UNIX + 1000, 0)).unwrap();
        assert_eq!(mp4_time(&p), None, "an unset camera clock");
        fs::write(&p, b"\0\0\0\x04moov").unwrap();
        assert_eq!(mp4_time(&p), None, "a box smaller than its own header");
        fs::write(&p, b"video").unwrap();
        assert_eq!(mp4_time(&p), None);
        // a box whose size wraps around to the start of the file must not be followed
        let mut wraps = b"\0\0\0\x10free\0\0\0\0\0\0\0\0\0\0\0\x01free".to_vec();
        wraps.extend((u64::MAX - 15).to_be_bytes());
        wraps.extend([0u8; 16]);
        fs::write(&p, wraps).unwrap();
        assert_eq!(mp4_time(&p), None);

        // Sony's XML file next to the clip comes first
        fs::write(&p, samples::mp4(MAC_TO_UNIX + unix as u64, 0)).unwrap();
        fs::write(temp("C0001M01.XML"), r#"<NonRealTimeMeta><CreationDate value="2026-12-05T21:36:17+01:00"/></NonRealTimeMeta>"#).unwrap();
        assert_eq!(video_time(&p), Some(at(2026, 12, 5, 21, 36, 17)));
        fs::write(temp("C0001M01.XML"), "<CreationDate value=\"soon\"/>").unwrap();
        assert_eq!(video_time(&p), Some(local), "an XML file without a date: the clip's own header");
    }
}
