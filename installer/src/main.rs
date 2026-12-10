//! PhotoSort Setup: installs PhotoSort for the current Windows account (no administrator
//! rights needed) into %LOCALAPPDATA%\Programs\PhotoSort, with a Start menu shortcut and an
//! entry in Settings > Apps to remove it. A desktop shortcut and starting with Windows are
//! optional. PhotoSort and the mpv video player are packed inside this program by build.rs.
//!
//!   photosort-setup                 the setup window
//!   photosort-setup --extract DIR   only unpacks the files into DIR (for testing)
#![windows_subsystem = "windows"]

#[expect(dead_code, reason = "shared with PhotoSort, which uses the rest")]
#[path = "../../src/theme.rs"]
mod theme;
#[expect(dead_code, reason = "shared with PhotoSort, which uses the rest")]
#[path = "../../src/winsys.rs"]
mod winsys;

use eframe::egui::{self, Align, Layout, RichText, TextEdit, TextureOptions, ViewportCommand, vec2};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use theme::{BAD, MUTED, WARN};

static PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));
const VERSION: &str = env!("CARGO_PKG_VERSION");
const WEBSITE: &str = "https://github.com/Gacsmedia/PhotoSort";

/// One file packed into this program (the format is described in build.rs).
struct Packed {
    name: &'static str,
    size: u64,
    data: &'static [u8],
}

fn packed() -> Result<Vec<Packed>, String> {
    parse(PAYLOAD).ok_or_else(|| "This setup file is damaged. Download it again.".to_string())
}

/// The files in a payload. None when it is cut short or is not a payload: a damaged download
/// must end in a message, not in a setup window that stops responding.
fn parse(payload: &'static [u8]) -> Option<Vec<Packed>> {
    let mut rest = payload.strip_prefix(b"PSPK")?;
    let mut take = |n: usize| -> Option<&'static [u8]> {
        let (head, tail) = rest.split_at_checked(n)?;
        rest = tail;
        Some(head)
    };
    let count = u32::from_le_bytes(take(4)?.try_into().ok()?);
    let mut files = Vec::new();
    for _ in 0..count {
        let n = u16::from_le_bytes(take(2)?.try_into().ok()?) as usize;
        let name = std::str::from_utf8(take(n)?).ok()?;
        let size = u64::from_le_bytes(take(8)?.try_into().ok()?);
        let len = usize::try_from(u64::from_le_bytes(take(8)?.try_into().ok()?)).ok()?;
        files.push(Packed { name, size, data: take(len)? });
    }
    Some(files)
}

