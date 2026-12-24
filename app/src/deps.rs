//! Settings & Dependency Manager window backed by ModernRust semantic components.
//!
//! Provides live version/path inspection for Syllabary's libraries and CLI toolchain
//! (`modernui`, `cargo`, `rustup`, `agy`), one-click "Update All Dependencies & Libraries"
//! and per-component updates with real-time streamed output, Windows file-lock detection,
//! and an offline fallback PowerShell script (`scripts/update_deps.ps1`).

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui::{self, CornerRadius, FontId, Frame, Margin, RichText, Stroke};
use modernrust::{
    fluent_switch, modern_button, progress_bar, section_card, ButtonVariant, Icon, Role,
    ThemePalette, ThemePreset,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DepStatus {
    Ready,
    Missing,
    Queued,
    Updating,
    Updated,
    UpToDate,
    Warning,
    Error,
}

impl DepStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ready => "READY",
            Self::Missing => "MISSING",
            Self::Queued => "QUEUED",
            Self::Updating => "UPDATING…",
            Self::Updated => "UPDATED",
            Self::UpToDate => "UP TO DATE",
            Self::Warning => "WARNING",
            Self::Error => "ERROR",
        }
    }

    pub fn role(self) -> Role {
        match self {
            Self::Ready | Self::Updated | Self::UpToDate => Role::Success,
            Self::Queued | Self::Updating => Role::Info,
            Self::Missing | Self::Warning => Role::Warning,
            Self::Error => Role::Danger,
        }
    }
}

#[derive(Clone, Debug)]
pub struct DepEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub path: String,
    pub detail: String,
    pub status: DepStatus,
    pub note: String,
}

#[derive(Debug)]
pub enum DepEvent {
    Snapshot(Vec<DepEntry>),
    TargetStart(String),
    LogLine(String),
    TargetDone {
        id: String,
        status: DepStatus,
        version: String,
        note: String,
    },
    AllDone {
        deps: Vec<DepEntry>,
        summary: String,
        ok: bool,
    },
}

pub struct DepManagerState {
    pub open: bool,
    pub deps: Vec<DepEntry>,
    pub logs: Vec<String>,
    pub busy: bool,
    pub refreshing: bool,
    pub progress: f32,
    pub rx: Option<Receiver<DepEvent>>,
    pub initialized: bool,
}

impl Default for DepManagerState {
    fn default() -> Self {
        Self {
            open: false,
            deps: Vec::new(),
            logs: Vec::new(),
            busy: false,
            refreshing: false,
            progress: 0.0,
            rx: None,
            initialized: false,
        }
    }
}

impl DepManagerState {
    pub fn open_and_refresh(&mut self, ctx: &egui::Context) {
        self.open = true;
        if !self.initialized && !self.busy && !self.refreshing {
            self.start_refresh(ctx);
        }
    }

    pub fn start_refresh(&mut self, ctx: &egui::Context) {
        if self.busy || self.refreshing {
            return;
        }
        self.refreshing = true;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx_clone = ctx.clone();
        std::thread::spawn(move || {
            let snap = inspect_all_deps();
            let _ = tx.send(DepEvent::Snapshot(snap));
            ctx_clone.request_repaint();
        });
    }

    pub fn start_update(&mut self, targets: Vec<String>, ctx: &egui::Context) {
        if self.busy || self.refreshing || targets.is_empty() {
            return;
        }
        self.busy = true;
        self.progress = 0.05;
        for dep in &mut self.deps {
            if targets.iter().any(|t| t == "all" || t == &dep.id) {
                dep.status = DepStatus::Queued;
                dep.note = "Queued for update…".into();
            }
        }
        self.logs.push(format!(
            "── Starting update ({}) ──",
            targets.join(", ")
        ));
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx_clone = ctx.clone();
        std::thread::spawn(move || {
            run_update_worker(targets, &tx, &ctx_clone);
        });
    }

