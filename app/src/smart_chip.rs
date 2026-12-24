//! Per-chip Smart Chip styling, icon toggle, color/gradient customization, and ModernUI Designer.

use crate::doc::{font_count, font_name, CharStyle, Document, Pos};
use eframe::egui::{self, Color32, Frame, Margin, RichText, Stroke, Vec2};
use serde::{Deserialize, Serialize};

/// All built-in Smart Chip kinds `(kind_id, display_name)`.
pub const CHIP_KINDS: &[(&str, &str)] = &[
    ("today", "Today's Date (@today)"),
    ("tomorrow", "Tomorrow's Date (@tomorrow)"),
    ("yesterday", "Yesterday's Date (@yesterday)"),
    ("person", "Person (@person)"),
    ("status_not_started", "Status: Not started"),
    ("status_in_progress", "Status: In progress"),
    ("status_review", "Status: Under review"),
    ("status_approved", "Status: Approved"),
    ("priority_low", "Priority: Low"),
    ("priority_med", "Priority: Medium"),
    ("priority_high", "Priority: High"),
    ("timer", "Focus Timer"),
];

/// Persistent formatting and color configuration for a single Smart Chip kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartChipStyle {
    pub kind: String,
    #[serde(default = "default_true")]
    pub show_icon: bool,
    #[serde(default)]
    pub icon: String,
    pub fg: [u8; 3],
    pub bg: [u8; 3],
    /// When true, renders the chip with NO pill background (transparent).
    #[serde(default)]
    pub transparent_bg: bool,
    #[serde(default)]
    pub bg_to: Option<[u8; 3]>,
    #[serde(default = "default_chip_font")]
    pub font: u16,
    #[serde(default = "default_chip_size")]
    pub size_pt: f32,
    #[serde(default = "default_true")]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub underline: bool,
    /// `0` = normal, `1` = ALL CAPS, `2` = Small Caps
    #[serde(default)]
    pub caps: u8,
}

fn default_true() -> bool {
    true
}
fn default_chip_font() -> u16 {
    1
}
fn default_chip_size() -> f32 {
    10.5
}

/// Built-in default style for any Smart Chip `kind`.
pub fn default_chip_style(kind: &str) -> SmartChipStyle {
    let (icon, bg, fg): (&str, [u8; 3], [u8; 3]) = match kind {
        "today" | "tomorrow" => ("📅", [219, 234, 254], [30, 64, 175]),
        "yesterday" => ("📅", [229, 231, 235], [55, 65, 81]),
        "status_not_started" => ("⚪", [229, 231, 235], [55, 65, 81]),
        "status_in_progress" => ("🔵", [191, 219, 254], [29, 78, 216]),
        "status_review" => ("🟡", [254, 240, 138], [161, 98, 7]),
        "status_approved" => ("🟢", [187, 247, 208], [21, 128, 61]),
        "priority_low" => ("▫", [229, 231, 235], [55, 65, 81]),
        "priority_med" => ("▪", [254, 215, 170], [194, 65, 12]),
        "priority_high" => ("🔥", [251, 207, 232], [185, 28, 28]),
        "person" => ("👤", [221, 214, 254], [91, 33, 182]),
        "timer" => ("⏱", [229, 231, 235], [31, 41, 55]),
        _ => ("@", [229, 231, 235], [31, 41, 55]),
    };
    SmartChipStyle {
        kind: kind.to_string(),
        show_icon: true,
        icon: icon.to_string(),
        fg,
        bg,
        transparent_bg: false,
        bg_to: None,
        font: 1,
        size_pt: 10.5,
        bold: true,
        italic: false,
        underline: false,
        caps: 0,
    }
}

/// Resolves the active style for `kind` from user overrides, falling back to `default_chip_style`.
pub fn resolve_style(overrides: &[SmartChipStyle], kind: &str) -> SmartChipStyle {
    overrides
        .iter()
        .find(|s| s.kind == kind)
        .cloned()
        .unwrap_or_else(|| default_chip_style(kind))
}

/// Inserts or updates a per-chip override in `overrides`.
pub fn upsert_style(overrides: &mut Vec<SmartChipStyle>, style: SmartChipStyle) {
    if let Some(existing) = overrides.iter_mut().find(|s| s.kind == style.kind) {
        *existing = style;
    } else {
        overrides.push(style);
    }
}

