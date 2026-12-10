//! PhotoSort: copies photos and videos from camera cards into
//! <main folder>\YEAR\MM.DD.YYYY Project\PHOTOS|VIDEOS\Brand-P-0001.ARW
//!
//!   photosort                 tray icon; opens the import window when a card is inserted
//!   photosort import [path]   import window for a card or folder
//!   photosort plan <path>     prints how the files would be grouped (no copying)
//!   photosort uninstall       removes a copy installed by PhotoSort Setup
#![windows_subsystem = "windows"]

mod config;
mod copy;
mod gui;
mod library;
mod meta;
mod mpv;
mod preview;
mod scan;
mod theme;
mod tray;
mod uninstall;
#[expect(dead_code, reason = "shared with the setup program, which uses the rest")]
mod winsys;

use std::path::{Path, PathBuf};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("import") => {
            let source = args
                .get(1)
                .map(PathBuf::from)
                .or_else(|| tray::card_drives().into_iter().next())
                .or_else(|| rfd::FileDialog::new().set_title("Choose the card or folder to import").pick_folder());
            if let Some(src) = source {
                let _ = gui::run(src);
            }
        }
        Some("plan") => print_plan(args.get(1).map(String::as_str)),
        Some("uninstall") => uninstall::run(),
        Some("--autostart") => tray::run(true),
        _ => tray::run(false),
    }
}

fn print_plan(path: Option<&str>) {
    // SAFETY: no pointers; AttachConsole only fails (ignored) when there is no parent console.
    unsafe { windows_sys::Win32::System::Console::AttachConsole(u32::MAX) };
    let Some(path) = path else {
        println!("usage: photosort plan <card or folder>");
        return;
    };
    let started = std::time::Instant::now();
    let items = scan::scan(Path::new(path), &|_| {});
    let cfg = config::Config::load();
    let imported = config::load_imported();
    println!("{} shots read in {:.2?}", items.len(), started.elapsed());
    for (n, g) in scan::group_by_day(&items, cfg.gap_hours).iter().enumerate() {
        let list: Vec<&scan::Item> = g.items.iter().map(|&i| &items[i]).collect();
        let photos = list.iter().filter(|i| i.kind == scan::Kind::Photo).count();
        let already = list.iter().filter(|i| imported.contains_key(&i.key)).count();
        let bytes: u64 = list.iter().map(|i| i.size).sum();
        println!(
            "Project {}: {}  {} photos, {} videos, {}, {} already imported  ({} .. {})",
            n + 1,
            copy::format_date(g.date, &cfg),
            photos,
            list.len() - photos,
            gui::fmt_size(bytes),
            already,
            list[0].time,
            list[list.len() - 1].time
        );
    }
}

/// App icon (32 or 64 px, RGBA), drawn by assets/make_icon.py.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    match size {
        32 => include_bytes!("../assets/icon-32.rgba").to_vec(),
        _ => include_bytes!("../assets/icon-64.rgba").to_vec(),
    }
}
