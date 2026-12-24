//! Smart Clipboard History Ring (`Ctrl+Shift+V`) and Interactive Footnote Drawer & Citation Formatter.

use crate::doc::{Document, Fragment};
use eframe::egui::{self, RichText, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

// ───────────────────────── Smart Clipboard History Ring ─────────────────────────

#[derive(Clone)]
pub struct ClipEntry {
    pub plain: String,
    pub rich: Option<(String, Fragment)>,
    pub time_label: String,
}

#[derive(Default)]
pub struct ClipboardRing {
    pub open: bool,
    pub filter: String,
    pub entries: VecDeque<ClipEntry>,
}

impl ClipboardRing {
    pub const MAX_ITEMS: usize = 20;

    pub fn record(&mut self, plain: String, rich: Option<(String, Fragment)>) {
        if plain.trim().is_empty() {
            return;
        }
        self.entries.retain(|e| e.plain != plain);
        let time_label = chrono::Local::now().format("%H:%M:%S").to_string();
        self.entries.push_front(ClipEntry {
            plain,
            rich,
            time_label,
        });
        while self.entries.len() > Self::MAX_ITEMS {
            self.entries.pop_back();
        }
    }
}

/// Renders the ModernUI Smart Clipboard History modal (`Ctrl+Shift+V`).
/// Returns `Some((entry, paste_plain))` when the user chooses an item to paste.
pub fn show_clipboard_window(
    ctx: &egui::Context,
    mr: &modernrust::ThemePalette,
    ring: &mut ClipboardRing,
) -> Option<(ClipEntry, bool)> {
    if !ring.open {
        return None;
    }
    let mut chosen: Option<(ClipEntry, bool)> = None;
    let mut keep_open = true;

    egui::Window::new("Clipboard History (Ctrl+Shift+V)")
        .open(&mut keep_open)
        .collapsible(false)
        .resizable(true)
        .default_size(Vec2::new(560.0, 440.0))
        .min_size(Vec2::new(500.0, 360.0))
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_min_size(Vec2::new(480.0, 330.0));
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut ring.filter)
                        .hint_text("Search recent copies…")
                        .desired_width(420.0),
                );
                if ui.small_button("Clear All").clicked() {
                    ring.entries.clear();
                }
            });
            ui.add_space(6.0);
            ui.separator();

            let q = ring.filter.trim().to_ascii_lowercase();
            let items: Vec<ClipEntry> = ring
                .entries
                .iter()
                .filter(|e| q.is_empty() || e.plain.to_ascii_lowercase().contains(&q))
                .cloned()
                .collect();

            if items.is_empty() {
                ui.add_space(16.0);
                ui.label(
                    RichText::new("No clipboard entries yet. Copy or cut text in Syllabary (Ctrl+C / Ctrl+X) to build your 20-item history.")
                        .color(mr.fg_muted),
                );
                return;
            }

            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for entry in items {
                    let preview: String = entry
                        .plain
                        .replace('\n', " ↵ ")
                        .chars()
                        .take(96)
                        .collect();
                    egui::Frame::new()
                        .fill(mr.surface)
                        .stroke(egui::Stroke::new(1.0, mr.border))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&entry.time_label).size(10.5).color(mr.fg_muted));
                                if entry.rich.is_some() {
                                    modernrust::chip(ui, mr, "Rich", true);
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("Paste Plain").clicked() {
                                        chosen = Some((entry.clone(), true));
                                    }
                                    if modernrust::modern_button(
                                        ui,
                                        mr,
                                        "Paste",
                                        modernrust::Role::Primary,
                                        modernrust::ButtonVariant::Filled,
                                        None,
                                    )
                                    .clicked()
                                    {
                                        chosen = Some((entry.clone(), false));
                                    }
                                });
                            });
                            ui.label(RichText::new(preview).size(12.0).color(mr.fg));
                        });
                    ui.add_space(4.0);
                }
            });
        });

    if !keep_open || chosen.is_some() {
        ring.open = false;
    }
    chosen
}

// ───────────────────────── Footnote Drawer & Citation Formatter ─────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CitationStyle {
    #[default]
    Apa,
    Mla,
    Chicago,
    Ieee,
}