/// Returns the core text label (without leading icon) for a smart chip kind.
pub fn chip_body_text(kind: &str, author: &str) -> String {
    let today = chrono::Local::now();
    match kind {
        "today" => today.format("%b %-d, %Y").to_string(),
        "tomorrow" => (today + chrono::Duration::days(1)).format("%b %-d, %Y").to_string(),
        "yesterday" => (today - chrono::Duration::days(1)).format("%b %-d, %Y").to_string(),
        "status_not_started" => "Not started ▾".into(),
        "status_in_progress" => "In progress ▾".into(),
        "status_review" => "Under review ▾".into(),
        "status_approved" => "Approved ▾".into(),
        "priority_low" => "Low priority ▾".into(),
        "priority_med" => "Medium priority ▾".into(),
        "priority_high" => "High priority ▾".into(),
        "person" => {
            let who = if author.trim().is_empty() { "Team Member" } else { author.trim() };
            format!("@{who}")
        }
        "timer" => "25:00 Focus".into(),
        _ => format!("@{kind}"),
    }
}

/// Builds the exact inserted string and `CharStyle` for a Smart Chip using `style`.
pub fn build_chip_text_and_style(
    kind: &str,
    style: &SmartChipStyle,
    author: &str,
    base: CharStyle,
) -> (String, CharStyle) {
    let body = chip_body_text(kind, author);
    let icon = style.icon.trim();
    let label = if style.show_icon && !icon.is_empty() {
        format!(" {icon} {body} ")
    } else {
        format!(" {body} ")
    };
    let char_style = CharStyle {
        font: style.font.min(font_count().saturating_sub(1) as u16),
        size: style.size_pt.clamp(7.0, 36.0),
        bold: style.bold,
        italic: style.italic,
        underline: style.underline,
        caps: style.caps,
        color: style.fg,
        highlight: if style.transparent_bg { None } else { Some(style.bg) },
        highlight_to: if style.transparent_bg { None } else { style.bg_to },
        ..base
    };
    (label, char_style)
}

/// Detects if `caret` sits inside a Smart Chip (either by persistent `chip_id > 0`, which works
/// even when the chip has a transparent/no-pill background, or by legacy padded highlight pill).
/// Returns `(para_idx, start_char, end_char, CharStyle)`.
pub fn chip_run_at_caret(doc: &Document, caret: Pos) -> Option<(usize, usize, usize, CharStyle)> {
    let pos = doc.clamp(caret);
    let para = doc.paras.get(pos.p)?;
    if para.text.is_empty() {
        return None;
    }

    // 1. Primary path: explicit `chip_id > 0` (persists across transparent / no-pill styling!)
    let chip_idx = if pos.c < para.styles.len() && para.styles[pos.c].chip_id > 0 {
        Some(pos.c)
    } else if pos.c > 0 && para.styles[pos.c - 1].chip_id > 0 {
        Some(pos.c - 1)
    } else {
        None
    };
    if let Some(idx) = chip_idx {
        let st = para.styles[idx];
        let cid = st.chip_id;
        let mut start = idx;
        while start > 0 && para.styles[start - 1].chip_id == cid {
            start -= 1;
        }
        let mut end = idx + 1;
        while end < para.styles.len() && para.styles[end].chip_id == cid {
            end += 1;
        }
        return Some((pos.p, start, end, st));
    }

    // 2. Fallback for legacy chips saved before `chip_id` existed (padded highlight pill)
    let idx = if pos.c < para.styles.len() && para.styles[pos.c].highlight.is_some() {
        pos.c
    } else if pos.c > 0 && para.styles[pos.c - 1].highlight.is_some() {
        pos.c - 1
    } else {
        return None;
    };
    let st = para.styles[idx];
    let bg = st.highlight?;
    let mut start = idx;
    while start > 0 && para.styles[start - 1].highlight == Some(bg) && para.styles[start - 1].highlight_to == st.highlight_to {
        start -= 1;
    }
    let mut end = idx + 1;
    while end < para.styles.len() && para.styles[end].highlight == Some(bg) && para.styles[end].highlight_to == st.highlight_to {
        end += 1;
    }
    let slice: String = para.text[start..end].iter().collect();
    // Smart chips are padded pills (`" ... "`) up to ~64 chars
    if slice.len() >= 3 && slice.chars().count() <= 64 && slice.starts_with(' ') && slice.ends_with(' ') {
        Some((pos.p, start, end, st))
    } else {
        None
    }
}

