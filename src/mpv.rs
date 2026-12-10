//! Video preview: one mpv process drawing into a child window of the app,
//! driven through mpv's JSON IPC named pipe. The play bar itself is drawn by the app.

use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;
use windows_sys::Win32::Graphics::Gdi::{
    BLACK_BRUSH, CombineRgn, CreateRectRgn, DeleteObject, GetStockObject, HBRUSH, RGN_DIFF, SetWindowRgn,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos,
    ShowWindow, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const POLL: Duration = Duration::from_millis(200);

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// mpv.exe next to the program (mpv\mpv.exe), or on PATH.
pub fn find_mpv() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    [dir.join("mpv").join("mpv.exe"), dir.join("mpv.exe")].into_iter().find(|p| p.exists()).or_else(|| {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path).map(|d| d.join("mpv.exe")).find(|p| p.exists())
    })
}

/// Playback position as last reported by mpv.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct PlayState {
    pub pos: f64,
    pub duration: f64,
    pub paused: bool,
    pub muted: bool,
}

pub struct Mpv {
    hwnd: isize,
    process: Child,
    commands: Sender<Vec<Value>>,
    state: Arc<Mutex<PlayState>>,
    rect: [i32; 4],
    visible: bool,
    /// A part of the video window left out, so egui drawn there (the volume popup) shows.
    hole: Option<[i32; 4]>,
}

fn create_child(parent: isize) -> Result<isize, String> {
    static REGISTER: Once = Once::new();
    let class = wide("PhotoSortVideo");
    // SAFETY: plain Win32 window calls on the UI thread. `class` (NUL-terminated) and `wc` outlive the calls that
    // read them; `parent` is the app window's handle from eframe; `hwnd` is checked before it is used.
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        REGISTER.call_once(|| {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(DefWindowProcW),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: std::ptr::null_mut(),
                hCursor: std::ptr::null_mut(),
                hbrBackground: GetStockObject(BLACK_BRUSH) as HBRUSH,
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
                hIconSm: std::ptr::null_mut(),
            };
            RegisterClassExW(&wc);
        });
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            std::ptr::null(),
            WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            0,
            0,
            16,
            16,
            parent as _,
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return Err("Could not create the video area".to_string());
        }
        // Disabled: mouse clicks on the video go to the app (click = play/pause),
        // and keyboard focus stays in the app.
        EnableWindow(hwnd, 0);
        Ok(hwnd as isize)
    }
}

