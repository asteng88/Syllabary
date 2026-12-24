//! PDF annotations, reusable handwritten vector signatures, and permanent redaction support.

use eframe::egui::{self, Color32, Pos2, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Active interactive PDF markup tool in Exact PDF view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PdfAnnotTool {
    #[default]
    None,
    Highlight,
    StickyNote,
    Signature,
    Redact,
}

impl PdfAnnotTool {
    pub fn hint(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Highlight => "Drag on any PDF page to highlight text · Esc to finish",
            Self::StickyNote => "Click on any PDF page to place a sticky note · Esc to finish",
            Self::Signature => "Click on any PDF page to stamp your signature · Esc to finish",
            Self::Redact => "Drag on any PDF page to permanently redact (burned black on Save) · Esc to finish",
        }
    }
}

/// A saved vector handwritten signature with normalized `[0.0..=1.0, 0.0..=1.0]` coordinates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedSignature {
    pub name: String,
    pub strokes: Vec<Vec<[f32; 2]>>,
}

/// A single annotation overlaid on an Exact PDF page (in PDF point coordinates from top-left).
#[derive(Clone, Debug, PartialEq)]
pub enum PdfAnnotation {
    Highlight {
        id: u64,
        page: usize,
        /// `[x_pt, y_pt, w_pt, h_pt]`
        rect_pt: [f32; 4],
        color: [u8; 3],
    },
    StickyNote {
        id: u64,
        page: usize,
        x_pt: f32,
        y_pt: f32,
        text: String,
        color: [u8; 3],
    },
    Signature {
        id: u64,
        page: usize,
        /// `[x_pt, y_pt, w_pt, h_pt]`
        rect_pt: [f32; 4],
        strokes: Vec<Vec<[f32; 2]>>,
        color: [u8; 3],
    },
    Redaction {
        id: u64,
        page: usize,
        /// `[x_pt, y_pt, w_pt, h_pt]`
        rect_pt: [f32; 4],
    },
}

impl PdfAnnotation {
    pub fn id(&self) -> u64 {
        match self {
            Self::Highlight { id, .. }
            | Self::StickyNote { id, .. }
            | Self::Signature { id, .. }
            | Self::Redaction { id, .. } => *id,
        }
    }

    pub fn page(&self) -> usize {
        match self {
            Self::Highlight { page, .. }
            | Self::StickyNote { page, .. }
            | Self::Signature { page, .. }
            | Self::Redaction { page, .. } => *page,
        }
    }

    pub fn set_page(&mut self, new_page: usize) {
        match self {
            Self::Highlight { page, .. }
            | Self::StickyNote { page, .. }
            | Self::Signature { page, .. }
            | Self::Redaction { page, .. } => *page = new_page,
        }
    }
}

/// Returns true if two `[x, y, w, h]` rectangles overlap.
pub fn rects_overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    let ax1 = a[0] + a[2].max(0.0);
    let ay1 = a[1] + a[3].max(0.0);
    let bx1 = b[0] + b[2].max(0.0);
    let by1 = b[1] + b[3].max(0.0);
    a[0] < bx1 && ax1 > b[0] && a[1] < by1 && ay1 > b[1]
}

/// Path to the offline reusable signature library (`<config_dir>/Syllabary/signatures.json`).
pub fn signatures_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Syllabary")
        .join("signatures.json")
}

