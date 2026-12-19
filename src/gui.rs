use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SW_RESTORE, SW_SHOWNORMAL, SetForegroundWindow, ShowWindow,
};
use windows::core::{PCWSTR, w};

use crate::config::{
    self, AppConfig, BarConfig, BarStyle, TilingLayout, WorkspaceStyle, format_hex_color,
    parse_hex_color,
};
use crate::error::{AppError, Result};
use crate::template::{
    UiTemplate, builtin_templates, export_template_to_path, import_google_font_file,
    import_template_file, import_template_from_str, list_saved_templates, read_clipboard_text,
    save_template_to_library,
};
use crate::wallpaper::{WM_APP_RELOAD_CONFIG, WM_APP_TOGGLE_WP_PAUSE, notify_daemon};

pub const GUI_WINDOW_TITLE: &str = "LumeDesk Settings";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Wallpaper,
    Tiling,
    TemplatesAndAppearance,
    System,
}

struct SettingsApp {
    tab: SettingsTab,
    cfg: AppConfig,
    new_ignore_app: String,
    paste_buffer: String,
    paste_name: String,
    save_as_name: String,
    saved_templates: Vec<(PathBuf, UiTemplate)>,
    applied_font_path: Option<PathBuf>,
    status_note: String,
}

impl SettingsApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut cfg = AppConfig::load_or_create();
        // Keep checkbox aligned with actual Windows Registry state if already present,
        // otherwise use `cfg.system.run_on_startup` (default `true`).
        if config::is_run_on_startup_enabled() {
            cfg.system.run_on_startup = true;
        }
        apply_dynamic_egui_theme(&cc.egui_ctx, &cfg.bar);
        apply_custom_egui_font(&cc.egui_ctx, cfg.bar.custom_font_path.as_deref());

        let save_as_name = cfg.bar.template_name.clone();
        let applied_font_path = cfg.bar.custom_font_path.clone();

        Self {
            tab: SettingsTab::Wallpaper,
            cfg,
            new_ignore_app: String::new(),
            paste_buffer: String::new(),
            paste_name: "Google Imported Theme".into(),
            save_as_name,
            saved_templates: list_saved_templates(),
            applied_font_path,
            status_note: "Ready — import UI templates from Google or customize live.".into(),
        }
    }

    fn refresh_saved_templates(&mut self) {
        self.saved_templates = list_saved_templates();
    }

    fn sync_egui_look(&mut self, ctx: &egui::Context) {
        apply_dynamic_egui_theme(ctx, &self.cfg.bar);
        if self.applied_font_path != self.cfg.bar.custom_font_path {
            apply_custom_egui_font(ctx, self.cfg.bar.custom_font_path.as_deref());
            self.applied_font_path = self.cfg.bar.custom_font_path.clone();
        }
    }

    fn toggle_startup(&mut self, enabled: bool) {
        self.cfg.system.run_on_startup = enabled;
        match config::set_run_on_startup(enabled) {
            Ok(()) => {
                let _ = self.cfg.save();
                let _ = notify_daemon(WM_APP_RELOAD_CONFIG);
                self.status_note = if enabled {
                    "Enabled Windows Startup — wallpaper & UI will auto-restore after laptop restart."
                        .into()
                } else {
                    "Disabled Windows Startup auto-launch.".into()
                };
            }
            Err(err) => {
                self.status_note = format!("Failed to update Windows Startup registry: {err}");
            }
        }
    }

    fn apply_and_reload(&mut self, ctx: &egui::Context) {
        self.cfg.sanitize();
        let _ = config::set_run_on_startup(self.cfg.system.run_on_startup);
        self.sync_egui_look(ctx);

        match self.cfg.save() {
            Ok(()) => {
                if notify_daemon(WM_APP_RELOAD_CONFIG) {
                    self.status_note = "Saved config.toml and live-reloaded daemon.".into();
                } else {
                    self.status_note =
                        "Saved config.toml (launch LumeDesk daemon to see live desktop changes)."
                            .into();
                }
            }
            Err(err) => {
                self.status_note = format!("Failed to save config.toml: {err}");
            }
        }
    }

    fn apply_template(&mut self, tpl: &UiTemplate, ctx: &egui::Context) {
        tpl.apply_to_config(&mut self.cfg);
        self.save_as_name = tpl.name.clone();
        self.apply_and_reload(ctx);
        self.status_note = format!(
            "Applied UI template '{}' ({}).",
            tpl.name, tpl.source_format
        );
    }

    fn draw_wallpaper_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("Live Wallpaper Engine");
        ui.label(
            egui::RichText::new(
                "Hardware-accelerated Media Foundation + Direct3D 11 video playback behind desktop icons.",
            )
            .weak(),
        );
        ui.add_space(10.0);

        let card = CardTheme::from_bar(&self.cfg.bar);
        section_card(ui, card, |ui| {
            let mut startup = self.cfg.system.run_on_startup;
            if ui
                .checkbox(
                    &mut startup,
                    egui::RichText::new(
                        "Keep Wallpaper After Laptop Restart (Run LumeDesk on Windows Startup)",
                    )
                    .strong(),
                )
                .changed()
            {
                self.toggle_startup(startup);
            }

            ui.separator();
            ui.checkbox(&mut self.cfg.wallpaper.enabled, "Enable Live Wallpaper");
            ui.add_space(4.0);

            ui.horizontal(|ui| {
                ui.label("Video File (.mp4):");
                let path_text = self
                    .cfg
                    .wallpaper
                    .video_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "(No video selected)".into());
                ui.add(egui::Label::new(egui::RichText::new(path_text).monospace()).truncate());
            });

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Browse Video (.mp4)...").clicked() {
                    let mut dialog = rfd::FileDialog::new()
                        .set_title("Select Live Wallpaper Video")
                        .add_filter("MP4 Video (*.mp4)", &["mp4", "m4v"])
                        .add_filter("All Supported Videos", &["mp4", "m4v", "mov", "wmv"]);
                    if let Some(dir) = self
                        .cfg
                        .wallpaper
                        .video_path
                        .as_deref()
                        .and_then(|p| p.parent())
                        && dir.is_dir()
                    {
                        dialog = dialog.set_directory(dir);
                    }
                    if let Some(picked) = dialog.pick_file() {
                        self.cfg.wallpaper.video_path = Some(picked);
                        self.cfg.wallpaper.enabled = true;
                        self.apply_and_reload(ctx);
                    }
                }

                if ui.button("Pause / Resume Live").clicked() {
                    if notify_daemon(WM_APP_TOGGLE_WP_PAUSE) {
                        self.status_note = "Toggled live wallpaper playback.".into();
                    } else {
                        self.status_note = "Start LumeDesk daemon first to pause/resume.".into();
                    }
                }

                if self.cfg.wallpaper.video_path.is_some() && ui.button("Clear").clicked() {
                    self.cfg.wallpaper.video_path = None;
                }
            });
        });

        ui.add_space(10.0);

        let card = CardTheme::from_bar(&self.cfg.bar);
        section_card(ui, card, |ui| {
            ui.horizontal(|ui| {
                ui.label("FPS Cap:");
                ui.add(
                    egui::Slider::new(&mut self.cfg.wallpaper.fps_cap, 15..=60).suffix(" FPS"),
                );
                if ui
                    .selectable_label(self.cfg.wallpaper.fps_cap == 30, "30")
                    .clicked()
                {
                    self.cfg.wallpaper.fps_cap = 30;
                }
                if ui
                    .selectable_label(self.cfg.wallpaper.fps_cap == 60, "60")
                    .clicked()
                {
                    self.cfg.wallpaper.fps_cap = 60;
                }
            });

            ui.add_space(6.0);
            ui.checkbox(
                &mut self.cfg.wallpaper.auto_pause,
                "Smart Auto-Pause on Fullscreen / Maximized Apps (0% GPU/CPU in games)",
            );
            ui.checkbox(&mut self.cfg.wallpaper.muted, "Mute Video Audio (recommended)");
            ui.checkbox(
                &mut self.cfg.wallpaper.span_all_monitors,
                "Span Wallpaper Across All Monitors",
            );
        });
    }

    fn draw_tiling_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("Tiling Window Manager & Layout");
        ui.label(
            egui::RichText::new(
                "Event-driven tiling (SetWinEventHook + DeferWindowPos) with 9 Virtual Workspaces.",
            )
            .weak(),
        );
        ui.add_space(10.0);

        let card = CardTheme::from_bar(&self.cfg.bar);
        section_card(ui, card, |ui| {
            ui.checkbox(&mut self.cfg.tiling.enabled, "Enable Tiling Window Manager");
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                ui.label("Layout Algorithm:");
                ui.selectable_value(
                    &mut self.cfg.tiling.layout,
                    TilingLayout::Bsp,
                    "BSP (Spiral Split)",
                );
                ui.selectable_value(
                    &mut self.cfg.tiling.layout,
                    TilingLayout::MasterStack,
                    "Master-Stack",
                );
            });

            ui.add_space(6.0);
            ui.add(
                egui::Slider::new(&mut self.cfg.tiling.inner_gap, 0..=32)
                    .text("Inner Gap")
                    .suffix(" px"),
            );
            ui.add(
                egui::Slider::new(&mut self.cfg.tiling.outer_gap, 0..=40)
                    .text("Outer Gap")
                    .suffix(" px"),
            );
            ui.add(
                egui::Slider::new(&mut self.cfg.tiling.master_ratio, 0.35..=0.75)
                    .text("Master Split Ratio"),
            );
        });

        ui.add_space(10.0);

        let card = CardTheme::from_bar(&self.cfg.bar);
        section_card(ui, card, |ui| {
            ui.label(egui::RichText::new("Ignore / Floating Applications (.exe)").strong());
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.new_ignore_app)
                        .hint_text("e.g. Discord.exe or Spotify.exe")
                        .desired_width(240.0),
                );
                if ui.button("Add").clicked() {
                    let trimmed = self.new_ignore_app.trim();
                    if !trimmed.is_empty()
                        && !self
                            .cfg
                            .tiling
                            .ignore_apps
                            .iter()
                            .any(|x| x.eq_ignore_ascii_case(trimmed))
                    {
                        self.cfg.tiling.ignore_apps.push(trimmed.to_string());
                        self.new_ignore_app.clear();
                    }
                }
            });

            ui.add_space(6.0);
            let mut remove_idx: Option<usize> = None;
            egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                for (idx, app) in self.cfg.tiling.ignore_apps.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.monospace(app);
                        if ui.small_button("Remove").clicked() {
                            remove_idx = Some(idx);
                        }
                    });
                }
            });
            if let Some(idx) = remove_idx {
                self.cfg.tiling.ignore_apps.remove(idx);
            }
        });
    }

    fn draw_templates_and_appearance_tab(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("UI Templates & Appearance");
        ui.label(
            egui::RichText::new(
                "Pick any theme/UI template or font from Google (Windows Terminal JSON, VS Code JSON, Waybar/YASB CSS, Base16 YAML, Alacritty TOML, Coolors Hex, or Google Fonts .ttf) and import it straight into LumeDesk.",
            )
            .weak(),
        );
        ui.add_space(10.0);

        // 1. Google / Community UI Template Importer Card
        let card = CardTheme::from_bar(&self.cfg.bar);
        section_card(ui, card, |ui| {
            ui.label(
                egui::RichText::new("1. Find & Import UI Templates from Google")
                    .strong()
                    .size(15.0),
            );
            ui.add_space(4.0);

            ui.horizontal_wrapped(|ui| {
                ui.label("Browse Online:");
                if ui.small_button("Windows Terminal Themes (JSON)").clicked() {
                    open_url_or_path("https://windowsterminalthemes.dev/");
                }
                if ui.small_button("Base16 / Tinted Gallery").clicked() {
                    open_url_or_path("https://tinted-theming.github.io/tinted-gallery/");
                }
                if ui.small_button("Coolors Palettes").clicked() {
                    open_url_or_path("https://coolors.co/palettes/trending");
                }
                if ui.small_button("Waybar / YASB CSS (GitHub)").clicked() {
                    open_url_or_path("https://www.google.com/search?q=waybar+OR+yasb+theme+css+github");
                }
                if ui.small_button("Google Fonts (.ttf)").clicked() {
                    open_url_or_path("https://fonts.google.com/");
                }
            });

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button("Import Template File (.json / .toml / .css / .yaml)...")
                    .clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .set_title("Import UI Template / Theme File")
                        .add_filter(
                            "UI Templates (*.json, *.toml, *.css, *.yaml, *.yml, *.txt)",
                            &["json", "toml", "css", "yaml", "yml", "txt"],
                        )
                        .pick_file()
                {
                    match import_template_file(&path) {
                        Ok(tpl) => {
                            let _ = save_template_to_library(&tpl);
                            self.refresh_saved_templates();
                            self.apply_template(&tpl, ctx);
                        }
                        Err(err) => {
                            self.status_note = format!("Template import error: {err}");
                        }
                    }
                }

                if ui.button("1-Click Import from Clipboard").clicked() {
                    match read_clipboard_text() {
                        Some(clip) if !clip.trim().is_empty() => {
                            self.paste_buffer = clip;
                            match import_template_from_str(&self.paste_buffer, &self.paste_name) {
                                Ok(tpl) => {
                                    let _ = save_template_to_library(&tpl);
                                    self.refresh_saved_templates();
                                    self.apply_template(&tpl, ctx);
                                }
                                Err(err) => {
                                    self.status_note =
                                        format!("Clipboard did not contain a recognized theme: {err}");
                                }
                            }
                        }
                        _ => {
                            self.status_note =
                                "Clipboard is empty — copy a JSON / CSS / YAML / Hex theme from Google first."
                                    .into();
                        }
                    }
                }

                if ui.button("Import Google Font (.ttf / .otf)...").clicked()
                    && let Some(font_file) = rfd::FileDialog::new()
                        .set_title("Select Downloaded Google Font (.ttf / .otf)")
                        .add_filter("TrueType / OpenType Font", &["ttf", "otf"])
                        .pick_file()
                {
                    match import_google_font_file(&font_file) {
                        Ok((saved_path, family_name)) => {
                            self.cfg.bar.custom_font_path = Some(saved_path);
                            self.cfg.bar.font_family = family_name.clone();
                            self.apply_and_reload(ctx);
                            self.status_note =
                                format!("Loaded Google Font '{family_name}' across UI & Bar.");
                        }
                        Err(err) => {
                            self.status_note = format!("Font import failed: {err}");
                        }
                    }
                }

                if self.cfg.bar.custom_font_path.is_some()
                    && ui.button("Reset Font to Segoe UI").clicked()
                {
                    self.cfg.bar.custom_font_path = None;
                    self.cfg.bar.font_family = "Segoe UI".into();
                    self.apply_and_reload(ctx);
                }
            });

            ui.add_space(6.0);
            egui::CollapsingHeader::new("Or Paste JSON / CSS / YAML / Hex Palette copied from Google")
                .default_open(false)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Template Name:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.paste_name).desired_width(200.0),
                        );
                        if ui.button("Parse & Apply Code Below").clicked() {
                            if self.paste_buffer.trim().is_empty()
                                && let Some(clip) = read_clipboard_text()
                            {
                                self.paste_buffer = clip;
                            }
                            match import_template_from_str(&self.paste_buffer, &self.paste_name) {
                                Ok(mut tpl) => {
                                    if !self.paste_name.trim().is_empty()
                                        && tpl.name == "Google Imported Theme"
                                    {
                                        tpl.name = self.paste_name.trim().to_string();
                                    }
                                    let _ = save_template_to_library(&tpl);
                                    self.refresh_saved_templates();
                                    self.apply_template(&tpl, ctx);
                                }
                                Err(err) => {
                                    self.status_note = format!("Could not parse pasted text: {err}");
                                }
                            }
                        }
                    });
                    ui.add_space(4.0);
                    ui.add(
                        egui::TextEdit::multiline(&mut self.paste_buffer)
                            .code_editor()
                            .desired_rows(5)
                            .desired_width(f32::INFINITY)
                            .hint_text(
                                "Paste Windows Terminal JSON, VS Code theme JSON, Waybar/YASB CSS, Base16 YAML, or #RRGGBB hex codes here...",
                            ),
                    );
                });
        });

        ui.add_space(10.0);

        // 2. Template Gallery (Saved User Templates + Built-in Starter Templates)
        let card = CardTheme::from_bar(&self.cfg.bar);
        let mut pending_apply: Option<UiTemplate> = None;
        let mut pending_delete: Option<PathBuf> = None;

        section_card(ui, card, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("2. UI Template Gallery")
                        .strong()
                        .size(15.0),
                );
                ui.label(
                    egui::RichText::new(format!("(Active: {})", self.cfg.bar.template_name))
                        .weak(),
                );
            });
            ui.add_space(6.0);

            if !self.saved_templates.is_empty() {
                ui.label(egui::RichText::new("Your Imported & Saved Templates:").strong());
                for (path, tpl) in &self.saved_templates {
                    ui.horizontal(|ui| {
                        draw_color_swatches(ui, tpl);
                        ui.strong(&tpl.name);
                        ui.label(
                            egui::RichText::new(format!(
                                "[{} • {}]",
                                tpl.style.label(),
                                tpl.source_format
                            ))
                            .small()
                            .weak(),
                        );
                        if ui.small_button("Apply").clicked() {
                            pending_apply = Some(tpl.clone());
                        }
                        if ui.small_button("Delete").clicked() {
                            pending_delete = Some(path.clone());
                        }
                    });
                }
                ui.add_space(6.0);
                ui.separator();
            }

            ui.label(egui::RichText::new("Built-in Layout & Theme Templates:").strong());
            for tpl in builtin_templates() {
                ui.horizontal(|ui| {
                    draw_color_swatches(ui, &tpl);
                    ui.label(&tpl.name);
                    ui.label(
                        egui::RichText::new(format!("[{}]", tpl.style.label()))
                            .small()
                            .weak(),
                    );
                    if ui.small_button("Apply").clicked() {
                        pending_apply = Some(tpl);
                    }
                });
            }

            ui.add_space(6.0);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label("Save Current Look:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.save_as_name)
                        .hint_text("My Custom Template")
                        .desired_width(170.0),
                );
                if ui.button("Save to Gallery").clicked() {
                    let name = if self.save_as_name.trim().is_empty() {
                        "Custom Template".to_string()
                    } else {
                        self.save_as_name.trim().to_string()
                    };
                    let tpl = UiTemplate::from_bar_config(&self.cfg.bar, &name);
                    match save_template_to_library(&tpl) {
                        Ok(_) => {
                            self.cfg.bar.template_name = name.clone();
                            self.refresh_saved_templates();
                            self.status_note = format!("Saved '{name}' to your Template Gallery.");
                        }
                        Err(err) => {
                            self.status_note = format!("Failed to save template: {err}");
                        }
                    }
                }
                if ui.button("Export (.toml / .json)...").clicked()
                    && let Some(out_path) = rfd::FileDialog::new()
                        .set_title("Export UI Template")
                        .set_file_name("my-lumedesk-template.toml")
                        .add_filter("TOML Template (*.toml)", &["toml"])
                        .add_filter("JSON Template (*.json)", &["json"])
                        .save_file()
                {
                    let tpl =
                        UiTemplate::from_bar_config(&self.cfg.bar, &self.cfg.bar.template_name);
                    match export_template_to_path(&tpl, &out_path) {
                        Ok(()) => {
                            self.status_note =
                                format!("Exported template to {}", out_path.display());
                        }
                        Err(err) => {
                            self.status_note = format!("Export failed: {err}");
                        }
                    }
                }
                if ui.button("Open Templates Folder").clicked()
                    && let Ok(dir) = AppConfig::templates_dir()
                {
                    let _ = fs::create_dir_all(&dir);
                    open_folder_in_explorer(&dir);
                }
            });
        });

        if let Some(path) = pending_delete {
            let _ = fs::remove_file(path);
            self.refresh_saved_templates();
        }
        if let Some(tpl) = pending_apply {
            self.apply_template(&tpl, ctx);
        }

        ui.add_space(10.0);

        // 3. Fine-Grained UI Layout, Colors & Font Controls
        let card = CardTheme::from_bar(&self.cfg.bar);
        let mut theme_edited = false;
        section_card(ui, card, |ui| {
            ui.label(
                egui::RichText::new("3. Fine-Tune Layout, Colors & Typography")
                    .strong()
                    .size(15.0),
            );
            ui.add_space(4.0);

            ui.checkbox(&mut self.cfg.bar.enabled, "Enable Native Top Status Bar");
            ui.add_space(4.0);

            ui.horizontal_wrapped(|ui| {
                ui.label("Bar UI Layout:");
                theme_edited |= ui
                    .selectable_value(
                        &mut self.cfg.bar.style,
                        BarStyle::DockedFull,
                        "Docked Full",
                    )
                    .changed();
                theme_edited |= ui
                    .selectable_value(
                        &mut self.cfg.bar.style,
                        BarStyle::FloatingPill,
                        "Floating Pill",
                    )
                    .changed();
                theme_edited |= ui
                    .selectable_value(
                        &mut self.cfg.bar.style,
                        BarStyle::SegmentedIslands,
                        "3 Islands (YASB/Hyprland)",
                    )
                    .changed();
            });

            ui.horizontal_wrapped(|ui| {
                ui.label("Workspace Style:");
                ui.selectable_value(
                    &mut self.cfg.bar.ws_style,
                    WorkspaceStyle::Numbers,
                    "1 2 3",
                );
                ui.selectable_value(
                    &mut self.cfg.bar.ws_style,
                    WorkspaceStyle::Roman,
                    "I II III",
                );
                ui.selectable_value(
                    &mut self.cfg.bar.ws_style,
                    WorkspaceStyle::Dots,
                    "● ◉ ○",
                );
                ui.selectable_value(
                    &mut self.cfg.bar.ws_style,
                    WorkspaceStyle::Kanji,
                    "一 二 三",
                );
            });

            ui.add_space(6.0);
            theme_edited |= color_row(ui, "Background:", &mut self.cfg.bar.bg_color);
            theme_edited |= color_row(ui, "Surface / Card:", &mut self.cfg.bar.surface_color);
            theme_edited |= color_row(ui, "Foreground Text:", &mut self.cfg.bar.fg_color);
            theme_edited |= color_row(ui, "Accent:", &mut self.cfg.bar.accent_color);
            theme_edited |=
                color_row(ui, "Active Workspace:", &mut self.cfg.bar.active_ws_color);
            theme_edited |= color_row(ui, "Border:", &mut self.cfg.bar.border_color);

            ui.add_space(6.0);
            ui.add(
                egui::Slider::new(&mut self.cfg.bar.height, 24..=48)
                    .text("Bar Height")
                    .suffix(" px"),
            );
            let mut opacity_pct = (self.cfg.bar.opacity as f32 / 255.0 * 100.0).round() as u32;
            if ui
                .add(
                    egui::Slider::new(&mut opacity_pct, 40..=100)
                        .text("Opacity")
                        .suffix("%"),
                )
                .changed()
            {
                self.cfg.bar.opacity = ((opacity_pct as f32 / 100.0) * 255.0).round() as u8;
            }
            theme_edited |= ui
                .add(
                    egui::Slider::new(&mut self.cfg.bar.corner_radius, 0.0..=20.0)
                        .text("Corner Radius")
                        .suffix(" px"),
                )
                .changed();
            ui.add(
                egui::Slider::new(&mut self.cfg.bar.border_width, 0.0..=3.0)
                    .text("Border Width")
                    .suffix(" px"),
            );
            if self.cfg.bar.style != BarStyle::DockedFull {
                ui.add(
                    egui::Slider::new(&mut self.cfg.bar.margin_x, 0..=48)
                        .text("Side Margin")
                        .suffix(" px"),
                );
                ui.add(
                    egui::Slider::new(&mut self.cfg.bar.margin_top, 0..=20)
                        .text("Top Floating Gap")
                        .suffix(" px"),
                );
            }

            ui.horizontal(|ui| {
                ui.label("Font Family:");
                ui.add(egui::TextEdit::singleline(&mut self.cfg.bar.font_family).desired_width(180.0));
                ui.add(
                    egui::Slider::new(&mut self.cfg.bar.font_size, 10.0..=18.0)
                        .text("Size")
                        .suffix(" pt"),
                );
            });
        });

        if theme_edited {
            apply_dynamic_egui_theme(ctx, &self.cfg.bar);
        }
    }

    fn draw_system_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("System & Keyboard Shortcuts");
        ui.label(
            egui::RichText::new(
                "Startup persistence, config directory access, and global Linux-style hotkey reference.",
            )
            .weak(),
        );
        ui.add_space(10.0);

        let card = CardTheme::from_bar(&self.cfg.bar);
        section_card(ui, card, |ui| {
            let mut startup = self.cfg.system.run_on_startup;
            if ui
                .checkbox(
                    &mut startup,
                    "Run LumeDesk automatically on Windows Startup (HKCU Registry)",
                )
                .changed()
            {
                self.toggle_startup(startup);
            }

            ui.add_space(6.0);
            let config_path = AppConfig::config_path()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "config.toml".into());
            ui.horizontal(|ui| {
                ui.label("Config File:");
                ui.monospace(&config_path);
            });
            ui.add_space(4.0);
            if ui.button("Open Config Folder").clicked()
                && let Ok(dir) = AppConfig::config_dir()
            {
                open_folder_in_explorer(&dir);
            }
        });

        ui.add_space(10.0);

        let card = CardTheme::from_bar(&self.cfg.bar);
        section_card(ui, card, |ui| {
            ui.label(egui::RichText::new("Global Shortcuts").strong());
            ui.add_space(4.0);
            let shortcuts = [
                ("Alt + H / J / K / L", "Focus Left / Down / Up / Right tiled window"),
                ("Alt + 1 .. 9", "Switch to Virtual Workspace 1 – 9"),
                ("Alt + Shift + 1 .. 9", "Move focused window to Workspace 1 – 9"),
                ("Alt + Q", "Close focused window"),
                ("Alt + F", "Toggle Floating mode for focused window"),
                ("Alt + Space", "Open / close Quick App Launcher"),
                ("Alt + P", "Pause / Resume Live Wallpaper"),
                ("Alt + Shift + R", "Hot-reload config.toml and re-tile"),
            ];
            egui::Grid::new("shortcuts_grid")
                .num_columns(2)
                .spacing([20.0, 6.0])
                .striped(true)
                .show(ui, |ui| {
                    for (key, desc) in shortcuts {
                        ui.monospace(egui::RichText::new(key).strong());
                        ui.label(desc);
                        ui.end_row();
                    }
                });
        });
    }
}

