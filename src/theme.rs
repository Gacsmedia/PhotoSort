//! The look of the window. A neutral graphite surround, so photos are judged on their own
//! colours, Segoe UI for text, Bahnschrift for figures (it reads like the markings on a lens),
//! and one accent, darkroom safelight amber, kept for what matters: the current tab, ticked
//! files, the Import button and copy progress.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Rect, Response, Sense, Shadow, Stroke,
    TextStyle, Theme, Ui, pos2, vec2,
};
use std::path::PathBuf;
use std::sync::Arc;

/// Panels.
pub const BG: Color32 = Color32::from_rgb(0x1E, 0x1F, 0x22);
/// Dialogs and menus.
pub const SURFACE: Color32 = Color32::from_rgb(0x25, 0x26, 0x2A);
/// Behind photos and inside text boxes.
pub const SUNKEN: Color32 = Color32::from_rgb(0x16, 0x17, 0x19);
/// Buttons and other controls.
pub const RAISED: Color32 = Color32::from_rgb(0x2C, 0x2D, 0x32);
pub const HOVER: Color32 = Color32::from_rgb(0x36, 0x38, 0x3D);
/// Selected rows and items.
pub const SELECT: Color32 = Color32::from_rgb(0x33, 0x35, 0x3A);
pub const LINE: Color32 = Color32::from_rgb(0x30, 0x32, 0x36);
pub const TEXT: Color32 = Color32::from_rgb(0xE6, 0xE6, 0xE3);
pub const MUTED: Color32 = Color32::from_rgb(0x8E, 0x90, 0x96);
pub const ACCENT: Color32 = Color32::from_rgb(0xF0, 0xA4, 0x3A);
/// Text on the accent colour.
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x1E, 0x1F, 0x22);
/// Something to fill in or choose.
pub const WARN: Color32 = Color32::from_rgb(0xF0, 0x86, 0x6A);
pub const BAD: Color32 = Color32::from_rgb(0xEF, 0x5B, 0x5B);
/// Already imported.
pub const INFO: Color32 = Color32::from_rgb(0x8F, 0xB4, 0xE3);

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

/// Bahnschrift is drawn this much lower (a share of its size) to sit level with the other fonts.
pub const FIGURES_DROP: f32 = 0.22;

/// Bahnschrift, for counts, sizes, dates and times.
pub fn figures(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("figures".into()))
}

/// Fonts and colours for the whole window.
pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let dir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts");
    let mut loaded = |key: &str, file: &str| match std::fs::read(dir.join(file)) {
        Ok(bytes) => {
            fonts.font_data.insert(key.to_string(), Arc::new(FontData::from_owned(bytes)));
            Some(key.to_string())
        }
        Err(_) => None,
    };
    let text = loaded("ui", "segoeui.ttf");
    let strong = loaded("ui-semibold", "seguisb.ttf");
    let numbers = loaded("figures", "bahnschrift.ttf");
    // Bahnschrift sits higher in its line than Segoe UI: lower it so figures share the text's baseline
    if let Some(data) = fonts.font_data.get_mut("figures") {
        Arc::make_mut(data).tweak.y_offset_factor = FIGURES_DROP;
    }
    // egui's own fonts stay behind as a fallback for symbols
    let base = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let family = |first: Option<String>| first.into_iter().chain(base.iter().cloned()).collect::<Vec<_>>();
    let proportional = family(text.clone());
    fonts.families.insert(FontFamily::Name("semibold".into()), family(strong.or(text.clone())));
    fonts.families.insert(FontFamily::Name("figures".into()), family(numbers.or(text)));
    fonts.families.insert(FontFamily::Proportional, proportional);
    ctx.set_fonts(fonts);

    ctx.set_theme(Theme::Dark);
    ctx.style_mut_of(Theme::Dark, |s| {
        s.text_styles = [
            (TextStyle::Small, FontId::proportional(11.5)),
            (TextStyle::Body, FontId::proportional(13.5)),
            (TextStyle::Button, FontId::proportional(13.5)),
            (TextStyle::Heading, semibold(20.0)),
            (TextStyle::Monospace, FontId::monospace(12.5)),
        ]
        .into();

        let sp = &mut s.spacing;
        sp.item_spacing = vec2(8.0, 6.0);
        sp.button_padding = vec2(11.0, 5.0);
        sp.interact_size = vec2(40.0, 26.0);
        sp.menu_margin = Margin::same(6);
        sp.window_margin = Margin::same(22);
        sp.icon_width = 15.0;
        sp.icon_width_inner = 9.0;
        sp.icon_spacing = 7.0;
        sp.combo_height = 320.0;
        sp.scroll = egui::style::ScrollStyle::thin();

        let v = &mut s.visuals;
        v.dark_mode = true;
        v.panel_fill = BG;
        v.window_fill = SURFACE;
        v.window_stroke = Stroke::new(1.0, LINE);
        v.window_corner_radius = CornerRadius::same(6);
        v.menu_corner_radius = CornerRadius::same(4);
        v.window_shadow = Shadow { offset: [0, 14], blur: 36, spread: 0, color: Color32::from_black_alpha(120) };
        v.popup_shadow = Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(100) };
        v.extreme_bg_color = SUNKEN;
        v.text_edit_bg_color = Some(SUNKEN);
        v.faint_bg_color = RAISED;
        v.hyperlink_color = ACCENT;
        v.warn_fg_color = WARN;
        v.error_fg_color = BAD;
        v.weak_text_color = Some(MUTED);
        v.selection.bg_fill = SELECT;
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.slider_trailing_fill = true;

        let r = CornerRadius::same(3);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = BG;
        w.noninteractive.weak_bg_fill = BG;
        w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        w.noninteractive.corner_radius = r;
        for (state, fill, fg) in [
            (&mut w.inactive, RAISED, TEXT),
            (&mut w.hovered, HOVER, Color32::from_rgb(0xF5, 0xF5, 0xF2)),
            (&mut w.active, Color32::from_rgb(0x3E, 0x40, 0x46), Color32::WHITE),
            (&mut w.open, HOVER, TEXT),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::NONE;
            state.fg_stroke = Stroke::new(1.5, fg);
            state.corner_radius = r;
            state.expansion = 0.0;
        }
    });
}

