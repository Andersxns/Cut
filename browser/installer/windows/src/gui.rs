//! The installer's window.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Vec2, ViewportBuilder, ViewportCommand,
};

use crate::installer::{self, NAME};
use crate::process;
use crate::setup::Options;

const ACCENT: Color32 = Color32::from_rgb(0xE0, 0x55, 0x2B);
const ACCENT_HOVER: Color32 = Color32::from_rgb(0xEE, 0x66, 0x3C);
const BACKGROUND: Color32 = Color32::from_rgb(0x15, 0x15, 0x17);
const SURFACE: Color32 = Color32::from_rgb(0x20, 0x20, 0x24);
const SURFACE_HOVER: Color32 = Color32::from_rgb(0x2C, 0x2C, 0x31);
const TEXT1: Color32 = Color32::from_rgb(0xEC, 0xEC, 0xEF);
const TEXT2: Color32 = Color32::from_rgb(0xA5, 0xA5, 0xAD);
const CLOSE_HOVER: Color32 = Color32::from_rgb(0xC4, 0x2B, 0x1C);

const WIDTH: f32 = 560.0;
const HEIGHT: f32 = 410.0;
const CAPTION: f32 = 40.0;

// ---------- The mark ----------
//
// The same geometry as Cut's logo (browser/builder/src/icons.rs): a disc cut
// diagonally, the upper half nudged along the cut, corners rounded.

fn in_mark(u: f64, v: f64) -> bool {
    const R: f64 = 21.0;
    const GAP: f64 = 4.8;
    const SLIDE: f64 = 1.6;
    const ROUND: f64 = 3.2;
    let r = R - ROUND;
    let m = GAP / 2.0 + ROUND * std::f64::consts::SQRT_2;
    let s = (2.0 * r * r - m * m).sqrt();
    let segment = |px: f64, py: f64, a: (f64, f64), b: (f64, f64)| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let t = (((px - a.0) * dx + (py - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (px - (a.0 + t * dx)).hypot(py - (a.1 + t * dy))
    };
    let half = |u: f64, v: f64, side: f64| {
        let inside = |a: f64, b: f64| if side < 0.0 { a + b <= -m } else { a + b >= m };
        let length = u.hypot(v);
        if length <= r && inside(u, v) {
            return 0.0;
        }
        let mut best = f64::INFINITY;
        if length > r && inside(u / length * r, v / length * r) {
            best = length - r;
        }
        let (a, b) = if side < 0.0 {
            (((-m + s) / 2.0, (-m - s) / 2.0), ((-m - s) / 2.0, (-m + s) / 2.0))
        } else {
            (((m + s) / 2.0, (m - s) / 2.0), ((m - s) / 2.0, (m + s) / 2.0))
        };
        best.min(segment(u, v, a, b))
    };
    half(u - SLIDE - 24.0, v + SLIDE - 24.0, -1.0) <= ROUND || half(u - 24.0, v - 24.0, 1.0) <= ROUND
}

fn mark_image(size: usize) -> ColorImage {
    const SS: usize = 4;
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let mut hits = 0;
            for sy in 0..SS {
                for sx in 0..SS {
                    let u = (x as f64 + (sx as f64 + 0.5) / SS as f64) / size as f64 * 48.0;
                    let v = (y as f64 + (sy as f64 + 0.5) / SS as f64) / size as f64 * 48.0;
                    if in_mark(u, v) {
                        hits += 1;
                    }
                }
            }
            let i = (y * size + x) * 4;
            rgba[i..i + 3].copy_from_slice(&[ACCENT.r(), ACCENT.g(), ACCENT.b()]);
            rgba[i + 3] = (hits * 255 / (SS * SS)) as u8;
        }
    }
    ColorImage::from_rgba_unmultiplied([size, size], &rgba)
}

// ---------- Pages ----------

#[derive(Clone, PartialEq)]
enum Page {
    Welcome,
    Progress(String),
    Done,
    Error(String, String),
    UninstallWelcome,
    Removed,
}

#[derive(Default)]
struct Shared {
    fraction: f64,
    message: String,
    /// Set by the worker when it finishes: Ok, or the error to show.
    finished: Option<Result<(), String>>,
}