    /// Polls background inspection/update events. Returns an optional `(title, message, role)` toast on completion.
    pub fn poll(&mut self) -> Option<(String, String, Role)> {
        let mut finished_toast = None;
        let mut clear_rx = false;
        if let Some(rx) = self.rx.as_ref() {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    DepEvent::Snapshot(snap) => {
                        self.deps = snap;
                        self.refreshing = false;
                        self.initialized = true;
                        clear_rx = true;
                    }
                    DepEvent::TargetStart(id) => {
                        if let Some(d) = self.deps.iter_mut().find(|d| d.id == id) {
                            d.status = DepStatus::Updating;
                            d.note = "Running update…".into();
                        }
                    }
                    DepEvent::LogLine(line) => {
                        self.logs.push(line);
                        if self.logs.len() > 600 {
                            let drain = self.logs.len() - 600;
                            self.logs.drain(0..drain);
                        }
                    }
                    DepEvent::TargetDone {
                        id,
                        status,
                        version,
                        note,
                    } => {
                        if let Some(d) = self.deps.iter_mut().find(|d| d.id == id) {
                            d.status = status;
                            if !version.is_empty() {
                                d.version = version;
                            }
                            d.note = note;
                        }
                        let total = self.deps.len().max(1) as f32;
                        let done = self
                            .deps
                            .iter()
                            .filter(|d| !matches!(d.status, DepStatus::Queued | DepStatus::Updating))
                            .count() as f32;
                        self.progress = (done / total).clamp(0.1, 0.95);
                    }
                    DepEvent::AllDone { deps, summary, ok } => {
                        self.deps = deps;
                        self.busy = false;
                        self.progress = 1.0;
                        self.initialized = true;
                        clear_rx = true;
                        finished_toast = Some((
                            if ok { "Dependencies Updated" } else { "Update Completed with Warnings" }.to_string(),
                            summary,
                            if ok { Role::Success } else { Role::Warning },
                        ));
                    }
                }
            }
        }
        if clear_rx {
            self.rx = None;
        }
        finished_toast
    }
}

fn find_app_dir() -> Option<PathBuf> {
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join("Cargo.toml").is_file() && cwd.join("src").is_dir() {
            return Some(cwd);
        }
        if cwd.join("app").join("Cargo.toml").is_file() {
            return Some(cwd.join("app"));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors() {
            if anc.join("Cargo.toml").is_file() && anc.join("src").is_dir() {
                return Some(anc.to_path_buf());
            }
            if anc.join("app").join("Cargo.toml").is_file() {
                return Some(anc.join("app"));
            }
        }
    }
    None
}

fn which_tool(name: &str) -> Option<String> {
    #[cfg(windows)]
    let probe = ("where", name);
    #[cfg(not(windows))]
    let probe = ("which", name);

    let out = Command::new(probe.0)
        .arg(probe.1)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn run_version_cmd(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().to_string());
    line.or_else(|| {
        let err = String::from_utf8_lossy(&out.stderr);
        err.lines()
            .find(|l| !l.trim().is_empty())
            .map(|l| l.trim().to_string())
    })
}