impl Mpv {
    pub fn start(parent: isize, wake: impl Fn() + Send + 'static) -> Result<Self, String> {
        let exe = find_mpv().ok_or("mpv.exe not found. Put it in an \"mpv\" folder next to photosort.exe, or on your PATH.")?;
        let hwnd = create_child(parent)?;
        let pipe = format!(r"\\.\pipe\photosort-mpv-{}", std::process::id());
        let process = Command::new(exe)
            .args([
                format!("--wid={hwnd}"),
                format!("--input-ipc-server={pipe}"),
                "--idle=yes".into(),
                "--force-window=yes".into(),
                "--keep-open=yes".into(),
                "--osc=no".into(),
                "--osd-level=0".into(),
                "--input-default-bindings=no".into(),
                "--input-vo-keyboard=no".into(),
                "--input-cursor=no".into(),
                "--cursor-autohide=no".into(),
                "--hwdec=auto-safe".into(),
                // Fewer decoder threads and a small read-ahead keep RAM use moderate
                // for 4K 10-bit footage; still real-time on a modern CPU.
                "--vd-lavc-threads=6".into(),
                "--demuxer-max-bytes=48MiB".into(),
                "--demuxer-max-back-bytes=8MiB".into(),
                "--no-terminal".into(),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| {
                // SAFETY: `hwnd` was created above on this thread and is not used again.
                unsafe { DestroyWindow(hwnd as _) };
                format!("Could not start mpv: {e}")
            })?;
        let (commands, rx) = mpsc::channel::<Vec<Value>>();
        let state = Arc::new(Mutex::new(PlayState::default()));
        let shared = state.clone();
        std::thread::spawn(move || {
            let Some(conn) = connect(&pipe) else { return };
            let Ok(clone) = conn.try_clone() else { return };
            let mut ipc = Ipc { writer: conn, reader: BufReader::new(clone), id: 0 };
            loop {
                match rx.recv_timeout(POLL) {
                    Ok(cmd) => {
                        if ipc.request(cmd).is_err() {
                            return;
                        }
                        continue; // run queued commands before polling again
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                let mut get = |name: &str| ipc.request(vec![json!("get_property"), json!(name)]);
                let (Ok(pos), Ok(dur), Ok(paused), Ok(muted)) = (get("time-pos"), get("duration"), get("pause"), get("mute")) else {
                    return; // mpv is gone
                };
                let new = PlayState {
                    pos: pos.and_then(|v| v.as_f64()).unwrap_or(0.0),
                    duration: dur.and_then(|v| v.as_f64()).unwrap_or(0.0),
                    paused: paused.and_then(|v| v.as_bool()).unwrap_or(true),
                    muted: muted.and_then(|v| v.as_bool()).unwrap_or(false),
                };
                let changed = {
                    let mut s = shared.lock().unwrap();
                    let changed = *s != new;
                    *s = new;
                    changed
                };
                if changed {
                    wake();
                }
            }
        });
        Ok(Mpv { hwnd, process, commands, state, rect: [0; 4], visible: false, hole: None })
    }

    fn send(&self, cmd: Vec<Value>) {
        let _ = self.commands.send(cmd);
    }

    pub fn state(&self) -> PlayState {
        *self.state.lock().unwrap()
    }

    /// Opens a video; `paused` shows its first frame, `muted` starts it without sound.
    pub fn play(&self, path: &Path, paused: bool, muted: bool, volume: u8) {
        *self.state.lock().unwrap() = PlayState { paused, muted, ..PlayState::default() };
        self.set_volume(volume);
        self.send(vec![json!("set_property"), json!("mute"), json!(muted)]);
        self.send(vec![json!("loadfile"), json!(path.to_string_lossy()), json!("replace")]);
        self.send(vec![json!("set_property"), json!("pause"), json!(paused)]);
    }

    pub fn stop(&self) {
        self.send(vec![json!("stop")]);
    }

    pub fn toggle_pause(&self) {
        let mut s = self.state.lock().unwrap();
        s.paused = !s.paused;
        self.send(vec![json!("set_property"), json!("pause"), json!(s.paused)]);
    }

    /// 0-100.
    pub fn set_volume(&self, volume: u8) {
        self.send(vec![json!("set_property"), json!("volume"), json!(volume.min(100))]);
    }

    pub fn toggle_mute(&self) {
        let mut s = self.state.lock().unwrap();
        s.muted = !s.muted;
        self.send(vec![json!("set_property"), json!("mute"), json!(s.muted)]);
    }

    /// `exact` = frame-accurate (on release); otherwise fast keyframe seek (while dragging).
    pub fn seek(&self, seconds: f64, exact: bool) {
        self.state.lock().unwrap().pos = seconds;
        let mode = if exact { "absolute+exact" } else { "absolute+keyframes" };
        self.send(vec![json!("seek"), json!(seconds), json!(mode)]);
    }

    /// Shows the video area at `rect` (physical pixels, client coordinates) or hides it.
    pub fn place(&mut self, rect: Option<[i32; 4]>) {
        match rect {
            Some(r) if r != self.rect || !self.visible => {
                if self.hole.take().is_some() {
                    // SAFETY: `self.hwnd` is the child window this struct owns; a null region removes the cut-out.
                    unsafe { SetWindowRgn(self.hwnd as _, std::ptr::null_mut(), 0) };
                }
                // SAFETY: `self.hwnd` is the child window this struct owns; no pointers besides the null "insert after".
                unsafe {
                    SetWindowPos(
                        self.hwnd as _,
                        std::ptr::null_mut(),
                        r[0],
                        r[1],
                        r[2].max(1),
                        r[3].max(1),
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
                self.rect = r;
                self.visible = true;
            }
            None if self.visible => {
                // SAFETY: `self.hwnd` is the child window this struct owns.
                unsafe { ShowWindow(self.hwnd as _, SW_HIDE) };
                self.visible = false;
            }
            _ => {}
        }
    }
}

impl Mpv {
    /// Leaves out `hole` (x0, y0, x1, y1 in physical pixels, from the video's top left)
    /// from the video window, or shows all of it again.
    pub fn cut(&mut self, hole: Option<[i32; 4]>) {
        if hole == self.hole {
            return;
        }
        self.hole = hole;
        // SAFETY: the two regions are created here; `cut` is deleted after use and `all` is handed to the window,
        // which owns it from then on (so it is not deleted here).
        unsafe {
            match hole {
                Some([x0, y0, x1, y1]) => {
                    let all = CreateRectRgn(0, 0, self.rect[2].max(1), self.rect[3].max(1));
                    let cut = CreateRectRgn(x0, y0, x1, y1);
                    CombineRgn(all, all, cut, RGN_DIFF);
                    DeleteObject(cut);
                    SetWindowRgn(self.hwnd as _, all, 1); // the window owns the region from here on
                }
                None => {
                    SetWindowRgn(self.hwnd as _, std::ptr::null_mut(), 1);
                }
            }
        }
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        let _ = self.process.kill();
        // SAFETY: `self.hwnd` was created by `create_child` on the UI thread, where the struct is also dropped; nothing uses it afterwards.
        unsafe { DestroyWindow(self.hwnd as _) };
    }
}

fn connect(pipe: &str) -> Option<File> {
    for _ in 0..80 {
        if let Ok(f) = OpenOptions::new().read(true).write(true).open(pipe) {
            return Some(f);
        }
        std::thread::sleep(Duration::from_millis(100)); // mpv still starting
    }
    None
}

/// One request at a time: write, then read until the matching reply. Events that arrive
/// in between are read and dropped, so nothing piles up in the pipe.
struct Ipc {
    writer: File,
    reader: BufReader<File>,
    id: u64,
}

impl Ipc {
    /// Ok(Some(data)) on success, Ok(None) if mpv answered with an error, Err if the pipe broke.
    fn request(&mut self, cmd: Vec<Value>) -> Result<Option<Value>, ()> {
        self.id += 1;
        let line = json!({ "command": cmd, "request_id": self.id }).to_string() + "\n";
        self.writer.write_all(line.as_bytes()).map_err(|_| ())?;
        let mut buf = String::new();
        loop {
            buf.clear();
            if self.reader.read_line(&mut buf).map_err(|_| ())? == 0 {
                return Err(());
            }
            let Ok(v) = serde_json::from_str::<Value>(&buf) else { continue };
            if v.get("request_id").and_then(Value::as_u64) == Some(self.id) {
                let ok = v.get("error").and_then(Value::as_str) == Some("success");
                return Ok(if ok { v.get("data").cloned() } else { None });
            }
        }
    }
}