struct SetupApp {
    options: Options,
    install_dir: PathBuf,
    existing: Option<PathBuf>,
    page: Page,
    shared: Arc<Mutex<Shared>>,
    mark: TextureHandle,
    desktop: bool,
    remove_data: bool,
}

fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// Segoe UI from Windows, when it's there; egui's own font otherwise.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    let fonts_dir = PathBuf::from(windows).join("Fonts");
    let regular = std::fs::read(fonts_dir.join("segoeui.ttf")).ok();
    let bold = std::fs::read(fonts_dir.join("seguisb.ttf")).ok().or_else(|| regular.clone());
    if let Some(data) = regular {
        fonts.font_data.insert("segoe".into(), Arc::new(FontData::from_owned(data)));
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "segoe".into());
    }
    let mut semibold_fonts = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if let Some(data) = bold {
        fonts.font_data.insert("segoe-semibold".into(), Arc::new(FontData::from_owned(data)));
        semibold_fonts.insert(0, "segoe-semibold".into());
    }
    fonts.families.insert(semibold(), semibold_fonts);
    ctx.set_fonts(fonts);
}

impl SetupApp {
    fn new(cc: &eframe::CreationContext, options: Options) -> Self {
        install_fonts(&cc.egui_ctx);
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = BACKGROUND;
        visuals.override_text_color = Some(TEXT1);
        visuals.selection.bg_fill = ACCENT;
        visuals.widgets.inactive.bg_fill = SURFACE;
        visuals.widgets.inactive.weak_bg_fill = SURFACE;
        visuals.widgets.hovered.bg_fill = SURFACE_HOVER;
        visuals.widgets.hovered.weak_bg_fill = SURFACE_HOVER;
        visuals.widgets.active.bg_fill = ACCENT;
        cc.egui_ctx.set_visuals(visuals);
        round_corners(cc);
        let existing = installer::installed_dir();
        let install_dir = if options.uninstall {
            options.temp_uninstall_for.clone().or_else(installer::installed_dir).unwrap_or_else(installer::default_dir)
        } else {
            options.install_dir.clone().or_else(|| existing.clone()).unwrap_or_else(installer::default_dir)
        };
        let page = if options.uninstall { Page::UninstallWelcome } else { Page::Welcome };
        SetupApp {
            desktop: options.desktop_shortcut,
            remove_data: options.remove_data,
            options,
            install_dir,
            existing,
            page,
            shared: Arc::new(Mutex::new(Shared::default())),
            mark: cc.egui_ctx.load_texture("mark", mark_image(112), TextureOptions::LINEAR),
        }
    }

    fn start(&mut self, ctx: &egui::Context, title: &str, uninstall: bool) {
        self.page = Page::Progress(title.to_string());
        *self.shared.lock().unwrap() = Shared { fraction: 0.0, message: "Getting ready…".into(), finished: None };
        let shared = self.shared.clone();
        let dir = self.install_dir.clone();
        let mut options = self.options.clone();
        options.desktop_shortcut = self.desktop;
        options.remove_data = self.remove_data;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let report = |fraction: f64, message: &str| {
                let mut s = shared.lock().unwrap();
                s.fraction = fraction;
                s.message = message.to_string();
                ctx.request_repaint();
            };
            let result = if uninstall { installer::uninstall(&dir, &options, &report) } else { installer::install(&dir, &options, &report) };
            shared.lock().unwrap().finished = Some(result);
            ctx.request_repaint();
        });
    }

    fn run_install(&mut self, ctx: &egui::Context) {
        if process::is_running(&self.install_dir)
            && !confirm("Cut Browser is open. Setup will close it to continue; your tabs are restored the next time it starts.")
        {
            return;
        }
        self.start(ctx, "Installing Cut Browser", false);
    }
}

/// Rounded corners on Windows 11.
fn round_corners(cc: &eframe::CreationContext) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
    if let Ok(handle) = cc.window_handle()
        && let RawWindowHandle::Win32(h) = handle.as_raw()
    {
        let preference = DWMWCP_ROUND;
        unsafe {
            let _ = DwmSetWindowAttribute(
                HWND(h.hwnd.get() as _),
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &preference as *const _ as _,
                std::mem::size_of_val(&preference) as u32,
            );
        }
    }
}