/// A file that was just in use can stay locked for a moment after its program has closed.
fn write(path: &Path, data: &[u8]) -> Result<(), String> {
    let mut error = String::new();
    for _ in 0..10 {
        match std::fs::write(path, data) {
            Ok(()) => return Ok(()),
            Err(e) => error = e.to_string(),
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    Err(format!("{}: {error}", path.display()))
}

/// Writes PhotoSort's files into `dir`, and the list of them that uninstalling goes by.
fn unpack(dir: &Path, progress: &dyn Fn(f32, &str)) -> Result<(), String> {
    let files = packed()?;
    let total = files.iter().map(|f| f.size).sum::<u64>().max(1);
    let mut done = 0;
    let mut names = String::new();
    for f in &files {
        progress(done as f32 / total as f32, f.name);
        let data = miniz_oxide::inflate::decompress_to_vec(f.data)
            .map_err(|_| format!("{} is damaged in this setup file. Download it again.", f.name))?;
        let name = f.name.replace('/', "\\");
        let path = dir.join(&name);
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        write(&path, &data)?;
        names.push_str(&name);
        names.push('\n');
        done += f.size;
    }
    write(&dir.join(winsys::FILE_LIST), names.as_bytes())?;
    progress(1.0, "");
    Ok(())
}

struct Options {
    dir: PathBuf,
    autostart: bool,
    desktop: bool,
}

fn install(o: &Options, progress: &dyn Fn(f32, &str)) -> Result<(), String> {
    progress(0.0, "Closing PhotoSort");
    winsys::close_photosort();
    unpack(&o.dir, progress)?;
    let exe = o.dir.join("photosort.exe");
    let exe_text = exe.display().to_string();
    let key = winsys::UNINSTALL_KEY;
    let kb = packed()?.iter().map(|f| f.size).sum::<u64>() / 1024;
    let listed = winsys::set_string(key, "DisplayName", "PhotoSort")
        && winsys::set_string(key, "DisplayVersion", VERSION)
        && winsys::set_string(key, "DisplayIcon", &format!("{exe_text},0"))
        && winsys::set_string(key, "InstallLocation", &o.dir.display().to_string())
        && winsys::set_string(key, "UninstallString", &format!("\"{exe_text}\" uninstall"))
        && winsys::set_string(key, "URLInfoAbout", WEBSITE)
        && winsys::set_dword(key, "EstimatedSize", kb as u32)
        && winsys::set_dword(key, "NoModify", 1)
        && winsys::set_dword(key, "NoRepair", 1);
    if !listed {
        return Err("PhotoSort's files are in place, but it could not be added to the list of installed apps.".to_string());
    }
    if o.autostart {
        winsys::set_string(winsys::RUN_KEY, "PhotoSort", &format!("\"{exe_text}\" --autostart"));
    } else {
        winsys::delete_value(winsys::RUN_KEY, "PhotoSort");
    }
    if let Some(link) = winsys::start_menu_link() {
        winsys::make_shortcut(&link, &exe);
    }
    if let Some(link) = winsys::desktop_link() {
        if o.desktop {
            winsys::make_shortcut(&link, &exe);
        } else {
            let _ = std::fs::remove_file(link);
        }
    }
    Ok(())
}

enum Step {
    Choose,
    Working,
    Done,
    Failed(String),
}

#[derive(Default)]
struct Job {
    fraction: f32,
    file: String,
    result: Option<Result<(), String>>,
}

struct Setup {
    logo: egui::TextureHandle,
    dir: String,
    autostart: bool,
    desktop: bool,
    /// PhotoSort is installed already: this run updates it.
    update: bool,
    /// PhotoSort is open now; looked up once a second.
    running: bool,
    looked: Instant,
    job: Arc<Mutex<Job>>,
    step: Step,
}

impl Setup {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install(&cc.egui_ctx);
        let logo = cc.egui_ctx.load_texture(
            "logo",
            egui::ColorImage::from_rgba_unmultiplied([64, 64], include_bytes!("../../assets/icon-64.rgba")),
            TextureOptions::LINEAR,
        );
        let installed = winsys::get_string(winsys::UNINSTALL_KEY, "InstallLocation").filter(|d| !d.trim().is_empty());
        let update = installed.is_some();
        let dir = installed.map(PathBuf::from).unwrap_or_else(|| {
            winsys::user_programs()
                .unwrap_or_else(|| PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Programs"))
                .join("PhotoSort")
        });
        Setup {
            logo,
            dir: dir.display().to_string(),
            autostart: !update || winsys::get_string(winsys::RUN_KEY, "PhotoSort").is_some(),
            desktop: update && winsys::desktop_link().is_some_and(|l| l.exists()),
            update,
            running: !winsys::photosort_running().is_empty(),
            looked: Instant::now(),
            job: Arc::default(),
            step: Step::Choose,
        }
    }

    fn start(&mut self, ctx: &egui::Context) {
        let options = Options { dir: PathBuf::from(self.dir.trim()), autostart: self.autostart, desktop: self.desktop };
        self.job = Arc::default();
        self.step = Step::Working;
        let (job, ctx) = (self.job.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = install(&options, &|fraction, file| {
                let mut j = job.lock().unwrap();
                j.fraction = fraction;
                j.file = file.to_string();
                ctx.request_repaint();
            });
            job.lock().unwrap().result = Some(result);
            ctx.request_repaint();
        });
    }

    fn choose(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Install to").font(theme::semibold(13.5)));
        ui.horizontal(|ui| {
            let w = ui.available_width() - 100.0;
            ui.add(TextEdit::singleline(&mut self.dir).desired_width(w));
            if ui.button("Change…").clicked()
                && let Some(p) = rfd::FileDialog::new().set_title("Choose where to install PhotoSort").pick_folder()
            {
                // its own folder, never loose files in a folder that holds other things
                let named = p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("PhotoSort"));
                self.dir = if named { p } else { p.join("PhotoSort") }.display().to_string();
            }
        });
        ui.label(RichText::new("Installed for your Windows account only, so no administrator rights are needed.").small().color(MUTED));
        ui.add_space(16.0);
        ui.checkbox(&mut self.autostart, "Start with Windows, so PhotoSort opens when you insert a card");
        ui.checkbox(&mut self.desktop, "Add a shortcut to the desktop");
        ui.add_space(4.0);
        ui.label(
            RichText::new("PhotoSort is added to the Start menu. To remove it later, use Settings > Apps in Windows.").small().color(MUTED),
        );
        if self.running {
            ui.add_space(12.0);
            ui.label(RichText::new("PhotoSort is open. Setup closes it first, so let a running import finish.").color(WARN));
        }
    }
}

