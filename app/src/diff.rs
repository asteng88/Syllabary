//! Word-level Document Compare & Redline Diff engine (with one-click Accept / Reject).

use crate::doc::{CharStyle, Document, Para, ParaFmt};
use eframe::egui::{self, Color32, RichText, Vec2};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffOp {
    Equal(String),
    Insert(String),
    Delete(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParaDiff {
    pub index: usize,
    pub ops: Vec<DiffOp>,
    pub has_changes: bool,
    pub original_line: String,
    pub revised_line: String,
}

/// Computes a clean LCS word-level diff between `old_text` and `new_text`.
pub fn diff_words(old_text: &str, new_text: &str) -> Vec<DiffOp> {
    let a: Vec<&str> = old_text.split_whitespace().collect();
    let b: Vec<&str> = new_text.split_whitespace().collect();
    let m = a.len();
    let n = b.len();
    if m == 0 && n == 0 {
        return Vec::new();
    }
    if m == 0 {
        return vec![DiffOp::Insert(b.join(" "))];
    }
    if n == 0 {
        return vec![DiffOp::Delete(a.join(" "))];
    }
    // Guard against huge quadratic DP on gigantic single paragraphs
    if m * n > 250_000 {
        if a == b {
            return vec![DiffOp::Equal(a.join(" "))];
        }
        return vec![DiffOp::Delete(a.join(" ")), DiffOp::Insert(b.join(" "))];
    }

    let mut dp = vec![vec![0u32; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            dp[i][j] = if a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }

    let mut raw: Vec<DiffOp> = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < m && j < n {
        if a[i] == b[j] {
            raw.push(DiffOp::Equal(a[i].to_string()));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            raw.push(DiffOp::Delete(a[i].to_string()));
            i += 1;
        } else {
            raw.push(DiffOp::Insert(b[j].to_string()));
            j += 1;
        }
    }
    while i < m {
        raw.push(DiffOp::Delete(a[i].to_string()));
        i += 1;
    }
    while j < n {
        raw.push(DiffOp::Insert(b[j].to_string()));
        j += 1;
    }

    // Merge consecutive ops of the same kind
    let mut merged: Vec<DiffOp> = Vec::new();
    for op in raw {
        match (merged.last_mut(), op) {
            (Some(DiffOp::Equal(acc)), DiffOp::Equal(w))
            | (Some(DiffOp::Insert(acc)), DiffOp::Insert(w))
            | (Some(DiffOp::Delete(acc)), DiffOp::Delete(w)) => {
                acc.push(' ');
                acc.push_str(&w);
            }
            (_, other) => merged.push(other),
        }
    }
    merged
}

/// Compares `base` (older/reference document) against `revised` (newer/current document) paragraph-by-paragraph.
pub fn compare_documents(base: &Document, revised: &Document) -> Vec<ParaDiff> {
    let max_len = base.paras.len().max(revised.paras.len());
    let mut out = Vec::with_capacity(max_len);
    for idx in 0..max_len {
        let old_s = base.paras.get(idx).map(|p| p.string()).unwrap_or_default();
        let new_s = revised.paras.get(idx).map(|p| p.string()).unwrap_or_default();
        let ops = diff_words(&old_s, &new_s);
        let has_changes = ops.iter().any(|op| !matches!(op, DiffOp::Equal(_)));
        out.push(ParaDiff {
            index: idx,
            ops,
            has_changes,
            original_line: old_s,
            revised_line: new_s,
        });
    }
    out
}

/// Replaces paragraph `idx` in `doc` with plain text `new_text` (preserving paragraph style).
pub fn apply_paragraph_text(doc: &mut Document, idx: usize, new_text: &str) {
    while doc.paras.len() <= idx {
        doc.paras.push(Para::new(CharStyle::default(), ParaFmt::default()));
    }
    let st = doc.paras[idx].style_at(0);
    doc.paras[idx].text = new_text.chars().collect();
    doc.paras[idx].styles = vec![st; doc.paras[idx].text.len()];
}

/// UI state for the Document Compare / Redline Diff window.
#[derive(Default)]
pub struct CompareState {
    pub open: bool,
    pub target_tab: usize,
    pub only_changes: bool,
}

/// Outcome returned when the user clicks Accept or Reject on a paragraph hunk.
pub enum CompareAction {
    AcceptRevised { para: usize },
    RevertToBase { para: usize, text: String },
}

/// Renders the ModernUI Document Compare & Redline Diff modal.
pub fn show_window(
    ctx: &egui::Context,
    mr: &modernrust::ThemePalette,
    state: &mut CompareState,
    active_name: &str,
    active_doc: &Document,
    other_tabs: &[(usize, String)],
    other_doc: Option<&Document>,
) -> Option<CompareAction> {
    if !state.open {
        return None;
    }
    let mut action: Option<CompareAction> = None;
    let mut keep_open = true;

    egui::Window::new("Document Compare — Redline Diff")
        .open(&mut keep_open)
        .collapsible(false)
        .resizable(true)
        .default_size(Vec2::new(700.0, 520.0))
        .min_size(Vec2::new(620.0, 420.0))
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_min_size(Vec2::new(600.0, 390.0));
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("Active: {active_name}")).strong().color(mr.fg));
                ui.label(RichText::new("vs.").color(mr.fg_muted));
                let sel_name = other_tabs
                    .iter()
                    .find(|(i, _)| *i == state.target_tab)
                    .map(|(_, n)| n.as_str())
                    .unwrap_or("(Select another tab or Version History)");
                egui::ComboBox::from_id_salt("compare_tab_combo")
                    .selected_text(sel_name)
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for (i, name) in other_tabs {
                            ui.selectable_value(&mut state.target_tab, *i, name);
                        }
                    });
                ui.checkbox(&mut state.only_changes, "Only changed paragraphs");
            });
            ui.separator();

            let Some(base_doc) = other_doc else {
                ui.add_space(16.0);
                ui.label(
                    RichText::new("Open a second document tab (or save a Version History snapshot) to compare against the active document.")
                        .color(mr.fg_muted),
                );
                return;
            };

            let diffs = compare_documents(base_doc, active_doc);
            let changed_count = diffs.iter().filter(|d| d.has_changes).count();
            ui.label(
                RichText::new(format!("{changed_count} paragraph(s) differ · Green = added in active · Red = removed from reference"))
                    .size(11.5)
                    .color(mr.fg_muted),
            );
            ui.add_space(6.0);

            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for pd in &diffs {
                    if state.only_changes && !pd.has_changes {
                        continue;
                    }
                    egui::Frame::new()
                        .fill(if pd.has_changes { mr.surface } else { Color32::TRANSPARENT })
                        .stroke(egui::Stroke::new(if pd.has_changes { 1.0 } else { 0.0 }, mr.border))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("¶{}", pd.index + 1)).size(11.0).strong().color(mr.fg_muted));
                                if pd.has_changes {
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.small_button("Revert to Reference").clicked() {
                                            action = Some(CompareAction::RevertToBase {
                                                para: pd.index,
                                                text: pd.original_line.clone(),
                                            });
                                        }
                                        if ui.small_button("Keep Active").clicked() {
                                            action = Some(CompareAction::AcceptRevised {
                                                para: pd.index,
                                            });
                                        }
                                    });
                                }
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                for op in &pd.ops {
                                    match op {
                                        DiffOp::Equal(t) => {
                                            ui.label(RichText::new(t).color(mr.fg));
                                        }
                                        DiffOp::Insert(t) => {
                                            ui.label(
                                                RichText::new(t)
                                                    .color(Color32::from_rgb(22, 163, 74))
                                                    .underline()
                                                    .strong(),
                                            );
                                        }
                                        DiffOp::Delete(t) => {
                                            ui.label(
                                                RichText::new(t)
                                                    .color(Color32::from_rgb(220, 38, 38))
                                                    .strikethrough(),
                                            );
                                        }
                                    }
                                }
                            });
                        });
                    ui.add_space(4.0);
                }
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
    use crate::doc::Pos;

    #[test]
    fn word_diff_detects_insertions_deletions_and_equals() {
        let ops = diff_words("the quick brown fox", "the very quick red fox");
        assert!(ops.contains(&DiffOp::Insert("very".into())));
        assert!(ops.contains(&DiffOp::Delete("brown".into())));
        assert!(ops.contains(&DiffOp::Insert("red".into())));

        let mut base = Document::default();
        base.insert_text(Pos::new(0, 0), "Original sentence here.", CharStyle::default());
        let mut rev = Document::default();
        rev.insert_text(Pos::new(0, 0), "Updated sentence here.", CharStyle::default());
        let diffs = compare_documents(&base, &rev);
        assert_eq!(diffs.len(), 1);
        assert!(diffs[0].has_changes);
    }
}