/// Checks if a chip pill text begins with a known leading icon (`" 📅 ..."` -> `Some("📅")`).
pub fn leading_chip_icon(chip_text: &str) -> Option<String> {
    let inner = chip_text.trim();
    let first_tok = inner.split_whitespace().next()?;
    let is_icon = !first_tok.is_empty()
        && first_tok.chars().count() <= 2
        && (!first_tok.starts_with('@') || first_tok == "@")
        && !first_tok.chars().all(|c| c.is_ascii_alphanumeric());
    is_icon.then(|| first_tok.to_string())
}

/// Toggles the leading icon on an already-inserted chip text string.
pub fn toggle_chip_text_icon(chip_text: &str, default_icon: &str) -> String {
    let inner = chip_text.trim();
    if let Some(icon) = leading_chip_icon(chip_text) {
        let rest = inner.strip_prefix(&icon).unwrap_or(inner).trim_start();
        format!(" {rest} ")
    } else {
        format!(" {} {inner} ", default_icon.trim())
    }
}

/// Replaces (or prepends) the leading icon on an already-inserted chip text string.
pub fn replace_chip_text_icon(chip_text: &str, new_icon: &str) -> String {
    let inner = chip_text.trim();
    let body = if let Some(old) = leading_chip_icon(chip_text) {
        inner.strip_prefix(&old).unwrap_or(inner).trim_start()
    } else {
        inner
    };
    let ic = new_icon.trim();
    if ic.is_empty() {
        format!(" {body} ")
    } else {
        format!(" {ic} {body} ")
    }
}

/// 30 curated Smart Chip glyphs `(glyph, tooltip_label)` organized across dates, people, status,
/// priority, workflow, and document markers.
pub const CHIP_GLYPHS: &[(&str, &str)] = &[
    ("📅", "Calendar"),
    ("📆", "Tear-Off Calendar"),
    ("🕒", "Clock"),
    ("⏱", "Timer / Stopwatch"),
    ("⏳", "Hourglass"),
    ("👤", "Person"),
    ("👥", "Team / People"),
    ("📧", "Email"),
    ("💬", "Comment / Chat"),
    ("📌", "Pin"),
    ("📍", "Location"),
    ("🏷", "Tag / Label"),
    ("📎", "Attachment"),
    ("🔗", "Link"),
    ("📄", "Document"),
    ("📁", "Folder"),
    ("✅", "Approved / Check"),
    ("⚠", "Warning"),
    ("🔥", "Hot / High Priority"),
    ("⚡", "Urgent / Lightning"),
    ("⭐", "Star"),
    ("💡", "Idea / Tip"),
    ("🎯", "Target / Goal"),
    ("🚀", "Launch / Release"),
    ("🔒", "Locked / Private"),
    ("🔔", "Alert / Reminder"),
    ("⚪", "Status: Not Started"),
    ("🔵", "Status: In Progress"),
    ("🟡", "Status: Under Review"),
    ("🟢", "Status: Approved"),
];

/// Renders a crisp 6×5 selectable grid of the 30 curated Smart Chip glyphs.
/// Returns `Some(glyph)` when the user clicks a glyph.
pub fn glyph_picker_grid(
    ui: &mut egui::Ui,
    current: &str,
    accent: Color32,
    subtle_bg: Color32,
    fg_muted: Color32,
) -> Option<&'static str> {
    let mut picked = None;
    ui.label(RichText::new("CHOOSE GLYPH (30)").size(9.5).strong().color(fg_muted));
    ui.add_space(4.0);
    let cur_trim = current.trim();
    egui::Grid::new("smart_chip_glyph_grid")
        .spacing(Vec2::new(3.0, 3.0))
        .show(ui, |ui| {
            for (i, &(glyph, label)) in CHIP_GLYPHS.iter().enumerate() {
                let selected = cur_trim == glyph;
                let btn = ui
                    .add_sized(
                        Vec2::new(28.0, 26.0),
                        egui::Button::new(RichText::new(glyph).size(14.5))
                            .fill(if selected { subtle_bg } else { Color32::TRANSPARENT })
                            .stroke(if selected {
                                Stroke::new(1.5, accent)
                            } else {
                                Stroke::new(0.6, Color32::from_black_alpha(40))
                            })
                            .corner_radius(5.0),
                    )
                    .on_hover_text(label);
                if btn.clicked() {
                    picked = Some(glyph);
                }
                if (i + 1) % 6 == 0 {
                    ui.end_row();
                }
            }
        });
    picked
}