pub fn load_signatures() -> Vec<SavedSignature> {
    let p = signatures_path();
    std::fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_signatures(sigs: &[SavedSignature]) {
    let p = signatures_path();
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(sigs) {
        let _ = std::fs::write(&p, json);
    }
}

/// State for the ModernUI Handwritten Signature Pad modal.
#[derive(Default)]
pub struct SignaturePadState {
    pub open: bool,
    pub name: String,
    pub strokes: Vec<Vec<[f32; 2]>>,
    pub saved: Vec<SavedSignature>,
    drawing: bool,
}

impl SignaturePadState {
    pub fn open_pad(&mut self) {
        self.open = true;
        self.saved = load_signatures();
        if self.name.is_empty() {
            self.name = format!("Signature {}", self.saved.len() + 1);
        }
    }
}

/// Renders the Signature Pad modal window. Returns `Some(SavedSignature)` when the user
/// chooses a signature to stamp onto the active PDF.
pub fn show_signature_pad(
    ctx: &egui::Context,
    mr: &modernrust::ThemePalette,
    state: &mut SignaturePadState,
) -> Option<SavedSignature> {
    if !state.open {
        return None;
    }
    let mut picked: Option<SavedSignature> = None;
    let mut keep_open = true;

    egui::Window::new("Handwritten Signature Pad")
        .open(&mut keep_open)
        .collapsible(false)
        .resizable(false)
        .default_width(480.0)
        .min_width(460.0)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new("Draw your signature below with mouse or stylus, or pick a saved signature.")
                    .size(12.0)
                    .color(mr.fg_muted),
            );
            ui.add_space(6.0);

            // Saved signatures picker
            if !state.saved.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("Saved:").size(11.5).strong().color(mr.fg));
                    let mut delete_idx: Option<usize> = None;
                    for (idx, sig) in state.saved.iter().enumerate() {
                        if modernrust::modern_button(
                            ui,
                            mr,
                            &sig.name,
                            modernrust::Role::Primary,
                            modernrust::ButtonVariant::Outline,
                            Some(modernrust::Icon::Edit),
                        )
                        .clicked()
                        {
                            picked = Some(sig.clone());
                        }
                        if ui.small_button("✕").on_hover_text("Delete saved signature").clicked() {
                            delete_idx = Some(idx);
                        }
                    }
                    if let Some(di) = delete_idx {
                        state.saved.remove(di);
                        save_signatures(&state.saved);
                    }
                });
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);
            }

            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Name:").size(12.0).color(mr.fg));
                ui.add(egui::TextEdit::singleline(&mut state.name).desired_width(180.0));
                if ui.small_button("Undo stroke").clicked() {
                    state.strokes.pop();
                }
                if ui.small_button("Clear").clicked() {
                    state.strokes.clear();
                }
            });
            ui.add_space(6.0);

            // Freehand drawing canvas
            let pad_size = vec2(416.0, 140.0);
            let (rect, resp) = ui.allocate_exact_size(pad_size, Sense::drag());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 6.0, Color32::WHITE);
            painter.rect_stroke(rect, 6.0, Stroke::new(1.0, mr.border), StrokeKind::Inside);

            // Subtle baseline guide
            let base_y = rect.min.y + rect.height() * 0.76;
            painter.line_segment(
                [pos2(rect.min.x + 18.0, base_y), pos2(rect.max.x - 18.0, base_y)],
                Stroke::new(1.0, Color32::from_gray(225)),
            );

            // Capture pointer strokes normalized to [0..1, 0..1]
            if resp.drag_started() {
                state.drawing = true;
                state.strokes.push(Vec::new());
            }
            if state.drawing && resp.dragged() {
                if let Some(p) = resp.interact_pointer_pos() {
                    let nx = ((p.x - rect.min.x) / rect.width().max(1.0)).clamp(0.0, 1.0);
                    let ny = ((p.y - rect.min.y) / rect.height().max(1.0)).clamp(0.0, 1.0);
                    if let Some(cur) = state.strokes.last_mut() {
                        let push = cur.last().is_none_or(|&[lx, ly]| {
                            let dx = nx - lx;
                            let dy = ny - ly;
                            dx * dx + dy * dy > 0.00004
                        });
                        if push {
                            cur.push([nx, ny]);
                        }
                    }
                }
            }
            if resp.drag_stopped() {
                state.drawing = false;
                state.strokes.retain(|s| s.len() >= 2);
            }

            // Render strokes
            let ink = Color32::from_rgb(20, 32, 68);
            for stroke in &state.strokes {
                let pts: Vec<Pos2> = stroke
                    .iter()
                    .map(|&[nx, ny]| pos2(rect.min.x + nx * rect.width(), rect.min.y + ny * rect.height()))
                    .collect();
                if pts.len() >= 2 {
                    painter.add(egui::Shape::line(pts, Stroke::new(2.2, ink)));
                }
            }
            if state.strokes.is_empty() {
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "Sign here…",
                    egui::FontId::proportional(14.0),
                    Color32::from_gray(190),
                );
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let has_ink = state.strokes.iter().any(|s| s.len() >= 2);
                ui.add_enabled_ui(has_ink, |ui| {
                    if modernrust::modern_button(
                        ui,
                        mr,
                        "Save & Place Signature",
                        modernrust::Role::Primary,
                        modernrust::ButtonVariant::Filled,
                        Some(modernrust::Icon::Check),
                    )
                    .clicked()
                    {
                        let sig = SavedSignature {
                            name: if state.name.trim().is_empty() {
                                "Signature".into()
                            } else {
                                state.name.trim().to_string()
                            },
                            strokes: state.strokes.clone(),
                        };
                        state.saved.retain(|s| s.name != sig.name);
                        state.saved.push(sig.clone());
                        save_signatures(&state.saved);
                        picked = Some(sig);
                    }
                });
                if modernrust::modern_button(
                    ui,
                    mr,
                    "Cancel",
                    modernrust::Role::Secondary,
                    modernrust::ButtonVariant::Outline,
                    None,
                )
                .clicked()
                {
                    state.open = false;
                }
            });
        });

    if !keep_open || picked.is_some() {
        state.open = false;
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_json_roundtrip_and_rect_overlap() {
        let sig = SavedSignature {
            name: "Andrew".into(),
            strokes: vec![vec![[0.1, 0.5], [0.5, 0.2], [0.9, 0.6]]],
        };
        let json = serde_json::to_string(&sig).expect("serialize signature");
        let back: SavedSignature = serde_json::from_str(&json).expect("deserialize signature");
        assert_eq!(back, sig);

        assert!(rects_overlap([10.0, 10.0, 50.0, 20.0], [40.0, 15.0, 30.0, 10.0]));
        assert!(!rects_overlap([10.0, 10.0, 20.0, 20.0], [50.0, 50.0, 20.0, 20.0]));
    }
}