fn parse_cargo_toml_version(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("version") {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('=') {
                let v = rest.trim().trim_matches('"').trim_matches('\'');
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

pub fn inspect_all_deps() -> Vec<DepEntry> {
    let app_dir = find_app_dir();

    // 1. ModernUI (packages/modernrust) library
    let mr_local = app_dir
        .as_ref()
        .map(|d| d.join("../../ModernUI/packages/modernrust/Cargo.toml"));
    let (mr_ver, mr_path, mr_status, mr_detail) = match mr_local.as_ref().and_then(|p| {
        parse_cargo_toml_version(p).map(|v| (v, p.parent().unwrap_or(p).display().to_string()))
    }) {
        Some((v, p)) => (
            format!("v{v}"),
            p,
            DepStatus::Ready,
            "Unified ModernUI Rust/egui theme & Fluent icon library".to_string(),
        ),
        None => (
            "git (asteng88/ModernUI)".to_string(),
            app_dir
                .as_ref()
                .map_or_else(|| "Cargo.toml".into(), |d| d.join("Cargo.toml").display().to_string()),
            DepStatus::Ready,
            "Unified ModernUI Rust/egui theme & Fluent icon library".to_string(),
        ),
    };

    // 2. Cargo / Rustc
    let cargo_ver = run_version_cmd("cargo", &["--version"]);
    let rustc_ver = run_version_cmd("rustc", &["--version"]);
    let cargo_path = which_tool("cargo").unwrap_or_else(|| "Not found on PATH".into());
    let (cargo_status, cargo_ver_str, cargo_detail) = match (cargo_ver, rustc_ver) {
        (Some(cv), Some(rv)) => (DepStatus::Ready, cv, format!("{rv} · Updates Cargo.lock crates")),
        (Some(cv), None) => (DepStatus::Ready, cv, "Updates Cargo.lock dependencies".into()),
        _ => (DepStatus::Missing, "Not installed".into(), "Install Rust via rustup.rs".into()),
    };

    // 3. Rustup toolchain
    let rustup_ver = run_version_cmd("rustup", &["--version"]);
    let rustup_path = which_tool("rustup").unwrap_or_else(|| "Not found on PATH".into());
    let (rustup_status, rustup_ver_str) = match rustup_ver {
        Some(v) => (DepStatus::Ready, v),
        None => (DepStatus::Missing, "Not installed".into()),
    };

    // 4. Google Antigravity CLI (agy)
    let agy_ver = run_version_cmd("agy", &["--version"]);
    let agy_path = which_tool("agy").unwrap_or_else(|| "Not found on PATH".into());
    let (agy_status, agy_ver_str) = match agy_ver {
        Some(v) => (DepStatus::Ready, v),
        None => (DepStatus::Missing, "Not installed".into()),
    };

    vec![
        DepEntry {
            id: "modernui".into(),
            name: "ModernUI (Rust)".into(),
            version: mr_ver,
            path: mr_path,
            detail: mr_detail,
            status: mr_status,
            note: String::new(),
        },
        DepEntry {
            id: "cargo".into(),
            name: "Cargo Crates".into(),
            version: cargo_ver_str,
            path: cargo_path,
            detail: cargo_detail,
            status: cargo_status,
            note: String::new(),
        },
        DepEntry {
            id: "rustup".into(),
            name: "Rust Toolchain (rustup)".into(),
            version: rustup_ver_str,
            path: rustup_path,
            detail: "Manages stable Rust compiler & target toolchains".into(),
            status: rustup_status,
            note: String::new(),
        },
        DepEntry {
            id: "agy".into(),
            name: "Antigravity CLI (agy)".into(),
            version: agy_ver_str,
            path: agy_path,
            detail: "Optional CLI integration for agentic workflows".into(),
            status: agy_status,
            note: String::new(),
        },
    ]
}

pub fn is_windows_file_lock_error(output: &str) -> bool {
    let lower = output.to_ascii_lowercase();
    lower.contains("access is denied")
        || lower.contains("os error 5")
        || lower.contains("os error 32")
        || lower.contains("being used by another process")
        || lower.contains("permissionerror")
}

fn stream_command(
    program: &str,
    args: &[&str],
    cwd: Option<&Path>,
    tx: &Sender<DepEvent>,
    ctx: &egui::Context,
) -> Result<(bool, String), String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start `{program}`: {e}"))?;

    let mut combined = String::new();
    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            combined.push_str(&line);
            combined.push('\n');
            let _ = tx.send(DepEvent::LogLine(line));
            ctx.request_repaint();
        }
    }
    if let Some(stderr) = child.stderr.take() {
        let reader = BufReader::new(stderr);
        for line in reader.lines().map_while(Result::ok) {
            combined.push_str(&line);
            combined.push('\n');
            let _ = tx.send(DepEvent::LogLine(line));
            ctx.request_repaint();
        }
    }
    let status = child
        .wait()
        .map_err(|e| format!("Failed waiting for `{program}`: {e}"))?;
    Ok((status.success(), combined))
}