/// Color preset swatches `(name, bg_opt, bg_to, fg)` for one-click chip styling.
pub const CHIP_COLOR_PRESETS: &[(&str, Option<[u8; 3]>, Option<[u8; 3]>, [u8; 3])] = &[
    ("No Pill", None, None, [30, 64, 175]),
    ("Ocean", Some([219, 234, 254]), None, [30, 64, 175]),
    ("Emerald", Some([187, 247, 208]), None, [21, 128, 61]),
    ("Amber", Some([254, 240, 138]), None, [161, 98, 7]),
    ("Rose", Some([251, 207, 232]), None, [185, 28, 28]),
    ("Violet", Some([221, 214, 254]), None, [91, 33, 182]),
    ("Slate", Some([229, 231, 235]), None, [31, 41, 55]),
    ("Ink Dark", Some([30, 41, 59]), None, [248, 250, 252]),
    ("Sunset Fade", Some([254, 240, 138]), Some([251, 207, 232]), [154, 52, 18]),
    ("Sky Fade", Some([219, 234, 254]), Some([221, 214, 254]), [49, 46, 129]),
];

/// Crisp color block palette for Smart Chip text color.
pub const TEXT_COLOR_BLOCKS: &[[u8; 3]] = &[
    [0, 0, 0],
    [55, 65, 81],
    [30, 64, 175],
    [29, 78, 216],
    [3, 105, 161],
    [15, 118, 110],
    [21, 128, 61],
    [161, 98, 7],
    [194, 65, 12],
    [185, 28, 28],
    [190, 24, 93],
    [91, 33, 182],
    [67, 56, 202],
    [255, 255, 255],
];

/// Crisp color block palette for Smart Chip pill backgrounds.
pub const PILL_COLOR_BLOCKS: &[[u8; 3]] = &[
    [219, 234, 254],
    [191, 219, 254],
    [204, 251, 241],
    [187, 247, 208],
    [254, 240, 138],
    [254, 215, 170],
    [254, 202, 202],
    [251, 207, 232],
    [221, 214, 254],
    [229, 231, 235],
    [248, 250, 252],
    [30, 41, 59],
    [37, 99, 235],
    [22, 163, 74],
];

/// Draws a clickable `16×16` color block swatch; returns true when clicked.
pub fn color_block_swatch(ui: &mut egui::Ui, rgb: [u8; 3], selected: bool, accent: Color32) -> bool {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::click());
    let fill = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
    ui.painter().rect_filled(r, 3.0, fill);
    let border = if selected {
        Stroke::new(2.0, accent)
    } else if resp.hovered() {
        Stroke::new(1.5, Color32::from_gray(110))
    } else {
        Stroke::new(1.0, Color32::from_black_alpha(55))
    };
    ui.painter().rect_stroke(r, 3.0, border, egui::StrokeKind::Inside);
    resp.clicked()
}

/// Draws a clickable `16×16` "No Pill / Transparent" swatch with a crisp red diagonal slash.
pub fn transparent_swatch(ui: &mut egui::Ui, selected: bool, accent: Color32) -> bool {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::click());
    ui.painter().rect_filled(r, 3.0, Color32::WHITE);
    ui.painter().line_segment(
        [egui::pos2(r.min.x + 2.0, r.max.y - 2.0), egui::pos2(r.max.x - 2.0, r.min.y + 2.0)],
        Stroke::new(1.8, Color32::from_rgb(220, 38, 38)),
    );
    let border = if selected {
        Stroke::new(2.0, accent)
    } else {
        Stroke::new(1.0, Color32::from_black_alpha(75))
    };
    ui.painter().rect_stroke(r, 3.0, border, egui::StrokeKind::Inside);
    resp.on_hover_text("No pill background (transparent)").clicked()
}

/// Computes the actual rendered vertical ink bounds `(top, bottom)` of non-whitespace glyphs in a galley.
fn galley_ink_y(galley: &egui::Galley, prefer_alnum: bool) -> (f32, f32) {
    let mut top = f32::INFINITY;
    let mut bot = f32::NEG_INFINITY;
    if let Some(row) = galley.rows.first() {
        for gl in &row.row.glyphs {
            let keep = if prefer_alnum {
                gl.chr.is_ascii_alphanumeric()
            } else {
                !gl.chr.is_whitespace()
            };
            if keep && !gl.uv_rect.is_nothing() {
                let y0 = gl.pos.y + gl.uv_rect.offset.y;
                let y1 = y0 + gl.uv_rect.size.y;
                top = top.min(y0);
                bot = bot.max(y1);
            }
        }
    }
    if !top.is_finite() || !bot.is_finite() {
        if prefer_alnum {
            return galley_ink_y(galley, false);
        }
        (0.0, galley.size().y)
    } else {
        (top, bot)
    }
}