fn confirm(message: &str) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{IDOK, MB_ICONINFORMATION, MB_OKCANCEL, MessageBoxW};
    use windows::core::HSTRING;
    unsafe { MessageBoxW(None, &HSTRING::from(message), &HSTRING::from(format!("{NAME} Setup")), MB_OKCANCEL | MB_ICONINFORMATION) == IDOK }
}

/// A rounded button with its own colours; returns true when clicked.
fn pill(ui: &mut egui::Ui, label: &str, fill: Color32, hover: Color32, primary: bool) -> bool {
    let font = if primary { FontId::new(14.0, semibold()) } else { FontId::new(14.0, FontFamily::Proportional) };
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, if primary { Color32::WHITE } else { TEXT1 });
    let size = galley.size() + Vec2::new(44.0, 21.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.painter().rect_filled(rect, CornerRadius::same(10), if response.hovered() { hover } else { fill });
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, TEXT1);
    response.clicked()
}

fn heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(18.0);
    ui.label(RichText::new(text).font(FontId::new(26.0, semibold())).color(TEXT1));
    ui.add_space(6.0);
}

fn paragraph(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(14.0).color(TEXT2));
    ui.add_space(14.0);
}

fn check(ui: &mut egui::Ui, value: &mut bool, label: &str) {
    ui.add_space(4.0);
    ui.checkbox(value, RichText::new(label).size(13.5).color(TEXT1));
    ui.add_space(6.0);
}