fn run_update_worker(targets: Vec<String>, tx: &Sender<DepEvent>, ctx: &egui::Context) {
    let all_ids = ["modernui", "cargo", "rustup", "agy"];
    let resolved: Vec<&str> = if targets.iter().any(|t| t == "all") {
        all_ids.to_vec()
    } else {
        all_ids
            .iter()
            .copied()
            .filter(|id| targets.iter().any(|t| t == id))
            .collect()
    };
    let app_dir = find_app_dir();
    let mut any_warning = false;

    for id in resolved {
        let _ = tx.send(DepEvent::TargetStart(id.into()));
        let _ = tx.send(DepEvent::LogLine(format!(">>> Updating {id}…")));
        ctx.request_repaint();

        let (status, note) = match id {
            "modernui" => match app_dir.as_deref() {
                Some(dir) => {
                    let modern_ui_root = dir.join("../../ModernUI");
                    let mut pulled = false;
                    if modern_ui_root.join(".git").exists() {
                        let _ = tx.send(DepEvent::LogLine(format!(
                            "Pulling latest ModernUI from {}…",
                            modern_ui_root.display()
                        )));
                        if let Ok((true, out)) =
                            stream_command("git", &["pull", "--ff-only"], Some(&modern_ui_root), tx, ctx)
                        {
                            if !out.contains("Already up to date") {
                                pulled = true;
                            }
                        }
                    }
                    match stream_command("cargo", &["update", "-p", "modernrust"], Some(dir), tx, ctx) {
                        Ok((true, out)) => {
                            if pulled || out.contains("Updating") {
                                (DepStatus::Updated, "ModernUI updated".into())
                            } else {
                                (DepStatus::UpToDate, "Already up to date".into())
                            }
                        }
                        Ok((false, out)) if is_windows_file_lock_error(&out) => {
                            any_warning = true;
                            (DepStatus::Warning, "File locked — close app & run scripts/update_deps.ps1".into())
                        }
                        Ok((false, _)) => {
                            any_warning = true;
                            (DepStatus::Error, "ModernUI cargo update failed (see log)".into())
                        }
                        Err(e) => {
                            any_warning = true;
                            (DepStatus::Error, e)
                        }
                    }
                }
                None => {
                    any_warning = true;
                    (DepStatus::Warning, "Run scripts/update_deps.ps1 from repo root".into())
                }
            },
            "cargo" => match app_dir.as_deref() {
                Some(dir) => match stream_command("cargo", &["update"], Some(dir), tx, ctx) {
                    Ok((true, out)) => {
                        if out.contains("Updating") {
                            (DepStatus::Updated, "Cargo.lock updated".into())
                        } else {
                            (DepStatus::UpToDate, "All crates up to date".into())
                        }
                    }
                    Ok((false, out)) if is_windows_file_lock_error(&out) => {
                        any_warning = true;
                        (DepStatus::Warning, "File locked — close app & run scripts/update_deps.ps1".into())
                    }
                    Ok((false, _)) => {
                        any_warning = true;
                        (DepStatus::Error, "cargo update failed (see log)".into())
                    }
                    Err(e) => {
                        any_warning = true;
                        (DepStatus::Error, e)
                    }
                },
                None => {
                    any_warning = true;
                    (DepStatus::Warning, "Run scripts/update_deps.ps1 from repo root".into())
                }
            },
            "rustup" => {
                if which_tool("rustup").is_none() {
                    (DepStatus::Missing, "rustup not found on PATH".into())
                } else {
                    match stream_command("rustup", &["update"], None, tx, ctx) {
                        Ok((true, out)) => {
                            if out.contains("unchanged") && !out.contains("updated") {
                                (DepStatus::UpToDate, "Toolchain already up to date".into())
                            } else {
                                (DepStatus::Updated, "Rust toolchain updated".into())
                            }
                        }
                        Ok((false, out)) if is_windows_file_lock_error(&out) => {
                            any_warning = true;
                            (DepStatus::Warning, "File locked — close app & run scripts/update_deps.ps1".into())
                        }
                        Ok((false, _)) => {
                            any_warning = true;
                            (DepStatus::Error, "rustup update failed (see log)".into())
                        }
                        Err(e) => {
                            any_warning = true;
                            (DepStatus::Error, e)
                        }
                    }
                }
            }
            "agy" => {
                if which_tool("agy").is_none() {
                    (DepStatus::Missing, "agy CLI not installed".into())
                } else {
                    match stream_command("agy", &["update"], None, tx, ctx) {
                        Ok((true, out)) => {
                            let lower = out.to_ascii_lowercase();
                            if lower.contains("already") || lower.contains("up to date") {
                                (DepStatus::UpToDate, "Already up to date".into())
                            } else {
                                (DepStatus::Updated, "agy CLI updated".into())
                            }
                        }
                        Ok((false, out)) if is_windows_file_lock_error(&out) => {
                            any_warning = true;
                            (DepStatus::Warning, "File locked — run scripts/update_deps.ps1".into())
                        }
                        Ok((false, _)) => {
                            any_warning = true;
                            (DepStatus::Warning, "agy update returned non-zero (see log)".into())
                        }
                        Err(e) => {
                            any_warning = true;
                            (DepStatus::Error, e)
                        }
                    }
                }
            }
            _ => (DepStatus::UpToDate, String::new()),
        };

        let _ = tx.send(DepEvent::TargetDone {
            id: id.into(),
            status,
            version: String::new(),
            note,
        });
        ctx.request_repaint();
    }

    let fresh = inspect_all_deps();
    let _ = tx.send(DepEvent::LogLine("── Update sequence finished ──".into()));
    let _ = tx.send(DepEvent::AllDone {
        deps: fresh,
        summary: if any_warning {
            "Finished with warnings — see log or run scripts/update_deps.ps1.".into()
        } else {
            "All selected dependencies & libraries are up to date.".into()
        },
        ok: !any_warning,
    });
    ctx.request_repaint();
}

