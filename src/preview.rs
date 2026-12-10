//! Photo previews on a background thread. RAW files are not decoded: the camera's own
//! embedded preview JPEG is used, which is instant and matches what the camera showed.

use crate::meta;
use eframe::egui::ColorImage;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};

const MAX_SIDE: u16 = 2048;

pub struct Loaded {
    pub idx: usize,
    pub image: Result<ColorImage, String>,
}

type Queue = Arc<(Mutex<Vec<(usize, PathBuf)>>, Condvar)>;

pub struct Loader {
    queue: Queue,
    pub rx: Receiver<Loaded>,
}

impl Loader {
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        Self::sized(MAX_SIDE, wake)
    }

    /// A loader whose images are at most `max_side` pixels (thumbnails).
    pub fn sized(max_side: u16, wake: impl Fn() + Send + 'static) -> Self {
        let queue: Queue = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let (tx, rx) = mpsc::channel();
        let q = queue.clone();
        std::thread::spawn(move || {
            loop {
                let (idx, path) = {
                    let (lock, cvar) = &*q;
                    let mut pending = lock.lock().unwrap();
                    while pending.is_empty() {
                        pending = cvar.wait(pending).unwrap();
                    }
                    pending.pop().unwrap()
                };
                let image = std::panic::catch_unwind(|| load_sized(&path, max_side))
                    .unwrap_or_else(|_| Err("Could not decode the preview".to_string()));
                if tx.send(Loaded { idx, image }).is_err() {
                    break;
                }
                wake();
            }
        });
        Loader { queue, rx }
    }

    /// Adds one file; the newest is loaded first and only the newest `keep` wait.
    pub fn push(&self, idx: usize, path: PathBuf, keep: usize) {
        let (lock, cvar) = &*self.queue;
        let mut q = lock.lock().unwrap();
        q.push((idx, path));
        if q.len() > keep {
            let extra = q.len() - keep;
            q.drain(..extra);
        }
        cvar.notify_one();
    }

    /// Replaces the waiting list. The last entry is loaded first.
    pub fn request(&self, list: Vec<(usize, PathBuf)>) {
        let (lock, cvar) = &*self.queue;
        *lock.lock().unwrap() = list;
        cvar.notify_one();
    }
}

pub fn load_sized(path: &Path, max_side: u16) -> Result<ColorImage, String> {
    let mut head = [0u8; 2];
    File::open(path)
        .and_then(|mut f| f.read_exact(&mut head))
        .map_err(|e| format!("Cannot read file: {e}"))?;
    if head == [0xFF, 0xD8] {
        let bytes = fs::read(path).map_err(|e| e.to_string())?;
        return decode(&bytes, meta::photo_info(path).orientation, max_side);
    }
    if &head != b"II" && &head != b"MM" {
        return Err("No preview for this file type".to_string());
    }
    let info = meta::photo_info(path);
    let mut jpegs = info.jpegs.clone();
    jpegs.sort_by_key(|j| j.1);
    // Prefer the smallest preview that is still a decent size (Sony: 1616x1080).
    let first = jpegs.iter().position(|j| j.1 >= 100_000).unwrap_or(jpegs.len().saturating_sub(1));
    let order = jpegs[first..].iter().chain(jpegs[..first].iter().rev());
    for &(off, len) in order {
        if len > 80_000_000 {
            continue;
        }
        if let Ok(bytes) = meta::read_range(path, off, len) {
            if let Ok(img) = decode(&bytes, info.orientation, max_side) {
                return Ok(img);
            }
        }
    }
    Err("No embedded preview in this file".to_string())
}

fn decode(bytes: &[u8], orientation: u16, max_side: u16) -> Result<ColorImage, String> {
    let mut d = jpeg_decoder::Decoder::new(bytes);
    d.read_info().map_err(|e| e.to_string())?;
    let info = d.info().ok_or("bad JPEG")?;
    if info.width.max(info.height) > max_side {
        d.scale(max_side, max_side).map_err(|e| e.to_string())?;
    }
    let px = d.decode().map_err(|e| e.to_string())?;
    let info = d.info().ok_or("bad JPEG")?;
    let (w, h) = (info.width as usize, info.height as usize);
    let rgb: Vec<u8> = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => px,
        jpeg_decoder::PixelFormat::L8 => px.iter().flat_map(|&g| [g, g, g]).collect(),
        jpeg_decoder::PixelFormat::CMYK32 => px
            .chunks_exact(4)
            .flat_map(|c| {
                let k = 255 - c[3] as u16;
                [c[0], c[1], c[2]].map(|v| ((255 - v as u16) * k / 255) as u8)
            })
            .collect(),
        jpeg_decoder::PixelFormat::L16 => return Err("16-bit JPEG".to_string()),
    };
    if rgb.len() < w * h * 3 {
        return Err("truncated JPEG".to_string());
    }
    let (w, h, rgb) = orient(w, h, &rgb, orientation);
    Ok(ColorImage::from_rgb([w, h], &rgb))
}

/// Applies the EXIF orientation so portrait shots stand upright.
fn orient(w: usize, h: usize, src: &[u8], o: u16) -> (usize, usize, Vec<u8>) {
    if o <= 1 || o > 8 {
        return (w, h, src[..w * h * 3].to_vec());
    }
    let swap = o >= 5;
    let (ow, oh) = if swap { (h, w) } else { (w, h) };
    let mut out = vec![0u8; ow * oh * 3];
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = match o {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x), // 8
            };
            let s = (sy * w + sx) * 3;
            let d = (y * ow + x) * 3;
            out[d..d + 3].copy_from_slice(&src[s..s + 3]);
        }
    }
    (ow, oh, out)
}