/// The main action of a screen: amber button.
pub fn primary(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text.into()).font(semibold(14.0)).color(ON_ACCENT))
        .fill(ACCENT)
        .corner_radius(4.0)
        .min_size(vec2(0.0, 34.0))
}

/// A quiet button that is only text until hovered.
pub fn quiet(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text.into()).color(MUTED)).frame_when_inactive(false)
}

/// A tab in the top bar: plain text, with an amber line under the current one.
pub fn tab(ui: &mut Ui, selected: bool, text: &str, bar_bottom: f32) -> Response {
    let font = if selected { semibold(14.0) } else { FontId::proportional(14.0) };
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, TEXT);
    let size = vec2(galley.size().x + 20.0, ui.available_height().max(30.0));
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let color = if selected || resp.hovered() { TEXT } else { MUTED };
    ui.painter().galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, color);
    if selected {
        let line = Rect::from_min_max(pos2(rect.left() + 8.0, bar_bottom - 2.0), pos2(rect.right() - 8.0, bar_bottom));
        ui.painter().rect_filled(line, 1.0, ACCENT);
    }
    resp
}

/// An item of a side list (Settings): full width, with an amber mark when chosen.
pub fn nav_item(ui: &mut Ui, selected: bool, text: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, 3.0, SELECT);
        p.rect_filled(Rect::from_min_size(rect.min + vec2(0.0, 9.0), vec2(3.0, 16.0)), 1.5, ACCENT);
    } else if resp.hovered() {
        p.rect_filled(rect, 3.0, RAISED);
    }
    let font = if selected { semibold(13.5) } else { FontId::proportional(13.5) };
    let color = if selected || resp.hovered() { TEXT } else { MUTED };
    p.text(pos2(rect.left() + 14.0, rect.center().y), Align2::LEFT_CENTER, text, font, color);
    resp
}

/// Two choices side by side; true = the second. Returns true when changed.
pub fn segmented(ui: &mut Ui, value: &mut bool, labels: [&str; 2]) -> bool {
    let mut i = *value as usize;
    let changed = choice(ui, &mut i, &labels, 30.0);
    *value = i == 1;
    changed
}

fn choice_widths(ui: &Ui, labels: &[&str]) -> Vec<f32> {
    let font = FontId::proportional(13.0);
    labels.iter().map(|l| ui.painter().layout_no_wrap(l.to_string(), font.clone(), TEXT).size().x + 26.0).collect()
}

/// Width `choice` takes for these labels.
pub fn choice_width(ui: &Ui, labels: &[&str]) -> f32 {
    choice_widths(ui, labels).iter().sum::<f32>() + 4.0
}