/// Renders the standalone **Settings & Dependency Manager** `egui::Window` using ModernRust components.
pub fn show_settings_window(app: &mut crate::app::App, ctx: &egui::Context) {
    if !app.dep_mgr.open {
        return;
    }
    let palette = app.mr_palette();

    // Allow ESC to close when no update is running
    if !app.dep_mgr.busy && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.dep_mgr.open = false;
        return;
    }

    let mut open = app.dep_mgr.open;
    let mut picked_theme: Option<ThemePreset> = None;
    let mut update_targets: Option<Vec<String>> = None;
    let mut do_refresh = false;
    let mut cfg = app.cfg.clone();

    egui::Window::new("Settings & Dependency Manager")
        .id(egui::Id::unique("syllabary-settings-dep-window"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(740.0)
        .default_height(640.0)
        .min_size([680.0, 540.0])
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_min_size(egui::vec2(660.0, 510.0));
            egui::ScrollArea::vertical()
                .id_salt("settings-dep-window-scroll")
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.0;

                    // ── 1. Unified ModernUI Theme Selector ──────────────────────
                    section_card(ui, &palette, Some("Appearance & ModernUI Themes"), |ui| {
                        ui.label(
                            RichText::new("Select a ModernUI theme. Changes apply live and persist automatically.")
                                .size(12.0)
                                .color(palette.fg_muted),
                        );
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                            for &preset in crate::theme::AVAILABLE_THEMES {
                                let is_cur = app.theme.preset == preset;
                                let p = preset.palette();
                                let btn_w = (preset.label().len() as f32 * 7.0 + 34.0).max(96.0);
                                let (rect, resp) = ui.allocate_exact_size(egui::vec2(btn_w, 28.0), egui::Sense::click());
                                let fill = if is_cur {
                                    palette.role_subtle_bg(Role::Primary)
                                } else if resp.hovered() {
                                    palette.surface_hover
                                } else {
                                    palette.surface_alt
                                };
                                let border = if is_cur { palette.primary } else { palette.border };
                                ui.painter().rect_filled(rect, CornerRadius::same(14), fill);
                                ui.painter().rect_stroke(
                                    rect,
                                    CornerRadius::same(14),
                                    Stroke::new(if is_cur { 1.5 } else { 1.0 }, border),
                                    egui::StrokeKind::Inside,
                                );
                                // Swatch dot showing theme accent & dark/light ring
                                let dot_center = egui::pos2(rect.min.x + 14.0, rect.center().y);
                                ui.painter().circle_filled(dot_center, 5.5, p.primary);
                                ui.painter().circle_stroke(dot_center, 5.5, Stroke::new(1.0, p.bg));
                                ui.painter().text(
                                    egui::pos2(rect.min.x + 25.0, rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    preset.label(),
                                    FontId::proportional(11.8),
                                    if is_cur { palette.primary } else { palette.fg },
                                );
                                if resp.clicked() && !is_cur {
                                    picked_theme = Some(preset);
                                }
                            }
                        });
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(18.0, 6.0);
                            fluent_switch(ui, &palette, "Duotone icons", &mut cfg.duotone_icons)
                                .on_hover_text("Switch between two-color Fluent Duotone icons and single-color Monochrome icons");
                            fluent_switch(ui, &palette, "Show splash screen at startup", &mut cfg.show_splash);
                            fluent_switch(ui, &palette, "Show margin guides", &mut cfg.margin_guides);
                            fluent_switch(ui, &palette, "Live word count", &mut cfg.live_word_count);
                            fluent_switch(ui, &palette, "Spell check", &mut cfg.spellcheck);
                        });
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Justification mode:").size(12.5).color(palette.fg))
                                .on_hover_text("Full = classic line-by-line justification. Smart = Knuth-Plass Paragraph Composer with word-space shrinking & subtle letter-spacing balance.");
                            let mut just_sel = if cfg.smart_justify { 1 } else { 0 };
                            if crate::templates::wide_segmented_pill(
                                ui,
                                &palette,
                                "dep_win_justify_mode",
                                &["Full", "Smart"],
                                &mut just_sel,
                            ) {
                                cfg.smart_justify = just_sel == 1;
                            }
                        });
                    });

                    // ── 2. Dependency Manager ──────────────────────────────────
                    section_card(ui, &palette, Some("Dependency & Toolchain Manager"), |ui| {
                        let busy = app.dep_mgr.busy || app.dep_mgr.refreshing;
                        ui.horizontal_wrapped(|ui| {
                            ui.add_enabled_ui(!busy, |ui| {
                                if modern_button(
                                    ui,
                                    &palette,
                                    "Update All Dependencies & Libraries",
                                    Role::Primary,
                                    ButtonVariant::Filled,
                                    Some(Icon::Refresh),
                                )
                                .clicked()
                                {
                                    update_targets = Some(vec!["all".into()]);
                                }
                                if modern_button(
                                    ui,
                                    &palette,
                                    "Refresh Versions",
                                    Role::Secondary,
                                    ButtonVariant::Outline,
                                    Some(Icon::Refresh),
                                )
                                .clicked()
                                {
                                    do_refresh = true;
                                }
                            });
                        });

                        if app.dep_mgr.busy {
                            ui.add_space(6.0);
                            progress_bar(ui, &palette, app.dep_mgr.progress, Role::Primary, true);
                        }

                        ui.add_space(8.0);
                        if app.dep_mgr.deps.is_empty() {
                            ui.label(
                                RichText::new("Inspecting installed libraries and CLI versions…")
                                    .size(12.0)
                                    .color(palette.fg_muted),
                            );
                        } else {
                            let deps_snapshot = app.dep_mgr.deps.clone();
                            let col_w = ((ui.available_width() - 10.0) * 0.5).max(260.0);
                            egui::Grid::new("dep-cards-grid")
                                .num_columns(2)
                                .spacing(egui::vec2(10.0, 10.0))
                                .show(ui, |ui| {
                                    for (idx, dep) in deps_snapshot.iter().enumerate() {
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(col_w, 0.0),
                                            egui::Layout::top_down(egui::Align::Min),
                                            |ui| {
                                                render_dep_card(ui, &palette, dep, busy, &mut update_targets);
                                            },
                                        );
                                        if idx % 2 == 1 {
                                            ui.end_row();
                                        }
                                    }
                                });
                        }
                    });

                    // ── 3. Live Update Output Log ──────────────────────────────
                    section_card(ui, &palette, Some("Live Update Output Log"), |ui| {
                        Frame::new()
                            .fill(palette.input_bg)
                            .stroke(Stroke::new(1.0, palette.border))
                            .corner_radius(CornerRadius::same(palette.radius_sm))
                            .inner_margin(Margin::same(8))
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .id_salt("dep-mgr-log-scroll")
                                    .max_height(150.0)
                                    .stick_to_bottom(true)
                                    .show(ui, |ui| {
                                        ui.set_min_width(ui.available_width());
                                        if app.dep_mgr.logs.is_empty() {
                                            ui.label(
                                                RichText::new("No update activity yet. Click Update All or an individual Update button to stream live output.")
                                                    .monospace()
                                                    .size(11.0)
                                                    .color(palette.fg_muted),
                                            );
                                        } else {
                                            for line in &app.dep_mgr.logs {
                                                ui.label(
                                                    RichText::new(line)
                                                        .monospace()
                                                        .size(11.0)
                                                        .color(palette.fg),
                                                );
                                            }
                                        }
                                    });
                            });
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Offline / locked-file fallback: close Syllabary and run `scripts/update_deps.ps1` in PowerShell.")
                                .size(11.0)
                                .color(palette.fg_muted),
                        );
                    });
                });
        });

    if !app.dep_mgr.busy {
        app.dep_mgr.open = open;
    }

    if let Some(preset) = picked_theme {
        app.act(crate::app::Action::SetTheme(preset));
    }

    if cfg.duotone_icons != app.cfg.duotone_icons {
        app.apply_duotone_icons(cfg.duotone_icons);
    }
    if cfg.smart_justify != app.cfg.smart_justify {
        app.apply_smart_justify(cfg.smart_justify);
    }
    let cfg_changed = cfg.show_splash != app.cfg.show_splash
        || cfg.margin_guides != app.cfg.margin_guides
        || cfg.live_word_count != app.cfg.live_word_count
        || cfg.spellcheck != app.cfg.spellcheck;
    if cfg_changed {
        app.cfg.show_splash = cfg.show_splash;
        app.cfg.margin_guides = cfg.margin_guides;
        app.cfg.live_word_count = cfg.live_word_count;
        app.cfg.spellcheck = cfg.spellcheck;
        app.save_config();
    }

    if do_refresh {
        app.dep_mgr.start_refresh(ctx);
    }
    if let Some(targets) = update_targets {
        app.dep_mgr.start_update(targets, ctx);
    }
}