impl eframe::App for Setup {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(result) = self.job.lock().unwrap().result.take() {
            self.step = match result {
                Ok(()) => Step::Done,
                Err(e) => Step::Failed(e),
            };
        }
        match self.step {
            Step::Choose => {
                if self.looked.elapsed() >= Duration::from_secs(1) {
                    self.running = !winsys::photosort_running().is_empty();
                    self.looked = Instant::now();
                }
                ctx.request_repaint_after(Duration::from_secs(1));
            }
            // closing now would leave half of the files
            Step::Working if ctx.input(|i| i.viewport().close_requested()) => {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
            _ => {}
        }
        let (mut start, mut close, mut open) = (false, false, false);
        let frame = egui::Frame::NONE.fill(theme::BG).inner_margin(egui::Margin::same(28));
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::Image::new((self.logo.id(), vec2(44.0, 44.0))));
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new("PhotoSort").font(theme::semibold(22.0)));
                    ui.label(
                        RichText::new(format!("Version {VERSION}. Imports photos and videos from camera cards into project folders."))
                            .color(MUTED),
                    );
                });
            });
            ui.add_space(24.0);
            let primary: Option<&str> = match &self.step {
                Step::Choose => {
                    self.choose(ui);
                    Some(if self.update { "Update" } else { "Install" })
                }
                Step::Working => {
                    let (fraction, file) = {
                        let j = self.job.lock().unwrap();
                        (j.fraction, j.file.clone())
                    };
                    let title = if self.update { "Updating PhotoSort" } else { "Installing PhotoSort" };
                    ui.label(RichText::new(title).font(theme::semibold(15.0)));
                    ui.add_space(10.0);
                    theme::progress(ui, fraction);
                    ui.add_space(6.0);
                    ui.label(RichText::new(file).small().color(MUTED));
                    None
                }
                Step::Done => {
                    let title = if self.update { "PhotoSort is updated" } else { "PhotoSort is installed" };
                    ui.label(RichText::new(title).font(theme::semibold(15.0)));
                    ui.add_space(8.0);
                    ui.label(
                        "Find it in the Start menu. Its icon sits in the taskbar tray and opens the import window when you insert a card.",
                    );
                    Some("Open PhotoSort")
                }
                Step::Failed(error) => {
                    ui.label(RichText::new("Setup could not finish").font(theme::semibold(15.0)));
                    ui.add_space(8.0);
                    ui.label(RichText::new(error).color(BAD));
                    Some("Try again")
                }
            };
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), Layout::right_to_left(Align::Center), |ui| {
                    if let Some(label) = primary {
                        let ready = !matches!(self.step, Step::Choose) || Path::new(self.dir.trim()).is_absolute();
                        if ui.add_enabled(ready, theme::primary(label)).clicked() {
                            match self.step {
                                Step::Done => open = true,
                                _ => start = true,
                            }
                        }
                        let other = if matches!(self.step, Step::Choose) { "Cancel" } else { "Close" };
                        if ui.add(theme::quiet(other)).clicked() {
                            close = true;
                        }
                    }
                });
            });
        });
        if start {
            self.start(&ctx);
        }
        if open {
            let _ = std::process::Command::new(Path::new(self.dir.trim()).join("photosort.exe")).spawn();
        }
        if open || close {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--extract") {
        let ok = args.get(1).is_some_and(|dir| unpack(Path::new(dir), &|_, _| {}).is_ok());
        std::process::exit(if ok { 0 } else { 1 });
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("PhotoSort Setup")
            .with_inner_size([640.0, 430.0])
            .with_resizable(false)
            .with_maximize_button(false)
            .with_icon(egui::IconData { rgba: include_bytes!("../../assets/icon-64.rgba").to_vec(), width: 64, height: 64 }),
        renderer: eframe::Renderer::Glow,
        centered: true,
        ..Default::default()
    };
    let _ = eframe::run_native("PhotoSort Setup", options, Box::new(|cc| Ok(Box::new(Setup::new(cc)))));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_packed_files_are_all_there() {
        let files = packed().unwrap();
        assert!(files.iter().any(|f| f.name == "photosort.exe"));
        for f in &files {
            let data = miniz_oxide::inflate::decompress_to_vec(f.data).unwrap();
            assert_eq!(data.len() as u64, f.size, "{}", f.name);
        }
    }

    #[test]
    fn a_damaged_payload_is_refused() {
        // one file "a" holding the packed bytes [1, 2, 3], said to unpack to 9 bytes
        let mut good = b"PSPK".to_vec();
        good.extend(1u32.to_le_bytes());
        good.extend(1u16.to_le_bytes());
        good.extend(b"a");
        good.extend(9u64.to_le_bytes());
        good.extend(3u64.to_le_bytes());
        good.extend([1, 2, 3]);
        let good: &'static [u8] = good.leak();
        let files = parse(good).unwrap();
        assert_eq!((files.len(), files[0].name, files[0].size, files[0].data), (1, "a", 9, &[1u8, 2, 3][..]));
        // cut short anywhere, or not a payload at all
        for cut in 0..good.len() {
            assert!(parse(&good[..cut]).is_none(), "cut at {cut}");
        }
        assert!(parse(b"XXXX\0\0\0\0").is_none());
        let mut huge = good.to_vec();
        huge[19..27].copy_from_slice(&u64::MAX.to_le_bytes()); // a length far past the end
        assert!(parse(huge.leak()).is_none());
    }
}