impl eframe::App for SettingsApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let [ac_r, ac_g, ac_b] = parse_hex_color(&self.cfg.bar.accent_color);
        let accent_c32 = egui::Color32::from_rgb(ac_r, ac_g, ac_b);
        let [bg_r, bg_g, bg_b] = parse_hex_color(&self.cfg.bar.bg_color);
        let btn_text_c32 = if (0.2126 * ac_r as f32 + 0.7152 * ac_g as f32 + 0.0722 * ac_b as f32)
            > 140.0
        {
            egui::Color32::from_rgb(bg_r.min(20), bg_g.min(25), bg_b.min(35))
        } else {
            egui::Color32::WHITE
        };

        egui::Panel::left("lumedesk_sidebar")
            .resizable(false)
            .default_size(185.0)
            .show(ui, |ui| {
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new("LumeDesk")
                        .size(21.0)
                        .strong()
                        .color(accent_c32),
                );
                ui.label(
                    egui::RichText::new(format!("Theme: {}", self.cfg.bar.template_name))
                        .small()
                        .weak(),
                );
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);

                nav_button(ui, &mut self.tab, SettingsTab::Wallpaper, "Wallpaper");
                nav_button(ui, &mut self.tab, SettingsTab::Tiling, "Tiling & Layout");
                nav_button(
                    ui,
                    &mut self.tab,
                    SettingsTab::TemplatesAndAppearance,
                    "UI Templates & Bar",
                );
                nav_button(ui, &mut self.tab, SettingsTab::System, "System & Shortcuts");

                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new("Closing this window frees 100% of GUI RAM.")
                            .small()
                            .weak(),
                    );
                });
            });

        egui::Panel::bottom("lumedesk_footer")
            .resizable(false)
            .show(ui, |ui| {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&self.status_note).small().weak());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let apply_btn = egui::Button::new(
                            egui::RichText::new("Apply & Reload")
                                .strong()
                                .color(btn_text_c32),
                        )
                        .fill(accent_c32);

                        if ui.add(apply_btn).clicked() {
                            self.apply_and_reload(&ctx);
                        }
                        if ui.button("Reset Defaults").clicked() {
                            self.cfg = AppConfig::default();
                            self.sync_egui_look(&ctx);
                            self.status_note =
                                "Defaults restored in editor — click Apply & Reload to save.".into();
                        }
                    });
                });
                ui.add_space(4.0);
            });

        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.add_space(6.0);
                match self.tab {
                    SettingsTab::Wallpaper => self.draw_wallpaper_tab(ui, &ctx),
                    SettingsTab::Tiling => self.draw_tiling_tab(ui),
                    SettingsTab::TemplatesAndAppearance => {
                        self.draw_templates_and_appearance_tab(ui, &ctx);
                    }
                    SettingsTab::System => self.draw_system_tab(ui),
                }
                ui.add_space(8.0);
            });
        });
    }
}