/// One of several options, as a strip of buttons; `selected` is the index of the chosen one.
pub fn choice(ui: &mut Ui, selected: &mut usize, labels: &[&str], height: f32) -> bool {
    let font = FontId::proportional(13.0);
    let widths = choice_widths(ui, labels);
    let (rect, _) = ui.allocate_exact_size(vec2(widths.iter().sum::<f32>() + 4.0, height), Sense::hover());
    ui.painter().rect_filled(rect, 4.0, SUNKEN);
    let mut changed = false;
    let mut x = rect.left() + 2.0;
    for (i, label) in labels.iter().enumerate() {
        let cell = Rect::from_min_size(pos2(x, rect.top() + 2.0), vec2(widths[i], rect.height() - 4.0));
        let resp = ui.interact(cell, ui.scope_id().with(("segmented", *label)), Sense::click());
        let on = *selected == i;
        if on {
            ui.painter().rect_filled(cell, 3.0, HOVER);
        }
        let color = if on || resp.hovered() { TEXT } else { MUTED };
        ui.painter().text(cell.center(), Align2::CENTER_CENTER, *label, font.clone(), color);
        if resp.clicked() && !on {
            *selected = i;
            changed = true;
        }
        x += widths[i];
    }
    changed
}

/// A thin bar to click or drag (seek bar, volume): amber up to `fraction`, with a slim head.
/// Returns its response and, while it is pressed, the fraction under the pointer.
pub fn track(ui: &mut Ui, rect: Rect, id: egui::Id, fraction: f32, enabled: bool) -> (egui::Response, Option<f32>) {
    track_along(ui, rect, id, fraction, enabled, false)
}

/// `track` standing upright, filled from the bottom (the volume).
pub fn track_upright(ui: &mut Ui, rect: Rect, id: egui::Id, fraction: f32) -> (egui::Response, Option<f32>) {
    track_along(ui, rect, id, fraction, true, true)
}

fn track_along(ui: &mut Ui, rect: Rect, id: egui::Id, fraction: f32, enabled: bool, upright: bool) -> (egui::Response, Option<f32>) {
    let resp = ui.interact(rect, id, if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let pressed = resp.is_pointer_button_down_on() || resp.dragged() || resp.clicked() || resp.drag_stopped();
    let at = resp.interact_pointer_pos().filter(|_| enabled && pressed).map(|p| {
        let f = if upright { (rect.bottom() - p.y) / rect.height().max(1.0) } else { (p.x - rect.left()) / rect.width().max(1.0) };
        f.clamp(0.0, 1.0)
    });
    let shown = at.unwrap_or(fraction).clamp(0.0, 1.0);
    let active = enabled && (resp.hovered() || resp.dragged());
    let t = if active { 5.0 } else { 4.0 }; // thickness
    let head_len = if active { 16.0 } else { 12.0 };
    let p = ui.painter();
    if upright {
        let line = Rect::from_center_size(rect.center(), vec2(t, rect.height()));
        p.rect_filled(line, t / 2.0, HOVER);
        let y = line.bottom() - line.height() * shown;
        if y < line.bottom() - 0.5 {
            p.rect_filled(Rect::from_min_max(pos2(line.left(), y), line.max), t / 2.0, ACCENT);
        }
        let head = Rect::from_center_size(pos2(rect.center().x, y.clamp(line.top() + 1.0, line.bottom() - 1.0)), vec2(head_len, 2.0));
        p.rect_filled(head, 1.0, TEXT);
    } else {
        let line = Rect::from_center_size(rect.center(), vec2(rect.width(), t));
        p.rect_filled(line, t / 2.0, HOVER);
        let x = line.left() + line.width() * shown;
        if enabled && x > line.left() + 0.5 {
            p.rect_filled(Rect::from_min_max(line.min, pos2(x, line.max.y)), t / 2.0, ACCENT);
        }
        if enabled {
            let head = Rect::from_center_size(pos2(x.clamp(line.left() + 1.0, line.right() - 1.0), rect.center().y), vec2(2.0, head_len));
            p.rect_filled(head, 1.0, TEXT);
        }
    }
    (resp, at)
}

/// A thin progress bar.
pub fn progress(ui: &mut Ui, fraction: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 1.5, RAISED);
    let done = Rect::from_min_size(rect.min, vec2(rect.width() * fraction.clamp(0.0, 1.0), rect.height()));
    if done.width() > 0.5 {
        ui.painter().rect_filled(done, 1.5, ACCENT);
    }
}

/// A title for a group of settings.
pub fn section_title(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).font(semibold(14.5)).color(TEXT));
}