/// Renders a Smart Chip pill (`icon` + `body`) with the icon glyph and text **mathematically
/// centered on the exact same vertical midline** using each galley's actual ink bounds.
pub fn show_chip_pill(
    ui: &mut egui::Ui,
    style: &SmartChipStyle,
    body_text: &str,
    font_size: f32,
    pad_x: f32,
    pad_y: f32,
    corner_radius: f32,
    border: Stroke,
) {
    let fg = Color32::from_rgb(style.fg[0], style.fg[1], style.fg[2]);
    let bg = if style.transparent_bg {
        Color32::TRANSPARENT
    } else {
        Color32::from_rgb(style.bg[0], style.bg[1], style.bg[2])
    };
    let mut text = body_text.trim().to_string();
    if style.caps == 1 {
        text = text.to_uppercase();
    }
    let icon = if style.show_icon { style.icon.trim() } else { "" };

    let mut text_fmt = egui::TextFormat {
        font_id: egui::FontId::proportional(font_size),
        color: fg,
        ..Default::default()
    };
    if style.bold {
        text_fmt.font_id = egui::FontId::new(font_size, egui::FontFamily::Name("ui-bold".into()));
    }
    if style.italic {
        text_fmt.italics = true;
    }
    if style.underline {
        text_fmt.underline = Stroke::new(1.0, fg);
    }

    let (icon_galley, text_galley) = ui.fonts_mut(|fonts| {
        let ig = if !icon.is_empty() {
            let mut job = egui::text::LayoutJob::default();
            job.append(
                icon,
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::proportional(font_size),
                    color: fg,
                    ..Default::default()
                },
            );
            Some(fonts.layout_job(job))
        } else {
            None
        };
        let mut tjob = egui::text::LayoutJob::default();
        tjob.append(&text, 0.0, text_fmt);
        let tg = fonts.layout_job(tjob);
        (ig, tg)
    });

    let gap = if icon_galley.is_some() { (font_size * 0.35).max(4.0) } else { 0.0 };
    let icon_w = icon_galley.as_ref().map_or(0.0, |g| g.size().x);
    let text_w = text_galley.size().x;
    let (t_top, t_bot) = galley_ink_y(&text_galley, true);
    let t_ink_h = (t_bot - t_top).max(font_size * 0.65);
    let (i_top, i_bot, i_ink_h) = if let Some(ig) = &icon_galley {
        let (a, b) = galley_ink_y(ig, false);
        (a, b, (b - a).max(font_size * 0.65))
    } else {
        (0.0, 0.0, 0.0)
    };

    let content_h = t_ink_h.max(i_ink_h).max(font_size);
    let total_w = pad_x * 2.0 + icon_w + gap + text_w;
    let total_h = pad_y * 2.0 + content_h;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(total_w, total_h), egui::Sense::hover());

    let painter = ui.painter();
    if let (false, Some(c2)) = (style.transparent_bg, style.bg_to) {
        crate::layout::paint_gradient_pill(painter, rect, style.bg, c2, corner_radius);
    } else if !style.transparent_bg {
        painter.rect_filled(rect, corner_radius, bg);
    }
    if border.width > 0.0 {
        painter.rect_stroke(rect, corner_radius, border, egui::StrokeKind::Inside);
    }

    let cy = rect.center().y;
    let mut x = rect.min.x + pad_x;
    if let Some(ig) = icon_galley {
        let icon_y = (cy - 0.5 * (i_top + i_bot)).round();
        painter.galley(egui::pos2(x.round(), icon_y), ig, fg);
        x += icon_w + gap;
    }
    let text_y = (cy - 0.5 * (t_top + t_bot)).round();
    painter.galley(egui::pos2(x.round(), text_y), text_galley, fg);
}

/// State for the ModernUI Smart Chip Style & Color Designer modal.
pub struct SmartChipDesignerState {
    pub open: bool,
    pub selected_kind: String,
}

impl Default for SmartChipDesignerState {
    fn default() -> Self {
        Self {
            open: false,
            selected_kind: "today".into(),
        }
    }
}

/// Outcome returned when the user interacts with the Smart Chip Designer modal.
pub enum ChipDesignerAction {
    InsertChip(String),
    ConfigChanged,
}