fn nav_button(ui: &mut egui::Ui, current: &mut SettingsTab, target: SettingsTab, label: &str) {
    let selected = *current == target;
    let btn = egui::Button::selectable(selected, egui::RichText::new(label).size(14.0))
        .min_size(egui::vec2(165.0, 32.0));
    if ui.add(btn).clicked() {
        *current = target;
    }
    ui.add_space(4.0);
}

#[derive(Clone, Copy)]
struct CardTheme {
    surface: [u8; 3],
    border: [u8; 3],
    radius: u8,
}

impl CardTheme {
    fn from_bar(bar: &BarConfig) -> Self {
        Self {
            surface: parse_hex_color(&bar.surface_color),
            border: parse_hex_color(&bar.border_color),
            radius: bar.corner_radius.clamp(4.0, 16.0) as u8,
        }
    }
}

fn section_card(
    ui: &mut egui::Ui,
    theme: CardTheme,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let [sr, sg, sb] = theme.surface;
    let [br, bg, bb] = theme.border;

    egui::Frame::group(ui.style())
        .fill(egui::Color32::from_rgb(sr, sg, sb))
        .stroke(egui::Stroke::new(
            1.0,
            egui::Color32::from_rgba_unmultiplied(br, bg, bb, 85),
        ))
        .corner_radius(theme.radius)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add_contents(ui);
        });
}

