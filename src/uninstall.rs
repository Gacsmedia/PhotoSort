//! `photosort uninstall`, started from Settings > Apps: removes what PhotoSort Setup put on
//! the computer. Photos, folders and anything else in the install folder stay.

use crate::winsys::{self, wide};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_DEFBUTTON2, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MessageBoxW,
};

fn message(text: &str, style: u32) -> i32 {
    let (t, c) = (wide(text), wide("Remove PhotoSort"));
    // SAFETY: `t` and `c` are NUL-terminated and outlive the call; no owner window.
    unsafe { MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), style) }
}

pub fn run() {
    let Ok(exe) = std::env::current_exe() else { return };
    let Some(dir) = exe.parent().map(Path::to_path_buf) else { return };
    let list = dir.join(winsys::FILE_LIST);
    let Ok(files) = std::fs::read_to_string(&list) else {
        message("This copy of PhotoSort was not installed by PhotoSort Setup, so there is nothing to remove.", MB_OK | MB_ICONINFORMATION);
        return;
    };
    if message("Remove PhotoSort from this computer?\n\nYour photos and folders are not touched.", MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    winsys::close_photosort();
    winsys::delete_value(winsys::RUN_KEY, "PhotoSort");
    winsys::delete_key(winsys::UNINSTALL_KEY);
    for link in [winsys::start_menu_link(), winsys::desktop_link()].into_iter().flatten() {
        let _ = std::fs::remove_file(link);
    }
    let settings = crate::config::app_dir();
    if settings.exists()
        && message(
            "Also delete PhotoSort's settings and its list of imported files?\n\nKeep them if you may install PhotoSort again.",
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
        ) == IDYES
    {
        let _ = std::fs::remove_dir_all(settings);
    }

    // Only the files setup installed; folders go when they are empty.
    let mut folders: Vec<PathBuf> = Vec::new();
    for rel in files.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if rel.contains("..") || Path::new(rel).is_absolute() {
            continue;
        }
        let path = dir.join(rel);
        if path != exe {
            let _ = std::fs::remove_file(&path);
        }
        let mut parent = path.parent();
        while let Some(p) = parent.filter(|p| *p != dir) {
            if !folders.iter().any(|f| f == p) {
                folders.push(p.to_path_buf());
            }
            parent = p.parent();
        }
    }
    let _ = std::fs::remove_file(&list);
    folders.sort_by_key(|f| std::cmp::Reverse(f.components().count()));
    for f in folders {
        let _ = std::fs::remove_dir(f);
    }
    message("PhotoSort was removed.", MB_OK | MB_ICONINFORMATION);
    // This program and its folder go once it has closed.
    let cmd = format!("ping -n 3 127.0.0.1 >nul & del /f /q \"{}\" & rmdir \"{}\"", exe.display(), dir.display());
    let _ = Command::new("cmd.exe").raw_arg(format!("/s /c \"{cmd}\"")).creation_flags(winsys::CREATE_NO_WINDOW).spawn();
}