/// Renders the ModernUI Smart Chip Style & Color Designer modal.
pub fn show_designer_window(
    ctx: &egui::Context,
    mr: &modernrust::ThemePalette,
    state: &mut SmartChipDesignerState,
    overrides: &mut Vec<SmartChipStyle>,
    author: &str,
) -> Option<ChipDesignerAction> {
    if !state.open {
        return None;
    }
    let mut action: Option<ChipDesignerAction> = None;
    let mut keep_open = true;

    egui::Window::new("Smart Chip Style & Color Designer")
        .open(&mut keep_open)
        .collapsible(false)
        .resizable(true)
        .default_size(Vec2::new(700.0, 510.0))
        .min_size(Vec2::new(660.0, 470.0))
        .max_height(580.0)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_min_width(640.0);
            ui.columns(2, |cols| {
                // Left column: selectable list of all 12 Smart Chips with live mini pill previews
                cols[0].label(RichText::new("SMART CHIPS").size(10.5).strong().color(mr.fg_muted));
                cols[0].add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_salt("chip_kind_list")
                    .max_height(410.0)
                    .auto_shrink([false, false])
                    .show(&mut cols[0], |ui| {
                    for &(kind, name) in CHIP_KINDS {
                        let st = resolve_style(overrides, kind);
                        let is_sel = state.selected_kind == kind;
                        let row_bg = if is_sel { mr.role_subtle_bg(modernrust::Role::Primary) } else { Color32::TRANSPARENT };
                        let resp = Frame::new()
                            .fill(row_bg)
                            .corner_radius(6)
                            .inner_margin(Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let body = chip_body_text(kind, author);
                                    let border = if st.transparent_bg {
                                        Stroke::new(0.8, mr.border)
                                    } else {
                                        Stroke::NONE
                                    };
                                    show_chip_pill(ui, &st, &body, 10.5, 6.0, 3.0, 4.0, border);
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let short_n = name.split('(').next().unwrap_or(name).trim();
                                        ui.label(RichText::new(short_n).size(10.5).color(mr.fg_muted));
                                    });
                                });
                            })
                            .response
                            .interact(egui::Sense::click());
                        if resp.clicked() {
                            state.selected_kind = kind.to_string();
                        }
                    }
                });

                // Right column: live preview + icon toggle + colors + text formatting
                let kind = state.selected_kind.clone();
                let mut cur = resolve_style(overrides, &kind);
                let orig = cur.clone();

                // Live Preview Card
                modernrust::section_card(&mut cols[1], mr, Some("Live Preview"), |ui| {
                    let body = chip_body_text(&kind, author);
                    ui.vertical_centered(|ui| {
                        ui.add_space(4.0);
                        show_chip_pill(
                            ui,
                            &cur,
                            &body,
                            cur.size_pt.clamp(9.0, 22.0),
                            12.0,
                            5.0,
                            6.0,
                            Stroke::new(1.0, mr.border),
                        );
                        ui.add_space(4.0);
                    });
                });
                cols[1].add_space(6.0);

                // Icon Controls
                modernrust::section_card(&mut cols[1], mr, Some("Icon"), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        modernrust::fluent_switch(ui, mr, "Include icon in chip", &mut cur.show_icon);
                        if cur.show_icon {
                            ui.add_space(4.0);
                            ui.label(RichText::new("Glyph:").size(11.5).color(mr.fg_muted));
                            let pick_lbl = if cur.icon.trim().is_empty() {
                                "Pick ▾".to_string()
                            } else {
                                format!("{} ▾", cur.icon.trim())
                            };
                            let glyph_btn = ui
                                .add(
                                    egui::Button::new(RichText::new(pick_lbl).size(12.5))
                                        .corner_radius(5.0),
                                )
                                .on_hover_text("Choose from 30 preset glyphs");
                            egui::Popup::menu(&glyph_btn)
                                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                                .show(|ui| {
                                    if let Some(g) = glyph_picker_grid(
                                        ui,
                                        &cur.icon,
                                        mr.primary,
                                        mr.role_subtle_bg(modernrust::Role::Primary),
                                        mr.fg_muted,
                                    ) {
                                        cur.icon = g.to_string();
                                        ui.close();
                                    }
                                });
                            ui.add(egui::TextEdit::singleline(&mut cur.icon).desired_width(32.0))
                                .on_hover_text("Or type / paste any custom glyph");
                        }
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.small_button("Enable icons on all chips").clicked() {
                            for &(k, _) in CHIP_KINDS {
                                let mut s = resolve_style(overrides, k);
                                s.show_icon = true;
                                upsert_style(overrides, s);
                            }
                            cur.show_icon = true;
                            action = Some(ChipDesignerAction::ConfigChanged);
                        }
                        if ui.small_button("Hide icons on all chips").clicked() {
                            for &(k, _) in CHIP_KINDS {
                                let mut s = resolve_style(overrides, k);
                                s.show_icon = false;
                                upsert_style(overrides, s);
                            }
                            cur.show_icon = false;
                            action = Some(ChipDesignerAction::ConfigChanged);
                        }
                    });
                });
                cols[1].add_space(6.0);

                // Colors & Gradient
                modernrust::section_card(&mut cols[1], mr, Some("Colors & Pill Style"), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
                        for &(pname, pbg_opt, pbg_to, pfg) in CHIP_COLOR_PRESETS {
                            let fill = pbg_opt.map_or(Color32::TRANSPARENT, |c| Color32::from_rgb(c[0], c[1], c[2]));
                            let btn = ui.add(
                                egui::Button::new(
                                    RichText::new(pname)
                                        .size(10.0)
                                        .color(if pbg_opt.is_none() { mr.fg } else { Color32::from_rgb(pfg[0], pfg[1], pfg[2]) }),
                                )
                                .fill(fill)
                                .stroke(Stroke::new(0.8, mr.border))
                                .corner_radius(4.0),
                            );
                            if btn.clicked() {
                                if let Some(pbg) = pbg_opt {
                                    cur.transparent_bg = false;
                                    cur.bg = pbg;
                                    cur.bg_to = pbg_to;
                                } else {
                                    cur.transparent_bg = true;
                                    cur.bg_to = None;
                                }
                                cur.fg = pfg;
                            }
                        }
                    });
                    ui.add_space(6.0);
                    // Text color blocks + RGB picker
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(3.0, 3.0);
                        ui.label(RichText::new("Text:").size(11.0).strong().color(mr.fg_muted));
                        for &c in TEXT_COLOR_BLOCKS {
                            if color_block_swatch(ui, c, cur.fg == c, mr.primary) {
                                cur.fg = c;
                            }
                        }
                        ui.color_edit_button_srgb(&mut cur.fg);
                    });
                    ui.add_space(4.0);
                    // Pill background color blocks (including Transparent) + RGB picker + Gradient
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(3.0, 3.0);
                        ui.label(RichText::new("Pill:").size(11.0).strong().color(mr.fg_muted));
                        if transparent_swatch(ui, cur.transparent_bg, mr.primary) {
                            cur.transparent_bg = true;
                            cur.bg_to = None;
                        }
                        for &c in PILL_COLOR_BLOCKS {
                            if color_block_swatch(ui, c, !cur.transparent_bg && cur.bg == c, mr.primary) {
                                cur.transparent_bg = false;
                                cur.bg = c;
                            }
                        }
                        if ui.color_edit_button_srgb(&mut cur.bg).changed() {
                            cur.transparent_bg = false;
                        }
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut cur.transparent_bg, "No pill background (transparent)");
                        if !cur.transparent_bg {
                            let mut use_grad = cur.bg_to.is_some();
                            if ui.checkbox(&mut use_grad, "Gradient").changed() {
                                cur.bg_to = if use_grad { Some([251, 207, 232]) } else { None };
                            }
                            if let Some(ref mut c2) = cur.bg_to {
                                ui.color_edit_button_srgb(c2);
                            }
                        }
                    });
                });
                cols[1].add_space(6.0);

                // Typography & Text Formatting
                modernrust::section_card(&mut cols[1], mr, Some("Text Formatting"), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Font:").size(11.5).color(mr.fg_muted));
                        egui::ComboBox::from_id_salt("chip_font_picker")
                            .selected_text(font_name(cur.font))
                            .width(125.0)
                            .show_ui(ui, |ui| {
                                for fi in 0..font_count() {
                                    ui.selectable_value(&mut cur.font, fi as u16, font_name(fi as u16));
                                }
                            });
                        ui.label(RichText::new("Size:").size(11.5).color(mr.fg_muted));
                        ui.add(egui::DragValue::new(&mut cur.size_pt).range(7.0..=28.0).speed(0.5).suffix(" pt"));
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.toggle_value(&mut cur.bold, RichText::new("B").strong());
                        ui.toggle_value(&mut cur.italic, RichText::new("I").italics());
                        ui.toggle_value(&mut cur.underline, RichText::new("U").underline());
                        ui.separator();
                        let mut all_caps = cur.caps == 1;
                        let mut small_caps = cur.caps == 2;
                        if ui.toggle_value(&mut all_caps, "ALL CAPS").changed() {
                            cur.caps = if all_caps { 1 } else { 0 };
                        }
                        if ui.toggle_value(&mut small_caps, "Small Caps").changed() {
                            cur.caps = if small_caps { 2 } else { 0 };
                        }
                    });
                });

                if cur != orig {
                    upsert_style(overrides, cur);
                    action = Some(ChipDesignerAction::ConfigChanged);
                }

                cols[1].add_space(8.0);
                cols[1].horizontal(|ui| {
                    if modernrust::modern_button(
                        ui,
                        mr,
                        "Insert This Chip",
                        modernrust::Role::Primary,
                        modernrust::ButtonVariant::Filled,
                        Some(modernrust::Icon::Plus),
                    )
                    .clicked()
                    {
                        action = Some(ChipDesignerAction::InsertChip(kind.clone()));
                    }
                    if modernrust::modern_button(
                        ui,
                        mr,
                        "Reset Default",
                        modernrust::Role::Secondary,
                        modernrust::ButtonVariant::Outline,
                        None,
                    )
                    .clicked()
                    {
                        overrides.retain(|s| s.kind != kind);
                        action = Some(ChipDesignerAction::ConfigChanged);
                    }
                });
            });
        });

    if !keep_open {
        state.open = false;
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_chip_style_toggles_icon_and_applies_colors_and_formatting() {
        let mut st = default_chip_style("priority_high");
        let (with_icon, cs1) = build_chip_text_and_style("priority_high", &st, "Andrew", CharStyle::default());
        assert!(with_icon.contains('🔥'));
        assert_eq!(cs1.highlight, Some(st.bg));
        assert_eq!(cs1.color, st.fg);

        // Turn icon off, apply custom colors, gradient, italic, underline, ALL CAPS
        st.show_icon = false;
        st.fg = [255, 255, 255];
        st.bg = [30, 41, 59];
        st.bg_to = Some([79, 70, 229]);
        st.italic = true;
        st.underline = true;
        st.caps = 1;
        let (no_icon, cs2) = build_chip_text_and_style("priority_high", &st, "Andrew", CharStyle::default());
        assert!(!no_icon.contains('🔥'), "icon must be omitted when show_icon=false: {no_icon:?}");
        assert!(no_icon.contains("High priority"));
        assert_eq!(cs2.color, [255, 255, 255]);
        assert_eq!(cs2.highlight, Some([30, 41, 59]));
        assert_eq!(cs2.highlight_to, Some([79, 70, 229]));
        assert!(cs2.italic && cs2.underline && cs2.caps == 1);

        // Transparent pill background omits highlight cleanly and remains editable via `chip_id`
        st.transparent_bg = true;
        let (tr_txt, mut cs3) = build_chip_text_and_style("priority_high", &st, "Andrew", CharStyle::default());
        assert_eq!(cs3.highlight, None);
        assert_eq!(cs3.highlight_to, None);
        let mut doc = Document::default();
        cs3.chip_id = doc.next_chip_id();
        doc.insert_text(Pos::new(0, 0), &tr_txt, cs3);
        let detected = chip_run_at_caret(&doc, Pos::new(0, 2)).expect("transparent chip must stay detected & editable");
        assert_eq!(detected.0, 0);
        assert_eq!(detected.1, 0);
        assert_eq!(detected.2, tr_txt.chars().count());
        assert_eq!(detected.3.chip_id, cs3.chip_id);

        // Toggle icon in-place on an existing chip pill
        let stripped = toggle_chip_text_icon(" 🔥 High priority ▾ ", "🔥");
        assert_eq!(stripped, " High priority ▾ ");
        let restored = toggle_chip_text_icon(&stripped, "🔥");
        assert_eq!(restored, " 🔥 High priority ▾ ");

        // Verify 30 distinct curated glyphs and in-place glyph replacement
        assert_eq!(CHIP_GLYPHS.len(), 30);
        let uniq: std::collections::HashSet<&str> = CHIP_GLYPHS.iter().map(|(g, _)| *g).collect();
        assert_eq!(uniq.len(), 30, "all 30 chip glyphs must be distinct");
        assert_eq!(replace_chip_text_icon(" 📅 Dec 24, 2026 ", "🚀"), " 🚀 Dec 24, 2026 ");
        assert_eq!(replace_chip_text_icon(" Dec 24, 2026 ", "🎯"), " 🎯 Dec 24, 2026 ");
        assert_eq!(leading_chip_icon(" 🚀 Dec 24, 2026 "), Some("🚀".to_string()));
    }
}
