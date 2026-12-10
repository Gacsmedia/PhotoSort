//! Tray icon that watches for SD cards and opens the import window when one is inserted.

use crate::config::{CardDetect, Config};
use crate::mpv::wide;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use windows_sys::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetErrorMode};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, MSG, SetTimer, TranslateMessage, WM_TIMER};

const DRIVE_REMOVABLE: u32 = 2;
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "PhotoSort";

pub fn is_camera_card(root: &Path) -> bool {
    root.join("DCIM").is_dir() || root.join(r"PRIVATE\M4ROOT").is_dir() || root.join(r"PRIVATE\AVCHD").is_dir()
}

/// Removable drives that look like a camera card.
pub fn card_drives() -> Vec<PathBuf> {
    drives(CardDetect::Camera)
}

/// Removable drives with a card in: camera cards only, or any.
fn drives(detect: CardDetect) -> Vec<PathBuf> {
    // SAFETY: no arguments.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u32)
        .filter(|i| mask & (1 << i) != 0)
        .filter_map(|i| {
            let root = format!("{}:\\", (b'A' + i as u8) as char);
            let w = wide(&root);
            // SAFETY: `w` is a NUL-terminated path that outlives the call.
            if unsafe { GetDriveTypeW(w.as_ptr()) } != DRIVE_REMOVABLE {
                return None;
            }
            let p = PathBuf::from(root);
            let wanted = match detect {
                CardDetect::Camera => is_camera_card(&p),
                CardDetect::AnyRemovable => std::fs::read_dir(&p).is_ok(), // empty card readers fail here
            };
            wanted.then_some(p)
        })
        .collect()
}

fn spawn_import(path: &Path) -> Option<Child> {
    let exe = std::env::current_exe().ok()?;
    Command::new(exe).arg("import").arg(path).spawn().ok()
}

/// Opens an import window for `card`, unless one is already open for it.
fn open(card: &Path, windows: &mut HashMap<PathBuf, Child>) {
    if let Some(child) = windows.get_mut(card)
        && matches!(child.try_wait(), Ok(None))
    {
        return;
    }
    if let Some(child) = spawn_import(card) {
        windows.insert(card.to_path_buf(), child);
    }
}

fn import_now(windows: &mut HashMap<PathBuf, Child>) {
    let mut cards = card_drives();
    if cards.is_empty() {
        cards = drives(Config::load().detect);
    }
    if cards.len() == 1 {
        open(&cards[0], windows);
    } else if let Some(p) = rfd::FileDialog::new().set_title("Choose the card or folder to import").pick_folder() {
        open(&p, windows);
    }
}

fn pick_main_folder() {
    if let Some(p) = rfd::FileDialog::new().set_title("Choose your main photo folder").pick_folder() {
        let mut cfg = Config::load();
        cfg.library_root = p.display().to_string();
        cfg.save();
    }
}

pub fn autostart_enabled() -> bool {
    let (key, value) = (wide(RUN_KEY), wide(RUN_VALUE));
    let mut size = 0u32;
    // SAFETY: `key` and `value` are NUL-terminated and outlive the call; with a null buffer only `size` is written.
    unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), &mut size)
            == 0
    }
}

pub fn set_autostart(on: bool) -> bool {
    let (key, value) = (wide(RUN_KEY), wide(RUN_VALUE));
    // SAFETY: `key`, `value` and `data` are NUL-terminated and outlive the calls; the size passed is `data`'s size in bytes.
    unsafe {
        if on {
            let Ok(exe) = std::env::current_exe() else { return false };
            let data = wide(&format!("\"{}\" --autostart", exe.display()));
            RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32) == 0
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) == 0
        }
    }
}

pub fn run(autostart: bool) {
    // SAFETY: no pointers; sets a per-process flag.
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS) }; // no "insert a disk" popups for empty readers
    let name = wide("Local\\PhotoSortTray");
    // SAFETY: `name` is NUL-terminated and outlives the call. The handle is kept for the life of the process on purpose.
    let _mutex = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    // SAFETY: no arguments; read right after CreateMutexW, before any other system call.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // Already in the tray: started again by hand, so open the card that is in.
        let mut windows = HashMap::new();
        import_now(&mut windows);
        return;
    }

    let menu = Menu::new();
    let import = MenuItem::new("Import from card…", true, None);
    let folder = MenuItem::new("Choose main folder…", true, None);
    let detect = CheckMenuItem::new("Open when a card is inserted", true, Config::load().auto_open, None);
    let startup = CheckMenuItem::new("Start with Windows", true, autostart_enabled(), None);
    let quit = MenuItem::new("Quit PhotoSort", true, None);
    let _ = menu.append_items(&[
        &import,
        &PredefinedMenuItem::separator(),
        &folder,
        &detect,
        &startup,
        &PredefinedMenuItem::separator(),
        &quit,
    ]);
    let icon = Icon::from_rgba(crate::icon_rgba(32), 32, 32).expect("tray icon image");
    let _tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("PhotoSort: insert an SD card to import")
        .with_icon(icon)
        .with_menu_on_left_click(false)
        .build()
        .expect("tray icon");

    let mut windows: HashMap<PathBuf, Child> = HashMap::new();
    let mut known = drives(Config::load().detect);
    if !autostart {
        for card in &known {
            open(card, &mut windows);
        }
    }

    // SAFETY: a thread timer without a window or callback: it only posts WM_TIMER to this thread's queue.
    unsafe { SetTimer(std::ptr::null_mut(), 0, 500, None) };
    let mut ticks = 0u32;
    // SAFETY: MSG is plain data (integers and pointers); all-zero is a valid value.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    // SAFETY: `msg` is a valid MSG to write to; the two calls below get the message it just filled in.
    while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
        // SAFETY: `msg` was just filled in by GetMessageW.
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == import.id() {
                import_now(&mut windows);
            } else if ev.id == folder.id() {
                pick_main_folder();
            } else if ev.id == detect.id() {
                let mut cfg = Config::load();
                cfg.auto_open = detect.is_checked();
                cfg.save();
            } else if ev.id == startup.id() {
                let wanted = startup.is_checked();
                if !set_autostart(wanted) {
                    startup.set_checked(!wanted);
                }
            } else if ev.id == quit.id() {
                return;
            }
        }
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                import_now(&mut windows);
            }
        }
        if msg.message == WM_TIMER {
            ticks += 1;
            if ticks.is_multiple_of(3) {
                let cfg = Config::load(); // the Settings tab can change these
                let now = drives(cfg.detect);
                if now.iter().any(|c| !known.contains(c)) && cfg.auto_open {
                    for card in &now {
                        if !known.contains(card) {
                            open(card, &mut windows);
                        }
                    }
                }
                // the Settings tab can change this too
                if ticks.is_multiple_of(6) {
                    startup.set_checked(autostart_enabled());
                    detect.set_checked(cfg.auto_open);
                }
                known = now;
                windows.retain(|_, child| matches!(child.try_wait(), Ok(None)));
            }
        }
    }
}