fn render_dep_card(
    ui: &mut egui::Ui,
    palette: &ThemePalette,
    dep: &DepEntry,
    busy: bool,
    update_targets: &mut Option<Vec<String>>,
) {
    Frame::new()
        .fill(palette.surface_alt)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(palette.radius_md))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(&dep.name).strong().size(13.0).color(palette.fg));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let role = dep.status.role();
                    Frame::new()
                        .fill(palette.role_subtle_bg(role))
                        .stroke(Stroke::new(1.0, palette.role_color(role).gamma_multiply(0.5)))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(7, 2))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(dep.status.label())
                                    .size(10.0)
                                    .strong()
                                    .color(palette.role_color(role)),
                            );
                        });
                });
            });
            ui.add_space(3.0);
            ui.label(
                RichText::new(&dep.version)
                    .monospace()
                    .size(11.0)
                    .color(palette.fg),
            );
            ui.label(
                RichText::new(&dep.path)
                    .monospace()
                    .size(10.0)
                    .color(palette.fg_muted),
            );
            ui.label(
                RichText::new(&dep.detail)
                    .size(11.0)
                    .color(palette.fg_muted),
            );
            if !dep.note.is_empty() {
                ui.label(
                    RichText::new(&dep.note)
                        .size(10.5)
                        .color(palette.role_color(dep.status.role())),
                );
            }
            ui.add_space(4.0);
            ui.add_enabled_ui(!busy, |ui| {
                if modern_button(
                    ui,
                    palette,
                    "Update",
                    Role::Primary,
                    ButtonVariant::Outline,
                    Some(Icon::Download),
                )
                .clicked()
                {
                    *update_targets = Some(vec![dep.id.clone()]);
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_windows_file_lock_messages() {
        assert!(is_windows_file_lock_error("Error: Access is denied. (os error 5)"));
        assert!(is_windows_file_lock_error("The process cannot access the file because it is being used by another process (os error 32)"));
        assert!(!is_windows_file_lock_error("Updating crates.io index"));
    }

    #[test]
    fn inspect_all_deps_returns_expected_targets() {
        let deps = inspect_all_deps();
        assert_eq!(deps.len(), 4);
        assert_eq!(deps[0].id, "modernui");
        assert_eq!(deps[1].id, "cargo");
        assert_eq!(deps[2].id, "rustup");
        assert_eq!(deps[3].id, "agy");
    }
}