fn draw_color_swatches(ui: &mut egui::Ui, tpl: &UiTemplate) {
    for hex in [&tpl.bg_color, &tpl.accent_color, &tpl.active_ws_color, &tpl.fg_color] {
        let [r, g, b] = parse_hex_color(hex);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, 3.0, egui::Color32::from_rgb(r, g, b));
    }
}

fn color_row(ui: &mut egui::Ui, label: &str, hex: &mut String) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        let mut rgb = parse_hex_color(hex);
        if ui.color_edit_button_srgb(&mut rgb).changed() {
            *hex = format_hex_color(rgb);
            changed = true;
        }
        if ui
            .add(egui::TextEdit::singleline(hex).desired_width(84.0))
            .changed()
        {
            changed = true;
        }
    });
    changed
}

/// Applies the active UI Template's color palette & rounding directly to the Settings GUI window!
fn apply_dynamic_egui_theme(ctx: &egui::Context, bar: &BarConfig) {
    let [bg_r, bg_g, bg_b] = parse_hex_color(&bar.bg_color);
    let [sf_r, sf_g, sf_b] = parse_hex_color(&bar.surface_color);
    let [fg_r, fg_g, fg_b] = parse_hex_color(&bar.fg_color);
    let [ac_r, ac_g, ac_b] = parse_hex_color(&bar.accent_color);

    let is_light =
        (0.2126 * bg_r as f32 + 0.7152 * bg_g as f32 + 0.0722 * bg_b as f32) > 150.0;
    let mut visuals = if is_light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };

    let bg_c = egui::Color32::from_rgb(bg_r, bg_g, bg_b);
    let sf_c = egui::Color32::from_rgb(sf_r, sf_g, sf_b);
    let fg_c = egui::Color32::from_rgb(fg_r, fg_g, fg_b);
    let ac_c = egui::Color32::from_rgb(ac_r, ac_g, ac_b);

    visuals.window_fill = bg_c;
    visuals.panel_fill = bg_c;
    visuals.faint_bg_color = sf_c;
    visuals.extreme_bg_color = egui::Color32::from_rgb(
        bg_r.saturating_sub(6),
        bg_g.saturating_sub(6),
        bg_b.saturating_sub(6),
    );
    visuals.override_text_color = Some(fg_c);
    visuals.selection.bg_fill = egui::Color32::from_rgba_unmultiplied(ac_r, ac_g, ac_b, 95);
    visuals.selection.stroke = egui::Stroke::new(1.0, ac_c);
    visuals.hyperlink_color = ac_c;
    visuals.widgets.inactive.bg_fill = sf_c;
    ctx.set_visuals(visuals);
}

