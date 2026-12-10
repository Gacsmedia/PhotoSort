//! Windows helpers shared by PhotoSort and its setup program: running copies of PhotoSort,
//! known folders, shortcuts and the entry in Settings > Apps.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW,
    TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_UserProgramFiles, SHGetKnownFolderPath};
use windows_sys::core::GUID;

/// PhotoSort's entry in Settings > Apps.
pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\PhotoSort";
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Written by setup next to photosort.exe: the files it installed, for uninstalling.
pub const FILE_LIST: &str = "installed-files.txt";
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A running program: its process id and the full path of its exe.
pub struct Running {
    pub pid: u32,
    pub exe: PathBuf,
}

/// Running programs named `name` (like "photosort.exe"), this one left out.
pub fn running(name: &str) -> Vec<Running> {
    let me = std::process::id();
    let mut out = Vec::new();
    // SAFETY: the snapshot handle is checked, used only here and closed. PROCESSENTRY32W is plain data, so
    // all-zero is valid, and dwSize is set as the API requires. szExeFile is read only up to its NUL.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snap, &mut e) != 0;
        while more {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            if e.th32ProcessID != me
                && String::from_utf16_lossy(&e.szExeFile[..len]).eq_ignore_ascii_case(name)
                && let Some(exe) = exe_path(e.th32ProcessID)
            {
                out.push(Running { pid: e.th32ProcessID, exe });
            }
            more = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    out
}

fn exe_path(pid: u32) -> Option<PathBuf> {
    // SAFETY: the handle is checked and closed. `len` starts as the size of `buf` and comes back as the
    // number of characters written, so the slice stays inside `buf`.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(h);
        ok.then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }
}

/// Ends a program and waits up to 3 seconds for it to be gone.
pub fn end(pid: u32) -> bool {
    // SAFETY: the handle is checked, used only here and closed.
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return false;
        }
        let ok = TerminateProcess(h, 0) != 0;
        WaitForSingleObject(h, 3000);
        CloseHandle(h);
        ok
    }
}

/// Running PhotoSort windows and tray icons (from any folder), and the video players they started.
pub fn photosort_running() -> Vec<Running> {
    let mut v = running("photosort.exe");
    v.extend(running("mpv.exe").into_iter().filter(|p| is_photosort_mpv(&p.exe)));
    v
}

/// mpv.exe in an "mpv" folder next to a photosort.exe.
fn is_photosort_mpv(exe: &Path) -> bool {
    exe.parent()
        .filter(|d| d.file_name().is_some_and(|n| n.eq_ignore_ascii_case("mpv")))
        .and_then(Path::parent)
        .is_some_and(|d| d.join("photosort.exe").exists())
}

/// Closes every running PhotoSort window, its tray icon and its video players.
pub fn close_photosort() {
    for p in photosort_running() {
        end(p.pid);
    }
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: on success `p` is a NUL-terminated string from the system: it is read up to the NUL, copied,
    // and freed with CoTaskMemFree as the API requires. It is not used after that.
    unsafe {
        let mut p: *mut u16 = std::ptr::null_mut();
        if SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut p) != 0 || p.is_null() {
            return None;
        }
        let len = (0..).take_while(|&i| *p.add(i) != 0).count();
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
        CoTaskMemFree(p as *const _);
        Some(PathBuf::from(s))
    }
}

/// %LOCALAPPDATA%\Programs: programs installed for one user.
pub fn user_programs() -> Option<PathBuf> {
    known_folder(&FOLDERID_UserProgramFiles)
}

pub fn start_menu_link() -> Option<PathBuf> {
    known_folder(&FOLDERID_Programs).map(|d| d.join("PhotoSort.lnk"))
}

pub fn desktop_link() -> Option<PathBuf> {
    known_folder(&FOLDERID_Desktop).map(|d| d.join("PhotoSort.lnk"))
}

/// Makes a shortcut to `target`, with Windows' own shortcut maker (through PowerShell).
pub fn make_shortcut(link: &Path, target: &Path) -> bool {
    let q = |p: &Path| p.display().to_string().replace('\'', "''");
    let script = format!(
        "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}');$s.TargetPath='{}';$s.WorkingDirectory='{}';\
         $s.IconLocation='{},0';$s.Description='Imports photos and videos from camera cards';$s.Save()",
        q(link),
        q(target),
        q(target.parent().unwrap_or(target)),
        q(target)
    );
    Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .is_ok_and(|s| s.success())
}

pub fn set_string(key: &str, name: &str, value: &str) -> bool {
    let (k, n, v) = (wide(key), wide(name), wide(value));
    // SAFETY: `k`, `n` and `v` are NUL-terminated and outlive the call; the size is `v`'s size in bytes.
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_SZ, v.as_ptr().cast(), (v.len() * 2) as u32) == 0 }
}

pub fn set_dword(key: &str, name: &str, value: u32) -> bool {
    let (k, n) = (wide(key), wide(name));
    // SAFETY: `k` and `n` are NUL-terminated; `value` is a u32 that outlives the call and 4 is its size.
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_DWORD, (&value as *const u32).cast(), 4) == 0 }
}

pub fn get_string(key: &str, name: &str) -> Option<String> {
    let (k, n) = (wide(key), wide(name));
    let mut buf = vec![0u16; 2048];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: `size` is the size of `buf` in bytes, so the system writes inside it (a longer value fails with
    // "more data"); RRF_RT_REG_SZ makes sure that what comes back is NUL-terminated.
    let ok = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
            == 0
    };
    ok.then(|| {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    })
}

pub fn delete_value(key: &str, name: &str) -> bool {
    let (k, n) = (wide(key), wide(name));
    // SAFETY: `k` and `n` are NUL-terminated and outlive the call.
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr()) == 0 }
}

pub fn delete_key(key: &str) -> bool {
    let k = wide(key);
    // SAFETY: `k` is NUL-terminated and outlives the call.
    unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, k.as_ptr()) == 0 }
}