impl eframe::App for SetupApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        // The worker finished: show where it got to.
        if let Page::Progress(_) = self.page {
            let finished = self.shared.lock().unwrap().finished.take();
            match finished {
                Some(Ok(())) => self.page = if self.options.uninstall { Page::Removed } else { Page::Done },
                Some(Err(e)) => {
                    let title = if self.options.uninstall { "Cut Browser couldn't be removed" } else { "Cut Browser couldn't be installed" };
                    self.page = Page::Error(title.into(), e);
                }
                None => {}
            }
        }

        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(BACKGROUND)).show(ui, |ui| {
            let full = ui.max_rect();
            // Title bar: drag to move, close button on the right.
            let caption = Rect::from_min_size(full.min, Vec2::new(full.width(), CAPTION));
            let drag = ui.interact(caption, ui.scope_id().with("caption"), Sense::click_and_drag());
            if drag.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            let close_rect = Rect::from_min_size(egui::pos2(full.max.x - 46.0, full.min.y), Vec2::new(46.0, CAPTION));
            let close = ui.interact(close_rect, ui.scope_id().with("close"), Sense::click());
            if close.hovered() {
                ui.painter().rect_filled(close_rect, CornerRadius::ZERO, CLOSE_HOVER);
            }
            let c = close_rect.center();
            let color = if close.hovered() { Color32::WHITE } else { TEXT2 };
            for (a, b) in [((-5.0, -5.0), (5.0, 5.0)), ((-5.0, 5.0), (5.0, -5.0))] {
                ui.painter().line_segment([c + Vec2::new(a.0, a.1), c + Vec2::new(b.0, b.1)], Stroke::new(1.1, color));
            }
            if close.clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }

            let body = Rect::from_min_max(egui::pos2(full.min.x + 40.0, full.min.y + CAPTION + 4.0), egui::pos2(full.max.x - 40.0, full.max.y - 32.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(10.0, 0.0);
                ui.add(egui::Image::new(egui::load::SizedTexture::new(self.mark.id(), Vec2::splat(56.0))));
                match self.page.clone() {
                    Page::Welcome => {
                        heading(ui, if self.existing.is_some() { "Update Cut Browser" } else { "Install Cut Browser" });
                        paragraph(ui, "A private browser with Cut Search built in. It sends no telemetry, blocks trackers and ads, and searches without handing your queries to a search company.");
                        ui.add(egui::Label::new(RichText::new(self.install_dir.display().to_string()).size(12.5).color(TEXT2)).truncate());
                        ui.add_space(12.0);
                        check(ui, &mut self.desktop, "Add a shortcut to the desktop");
                        ui.add_space(18.0);
                        ui.horizontal(|ui| {
                            if pill(ui, if self.existing.is_some() { "Update" } else { "Install" }, ACCENT, ACCENT_HOVER, true) {
                                self.run_install(ctx);
                            }
                            if pill(ui, "Cancel", SURFACE, SURFACE_HOVER, false) {
                                ctx.send_viewport_cmd(ViewportCommand::Close);
                            }
                        });
                    }
                    Page::Progress(title) => {
                        heading(ui, &title);
                        let (fraction, message) = {
                            let s = self.shared.lock().unwrap();
                            (s.fraction, s.message.clone())
                        };
                        paragraph(ui, &message);
                        ui.add_space(10.0);
                        let (track, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
                        ui.painter().rect_filled(track, CornerRadius::same(3), SURFACE);
                        let mut fill = track;
                        fill.set_width(track.width() * fraction.clamp(0.0, 1.0) as f32);
                        ui.painter().rect_filled(fill, CornerRadius::same(3), ACCENT);
                    }
                    Page::Done => {
                        heading(ui, "Cut Browser is ready");
                        paragraph(ui, "Find it in the Start menu. You can make it your default browser in Windows Settings at any time.");
                        ui.add_space(18.0);
                        ui.horizontal(|ui| {
                            if pill(ui, "Open Cut Browser", ACCENT, ACCENT_HOVER, true) {
                                installer::launch(&self.install_dir);
                                ctx.send_viewport_cmd(ViewportCommand::Close);
                            }
                            if pill(ui, "Make default…", SURFACE, SURFACE_HOVER, false) {
                                installer::open_default_apps_settings();
                            }
                            if pill(ui, "Close", SURFACE, SURFACE_HOVER, false) {
                                ctx.send_viewport_cmd(ViewportCommand::Close);
                            }
                        });
                    }
                    Page::Error(title, detail) => {
                        heading(ui, &title);
                        paragraph(ui, &detail);
                        ui.add_space(18.0);
                        if pill(ui, "Close", SURFACE, SURFACE_HOVER, false) {
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                    }
                    Page::UninstallWelcome => {
                        heading(ui, "Uninstall Cut Browser");
                        paragraph(ui, "This removes Cut Browser from this computer. Your bookmarks, history and passwords are kept unless you choose to delete them.");
                        check(ui, &mut self.remove_data, "Also delete my browsing data (bookmarks, history, passwords, settings)");
                        ui.add_space(18.0);
                        ui.horizontal(|ui| {
                            if pill(ui, "Uninstall", ACCENT, ACCENT_HOVER, true) {
                                self.start(ctx, "Uninstalling Cut Browser", true);
                            }
                            if pill(ui, "Cancel", SURFACE, SURFACE_HOVER, false) {
                                ctx.send_viewport_cmd(ViewportCommand::Close);
                            }
                        });
                    }
                    Page::Removed => {
                        heading(ui, "Cut Browser was removed");
                        paragraph(
                            ui,
                            if self.remove_data { "Your browsing data was deleted too." } else { "Your browsing data is still in your user folder, in case you install Cut Browser again." },
                        );
                        ui.add_space(18.0);
                        if pill(ui, "Close", SURFACE, SURFACE_HOVER, false) {
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                    }
                }
            });
            // A hairline frame keeps the borderless window's edge visible on dark desktops.
            ui.painter().rect_stroke(full, CornerRadius::ZERO, Stroke::new(1.0, SURFACE), StrokeKind::Inside);
        });
    }
}

pub fn run(options: Options) {
    let icon = mark_image(64);
    let title = format!("{NAME}{}", if options.uninstall { " Uninstall" } else { " Setup" });
    let native = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(&title)
            .with_inner_size([WIDTH, HEIGHT])
            .with_resizable(false)
            .with_decorations(false)
            .with_icon(egui::IconData { rgba: icon.as_raw().to_vec(), width: 64, height: 64 }),
        centered: true,
        ..Default::default()
    };
    let _ = eframe::run_native(&title, native, Box::new(move |cc| Ok(Box::new(SetupApp::new(cc, options)))));
}