impl CitationStyle {
    pub fn from_index(i: usize) -> Self {
        match i {
            1 => Self::Mla,
            2 => Self::Chicago,
            3 => Self::Ieee,
            _ => Self::Apa,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Apa => 0,
            Self::Mla => 1,
            Self::Chicago => 2,
            Self::Ieee => 3,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Citation {
    pub author: String,
    pub title: String,
    pub year: String,
    pub publisher: String,
}

/// Formats a full bibliography entry in APA, MLA, Chicago, or IEEE style.
pub fn format_citation(c: &Citation, style: CitationStyle, index: usize) -> String {
    let a = c.author.trim();
    let t = c.title.trim();
    let y = c.year.trim();
    let p = c.publisher.trim();
    match style {
        CitationStyle::Apa => format!("{a} ({y}). {t}. {p}."),
        CitationStyle::Mla => format!("{a}. {t}. {p}, {y}."),
        CitationStyle::Chicago => format!("{a}. {t}. {p}, {y}."),
        CitationStyle::Ieee => format!("[{}] {a}, \"{t},\" {p}, {y}.", index + 1),
    }
}

/// Formats an inline citation marker (e.g. `(Knuth, 1984)` or `[1]`).
pub fn format_in_text(c: &Citation, style: CitationStyle, index: usize) -> String {
    let surname = c.author.split(',').next().unwrap_or(&c.author).trim();
    let surname = surname.split_whitespace().last().unwrap_or(surname);
    match style {
        CitationStyle::Apa => format!("({surname}, {})", c.year.trim()),
        CitationStyle::Mla => format!("({surname})"),
        CitationStyle::Chicago => format!("({surname} {})", c.year.trim()),
        CitationStyle::Ieee => format!("[{}]", index + 1),
    }
}

pub enum FootnoteCitationAction {
    InsertText(String),
    InsertFootnote,
}

#[derive(Default)]
pub struct FootnotesCitationsState {
    pub open: bool,
    pub tab: usize, // 0 = Footnotes, 1 = Citations
    pub style: CitationStyle,
    pub citations: Vec<Citation>,
    pub author: String,
    pub title: String,
    pub year: String,
    pub publisher: String,
}

/// Renders the ModernUI Interactive Footnote Drawer & Citation Formatter modal.
pub fn show_footnotes_citations_window(
    ctx: &egui::Context,
    mr: &modernrust::ThemePalette,
    state: &mut FootnotesCitationsState,
    doc: &mut Document,
) -> Option<FootnoteCitationAction> {
    if !state.open {
        return None;
    }
    let mut act: Option<FootnoteCitationAction> = None;
    let mut keep_open = true;

    egui::Window::new("Footnotes & Citation Manager")
        .open(&mut keep_open)
        .collapsible(false)
        .resizable(true)
        .default_size(Vec2::new(660.0, 480.0))
        .min_size(Vec2::new(600.0, 400.0))
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_min_size(Vec2::new(580.0, 370.0));
            crate::templates::wide_segmented_pill(ui, mr, "fn_cit_tabs", &["Footnotes Drawer", "Citations & Bibliography"], &mut state.tab);
            ui.add_space(10.0);

            if state.tab == 0 {
                let fn_indices: Vec<usize> = doc
                    .paras
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| {
                        let s = p.string();
                        s.starts_with('[') && s.contains("] Footnote:")
                    })
                    .map(|(i, _)| i)
                    .collect();
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{} footnote(s) in document", fn_indices.len())).color(mr.fg_muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if modernrust::modern_button(
                            ui,
                            mr,
                            "Insert Footnote at Caret",
                            modernrust::Role::Primary,
                            modernrust::ButtonVariant::Filled,
                            Some(modernrust::Icon::Plus),
                        )
                        .clicked()
                        {
                            act = Some(FootnoteCitationAction::InsertFootnote);
                        }
                    });
                });
                ui.add_space(6.0);
                ui.separator();
                if fn_indices.is_empty() {
                    ui.add_space(12.0);
                    ui.label(RichText::new("No footnotes yet. Click 'Insert Footnote at Caret' or press Ctrl+Alt+F.").color(mr.fg_muted));
                } else {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        for (idx, pi) in fn_indices.into_iter().enumerate() {
                            let mut text = doc.paras[pi].string();
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("[{}]", idx + 1)).strong().color(mr.fg));
                                if ui.add(egui::TextEdit::singleline(&mut text).desired_width(460.0)).changed() {
                                    let st = doc.paras[pi].style_at(0);
                                    doc.paras[pi].text = text.chars().collect();
                                    doc.paras[pi].styles = vec![st; doc.paras[pi].text.len()];
                                }
                            });
                            ui.add_space(4.0);
                        }
                    });
                }
            } else {
                let mut si = state.style.index();
                if crate::templates::wide_segmented_pill(ui, mr, "cit_style_pill", &["APA", "MLA", "Chicago", "IEEE"], &mut si) {
                    state.style = CitationStyle::from_index(si);
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut state.author).hint_text("Author (e.g. Knuth, D.)").desired_width(155.0));
                    ui.add(egui::TextEdit::singleline(&mut state.title).hint_text("Title").desired_width(195.0));
                    ui.add(egui::TextEdit::singleline(&mut state.year).hint_text("Year").desired_width(65.0));
                    ui.add(egui::TextEdit::singleline(&mut state.publisher).hint_text("Publisher").desired_width(135.0));
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if modernrust::modern_button(
                        ui,
                        mr,
                        "Add Source",
                        modernrust::Role::Primary,
                        modernrust::ButtonVariant::Filled,
                        Some(modernrust::Icon::Plus),
                    )
                    .clicked()
                    {
                        if !state.author.trim().is_empty() && !state.title.trim().is_empty() {
                            state.citations.push(Citation {
                                author: state.author.trim().to_string(),
                                title: state.title.trim().to_string(),
                                year: if state.year.trim().is_empty() { "n.d.".into() } else { state.year.trim().to_string() },
                                publisher: state.publisher.trim().to_string(),
                            });
                            state.author.clear();
                            state.title.clear();
                            state.year.clear();
                            state.publisher.clear();
                        }
                    }
                    if !state.citations.is_empty()
                        && modernrust::modern_button(
                            ui,
                            mr,
                            "Insert Full Bibliography",
                            modernrust::Role::Secondary,
                            modernrust::ButtonVariant::Outline,
                            Some(modernrust::Icon::Edit),
                        )
                        .clicked()
                    {
                        let bib: String = state
                            .citations
                            .iter()
                            .enumerate()
                            .map(|(i, c)| format_citation(c, state.style, i))
                            .collect::<Vec<_>>()
                            .join("\n");
                        act = Some(FootnoteCitationAction::InsertText(format!("\nReferences\n{bib}\n")));
                    }
                });
                ui.add_space(6.0);
                ui.separator();
                let mut del_idx: Option<usize> = None;
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    for (i, c) in state.citations.iter().enumerate() {
                        let formatted = format_citation(c, state.style, i);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&formatted).size(12.0).color(mr.fg));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("✕").clicked() {
                                    del_idx = Some(i);
                                }
                                if ui.small_button("Cite").on_hover_text("Insert in-text citation at caret").clicked() {
                                    act = Some(FootnoteCitationAction::InsertText(format_in_text(c, state.style, i)));
                                }
                            });
                        });
                        ui.separator();
                    }
                });
                if let Some(di) = del_idx {
                    state.citations.remove(di);
                }
            }
        });

    if !keep_open {
        state.open = false;
    }
    act
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_ring_deduplicates_and_caps_at_20() {
        let mut ring = ClipboardRing::default();
        for i in 0..25 {
            ring.record(format!("clip-{i}"), None);
        }
        assert_eq!(ring.entries.len(), ClipboardRing::MAX_ITEMS);
        assert_eq!(ring.entries[0].plain, "clip-24");

        // Re-recording an existing entry moves it to front without duplicating
        ring.record("clip-10".into(), None);
        assert_eq!(ring.entries.len(), ClipboardRing::MAX_ITEMS);
        assert_eq!(ring.entries[0].plain, "clip-10");
    }

    #[test]
    fn citations_format_apa_mla_chicago_and_ieee() {
        let c = Citation {
            author: "Donald Knuth".into(),
            title: "The TeXbook".into(),
            year: "1984".into(),
            publisher: "Addison-Wesley".into(),
        };
        assert_eq!(format_citation(&c, CitationStyle::Apa, 0), "Donald Knuth (1984). The TeXbook. Addison-Wesley.");
        assert_eq!(format_citation(&c, CitationStyle::Mla, 0), "Donald Knuth. The TeXbook. Addison-Wesley, 1984.");
        assert_eq!(format_citation(&c, CitationStyle::Ieee, 0), "[1] Donald Knuth, \"The TeXbook,\" Addison-Wesley, 1984.");
        assert_eq!(format_in_text(&c, CitationStyle::Apa, 0), "(Knuth, 1984)");
        assert_eq!(format_in_text(&c, CitationStyle::Ieee, 0), "[1]");
    }
}