/// Dynamically loads a user-imported `.ttf` / `.otf` Google Font into `egui`!
fn apply_custom_egui_font(ctx: &egui::Context, font_path: Option<&Path>) {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(path) = font_path
        && let Ok(bytes) = fs::read(path)
    {
        fonts.font_data.insert(
            "custom_google_font".to_owned(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        if let Some(prop) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            prop.insert(0, "custom_google_font".to_owned());
        }
    }
    ctx.set_fonts(fonts);
}

fn open_folder_in_explorer(dir: &Path) {
    open_url_or_path(&dir.to_string_lossy());
}

fn open_url_or_path(target: &str) {
    let mut wide: Vec<u16> = target.encode_utf16().collect();
    wide.push(0);
    // SAFETY: Standard Win32 `ShellExecuteW` opening an HTTPS URL or local folder in default handler.
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Brings an already-open `LumeDesk Settings` GUI window to the foreground if one exists.
pub fn focus_existing_gui_window() -> bool {
    let mut wide: Vec<u16> = GUI_WINDOW_TITLE.encode_utf16().collect();
    wide.push(0);
    // SAFETY: Looks up existing Settings GUI window by exact title and restores focus.
    unsafe {
        if let Ok(hwnd) = FindWindowW(PCWSTR::null(), PCWSTR(wide.as_ptr()))
            && !hwnd.0.is_null()
        {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
            return true;
        }
    }
    false
}

/// Launches the on-demand `eframe`/`egui` Settings GUI (`lumedesk.exe --gui`).
pub fn run_settings_gui() -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([840.0, 620.0])
            .with_min_inner_size([700.0, 500.0])
            .with_title(GUI_WINDOW_TITLE),
        ..Default::default()
    };

    eframe::run_native(
        GUI_WINDOW_TITLE,
        options,
        Box::new(|cc| Ok(Box::new(SettingsApp::new(cc)))),
    )
    .map_err(|err| AppError::Gui(format!("Failed to start Settings GUI: {err}")))
}
