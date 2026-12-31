//! One open document (a tab): caret, selection, undo, Google Docs markdown auto-format,
//! interactive checklists, links, comments, suggesting/viewing modes, and the page view.

use eframe::egui::{self, pos2, vec2, Color32, Event, Key, Modifiers, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use std::path::PathBuf;
use std::rc::Rc;

use crate::doc::*;
use crate::fonts::FontBook;
use crate::icons::{self, Icon};
use crate::layout::{self, PageLayout, PAGE_GAP};
use crate::theme::Theme;

pub const UNDO_DEPTH: usize = 100;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum DocMode {
    Editing,
    Suggesting,
    Viewing,
}

use serde::{Deserialize, Serialize};

impl DocMode {
    pub fn label(self) -> &'static str {
        match self {
            DocMode::Editing => "Editing",
            DocMode::Suggesting => "Suggesting",
            DocMode::Viewing => "Viewing",
        }
    }
    pub fn icon(self) -> Icon {
        match self {
            DocMode::Editing => Icon::EditMode,
            DocMode::Suggesting => Icon::SuggestMode,
            DocMode::Viewing => Icon::ViewMode,
        }
    }
}

#[derive(Clone)]
struct Snapshot {
    doc: Document,
    caret: Pos,
    anchor: Pos,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    Typing,
    Delete,
    Other,
}

#[derive(Clone, Copy, PartialEq)]
struct LayoutKey {
    rev: u64,
    zoom: f32,
    draft: bool,
    two_page: bool,
    ppp: f32,
    fonts_rev: u64,
}

/// Active viewing/editing mode for an opened PDF document.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PdfMode {
    /// Clean, pixel-accurate `hayro` rendering (including any in-place edits, with no editing chrome).
    #[default]
    Read,
    /// In-place text editing directly on top of the exact `hayro` PDF pages.
    Edit,
    /// Converted reflowable Syllabary word-processor document view.
    Reflow,
}

/// Exclusive drag operation on a selected PDF text block (move position or resize width).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum PdfBlockDrag {
    #[default]
    None,
    Move {
        id: u64,
        start_ptr: Pos2,
        start_x_pt: f32,
        start_y_pt: f32,
    },
    ResizeWidth {
        id: u64,
        start_ptr_x: f32,
        start_w_pt: f32,
    },
}

impl PdfBlockDrag {
    fn is_active(self) -> bool {
        !matches!(self, Self::None)
    }

    fn block_id(self) -> Option<u64> {
        match self {
            Self::None => None,
            Self::Move { id, .. } | Self::ResizeWidth { id, .. } => Some(id),
        }
    }
}

/// A single search match inside an Exact PDF's extracted text blocks.
#[derive(Clone, Debug, PartialEq)]
pub struct PdfSearchMatch {
    pub page: usize,
    pub block_id: u64,
    pub x_pt: f32,
    pub y_pt: f32,
    pub w_pt: f32,
    pub h_pt: f32,
}

/// Pixel-accurate PDF page viewer & in-place text editor backed by `hayro` and `krilla`.
pub struct PdfExactView {
    pub bytes: std::sync::Arc<Vec<u8>>,
    pub pdf: Option<std::sync::Arc<hayro::hayro_syntax::Pdf>>,
    pub password: String,
    pub extra_sources: Vec<std::sync::Arc<Vec<u8>>>,
    pub extra_pdfs: Vec<Option<std::sync::Arc<hayro::hayro_syntax::Pdf>>>,
    pub extra_passwords: Vec<String>,
    pub page_order: Vec<crate::pdf::PdfPageRef>,
    pub selected_pages: std::collections::BTreeSet<usize>,
    pub pages_modified: bool,
    pub page_dims_pt: Vec<(f32, f32)>,
    pub mode: PdfMode,
    pub blocks: Vec<crate::pdf_import::PdfTextBlock>,
    pub selected_block: Option<u64>,
    pub adding_text_box: bool,
    pub undo: Vec<Vec<crate::pdf_import::PdfTextBlock>>,
    pub redo: Vec<Vec<crate::pdf_import::PdfTextBlock>>,
    next_block_id: u64,
    pub editing_checkpointed: Option<u64>,
    drag: PdfBlockDrag,
    pub read_selected_blocks: Vec<u64>,
    read_drag_start: Option<(usize, Pos2)>,
    read_drag_cur: Option<Pos2>,
    pub annotations: Vec<crate::pdf_annot::PdfAnnotation>,
    pub annot_tool: crate::pdf_annot::PdfAnnotTool,
    pub active_signature: Option<crate::pdf_annot::SavedSignature>,
    pub selected_annot: Option<u64>,
    next_annot_id: u64,
    annot_drag_start: Option<(usize, Pos2)>,
    annot_drag_cur: Option<Pos2>,
    textures: std::collections::HashMap<(usize, usize, u16, u32, crate::pdf::PdfReadFilter), egui::TextureHandle>,
    thumb_textures: std::collections::HashMap<(usize, usize, u16, crate::pdf::PdfReadFilter), egui::TextureHandle>,
}

impl PdfExactView {
    pub fn is_exact(&self) -> bool {
        matches!(self.mode, PdfMode::Read | PdfMode::Edit)
    }

    pub fn has_edits(&self) -> bool {
        self.pages_modified
            || !self.annotations.is_empty()
            || self.blocks.iter().any(|b| b.modified || b.deleted || b.is_added)
    }

    /// Returns all backing PDF byte buffers (index 0 = primary, 1+ = merged PDFs).
    pub fn sources(&self) -> Vec<std::sync::Arc<Vec<u8>>> {
        let mut out = Vec::with_capacity(1 + self.extra_sources.len());
        out.push(self.bytes.clone());
        out.extend(self.extra_sources.iter().cloned());
        out
    }

    /// Returns passwords corresponding to `sources()` (index 0 = primary, 1+ = merged PDFs).
    pub fn source_passwords(&self) -> Vec<String> {
        let mut out = Vec::with_capacity(1 + self.extra_passwords.len());
        out.push(self.password.clone());
        out.extend(self.extra_passwords.iter().cloned());
        out
    }

    /// Renders a page from the cached `hayro` PDF for `source_idx`, avoiding re-parsing per page.
    fn render_source_page(
        &self,
        source_idx: usize,
        page_idx: usize,
        scale: f32,
    ) -> Option<(u32, u32, Vec<u8>)> {
        let cached = if source_idx == 0 {
            self.pdf.as_deref()
        } else {
            self.extra_pdfs.get(source_idx - 1).and_then(|p| p.as_deref())
        };
        if let Some(pdf) = cached {
            return crate::pdf::hayro_render_loaded_page_rgba(pdf, page_idx, scale);
        }
        let src_bytes = if source_idx == 0 {
            self.bytes.clone()
        } else {
            self.extra_sources
                .get(source_idx - 1)
                .cloned()
                .unwrap_or_else(|| self.bytes.clone())
        };
        crate::pdf::hayro_render_page_rgba(src_bytes, page_idx, scale)
    }

    fn sync_page_dims(&mut self) {
        self.page_dims_pt = self.page_order.iter().map(|p| p.display_dims()).collect();
    }

    /// Moves a page from `from` to `to` in `page_order`, remapping text block page indices.
    pub fn move_page(&mut self, from: usize, to: usize) -> bool {
        if from == to || from >= self.page_order.len() || to >= self.page_order.len() {
            return false;
        }
        let item = self.page_order.remove(from);
        self.page_order.insert(to, item);
        for b in &mut self.blocks {
            if b.page == from {
                b.page = to;
            } else if from < to && b.page > from && b.page <= to {
                b.page -= 1;
            } else if to < from && b.page >= to && b.page < from {
                b.page += 1;
            }
        }
        for a in &mut self.annotations {
            let ap = a.page();
            if ap == from {
                a.set_page(to);
            } else if from < to && ap > from && ap <= to {
                a.set_page(ap - 1);
            } else if to < from && ap >= to && ap < from {
                a.set_page(ap + 1);
            }
        }
        let mut new_sel = std::collections::BTreeSet::new();
        for &s in &self.selected_pages {
            let mapped = if s == from {
                to
            } else if from < to && s > from && s <= to {
                s - 1
            } else if to < from && s >= to && s < from {
                s + 1
            } else {
                s
            };
            new_sel.insert(mapped);
        }
        self.selected_pages = new_sel;
        self.pages_modified = true;
        self.sync_page_dims();
        true
    }

    /// Rotates display page `idx` clockwise by `delta_deg` (typically 90).
    pub fn rotate_page(&mut self, idx: usize, delta_deg: u16) -> bool {
        let Some(p) = self.page_order.get_mut(idx) else {
            return false;
        };
        p.rotation_deg = (p.rotation_deg + delta_deg) % 360;
        self.pages_modified = true;
        self.sync_page_dims();
        true
    }

    /// Deletes display page `idx` (refuses to delete the last remaining page).
    pub fn delete_page(&mut self, idx: usize) -> bool {
        if self.page_order.len() <= 1 || idx >= self.page_order.len() {
            return false;
        }
        self.page_order.remove(idx);
        self.blocks.retain(|b| b.page != idx);
        for b in &mut self.blocks {
            if b.page > idx {
                b.page -= 1;
            }
        }
        self.annotations.retain(|a| a.page() != idx);
        for a in &mut self.annotations {
            let ap = a.page();
            if ap > idx {
                a.set_page(ap - 1);
            }
        }
        let mut new_sel = std::collections::BTreeSet::new();
        for &s in &self.selected_pages {
            if s < idx {
                new_sel.insert(s);
            } else if s > idx {
                new_sel.insert(s - 1);
            }
        }
        self.selected_pages = new_sel;
        self.pages_modified = true;
        self.sync_page_dims();
        true
    }

    /// Appends all pages from another PDF into this Exact PDF view.
    pub fn merge_pdf_bytes(&mut self, bytes: std::sync::Arc<Vec<u8>>) -> Result<usize, String> {
        let loaded = crate::pdf::hayro_open_pdf(bytes.clone(), "")
            .map_err(|_| "Couldn't read pages from the selected PDF.".to_string())?;
        let dims = crate::pdf::hayro_pdf_dims(&loaded);
        if dims.is_empty() {
            return Err("Selected PDF has no pages.".into());
        }
        let source_idx = 1 + self.extra_sources.len();
        let page_offset = self.page_order.len();
        self.extra_sources.push(bytes.clone());
        self.extra_pdfs.push(Some(loaded));
        self.extra_passwords.push(String::new());
        for (pi, &(w, h)) in dims.iter().enumerate() {
            self.page_order.push(crate::pdf::PdfPageRef {
                source_idx,
                page_idx: pi,
                rotation_deg: 0,
                width_pt: w,
                height_pt: h,
            });
        }
        if let Ok(mut merged_blocks) = crate::pdf_import::extract_editable_blocks(&bytes) {
            for b in &mut merged_blocks {
                b.id = self.next_block_id;
                self.next_block_id += 1;
                b.page += page_offset;
            }
            self.blocks.extend(merged_blocks);
        }
        self.pages_modified = true;
        self.sync_page_dims();
        Ok(dims.len())
    }

    /// Lazily renders and caches a lightweight thumbnail texture for display page `display_idx`.
    pub fn thumbnail_texture(
        &mut self,
        ctx: &egui::Context,
        tab_id: u64,
        display_idx: usize,
        filter: crate::pdf::PdfReadFilter,
    ) -> Option<egui::TextureId> {
        let pref = self.page_order.get(display_idx)?.clone();
        let key = (pref.source_idx, pref.page_idx, pref.rotation_deg, filter);
        self.thumb_textures.retain(|&(_, _, _, flt), _| flt == filter);
        if self.thumb_textures.contains_key(&key) {
            return self.thumb_textures.get(&key).map(|t| t.id());
        }
        let (rw, rh, rgba) = self
            .render_source_page(pref.source_idx, pref.page_idx, 0.25)
            .unwrap_or((1, 1, vec![255, 255, 255, 255]));
        let turns = ((pref.rotation_deg / 90) % 4) as u8;
        let (fw, fh, mut frgba) = crate::pdf::rotate_rgba_90_cw(rw, rh, rgba, turns);
        crate::pdf::apply_pdf_read_filter(&mut frgba, filter);
        let img = egui::ColorImage::from_rgba_unmultiplied([fw as usize, fh as usize], &frgba);
        let tex = ctx.load_texture(
            format!(
                "pdf_thumb_{}_{}_{}_{}_{}",
                tab_id,
                pref.source_idx,
                pref.page_idx,
                pref.rotation_deg,
                filter.id()
            ),
            img,
            crisp_image_texture_options(),
        );
        let id = tex.id();
        self.thumb_textures.insert(key, tex);
        Some(id)
    }

    /// Finds all occurrences of `query` across non-deleted PDF text blocks in reading order.
    pub fn search_blocks(&self, query: &str, case_sensitive: bool) -> Vec<PdfSearchMatch> {
        let q = query.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let needle = if case_sensitive {
            q.to_string()
        } else {
            q.to_ascii_lowercase()
        };
        let needle_chars = needle.chars().count().max(1);
        let mut sorted: Vec<&crate::pdf_import::PdfTextBlock> =
            self.blocks.iter().filter(|b| !b.deleted && !b.text.is_empty()).collect();
        sorted.sort_by(|a, b| {
            a.page
                .cmp(&b.page)
                .then_with(|| a.y_pt.total_cmp(&b.y_pt))
                .then_with(|| a.x_pt.total_cmp(&b.x_pt))
        });
        let mut out = Vec::new();
        for b in sorted {
            let hay = if case_sensitive {
                b.text.clone()
            } else {
                b.text.to_ascii_lowercase()
            };
            let total_chars = hay.chars().count().max(1);
            let mut search_from = 0usize;
            while let Some(rel) = hay[search_from..].find(&needle) {
                let byte_pos = search_from + rel;
                let char_start = hay[..byte_pos].chars().count();
                let frac_start = (char_start as f32 / total_chars as f32).clamp(0.0, 0.95);
                let frac_len = (needle_chars as f32 / total_chars as f32).clamp(0.05, 1.0 - frac_start);
                out.push(PdfSearchMatch {
                    page: b.page,
                    block_id: b.id,
                    x_pt: b.x_pt + b.w_pt * frac_start,
                    y_pt: b.y_pt,
                    w_pt: (b.w_pt * frac_len).max(12.0),
                    h_pt: b.h_pt.max(b.size_pt * 1.25),
                });
                search_from = byte_pos + needle.len().max(1);
            }
        }
        out
    }

    /// Concatenates text from currently selected blocks in Read mode in reading order.
    pub fn selected_read_text(&self) -> String {
        if self.read_selected_blocks.is_empty() {
            return String::new();
        }
        let mut picked: Vec<&crate::pdf_import::PdfTextBlock> = self
            .blocks
            .iter()
            .filter(|b| !b.deleted && self.read_selected_blocks.contains(&b.id))
            .collect();
        picked.sort_by(|a, b| {
            a.page
                .cmp(&b.page)
                .then_with(|| a.y_pt.total_cmp(&b.y_pt))
                .then_with(|| a.x_pt.total_cmp(&b.x_pt))
        });
        picked
            .into_iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn checkpoint(&mut self) {
        self.undo.push(self.blocks.clone());
        if self.undo.len() > 64 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn undo(&mut self) -> bool {
        if let Some(prev) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.blocks, prev));
            self.editing_checkpointed = None;
            if let Some(sel) = self.selected_block {
                if !self.blocks.iter().any(|b| b.id == sel && !b.deleted) {
                    self.selected_block = None;
                }
            }
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.blocks, next));
            self.editing_checkpointed = None;
            if let Some(sel) = self.selected_block {
                if !self.blocks.iter().any(|b| b.id == sel && !b.deleted) {
                    self.selected_block = None;
                }
            }
            true
        } else {
            false
        }
    }

    /// Replaces the backing PDF bytes after saving an edited PDF so Read mode renders
    /// the freshly baked PDF directly via `hayro`.
    pub fn reload_saved(&mut self, bytes: Vec<u8>) {
        let arc = std::sync::Arc::new(bytes);
        let loaded = crate::pdf::hayro_open_pdf(arc.clone(), "").ok();
        if let Some(ref pdf) = loaded {
            let dims = crate::pdf::hayro_pdf_dims(pdf);
            if !dims.is_empty() {
                self.page_dims_pt = dims;
            }
        }
        let fresh_blocks = crate::pdf_import::extract_editable_blocks(&arc).unwrap_or_default();
        self.next_block_id = fresh_blocks.iter().map(|b| b.id).max().unwrap_or(0) + 1;
        self.bytes = arc;
        self.pdf = loaded;
        self.password.clear();
        self.extra_sources.clear();
        self.extra_pdfs.clear();
        self.extra_passwords.clear();
        self.page_order = self
            .page_dims_pt
            .iter()
            .enumerate()
            .map(|(i, &(w, h))| crate::pdf::PdfPageRef {
                source_idx: 0,
                page_idx: i,
                rotation_deg: 0,
                width_pt: w,
                height_pt: h,
            })
            .collect();
        self.selected_pages.clear();
        self.pages_modified = false;
        self.blocks = fresh_blocks;
        self.textures.clear();
        self.thumb_textures.clear();
        self.selected_block = None;
        self.adding_text_box = false;
        self.editing_checkpointed = None;
        self.drag = PdfBlockDrag::None;
        self.read_selected_blocks.clear();
        self.read_drag_start = None;
        self.read_drag_cur = None;
        self.annotations.clear();
        self.annot_tool = crate::pdf_annot::PdfAnnotTool::None;
        self.selected_annot = None;
        self.annot_drag_start = None;
        self.annot_drag_cur = None;
        self.undo.clear();
        self.redo.clear();
    }
}

pub struct Tab {
    pub id: u64,
    pub doc: Document,
    pub name: String,
    pub path: Option<PathBuf>,
    pub dirty: bool,
    pub caret: Pos,
    pub anchor: Pos,
    desired_x: Option<f32>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_edit: EditKind,
    last_edit_time: f64,
    pub rev: u64,
    layout: Option<(LayoutKey, Rc<PageLayout>)>,
    pub pending: Option<CharStyle>,
    pub scroll_to_caret: bool,
    pub scroll_to_page: Option<usize>,
    pub pending_scroll: Option<Vec2>,
    pub canvas_x0: f32,
    pub canvas_w: f32,
    pub saved_rev: u64,
    pub current_page: usize,
    pub carousel_page: usize,
    pub carousel_anim: f32,
    carousel_wheel_acc: f32,
    pub carousel_vscroll: f32,
    ctx_pos: Option<Pos>,
    pub versions: Vec<DocVersion>,
    pub selected_image: Option<u64>,
    pub selected_image_rect: Option<(u64, usize, Rect)>,
    pub active_table_cell_rect: Option<(u32, u16, u16, Rect, Rect)>,
    pub selected_cells: Vec<(u32, u16, u16)>,
    image_textures: std::collections::HashMap<u64, (usize, egui::TextureHandle)>,
    pub drag: CanvasDrag,
    pub pdf_view: Option<PdfExactView>,
    pub collapsed_headings: std::collections::BTreeSet<usize>,
    pub context_menu_open: bool,
    pub is_dragging_selection: bool,
}

/// Exclusive pointer drag interaction active on the document canvas.
/// Replaces four separate `Option<...>` fields so image resize, table column/row resize,
/// and multi-cell selection can never overlap or leave stale partial state.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum CanvasDrag {
    #[default]
    Idle,
    ResizingImage {
        id: u64,
        handle: u8,
        start_pos: Pos2,
        w0_in: f32,
        h0_in: f32,
    },
    MovingImage {
        id: u64,
        from_para: usize,
        start_pos: Pos2,
        hover_target: Option<(usize, crate::doc::ImageAnchor)>,
    },
    ResizingTableCol {
        table_id: u32,
        row: usize,
        col: usize,
        start_x: f32,
        start_w_in: f32,
    },
    ResizingTableRow {
        table_id: u32,
        row: usize,
        start_y: f32,
        start_h_pt: f32,
    },
    SelectingCells {
        table_id: u32,
        anchor_row: u16,
        anchor_col: u16,
    },
}

impl CanvasDrag {
    pub fn is_idle(self) -> bool {
        matches!(self, Self::Idle)
    }

    pub fn is_resizing_image(self) -> bool {
        matches!(self, Self::ResizingImage { .. })
    }

    pub fn is_moving_image(self) -> bool {
        matches!(self, Self::MovingImage { .. })
    }

    pub fn resizing_image_id(self) -> Option<u64> {
        match self {
            Self::ResizingImage { id, .. } => Some(id),
            _ => None,
        }
    }

    pub fn resizing_image_handle(self) -> Option<(u64, u8)> {
        match self {
            Self::ResizingImage { id, handle, .. } => Some((id, handle)),
            _ => None,
        }
    }
}

pub struct ViewOpts<'a> {
    pub zoom: f32,
    pub draft: bool,
    pub show_marks: bool,
    pub margin_guides: bool,
    pub block_cursor: bool,
    pub header_footer: bool,
    pub matches: &'a [(Pos, Pos)],
    pub theme: &'a Theme,
    pub book: &'a FontBook,
    pub fonts_rev: u64,
    pub speller: Option<&'a crate::spell::Speller>,
    pub mode: DocMode,
    pub shortcuts: ShortcutPreset,
    pub pdf_filter: crate::pdf::PdfReadFilter,
    pub pdf_matches: &'a [PdfSearchMatch],
    pub pdf_active_match: Option<usize>,
    pub two_page: bool,
    pub carousel: bool,
    pub focus_mode: bool,
}

pub struct SmartCorrect<'a> {
    pub enabled: bool,
    pub quotes: bool,
    pub markdown: bool,
    pub auto_links: bool,
    pub table: &'a [(String, String)],
}

/// What the editor asks the app to do (menu-level actions triggered by keys or canvas interactions).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cmd {
    New,
    Open,
    Save,
    SaveAs,
    Close,
    Find,
    Replace,
    GoTo,
    Print,
    NextTab,
    ZoomIn,
    ZoomOut,
    Zoom100,
    Spell,
    Cut,
    Copy,
    Paste,
    PastePlain,
    Link,
    Comment,
    Footnote,
    WordCount,
    Dictionary,
    CompactMode,
    SearchMenus,
    VersionHistory,
    AtMenu,
    Checklist,
    BulletList,
    NumberList,
    DuplicatePara,
    OpenComments,
    InsertImage,
    ImageProps(u64),
    PageSetup,
}

/// Descriptor for a single Slash Command (`/`) item in the editor palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlashItem {
    pub id: &'static str,
    pub label: &'static str,
    pub desc: &'static str,
    pub keywords: &'static str,
}

pub const SLASH_ITEMS: &[SlashItem] = &[
    SlashItem { id: "h1", label: "Heading 1", desc: "Large section heading", keywords: "h1 heading title" },
    SlashItem { id: "h2", label: "Heading 2", desc: "Subsection heading", keywords: "h2 heading subtitle" },
    SlashItem { id: "h3", label: "Heading 3", desc: "Small heading", keywords: "h3 heading" },
    SlashItem { id: "bullet", label: "Bullet List", desc: "Unordered bulleted list", keywords: "bullet list ul" },
    SlashItem { id: "number", label: "Numbered List", desc: "Ordered numbered list", keywords: "number ordered ol list" },
    SlashItem { id: "check", label: "Checklist", desc: "Interactive to-do checkbox", keywords: "check todo task checkbox" },
    SlashItem { id: "quote", label: "Block Quote", desc: "Indented quotation block", keywords: "quote blockquote" },
    SlashItem { id: "note", label: "Note Callout", desc: "Blue GFM [!NOTE] card", keywords: "note callout info admonition" },
    SlashItem { id: "tip", label: "Tip Callout", desc: "Green GFM [!TIP] card", keywords: "tip callout hint admonition" },
    SlashItem { id: "warning", label: "Warning Callout", desc: "Amber GFM [!WARNING] card", keywords: "warning callout alert admonition" },
    SlashItem { id: "caution", label: "Caution Callout", desc: "Red GFM [!CAUTION] card", keywords: "caution danger callout admonition" },
    SlashItem { id: "code", label: "Code Block", desc: "Syntax-highlighted code block", keywords: "code pre snippet rust python" },
    SlashItem { id: "table", label: "Table (3 × 3)", desc: "Insert a 3×3 table", keywords: "table grid" },
    SlashItem { id: "hr", label: "Divider", desc: "Horizontal divider rule", keywords: "hr divider line rule" },
    SlashItem { id: "date", label: "Today's Date", desc: "Insert current date", keywords: "date today time" },
    SlashItem { id: "page", label: "Page Break", desc: "Start a new page", keywords: "page break" },
];

/// Filters `SLASH_ITEMS` by a case-insensitive query typed after `/`.
pub fn filter_slash_items(query: &str) -> Vec<&'static SlashItem> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return SLASH_ITEMS.iter().collect();
    }
    SLASH_ITEMS
        .iter()
        .filter(|it| {
            it.id.contains(&q)
                || it.label.to_ascii_lowercase().contains(&q)
                || it.keywords.contains(&q)
        })
        .collect()
}

impl Tab {
    pub fn new(id: u64, name: String, doc: Document) -> Self {
        let initial_ver = DocVersion {
            name: "Initial version".into(),
            timestamp: chrono::Local::now().format("%b %-d, %-I:%M %p").to_string(),
            words: doc.counts(None).1,
            snapshot_json: to_json(&doc),
        };
        Self {
            id,
            doc,
            name,
            path: None,
            dirty: false,
            caret: Pos::default(),
            anchor: Pos::default(),
            desired_x: None,
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: EditKind::Other,
            last_edit_time: 0.0,
            rev: 1,
            layout: None,
            pending: None,
            scroll_to_caret: false,
            scroll_to_page: None,
            pending_scroll: None,
            canvas_x0: 0.0,
            canvas_w: 0.0,
            saved_rev: 1,
            current_page: 0,
            carousel_page: 0,
            carousel_anim: 0.0,
            carousel_wheel_acc: 0.0,
            carousel_vscroll: 0.0,
            ctx_pos: None,
            versions: vec![initial_ver],
            selected_image: None,
            selected_image_rect: None,
            active_table_cell_rect: None,
            selected_cells: Vec::new(),
            image_textures: Default::default(),
            drag: CanvasDrag::Idle,
            pdf_view: None,
            collapsed_headings: std::collections::BTreeSet::new(),
            context_menu_open: false,
            is_dragging_selection: false,
        }
    }

    /// Attaches raw PDF bytes for pixel-accurate `hayro` rendering and extracts positioned
    /// text blocks for in-place editing (`PdfMode::Read` ↔ `PdfMode::Edit`).
    pub fn attach_pdf_exact_view(&mut self, bytes: Vec<u8>) {
        let arc = std::sync::Arc::new(bytes);
        if let Ok(loaded) = crate::pdf::hayro_open_pdf(arc.clone(), "") {
            let dims = crate::pdf::hayro_pdf_dims(&loaded);
            if !dims.is_empty() {
                let blocks = crate::pdf_import::extract_editable_blocks(&arc).unwrap_or_default();
                self.attach_prepared_pdf_view_with_loaded(arc, Some(loaded), String::new(), dims, blocks);
            }
        }
    }

    /// Attaches a pre-parsed PDF view computed on a background thread without blocking the UI.
    #[cfg(test)]
    pub fn attach_prepared_pdf_view(
        &mut self,
        bytes: std::sync::Arc<Vec<u8>>,
        page_dims_pt: Vec<(f32, f32)>,
        blocks: Vec<crate::pdf_import::PdfTextBlock>,
    ) {
        self.attach_prepared_pdf_view_with_loaded(bytes, None, String::new(), page_dims_pt, blocks);
    }

    /// Attaches a pre-parsed PDF view along with its cached `hayro` handle and optional password.
    pub fn attach_prepared_pdf_view_with_loaded(
        &mut self,
        bytes: std::sync::Arc<Vec<u8>>,
        pdf: Option<std::sync::Arc<hayro::hayro_syntax::Pdf>>,
        password: String,
        page_dims_pt: Vec<(f32, f32)>,
        blocks: Vec<crate::pdf_import::PdfTextBlock>,
    ) {
        if page_dims_pt.is_empty() {
            return;
        }
        let next_block_id = blocks.iter().map(|b| b.id).max().unwrap_or(0) + 1;
        let page_order = page_dims_pt
            .iter()
            .enumerate()
            .map(|(i, &(w, h))| crate::pdf::PdfPageRef {
                source_idx: 0,
                page_idx: i,
                rotation_deg: 0,
                width_pt: w,
                height_pt: h,
            })
            .collect();
        self.pdf_view = Some(PdfExactView {
            bytes,
            pdf,
            password,
            extra_sources: Vec::new(),
            extra_pdfs: Vec::new(),
            extra_passwords: Vec::new(),
            page_order,
            selected_pages: std::collections::BTreeSet::new(),
            pages_modified: false,
            page_dims_pt,
            mode: PdfMode::Read,
            blocks,
            selected_block: None,
            adding_text_box: false,
            undo: Vec::new(),
            redo: Vec::new(),
            next_block_id,
            editing_checkpointed: None,
            drag: PdfBlockDrag::None,
            read_selected_blocks: Vec::new(),
            read_drag_start: None,
            read_drag_cur: None,
            annotations: Vec::new(),
            annot_tool: crate::pdf_annot::PdfAnnotTool::None,
            active_signature: None,
            selected_annot: None,
            next_annot_id: 1,
            annot_drag_start: None,
            annot_drag_cur: None,
            textures: std::collections::HashMap::new(),
            thumb_textures: std::collections::HashMap::new(),
        });
    }

    pub fn pdf_mode(&self) -> Option<PdfMode> {
        self.pdf_view.as_ref().map(|pv| pv.mode)
    }

    pub fn set_pdf_mode(&mut self, mode: PdfMode) {
        if let Some(pv) = self.pdf_view.as_mut() {
            pv.mode = mode;
            if mode != PdfMode::Edit {
                pv.selected_block = None;
                pv.adding_text_box = false;
                pv.editing_checkpointed = None;
                pv.drag = PdfBlockDrag::None;
            }
        }
    }

    pub fn pdf_undo(&mut self) -> bool {
        if let Some(pv) = self.pdf_view.as_mut() {
            if pv.mode == PdfMode::Edit && pv.undo() {
                self.rev += 1;
                self.dirty = pv.has_edits();
                return true;
            }
        }
        false
    }

    pub fn pdf_redo(&mut self) -> bool {
        if let Some(pv) = self.pdf_view.as_mut() {
            if pv.mode == PdfMode::Edit && pv.redo() {
                self.rev += 1;
                self.dirty = pv.has_edits();
                return true;
            }
        }
        false
    }

    pub fn save_version(&mut self, name: impl Into<String>) {
        let v = DocVersion {
            name: name.into(),
            timestamp: chrono::Local::now().format("%b %-d, %-I:%M:%S %p").to_string(),
            words: self.doc.counts(None).1,
            snapshot_json: to_json(&self.doc),
        };
        self.versions.push(v);
    }

    pub fn title(&self) -> String {
        if self.dirty {
            format!("{} •", self.name)
        } else {
            self.name.clone()
        }
    }

    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    /// If the caret is on a line starting with `/` (with no spaces), returns `(para_idx, query_after_slash)`.
    pub fn slash_query(&self) -> Option<(usize, String)> {
        if self.has_selection() || self.pdf_view.as_ref().is_some_and(|pv| pv.is_exact()) {
            return None;
        }
        let pos = self.doc.clamp(self.caret);
        let para = self.doc.paras.get(pos.p)?;
        if pos.c == 0 || pos.c > 24 || para.text.first() != Some(&'/') {
            return None;
        }
        let slice = &para.text[1..pos.c];
        if slice.iter().any(|c| c.is_whitespace()) {
            return None;
        }
        Some((pos.p, slice.iter().collect()))
    }

    /// Removes the `/query` prefix on the active paragraph and returns true if removed.
    pub fn clear_slash_prefix(&mut self, now: f64) -> bool {
        let Some((p, _)) = self.slash_query() else {
            return false;
        };
        let end_c = self.doc.clamp(self.caret).c;
        self.checkpoint(EditKind::Other, now);
        self.doc.delete_range(Pos::new(p, 0), Pos::new(p, end_c));
        self.caret = Pos::new(p, 0);
        self.anchor = self.caret;
        self.changed();
        true
    }
    pub fn selection(&self) -> (Pos, Pos) {
        order(self.anchor, self.caret)
    }
    pub fn selected_text(&self) -> String {
        if let Some(pv) = &self.pdf_view {
            if pv.mode == PdfMode::Read && !pv.read_selected_blocks.is_empty() {
                return pv.selected_read_text();
            }
        }
        let (a, b) = self.selection();
        self.doc.text_range(a, b)
    }

    // ── undo ────────────────────────────────────────────────
    pub fn checkpoint(&mut self, kind: EditKind, now: f64) {
        let coalesce = kind != EditKind::Other && kind == self.last_edit && now - self.last_edit_time < 1.5 && !self.undo.is_empty();
        if !coalesce {
            self.undo.push(Snapshot { doc: self.doc.clone(), caret: self.caret, anchor: self.anchor });
            if self.undo.len() > UNDO_DEPTH {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last_edit = kind;
        self.last_edit_time = now;
    }
    pub fn changed(&mut self) {
        if let Some(p) = self.doc.paras.get(self.caret.p) {
            let fmt = p.fmt;
            if fmt.table_id > 0 {
                self.doc
                    .evaluate_table_formulas_live(fmt.table_id, (fmt.table_row as usize, fmt.table_col as usize));
            }
        }
        self.rev += 1;
        self.dirty = true;
        self.scroll_to_caret = true;
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo(&mut self) {
        if let Some(s) = self.undo.pop() {
            self.redo.push(Snapshot { doc: self.doc.clone(), caret: self.caret, anchor: self.anchor });
            self.doc = s.doc;
            self.caret = self.doc.clamp(s.caret);
            self.anchor = self.doc.clamp(s.anchor);
            self.last_edit = EditKind::Other;
            self.changed();
        }
    }
    pub fn redo(&mut self) {
        if let Some(s) = self.redo.pop() {
            self.undo.push(Snapshot { doc: self.doc.clone(), caret: self.caret, anchor: self.anchor });
            self.doc = s.doc;
            self.caret = self.doc.clamp(s.caret);
            self.anchor = self.doc.clamp(s.anchor);
            self.last_edit = EditKind::Other;
            self.changed();
        }
    }

    // ── editing ─────────────────────────────────────────────
    pub fn typing_style(&self) -> CharStyle {
        if let Some(p) = self.pending {
            return p;
        }
        if self.has_selection() {
            let (a, _) = self.selection();
            return self.doc.style_at(self.doc.next(a));
        }
        self.doc.style_at(self.caret)
    }

    pub fn delete_selection(&mut self) -> bool {
        if !self.has_selection() {
            return false;
        }
        let (a, b) = self.selection();
        self.caret = self.doc.delete_range(a, b);
        self.anchor = self.caret;
        true
    }

    pub fn insert(&mut self, text: &str, now: f64) {
        let mut style = self.typing_style();
        if text == " " || text == "\n" {
            style.link = 0;
        }
        self.checkpoint(EditKind::Typing, now);
        self.delete_selection();
        self.caret = self.doc.insert_text(self.caret, text, style);
        self.anchor = self.caret;
        self.desired_x = None;
        self.changed();
    }

    pub fn type_char(&mut self, s: &str, now: f64, sc: &SmartCorrect) {
        let mut text = s.to_string();
        if sc.quotes && (s == "\"" || s == "'") {
            let prev = if self.caret.c > 0 { Some(self.doc.paras[self.caret.p].text[self.caret.c - 1]) } else { None };
            let opening = prev.is_none_or(|c| c.is_whitespace() || "([{“‘—–".contains(c));
            text = match (s, opening) {
                ("\"", true) => "“",
                ("\"", false) => "”",
                (_, true) => "‘",
                _ => "’",
            }
            .to_string();
        }
        self.insert(&text, now);
        if text == " " && sc.markdown && self.try_markdown_prefix(now) {
            return;
        }
        let mut chars = text.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            if ch == ' ' || ".,;:!?)".contains(ch) {
                if sc.auto_links {
                    self.try_auto_link();
                }
                if sc.enabled {
                    self.smart_correct(sc.table);
                }
            }
        }
    }

    /// Google Docs "Automatically detect Markdown" prefix rules on Space.
    fn try_markdown_prefix(&mut self, now: f64) -> bool {
        let p = self.caret.p;
        let c = self.caret.c;
        let line_prefix: String = self.doc.paras[p].text[..c].iter().collect();
        let (style_idx, list_kind, checked) = match line_prefix.as_str() {
            "# " => (Some(4), None, false),
            "## " => (Some(5), None, false),
            "### " => (Some(6), None, false),
            "> " => (Some(7), None, false),
            "* " | "- " => (None, Some(ListKind::Bullet), false),
            "1. " => (None, Some(ListKind::Number), false),
            "[] " | "[ ] " => (None, Some(ListKind::Checklist), false),
            "[x] " | "[X] " => (None, Some(ListKind::Checklist), true),
            _ => return false,
        };
        self.doc.delete_range(Pos::new(p, 0), Pos::new(p, c));
        self.caret = Pos::new(p, 0);
        self.anchor = self.caret;
        if let Some(si) = style_idx {
            self.apply_named_style(si, now);
        }
        if let Some(lk) = list_kind {
            self.doc.paras[p].fmt.list = lk;
            self.doc.paras[p].fmt.checked = checked;
            self.changed();
        }
        true
    }

    fn try_auto_link(&mut self) {
        let p = self.caret.p;
        let end = self.caret.c.saturating_sub(1);
        let t = &self.doc.paras[p].text;
        let mut start = end;
        while start > 0 && !t[start - 1].is_whitespace() {
            start -= 1;
        }
        if start >= end {
            return;
        }
        let word: String = t[start..end].iter().collect();
        if word.starts_with("https://") || word.starts_with("http://") || word.starts_with("www.") {
            let url = if word.starts_with("www.") { format!("https://{word}") } else { word };
            let lid = self.doc.add_link(&url);
            for s in &mut self.doc.paras[p].styles[start..end] {
                s.link = lid;
                s.underline = true;
                if s.color == [0, 0, 0] {
                    s.color = [11, 87, 208];
                }
            }
            self.changed();
        }
    }

    fn smart_correct(&mut self, table: &[(String, String)]) {
        let p = self.caret.p;
        let end = self.caret.c.saturating_sub(1); // position of the trigger char
        let t = &self.doc.paras[p].text;
        let mut start = end;
        while start > 0 && !t[start - 1].is_whitespace() {
            start -= 1;
        }
        if start >= end {
            return;
        }
        let word: String = t[start..end].iter().collect();
        for (from, to) in table {
            if *from == word {
                let style = self.doc.paras[p].styles[start];
                self.doc.delete_range(Pos::new(p, start), Pos::new(p, end));
                let after = self.doc.insert_text(Pos::new(p, start), to, style);
                self.caret = Pos::new(p, after.c + 1);
                self.anchor = self.caret;
                self.changed();
                return;
            }
        }
    }

    pub fn enter(&mut self, now: f64) {
        self.checkpoint(EditKind::Other, now);
        self.delete_selection();
        // Enter on a table formula (e.g. "=SUM(ABOVE)") evaluates the formula immediately in the cell.
        let p_str = self.doc.paras[self.caret.p].string();
        if self.doc.paras[self.caret.p].fmt.table_id > 0 && p_str.trim_start().starts_with('=') {
            let tid = self.doc.paras[self.caret.p].fmt.table_id;
            self.doc.evaluate_table_formulas(tid);
            let end_c = self.doc.paras.get(self.caret.p).map_or(0, |p| p.len());
            self.caret = self.doc.clamp(Pos::new(self.caret.p, end_c));
            self.anchor = self.caret;
            self.changed();
            return;
        }
        // Enter on "---" turns it into a horizontal divider line.
        if (p_str == "---" || p_str == "***") && self.caret.c == p_str.len() {
            let p = self.caret.p;
            self.doc.delete_range(Pos::new(p, 0), Pos::new(p, p_str.len()));
            self.doc.paras[p].fmt.hr = true;
            self.caret = self.doc.split(Pos::new(p, 0));
            self.anchor = self.caret;
            self.changed();
            return;
        }
        // Enter on an empty list item ends the list.
        let para = &self.doc.paras[self.caret.p];
        if para.text.is_empty() && para.fmt.list != ListKind::None {
            self.doc.paras[self.caret.p].fmt.list = ListKind::None;
            self.doc.paras[self.caret.p].fmt.checked = false;
            self.changed();
            return;
        }
        let prev_fmt = self.doc.paras[self.caret.p].fmt;
        let was_special_block = prev_fmt.callout > 0
            || prev_fmt.code_lang > 0
            || prev_fmt.shading.is_some()
            || !prev_fmt.pborders.is_empty()
            || prev_fmt.style >= 2;
        let mut style = self.typing_style();
        style.link = 0;
        style.chip_id = 0;
        self.pending = None;
        self.caret = self.doc.split(self.caret);
        if !was_special_block
            && self.doc.paras[self.caret.p].text.is_empty()
            && self.doc.paras[self.caret.p].fmt.style == 0
        {
            self.doc.paras[self.caret.p].end_style = style;
        }
        self.anchor = self.caret;
        self.changed();
    }

    pub fn backspace(&mut self, word: bool, now: f64) {
        if let Some(img_id) = self.selected_image {
            self.remove_image(img_id, now);
            return;
        }
        if self.selected_cells.len() > 1 {
            self.checkpoint(EditKind::Delete, now);
            let cells = self.selected_cells.clone();
            let mut tid_eval = 0u32;
            for (tid, r, c) in cells {
                tid_eval = tid;
                self.doc.set_cell_text(tid, r as usize, c as usize, "");
            }
            if tid_eval > 0 {
                self.doc.evaluate_table_formulas(tid_eval);
            }
            self.changed();
            return;
        }
        self.checkpoint(EditKind::Delete, now);
        if !self.delete_selection() {
            let para = &self.doc.paras[self.caret.p];
            if self.caret.c == 0
                && (para.fmt.list != ListKind::None
                    || para.fmt.indent > 0
                    || para.fmt.hr
                    || (para.fmt.image_id > 0 && para.text.is_empty()))
            {
                let empty_text = para.text.is_empty();
                let f = &mut self.doc.paras[self.caret.p].fmt;
                if f.image_id > 0 && empty_text {
                    f.image_id = 0;
                    self.selected_image = None;
                } else if f.hr {
                    f.hr = false;
                } else if f.list != ListKind::None {
                    f.list = ListKind::None;
                    f.checked = false;
                } else {
                    f.indent -= 1;
                }
            } else {
                let from = if word { self.doc.word_left(self.caret) } else { self.doc.prev(self.caret) };
                let cur_f = self.doc.paras[self.caret.p].fmt;
                let prev_f = self.doc.paras[from.p].fmt;
                let crosses_cell = from.p != self.caret.p
                    && (cur_f.table_id > 0 || prev_f.table_id > 0)
                    && (cur_f.table_id != prev_f.table_id
                        || cur_f.table_row != prev_f.table_row
                        || cur_f.table_col != prev_f.table_col);
                if !crosses_cell {
                    self.caret = self.doc.delete_range(from, self.caret);
                }
            }
            self.anchor = self.caret;
        }
        self.changed();
    }

    pub fn delete_forward(&mut self, word: bool, now: f64) {
        if let Some(img_id) = self.selected_image {
            self.remove_image(img_id, now);
            return;
        }
        if self.selected_cells.len() > 1 {
            self.checkpoint(EditKind::Delete, now);
            let cells = self.selected_cells.clone();
            let mut tid_eval = 0u32;
            for (tid, r, c) in cells {
                tid_eval = tid;
                self.doc.set_cell_text(tid, r as usize, c as usize, "");
            }
            if tid_eval > 0 {
                self.doc.evaluate_table_formulas(tid_eval);
            }
            self.changed();
            return;
        }
        self.checkpoint(EditKind::Delete, now);
        if !self.delete_selection() {
            if self.caret.c == 0
                && self.doc.paras[self.caret.p].fmt.image_id > 0
                && self.doc.paras[self.caret.p].text.is_empty()
            {
                self.doc.paras[self.caret.p].fmt.image_id = 0;
                self.selected_image = None;
            } else {
                let to = if word { self.doc.word_right(self.caret) } else { self.doc.next(self.caret) };
                let cur_f = self.doc.paras[self.caret.p].fmt;
                let next_f = self.doc.paras[to.p].fmt;
                let crosses_cell = to.p != self.caret.p
                    && (cur_f.table_id > 0 || next_f.table_id > 0)
                    && (cur_f.table_id != next_f.table_id
                        || cur_f.table_row != next_f.table_row
                        || cur_f.table_col != next_f.table_col);
                if !crosses_cell {
                    self.caret = self.doc.delete_range(self.caret, to);
                }
                self.anchor = self.caret;
            }
        }
        self.changed();
    }

    pub fn insert_image(&mut self, mut img: DocImage, now: f64) {
        self.checkpoint(EditKind::Other, now);
        self.delete_selection();
        let img_id = img.id;
        let cur_p = self.doc.clamp(self.caret).p;
        let cur_has_text = !self.doc.paras[cur_p].text.is_empty();
        let can_join_current = cur_has_text
            && !self.doc.paras[cur_p].fmt.hr
            && self.doc.paras[cur_p].fmt.image_id == 0;

        if can_join_current {
            // Smart Inline Join: weld the picture directly onto the active paragraph or bullet point!
            let max_w_in = (self.doc.page.width - self.doc.page.margin_left - self.doc.page.margin_right).max(2.0);
            let join_cap = (max_w_in * 0.42).clamp(1.2, 2.6);
            if img.width_in > join_cap {
                let aspect = img.aspect_ratio().max(0.1);
                img.width_in = join_cap;
                img.height_in = (join_cap / aspect).clamp(0.35, 8.0);
            }
            if img.anchor == crate::doc::ImageAnchor::Block {
                img.anchor = crate::doc::ImageAnchor::JoinRight;
            }
            if self.doc.paras[cur_p].text.len() < 90 {
                img.valign = 1; // vertically center single lines & short bullet points beside the image
            }
            self.doc.images.push(img);
            self.doc.paras[cur_p].fmt.image_id = img_id;
            self.selected_image = Some(img_id);
            self.changed();
            return;
        }

        // Empty line or paragraph already has an image -> standalone Block figure
        self.doc.images.push(img);
        if !self.doc.paras[self.caret.p].text.is_empty()
            || self.doc.paras[self.caret.p].fmt.hr
            || self.doc.paras[self.caret.p].fmt.image_id > 0
        {
            self.caret = self.doc.split(self.caret);
        }
        let img_p = self.caret.p;
        self.doc.paras[img_p].fmt.image_id = img_id;
        self.doc.paras[img_p].fmt.align = Align::Center;
        if img_p + 1 == self.doc.paras.len() {
            self.doc.split(Pos::new(img_p, 0));
        }
        self.caret = Pos::new(img_p, 0);
        self.anchor = self.caret;
        self.selected_image = Some(img_id);
        self.changed();
    }

    pub fn remove_image(&mut self, img_id: u64, now: f64) {
        self.checkpoint(EditKind::Delete, now);
        for p in &mut self.doc.paras {
            if p.fmt.image_id == img_id {
                p.fmt.image_id = 0;
            }
        }
        self.selected_image = None;
        self.selected_image_rect = None;
        self.changed();
    }

    pub fn page_break(&mut self, now: f64) {
        self.checkpoint(EditKind::Other, now);
        self.delete_selection();
        self.caret = self.doc.split(self.caret);
        self.doc.paras[self.caret.p].fmt.page_break_before = true;
        self.anchor = self.caret;
        self.changed();
    }

    pub fn insert_hr(&mut self, now: f64) {
        self.checkpoint(EditKind::Other, now);
        self.delete_selection();
        if !self.doc.paras[self.caret.p].text.is_empty() {
            self.caret = self.doc.split(self.caret);
        }
        self.doc.paras[self.caret.p].fmt.hr = true;
        self.caret = self.doc.split(self.caret);
        self.anchor = self.caret;
        self.changed();
    }

    pub fn duplicate_para(&mut self, now: f64) {
        self.checkpoint(EditKind::Other, now);
        let p = self.caret.p;
        let cloned = self.doc.paras[p].clone();
        self.doc.paras.insert(p + 1, cloned);
        self.caret = Pos::new(p + 1, self.caret.c);
        self.anchor = self.caret;
        self.changed();
    }

    pub fn select_all(&mut self) {
        self.anchor = Pos::new(0, 0);
        self.caret = self.doc.end();
        self.pending = None;
    }

    /// Change character formatting of the selection, of all selected table cells, or of the next typed text.
    pub fn apply_char(&mut self, now: f64, f: &dyn Fn(&mut CharStyle)) {
        if !self.selected_cells.is_empty() && !self.has_selection() {
            self.checkpoint(EditKind::Other, now);
            let sel_cells = self.selected_cells.clone();
            for p in &mut self.doc.paras {
                if sel_cells.contains(&(p.fmt.table_id, p.fmt.table_row, p.fmt.table_col)) {
                    for s in &mut p.styles {
                        f(s);
                    }
                    f(&mut p.end_style);
                }
            }
            self.changed();
            self.scroll_to_caret = false;
        } else if self.has_selection() {
            self.checkpoint(EditKind::Other, now);
            let (a, b) = self.selection();
            self.doc.restyle(a, b, f);
            self.changed();
            self.scroll_to_caret = false;
        } else {
            let mut s = self.typing_style();
            f(&mut s);
            let para = &mut self.doc.paras[self.caret.p];
            if para.text.is_empty() {
                f(&mut para.end_style);
                self.rev += 1;
            }
            self.pending = Some(s);
        }
    }

    /// Toggle a boolean attribute based on the current state.
    pub fn toggle(&mut self, now: f64, get: fn(&CharStyle) -> bool, set: fn(&mut CharStyle, bool)) {
        let on = !get(&self.typing_style());
        self.apply_char(now, &move |s| set(s, on));
    }

    pub fn apply_para(&mut self, now: f64, f: &dyn Fn(&mut ParaFmt)) {
        self.checkpoint(EditKind::Other, now);
        if !self.selected_cells.is_empty() && !self.has_selection() {
            let sel_cells = self.selected_cells.clone();
            for p in &mut self.doc.paras {
                if sel_cells.contains(&(p.fmt.table_id, p.fmt.table_row, p.fmt.table_col)) {
                    f(&mut p.fmt);
                }
            }
        } else {
            for p in self.doc.para_range(self.anchor, self.caret) {
                f(&mut self.doc.paras[p].fmt);
            }
        }
        self.changed();
        self.scroll_to_caret = false;
    }

    pub fn apply_named_style(&mut self, idx: usize, now: f64) {
        let styles = named_styles();
        let Some(ns) = styles.get(idx) else { return };
        self.checkpoint(EditKind::Other, now);
        for p in self.doc.para_range(self.anchor, self.caret) {
            let para = &mut self.doc.paras[p];
            let keep_break = para.fmt.page_break_before;
            para.fmt = ParaFmt { style: idx, page_break_before: keep_break, ..ns.fmt };
            for s in para.styles.iter_mut() {
                // keep emphasis the writer added, reset the rest to the style's look
                let (b, i, u, lk) = (s.bold && !ns.chr.bold, s.italic && !ns.chr.italic, s.underline, s.link);
                *s = ns.chr;
                s.bold |= b;
                s.italic |= i;
                s.underline |= u;
                s.link = lk;
            }
            para.end_style = ns.chr;
        }
        self.pending = None;
        self.changed();
        self.scroll_to_caret = false;
    }

    pub fn clear_formatting(&mut self, now: f64) {
        let p = self.caret.p;
        let style_idx = self.doc.paras[p].fmt.style;
        let base = named_styles().get(style_idx).map(|s| s.chr).unwrap_or_default();
        self.apply_char(now, &move |s| *s = base);
    }

    pub fn change_case(&mut self, kind: CaseChange, now: f64) {
        if !self.has_selection() {
            let (a, b) = self.doc.word_at(self.caret);
            self.anchor = a;
            self.caret = b;
        }
        self.checkpoint(EditKind::Other, now);
        let (a, b) = self.selection();
        crate::doc::change_case(&mut self.doc, a, b, kind);
        self.changed();
    }

    pub fn paste(&mut self, text: &str, clip: Option<&(String, Fragment)>, now: f64) {
        self.checkpoint(EditKind::Other, now);
        self.delete_selection();
        let norm = text.replace("\r\n", "\n");
        match clip {
            Some((t, frag)) if t.replace("\r\n", "\n") == norm => {
                self.caret = self.doc.insert_fragment(self.caret, frag);
            }
            _ => {
                let style = self.doc.style_at(self.caret);
                self.caret = self.doc.insert_text(self.caret, &norm, style);
            }
        }
        self.anchor = self.caret;
        self.changed();
    }

    pub fn paste_plain(&mut self, text: &str, now: f64) {
        self.checkpoint(EditKind::Other, now);
        self.delete_selection();
        let norm = text.replace("\r\n", "\n");
        let mut style = self.doc.style_at(self.caret);
        style.link = 0;
        self.caret = self.doc.insert_text(self.caret, &norm, style);
        self.anchor = self.caret;
        self.changed();
    }

    pub fn copy(&self) -> Option<(String, Fragment)> {
        if !self.has_selection() {
            return None;
        }
        let (a, b) = self.selection();
        Some((self.doc.text_range(a, b), self.doc.fragment(a, b)))
    }

    pub fn current_style_name(&self) -> &'static str {
        let idx = self.doc.paras[self.doc.clamp(self.caret).p].fmt.style;
        named_styles().get(idx).map_or("Default Text", |s| s.name)
    }

    pub fn set_caret(&mut self, pos: Pos, extend: bool) {
        self.caret = self.doc.clamp(pos);
        if !extend {
            self.anchor = self.caret;
            self.selected_cells.clear();
        }
        self.pending = None;
        self.scroll_to_caret = true;
    }

    /// Selects an entire row `row` in `table_id`.
    pub fn select_table_row(&mut self, table_id: u32, row: usize) {
        self.selected_cells = self.doc.table_row_cells(table_id, row);
        if let Some(pi) = self
            .doc
            .paras
            .iter()
            .position(|p| p.fmt.table_id == table_id && p.fmt.table_row as usize == row)
        {
            self.caret = Pos::new(pi, 0);
            self.anchor = self.caret;
            self.pending = None;
            self.scroll_to_caret = false;
        }
    }

    /// Selects an entire column `col` in `table_id`.
    pub fn select_table_col(&mut self, table_id: u32, col: usize) {
        self.selected_cells = self.doc.table_col_cells(table_id, col);
        if let Some(pi) = self
            .doc
            .paras
            .iter()
            .position(|p| p.fmt.table_id == table_id && p.fmt.table_col as usize == col)
        {
            self.caret = Pos::new(pi, 0);
            self.anchor = self.caret;
            self.pending = None;
            self.scroll_to_caret = false;
        }
    }

    // ── layout ──────────────────────────────────────────────
    pub fn layout(&mut self, ctx: &egui::Context, opts: &ViewOpts) -> Rc<PageLayout> {
        let key = LayoutKey {
            rev: self.rev,
            zoom: opts.zoom,
            draft: opts.draft || self.doc.pageless,
            two_page: opts.two_page,
            ppp: ctx.pixels_per_point(),
            fonts_rev: opts.fonts_rev,
        };
        if let Some((k, l)) = &self.layout {
            if *k == key {
                return l.clone();
            }
        }
        let mut built = layout::build(ctx, &self.doc, opts.book, opts.zoom, opts.draft);
        built.two_page = opts.two_page;
        let l = Rc::new(built);
        self.layout = Some((key, l.clone()));
        l
    }

    /// Misspelled ranges in a paragraph, leaving out the word being typed.
    pub fn spell_errors(&self, sp: &crate::spell::Speller, p: usize) -> Vec<(usize, usize)> {
        let para = &self.doc.paras[p];
        let caret = self.doc.clamp(self.caret);
        sp.errors(&para.text)
            .into_iter()
            .filter(|(a, b)| !(caret.p == p && *a <= caret.c && caret.c <= *b && !self.has_selection() && caret.c == para.len().min(*b) && *b == caret.c))
            .collect()
    }

    fn context_menu(&mut self, resp: &egui::Response, opts: &ViewOpts, cmds: &mut Vec<Cmd>, now: f64) {
        let has_sel = self.has_selection();
        let pos = self.ctx_pos.unwrap_or(self.caret);
        let pos = self.doc.clamp(pos);
        // misspelled word under the click
        let mut wrong: Option<(Pos, Pos, String)> = None;
        if let Some(sp) = opts.speller {
            for (a, b) in self.spell_errors(sp, pos.p) {
                if a <= pos.c && pos.c <= b {
                    let w: String = self.doc.paras[pos.p].text[a..b].iter().collect();
                    wrong = Some((Pos::new(pos.p, a), Pos::new(pos.p, b), w));
                }
            }
        }
        let kp = opts.shortcuts;
        let ctx_img_id = self.doc.paras[pos.p].fmt.image_id;
        self.context_menu_open = false;
        resp.context_menu(|ui| {
            self.context_menu_open = true;
            crate::chrome::fit_menu(
                ui,
                &[
                    ("Image size & caption…", ""),
                    ("Cut", "Ctrl+X"),
                    ("Copy", "Ctrl+C"),
                    ("Paste", "Ctrl+V"),
                    ("Paste without formatting", kp.paste_plain()),
                    ("Comment", "Ctrl+Alt+M"),
                    ("Insert link", "Ctrl+K"),
                    ("Insert image from file…", ""),
                    ("Insert smart chip / building block", "@"),
                    ("Define word", kp.dictionary()),
                    ("Select All", "Ctrl+A"),
                    ("Clear formatting", kp.clear_format()),
                    ("Capitalization", "▸"),
                ],
            );
            if ctx_img_id > 0 {
                if ui.button(egui::RichText::new("Image size & caption…").strong()).clicked() {
                    self.selected_image = Some(ctx_img_id);
                    cmds.push(Cmd::ImageProps(ctx_img_id));
                    ui.close();
                }
                if ui.button("Remove image").clicked() {
                    self.remove_image(ctx_img_id, now);
                    ui.close();
                }
                ui.separator();
            }
            if let (Some((a, b, w)), Some(sp)) = (&wrong, opts.speller) {
                let sugg = sp.suggest(w);
                if sugg.is_empty() {
                    ui.label(egui::RichText::new("No spelling suggestions").weak());
                }
                for s in sugg {
                    if ui.button(egui::RichText::new(&s).strong()).clicked() {
                        self.checkpoint(EditKind::Other, now);
                        let style = self.doc.paras[a.p].styles.get(a.c).copied().unwrap_or_default();
                        self.doc.delete_range(*a, *b);
                        let e = self.doc.insert_text(*a, &s, style);
                        self.set_caret(e, false);
                        self.changed();
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Ignore All").clicked() {
                    sp.ignore(w);
                    self.rev += 1;
                    ui.close();
                }
                if ui.button("Add to Personal Dictionary").clicked() {
                    sp.add(w);
                    self.rev += 1;
                    ui.close();
                }
                ui.separator();
            }
            if ui.add_enabled(has_sel, egui::Button::new("Cut").shortcut_text("Ctrl+X")).clicked() {
                cmds.push(Cmd::Cut);
                ui.close();
            }
            if ui.add_enabled(has_sel, egui::Button::new("Copy").shortcut_text("Ctrl+C")).clicked() {
                cmds.push(Cmd::Copy);
                ui.close();
            }
            if ui.add(egui::Button::new("Paste").shortcut_text("Ctrl+V")).clicked() {
                cmds.push(Cmd::Paste);
                ui.close();
            }
            if ui.add(egui::Button::new("Paste without formatting").shortcut_text(kp.paste_plain())).clicked() {
                cmds.push(Cmd::PastePlain);
                ui.close();
            }
            ui.separator();
            if ui.add(egui::Button::new("Comment").shortcut_text("Ctrl+Alt+M")).clicked() {
                cmds.push(Cmd::Comment);
                ui.close();
            }
            if ui.add(egui::Button::new("Insert link").shortcut_text("Ctrl+K")).clicked() {
                cmds.push(Cmd::Link);
                ui.close();
            }
            if ui.button("Insert image from file…").clicked() {
                cmds.push(Cmd::InsertImage);
                ui.close();
            }
            if ui.add(egui::Button::new("Insert smart chip / building block").shortcut_text("@")).clicked() {
                cmds.push(Cmd::AtMenu);
                ui.close();
            }
            if ui.add(egui::Button::new("Define word").shortcut_text(kp.dictionary())).clicked() {
                cmds.push(Cmd::Dictionary);
                ui.close();
            }
            ui.separator();
            if ui.add(egui::Button::new("Select All").shortcut_text("Ctrl+A")).clicked() {
                self.select_all();
                ui.close();
            }
            if ui.add(egui::Button::new("Clear formatting").shortcut_text(kp.clear_format())).clicked() {
                self.clear_formatting(now);
                ui.close();
            }
            ui.menu_button("Capitalization", |ui| {
                crate::chrome::fit_menu(
                    ui,
                    &[
                        ("UPPERCASE", ""),
                        ("lowercase", ""),
                        ("Title Case", ""),
                        ("Sentence case", ""),
                    ],
                );
                for (l, k) in [("UPPERCASE", CaseChange::Upper), ("lowercase", CaseChange::Lower), ("Title Case", CaseChange::Title), ("Sentence case", CaseChange::Sentence)] {
                    if ui.button(l).clicked() {
                        self.change_case(k, now);
                        ui.close();
                    }
                }
            });
        });
    }

    pub fn cached_pages(&self) -> usize {
        if let Some(pv) = self.pdf_view.as_ref().filter(|pv| pv.is_exact()) {
            return pv.page_order.len().max(1);
        }
        self.layout.as_ref().map_or(1, |(_, l)| l.pages)
    }

    pub fn first_pos_on_page(&self, page: usize) -> Option<Pos> {
        let (_, l) = self.layout.as_ref()?;
        let line = l.lines.iter().find(|ln| ln.page >= page)?;
        Some(Pos::new(line.para, line.start))
    }

    pub fn sync_carousel_to_current(&mut self) {
        let max_p = self.cached_pages().saturating_sub(1);
        self.carousel_page = self.current_page.min(max_p);
        self.carousel_anim = self.carousel_page as f32;
        self.carousel_wheel_acc = 0.0;
        self.carousel_vscroll = 0.0;
    }

    fn hit(&self, lay: &PageLayout, canvas: Rect, p: Pos2) -> Pos {
        if lay.lines.is_empty() {
            return Pos::default();
        }
        let local = p - canvas.min;
        // Find the page whose rectangle contains `local`, or the closest page in 2D distance
        // so both single-column and two-page side-by-side layouts hit-test accurately.
        let mut best_k = 0usize;
        let mut best_d2 = f32::INFINITY;
        for pg in 0..lay.pages {
            let po = lay.page_origin(pg, canvas.width());
            let pr = Rect::from_min_size(po, lay.page_size);
            let dx = if local.x < pr.min.x {
                pr.min.x - local.x
            } else if local.x > pr.max.x {
                local.x - pr.max.x
            } else {
                0.0
            };
            let dy = if local.y < pr.min.y {
                pr.min.y - local.y
            } else if local.y > pr.max.y {
                local.y - pr.max.y
            } else {
                0.0
            };
            let d2 = dx * dx + dy * dy;
            if d2 < best_d2 {
                best_d2 = d2;
                best_k = pg;
                if d2 == 0.0 {
                    break;
                }
            }
        }
        let po = lay.page_origin(best_k, canvas.width());
        let page_rect = Rect::from_min_size(canvas.min + po.to_vec2(), lay.page_size);
        self.hit_on_page(lay, best_k, page_rect, p)
    }

    fn hit_on_page(&self, lay: &PageLayout, k: usize, page_rect: Rect, p: Pos2) -> Pos {
        if lay.lines.is_empty() {
            return Pos::default();
        }
        let cx = p.x - page_rect.min.x - lay.content_offset.x;
        let cy = p.y - page_rect.min.y - lay.content_offset.y;

        // If the click lands inside a table cell on page `k`, prefer lines belonging to that cell
        let hit_cell = lay
            .cells
            .iter()
            .find(|c| c.page == k && c.rect.contains(pos2(cx, cy)))
            .map(|c| (c.table_id, c.row, c.col));

        let mut best_li: Option<usize> = None;
        let mut best_score = (f32::INFINITY, f32::INFINITY);
        for (i, l) in lay.lines.iter().enumerate() {
            if l.page != k {
                continue;
            }
            if let Some((tid, r, c)) = hit_cell {
                let pfmt = self.doc.paras[l.para].fmt;
                if pfmt.table_id != tid || pfmt.table_row != r || pfmt.table_col != c {
                    continue;
                }
            }
            let dy = if cy < l.y {
                l.y - cy
            } else if cy > l.y + l.height {
                cy - (l.y + l.height)
            } else {
                0.0
            };
            let lx1 = l.x + l.xs.last().copied().unwrap_or(0.0);
            let dx = if cx < l.x {
                l.x - cx
            } else if cx > lx1 {
                cx - lx1
            } else {
                0.0
            };
            let score = (dy, dx);
            if score < best_score {
                best_score = score;
                best_li = Some(i);
            }
        }
        let li = best_li.unwrap_or_else(|| {
            lay.lines
                .iter()
                .position(|l| l.page >= k)
                .unwrap_or(lay.lines.len() - 1)
        });
        let c = lay.char_at_x(li, cx);
        Pos::new(lay.lines[li].para, c)
    }

    fn move_vert(&mut self, lay: &PageLayout, lines: isize, extend: bool) {
        let li = lay.line_of(self.caret.p, self.caret.c);
        let x = self.desired_x.unwrap_or_else(|| lay.x_in_line(li, self.caret.c));
        let cur_fmt = self.doc.paras[self.caret.p].fmt;

        // Inside a table cell, Up/Down must move vertically within the cell and then to the
        // same column in the row above/below — NEVER sideways to an adjacent column!
        if cur_fmt.table_id > 0 && lines.abs() == 1 {
            let tid = cur_fmt.table_id;
            let r = cur_fmt.table_row as usize;
            let c = cur_fmt.table_col as usize;
            let cell_lines: Vec<usize> = lay
                .lines
                .iter()
                .enumerate()
                .filter(|(_, l)| {
                    let f = self.doc.paras[l.para].fmt;
                    f.table_id == tid && f.table_row as usize == r && f.table_col as usize == c
                })
                .map(|(i, _)| i)
                .collect();
            if let Some(pos_in_cell) = cell_lines.iter().position(|&idx| idx == li) {
                let next_in_cell = pos_in_cell as isize + lines;
                if next_in_cell >= 0 && (next_in_cell as usize) < cell_lines.len() {
                    let tli = cell_lines[next_in_cell as usize];
                    let pos = Pos::new(lay.lines[tli].para, lay.char_at_x(tli, x));
                    self.set_caret(pos, extend);
                    self.desired_x = Some(x);
                    return;
                }
            }
            if let Some(tbl) = self.doc.table(tid) {
                let target_row = r as isize + lines;
                if target_row >= 0 && (target_row as usize) < tbl.rows.len() {
                    let tr = target_row as usize;
                    let max_col = tbl.rows[tr].cells.len().saturating_sub(1);
                    let tc = c.min(max_col);
                    if let Some(tp) = self.doc.table_cell_para(tid, tr, tc) {
                        let tli = lay.line_of(tp, 0);
                        let pos = Pos::new(lay.lines[tli].para, lay.char_at_x(tli, x));
                        self.set_caret(pos, extend);
                        self.desired_x = Some(x);
                        return;
                    }
                } else if target_row < 0 {
                    // Move to paragraph immediately before the table
                    let first_tbl_p = self.doc.paras.iter().position(|p| p.fmt.table_id == tid).unwrap_or(0);
                    if first_tbl_p > 0 {
                        let prev_p = first_tbl_p - 1;
                        let tli = lay.line_of(prev_p, self.doc.paras[prev_p].len());
                        let pos = Pos::new(lay.lines[tli].para, lay.char_at_x(tli, x));
                        self.set_caret(pos, extend);
                        self.desired_x = Some(x);
                        return;
                    }
                } else {
                    // Move to paragraph immediately after the table
                    let last_tbl_p = self.doc.paras.iter().rposition(|p| p.fmt.table_id == tid).unwrap_or(self.caret.p);
                    if last_tbl_p + 1 < self.doc.paras.len() {
                        let next_p = last_tbl_p + 1;
                        let tli = lay.line_of(next_p, 0);
                        let pos = Pos::new(lay.lines[tli].para, lay.char_at_x(tli, x));
                        self.set_caret(pos, extend);
                        self.desired_x = Some(x);
                        return;
                    }
                }
            }
        }

        let target = (li as isize + lines).clamp(0, lay.lines.len() as isize - 1) as usize;
        let pos = if target == li && lines < 0 {
            Pos::new(self.caret.p, 0)
        } else if target == li && lines > 0 {
            self.doc.end()
        } else {
            Pos::new(lay.lines[target].para, lay.char_at_x(target, x))
        };
        self.set_caret(pos, extend);
        self.desired_x = Some(x);
    }

    /// Moves cell-to-cell in a table on `Tab` / `Shift+Tab` using exact `(row, col)` grid coordinates.
    /// Pressing `Tab` in the very last cell automatically appends a new row and moves into its first cell.
    pub fn tab_in_table(&mut self, shift: bool, now: f64) -> bool {
        let pfmt = self.doc.paras[self.caret.p].fmt;
        if pfmt.table_id == 0 {
            return false;
        }
        let tid = pfmt.table_id;
        let r = pfmt.table_row as usize;
        let c = pfmt.table_col as usize;
        self.doc.evaluate_table_formulas(tid);
        self.selected_cells.clear();

        let Some(tbl) = self.doc.table(tid) else {
            return true;
        };
        let nrows = tbl.rows.len();
        if nrows == 0 {
            return true;
        }
        let cur_cols = tbl.rows.get(r).map_or(1, |row| row.cells.len()).max(1);

        if !shift {
            let target = if c + 1 < cur_cols {
                Some((r, c + 1))
            } else if r + 1 < nrows {
                Some((r + 1, 0))
            } else {
                None
            };
            if let Some((tr, tc)) = target {
                if let Some(tp) = self.doc.table_cell_para(tid, tr, tc) {
                    let end_c = self.doc.paras[tp].len();
                    self.set_caret(Pos::new(tp, end_c), false);
                }
            } else {
                // At the very last cell of the table: append a new row and jump into its first cell!
                self.checkpoint(EditKind::Other, now);
                if let Some(new_pos) = self.doc.table_insert_row(tid, r, false) {
                    self.set_caret(new_pos, false);
                    self.changed();
                }
            }
        } else {
            let target = if c > 0 {
                Some((r, c - 1))
            } else if r > 0 {
                let prev_cols = tbl.rows[r - 1].cells.len().max(1);
                Some((r - 1, prev_cols - 1))
            } else {
                None
            };
            if let Some((tr, tc)) = target {
                if let Some(tp) = self.doc.table_cell_para(tid, tr, tc) {
                    let end_c = self.doc.paras[tp].len();
                    self.set_caret(Pos::new(tp, end_c), false);
                }
            }
        }
        self.rev += 1;
        true
    }

    // ── keyboard ────────────────────────────────────────────
    #[expect(clippy::too_many_arguments, reason = "Keyboard input handler dispatches over layout, clipboard, command queue, and active mode")]
    pub fn handle_keys_mode(
        &mut self,
        ui: &egui::Ui,
        lay: &PageLayout,
        sc: &SmartCorrect,
        clip: &mut Option<(String, Fragment)>,
        cmds: &mut Vec<Cmd>,
        view_h: f32,
        mode: DocMode,
        shortcuts: ShortcutPreset,
    ) {
        let now = ui.input(|i| i.time);
        let events = ui.input(|i| i.events.clone());
        let lines_per_view = ((view_h / (lay.ppi * 0.2)).max(3.0)) as isize;
        for ev in events {
            match ev {
                Event::Text(t) => {
                    if mode == DocMode::Viewing {
                        continue;
                    }
                    let m = ui.input(|i| i.modifiers);
                    if (m.alt || m.command) && t == "/" {
                        cmds.push(Cmd::SearchMenus);
                        continue;
                    }
                    if !(m.ctrl && !m.alt) && !t.chars().any(|c| c.is_control()) {
                        let prev_ch = if self.caret.c > 0 { Some(self.doc.paras[self.caret.p].text[self.caret.c - 1]) } else { None };
                        if t == "@" && (prev_ch.is_none() || prev_ch == Some(' ')) {
                            cmds.push(Cmd::AtMenu);
                            continue;
                        }
                        if mode == DocMode::Suggesting {
                            let start_pos = self.caret;
                            let mut st = self.typing_style();
                            st.highlight = Some([187, 247, 208]);
                            self.pending = Some(st);
                            self.type_char(&t, now, sc);
                            self.record_suggestion(start_pos, self.caret, &t);
                        } else {
                            self.type_char(&t, now, sc);
                        }
                    }
                }
                Event::Copy => {
                    if let Some(c) = self.copy() {
                        ui.ctx().copy_text(c.0.clone());
                        *clip = Some(c);
                    }
                }
                Event::Cut => {
                    if mode == DocMode::Viewing {
                        continue;
                    }
                    if let Some(c) = self.copy() {
                        ui.ctx().copy_text(c.0.clone());
                        *clip = Some(c);
                        self.checkpoint(EditKind::Other, now);
                        self.delete_selection();
                        self.changed();
                    }
                }
                Event::Paste(s) => {
                    if mode == DocMode::Viewing {
                        continue;
                    }
                    if ui.input(|i| i.modifiers.shift) && matches!(shortcuts, ShortcutPreset::GoogleDocs | ShortcutPreset::WordPro) {
                        self.paste_plain(&s, now);
                    } else {
                        self.paste(&s, clip.as_ref(), now);
                    }
                }
                Event::Key { key, pressed: true, modifiers, .. } => {
                    self.key_mode(key, modifiers, now, lay, lines_per_view, cmds, mode, shortcuts);
                }
                _ => {}
            }
        }
    }

    fn record_suggestion(&mut self, a: Pos, b: Pos, typed: &str) {
        if a.p != b.p {
            return;
        }
        if let Some(last) = self.doc.comments.last_mut() {
            if last.is_suggestion && !last.resolved && last.para == a.p && last.end == a.c {
                last.end = b.c;
                last.quote.push_str(typed);
                last.text = format!("Add: “{}”", last.quote);
                return;
            }
        }
        let id = self.doc.comments.len() as u64 + 1;
        self.doc.comments.push(DocComment {
            id,
            para: a.p,
            start: a.c,
            end: b.c,
            quote: typed.to_string(),
            author: "Reviewer (Suggestion)".into(),
            text: format!("Add: “{typed}”"),
            timestamp: chrono::Local::now().format("%-I:%M %p").to_string(),
            resolved: false,
            replies: Vec::new(),
            is_suggestion: true,
        });
    }

    #[expect(clippy::too_many_arguments, reason = "Key press dispatcher requires layout, command queue, document mode, and shortcut preset")]
    fn key_mode(
        &mut self,
        key: Key,
        m: Modifiers,
        now: f64,
        lay: &PageLayout,
        lpv: isize,
        cmds: &mut Vec<Cmd>,
        mode: DocMode,
        shortcuts: ShortcutPreset,
    ) {
        self.last_edit_time = now;
        let cmd = m.command || m.ctrl;
        let shift = m.shift;
        let alt = m.alt;
        if key != Key::ArrowUp && key != Key::ArrowDown && key != Key::PageUp && key != Key::PageDown {
            self.desired_x = None;
        }
        let ro = mode == DocMode::Viewing;
        match key {
            Key::Slash if alt || cmd => cmds.push(Cmd::SearchMenus),
            Key::ArrowLeft => {
                let pos = if self.has_selection() && !shift {
                    self.selection().0
                } else if cmd {
                    self.doc.word_left(self.caret)
                } else {
                    self.doc.prev(self.caret)
                };
                self.set_caret(pos, shift);
            }
            Key::ArrowRight => {
                let pos = if self.has_selection() && !shift {
                    self.selection().1
                } else if cmd {
                    self.doc.word_right(self.caret)
                } else {
                    self.doc.next(self.caret)
                };
                self.set_caret(pos, shift);
            }
            Key::ArrowUp if cmd => {
                let p = if self.caret.c == 0 && self.caret.p > 0 { self.caret.p - 1 } else { self.caret.p };
                self.set_caret(Pos::new(p, 0), shift);
            }
            Key::ArrowDown if cmd => {
                let p = (self.caret.p + 1).min(self.doc.paras.len() - 1);
                let pos = if p == self.caret.p { Pos::new(p, self.doc.paras[p].len()) } else { Pos::new(p, 0) };
                self.set_caret(pos, shift);
            }
            Key::ArrowUp => self.move_vert(lay, -1, shift),
            Key::ArrowDown => self.move_vert(lay, 1, shift),
            Key::PageUp => self.move_vert(lay, -lpv, shift),
            Key::PageDown => self.move_vert(lay, lpv, shift),
            Key::Home => {
                let pos = if cmd {
                    Pos::new(0, 0)
                } else {
                    let li = lay.line_of(self.caret.p, self.caret.c);
                    Pos::new(self.caret.p, lay.lines[li].start)
                };
                self.set_caret(pos, shift);
            }
            Key::End => {
                let pos = if cmd {
                    self.doc.end()
                } else {
                    let li = lay.line_of(self.caret.p, self.caret.c);
                    let l = &lay.lines[li];
                    let c = if l.last_in_para { l.end } else { l.end.saturating_sub(1).max(l.start) };
                    Pos::new(self.caret.p, c)
                };
                self.set_caret(pos, shift);
            }
            Key::Backspace if !ro => self.backspace(cmd, now),
            Key::Delete if !ro => self.delete_forward(cmd, now),
            Key::Enter if cmd && !ro => self.page_break(now),
            Key::Enter if !ro => self.enter(now),
            Key::Tab if cmd => cmds.push(Cmd::NextTab),
            Key::Tab if !ro => {
                let pfmt = self.doc.paras[self.caret.p].fmt;
                if pfmt.table_id > 0 {
                    self.tab_in_table(shift, now);
                } else if pfmt.list != ListKind::None || (self.has_selection() && self.anchor.p != self.caret.p) {
                    self.apply_para(now, &move |f| {
                        if shift {
                            f.indent = f.indent.saturating_sub(1);
                        } else {
                            f.indent = (f.indent + 1).min(8);
                        }
                    });
                } else if !shift {
                    self.insert("\t", now);
                }
            }
            Key::A if cmd && !shift && !alt => self.select_all(),
            Key::Z if cmd && shift && !ro => self.redo(),
            Key::Z if cmd && !ro => self.undo(),
            Key::Y if cmd && shift && shortcuts == ShortcutPreset::GoogleDocs => cmds.push(Cmd::Dictionary),
            Key::Y if cmd && !shift && !alt && !ro => self.redo(),
            Key::V if cmd && alt && !ro && shortcuts == ShortcutPreset::MsWord => cmds.push(Cmd::PastePlain),
            // Bulleted list in WordPro (Ctrl+Shift+B) vs Bold (Ctrl+B)
            Key::B if cmd && shift && !ro && shortcuts == ShortcutPreset::WordPro => cmds.push(Cmd::BulletList),
            Key::B if cmd && !shift && !ro => self.toggle(now, |s| s.bold, |s, v| s.bold = v),
            Key::I if cmd && !shift && !ro => self.toggle(now, |s| s.italic, |s, v| s.italic = v),
            Key::U if cmd && !shift && !ro => self.toggle(now, |s| s.underline, |s, v| s.underline = v),
            // Strikethrough: Alt+Shift+5 (Google Docs), Ctrl+Shift+X (MS Word), Ctrl+Shift+K (WordPro)
            Key::Num5 if alt && shift && !ro && shortcuts == ShortcutPreset::GoogleDocs => self.toggle(now, |s| s.strike, |s, v| s.strike = v),
            Key::X if cmd && shift && !ro && shortcuts == ShortcutPreset::MsWord => self.toggle(now, |s| s.strike, |s, v| s.strike = v),
            Key::K if cmd && shift && !ro && shortcuts == ShortcutPreset::WordPro => self.toggle(now, |s| s.strike, |s, v| s.strike = v),
            // Lists:
            Key::Num7 if cmd && shift && !ro && matches!(shortcuts, ShortcutPreset::GoogleDocs | ShortcutPreset::MsWord) => cmds.push(Cmd::NumberList),
            Key::Num8 if cmd && shift && !ro && shortcuts == ShortcutPreset::GoogleDocs => cmds.push(Cmd::BulletList),
            Key::Num9 if cmd && shift && !ro => cmds.push(Cmd::Checklist),
            Key::L if cmd && shift && !ro && shortcuts == ShortcutPreset::MsWord => cmds.push(Cmd::BulletList),
            // Paragraph styles:
            Key::Num0 if cmd && alt && !ro && shortcuts == ShortcutPreset::GoogleDocs => self.apply_named_style(0, now),
            Key::N if cmd && shift && !ro && shortcuts == ShortcutPreset::MsWord => self.apply_named_style(0, now),
            Key::N if cmd && shift && !ro && shortcuts == ShortcutPreset::WordPro => cmds.push(Cmd::NumberList),
            Key::Num0 if alt && !cmd && !shift && !ro && shortcuts == ShortcutPreset::WordPro => self.apply_named_style(0, now),
            Key::Num1 if ((cmd && alt && matches!(shortcuts, ShortcutPreset::GoogleDocs | ShortcutPreset::MsWord)) || (alt && !cmd && shortcuts == ShortcutPreset::WordPro)) && !ro => {
                self.apply_named_style(4, now);
            }
            Key::Num2 if ((cmd && alt && matches!(shortcuts, ShortcutPreset::GoogleDocs | ShortcutPreset::MsWord)) || (alt && !cmd && shortcuts == ShortcutPreset::WordPro)) && !ro => {
                self.apply_named_style(5, now);
            }
            Key::Num3 if ((cmd && alt && matches!(shortcuts, ShortcutPreset::GoogleDocs | ShortcutPreset::MsWord)) || (alt && !cmd && shortcuts == ShortcutPreset::WordPro)) && !ro => {
                self.apply_named_style(6, now);
            }
            // Font size step & Superscript / Subscript:
            Key::Period if cmd && shift && !ro && matches!(shortcuts, ShortcutPreset::GoogleDocs | ShortcutPreset::MsWord) => {
                self.apply_char(now, &|s| s.size = (s.size + 1.0).min(MAX_SIZE));
            }
            Key::Comma if cmd && shift && !ro && matches!(shortcuts, ShortcutPreset::GoogleDocs | ShortcutPreset::MsWord) => {
                self.apply_char(now, &|s| s.size = (s.size - 1.0).max(MIN_SIZE));
            }
            Key::Period if cmd && !shift && !ro && matches!(shortcuts, ShortcutPreset::GoogleDocs | ShortcutPreset::WordPro) => {
                let cur = self.typing_style().script;
                let nk = if cur == 1 { 0 } else { 1 };
                self.apply_char(now, &move |s| s.script = nk);
            }
            Key::Comma if cmd && !shift && !ro && matches!(shortcuts, ShortcutPreset::GoogleDocs | ShortcutPreset::WordPro) => {
                let cur = self.typing_style().script;
                let nk = if cur == -1 { 0 } else { -1 };
                self.apply_char(now, &move |s| s.script = nk);
            }
            Key::Equals | Key::Plus if cmd && shift && !ro && shortcuts == ShortcutPreset::MsWord => {
                let cur = self.typing_style().script;
                let nk = if cur == 1 { 0 } else { 1 };
                self.apply_char(now, &move |s| s.script = nk);
            }
            Key::Equals if cmd && !shift && !ro && shortcuts == ShortcutPreset::MsWord => {
                let cur = self.typing_style().script;
                let nk = if cur == -1 { 0 } else { -1 };
                self.apply_char(now, &move |s| s.script = nk);
            }
            Key::F4 if cmd && shortcuts == ShortcutPreset::WordPro => cmds.push(Cmd::Close),
            Key::F4 if shift && !cmd && !alt && !ro && shortcuts == ShortcutPreset::WordPro => {
                self.apply_char(now, &|s| s.size = (s.size - SIZE_STEP).max(MIN_SIZE));
            }
            Key::F4 if !shift && !cmd && !alt && !ro && shortcuts == ShortcutPreset::WordPro => {
                self.apply_char(now, &|s| s.size = (s.size + SIZE_STEP).min(MAX_SIZE));
            }
            // Alignment:
            Key::L if cmd && ((shift && shortcuts == ShortcutPreset::GoogleDocs) || (!shift && shortcuts != ShortcutPreset::MsWord)) && !ro => {
                self.apply_para(now, &|f| f.align = Align::Left);
            }
            Key::L if cmd && !shift && !ro && shortcuts == ShortcutPreset::MsWord => {
                self.apply_para(now, &|f| f.align = Align::Left);
            }
            Key::E if cmd && !ro => self.apply_para(now, &|f| f.align = Align::Center),
            Key::R if cmd && !ro => self.apply_para(now, &|f| f.align = Align::Right),
            Key::J if cmd && !ro => self.apply_para(now, &|f| f.align = Align::Justify),
            // Clear formatting:
            Key::Backslash if cmd && !ro && shortcuts == ShortcutPreset::GoogleDocs => self.clear_formatting(now),
            Key::Space if cmd && !ro && matches!(shortcuts, ShortcutPreset::MsWord | ShortcutPreset::WordPro) => self.clear_formatting(now),
            // Indent / Outdent:
            Key::CloseBracket if cmd && !ro && matches!(shortcuts, ShortcutPreset::GoogleDocs | ShortcutPreset::WordPro) => {
                self.apply_para(now, &|f| f.indent = (f.indent + 1).min(8));
            }
            Key::OpenBracket if cmd && !ro && matches!(shortcuts, ShortcutPreset::GoogleDocs | ShortcutPreset::WordPro) => {
                self.apply_para(now, &|f| f.indent = f.indent.saturating_sub(1));
            }
            Key::M if cmd && shift && !alt && !ro && shortcuts == ShortcutPreset::MsWord => {
                self.apply_para(now, &|f| f.indent = f.indent.saturating_sub(1));
            }
            Key::M if cmd && !shift && !alt && !ro && shortcuts == ShortcutPreset::MsWord => {
                self.apply_para(now, &|f| f.indent = (f.indent + 1).min(8));
            }
            Key::K if cmd && !shift && !ro => cmds.push(Cmd::Link),
            Key::M if cmd && alt => cmds.push(Cmd::Comment),
            Key::F if cmd && alt && !ro => cmds.push(Cmd::Footnote),
            // Word count: Ctrl+Shift+C (Google Docs), Ctrl+Shift+G (MS Word), Ctrl+Shift+W (WordPro)
            Key::C if cmd && shift && shortcuts == ShortcutPreset::GoogleDocs => cmds.push(Cmd::WordCount),
            Key::G if cmd && shift && shortcuts == ShortcutPreset::MsWord => cmds.push(Cmd::WordCount),
            Key::W if cmd && shift && shortcuts == ShortcutPreset::WordPro => cmds.push(Cmd::WordCount),
            Key::F if cmd && shift => cmds.push(Cmd::CompactMode),
            Key::H if cmd && alt && shift => cmds.push(Cmd::VersionHistory),
            Key::D if cmd && !ro => cmds.push(Cmd::DuplicatePara),
            Key::N if cmd && !shift => cmds.push(Cmd::New),
            Key::O if cmd => cmds.push(Cmd::Open),
            Key::S if cmd && shift && matches!(shortcuts, ShortcutPreset::GoogleDocs | ShortcutPreset::WordPro) => cmds.push(Cmd::SaveAs),
            Key::F12 if !cmd && !shift && !alt && shortcuts == ShortcutPreset::MsWord => cmds.push(Cmd::SaveAs),
            Key::S if cmd && !shift => cmds.push(Cmd::Save),
            Key::W if cmd && !shift && matches!(shortcuts, ShortcutPreset::GoogleDocs | ShortcutPreset::MsWord) => cmds.push(Cmd::Close),
            Key::F if cmd && !shift && !alt => {
                if shortcuts == ShortcutPreset::WordPro {
                    cmds.push(Cmd::Replace);
                } else {
                    cmds.push(Cmd::Find);
                }
            }
            Key::H if cmd && !shift && !alt => cmds.push(Cmd::Replace),
            Key::G if cmd && !shift => cmds.push(Cmd::GoTo),
            Key::P if cmd => cmds.push(Cmd::Print),
            Key::Equals | Key::Plus if cmd && shortcuts != ShortcutPreset::MsWord => cmds.push(Cmd::ZoomIn),
            Key::Minus if cmd => cmds.push(Cmd::ZoomOut),
            Key::Num0 if cmd && !alt => cmds.push(Cmd::Zoom100),
            Key::F2 if cmd && shortcuts == ShortcutPreset::WordPro => cmds.push(Cmd::Spell),
            Key::F2 if alt && !cmd && !shift && shortcuts == ShortcutPreset::WordPro => cmds.push(Cmd::Dictionary),
            Key::F7 if shift && !cmd && !alt && shortcuts == ShortcutPreset::MsWord => cmds.push(Cmd::Dictionary),
            Key::F7 if !shift && !cmd && !alt && matches!(shortcuts, ShortcutPreset::GoogleDocs | ShortcutPreset::MsWord) => cmds.push(Cmd::Spell),
            _ => {}
        }
    }

    // ── drawing ─────────────────────────────────────────────
    /// Renders an opened PDF pixel-accurately via `hayro` (on-demand per visible page),
    /// supporting explicit `Read` (clean final view) and `Edit` (in-place text editing) modes.
    /// Editing controls live cleanly in the right-hand PDF Editor side panel.
    fn show_pdf_exact(&mut self, ui: &mut egui::Ui, opts: &ViewOpts) -> (egui::Response, Option<Rect>) {
        let th = opts.theme;
        let is_edit = self.pdf_view.as_ref().is_some_and(|pv| pv.mode == PdfMode::Edit);

        // Escape cancels add-text-box or deselects active block
        if is_edit && ui.input(|i| i.key_pressed(Key::Escape)) {
            if let Some(pv) = self.pdf_view.as_mut() {
                pv.adding_text_box = false;
                pv.selected_block = None;
                pv.editing_checkpointed = None;
                pv.drag = PdfBlockDrag::None;
            }
        }

        let adding_box = self.pdf_view.as_ref().is_some_and(|pv| pv.adding_text_box);
        let annot_tool = self
            .pdf_view
            .as_ref()
            .map_or(crate::pdf_annot::PdfAnnotTool::None, |pv| pv.annot_tool);
        let avail_w = ui.available_width();
        let px_per_pt = (layout::BASE_PPI / 72.0) * opts.zoom;
        let ppp = ui.ctx().pixels_per_point();
        let raster_scale = (px_per_pt * ppp).clamp(0.5, 4.0);
        let scale_key = (raster_scale * 100.0).round() as u32;

        if opts.carousel {
            return self.show_pdf_carousel(ui, opts, is_edit, adding_box, annot_tool, px_per_pt, raster_scale, scale_key);
        }

        let mut total_h = PAGE_GAP;
        let mut max_w = avail_w;
        // (page_idx, page_size, x_offset_in_canvas, y_offset_in_canvas)
        let mut page_rects: Vec<(usize, Vec2, Option<f32>, f32)> = Vec::new();
        if let Some(pv) = &self.pdf_view {
            let n_pages = pv.page_dims_pt.len();
            if opts.two_page && n_pages >= 2 {
                let mut i = 0;
                while i < n_pages {
                    let (lw, lh) = pv.page_dims_pt[i];
                    let lsz = vec2(lw * px_per_pt, lh * px_per_pt);
                    if i + 1 < n_pages {
                        let (rw, rh) = pv.page_dims_pt[i + 1];
                        let rsz = vec2(rw * px_per_pt, rh * px_per_pt);
                        let spread_w = lsz.x + PAGE_GAP + rsz.x;
                        let row_w = (spread_w + PAGE_GAP * 2.0).max(avail_w);
                        max_w = max_w.max(row_w);
                        let base_x = ((row_w - spread_w) * 0.5).max(PAGE_GAP);
                        page_rects.push((i, lsz, Some(base_x), total_h));
                        page_rects.push((i + 1, rsz, Some(base_x + lsz.x + PAGE_GAP), total_h));
                        total_h += lsz.y.max(rsz.y) + PAGE_GAP;
                        i += 2;
                        continue;
                    }
                    max_w = max_w.max(lsz.x + PAGE_GAP * 2.0);
                    page_rects.push((i, lsz, None, total_h));
                    total_h += lsz.y + PAGE_GAP;
                    i += 1;
                }
            } else {
                for (idx, &(w_pt, h_pt)) in pv.page_dims_pt.iter().enumerate() {
                    let sz = vec2(w_pt * px_per_pt, h_pt * px_per_pt);
                    max_w = max_w.max(sz.x + PAGE_GAP * 2.0);
                    page_rects.push((idx, sz, None, total_h));
                    total_h += sz.y + PAGE_GAP;
                }
            }
        }

        let (canvas, resp) = ui.allocate_exact_size(vec2(max_w, total_h.max(200.0)), Sense::click_and_drag());
        let resp = if adding_box || annot_tool != crate::pdf_annot::PdfAnnotTool::None {
            resp.on_hover_cursor(egui::CursorIcon::Crosshair)
        } else {
            resp
        };
        self.canvas_x0 = canvas.min.x;
        self.canvas_w = canvas.width();
        let clip = ui.clip_rect();
        let painter = ui.painter();
        let hover_pos = ui.input(|i| i.pointer.hover_pos());

        let mut page_screen_rects: Vec<(usize, Rect)> = Vec::with_capacity(page_rects.len());
        let pdf_filter = opts.pdf_filter;
        let paper_bg = match pdf_filter {
            crate::pdf::PdfReadFilter::Original => Color32::WHITE,
            crate::pdf::PdfReadFilter::WarmSepia => Color32::from_rgb(245, 236, 215),
            crate::pdf::PdfReadFilter::NightPaper => Color32::from_rgb(22, 26, 33),
        };
        if let Some(pv) = self.pdf_view.as_mut() {
            // Evict textures from previous zoom levels or filters to keep GPU memory bounded
            pv.textures.retain(|&(_, _, _, sk, flt), _| sk == scale_key && flt == pdf_filter);
            for (idx, sz, spread_x, top_y) in page_rects {
                let x = canvas.min.x + spread_x.unwrap_or_else(|| ((canvas.width() - sz.x) * 0.5).max(PAGE_GAP));
                let rect = Rect::from_min_size(pos2(x, canvas.min.y + top_y), sz);
                page_screen_rects.push((idx, rect));
                if !rect.intersects(clip.expand(sz.y * 0.5)) {
                    continue;
                }
                // Soft page drop shadow
                painter.rect_filled(rect.translate(vec2(2.0, 3.0)), 2.0, Color32::from_black_alpha(28));
                painter.rect_filled(rect, 0.0, paper_bg);

                let pref = pv.page_order.get(idx).cloned().unwrap_or(crate::pdf::PdfPageRef {
                    source_idx: 0,
                    page_idx: idx,
                    rotation_deg: 0,
                    width_pt: sz.x / px_per_pt,
                    height_pt: sz.y / px_per_pt,
                });
                let tex_key = (pref.source_idx, pref.page_idx, pref.rotation_deg, scale_key, pdf_filter);
                if !pv.textures.contains_key(&tex_key) {
                    let (rw, rh, rgba) = pv
                        .render_source_page(pref.source_idx, pref.page_idx, raster_scale)
                        .unwrap_or((1, 1, vec![255, 255, 255, 255]));
                    let turns = ((pref.rotation_deg / 90) % 4) as u8;
                    let (fw, fh, mut frgba) = crate::pdf::rotate_rgba_90_cw(rw, rh, rgba, turns);
                    crate::pdf::apply_pdf_read_filter(&mut frgba, pdf_filter);
                    let img = egui::ColorImage::from_rgba_unmultiplied([fw as usize, fh as usize], &frgba);
                    let tex = ui.ctx().load_texture(
                        format!(
                            "pdf_exact_{}_{}_{}_{}_{}_{}",
                            self.id,
                            pref.source_idx,
                            pref.page_idx,
                            pref.rotation_deg,
                            scale_key,
                            pdf_filter.id()
                        ),
                        img,
                        crisp_image_texture_options(),
                    );
                    pv.textures.insert(tex_key, tex);
                }
                let tex = &pv.textures[&tex_key];
                painter.image(
                    tex.id(),
                    rect,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                painter.rect_stroke(rect, 0.0, Stroke::new(1.0, Color32::from_gray(205)), StrokeKind::Outside);
            }
        }

        // Composite background patches + wrapped/aligned/justified edited text on top of the exact PDF pages
        let mut clicked_block: Option<u64> = None;
        let mut active_edit_rect: Option<(u64, Rect)> = None;
        if let Some(pv) = self.pdf_view.as_ref() {
            let sel = pv.selected_block;
            for &(page_idx, page_rect) in &page_screen_rects {
                if !page_rect.intersects(clip.expand(40.0)) {
                    continue;
                }
                for b in pv.blocks.iter().filter(|b| b.page == page_idx) {
                    let bx = page_rect.min.x + b.x_pt * px_per_pt;
                    let by = page_rect.min.y + b.y_pt * px_per_pt;
                    let bw = (b.w_pt * px_per_pt).max(32.0);
                    let bh = (b.h_pt * px_per_pt).max(14.0);
                    let brect = Rect::from_min_size(pos2(bx, by), vec2(bw, bh));

                    // Paint background patch over modified or deleted original PDF text at its original location & width
                    if !b.is_added && (b.modified || b.deleted) {
                        let ox = page_rect.min.x + b.orig_x_pt * px_per_pt;
                        let oy = page_rect.min.y + b.orig_y_pt * px_per_pt;
                        let ow = (b.orig_w_pt * px_per_pt).max(16.0);
                        let orig_rect = Rect::from_min_size(pos2(ox, oy), vec2(ow, bh));
                        let pad_x = 1.5 * px_per_pt;
                        let pad_y = 1.0 * px_per_pt;
                        let patch = Rect::from_min_max(
                            pos2((orig_rect.min.x - pad_x).max(page_rect.min.x), (orig_rect.min.y - pad_y).max(page_rect.min.y)),
                            pos2((orig_rect.max.x + pad_x).min(page_rect.max.x), (orig_rect.max.y + pad_y).min(page_rect.max.y)),
                        );
                        painter.rect_filled(patch, 0.0, Color32::from_rgb(b.bg_color[0], b.bg_color[1], b.bg_color[2]));
                    }

                    if b.deleted {
                        continue;
                    }

                    let (fam, _) = opts.book.family(b.font, b.bold, b.italic);
                    let fid = egui::FontId::new((b.size_pt * px_per_pt).max(6.0), fam);
                    let col = Color32::from_rgb(b.color[0], b.color[1], b.color[2]);

                    // Measure wrapped height so multi-line & justified text boxes expand vertically
                    let line_h_px = (b.size_pt * 1.28 * px_per_pt).max(10.0);
                    let wrapped_paras: Vec<Vec<Vec<String>>> = if b.modified || b.is_added || (is_edit && sel == Some(b.id)) {
                        ui.fonts_mut(|fonts| {
                            let space_w = fonts
                                .layout_no_wrap(" ".to_string(), fid.clone(), col)
                                .rect
                                .width()
                                .max(fid.size * 0.25);
                            b.text
                                .split('\n')
                                .map(|para| {
                                    let words: Vec<&str> = para.split_whitespace().collect();
                                    if words.is_empty() {
                                        return vec![Vec::new()];
                                    }
                                    let mut lines: Vec<Vec<String>> = Vec::new();
                                    let mut cur: Vec<String> = Vec::new();
                                    let mut cur_w = 0.0f32;
                                    for w in words {
                                        let ww = fonts
                                            .layout_no_wrap(w.to_string(), fid.clone(), col)
                                            .rect
                                            .width();
                                        let add = if cur.is_empty() { ww } else { space_w + ww };
                                        if !cur.is_empty() && cur_w + add > bw {
                                            lines.push(std::mem::take(&mut cur));
                                            cur_w = ww;
                                            cur.push(w.to_string());
                                        } else {
                                            cur_w += add;
                                            cur.push(w.to_string());
                                        }
                                    }
                                    if !cur.is_empty() {
                                        lines.push(cur);
                                    }
                                    lines
                                })
                                .collect()
                        })
                    } else {
                        Vec::new()
                    };
                    let total_lines = wrapped_paras.iter().map(|p| p.len()).sum::<usize>().max(1);
                    let rendered_h = (total_lines as f32 * line_h_px).max(bh);
                    let hit_rect = Rect::from_min_size(brect.min, vec2(bw, rendered_h));

                    let is_sel = is_edit && sel == Some(b.id);
                    if is_sel {
                        let edit_w = bw.clamp(40.0 * px_per_pt, (page_rect.max.x - brect.min.x).max(40.0 * px_per_pt));
                        let edit_h = (rendered_h + 6.0).max(bh + 4.0);
                        active_edit_rect = Some((b.id, Rect::from_min_size(brect.min, vec2(edit_w, edit_h))));
                    } else if b.modified || b.is_added {
                        // Layout galleys inside `ui.fonts_mut` first, then paint outside the lock
                        // (calling `painter.text` inside `ui.fonts_mut` re-entrantly locks Fonts and panics).
                        let mut line_y = brect.min.y;
                        let mut paint_galleys: Vec<(Pos2, std::sync::Arc<egui::Galley>)> = Vec::new();
                        ui.fonts_mut(|fonts| {
                            let space_w = fonts
                                .layout_no_wrap(" ".to_string(), fid.clone(), col)
                                .rect
                                .width()
                                .max(fid.size * 0.25);
                            for para_lines in &wrapped_paras {
                                let last_idx = para_lines.len().saturating_sub(1);
                                for (li, words) in para_lines.iter().enumerate() {
                                    if !words.is_empty() {
                                        let is_last = li == last_idx;
                                        if b.align == Align::Justify && !is_last && words.len() >= 2 {
                                            let word_galleys: Vec<std::sync::Arc<egui::Galley>> = words
                                                .iter()
                                                .map(|w| fonts.layout_no_wrap(w.clone(), fid.clone(), col))
                                                .collect();
                                            let total_ww: f32 =
                                                word_galleys.iter().map(|g| g.rect.width()).sum();
                                            let gap = ((bw - total_ww) / (words.len() - 1) as f32)
                                                .max(space_w * 0.5);
                                            let mut cx = brect.min.x;
                                            for g in word_galleys {
                                                let ww = g.rect.width();
                                                paint_galleys.push((pos2(cx, line_y), g));
                                                cx += ww + gap;
                                            }
                                        } else {
                                            let line_str = words.join(" ");
                                            let g = fonts.layout_no_wrap(line_str, fid.clone(), col);
                                            let lw = g.rect.width();
                                            let lx = match b.align {
                                                Align::Left | Align::Justify => brect.min.x,
                                                Align::Center => brect.min.x + ((bw - lw) * 0.5).max(0.0),
                                                Align::Right => brect.min.x + (bw - lw).max(0.0),
                                            };
                                            paint_galleys.push((pos2(lx, line_y), g));
                                        }
                                    }
                                    line_y += line_h_px;
                                }
                            }
                        });
                        for (gpos, galley) in paint_galleys {
                            painter.galley(gpos, galley, col);
                        }
                    }

                    if is_edit && !is_sel {
                        let hov = hover_pos.is_some_and(|hp| hit_rect.expand(2.0).contains(hp));
                        if hov {
                            painter.rect_filled(hit_rect.expand(1.5), 2.0, th.accent.gamma_multiply(0.10));
                            painter.rect_stroke(
                                hit_rect.expand(1.5),
                                2.0,
                                Stroke::new(1.2, th.accent),
                                StrokeKind::Outside,
                            );
                        } else if b.modified || b.is_added {
                            painter.rect_stroke(
                                hit_rect.expand(1.0),
                                2.0,
                                Stroke::new(0.8, th.accent.gamma_multiply(0.35)),
                                StrokeKind::Outside,
                            );
                        }
                        if resp.clicked() && !adding_box {
                            if let Some(pp) = resp.interact_pointer_pos() {
                                if hit_rect.expand(2.5).contains(pp) {
                                    clicked_block = Some(b.id);
                                }
                            }
                        }
                    }
                }
            }
        }

        // Composite live Ctrl+F search highlights & Read-mode text selection over Exact PDF pages
        if !opts.pdf_matches.is_empty() {
            for (mi, m) in opts.pdf_matches.iter().enumerate() {
                if let Some(&(_, page_rect)) = page_screen_rects.iter().find(|&&(pi, _)| pi == m.page) {
                    if !page_rect.intersects(clip.expand(40.0)) {
                        continue;
                    }
                    let mr = Rect::from_min_size(
                        pos2(page_rect.min.x + m.x_pt * px_per_pt, page_rect.min.y + m.y_pt * px_per_pt),
                        vec2(m.w_pt * px_per_pt, m.h_pt * px_per_pt),
                    )
                    .expand(1.5);
                    let is_active = opts.pdf_active_match == Some(mi);
                    let fill = if is_active {
                        Color32::from_rgba_unmultiplied(249, 115, 22, 145)
                    } else {
                        Color32::from_rgba_unmultiplied(250, 204, 21, 115)
                    };
                    painter.rect_filled(mr, 2.5, fill);
                    if is_active {
                        painter.rect_stroke(mr, 2.5, Stroke::new(1.5, Color32::from_rgb(234, 88, 12)), StrokeKind::Outside);
                    }
                }
            }
        }

        // Interactive PDF markup annotations (Highlight, Sticky Note, Signature Stamp, Permanent Redaction)
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            if let Some(pv) = self.pdf_view.as_mut() {
                pv.annot_tool = crate::pdf_annot::PdfAnnotTool::None;
                pv.annot_drag_start = None;
                pv.annot_drag_cur = None;
                pv.selected_annot = None;
            }
        }
        if ui.input(|i| i.key_pressed(Key::Delete)) {
            if let Some(pv) = self.pdf_view.as_mut() {
                if let Some(aid) = pv.selected_annot.take() {
                    pv.annotations.retain(|a| a.id() != aid);
                    self.dirty = true;
                }
            }
        }

        if let Some(pv) = self.pdf_view.as_mut() {
            // Paint existing annotations
            let sel_aid = pv.selected_annot;
            for annot in &pv.annotations {
                let Some(&(_, page_rect)) = page_screen_rects.iter().find(|&&(pi, _)| pi == annot.page()) else {
                    continue;
                };
                if !page_rect.intersects(clip.expand(40.0)) {
                    continue;
                }
                let is_sel = sel_aid == Some(annot.id());
                match annot {
                    crate::pdf_annot::PdfAnnotation::Highlight { rect_pt, color, .. } => {
                        let r = Rect::from_min_size(
                            pos2(page_rect.min.x + rect_pt[0] * px_per_pt, page_rect.min.y + rect_pt[1] * px_per_pt),
                            vec2(rect_pt[2] * px_per_pt, rect_pt[3] * px_per_pt),
                        );
                        painter.rect_filled(r, 2.0, Color32::from_rgba_unmultiplied(color[0], color[1], color[2], 105));
                        if is_sel {
                            painter.rect_stroke(r, 2.0, Stroke::new(1.5, th.accent), StrokeKind::Outside);
                        }
                    }
                    crate::pdf_annot::PdfAnnotation::StickyNote { x_pt, y_pt, text, color, .. } => {
                        let pos = pos2(page_rect.min.x + *x_pt * px_per_pt, page_rect.min.y + *y_pt * px_per_pt);
                        let nr = Rect::from_min_size(pos, vec2(140.0 * opts.zoom, 24.0 * opts.zoom));
                        painter.rect_filled(nr, 4.0, Color32::from_rgb(color[0], color[1], color[2]));
                        painter.rect_stroke(
                            nr,
                            4.0,
                            Stroke::new(if is_sel { 1.8 } else { 1.0 }, if is_sel { th.accent } else { Color32::from_rgb(180, 140, 20) }),
                            StrokeKind::Inside,
                        );
                        let lbl = if text.trim().is_empty() { "Sticky Note" } else { text.trim() };
                        let short: String = lbl.chars().take(24).collect();
                        painter.text(
                            pos2(nr.min.x + 6.0, nr.center().y),
                            egui::Align2::LEFT_CENTER,
                            short,
                            egui::FontId::proportional((10.5 * opts.zoom).clamp(8.0, 16.0)),
                            Color32::from_rgb(40, 32, 12),
                        );
                    }
                    crate::pdf_annot::PdfAnnotation::Signature { rect_pt, strokes, color, .. } => {
                        let r = Rect::from_min_size(
                            pos2(page_rect.min.x + rect_pt[0] * px_per_pt, page_rect.min.y + rect_pt[1] * px_per_pt),
                            vec2(rect_pt[2] * px_per_pt, rect_pt[3] * px_per_pt),
                        );
                        let ink = Color32::from_rgb(color[0], color[1], color[2]);
                        for stroke in strokes {
                            let pts: Vec<Pos2> = stroke
                                .iter()
                                .map(|&[nx, ny]| pos2(r.min.x + nx * r.width(), r.min.y + ny * r.height()))
                                .collect();
                            if pts.len() >= 2 {
                                painter.add(egui::Shape::line(pts, Stroke::new((1.8 * opts.zoom).clamp(1.2, 4.0), ink)));
                            }
                        }
                        if is_sel {
                            painter.rect_stroke(r.expand(2.0), 3.0, Stroke::new(1.5, th.accent), StrokeKind::Outside);
                        }
                    }
                    crate::pdf_annot::PdfAnnotation::Redaction { rect_pt, .. } => {
                        let r = Rect::from_min_size(
                            pos2(page_rect.min.x + rect_pt[0] * px_per_pt, page_rect.min.y + rect_pt[1] * px_per_pt),
                            vec2(rect_pt[2] * px_per_pt, rect_pt[3] * px_per_pt),
                        );
                        painter.rect_filled(r, 0.0, Color32::BLACK);
                        painter.rect_stroke(
                            r,
                            0.0,
                            Stroke::new(if is_sel { 2.0 } else { 1.0 }, Color32::from_rgb(220, 38, 38)),
                            StrokeKind::Outside,
                        );
                    }
                }
            }

            // Handle active markup tool drag/click gestures
            let active_tool = pv.annot_tool;
            match active_tool {
                crate::pdf_annot::PdfAnnotTool::Highlight | crate::pdf_annot::PdfAnnotTool::Redact => {
                    if resp.drag_started() {
                        if let Some(pp) = resp.interact_pointer_pos() {
                            if let Some(&(pi, _)) = page_screen_rects.iter().find(|(_, r)| r.contains(pp)) {
                                pv.annot_drag_start = Some((pi, pp));
                                pv.annot_drag_cur = Some(pp);
                            }
                        }
                    }
                    if resp.dragged() {
                        if let Some(pp) = resp.interact_pointer_pos() {
                            pv.annot_drag_cur = Some(pp);
                        }
                    }
                    if let (Some((_, p0)), Some(p1)) = (pv.annot_drag_start, pv.annot_drag_cur) {
                        let preview = Rect::from_two_pos(p0, p1);
                        if active_tool == crate::pdf_annot::PdfAnnotTool::Redact {
                            painter.rect_filled(preview, 0.0, Color32::from_black_alpha(210));
                            painter.rect_stroke(preview, 0.0, Stroke::new(1.2, Color32::from_rgb(220, 38, 38)), StrokeKind::Outside);
                        } else {
                            painter.rect_filled(preview, 2.0, Color32::from_rgba_unmultiplied(254, 240, 138, 120));
                            painter.rect_stroke(preview, 2.0, Stroke::new(1.0, Color32::from_rgb(202, 138, 4)), StrokeKind::Outside);
                        }
                    }
                    if resp.drag_stopped() {
                        if let (Some((pi, p0)), Some(p1)) = (pv.annot_drag_start.take(), pv.annot_drag_cur.take()) {
                            let sr = Rect::from_two_pos(p0, p1);
                            if sr.width() >= 6.0 && sr.height() >= 4.0 {
                                if let Some(&(_, page_rect)) = page_screen_rects.iter().find(|&&(idx, _)| idx == pi) {
                                    let rect_pt = [
                                        ((sr.min.x - page_rect.min.x) / px_per_pt).max(0.0),
                                        ((sr.min.y - page_rect.min.y) / px_per_pt).max(0.0),
                                        sr.width() / px_per_pt,
                                        sr.height() / px_per_pt,
                                    ];
                                    let id = pv.next_annot_id;
                                    pv.next_annot_id += 1;
                                    if active_tool == crate::pdf_annot::PdfAnnotTool::Redact {
                                        pv.annotations.push(crate::pdf_annot::PdfAnnotation::Redaction {
                                            id,
                                            page: pi,
                                            rect_pt,
                                        });
                                    } else {
                                        pv.annotations.push(crate::pdf_annot::PdfAnnotation::Highlight {
                                            id,
                                            page: pi,
                                            rect_pt,
                                            color: [254, 240, 138],
                                        });
                                    }
                                    pv.selected_annot = Some(id);
                                    self.dirty = true;
                                }
                            }
                        }
                    }
                }
                crate::pdf_annot::PdfAnnotTool::StickyNote => {
                    if resp.clicked() {
                        if let Some(pp) = resp.interact_pointer_pos() {
                            if let Some(&(pi, page_rect)) = page_screen_rects.iter().find(|(_, r)| r.contains(pp)) {
                                let id = pv.next_annot_id;
                                pv.next_annot_id += 1;
                                pv.annotations.push(crate::pdf_annot::PdfAnnotation::StickyNote {
                                    id,
                                    page: pi,
                                    x_pt: ((pp.x - page_rect.min.x) / px_per_pt).max(0.0),
                                    y_pt: ((pp.y - page_rect.min.y) / px_per_pt).max(0.0),
                                    text: "Note".into(),
                                    color: [254, 243, 199],
                                });
                                pv.selected_annot = Some(id);
                                pv.annot_tool = crate::pdf_annot::PdfAnnotTool::None;
                                self.dirty = true;
                            }
                        }
                    }
                }
                crate::pdf_annot::PdfAnnotTool::Signature => {
                    if resp.clicked() {
                        if let Some(pp) = resp.interact_pointer_pos() {
                            if let Some(&(pi, page_rect)) = page_screen_rects.iter().find(|(_, r)| r.contains(pp)) {
                                if let Some(sig) = pv.active_signature.clone() {
                                    let sig_w = 140.0f32;
                                    let sig_h = 46.0f32;
                                    let x_pt = ((pp.x - page_rect.min.x) / px_per_pt - sig_w * 0.5).max(0.0);
                                    let y_pt = ((pp.y - page_rect.min.y) / px_per_pt - sig_h * 0.5).max(0.0);
                                    let id = pv.next_annot_id;
                                    pv.next_annot_id += 1;
                                    pv.annotations.push(crate::pdf_annot::PdfAnnotation::Signature {
                                        id,
                                        page: pi,
                                        rect_pt: [x_pt, y_pt, sig_w, sig_h],
                                        strokes: sig.strokes,
                                        color: [20, 32, 68],
                                    });
                                    pv.selected_annot = Some(id);
                                    pv.annot_tool = crate::pdf_annot::PdfAnnotTool::None;
                                    self.dirty = true;
                                }
                            }
                        }
                    }
                }
                crate::pdf_annot::PdfAnnotTool::None => {}
            }

            // Inline editor for selected StickyNote
            if let Some(sel_id) = pv.selected_annot {
                if let Some(crate::pdf_annot::PdfAnnotation::StickyNote { page, x_pt, y_pt, text, .. }) =
                    pv.annotations.iter_mut().find(|a| a.id() == sel_id)
                {
                    if let Some(&(_, page_rect)) = page_screen_rects.iter().find(|&&(pi, _)| pi == *page) {
                        let edit_pos = pos2(page_rect.min.x + *x_pt * px_per_pt, page_rect.min.y + (*y_pt + 26.0) * px_per_pt);
                        egui::Area::new(ui.make_persistent_id(("pdf_sticky_edit", self.id, sel_id)))
                            .fixed_pos(edit_pos)
                            .order(egui::Order::Foreground)
                            .show(ui.ctx(), |ui| {
                                egui::Frame::popup(ui.style())
                                    .fill(Color32::from_rgb(254, 249, 195))
                                    .stroke(Stroke::new(1.0, Color32::from_rgb(202, 138, 4)))
                                    .show(ui, |ui| {
                                        ui.set_width(200.0);
                                        if ui.add(egui::TextEdit::multiline(text).desired_rows(2).desired_width(192.0)).changed() {
                                            self.dirty = true;
                                        }
                                    });
                            });
                    }
                }
            }
        }

        // Read-mode click/drag text block selection & Ctrl+C copy directly off Exact PDFs
        if !is_edit && annot_tool == crate::pdf_annot::PdfAnnotTool::None {
            if let Some(pv) = self.pdf_view.as_mut() {
                if resp.drag_started() {
                    if let Some(pp) = resp.interact_pointer_pos() {
                        if let Some(&(page_idx, _)) = page_screen_rects.iter().find(|(_, r)| r.contains(pp)) {
                            pv.read_drag_start = Some((page_idx, pp));
                            pv.read_drag_cur = Some(pp);
                        }
                    }
                }
                if resp.dragged() {
                    if let Some(pp) = resp.interact_pointer_pos() {
                        pv.read_drag_cur = Some(pp);
                    }
                }
                if let (Some((drag_page, p0)), Some(p1)) = (pv.read_drag_start, pv.read_drag_cur) {
                    let sel_rect = Rect::from_two_pos(p0, p1);
                    painter.rect_filled(sel_rect, 2.0, th.accent.gamma_multiply(0.14));
                    painter.rect_stroke(sel_rect, 2.0, Stroke::new(1.0, th.accent.gamma_multiply(0.7)), StrokeKind::Inside);
                    if let Some(&(_, page_rect)) = page_screen_rects.iter().find(|&&(pi, _)| pi == drag_page) {
                        pv.read_selected_blocks.clear();
                        for b in &pv.blocks {
                            if b.deleted || b.page != drag_page {
                                continue;
                            }
                            let br = Rect::from_min_size(
                                pos2(page_rect.min.x + b.x_pt * px_per_pt, page_rect.min.y + b.y_pt * px_per_pt),
                                vec2(b.w_pt * px_per_pt, b.h_pt.max(b.size_pt * 1.25) * px_per_pt),
                            );
                            if br.intersects(sel_rect) {
                                pv.read_selected_blocks.push(b.id);
                            }
                        }
                    }
                }
                if resp.drag_stopped() {
                    pv.read_drag_start = None;
                    pv.read_drag_cur = None;
                }
                if resp.clicked() {
                    if let Some(pp) = resp.interact_pointer_pos() {
                        let mut hit = None;
                        for &(page_idx, page_rect) in &page_screen_rects {
                            if !page_rect.contains(pp) {
                                continue;
                            }
                            for b in &pv.blocks {
                                if b.deleted || b.page != page_idx {
                                    continue;
                                }
                                let br = Rect::from_min_size(
                                    pos2(page_rect.min.x + b.x_pt * px_per_pt, page_rect.min.y + b.y_pt * px_per_pt),
                                    vec2(b.w_pt * px_per_pt, b.h_pt.max(b.size_pt * 1.25) * px_per_pt),
                                )
                                .expand(2.0);
                                if br.contains(pp) {
                                    hit = Some(b.id);
                                    break;
                                }
                            }
                        }
                        pv.read_selected_blocks.clear();
                        if let Some(id) = hit {
                            pv.read_selected_blocks.push(id);
                        }
                    }
                }
                // Highlight selected blocks in Read mode
                for &(page_idx, page_rect) in &page_screen_rects {
                    if !page_rect.intersects(clip.expand(40.0)) {
                        continue;
                    }
                    for b in &pv.blocks {
                        if !b.deleted && b.page == page_idx && pv.read_selected_blocks.contains(&b.id) {
                            let br = Rect::from_min_size(
                                pos2(page_rect.min.x + b.x_pt * px_per_pt, page_rect.min.y + b.y_pt * px_per_pt),
                                vec2(b.w_pt * px_per_pt, b.h_pt.max(b.size_pt * 1.25) * px_per_pt),
                            )
                            .expand(1.5);
                            painter.rect_filled(br, 2.0, th.selection);
                        }
                    }
                }
            }
        }

        // Handle clicks on the PDF page in Edit mode (select block, add text box, or deselect)
        let mut just_added_block: Option<u64> = None;
        let is_dragging_block = self.pdf_view.as_ref().is_some_and(|pv| pv.drag.is_active());
        if is_edit && resp.clicked() && !is_dragging_block {
            if let Some(id) = clicked_block {
                if let Some(pv) = self.pdf_view.as_mut() {
                    pv.selected_block = Some(id);
                    pv.editing_checkpointed = None;
                }
            } else if let Some(pp) = resp.interact_pointer_pos() {
                if adding_box {
                    if let Some(&(page_idx, page_rect)) = page_screen_rects.iter().find(|(_, r)| r.contains(pp)) {
                        let x_pt = ((pp.x - page_rect.min.x) / px_per_pt).max(0.0);
                        let y_pt = ((pp.y - page_rect.min.y) / px_per_pt).max(0.0);
                        if let Some(pv) = self.pdf_view.as_mut() {
                            pv.checkpoint();
                            let id = pv.next_block_id;
                            pv.next_block_id += 1;
                            pv.blocks.push(crate::pdf_import::PdfTextBlock {
                                id,
                                page: page_idx,
                                x_pt,
                                y_pt,
                                orig_x_pt: x_pt,
                                orig_y_pt: y_pt,
                                orig_w_pt: 200.0,
                                w_pt: 200.0,
                                h_pt: 16.0,
                                original_text: String::new(),
                                text: String::new(),
                                font: crate::doc::DEFAULT_FONT,
                                size_pt: 12.0,
                                bold: false,
                                italic: false,
                                align: Align::Left,
                                color: [0, 0, 0],
                                bg_color: [255, 255, 255],
                                deleted: false,
                                is_added: true,
                                modified: true,
                            });
                            pv.selected_block = Some(id);
                            pv.adding_text_box = false;
                            pv.editing_checkpointed = Some(id);
                            just_added_block = Some(id);
                            self.rev += 1;
                            self.dirty = true;
                        }
                    }
                } else if let Some(pv) = self.pdf_view.as_mut() {
                    pv.selected_block = None;
                    pv.editing_checkpointed = None;
                }
            }
        }

        // Render live inline TextEdit + floating Move handle + right-edge Width resize handle
        if is_edit && self.pdf_view.as_ref().is_some_and(|pv| pv.selected_block.is_some()) {
            if let Some((sel_id, edit_rect)) = active_edit_rect {
                let mut text_changed = false;
                let mut geom_changed = false;
                if let Some(pv) = self.pdf_view.as_mut() {
                    if let Some(idx) = pv.blocks.iter().position(|b| b.id == sel_id) {
                        let (page_idx, font_idx, size_pt, bold, italic, align, color, bg_color, cur_x_pt, cur_y_pt, cur_w_pt) = {
                            let b = &pv.blocks[idx];
                            (b.page, b.font, b.size_pt, b.bold, b.italic, b.align, b.color, b.bg_color, b.x_pt, b.y_pt, b.w_pt)
                        };
                        let (pw_pt, ph_pt) = pv.page_dims_pt.get(page_idx).copied().unwrap_or((612.0, 792.0));
                        let (fam, _) = opts.book.family(font_idx, bold, italic);
                        let fid = egui::FontId::new((size_pt * px_per_pt).max(8.0), fam);
                        let bg_c = Color32::from_rgb(bg_color[0], bg_color[1], bg_color[2]);
                        let fg_c = Color32::from_rgb(color[0], color[1], color[2]);

                        // 1. Floating "⋮⋮ Move" handle directly above the text box
                        let handle_h = 18.0;
                        let handle_w = 64.0;
                        let handle_y = (edit_rect.min.y - handle_h - 3.0).max(clip.min.y + 2.0);
                        let handle_rect = Rect::from_min_size(pos2(edit_rect.min.x - 1.5, handle_y), vec2(handle_w, handle_h));
                        let handle_id = egui::Id::unique(("pdf_block_move", self.id, sel_id));
                        let handle_resp = ui
                            .interact(handle_rect, handle_id, Sense::click_and_drag())
                            .on_hover_text("Drag to move this text box anywhere on the page")
                            .on_hover_cursor(if matches!(pv.drag, PdfBlockDrag::Move { .. }) {
                                egui::CursorIcon::Grabbing
                            } else {
                                egui::CursorIcon::Grab
                            });

                        // 2. Right-edge Width resize handle
                        let resize_h = edit_rect.height().clamp(18.0, 34.0);
                        let resize_rect = Rect::from_center_size(
                            pos2(edit_rect.max.x + 3.0, edit_rect.center().y),
                            vec2(8.0, resize_h),
                        );
                        let resize_id = egui::Id::unique(("pdf_block_resize_w", self.id, sel_id));
                        let resize_resp = ui
                            .interact(resize_rect, resize_id, Sense::click_and_drag())
                            .on_hover_text("Drag left or right to resize text box width")
                            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);

                        if handle_resp.drag_started() {
                            if let Some(ptr) = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos())) {
                                pv.checkpoint();
                                pv.drag = PdfBlockDrag::Move {
                                    id: sel_id,
                                    start_ptr: ptr,
                                    start_x_pt: cur_x_pt,
                                    start_y_pt: cur_y_pt,
                                };
                            }
                        } else if resize_resp.drag_started() {
                            if let Some(ptr) = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos())) {
                                pv.checkpoint();
                                pv.drag = PdfBlockDrag::ResizeWidth {
                                    id: sel_id,
                                    start_ptr_x: ptr.x,
                                    start_w_pt: cur_w_pt,
                                };
                            }
                        }

                        match pv.drag {
                            PdfBlockDrag::Move {
                                id,
                                start_ptr,
                                start_x_pt,
                                start_y_pt,
                            } if id == sel_id => {
                                if ui.input(|i| i.pointer.primary_down()) {
                                    if let Some(cur_ptr) = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos())) {
                                        let dx_pt = (cur_ptr.x - start_ptr.x) / px_per_pt.max(0.1);
                                        let dy_pt = (cur_ptr.y - start_ptr.y) / px_per_pt.max(0.1);
                                        let nx = (start_x_pt + dx_pt).clamp(0.0, (pw_pt - 20.0).max(0.0));
                                        let ny = (start_y_pt + dy_pt).clamp(0.0, (ph_pt - 14.0).max(0.0));
                                        let b = &mut pv.blocks[idx];
                                        if (b.x_pt - nx).abs() > 0.05 || (b.y_pt - ny).abs() > 0.05 {
                                            b.x_pt = nx;
                                            b.y_pt = ny;
                                            b.modified = true;
                                            geom_changed = true;
                                        }
                                    }
                                } else {
                                    pv.drag = PdfBlockDrag::None;
                                }
                            }
                            PdfBlockDrag::ResizeWidth {
                                id,
                                start_ptr_x,
                                start_w_pt,
                            } if id == sel_id => {
                                if ui.input(|i| i.pointer.primary_down()) {
                                    if let Some(cur_ptr) = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos())) {
                                        let dx_pt = (cur_ptr.x - start_ptr_x) / px_per_pt.max(0.1);
                                        let max_w = (pw_pt - cur_x_pt).max(40.0);
                                        let nw = (start_w_pt + dx_pt).clamp(40.0, max_w);
                                        let b = &mut pv.blocks[idx];
                                        if (b.w_pt - nw).abs() > 0.05 {
                                            b.w_pt = nw;
                                            b.modified = true;
                                            geom_changed = true;
                                        }
                                    }
                                } else {
                                    pv.drag = PdfBlockDrag::None;
                                }
                            }
                            _ => {}
                        }

                        ui.painter().rect_filled(edit_rect.expand(1.5), 2.0, bg_c);
                        ui.painter().rect_stroke(
                            edit_rect.expand(1.5),
                            2.0,
                            Stroke::new(1.5, th.accent),
                            StrokeKind::Outside,
                        );
                        // Paint Move pill
                        let handle_bg = if handle_resp.hovered() || matches!(pv.drag, PdfBlockDrag::Move { .. }) {
                            th.accent
                        } else {
                            th.accent.gamma_multiply(0.88)
                        };
                        ui.painter().rect_filled(handle_rect, 4.0, handle_bg);
                        ui.painter().text(
                            handle_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "⋮⋮ Move",
                            egui::FontId::proportional(10.5),
                            Color32::WHITE,
                        );
                        // Paint Right-Edge Width resize handle
                        let r_bg = if resize_resp.hovered() || matches!(pv.drag, PdfBlockDrag::ResizeWidth { .. }) {
                            th.accent
                        } else {
                            Color32::WHITE
                        };
                        ui.painter().rect_filled(resize_rect, 3.0, r_bg);
                        ui.painter().rect_stroke(resize_rect, 3.0, Stroke::new(1.5, th.accent), StrokeKind::Inside);

                        // Live geometry badge while moving or resizing
                        if pv.drag.block_id() == Some(sel_id) {
                            let b = &pv.blocks[idx];
                            let badge_txt = match pv.drag {
                                PdfBlockDrag::Move { .. } => format!("X:{:.0}  Y:{:.0} pt", b.x_pt, b.y_pt),
                                PdfBlockDrag::ResizeWidth { .. } => format!("W:{:.0} pt", b.w_pt),
                                PdfBlockDrag::None => String::new(),
                            };
                            let coord_rect = Rect::from_min_size(
                                pos2(handle_rect.max.x + 6.0, handle_rect.min.y),
                                vec2(96.0, handle_h),
                            );
                            ui.painter().rect_filled(coord_rect, 4.0, Color32::from_black_alpha(185));
                            ui.painter().text(
                                coord_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                badge_txt,
                                egui::FontId::monospace(10.0),
                                Color32::WHITE,
                            );
                        }

                        let h_align = match align {
                            Align::Center => egui::Align::Center,
                            Align::Right => egui::Align::Max,
                            Align::Left | Align::Justify => egui::Align::Min,
                        };
                        let prev_text = pv.blocks[idx].text.clone();
                        let te_id = egui::Id::unique(("pdf_inline_edit", self.id, sel_id));
                        let te_resp = ui.put(
                            edit_rect,
                            egui::TextEdit::multiline(&mut pv.blocks[idx].text)
                                .id(te_id)
                                .font(fid)
                                .text_color(fg_c)
                                .background_color(bg_c)
                                .align(egui::Align2::new(h_align, egui::Align::TOP))
                                .frame(egui::Frame::NONE)
                                .desired_rows(1),
                        );
                        if !te_resp.has_focus() && (clicked_block == Some(sel_id) || just_added_block == Some(sel_id)) {
                            te_resp.request_focus();
                        }
                        if te_resp.changed() {
                            if pv.editing_checkpointed != Some(sel_id) {
                                let mut snap = pv.blocks.clone();
                                snap[idx].text = prev_text;
                                pv.undo.push(snap);
                                if pv.undo.len() > 64 {
                                    pv.undo.remove(0);
                                }
                                pv.redo.clear();
                                pv.editing_checkpointed = Some(sel_id);
                            }
                            let b = &mut pv.blocks[idx];
                            b.modified = b.is_added || b.text != b.original_text;
                            text_changed = true;
                        }
                    }
                }
                if text_changed || geom_changed {
                    self.rev += 1;
                    self.dirty = true;
                }
            }
        }

        (resp, None)
    }

    // ── Carousel View (Apple Time Machine / Cover Flow) ─────

    fn advance_carousel_anim(&mut self, ui: &egui::Ui, num_pages: usize) {
        let max_p = num_pages.saturating_sub(1);
        self.carousel_page = self.carousel_page.min(max_p);
        self.carousel_anim = self.carousel_anim.clamp(0.0, max_p as f32);
        let target = self.carousel_page as f32;
        if (self.carousel_anim - target).abs() > 0.002 {
            let dt = ui.input(|i| i.stable_dt).clamp(0.001, 0.05);
            let alpha = 1.0 - (-12.0 * dt).exp();
            self.carousel_anim += (target - self.carousel_anim) * alpha;
            if (self.carousel_anim - target).abs() <= 0.002 {
                self.carousel_anim = target;
            } else {
                ui.ctx().request_repaint();
            }
        } else {
            self.carousel_anim = target;
        }
    }

    /// Consumes mouse-wheel / trackpad scroll inside Carousel View and returns `Some(new_page)`
    /// when a page transition should occur.
    fn handle_carousel_wheel(
        &mut self,
        ui: &egui::Ui,
        viewport: Rect,
        center_rect: Option<Rect>,
        max_vscroll: f32,
        num_pages: usize,
    ) -> Option<usize> {
        if num_pages <= 1 {
            return None;
        }
        let (hover_pos, mod_zoom, wheel_events) = ui.input(|i| {
            let mut evs = Vec::new();
            for ev in &i.events {
                if let Event::MouseWheel { unit, delta, .. } = *ev {
                    evs.push((unit, delta));
                }
            }
            (i.pointer.hover_pos(), i.modifiers.command || i.modifiers.ctrl, evs)
        });
        if mod_zoom || wheel_events.is_empty() {
            return None;
        }
        let hp = hover_pos?;
        if !viewport.contains(hp) {
            return None;
        }

        let over_center = center_rect.is_some_and(|r| r.contains(hp));
        let mut step: isize = 0;

        for (unit, delta) in wheel_events {
            match unit {
                egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                    // Horizontal scroll always navigates pages; vertical scroll over a tall
                    // zoomed-in center page scrolls vertically until hitting top/bottom bounds.
                    if delta.x.abs() >= 0.2 {
                        step += if delta.x > 0.0 { 1 } else { -1 };
                    } else if delta.y.abs() >= 0.2 {
                        if max_vscroll > 2.0 && over_center {
                            let scroll_px = -delta.y * 28.0;
                            let prev = self.carousel_vscroll;
                            self.carousel_vscroll = (self.carousel_vscroll + scroll_px).clamp(0.0, max_vscroll);
                            let hit_bottom = scroll_px > 0.0 && prev >= max_vscroll - 1.0;
                            let hit_top = scroll_px < 0.0 && prev <= 1.0;
                            if hit_bottom {
                                step += 1;
                            } else if hit_top {
                                step -= 1;
                            }
                        } else {
                            // Standard scroll wheel: scroll down (delta.y < 0) advances to the next page
                            // on the right so pages glide to the left.
                            step += if delta.y < 0.0 { 1 } else { -1 };
                        }
                    }
                }
                egui::MouseWheelUnit::Point => {
                    if max_vscroll > 2.0 && over_center && delta.y.abs() >= delta.x.abs() {
                        let scroll_px = -delta.y;
                        let prev = self.carousel_vscroll;
                        self.carousel_vscroll = (self.carousel_vscroll + scroll_px).clamp(0.0, max_vscroll);
                        let hit_bottom = scroll_px > 0.0 && prev >= max_vscroll - 1.0;
                        let hit_top = scroll_px < 0.0 && prev <= 1.0;
                        if hit_bottom || hit_top {
                            self.carousel_wheel_acc += scroll_px;
                        } else {
                            self.carousel_wheel_acc = 0.0;
                        }
                    } else {
                        let primary = if delta.x.abs() > delta.y.abs() { -delta.x } else { -delta.y };
                        self.carousel_wheel_acc += primary;
                    }
                    const THRESHOLD: f32 = 64.0;
                    while self.carousel_wheel_acc >= THRESHOLD {
                        step += 1;
                        self.carousel_wheel_acc -= THRESHOLD;
                    }
                    while self.carousel_wheel_acc <= -THRESHOLD {
                        step -= 1;
                        self.carousel_wheel_acc += THRESHOLD;
                    }
                }
            }
        }

        if step != 0 {
            let max_p = num_pages.saturating_sub(1) as isize;
            let next = (self.carousel_page as isize + step).clamp(0, max_p) as usize;
            if next != self.carousel_page {
                return Some(next);
            }
        }
        None
    }

    fn select_carousel_page(&mut self, target_page: usize, lay: &PageLayout, ui: &egui::Ui, focus_id: egui::Id) {
        let clamped = target_page.min(lay.pages.saturating_sub(1));
        self.carousel_page = clamped;
        self.current_page = clamped;
        self.carousel_vscroll = 0.0;
        self.carousel_wheel_acc = 0.0;
        self.selected_image = None;
        // Move caret onto the newly centered page so the user can edit it immediately
        let cur_caret = self.doc.clamp(self.caret);
        let cur_line = lay.line_of(cur_caret.p, cur_caret.c);
        let caret_page = lay.lines.get(cur_line).map_or(0, |l| l.page);
        if caret_page != clamped {
            if let Some(line) = lay.lines.iter().find(|l| l.page >= clamped) {
                let pos = Pos::new(line.para, line.start);
                self.set_caret(pos, false);
                self.scroll_to_caret = false;
            }
        }
        ui.memory_mut(|m| m.request_focus(focus_id));
        ui.ctx().request_repaint();
    }

    fn paint_carousel_depth_effects(
        painter: &egui::Painter,
        rect: Rect,
        dist: f32,
        opacity: f32,
        hovered: bool,
        page_num: usize,
        th: &Theme,
    ) {
        let abs_d = dist.abs();
        if abs_d <= 0.04 {
            return;
        }
        // Subtle inner-edge occlusion gradient where the card tucks behind its closer neighbor
        let grad_w = (rect.width() * 0.14).clamp(10.0, 32.0);
        let max_shadow_a = ((48.0 + abs_d * 10.0).min(85.0) * opacity) as u8;
        let dark_edge = Color32::from_black_alpha(max_shadow_a);
        let clear = Color32::from_black_alpha(0);
        let (g_rect, left_col, right_col) = if dist > 0.0 {
            (
                Rect::from_min_max(rect.min, pos2((rect.min.x + grad_w).min(rect.max.x), rect.max.y)),
                dark_edge,
                clear,
            )
        } else {
            (
                Rect::from_min_max(pos2((rect.max.x - grad_w).max(rect.min.x), rect.min.y), rect.max),
                clear,
                dark_edge,
            )
        };
        let mut mesh = egui::Mesh::default();
        let uv = egui::epaint::WHITE_UV;
        mesh.vertices.push(egui::epaint::Vertex { pos: g_rect.left_top(), uv, color: left_col });
        mesh.vertices.push(egui::epaint::Vertex { pos: g_rect.right_top(), uv, color: right_col });
        mesh.vertices.push(egui::epaint::Vertex { pos: g_rect.right_bottom(), uv, color: right_col });
        mesh.vertices.push(egui::epaint::Vertex { pos: g_rect.left_bottom(), uv, color: left_col });
        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
        painter.add(egui::Shape::mesh(mesh));

        // Atmospheric perspective depth veil (recedes gently into workspace; brightens on hover)
        let base_veil = (abs_d * 0.085).clamp(0.0, 0.30);
        let veil_alpha = if hovered { base_veil * 0.35 } else { base_veil } * opacity;
        if veil_alpha > 0.01 {
            let [wr, wg, wb, _] = th.workspace.to_array();
            painter.rect_filled(
                rect,
                2.0,
                Color32::from_rgba_unmultiplied(wr, wg, wb, (veil_alpha * 255.0) as u8),
            );
        }

        // Crisp card border (accent highlight on hover)
        if hovered {
            painter.rect_stroke(rect, 2.5, Stroke::new(2.0, th.accent), StrokeKind::Outside);
            let badge_w = 60.0_f32.min((rect.width() - 8.0).max(36.0));
            let badge_x = if dist > 0.0 {
                (rect.max.x - badge_w - 6.0).max(rect.min.x + 4.0)
            } else {
                (rect.min.x + 6.0).min((rect.max.x - badge_w - 4.0).max(rect.min.x))
            };
            let badge = Rect::from_min_size(pos2(badge_x, rect.min.y + 8.0), vec2(badge_w, 20.0));
            painter.rect_filled(badge, 6.0, th.accent);
            painter.text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                format!("Page {page_num}"),
                egui::FontId::proportional(10.5),
                Color32::WHITE,
            );
        } else {
            painter.rect_stroke(
                rect,
                2.0,
                Stroke::new(1.0, th.page_border.gamma_multiply(opacity)),
                StrokeKind::Inside,
            );
            // Subtle outer-corner page number tag for quick orientation
            if abs_d >= 0.45 && rect.height() > 90.0 && opacity > 0.35 {
                let tag_w = 24.0;
                let tag_x = if dist > 0.0 {
                    rect.max.x - tag_w - 6.0
                } else {
                    rect.min.x + 6.0
                };
                let tag = Rect::from_min_size(pos2(tag_x, rect.max.y - 22.0), vec2(tag_w, 16.0));
                painter.rect_filled(
                    tag,
                    4.0,
                    Color32::from_black_alpha((90.0 * opacity) as u8),
                );
                painter.text(
                    tag.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{page_num}"),
                    egui::FontId::proportional(9.5),
                    Color32::from_white_alpha((225.0 * opacity) as u8),
                );
            }
        }
    }

    fn paint_carousel_hud(&self, ui: &mut egui::Ui, viewport: Rect, num_pages: usize, th: &Theme) -> Option<usize> {
        let mut jump_to: Option<usize> = None;
        let active = self.carousel_page.min(num_pages.saturating_sub(1));
        let show_dots = num_pages > 1 && num_pages <= 12;
        let label_txt = if num_pages <= 1 {
            "Page 1 of 1 · Add pages to browse carousel".to_string()
        } else {
            format!("Page {} of {}", active + 1, num_pages)
        };

        let label_font = egui::FontId::proportional(12.0);
        let label_galley = ui.fonts_mut(|f| f.layout_no_wrap(label_txt.clone(), label_font, th.text));
        let label_w = label_galley.rect.width();

        let dot_gap = 4.0_f32;
        let dots_w = if show_dots {
            (num_pages.saturating_sub(1) as f32) * (7.0 + dot_gap) + 16.0
        } else {
            0.0
        };
        let content_w = if show_dots { label_w + 10.0 + dots_w } else { label_w };
        let arrow_slot_w = if num_pages > 1 { 24.0 } else { 0.0 };
        let side_pad = if num_pages > 1 { 10.0 } else { 14.0 };
        let pill_w = (content_w + arrow_slot_w * 2.0 + side_pad * 2.0 + if num_pages > 1 { 8.0 } else { 0.0 })
            .min((viewport.width() - 24.0).max(150.0));
        let pill_h = 30.0;
        let pill_r = Rect::from_center_size(
            pos2(viewport.center().x, viewport.max.y - 21.0),
            vec2(pill_w, pill_h),
        );

        let painter = ui.painter();
        painter.rect_filled(pill_r.translate(vec2(0.0, 2.0)), 15.0, Color32::from_black_alpha(34));
        painter.rect_filled(pill_r, 15.0, th.surface_elevated);
        painter.rect_stroke(pill_r, 15.0, Stroke::new(1.0, th.border), StrokeKind::Inside);

        let cy = pill_r.center().y;
        let paint_chevron_btn = |ui: &mut egui::Ui, center: Pos2, is_left: bool, enabled: bool, tip: &str, id_key: &str| -> bool {
            let btn_r = Rect::from_center_size(center, vec2(22.0, 22.0));
            let sense = if enabled { Sense::click() } else { Sense::hover() };
            let mut resp = ui.interact(btn_r, ui.make_persistent_id(("carousel_hud", self.id, id_key)), sense);
            if enabled {
                resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            }
            let hovered = enabled && resp.hovered();
            let pressed = enabled && resp.is_pointer_button_down_on();
            if pressed {
                ui.painter().circle_filled(center, 10.5, th.accent.gamma_multiply(0.24));
            } else if hovered {
                ui.painter().circle_filled(center, 10.5, th.hover);
            }
            let stroke_col = if !enabled {
                th.subtle.gamma_multiply(0.35)
            } else if hovered {
                th.accent
            } else {
                th.text.gamma_multiply(0.88)
            };
            let dx = if is_left { -2.2 } else { 2.2 };
            let pts = vec![
                pos2(center.x - dx, center.y - 4.4),
                pos2(center.x + dx, center.y),
                pos2(center.x - dx, center.y + 4.4),
            ];
            ui.painter().add(egui::Shape::line(pts, Stroke::new(1.75, stroke_col)));
            resp.on_hover_text(tip).clicked() && enabled
        };

        if num_pages > 1 {
            let left_c = pos2(pill_r.min.x + 16.0, cy);
            if paint_chevron_btn(ui, left_c, true, active > 0, "Previous page (Scroll up)", "prev") {
                jump_to = Some(active.saturating_sub(1));
            }
            let right_c = pos2(pill_r.max.x - 16.0, cy);
            if paint_chevron_btn(ui, right_c, false, active + 1 < num_pages, "Next page (Scroll down)", "next") {
                jump_to = Some((active + 1).min(num_pages - 1));
            }
        }

        // Center the label (and optional page dots) symmetrically inside the pill
        let start_x = pill_r.center().x - content_w * 0.5;
        let text_pos = pos2(start_x, cy - label_galley.rect.height() * 0.5);
        ui.painter().galley(snap_pos(text_pos, ui.ctx().pixels_per_point()), label_galley, th.text);

        if show_dots {
            let mut dx = start_x + label_w + 10.0;
            for k in 0..num_pages {
                let is_act = k == active;
                let dot_w = if is_act { 16.0 } else { 7.0 };
                let dr = Rect::from_min_size(pos2(dx, cy - 8.0), vec2(dot_w, 16.0));
                let dresp = ui
                    .interact(dr, ui.make_persistent_id(("carousel_dot", self.id, k)), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                let col = if is_act {
                    th.accent
                } else if dresp.hovered() {
                    th.accent.gamma_multiply(0.65)
                } else {
                    th.subtle.gamma_multiply(0.42)
                };
                let dot_pill = Rect::from_center_size(dr.center(), vec2(dot_w, 6.0));
                ui.painter().rect_filled(dot_pill, 3.0, col);
                if dresp.on_hover_text(format!("Go to Page {}", k + 1)).clicked() {
                    jump_to = Some(k);
                }
                dx += dot_w + dot_gap;
            }
        }
        jump_to
    }

    /// Renders a real reflowable page at arbitrary uniform `scale` via `TSTransform`
    /// (zero font-atlas thrashing, crisp scaled text, tables, highlights, images, headers & footers).
    #[expect(clippy::too_many_arguments, reason = "Internal scaled page renderer needs layout, geometry, and theme state")]
    fn paint_scaled_page_preview(
        &mut self,
        ui: &mut egui::Ui,
        painter: &egui::Painter,
        lay: &PageLayout,
        page_k: usize,
        page_rect: Rect,
        scale: f32,
        opacity: f32,
        opts: &ViewOpts,
    ) {
        let th = opts.theme;
        let page_bg_raw = layout::color(self.doc.page.background);
        let page_bg_raw = if th.dark && self.doc.page.background == [255, 255, 255] {
            Color32::from_rgb(250, 250, 248)
        } else {
            page_bg_raw
        };
        let page_bg = page_bg_raw.gamma_multiply(opacity);

        // Soft layered card shadow
        for (spread, alpha) in [(7.0, 9u8), (3.5, 16), (1.5, 24)] {
            let s_sp = spread * scale.max(0.45);
            painter.rect_filled(
                page_rect.translate(vec2(0.0, s_sp * 0.65)).expand(s_sp * 0.45),
                3.0,
                Color32::from_black_alpha((alpha as f32 * opacity) as u8),
            );
        }
        painter.rect_filled(page_rect, 2.0, page_bg);

        let xform = egui::emath::TSTransform::new(page_rect.min.to_vec2(), scale);
        let page_clip = page_rect.intersect(painter.clip_rect());
        if !page_clip.is_positive() {
            return;
        }
        let pp = painter.with_clip_rect(page_clip);
        let content_min = lay.content_offset.to_pos2();
        let pt = lay.ppi / 72.0;

        // Headers & Footers
        if opts.header_footer && !lay.draft {
            if let Some(hdr_txt) = self.doc.resolved_header_text(page_k, lay.pages) {
                let gal = ui.ctx().fonts_mut(|f| layout::hf_galley(f, opts.book, &self.doc, false, &hdr_txt, lay.ppi));
                let gw = gal.rect.width();
                let gh = gal.rect.height();
                let hx = match self.doc.header_align {
                    Align::Left | Align::Justify => content_min.x,
                    Align::Center => content_min.x + (lay.content_size.x - gw) * 0.5,
                    Align::Right => (content_min.x + lay.content_size.x - gw).max(content_min.x),
                };
                let hy = layout::hf_y(&self.doc, lay, false, gh);
                let mut ts = egui::epaint::TextShape::new(pos2(hx, hy), gal, Color32::BLACK).with_opacity_factor(opacity);
                ts.transform(xform);
                pp.add(egui::Shape::Text(ts));
            }
            if let Some(foot) = self.doc.resolved_footer_text(page_k, lay.pages) {
                let gal = ui.ctx().fonts_mut(|f| layout::hf_galley(f, opts.book, &self.doc, true, &foot, lay.ppi));
                let gw = gal.rect.width();
                let gh = gal.rect.height();
                let fx = match self.doc.footer_align {
                    Align::Left | Align::Justify => content_min.x,
                    Align::Center => content_min.x + (lay.content_size.x - gw) * 0.5,
                    Align::Right => (content_min.x + lay.content_size.x - gw).max(content_min.x),
                };
                let fy = layout::hf_y(&self.doc, lay, true, gh);
                let mut ts = egui::epaint::TextShape::new(pos2(fx, fy), gal, Color32::BLACK).with_opacity_factor(opacity);
                ts.transform(xform);
                pp.add(egui::Shape::Text(ts));
            }
        }

        // Table cells
        for cell in lay.cells.iter().filter(|c| c.page == page_k) {
            let local_cr = cell.rect.translate(lay.content_offset);
            let cr = Rect::from_min_max(xform * local_cr.min, xform * local_cr.max);
            if let Some(rgb) = cell.shading {
                pp.rect_filled(cr, 0.0, layout::color(rgb).gamma_multiply(opacity));
            }
        }
        for cell in lay.cells.iter().filter(|c| c.page == page_k) {
            let local_cr = cell.rect.translate(lay.content_offset);
            let cr = Rect::from_min_max(xform * local_cr.min, xform * local_cr.max);
            if let Some(b) = cell.borders.top {
                if b.width_pt > 0.0 {
                    pp.line_segment(
                        [cr.left_top(), cr.right_top()],
                        Stroke::new((b.width_pt * pt * scale).max(0.5), layout::color(b.color).gamma_multiply(opacity)),
                    );
                }
            }
            if let Some(b) = cell.borders.bottom {
                if b.width_pt > 0.0 {
                    pp.line_segment(
                        [cr.left_bottom(), cr.right_bottom()],
                        Stroke::new((b.width_pt * pt * scale).max(0.5), layout::color(b.color).gamma_multiply(opacity)),
                    );
                }
            }
            if let Some(b) = cell.borders.left {
                if b.width_pt > 0.0 {
                    pp.line_segment(
                        [cr.left_top(), cr.left_bottom()],
                        Stroke::new((b.width_pt * pt * scale).max(0.5), layout::color(b.color).gamma_multiply(opacity)),
                    );
                }
            }
            if let Some(b) = cell.borders.right {
                if b.width_pt > 0.0 {
                    pp.line_segment(
                        [cr.right_top(), cr.right_bottom()],
                        Stroke::new((b.width_pt * pt * scale).max(0.5), layout::color(b.color).gamma_multiply(opacity)),
                    );
                }
            }
        }

        // Lines on this page
        for l in lay.lines.iter().filter(|l| l.page == page_k) {
            let local_o = pos2(lay.content_offset.x + l.x, lay.content_offset.y + l.y);
            let gh = l.galley.rect.height();
            let pfmt = self.doc.paras[l.para].fmt;

            if let Some(sh) = pfmt.shading {
                let (bx0, bx1) = if pfmt.table_id > 0 {
                    (0.0, lay.content_size.x)
                } else {
                    layout::para_block_x(&self.doc, lay, l.para)
                };
                let lr = Rect::from_min_size(
                    pos2(lay.content_offset.x + bx0 - 6.0, local_o.y - 1.0),
                    vec2(bx1 - bx0 + 12.0, l.height + 2.0),
                );
                let sr = Rect::from_min_max(xform * lr.min, xform * lr.max);
                pp.rect_filled(sr, 4.0 * scale, layout::color(sh).gamma_multiply(opacity));
            }
            for (r, c) in layout::para_border_rects(&self.doc, lay, l) {
                let lr = r.translate(vec2(lay.content_offset.x, local_o.y - l.y));
                let sr = Rect::from_min_max(xform * lr.min, xform * lr.max);
                pp.rect_filled(sr, 0.0, layout::color(c).gamma_multiply(opacity));
            }
            if pfmt.style == 7 {
                let qr = Rect::from_min_size(pos2(local_o.x - 12.0, local_o.y), vec2(3.5, l.height));
                pp.rect_filled(
                    Rect::from_min_max(xform * qr.min, xform * qr.max),
                    1.5 * scale,
                    th.accent.gamma_multiply(opacity),
                );
            }
            if matches!(pfmt.block_kind(), crate::doc::BlockKind::HorizontalRule) && l.first_in_para {
                let y_mid = local_o.y + l.height * 0.5;
                let hr_col = pfmt.hr_color.map_or(Color32::from_gray(185), layout::color).gamma_multiply(opacity);
                let hr_w = if pfmt.hr_width_pt > 0.0 { (pfmt.hr_width_pt * pt).max(0.8) } else { 1.5 };
                pp.line_segment(
                    [
                        xform * pos2(lay.content_offset.x, y_mid),
                        xform * pos2(lay.content_offset.x + lay.content_size.x, y_mid),
                    ],
                    Stroke::new((hr_w * scale).max(0.5), hr_col),
                );
            }
            if pfmt.image_id > 0
                && self
                    .doc
                    .image(pfmt.image_id)
                    .is_none_or(|im| im.anchor == crate::doc::ImageAnchor::Block)
            {
                continue;
            }

            // Highlight pills
            {
                let para = &self.doc.paras[l.para];
                let mut k = l.start;
                while k < l.end && k < para.styles.len() {
                    let st = para.styles[k];
                    if let Some(c1) = st.highlight {
                        let c2 = st.highlight_to.unwrap_or(c1);
                        let seg_start = k;
                        k += 1;
                        while k < l.end
                            && k < para.styles.len()
                            && para.styles[k].highlight == Some(c1)
                            && para.styles[k].highlight_to.unwrap_or(c1) == c2
                        {
                            k += 1;
                        }
                        let seg_end = k;
                        let rel_s = (seg_start - l.start).min(l.xs.len() - 1);
                        let rel_e = (seg_end - l.start).min(l.xs.len() - 1);
                        let x0 = local_o.x + l.xs[rel_s];
                        let x1 = local_o.x + l.xs[rel_e];
                        if x1 > x0 {
                            let (y0, y1) = layout::highlight_pill_y(&l.galley, rel_s, rel_e, gh);
                            let pad_x = (gh * 0.12).clamp(2.0, 5.0);
                            let radius = ((y1 - y0) * 0.22).clamp(3.5, 7.0) * scale;
                            let lr = Rect::from_min_max(pos2(x0 - pad_x, local_o.y + y0), pos2(x1 + pad_x, local_o.y + y1));
                            let sr = Rect::from_min_max(xform * lr.min, xform * lr.max);
                            layout::paint_gradient_pill(&pp, sr, c1, c2, radius);
                        }
                        continue;
                    }
                    k += 1;
                }
            }

            // Scaled text galley
            let mut ts = egui::epaint::TextShape::new(local_o, l.galley.clone(), Color32::BLACK).with_opacity_factor(opacity);
            ts.transform(xform);
            pp.add(egui::Shape::Text(ts));

            for (r, rad, c) in layout::leader_marks(l) {
                let lr = r.translate(local_o.to_vec2());
                pp.rect_filled(
                    Rect::from_min_max(xform * lr.min, xform * lr.max),
                    rad * scale,
                    layout::color(c).gamma_multiply(opacity),
                );
            }
            if pfmt.list == ListKind::Checklist && l.first_in_para {
                let box_s = (13.0 * opts.zoom).clamp(10.0, 22.0);
                let bx = lay.content_offset.x + l.marker_x;
                let by = local_o.y + (gh - box_s) * 0.5;
                let lr = Rect::from_min_size(pos2(bx, by), vec2(box_s, box_s));
                let br = Rect::from_min_max(xform * lr.min, xform * lr.max);
                if pfmt.checked {
                    pp.rect_filled(br, 3.0 * scale, th.accent.gamma_multiply(opacity));
                } else {
                    pp.rect_stroke(br, 3.0 * scale, Stroke::new((1.5 * scale).max(0.6), Color32::from_gray(115).gamma_multiply(opacity)), StrokeKind::Inside);
                }
            } else if let Some(m) = &l.marker {
                let mut ms = egui::epaint::TextShape::new(
                    pos2(lay.content_offset.x + l.marker_x, local_o.y),
                    m.clone(),
                    Color32::BLACK,
                )
                .with_opacity_factor(opacity);
                ms.transform(xform);
                pp.add(egui::Shape::Text(ms));
            }
        }

        // Embedded images on this page
        for li_img in lay.images.iter().filter(|im| im.page == page_k) {
            let local_r = li_img.img_rect.translate(lay.content_offset);
            let img_r = Rect::from_min_max(xform * local_r.min, xform * local_r.max);
            let Some(doc_img) = self.doc.image(li_img.image_id) else { continue };
            let b64_len = doc_img.png_b64.len();
            let needs_load = self.image_textures.get(&li_img.image_id).is_none_or(|(len, _)| *len != b64_len);
            if needs_load {
                if let Some((w, h, rgba)) = doc_img.decode_rgba() {
                    let cimg = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                    let handle = ui.ctx().load_texture(
                        format!("doc-img-{}-{b64_len}", li_img.image_id),
                        cimg,
                        crisp_image_texture_options(),
                    );
                    self.image_textures.insert(li_img.image_id, (b64_len, handle));
                }
            }
            if let Some((_, h)) = self.image_textures.get(&li_img.image_id) {
                pp.image(
                    h.id(),
                    img_r,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::from_white_alpha((255.0 * opacity) as u8),
                );
            }
            if !doc_img.caption.is_empty() && scale > 0.45 {
                let cap_font = egui::FontId::new((10.0 * pt * scale).max(6.0), egui::FontFamily::Proportional);
                pp.text(
                    pos2(img_r.center().x, img_r.max.y + 4.0 * pt * scale),
                    egui::Align2::CENTER_TOP,
                    &doc_img.caption,
                    cap_font,
                    Color32::from_rgb(78, 86, 102).gamma_multiply(opacity),
                );
            }
        }
    }

    /// Apple Time Machine / Cover Flow carousel for Exact PDF documents.
    #[expect(clippy::too_many_arguments, reason = "PDF carousel shares prepared rasterization parameters from show_pdf_exact")]
    fn show_pdf_carousel(
        &mut self,
        ui: &mut egui::Ui,
        opts: &ViewOpts,
        _is_edit: bool,
        adding_box: bool,
        annot_tool: crate::pdf_annot::PdfAnnotTool,
        px_per_pt: f32,
        raster_scale: f32,
        scale_key: u32,
    ) -> (egui::Response, Option<Rect>) {
        let th = opts.theme;
        let vp = ui.available_rect_before_wrap();
        let (canvas, resp) = ui.allocate_exact_size(vp.size().max(vec2(200.0, 200.0)), Sense::click_and_drag());
        self.canvas_x0 = canvas.min.x;
        self.canvas_w = canvas.width();

        let n_pages = self.pdf_view.as_ref().map_or(0, |pv| pv.page_dims_pt.len());
        if n_pages == 0 {
            return (resp, None);
        }
        if let Some(pg) = self.scroll_to_page.take() {
            self.carousel_page = pg.min(n_pages - 1);
            self.carousel_vscroll = 0.0;
        }
        self.advance_carousel_anim(ui, n_pages);
        let active_page = self.carousel_page.min(n_pages - 1);
        self.current_page = active_page;

        let base_sz = self
            .pdf_view
            .as_ref()
            .and_then(|pv| pv.page_dims_pt.get(active_page))
            .map_or(vec2(612.0 * px_per_pt, 792.0 * px_per_pt), |&(w, h)| {
                vec2(w * px_per_pt, h * px_per_pt)
            });

        let (slots, _max_side, max_vscroll) =
            layout::compute_carousel_slots(canvas, base_sz, n_pages, self.carousel_anim, self.carousel_vscroll);
        let center_rect = slots.iter().find(|s| s.page == active_page).map(|s| s.rect);

        if let Some(next_pg) = self.handle_carousel_wheel(ui, canvas, center_rect, max_vscroll, n_pages) {
            self.carousel_page = next_pg;
            self.current_page = next_pg;
            self.carousel_vscroll = 0.0;
            ui.ctx().request_repaint();
        }

        let hover_pos = ui.input(|i| i.pointer.hover_pos());
        let over_center = center_rect.is_some_and(|r| hover_pos.is_some_and(|hp| r.contains(hp)));
        let hovered_side = if over_center {
            None
        } else {
            hover_pos.and_then(|hp| {
                slots
                    .iter()
                    .rev()
                    .find(|s| s.page != active_page && s.rect.contains(hp))
                    .map(|s| s.page)
            })
        };

        if let Some(clicked_pg) = hovered_side {
            if resp.clicked() || ui.input(|i| i.pointer.primary_pressed()) {
                self.carousel_page = clicked_pg;
                self.current_page = clicked_pg;
                self.carousel_vscroll = 0.0;
                ui.ctx().request_repaint();
            }
        }

        let resp = if hovered_side.is_some() {
            resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else if adding_box || annot_tool != crate::pdf_annot::PdfAnnotTool::None {
            resp.on_hover_cursor(egui::CursorIcon::Crosshair)
        } else {
            resp
        };

        let painter = ui.painter_at(canvas);
        let pdf_filter = opts.pdf_filter;
        let paper_bg = match pdf_filter {
            crate::pdf::PdfReadFilter::Original => Color32::WHITE,
            crate::pdf::PdfReadFilter::WarmSepia => Color32::from_rgb(245, 236, 215),
            crate::pdf::PdfReadFilter::NightPaper => Color32::from_rgb(22, 26, 33),
        };

        if let Some(pv) = self.pdf_view.as_mut() {
            pv.textures.retain(|&(_, _, _, sk, flt), _| sk == scale_key && flt == pdf_filter);
            for slot in &slots {
                let is_hov = hovered_side == Some(slot.page);
                let draw_rect = if is_hov {
                    slot.rect.expand2(vec2(slot.rect.width() * 0.015, slot.rect.height() * 0.015))
                } else {
                    slot.rect
                };
                for (spread, alpha) in [(7.0, 10u8), (3.5, 18), (1.5, 28)] {
                    let s_sp = spread * slot.scale.max(0.45);
                    painter.rect_filled(
                        draw_rect.translate(vec2(0.0, s_sp * 0.65)).expand(s_sp * 0.45),
                        3.0,
                        Color32::from_black_alpha((alpha as f32 * slot.opacity) as u8),
                    );
                }
                painter.rect_filled(draw_rect, 2.0, paper_bg.gamma_multiply(slot.opacity));

                let pref = pv.page_order.get(slot.page).cloned().unwrap_or(crate::pdf::PdfPageRef {
                    source_idx: 0,
                    page_idx: slot.page,
                    rotation_deg: 0,
                    width_pt: base_sz.x / px_per_pt,
                    height_pt: base_sz.y / px_per_pt,
                });
                let tex_key = (pref.source_idx, pref.page_idx, pref.rotation_deg, scale_key, pdf_filter);
                if !pv.textures.contains_key(&tex_key) {
                    let (rw, rh, rgba) = pv
                        .render_source_page(pref.source_idx, pref.page_idx, raster_scale)
                        .unwrap_or((1, 1, vec![255, 255, 255, 255]));
                    let turns = ((pref.rotation_deg / 90) % 4) as u8;
                    let (fw, fh, mut frgba) = crate::pdf::rotate_rgba_90_cw(rw, rh, rgba, turns);
                    crate::pdf::apply_pdf_read_filter(&mut frgba, pdf_filter);
                    let img = egui::ColorImage::from_rgba_unmultiplied([fw as usize, fh as usize], &frgba);
                    let tex = ui.ctx().load_texture(
                        format!(
                            "pdf_exact_{}_{}_{}_{}_{}_{}",
                            self.id,
                            pref.source_idx,
                            pref.page_idx,
                            pref.rotation_deg,
                            scale_key,
                            pdf_filter.id()
                        ),
                        img,
                        crisp_image_texture_options(),
                    );
                    pv.textures.insert(tex_key, tex);
                }
                let tex = &pv.textures[&tex_key];
                painter.image(
                    tex.id(),
                    draw_rect,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::from_white_alpha((255.0 * slot.opacity) as u8),
                );
                if slot.page == active_page && slot.dist.abs() <= 0.04 {
                    painter.rect_stroke(draw_rect, 2.0, Stroke::new(1.5, th.accent.gamma_multiply(0.45)), StrokeKind::Outside);
                } else {
                    Self::paint_carousel_depth_effects(&painter, draw_rect, slot.dist, slot.opacity, is_hov, slot.page + 1, th);
                }
            }
        }

        if let Some(jump) = self.paint_carousel_hud(ui, canvas, n_pages, th) {
            self.carousel_page = jump;
            self.current_page = jump;
            self.carousel_vscroll = 0.0;
            ui.ctx().request_repaint();
        }
        (resp, None)
    }

    /// Interactive Apple Time Machine / Cover Flow carousel view for reflowable documents:
    /// active center page is fully editable while 2–4 receding pages fan out to the right
    /// (and scroll smoothly to the left as you advance via mouse wheel or click).
    fn show_carousel(
        &mut self,
        ui: &mut egui::Ui,
        lay: &Rc<PageLayout>,
        opts: &ViewOpts,
        focus_id: egui::Id,
        cmds: &mut Vec<Cmd>,
    ) -> (egui::Response, Option<Rect>) {
        let th = opts.theme;
        let now = ui.input(|i| i.time);
        let vp = ui.available_rect_before_wrap();
        let (canvas, resp) = ui.allocate_exact_size(vp.size().max(vec2(240.0, 220.0)), Sense::click_and_drag());
        self.canvas_x0 = canvas.min.x;
        self.canvas_w = canvas.width();

        let num_pages = lay.pages.max(1);
        if let Some(pg) = self.scroll_to_page.take() {
            self.carousel_page = pg.min(num_pages - 1);
            self.carousel_vscroll = 0.0;
        }
        let caret = self.doc.clamp(self.caret);
        let caret_line = lay.line_of(caret.p, caret.c);
        if self.scroll_to_caret {
            if let Some(l) = lay.lines.get(caret_line) {
                if l.page != self.carousel_page {
                    self.carousel_page = l.page;
                    self.carousel_vscroll = 0.0;
                }
            }
        }
        self.advance_carousel_anim(ui, num_pages);
        let active_page = self.carousel_page.min(num_pages - 1);
        self.current_page = active_page;

        let (slots, _max_side, max_vscroll) =
            layout::compute_carousel_slots(canvas, lay.page_size, num_pages, self.carousel_anim, self.carousel_vscroll);
        self.carousel_vscroll = self.carousel_vscroll.clamp(0.0, max_vscroll);

        let center_slot = slots.iter().find(|s| s.page == active_page).copied();
        let center_rect = center_slot.map_or_else(
            || Rect::from_center_size(canvas.center(), lay.page_size),
            |s| s.rect,
        );
        let is_settled = center_slot.is_none_or(|s| s.dist.abs() <= 0.015);

        // Keep vertical scroll following the caret when zoomed taller than the viewport
        if self.scroll_to_caret {
            if max_vscroll > 0.0 {
                if let Some(l) = lay.lines.get(caret_line).filter(|l| l.page == active_page) {
                    let stage_top = canvas.min.y + 14.0;
                    let stage_h = (canvas.height() - 68.0).max(120.0);
                    let caret_y_in_page = lay.content_offset.y + l.y;
                    if caret_y_in_page < self.carousel_vscroll + 28.0 {
                        self.carousel_vscroll = (caret_y_in_page - 28.0).clamp(0.0, max_vscroll);
                    } else if caret_y_in_page + l.height > self.carousel_vscroll + stage_h - 28.0 {
                        self.carousel_vscroll = (caret_y_in_page + l.height - stage_h + 28.0).clamp(0.0, max_vscroll);
                    }
                    let _ = stage_top;
                }
            }
            self.scroll_to_caret = false;
        }

        // Scroll wheel switches pages smoothly
        if let Some(next_pg) = self.handle_carousel_wheel(ui, canvas, Some(center_rect), max_vscroll, num_pages) {
            self.select_carousel_page(next_pg, lay, ui, focus_id);
        }

        let hover_pos = ui.input(|i| i.pointer.hover_pos());
        let over_center = hover_pos.is_some_and(|hp| center_rect.contains(hp));
        let hovered_side = if over_center {
            None
        } else {
            hover_pos.and_then(|hp| {
                slots
                    .iter()
                    .rev()
                    .find(|s| s.page != active_page && s.rect.contains(hp))
                    .map(|s| s.page)
            })
        };

        // Pre-compute interactive elements on the active center page
        let mut checkbox_rects: Vec<(usize, Rect)> = Vec::new();
        let mut image_rects: Vec<(usize, u64, Rect, Rect)> = Vec::new();
        let mut cell_screen_rects: Vec<(u32, u16, u16, Rect)> = Vec::new();
        if is_settled {
            let content_origin = center_rect.min + lay.content_offset;
            for l in lay.lines.iter().filter(|l| l.page == active_page) {
                if l.first_in_para && self.doc.paras[l.para].fmt.list == ListKind::Checklist {
                    let gh = l.galley.rect.height();
                    let box_s = (13.0 * opts.zoom).clamp(10.0, 22.0);
                    let bx = content_origin.x + l.marker_x;
                    let by = content_origin.y + l.y + (gh - box_s) * 0.5;
                    checkbox_rects.push((l.para, Rect::from_min_size(pos2(bx, by), vec2(box_s, box_s)).expand(3.0)));
                }
            }
            for li_img in lay.images.iter().filter(|im| im.page == active_page) {
                let img_r = li_img.img_rect.translate(content_origin.to_vec2());
                let full_r = li_img.full_rect.translate(content_origin.to_vec2());
                image_rects.push((li_img.para, li_img.image_id, img_r, full_r));
            }
            for c in lay.cells.iter().filter(|c| c.page == active_page) {
                cell_screen_rects.push((c.table_id, c.row, c.col, c.rect.translate(content_origin.to_vec2())));
            }
        }
        self.selected_image_rect = self.selected_image.and_then(|sel_id| {
            image_rects
                .iter()
                .find(|(_, id, _, _)| *id == sel_id)
                .map(|&(pi, id, _, full_r)| (id, pi, full_r))
        });

        let caret_fmt = self.doc.paras[caret.p].fmt;
        self.active_table_cell_rect = if caret_fmt.table_id > 0 && is_settled {
            let tid = caret_fmt.table_id;
            let crow = caret_fmt.table_row;
            let ccol = caret_fmt.table_col;
            cell_screen_rects
                .iter()
                .find(|&&(t, r, c, _)| t == tid && r == crow && c == ccol)
                .map(|&(_, _, _, cell_r)| {
                    let mut tbl_r = cell_r;
                    for &(t, _, _, cr) in &cell_screen_rects {
                        if t == tid {
                            tbl_r = tbl_r.union(cr);
                        }
                    }
                    (tid, crow, ccol, cell_r, tbl_r)
                })
        } else {
            None
        };

        let mut hover_handle: Option<(u64, u8, Pos2)> = None;
        if is_settled && opts.mode != DocMode::Viewing {
            if let Some(hp) = hover_pos {
                for &(_, img_id, img_r, _) in &image_rects {
                    if self.selected_image == Some(img_id) || img_r.expand(10.0).contains(hp) {
                        for (hi, hpt) in image_handle_points(img_r).into_iter().enumerate() {
                            if Rect::from_center_size(hpt, vec2(12.0, 12.0)).contains(hp) {
                                hover_handle = Some((img_id, hi as u8, hp));
                                break;
                            }
                        }
                    }
                    if hover_handle.is_some() {
                        break;
                    }
                }
            }
        }

        // Image resize dragging on center page
        if self.drag.is_idle()
            && is_settled
            && opts.mode != DocMode::Viewing
            && (ui.input(|i| i.pointer.primary_pressed()) || resp.drag_started())
        {
            if let Some((img_id, hi, start_pt)) = hover_handle {
                if let Some(img) = self.doc.image(img_id) {
                    let (w0, h0) = (img.width_in, img.height_in);
                    self.checkpoint(EditKind::Other, now);
                    self.selected_image = Some(img_id);
                    self.drag = CanvasDrag::ResizingImage {
                        id: img_id,
                        handle: hi,
                        start_pos: start_pt,
                        w0_in: w0,
                        h0_in: h0,
                    };
                }
            }
        }
        if let CanvasDrag::ResizingImage {
            id: img_id,
            handle: hi,
            start_pos: start_pt,
            w0_in: w0,
            h0_in: h0,
        } = self.drag
        {
            if ui.input(|i| i.pointer.primary_down()) {
                if let Some(cur_pt) = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos())) {
                    let dx_in = (cur_pt.x - start_pt.x) / lay.ppi.max(1.0);
                    let dy_in = (cur_pt.y - start_pt.y) / lay.ppi.max(1.0);
                    let max_w_in = (self.doc.page.width - self.doc.page.margin_left - self.doc.page.margin_right).max(1.0);
                    let aspect = (w0 / h0.max(0.05)).max(0.05);
                    let (new_w, new_h) = match hi {
                        0 | 3 => {
                            let nw = (w0 - dx_in).clamp(0.5, max_w_in);
                            (nw, (nw / aspect).clamp(0.4, 20.0))
                        }
                        1 | 2 => {
                            let nw = (w0 + dx_in).clamp(0.5, max_w_in);
                            (nw, (nw / aspect).clamp(0.4, 20.0))
                        }
                        4 => (w0, (h0 - dy_in).clamp(0.4, 20.0)),
                        5 => (w0, (h0 + dy_in).clamp(0.4, 20.0)),
                        6 => ((w0 - dx_in).clamp(0.5, max_w_in), h0),
                        _ => ((w0 + dx_in).clamp(0.5, max_w_in), h0),
                    };
                    if let Some(img) = self.doc.image_mut(img_id) {
                        if (img.width_in - new_w).abs() > 0.005 || (img.height_in - new_h).abs() > 0.005 {
                            img.width_in = new_w;
                            img.height_in = new_h;
                            self.rev += 1;
                            self.dirty = true;
                        }
                    }
                }
            } else {
                self.drag = CanvasDrag::Idle;
            }
        }

        // Click on a receding side page brings it smoothly to the center for editing!
        let mut switched_side_page = false;
        if let Some(clicked_pg) = hovered_side {
            if self.drag.is_idle() && (resp.clicked() || ui.input(|i| i.pointer.primary_pressed())) {
                self.select_carousel_page(clicked_pg, lay, ui, focus_id);
                switched_side_page = true;
            }
        }

        let over_checkbox = hover_pos.is_some_and(|hp| checkbox_rects.iter().any(|(_, r)| r.contains(hp)));
        let cursor_icon = if hovered_side.is_some() {
            egui::CursorIcon::PointingHand
        } else if let CanvasDrag::ResizingImage { handle, .. } = self.drag {
            handle_cursor(handle)
        } else if let Some((_, hi, _)) = hover_handle {
            handle_cursor(hi)
        } else if over_checkbox {
            egui::CursorIcon::PointingHand
        } else if over_center {
            egui::CursorIcon::Text
        } else {
            egui::CursorIcon::Default
        };
        let resp = resp.on_hover_cursor(cursor_icon);
        self.is_dragging_selection =
            resp.dragged() && over_center && matches!(self.drag, CanvasDrag::Idle | CanvasDrag::SelectingCells { .. });

        // Interactive clicks / selection / editing on the active center page
        if !switched_side_page && is_settled {
            if resp.clicked() || resp.drag_started() || resp.double_clicked() || resp.triple_clicked() {
                ui.memory_mut(|m| m.request_focus(focus_id));
            }
            let mut handled = false;
            if resp.clicked() && opts.mode != DocMode::Viewing && !self.drag.is_resizing_image() {
                if let Some(pp) = resp.interact_pointer_pos() {
                    if let Some((pi, _)) = checkbox_rects.iter().find(|(_, r)| r.contains(pp)) {
                        self.checkpoint(EditKind::Other, now);
                        self.doc.paras[*pi].fmt.checked = !self.doc.paras[*pi].fmt.checked;
                        self.changed();
                        self.scroll_to_caret = false;
                        handled = true;
                    }
                }
            }
            if !handled && !self.drag.is_resizing_image() && hover_handle.is_none() {
                if let Some(pp) = resp.interact_pointer_pos() {
                    if let Some(&(pi, img_id, _, _)) = image_rects.iter().find(|(_, _, _, fr)| fr.expand(4.0).contains(pp)) {
                        if resp.clicked() || resp.double_clicked() || ui.input(|i| i.pointer.primary_pressed()) {
                            self.selected_image = Some(img_id);
                            self.caret = Pos::new(pi, 0);
                            self.anchor = self.caret;
                            self.scroll_to_caret = false;
                            if resp.double_clicked() {
                                cmds.push(Cmd::ImageProps(img_id));
                            }
                            handled = true;
                        }
                    } else if ui.input(|i| i.pointer.primary_pressed()) || resp.clicked() {
                        self.selected_image = None;
                    }
                }
            }
            if !handled && opts.mode != DocMode::Viewing && resp.double_clicked() {
                if let Some(pp) = resp.interact_pointer_pos() {
                    if center_rect.contains(pp) {
                        let content_top = center_rect.min.y + lay.content_offset.y;
                        let content_bot = content_top + lay.content_size.y;
                        if pp.y < content_top - 4.0 || pp.y > content_bot + 4.0 {
                            cmds.push(Cmd::PageSetup);
                            handled = true;
                        }
                    }
                }
            }
            if !handled && matches!(self.drag, CanvasDrag::Idle | CanvasDrag::SelectingCells { .. }) {
                if let Some(pp) = resp.interact_pointer_pos() {
                    if center_rect.contains(pp) || resp.dragged() {
                        ui.memory_mut(|m| m.request_focus(focus_id));
                        self.last_edit_time = now;
                        let pos = self.hit_on_page(lay, active_page, center_rect, pp);
                        let shift = ui.input(|i| i.modifiers.shift);
                        if resp.triple_clicked() {
                            self.anchor = Pos::new(pos.p, 0);
                            self.caret = Pos::new(pos.p, self.doc.paras[pos.p].len());
                            self.selected_cells.clear();
                        } else if resp.double_clicked() {
                            let (a, b) = self.doc.word_at(pos);
                            self.anchor = a;
                            self.caret = b;
                            self.selected_cells.clear();
                        } else if ui.input(|i| i.pointer.primary_pressed()) {
                            self.set_caret(pos, shift);
                        } else if resp.dragged() {
                            self.selected_cells.clear();
                            self.caret = pos;
                            self.pending = None;
                        }
                        self.desired_x = None;
                        self.scroll_to_caret = false;
                    }
                }
            }
            if resp.secondary_clicked() {
                if let Some(pp) = ui.input(|i| i.pointer.interact_pos()) {
                    if center_rect.contains(pp) {
                        let pos = self.hit_on_page(lay, active_page, center_rect, pp);
                        let (a, b) = self.selection();
                        if !(self.has_selection() && a <= pos && pos <= b) {
                            self.set_caret(pos, false);
                            self.scroll_to_caret = false;
                        }
                        self.ctx_pos = Some(pos);
                        ui.memory_mut(|m| m.request_focus(focus_id));
                    }
                }
            }
            self.context_menu(&resp, opts, cmds, now);
        }

        // Paint all visible carousel pages back-to-front (Painter's Algorithm!)
        let stage_clip = Rect::from_min_max(canvas.min, pos2(canvas.max.x, (canvas.max.y - 38.0).max(canvas.min.y + 80.0)));
        let painter = ui.painter_at(stage_clip);
        let mut caret_rect: Option<Rect> = None;

        for slot in &slots {
            if slot.page == active_page && is_settled {
                // Render the settled center page with full 1:1 editing fidelity!
                let r = center_rect;
                let page_bg = layout::color(self.doc.page.background);
                let page_bg = if th.dark && self.doc.page.background == [255, 255, 255] {
                    Color32::from_rgb(250, 250, 248)
                } else {
                    page_bg
                };
                for (spread, alpha) in [(10.0, 12u8), (5.0, 20), (2.0, 32)] {
                    painter.rect_filled(
                        r.translate(vec2(0.0, spread * 0.65)).expand(spread * 0.5),
                        3.5,
                        Color32::from_black_alpha(alpha),
                    );
                }
                painter.rect_filled(r, 2.0, page_bg);
                painter.rect_stroke(r, 2.0, Stroke::new(1.5, th.accent.gamma_multiply(0.45)), StrokeKind::Outside);
                let content = Rect::from_min_size(r.min + lay.content_offset, lay.content_size);
                if opts.margin_guides {
                    let g = Stroke::new(1.0, th.guide);
                    painter.line_segment([pos2(content.min.x, r.min.y + 12.0), pos2(content.min.x, r.max.y - 12.0)], g);
                    painter.line_segment([pos2(content.max.x, r.min.y + 12.0), pos2(content.max.x, r.max.y - 12.0)], g);
                    painter.line_segment([pos2(r.min.x + 12.0, content.min.y), pos2(r.max.x - 12.0, content.min.y)], Stroke::new(1.0, th.guide.gamma_multiply(0.6)));
                    painter.line_segment([pos2(r.min.x + 12.0, content.max.y), pos2(r.max.x - 12.0, content.max.y)], Stroke::new(1.0, th.guide.gamma_multiply(0.6)));
                }
                let ppp = ui.ctx().pixels_per_point();
                let pt = lay.ppi / 72.0;
                if opts.header_footer {
                    if let Some(hdr_txt) = self.doc.resolved_header_text(active_page, lay.pages) {
                        let gal = ui.ctx().fonts_mut(|f| layout::hf_galley(f, opts.book, &self.doc, false, &hdr_txt, lay.ppi));
                        let gw = gal.rect.width();
                        let gh = gal.rect.height();
                        let hx = match self.doc.header_align {
                            Align::Left | Align::Justify => content.min.x,
                            Align::Center => content.center().x - gw * 0.5,
                            Align::Right => (content.max.x - gw).max(content.min.x),
                        };
                        let hy = r.min.y + layout::hf_y(&self.doc, lay, false, gh);
                        painter.galley(snap_pos(pos2(hx, hy), ppp), gal, Color32::BLACK);
                    }
                    if let Some(foot) = self.doc.resolved_footer_text(active_page, lay.pages) {
                        let gal = ui.ctx().fonts_mut(|f| layout::hf_galley(f, opts.book, &self.doc, true, &foot, lay.ppi));
                        let gw = gal.rect.width();
                        let gh = gal.rect.height();
                        let fx = match self.doc.footer_align {
                            Align::Left | Align::Justify => content.min.x,
                            Align::Center => content.center().x - gw * 0.5,
                            Align::Right => (content.max.x - gw).max(content.min.x),
                        };
                        let fy = r.min.y + layout::hf_y(&self.doc, lay, true, gh);
                        painter.galley(snap_pos(pos2(fx, fy), ppp), gal, Color32::BLACK);
                    }
                }

                // Table cells
                for cell in lay.cells.iter().filter(|c| c.page == active_page) {
                    let cr = cell.rect.translate(content.min.to_vec2());
                    if let Some(rgb) = cell.shading {
                        painter.rect_filled(cr, 0.0, layout::color(rgb));
                    }
                    if self.selected_cells.contains(&(cell.table_id, cell.row, cell.col)) {
                        painter.rect_filled(cr, 0.0, th.accent.gamma_multiply(0.18));
                        painter.rect_stroke(cr, 0.0, Stroke::new(1.5, th.accent), StrokeKind::Inside);
                    }
                }
                for cell in lay.cells.iter().filter(|c| c.page == active_page) {
                    let cr = cell.rect.translate(content.min.to_vec2());
                    if let Some(b) = cell.borders.top {
                        if b.width_pt > 0.0 {
                            painter.line_segment([cr.left_top(), cr.right_top()], Stroke::new((b.width_pt * pt).max(1.0), layout::color(b.color)));
                        }
                    }
                    if let Some(b) = cell.borders.bottom {
                        if b.width_pt > 0.0 {
                            painter.line_segment([cr.left_bottom(), cr.right_bottom()], Stroke::new((b.width_pt * pt).max(1.0), layout::color(b.color)));
                        }
                    }
                    if let Some(b) = cell.borders.left {
                        if b.width_pt > 0.0 {
                            painter.line_segment([cr.left_top(), cr.left_bottom()], Stroke::new((b.width_pt * pt).max(1.0), layout::color(b.color)));
                        }
                    }
                    if let Some(b) = cell.borders.right {
                        if b.width_pt > 0.0 {
                            painter.line_segment([cr.right_top(), cr.right_bottom()], Stroke::new((b.width_pt * pt).max(1.0), layout::color(b.color)));
                        }
                    }
                }

                // Lines, selection, highlights, spellcheck, caret
                let (sa, sb) = self.selection();
                let has_sel = self.has_selection();
                let sel_col = th.selection;
                let mut spell_cache: std::collections::HashMap<usize, Vec<(usize, usize)>> = Default::default();
                let caret_now = self.doc.clamp(self.caret);
                let caret_li = lay.line_of(caret_now.p, caret_now.c);

                for (li, l) in lay.lines.iter().enumerate() {
                    if l.page != active_page {
                        continue;
                    }
                    let o = content.min + vec2(l.x, l.y);
                    let gh = l.galley.rect.height();
                    if li == caret_li {
                        let idx = (caret_now.c - l.start).min(l.xs.len() - 1);
                        let x = o.x + l.xs[idx];
                        let w = if opts.block_cursor {
                            let default_w = (gh * 0.55).max(8.0);
                            if idx + 1 < l.xs.len() {
                                let cw = l.xs[idx + 1] - l.xs[idx];
                                if cw > 2.0 { cw.clamp((gh * 0.45).max(6.0), (gh * 0.85).max(10.0)) } else { default_w }
                            } else {
                                default_w
                            }
                        } else {
                            1.6
                        };
                        caret_rect = Some(Rect::from_min_size(pos2(x, o.y), vec2(w, gh)));
                    }
                    let pfmt = self.doc.paras[l.para].fmt;
                    let content_x = content.min.x;

                    if let Some(sh) = pfmt.shading {
                        let (bx0, bx1) = if pfmt.table_id > 0 {
                            (0.0, lay.content_size.x)
                        } else {
                            layout::para_block_x(&self.doc, lay, l.para)
                        };
                        let sh_rect = Rect::from_min_size(pos2(content_x + bx0 - 6.0, o.y - 1.0), vec2(bx1 - bx0 + 12.0, l.height + 2.0));
                        painter.rect_filled(sh_rect, 4.0, layout::color(sh));
                    }
                    for (br, c) in layout::para_border_rects(&self.doc, lay, l) {
                        painter.rect_filled(br.translate(vec2(content_x, o.y - l.y)), 0.0, layout::color(c));
                    }
                    if pfmt.style == 7 {
                        painter.rect_filled(Rect::from_min_size(pos2(o.x - 12.0, o.y), vec2(3.5, l.height)), 1.5, th.accent);
                    }
                    if matches!(pfmt.block_kind(), crate::doc::BlockKind::HorizontalRule) && l.first_in_para {
                        let y_mid = o.y + l.height * 0.5;
                        let hr_col = pfmt.hr_color.map_or(Color32::from_gray(185), layout::color);
                        let hr_w = if pfmt.hr_width_pt > 0.0 { (pfmt.hr_width_pt * pt).max(0.8) } else { 1.5 };
                        painter.line_segment([pos2(content_x, y_mid), pos2(content_x + lay.content_size.x, y_mid)], Stroke::new(hr_w, hr_col));
                    }
                    if pfmt.image_id > 0
                        && self
                            .doc
                            .image(pfmt.image_id)
                            .is_none_or(|im| im.anchor == crate::doc::ImageAnchor::Block)
                    {
                        continue;
                    }

                    // Comment highlights
                    for cm in &self.doc.comments {
                        if !cm.resolved && cm.para == l.para && cm.start < l.end.max(l.start + 1) && cm.end >= l.start {
                            let s = cm.start.max(l.start) - l.start;
                            let e = cm.end.min(l.end) - l.start;
                            let x0 = o.x + l.xs[s];
                            let x1 = (o.x + l.xs[e]).max(x0 + 6.0);
                            let col = if cm.is_suggestion {
                                Color32::from_rgba_unmultiplied(134, 239, 172, 95)
                            } else {
                                Color32::from_rgba_unmultiplied(253, 224, 71, 95)
                            };
                            painter.rect_filled(Rect::from_min_max(pos2(x0, o.y), pos2(x1, o.y + gh)), 2.0, col);
                        }
                    }

                    // Solid & gradient highlight pills
                    {
                        let para = &self.doc.paras[l.para];
                        let mut k = l.start;
                        while k < l.end && k < para.styles.len() {
                            let st = para.styles[k];
                            if let Some(c1) = st.highlight {
                                let c2 = st.highlight_to.unwrap_or(c1);
                                let seg_start = k;
                                k += 1;
                                while k < l.end
                                    && k < para.styles.len()
                                    && para.styles[k].highlight == Some(c1)
                                    && para.styles[k].highlight_to.unwrap_or(c1) == c2
                                {
                                    k += 1;
                                }
                                let seg_end = k;
                                let rel_s = (seg_start - l.start).min(l.xs.len() - 1);
                                let rel_e = (seg_end - l.start).min(l.xs.len() - 1);
                                let x0 = o.x + l.xs[rel_s];
                                let x1 = o.x + l.xs[rel_e];
                                if x1 > x0 {
                                    let (y0, y1) = layout::highlight_pill_y(&l.galley, rel_s, rel_e, gh);
                                    let pad_x = (gh * 0.12).clamp(2.0, 5.0);
                                    let radius = ((y1 - y0) * 0.22).clamp(3.5, 7.0);
                                    let hl_rect = Rect::from_min_max(pos2(x0 - pad_x, o.y + y0), pos2(x1 + pad_x, o.y + y1));
                                    layout::paint_gradient_pill(&painter, hl_rect, c1, c2, radius);
                                }
                                continue;
                            }
                            k += 1;
                        }
                    }

                    // Find matches
                    for (ma, mb) in opts.matches {
                        if ma.p == l.para && ma.c < l.end.max(l.start + 1) && mb.c > l.start {
                            let s = ma.c.max(l.start) - l.start;
                            let e = mb.c.min(l.end) - l.start;
                            painter.rect_filled(Rect::from_min_max(pos2(o.x + l.xs[s], o.y), pos2(o.x + l.xs[e], o.y + gh)), 2.0, th.find_highlight);
                        }
                    }
                    // Selection highlight
                    if has_sel && l.para >= sa.p && l.para <= sb.p {
                        let lp = l.para;
                        let s_raw = if lp == sa.p { sa.c } else { 0 };
                        let e_raw = if lp == sb.p { sb.c } else { usize::MAX };
                        let s = s_raw.max(l.start);
                        let e = e_raw.min(l.end);
                        let continues = e_raw > l.end && l.last_in_para;
                        if s <= l.end && (s < e || continues) {
                            let x0 = o.x + l.xs[s - l.start];
                            let x1 = o.x + l.xs[e.max(s) - l.start] + if continues { 5.0 } else { 0.0 };
                            if x1 > x0 {
                                painter.rect_filled(Rect::from_min_max(pos2(x0, o.y), pos2(x1, o.y + gh)), 0.0, sel_col);
                            }
                        }
                    }

                    painter.galley(snap_pos(o, ppp), l.galley.clone(), Color32::BLACK);
                    for (lr, rad, c) in layout::leader_marks(l) {
                        painter.rect_filled(lr.translate(o.to_vec2()), rad, layout::color(c));
                    }
                    if let Some(sp) = opts.speller {
                        let errs = spell_cache.entry(l.para).or_insert_with(|| self.spell_errors(sp, l.para));
                        for &(a, b) in errs.iter() {
                            if a < l.end && b > l.start {
                                let s = a.max(l.start) - l.start;
                                let e = b.min(l.end) - l.start;
                                squiggle(&painter, o.x + l.xs[s], o.x + l.xs[e], o.y + gh - 1.5);
                            }
                        }
                    }
                    if pfmt.list == ListKind::Checklist && l.first_in_para {
                        let box_s = (13.0 * opts.zoom).clamp(10.0, 22.0);
                        let bx = content_x + l.marker_x;
                        let by = o.y + (gh - box_s) * 0.5;
                        let br = Rect::from_min_size(pos2(bx, by), vec2(box_s, box_s));
                        if pfmt.checked {
                            painter.rect_filled(br, 3.0, th.accent);
                            let p1 = pos2(br.min.x + box_s * 0.22, br.min.y + box_s * 0.52);
                            let p2 = pos2(br.min.x + box_s * 0.44, br.min.y + box_s * 0.74);
                            let p3 = pos2(br.min.x + box_s * 0.78, br.min.y + box_s * 0.28);
                            painter.add(egui::Shape::line(vec![p1, p2, p3], Stroke::new(1.8, Color32::WHITE)));
                        } else {
                            painter.rect_stroke(br, 3.0, Stroke::new(1.5, Color32::from_gray(115)), StrokeKind::Inside);
                        }
                    } else if let Some(m) = &l.marker {
                        painter.galley(snap_pos(pos2(content_x + l.marker_x, o.y), ppp), m.clone(), Color32::BLACK);
                    }
                    if opts.show_marks && l.last_in_para {
                        let x = o.x + l.xs.last().copied().unwrap_or(0.0) + 2.0;
                        painter.text(pos2(x, o.y + gh * 0.5), egui::Align2::LEFT_CENTER, "¶", egui::FontId::proportional((gh * 0.6).max(6.0)), th.accent.gamma_multiply(0.7));
                    }
                    if opts.focus_mode && l.para != self.caret.p {
                        let bg = self.doc.page.background;
                        let veil = Color32::from_rgba_unmultiplied(bg[0], bg[1], bg[2], 150);
                        let lw = l.xs.last().copied().unwrap_or(lay.content_size.x).max(lay.content_size.x);
                        painter.rect_filled(Rect::from_min_size(pos2(content_x - 24.0, o.y - 1.0), vec2(lw + 48.0, gh + 2.0)), 0.0, veil);
                    }
                }

                // Images on the active center page
                for li_img in lay.images.iter().filter(|im| im.page == active_page) {
                    let img_r_raw = li_img.img_rect.translate(content.min.to_vec2());
                    let full_r = li_img.full_rect.translate(content.min.to_vec2());
                    let img_r = Rect::from_min_size(snap_pos(img_r_raw.min, ppp), img_r_raw.size());
                    let Some(doc_img) = self.doc.image(li_img.image_id) else { continue };
                    let b64_len = doc_img.png_b64.len();
                    let needs_load = self.image_textures.get(&li_img.image_id).is_none_or(|(len, _)| *len != b64_len);
                    if needs_load {
                        if let Some((w, h, rgba)) = doc_img.decode_rgba() {
                            let cimg = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                            let handle = ui.ctx().load_texture(
                                format!("doc-img-{}-{b64_len}", li_img.image_id),
                                cimg,
                                crisp_image_texture_options(),
                            );
                            self.image_textures.insert(li_img.image_id, (b64_len, handle));
                        }
                    }
                    if let Some((_, h)) = self.image_textures.get(&li_img.image_id) {
                        painter.image(h.id(), img_r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    let is_sel = self.selected_image == Some(li_img.image_id);
                    let is_hov = hover_pos.is_some_and(|hp| full_r.expand(4.0).contains(hp));
                    if !doc_img.caption.is_empty() {
                        let cap_font = egui::FontId::new((10.0 * pt).max(8.5), egui::FontFamily::Proportional);
                        painter.text(pos2(img_r.center().x, img_r.max.y + 5.0 * pt), egui::Align2::CENTER_TOP, &doc_img.caption, cap_font, Color32::from_rgb(78, 86, 102));
                    }
                    if is_sel || is_hov || self.drag.resizing_image_id() == Some(li_img.image_id) {
                        painter.rect_stroke(img_r, 2.0, Stroke::new(if is_sel { 2.0 } else { 1.2 }, th.accent), StrokeKind::Outside);
                        for (hi, hpt) in image_handle_points(img_r).into_iter().enumerate() {
                            let hr = Rect::from_center_size(hpt, vec2(8.5, 8.5));
                            let active_h = self.drag.resizing_image_handle() == Some((li_img.image_id, hi as u8))
                                || hover_handle.is_some_and(|(id, idx, _)| id == li_img.image_id && idx == hi as u8);
                            painter.rect_filled(hr, 2.0, if active_h { th.accent } else { Color32::WHITE });
                            painter.rect_stroke(hr, 2.0, Stroke::new(1.5, th.accent), StrokeKind::Inside);
                        }
                    }
                }

                // Blinking caret
                let focused = ui.memory(|m| m.has_focus(focus_id) || m.focused().is_none());
                if let Some(cr) = caret_rect {
                    if focused && opts.mode != DocMode::Viewing && self.selected_image.is_none() {
                        let t = ui.input(|i| i.time);
                        let since = (t - self.last_edit_time.min(t)).max(0.0);
                        let on_duration = 0.53_f32;
                        let total_duration = 1.06_f32;
                        let time_in_cycle = (since % (total_duration as f64)) as f32;
                        let wake_in = if time_in_cycle < on_duration {
                            if opts.block_cursor {
                                let left_col = Color32::from_rgba_unmultiplied(105, 112, 122, 175);
                                let right_col = Color32::from_rgba_unmultiplied(220, 224, 230, 55);
                                let mut mesh = egui::Mesh::default();
                                let uv = egui::epaint::WHITE_UV;
                                mesh.vertices.push(egui::epaint::Vertex { pos: cr.left_top(), uv, color: left_col });
                                mesh.vertices.push(egui::epaint::Vertex { pos: cr.right_top(), uv, color: right_col });
                                mesh.vertices.push(egui::epaint::Vertex { pos: cr.right_bottom(), uv, color: right_col });
                                mesh.vertices.push(egui::epaint::Vertex { pos: cr.left_bottom(), uv, color: left_col });
                                mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
                                painter.add(egui::Shape::mesh(mesh));
                                painter.rect_stroke(cr, 0.0, Stroke::new(1.0, Color32::from_gray(128)), StrokeKind::Inside);
                            } else {
                                let caret_col = if opts.mode == DocMode::Suggesting { Color32::from_rgb(22, 163, 74) } else { th.caret };
                                painter.rect_filled(Rect::from_min_size(cr.min, vec2(1.6, cr.height())), 0.0, caret_col);
                            }
                            on_duration - time_in_cycle
                        } else {
                            total_duration - time_in_cycle
                        };
                        ui.ctx().request_repaint_after_secs(wake_in + 0.005);
                    }
                }
            } else {
                // Receding side page (or smoothly animating page): scaled full-fidelity preview!
                let is_hov = hovered_side == Some(slot.page);
                let draw_scale = if is_hov { slot.scale * 1.025 } else { slot.scale };
                let draw_rect = if is_hov {
                    Rect::from_center_size(slot.rect.center(), lay.page_size * draw_scale)
                } else {
                    slot.rect
                };
                self.paint_scaled_page_preview(ui, &painter, lay, slot.page, draw_rect, draw_scale, slot.opacity, opts);
                Self::paint_carousel_depth_effects(&painter, draw_rect, slot.dist, slot.opacity, is_hov, slot.page + 1, th);
            }
        }

        // Bottom floating Carousel Navigation HUD
        if let Some(jump) = self.paint_carousel_hud(ui, canvas, num_pages, th) {
            self.select_carousel_page(jump, lay, ui, focus_id);
        }

        (resp, caret_rect)
    }

    /// Draws the pages and handles mouse input. Returns the caret's screen rect.
    pub fn show(&mut self, ui: &mut egui::Ui, opts: &ViewOpts, focus_id: egui::Id, cmds: &mut Vec<Cmd>) -> (egui::Response, Option<Rect>) {
        if self.pdf_view.as_ref().is_some_and(|pv| pv.is_exact()) {
            return self.show_pdf_exact(ui, opts);
        }
        if let Some(pv) = self.pdf_view.as_mut() {
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                if ui.small_button("Back to Exact PDF (Read)").clicked() {
                    pv.mode = PdfMode::Read;
                }
                if ui.small_button("Edit on Exact PDF").clicked() {
                    pv.mode = PdfMode::Edit;
                }
                ui.label(egui::RichText::new("Reflowable document mode").weak().small());
            });
        }
        let lay = self.layout(ui.ctx(), opts);
        if opts.carousel && !lay.draft {
            return self.show_carousel(ui, &lay, opts, focus_id, cmds);
        }
        let avail_w = ui.available_width();
        let size = lay.canvas_size(avail_w);
        let (canvas, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
        self.canvas_x0 = canvas.min.x;
        self.canvas_w = canvas.width();
        let th = opts.theme;
        let now = ui.input(|i| i.time);

        // Pre-compute interactive checklist checkbox rects & embedded image rects
        let mut checkbox_rects: Vec<(usize, Rect)> = Vec::new();
        let mut image_rects: Vec<(usize, u64, Rect, Rect)> = Vec::new();
        for l in &lay.lines {
            if l.first_in_para {
                let pfmt = self.doc.paras[l.para].fmt;
                if pfmt.list == ListKind::Checklist {
                    let o = lay.line_origin(l, canvas.min, canvas.width());
                    let content_x = o.x - l.x;
                    let gh = l.galley.rect.height();
                    let box_s = (13.0 * opts.zoom).clamp(10.0, 22.0);
                    let bx = content_x + l.marker_x;
                    let by = o.y + (gh - box_s) * 0.5;
                    checkbox_rects.push((l.para, Rect::from_min_size(pos2(bx, by), vec2(box_s, box_s)).expand(3.0)));
                }
            }
        }
        for li_img in &lay.images {
            let page_origin = canvas.min + lay.page_origin(li_img.page, canvas.width()).to_vec2() + lay.content_offset;
            let img_r = li_img.img_rect.translate(page_origin.to_vec2());
            let full_r = li_img.full_rect.translate(page_origin.to_vec2());
            image_rects.push((li_img.para, li_img.image_id, img_r, full_r));
        }
        self.selected_image_rect = self.selected_image.and_then(|sel_id| {
            image_rects
                .iter()
                .find(|(_, id, _, _)| *id == sel_id)
                .map(|&(pi, id, _, full_r)| (id, pi, full_r))
        });

        let caret_clamped = self.doc.clamp(self.caret);
        let caret_fmt = self.doc.paras[caret_clamped.p].fmt;
        self.active_table_cell_rect = if caret_fmt.table_id > 0 {
            let tid = caret_fmt.table_id;
            let crow = caret_fmt.table_row;
            let ccol = caret_fmt.table_col;
            lay.cells
                .iter()
                .find(|c| c.table_id == tid && c.row == crow && c.col == ccol)
                .map(|active_c| {
                    let page_origin = canvas.min + lay.page_origin(active_c.page, canvas.width()).to_vec2() + lay.content_offset;
                    let cell_r = active_c.rect.translate(page_origin.to_vec2());
                    let mut tbl_r = cell_r;
                    for c in lay.cells.iter().filter(|x| x.table_id == tid && x.page == active_c.page) {
                        tbl_r = tbl_r.union(c.rect.translate(page_origin.to_vec2()));
                    }
                    (tid, crow, ccol, cell_r, tbl_r)
                })
        } else {
            None
        };

        let hover_pos = ui.input(|i| i.pointer.hover_pos());
        let mut hover_handle: Option<(u64, u8, Pos2)> = None;
        if opts.mode != DocMode::Viewing {
            if let Some(hp) = hover_pos {
                for &(_, img_id, img_r, _) in &image_rects {
                    if self.selected_image == Some(img_id) || img_r.expand(10.0).contains(hp) {
                        for (hi, hpt) in image_handle_points(img_r).into_iter().enumerate() {
                            if Rect::from_center_size(hpt, vec2(12.0, 12.0)).contains(hp) {
                                hover_handle = Some((img_id, hi as u8, hp));
                                break;
                            }
                        }
                    }
                    if hover_handle.is_some() {
                        break;
                    }
                }
            }
        }

        // Pre-compute screen-space table cell rects, border resize edges, and row/column header handles
        let mut cell_screen_rects: Vec<(u32, u16, u16, Rect)> = Vec::with_capacity(lay.cells.len());
        for c in &lay.cells {
            let page_origin = canvas.min + lay.page_origin(c.page, canvas.width()).to_vec2() + lay.content_offset;
            let cr = c.rect.translate(page_origin.to_vec2());
            cell_screen_rects.push((c.table_id, c.row, c.col, cr));
        }

        // Row & Column selector header pills for the active table
        let mut col_header_rects: Vec<(u32, u16, Rect, String)> = Vec::new();
        let mut row_header_rects: Vec<(u32, u16, Rect, String)> = Vec::new();
        if let Some((active_tid, _, _, _, tbl_r)) = self.active_table_cell_rect {
            // Column headers along the top of the table (from row 0 cells, or first visible row on this page)
            let min_row = cell_screen_rects
                .iter()
                .filter(|(t, _, _, _)| *t == active_tid)
                .map(|(_, r, _, _)| *r)
                .min()
                .unwrap_or(0);
            for &(t, r, c, cr) in &cell_screen_rects {
                if t == active_tid && r == min_row {
                    let hr = Rect::from_min_max(pos2(cr.min.x + 0.5, tbl_r.min.y - 16.0), pos2(cr.max.x - 0.5, tbl_r.min.y - 2.0));
                    let mut col_idx = c as usize;
                    let mut lbl = String::new();
                    loop {
                        lbl.insert(0, (b'A' + (col_idx % 26) as u8) as char);
                        if col_idx < 26 {
                            break;
                        }
                        col_idx = col_idx / 26 - 1;
                    }
                    col_header_rects.push((t, c, hr, lbl));
                }
            }
            // Row headers along the left of the table (from col 0 cells)
            for &(t, r, c, cr) in &cell_screen_rects {
                if t == active_tid && c == 0 {
                    let hr = Rect::from_min_max(pos2(tbl_r.min.x - 19.0, cr.min.y + 0.5), pos2(tbl_r.min.x - 2.0, cr.max.y - 0.5));
                    row_header_rects.push((t, r, hr, format!("{}", r + 1)));
                }
            }
        }

        // Detect hover over table column border (vertical edge) or row border (horizontal edge), or row/column header
        let mut hover_col_edge: Option<(u32, usize, usize, f32, f32, f32)> = None; // (tid, row, col, x_screen, y0, y1)
        let mut hover_row_edge: Option<(u32, usize, f32, f32, f32)> = None; // (tid, row, y_screen, x0, x1)
        let mut hover_col_hdr: Option<(u32, usize)> = None;
        let mut hover_row_hdr: Option<(u32, usize)> = None;
        if opts.mode != DocMode::Viewing && hover_handle.is_none() && !self.drag.is_resizing_image() {
            if let Some(hp) = hover_pos {
                for &(t, c, hr, _) in &col_header_rects {
                    if hr.expand(1.5).contains(hp) {
                        hover_col_hdr = Some((t, c as usize));
                        break;
                    }
                }
                if hover_col_hdr.is_none() {
                    for &(t, r, hr, _) in &row_header_rects {
                        if hr.expand(1.5).contains(hp) {
                            hover_row_hdr = Some((t, r as usize));
                            break;
                        }
                    }
                }
                if hover_col_hdr.is_none() && hover_row_hdr.is_none() {
                    let tol = 3.5_f32;
                    for &(t, r, c, cr) in &cell_screen_rects {
                        if hp.y >= cr.min.y - 2.0 && hp.y <= cr.max.y + 2.0 && (hp.x - cr.max.x).abs() <= tol {
                            let mut y0 = cr.min.y;
                            let mut y1 = cr.max.y;
                            for &(t2, _, _, cr2) in &cell_screen_rects {
                                if t2 == t && (cr2.max.x - cr.max.x).abs() < 2.0 {
                                    y0 = y0.min(cr2.min.y);
                                    y1 = y1.max(cr2.max.y);
                                }
                            }
                            hover_col_edge = Some((t, r as usize, c as usize, cr.max.x, y0, y1));
                            break;
                        }
                        if hp.x >= cr.min.x - 2.0 && hp.x <= cr.max.x + 2.0 && (hp.y - cr.max.y).abs() <= tol {
                            let mut x0 = cr.min.x;
                            let mut x1 = cr.max.x;
                            for &(t2, r2, _, cr2) in &cell_screen_rects {
                                if t2 == t && r2 == r {
                                    x0 = x0.min(cr2.min.x);
                                    x1 = x1.max(cr2.max.x);
                                }
                            }
                            hover_row_edge = Some((t, r as usize, cr.max.y, x0, x1));
                            break;
                        }
                    }
                }
            }
        }

        // Double-click on a cell's right border -> auto-size column width to contents!
        // Double-click on a cell's bottom border -> auto-size row height to contents!
        let mut handled_table_edge = false;
        if opts.mode != DocMode::Viewing && resp.double_clicked() {
            if let Some((tid, r_idx, c_idx, ..)) = hover_col_edge {
                if let Some(auto_w) = layout::measure_column_autofit_width_in(ui.ctx(), &self.doc, opts.book, tid, r_idx, c_idx) {
                    self.checkpoint(EditKind::Other, now);
                    self.doc.table_resize_col(tid, r_idx, c_idx, auto_w);
                    self.drag = CanvasDrag::Idle;
                    self.changed();
                    self.scroll_to_caret = false;
                    handled_table_edge = true;
                }
            } else if let Some((tid, r_idx, ..)) = hover_row_edge {
                if let Some(auto_h_pt) = layout::measure_row_autofit_height_pt(ui.ctx(), &self.doc, opts.book, tid, r_idx) {
                    self.checkpoint(EditKind::Other, now);
                    self.doc.table_resize_row(tid, r_idx, auto_h_pt);
                    self.drag = CanvasDrag::Idle;
                    self.changed();
                    self.scroll_to_caret = false;
                    handled_table_edge = true;
                }
            }
        }

        // Start or continue dragging a table column border or row border
        if !handled_table_edge
            && self.drag.is_idle()
            && opts.mode != DocMode::Viewing
            && (ui.input(|i| i.pointer.primary_pressed()) || resp.drag_started())
        {
            if let Some(hp) = hover_pos {
                if let Some((tid, r_idx, c_idx, ..)) = hover_col_edge {
                    let start_w = self
                        .doc
                        .table(tid)
                        .and_then(|t| t.rows.get(r_idx))
                        .and_then(|r| r.cells.get(c_idx))
                        .map_or(1.5, |c| c.width_in);
                    self.checkpoint(EditKind::Other, now);
                    self.drag = CanvasDrag::ResizingTableCol {
                        table_id: tid,
                        row: r_idx,
                        col: c_idx,
                        start_x: hp.x,
                        start_w_in: start_w,
                    };
                    handled_table_edge = true;
                } else if let Some((tid, r_idx, ..)) = hover_row_edge {
                    let pt = lay.ppi / 72.0;
                    let start_h_pt = cell_screen_rects
                        .iter()
                        .find(|(t, r, _, _)| *t == tid && *r as usize == r_idx)
                        .map_or(24.0, |(_, _, _, cr)| cr.height() / pt.max(0.1));
                    self.checkpoint(EditKind::Other, now);
                    self.drag = CanvasDrag::ResizingTableRow {
                        table_id: tid,
                        row: r_idx,
                        start_y: hp.y,
                        start_h_pt,
                    };
                    handled_table_edge = true;
                }
            }
        }
        match self.drag {
            CanvasDrag::ResizingTableCol {
                table_id: tid,
                row: r_idx,
                col: c_idx,
                start_x,
                start_w_in: start_w,
            } => {
                if ui.input(|i| i.pointer.primary_down()) {
                    if let Some(cur_pt) = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos())) {
                        let dx_in = (cur_pt.x - start_x) / lay.ppi.max(1.0);
                        let max_w_in = (self.doc.page.width - self.doc.page.margin_left - self.doc.page.margin_right).max(1.0);
                        let new_w = (start_w + dx_in).clamp(0.4, max_w_in);
                        self.doc.table_resize_col(tid, r_idx, c_idx, new_w);
                        self.rev += 1;
                        self.dirty = true;
                    }
                    handled_table_edge = true;
                } else {
                    self.drag = CanvasDrag::Idle;
                }
            }
            CanvasDrag::ResizingTableRow {
                table_id: tid,
                row: r_idx,
                start_y,
                start_h_pt,
            } => {
                if ui.input(|i| i.pointer.primary_down()) {
                    if let Some(cur_pt) = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos())) {
                        let pt = (lay.ppi / 72.0).max(0.1);
                        let dy_pt = (cur_pt.y - start_y) / pt;
                        let new_h_pt = (start_h_pt + dy_pt).clamp(12.0, 600.0);
                        self.doc.table_resize_row(tid, r_idx, new_h_pt);
                        self.rev += 1;
                        self.dirty = true;
                    }
                    handled_table_edge = true;
                } else {
                    self.drag = CanvasDrag::Idle;
                }
            }
            _ => {}
        }

        // Clicking a column header pill or row header pill selects the entire column or row!
        let mut clicked_table_hdr = false;
        if !handled_table_edge && !self.drag.is_resizing_image() && (resp.clicked() || ui.input(|i| i.pointer.primary_pressed())) {
            if let Some((tid, col_idx)) = hover_col_hdr {
                self.select_table_col(tid, col_idx);
                clicked_table_hdr = true;
            } else if let Some((tid, row_idx)) = hover_row_hdr {
                self.select_table_row(tid, row_idx);
                clicked_table_hdr = true;
            }
        }

        // Start or continue dragging an image resize handle
        if self.drag.is_idle()
            && opts.mode != DocMode::Viewing
            && (ui.input(|i| i.pointer.primary_pressed()) || resp.drag_started())
        {
            if let Some((img_id, hi, start_pt)) = hover_handle {
                if let Some(img) = self.doc.image(img_id) {
                    let (w0, h0) = (img.width_in, img.height_in);
                    self.checkpoint(EditKind::Other, now);
                    self.selected_image = Some(img_id);
                    self.drag = CanvasDrag::ResizingImage {
                        id: img_id,
                        handle: hi,
                        start_pos: start_pt,
                        w0_in: w0,
                        h0_in: h0,
                    };
                }
            }
        }
        if let CanvasDrag::ResizingImage {
            id: img_id,
            handle: hi,
            start_pos: start_pt,
            w0_in: w0,
            h0_in: h0,
        } = self.drag
        {
            if ui.input(|i| i.pointer.primary_down()) {
                if let Some(cur_pt) = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos())) {
                    let dx_in = (cur_pt.x - start_pt.x) / lay.ppi.max(1.0);
                    let dy_in = (cur_pt.y - start_pt.y) / lay.ppi.max(1.0);
                    let max_w_in = (self.doc.page.width - self.doc.page.margin_left - self.doc.page.margin_right).max(1.0);
                    let aspect = (w0 / h0.max(0.05)).max(0.05);
                    let (new_w, new_h) = match hi {
                        0 => {
                            let nw = (w0 - dx_in).clamp(0.5, max_w_in);
                            (nw, (nw / aspect).clamp(0.4, 20.0))
                        }
                        1 => {
                            let nw = (w0 + dx_in).clamp(0.5, max_w_in);
                            (nw, (nw / aspect).clamp(0.4, 20.0))
                        }
                        2 => {
                            let nw = (w0 + dx_in).clamp(0.5, max_w_in);
                            (nw, (nw / aspect).clamp(0.4, 20.0))
                        }
                        3 => {
                            let nw = (w0 - dx_in).clamp(0.5, max_w_in);
                            (nw, (nw / aspect).clamp(0.4, 20.0))
                        }
                        4 => (w0, (h0 - dy_in).clamp(0.4, 20.0)),
                        5 => (w0, (h0 + dy_in).clamp(0.4, 20.0)),
                        6 => ((w0 - dx_in).clamp(0.5, max_w_in), h0),
                        _ => ((w0 + dx_in).clamp(0.5, max_w_in), h0),
                    };
                    if let Some(img) = self.doc.image_mut(img_id) {
                        if (img.width_in - new_w).abs() > 0.005 || (img.height_in - new_h).abs() > 0.005 {
                            img.width_in = new_w;
                            img.height_in = new_h;
                            self.rev += 1;
                            self.dirty = true;
                        }
                    }
                }
            } else {
                self.drag = CanvasDrag::Idle;
            }
        }

        // Magnetic Drag-to-Reanchor: drag an image body to weld it onto any paragraph (left/right/block)!
        if self.drag.is_idle()
            && opts.mode != DocMode::Viewing
            && hover_handle.is_none()
            && resp.drag_started()
        {
            if let Some(pp) = resp.interact_pointer_pos() {
                if let Some(&(pi, img_id, _img_r, _)) = image_rects.iter().find(|(_, _, ir, _)| ir.contains(pp)) {
                    self.selected_image = Some(img_id);
                    self.drag = CanvasDrag::MovingImage {
                        id: img_id,
                        from_para: pi,
                        start_pos: pp,
                        hover_target: None,
                    };
                }
            }
        }
        if let CanvasDrag::MovingImage {
            id: img_id,
            from_para,
            start_pos,
            mut hover_target,
        } = self.drag
        {
            if ui.input(|i| i.pointer.primary_down()) {
                if let Some(cur_pt) = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos())) {
                    if cur_pt.distance(start_pos) > 5.0 {
                        let target_p = self.hit(&lay, canvas, cur_pt).p;
                        let target_page = lay.lines.iter().find(|l| l.para == target_p).map_or(0, |l| l.page);
                        let page_origin = canvas.min + lay.page_origin(target_page, canvas.width()).to_vec2() + lay.content_offset;
                        let page_mid_x = page_origin.x + lay.content_size.x * 0.5;
                        let target_empty = self.doc.paras.get(target_p).is_none_or(|p| p.text.is_empty());
                        let anchor = if target_empty {
                            crate::doc::ImageAnchor::Block
                        } else if cur_pt.x < page_mid_x {
                            crate::doc::ImageAnchor::JoinLeft
                        } else {
                            crate::doc::ImageAnchor::JoinRight
                        };
                        hover_target = Some((target_p, anchor));
                    }
                }
                self.drag = CanvasDrag::MovingImage {
                    id: img_id,
                    from_para,
                    start_pos,
                    hover_target,
                };
            } else {
                if let Some((target_p, anchor)) = hover_target {
                    self.checkpoint(EditKind::Other, now);
                    if self.doc.reanchor_image(img_id, target_p, anchor).is_some() {
                        self.selected_image = Some(img_id);
                        self.changed();
                    }
                }
                self.drag = CanvasDrag::Idle;
            }
        }

        let over_checkbox = hover_pos.is_some_and(|hp| checkbox_rects.iter().any(|(_, r)| r.contains(hp)));
        let over_image = hover_pos.is_some_and(|hp| image_rects.iter().any(|(_, _, _, fr)| fr.contains(hp)));
        let cursor_icon = match self.drag {
            CanvasDrag::ResizingImage { handle, .. } => handle_cursor(handle),
            CanvasDrag::MovingImage { .. } => egui::CursorIcon::Grabbing,
            CanvasDrag::ResizingTableCol { .. } => egui::CursorIcon::ResizeHorizontal,
            CanvasDrag::ResizingTableRow { .. } => egui::CursorIcon::ResizeVertical,
            CanvasDrag::Idle | CanvasDrag::SelectingCells { .. } => {
                if let Some((_, hi, _)) = hover_handle {
                    handle_cursor(hi)
                } else if hover_col_edge.is_some() {
                    egui::CursorIcon::ResizeHorizontal
                } else if hover_row_edge.is_some() {
                    egui::CursorIcon::ResizeVertical
                } else if hover_col_hdr.is_some() || hover_row_hdr.is_some() || over_checkbox {
                    egui::CursorIcon::PointingHand
                } else if over_image {
                    egui::CursorIcon::Grab
                } else {
                    egui::CursorIcon::Text
                }
            }
        };
        let resp = resp.on_hover_cursor(cursor_icon);
        self.is_dragging_selection = resp.dragged() && matches!(self.drag, CanvasDrag::Idle | CanvasDrag::SelectingCells { .. });

        // mouse
        if resp.clicked() || resp.drag_started() || resp.double_clicked() || resp.triple_clicked() {
            ui.memory_mut(|m| m.request_focus(focus_id));
        }
        let mut toggled_checkbox = false;
        if resp.clicked() && opts.mode != DocMode::Viewing && !self.drag.is_resizing_image() {
            if let Some(pp) = resp.interact_pointer_pos() {
                if let Some((pi, _)) = checkbox_rects.iter().find(|(_, r)| r.contains(pp)) {
                    self.checkpoint(EditKind::Other, now);
                    self.doc.paras[*pi].fmt.checked = !self.doc.paras[*pi].fmt.checked;
                    self.changed();
                    self.scroll_to_caret = false;
                    toggled_checkbox = true;
                }
            }
        }
        let mut clicked_image = false;
        if !toggled_checkbox && !self.drag.is_resizing_image() && !self.drag.is_moving_image() && hover_handle.is_none() {
            if let Some(pp) = resp.interact_pointer_pos() {
                if let Some(&(pi, img_id, _, _)) = image_rects.iter().find(|(_, _, _, fr)| fr.expand(4.0).contains(pp)) {
                    if resp.clicked() || resp.double_clicked() || ui.input(|i| i.pointer.primary_pressed()) {
                        self.selected_image = Some(img_id);
                        self.caret = Pos::new(pi, 0);
                        self.anchor = self.caret;
                        self.scroll_to_caret = false;
                        if resp.double_clicked() {
                            cmds.push(Cmd::ImageProps(img_id));
                        }
                        clicked_image = true;
                    }
                } else if ui.input(|i| i.pointer.primary_pressed()) || resp.clicked() {
                    self.selected_image = None;
                }
            }
        }
        let mut clicked_hf_margin = false;
        if !toggled_checkbox && !clicked_image && !handled_table_edge && !lay.draft && opts.mode != DocMode::Viewing && resp.double_clicked() {
            if let Some(pp) = resp.interact_pointer_pos() {
                for k in 0..lay.pages {
                    let r = Rect::from_min_size(canvas.min + lay.page_origin(k, canvas.width()).to_vec2(), lay.page_size);
                    if r.contains(pp) {
                        let content_top = r.min.y + lay.content_offset.y;
                        let content_bot = content_top + lay.content_size.y;
                        if pp.y < content_top - 4.0 || pp.y > content_bot + 4.0 {
                            cmds.push(Cmd::PageSetup);
                            clicked_hf_margin = true;
                        }
                        break;
                    }
                }
            }
        }
        if !toggled_checkbox
            && !clicked_image
            && !clicked_hf_margin
            && !handled_table_edge
            && !clicked_table_hdr
            && matches!(self.drag, CanvasDrag::Idle | CanvasDrag::SelectingCells { .. })
        {
            if let Some(pp) = resp.interact_pointer_pos() {
                ui.memory_mut(|m| m.request_focus(focus_id));
                self.last_edit_time = now;
                let pos = self.hit(&lay, canvas, pp);
                let shift = ui.input(|i| i.modifiers.shift);
                let hit_cell_coord = cell_screen_rects
                    .iter()
                    .find(|(_, _, _, cr)| cr.contains(pp))
                    .map(|&(t, r, c, _)| (t, r, c));
                if resp.triple_clicked() {
                    self.anchor = Pos::new(pos.p, 0);
                    self.caret = Pos::new(pos.p, self.doc.paras[pos.p].len());
                    self.selected_cells.clear();
                } else if resp.double_clicked() {
                    let (a, b) = self.doc.word_at(pos);
                    self.anchor = a;
                    self.caret = b;
                    self.selected_cells.clear();
                } else if ui.input(|i| i.pointer.primary_pressed()) {
                    self.set_caret(pos, shift);
                    self.drag = match hit_cell_coord {
                        Some((table_id, anchor_row, anchor_col)) => CanvasDrag::SelectingCells {
                            table_id,
                            anchor_row,
                            anchor_col,
                        },
                        None => CanvasDrag::Idle,
                    };
                } else if resp.dragged() {
                    if let (
                        CanvasDrag::SelectingCells {
                            table_id: t0,
                            anchor_row: r0,
                            anchor_col: c0,
                        },
                        Some((t1, r1, c1)),
                    ) = (self.drag, hit_cell_coord)
                    {
                        if t0 == t1 && (r0 != r1 || c0 != c1) {
                            let mut sel = Vec::new();
                            for r in r0.min(r1)..=r0.max(r1) {
                                for c in c0.min(c1)..=c0.max(c1) {
                                    sel.push((t0, r, c));
                                }
                            }
                            self.selected_cells = sel;
                            self.caret = pos;
                            self.anchor = pos;
                            self.pending = None;
                        } else {
                            self.selected_cells.clear();
                            self.caret = pos;
                            self.pending = None;
                        }
                    } else {
                        self.selected_cells.clear();
                        self.caret = pos;
                        self.pending = None;
                    }
                }
                self.desired_x = None;
                self.scroll_to_caret = false;
            }
        }
        if !ui.input(|i| i.pointer.primary_down()) && matches!(self.drag, CanvasDrag::SelectingCells { .. }) {
            self.drag = CanvasDrag::Idle;
        }

        // right click: move the caret there unless it lands inside the selection
        if resp.secondary_clicked() {
            if let Some(pp) = ui.input(|i| i.pointer.interact_pos()) {
                let pos = self.hit(&lay, canvas, pp);
                let (a, b) = self.selection();
                if !(self.has_selection() && a <= pos && pos <= b) {
                    self.set_caret(pos, false);
                    self.scroll_to_caret = false;
                }
                self.ctx_pos = Some(pos);
                ui.memory_mut(|m| m.request_focus(focus_id));
            }
        }
        self.context_menu(&resp, opts, cmds, now);

        let painter = ui.painter_at(ui.clip_rect());
        let clip = ui.clip_rect();
        let mut spell_cache: std::collections::HashMap<usize, Vec<(usize, usize)>> = Default::default();
        let page_bg = layout::color(self.doc.page.background);
        let page_bg = if th.dark && self.doc.page.background == [255, 255, 255] { Color32::from_rgb(250, 250, 248) } else { page_bg };

        // pages
        let mut page_rects = Vec::with_capacity(lay.pages);
        for k in 0..lay.pages {
            let o = canvas.min + lay.page_origin(k, canvas.width()).to_vec2();
            let r = Rect::from_min_size(o, lay.page_size);
            page_rects.push(r);
            if !r.expand(12.0).intersects(clip) {
                continue;
            }
            if !self.doc.pageless {
                // soft shadow
                for (spread, alpha) in [(6.0, 10u8), (3.0, 18), (1.5, 28)] {
                    painter.rect_filled(r.translate(vec2(0.0, spread * 0.6)).expand(spread * 0.5), 3.0, Color32::from_black_alpha(alpha));
                }
            }
            painter.rect_filled(r, if self.doc.pageless { 8.0 } else { 2.0 }, page_bg);
            painter.rect_stroke(r, if self.doc.pageless { 8.0 } else { 2.0 }, Stroke::new(1.0, th.page_border), StrokeKind::Inside);
            let content = Rect::from_min_size(r.min + lay.content_offset, vec2(lay.content_size.x, if lay.draft { r.height() - lay.content_offset.y * 2.0 } else { lay.content_size.y }));
            if opts.margin_guides && !self.doc.pageless {
                let g = Stroke::new(1.0, th.guide);
                painter.line_segment([pos2(content.min.x, r.min.y + 12.0), pos2(content.min.x, r.max.y - 12.0)], g);
                painter.line_segment([pos2(content.max.x, r.min.y + 12.0), pos2(content.max.x, r.max.y - 12.0)], g);
                if !lay.draft {
                    painter.line_segment([pos2(r.min.x + 12.0, content.min.y), pos2(r.max.x - 12.0, content.min.y)], Stroke::new(1.0, th.guide.gamma_multiply(0.6)));
                    painter.line_segment([pos2(r.min.x + 12.0, content.max.y), pos2(r.max.x - 12.0, content.max.y)], Stroke::new(1.0, th.guide.gamma_multiply(0.6)));
                }
            }
            if opts.header_footer && !lay.draft {
                let pt = lay.ppi / 72.0;
                if let Some(hdr_txt) = self.doc.resolved_header_text(k, lay.pages) {
                    let gal = ui.ctx().fonts_mut(|f| {
                        layout::hf_galley(f, opts.book, &self.doc, false, &hdr_txt, lay.ppi)
                    });
                    let gw = gal.rect.width();
                    let gh = gal.rect.height();
                    let hx = match self.doc.header_align {
                        Align::Left | Align::Justify => content.min.x,
                        Align::Center => content.center().x - gw * 0.5,
                        Align::Right => (content.max.x - gw).max(content.min.x),
                    };
                    let hy = r.min.y + layout::hf_y(&self.doc, &lay, false, gh);
                    painter.galley(snap_pos(pos2(hx, hy), ui.ctx().pixels_per_point()), gal, Color32::BLACK);
                }
                if let Some(pf) = self.doc.resolved_page_footer(k, lay.pages) {
                    if let Some((x0, x1, y_bot, w_pt, col)) = pf.rule {
                        let ry = (r.max.y - y_bot * pt).clamp(r.min.y + 2.0, r.max.y - 2.0);
                        painter.line_segment(
                            [pos2(r.min.x + x0 * pt, ry), pos2(r.min.x + x1 * pt, ry)],
                            Stroke::new((w_pt * pt).max(0.8), layout::color(col)),
                        );
                    }
                    for seg in &pf.segments {
                        let mut job = egui::text::LayoutJob::default();
                        for run in &seg.runs {
                            let st = run.style;
                            let (fam, fake_it) = opts.book.family(st.font, st.bold, st.italic);
                            let ul_stroke = if st.underline {
                                Stroke::new((st.size * pt / 14.0).max(0.8), layout::color(st.color))
                            } else {
                                Stroke::NONE
                            };
                            let st_stroke = if st.strike {
                                Stroke::new((st.size * pt / 14.0).max(0.8), layout::color(st.color))
                            } else {
                                Stroke::NONE
                            };
                            job.append(
                                &run.text,
                                0.0,
                                egui::text::TextFormat {
                                    font_id: egui::FontId::new(st.size.max(4.5) * pt, fam),
                                    color: layout::color(st.color),
                                    background: st.highlight.map_or(Color32::TRANSPARENT, layout::color),
                                    italics: fake_it,
                                    underline: ul_stroke,
                                    strikethrough: st_stroke,
                                    ..Default::default()
                                },
                            );
                        }
                        let gal = ui.ctx().fonts_mut(|f| f.layout_job(job));
                        let gw = gal.rect.width();
                        let gh = gal.rect.height();
                        let fx = match seg.align {
                            Align::Center => {
                                let mid = r.min.x + ((seg.x_pt + seg.max_x_pt) * 0.5) * pt;
                                (mid - gw * 0.5).clamp(r.min.x + 2.0 * pt, (r.max.x - gw - 2.0 * pt).max(r.min.x))
                            }
                            Align::Right => (r.min.x + seg.max_x_pt * pt - gw).max(r.min.x + 2.0 * pt),
                            Align::Left | Align::Justify => {
                                (r.min.x + seg.x_pt * pt).min((r.max.x - gw - 2.0 * pt).max(r.min.x))
                            }
                        };
                        let ascent = gal
                            .rows
                            .first()
                            .and_then(|rw| rw.row.glyphs.first())
                            .map_or(gh * 0.78, |g| g.pos.y);
                        let fy = (r.max.y - seg.bottom_pt * pt - ascent)
                            .clamp(r.min.y + 1.0 * pt, (r.max.y - gh - 1.0 * pt).max(r.min.y));
                        painter.galley(snap_pos(pos2(fx, fy), ui.ctx().pixels_per_point()), gal, Color32::BLACK);
                    }
                } else if let Some(foot) = self.doc.resolved_footer_text(k, lay.pages) {
                    let gal = ui.ctx().fonts_mut(|f| {
                        layout::hf_galley(f, opts.book, &self.doc, true, &foot, lay.ppi)
                    });
                    let gw = gal.rect.width();
                    let gh = gal.rect.height();
                    let fx = match self.doc.footer_align {
                        Align::Left | Align::Justify => content.min.x,
                        Align::Center => content.center().x - gw * 0.5,
                        Align::Right => (content.max.x - gw).max(content.min.x),
                    };
                    let fy = r.min.y + layout::hf_y(&self.doc, &lay, true, gh);
                    painter.galley(snap_pos(pos2(fx, fy), ui.ctx().pixels_per_point()), gal, Color32::BLACK);
                }
            }

            // Table cells: background shading first, multi-cell selection highlight, then crisp borders
            let pt = lay.ppi / 72.0;
            for cell in lay.cells.iter().filter(|c| c.page == k) {
                let cr = cell.rect.translate(content.min.to_vec2());
                if let Some(rgb) = cell.shading {
                    painter.rect_filled(cr, 0.0, layout::color(rgb));
                }
                if self.selected_cells.contains(&(cell.table_id, cell.row, cell.col)) {
                    painter.rect_filled(cr, 0.0, th.accent.gamma_multiply(0.18));
                    painter.rect_stroke(cr, 0.0, Stroke::new(1.5, th.accent), StrokeKind::Inside);
                }
            }
            for cell in lay.cells.iter().filter(|c| c.page == k) {
                let cr = cell.rect.translate(content.min.to_vec2());
                if let Some(b) = cell.borders.top {
                    if b.width_pt > 0.0 {
                        let w = (b.width_pt * pt).max(1.0);
                        painter.line_segment([cr.left_top(), cr.right_top()], Stroke::new(w, layout::color(b.color)));
                    }
                }
                if let Some(b) = cell.borders.bottom {
                    if b.width_pt > 0.0 {
                        let w = (b.width_pt * pt).max(1.0);
                        painter.line_segment([cr.left_bottom(), cr.right_bottom()], Stroke::new(w, layout::color(b.color)));
                    }
                }
                if let Some(b) = cell.borders.left {
                    if b.width_pt > 0.0 {
                        let w = (b.width_pt * pt).max(1.0);
                        painter.line_segment([cr.left_top(), cr.left_bottom()], Stroke::new(w, layout::color(b.color)));
                    }
                }
                if let Some(b) = cell.borders.right {
                    if b.width_pt > 0.0 {
                        let w = (b.width_pt * pt).max(1.0);
                        painter.line_segment([cr.right_top(), cr.right_bottom()], Stroke::new(w, layout::color(b.color)));
                    }
                }
                if self
                    .doc
                    .table(cell.table_id)
                    .and_then(|t| t.rows.get(cell.row as usize))
                    .and_then(|r| r.cells.get(cell.col as usize))
                    .and_then(|cs| cs.formula.as_ref())
                    .is_some()
                {
                    painter.text(
                        pos2(cr.max.x - 3.0 * opts.zoom, cr.min.y + 2.0 * opts.zoom),
                        egui::Align2::RIGHT_TOP,
                        "∑",
                        egui::FontId::proportional((8.5 * opts.zoom).clamp(7.0, 13.0)),
                        th.accent.gamma_multiply(0.75),
                    );
                }
            }
        }

        // lines
        let (sa, sb) = self.selection();
        let has_sel = self.has_selection();
        let sel_col = th.selection;
        let mut caret_rect = None;
        let caret = self.doc.clamp(self.caret);
        let caret_line = lay.line_of(caret.p, caret.c);
        let mut visible_page = None;
        for (li, l) in lay.lines.iter().enumerate() {
            let o = lay.line_origin(l, canvas.min, canvas.width());
            let lr = Rect::from_min_size(o, vec2(l.xs.last().copied().unwrap_or(0.0).max(4.0), l.height));
            if li == caret_line {
                let idx = (caret.c - l.start).min(l.xs.len() - 1);
                let x = o.x + l.xs[idx];
                let gh = l.galley.rect.height();
                let w = if opts.block_cursor {
                    let default_w = (gh * 0.55).max(8.0);
                    if idx + 1 < l.xs.len() {
                        let cw = l.xs[idx + 1] - l.xs[idx];
                        if cw > 2.0 {
                            cw.clamp((gh * 0.45).max(6.0), (gh * 0.85).max(10.0))
                        } else {
                            default_w
                        }
                    } else {
                        default_w
                    }
                } else {
                    1.6
                };
                caret_rect = Some(Rect::from_min_size(pos2(x, o.y), vec2(w, gh)));
            }
            if lr.max.y < clip.min.y || lr.min.y > clip.max.y {
                continue;
            }
            if visible_page.is_none() && lr.center().y > clip.min.y + 40.0 {
                visible_page = Some(l.page);
            }
            let gh = l.galley.rect.height();
            let pfmt = self.doc.paras[l.para].fmt;
            let content_x = o.x - l.x;

            // Paragraph background shading (e.g. Code blocks / Callouts)
            if let Some(sh) = pfmt.shading {
                let (bx0, bx1) = if pfmt.table_id > 0 {
                    (0.0, lay.content_size.x)
                } else {
                    layout::para_block_x(&self.doc, &lay, l.para)
                };
                let sh_rect = Rect::from_min_size(
                    pos2(content_x + bx0 - 6.0, o.y - 1.0),
                    vec2(bx1 - bx0 + 12.0, l.height + 2.0),
                );
                painter.rect_filled(sh_rect, 4.0, layout::color(sh));
            }
            // Paragraph borders (Word box / top / bottom rules)
            for (r, c) in layout::para_border_rects(&self.doc, &lay, l) {
                painter.rect_filled(
                    r.translate(vec2(content_x, o.y - l.y)),
                    0.0,
                    layout::color(c),
                );
            }
            // Quote left accent bar
            if pfmt.style == 7 {
                painter.rect_filled(Rect::from_min_size(pos2(o.x - 12.0, o.y), vec2(3.5, l.height)), 1.5, th.accent);
            }
            // Horizontal rule divider
            if matches!(pfmt.block_kind(), crate::doc::BlockKind::HorizontalRule) && l.first_in_para {
                let y_mid = o.y + l.height * 0.5;
                let hr_col = pfmt.hr_color.map_or(Color32::from_gray(185), layout::color);
                let hr_w = if pfmt.hr_width_pt > 0.0 {
                    (pfmt.hr_width_pt * (lay.ppi / 72.0)).max(0.8)
                } else {
                    1.5
                };
                painter.line_segment([pos2(content_x, y_mid), pos2(content_x + lay.content_size.x, y_mid)], Stroke::new(hr_w, hr_col));
            }

            // Standalone Block images are painted in the dedicated `lay.images` pass below;
            // skip the dummy space line for Block images, while letting Joined/Inline paragraphs
            // paint their connected text lines right beside their anchored image!
            if pfmt.image_id > 0
                && self
                    .doc
                    .image(pfmt.image_id)
                    .is_none_or(|im| im.anchor == crate::doc::ImageAnchor::Block)
            {
                continue;
            }

            // Active comment highlights on this paragraph
            for cm in &self.doc.comments {
                if !cm.resolved && cm.para == l.para && cm.start < l.end.max(l.start + 1) && cm.end >= l.start {
                    let s = cm.start.max(l.start) - l.start;
                    let e = cm.end.min(l.end) - l.start;
                    let x0 = o.x + l.xs[s];
                    let x1 = (o.x + l.xs[e]).max(x0 + 6.0);
                    let col = if cm.is_suggestion {
                        Color32::from_rgba_unmultiplied(134, 239, 172, 95)
                    } else {
                        Color32::from_rgba_unmultiplied(253, 224, 71, 95)
                    };
                    painter.rect_filled(Rect::from_min_max(pos2(x0, o.y), pos2(x1, o.y + gh)), 2.0, col);
                    if l.first_in_para {
                        let badge = Rect::from_min_size(pos2(content_x + lay.content_size.x + 10.0, o.y), vec2(18.0, 18.0));
                        painter.rect_filled(badge, 4.0, th.active);
                        icons::draw(&painter, badge.shrink(3.0), Icon::Comment, th.accent, th.accent);
                        if resp.clicked() {
                            if let Some(pos) = resp.interact_pointer_pos() {
                                if badge.expand(3.0).contains(pos) {
                                    cmds.push(Cmd::OpenComments);
                                }
                            }
                        }
                    }
                }
            }

            // Vertically-centered solid and Craft-style left-to-right fading gradient highlight pills
            {
                let para = &self.doc.paras[l.para];
                let mut k = l.start;
                while k < l.end && k < para.styles.len() {
                    let st = para.styles[k];
                    if let Some(c1) = st.highlight {
                        let c2 = st.highlight_to.unwrap_or(c1);
                        let seg_start = k;
                        k += 1;
                        while k < l.end
                            && k < para.styles.len()
                            && para.styles[k].highlight == Some(c1)
                            && para.styles[k].highlight_to.unwrap_or(c1) == c2
                        {
                            k += 1;
                        }
                        let seg_end = k;
                        let rel_s = (seg_start - l.start).min(l.xs.len() - 1);
                        let rel_e = (seg_end - l.start).min(l.xs.len() - 1);
                        let x0 = o.x + l.xs[rel_s];
                        let x1 = o.x + l.xs[rel_e];
                        if x1 > x0 {
                            let (y0, y1) = layout::highlight_pill_y(&l.galley, rel_s, rel_e, gh);
                            let pad_x = (gh * 0.12).clamp(2.0, 5.0);
                            let radius = ((y1 - y0) * 0.22).clamp(3.5, 7.0);
                            let hl_rect = Rect::from_min_max(pos2(x0 - pad_x, o.y + y0), pos2(x1 + pad_x, o.y + y1));
                            layout::paint_gradient_pill(&painter, hl_rect, c1, c2, radius);
                        }
                        continue;
                    }
                    k += 1;
                }
            }

            // find matches highlight
            for (ma, mb) in opts.matches {
                if ma.p == l.para && ma.c < l.end.max(l.start + 1) && mb.c > l.start {
                    let s = ma.c.max(l.start) - l.start;
                    let e = mb.c.min(l.end) - l.start;
                    painter.rect_filled(Rect::from_min_max(pos2(o.x + l.xs[s], o.y), pos2(o.x + l.xs[e], o.y + gh)), 2.0, th.find_highlight);
                }
            }
            if has_sel && l.para >= sa.p && l.para <= sb.p {
                let lp = l.para;
                let s_raw = if lp == sa.p { sa.c } else { 0 };
                let e_raw = if lp == sb.p { sb.c } else { usize::MAX };
                let s = s_raw.max(l.start);
                let e = e_raw.min(l.end);
                let continues = e_raw > l.end && l.last_in_para;
                if s <= l.end && (s < e || continues) {
                    let x0 = o.x + l.xs[s - l.start];
                    let x1 = o.x + l.xs[e.max(s) - l.start] + if continues { 5.0 } else { 0.0 };
                    if x1 > x0 {
                        painter.rect_filled(Rect::from_min_max(pos2(x0, o.y), pos2(x1, o.y + gh)), 0.0, sel_col);
                    }
                }
            }
            let ppp = ui.ctx().pixels_per_point();
            let o_snapped = snap_pos(o, ppp);
            if let crate::doc::BlockKind::TableCell {
                table_id,
                row,
                col,
            } = pfmt.block_kind()
            {
                if let Some(cell) = lay
                    .cells
                    .iter()
                    .find(|c| c.table_id == table_id && c.row == row && c.col == col && c.page == l.page)
                {
                    if !cell.wrap_text {
                        let page_origin = canvas.min + lay.page_origin(l.page, canvas.width()).to_vec2() + lay.content_offset;
                        let cell_cr = cell.rect.translate(page_origin.to_vec2()).intersect(clip);
                        painter.with_clip_rect(cell_cr).galley(o_snapped, l.galley.clone(), Color32::BLACK);
                    } else {
                        painter.galley(o_snapped, l.galley.clone(), Color32::BLACK);
                    }
                } else {
                    painter.galley(o_snapped, l.galley.clone(), Color32::BLACK);
                }
            } else {
                painter.galley(o_snapped, l.galley.clone(), Color32::BLACK);
            }
            for (r, rad, c) in layout::leader_marks(l) {
                painter.rect_filled(r.translate(o.to_vec2()), rad, layout::color(c));
            }
            if let Some(sp) = opts.speller {
                let errs = spell_cache.entry(l.para).or_insert_with(|| self.spell_errors(sp, l.para));
                for &(a, b) in errs.iter() {
                    if a < l.end && b > l.start {
                        let s = a.max(l.start) - l.start;
                        let e = b.min(l.end) - l.start;
                        squiggle(&painter, o.x + l.xs[s], o.x + l.xs[e], o.y + gh - 1.5);
                    }
                }
            }
            if pfmt.list == ListKind::Checklist && l.first_in_para {
                let box_s = (13.0 * opts.zoom).clamp(10.0, 22.0);
                let bx = content_x + l.marker_x;
                let by = o.y + (gh - box_s) * 0.5;
                let br = Rect::from_min_size(pos2(bx, by), vec2(box_s, box_s));
                if pfmt.checked {
                    painter.rect_filled(br, 3.0, th.accent);
                    let p1 = pos2(br.min.x + box_s * 0.22, br.min.y + box_s * 0.52);
                    let p2 = pos2(br.min.x + box_s * 0.44, br.min.y + box_s * 0.74);
                    let p3 = pos2(br.min.x + box_s * 0.78, br.min.y + box_s * 0.28);
                    painter.add(egui::Shape::line(vec![p1, p2, p3], Stroke::new(1.8, Color32::WHITE)));
                } else {
                    painter.rect_stroke(br, 3.0, Stroke::new(1.5, Color32::from_gray(115)), StrokeKind::Inside);
                }
            } else if let Some(m) = &l.marker {
                painter.galley(snap_pos(pos2(content_x + l.marker_x, o.y), ppp), m.clone(), Color32::BLACK);
            }
            if opts.show_marks && l.last_in_para {
                let x = o.x + l.xs.last().copied().unwrap_or(0.0) + 2.0;
                painter.text(pos2(x, o.y + gh * 0.5), egui::Align2::LEFT_CENTER, "¶", egui::FontId::proportional((gh * 0.6).max(6.0)), th.accent.gamma_multiply(0.7));
            }
            if opts.show_marks && l.start == 0 && self.doc.paras[l.para].fmt.page_break_before {
                let y = o.y - 3.0;
                let cx0 = o.x - l.x;
                painter.text(pos2(cx0, y), egui::Align2::LEFT_BOTTOM, "— page break —", egui::FontId::proportional(9.0), th.accent.gamma_multiply(0.7));
            }
            // GFM Callout badge header on the first paragraph of a callout block
            if l.first_in_para && pfmt.callout > 0 && (l.para == 0 || self.doc.paras[l.para - 1].fmt.callout != pfmt.callout) {
                if let Some((_, lbl, acc, _)) = crate::doc::callout_meta(pfmt.callout) {
                    let badge_pos = pos2(o.x, o.y - 11.0 * opts.zoom);
                    let badge_col = Color32::from_rgb(acc[0], acc[1], acc[2]);
                    painter.text(
                        badge_pos,
                        egui::Align2::LEFT_CENTER,
                        lbl,
                        egui::FontId::proportional((9.5 * opts.zoom).clamp(8.0, 13.0)),
                        badge_col,
                    );
                }
            }
            // Interactive Language Picker & Copy Code pills on the first line of a Code block
            if l.first_in_para && pfmt.style == 10 && (l.para == 0 || self.doc.paras[l.para - 1].fmt.style != 10) {
                let block_right = content_x + lay.content_size.x - 4.0;
                let pill_y = o.y - 2.0;
                let lang = crate::syntax::CodeLang::from_id(pfmt.code_lang);
                let copy_r = Rect::from_min_size(pos2(block_right - 40.0, pill_y), vec2(38.0, 16.0));
                let lang_r = Rect::from_min_size(pos2(copy_r.min.x - 66.0, pill_y), vec2(62.0, 16.0));
                let copy_resp = ui.interact(copy_r, ui.make_persistent_id(("code_copy", self.id, l.para)), Sense::click());
                let lang_resp = ui.interact(lang_r, ui.make_persistent_id(("code_lang", self.id, l.para)), Sense::click());

                painter.rect_filled(lang_r, 4.0, if lang_resp.hovered() { th.accent_soft } else { th.surface_subtle });
                painter.rect_stroke(lang_r, 4.0, Stroke::new(0.8, th.border), StrokeKind::Inside);
                painter.text(
                    lang_r.center(),
                    egui::Align2::CENTER_CENTER,
                    lang.label(),
                    egui::FontId::proportional(9.5),
                    if lang_resp.hovered() { th.accent } else { th.subtle },
                );
                painter.rect_filled(copy_r, 4.0, if copy_resp.hovered() { th.accent_soft } else { th.surface_subtle });
                painter.rect_stroke(copy_r, 4.0, Stroke::new(0.8, th.border), StrokeKind::Inside);
                painter.text(
                    copy_r.center(),
                    egui::Align2::CENTER_CENTER,
                    "Copy",
                    egui::FontId::proportional(9.5),
                    if copy_resp.hovered() { th.accent } else { th.subtle },
                );

                if copy_resp.on_hover_text("Copy code block to clipboard").clicked() {
                    let mut code_lines = Vec::new();
                    let mut k = l.para;
                    while k < self.doc.paras.len() && self.doc.paras[k].fmt.style == 10 {
                        code_lines.push(self.doc.paras[k].string());
                        k += 1;
                    }
                    ui.ctx().copy_text(code_lines.join("\n"));
                }
                if lang_resp.on_hover_text("Click to cycle syntax highlighting language").clicked() {
                    let next_lang = lang.next() as u8;
                    let mut k = l.para;
                    while k < self.doc.paras.len() && self.doc.paras[k].fmt.style == 10 {
                        self.doc.paras[k].fmt.code_lang = next_lang;
                        k += 1;
                    }
                    self.changed();
                }
            }
            if opts.focus_mode && l.para != self.caret.p {
                let bg = self.doc.page.background;
                let veil = Color32::from_rgba_unmultiplied(bg[0], bg[1], bg[2], 150);
                let lw = l.xs.last().copied().unwrap_or(lay.content_size.x).max(lay.content_size.x);
                painter.rect_filled(Rect::from_min_size(pos2(content_x - 24.0, o.y - 1.0), vec2(lw + 48.0, gh + 2.0)), 0.0, veil);
            }
        }
        if let (Some(cr), Some(l)) = (caret_rect, lay.lines.get(caret_line)) {
            if cr.intersects(clip) {
                self.current_page = l.page;
            } else if let Some(vp) = visible_page {
                self.current_page = vp;
            } else {
                self.current_page = l.page;
            }
        } else if let Some(vp) = visible_page {
            self.current_page = vp;
        } else if let Some(l) = lay.lines.get(caret_line) {
            self.current_page = l.page;
        }

        // Paint all standalone and anchored/joined images from `lay.images` with resize handles,
        // live anchor tethers, and Magnetic Drag-to-Reanchor preview!
        {
            let scale = lay.ppi / 72.0;
            let ppp = ui.ctx().pixels_per_point();
            for li_img in &lay.images {
                let page_origin = canvas.min + lay.page_origin(li_img.page, canvas.width()).to_vec2() + lay.content_offset;
                let img_r_raw = li_img.img_rect.translate(page_origin.to_vec2());
                let full_r = li_img.full_rect.translate(page_origin.to_vec2());
                if !full_r.intersects(clip.expand(40.0)) {
                    continue;
                }
                let img_r = Rect::from_min_size(snap_pos(img_r_raw.min, ppp), img_r_raw.size());
                let Some(doc_img) = self.doc.image(li_img.image_id) else { continue };
                let seamless = doc_img.seamless;
                let b64_len = doc_img.png_b64.len();
                let needs_load = self.image_textures.get(&li_img.image_id).is_none_or(|(len, _)| *len != b64_len);
                if needs_load {
                    if let Some((w, h, rgba)) = doc_img.decode_rgba() {
                        let cimg = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                        let handle = ui.ctx().load_texture(
                            format!("doc-img-{}-{b64_len}", li_img.image_id),
                            cimg,
                            crisp_image_texture_options(),
                        );
                        self.image_textures.insert(li_img.image_id, (b64_len, handle));
                    }
                }
                let tex_opt = self.image_textures.get(&li_img.image_id).map(|(_, h)| h.id());
                let is_sel = self.selected_image == Some(li_img.image_id);
                let is_hov = hover_pos.is_some_and(|hp| full_r.expand(4.0).contains(hp));

                if !seamless || is_sel || is_hov {
                    painter.rect_filled(img_r.translate(vec2(0.0, 1.5)).expand(1.0), 4.0, Color32::from_black_alpha(16));
                }
                if let Some(tid) = tex_opt {
                    painter.image(tid, img_r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                } else {
                    painter.rect_filled(img_r, 4.0, Color32::from_gray(235));
                }
                if !seamless || is_sel || is_hov {
                    painter.rect_stroke(img_r, 3.0, Stroke::new(1.0, Color32::from_black_alpha(28)), StrokeKind::Inside);
                }

                if !doc_img.caption.is_empty() {
                    let cap_font = egui::FontId::new((10.0 * scale).max(8.5), egui::FontFamily::Proportional);
                    painter.text(
                        pos2(img_r.center().x, img_r.max.y + 5.0 * scale),
                        egui::Align2::CENTER_TOP,
                        &doc_img.caption,
                        cap_font,
                        Color32::from_rgb(78, 86, 102),
                    );
                } else if is_sel || is_hov {
                    let cap_font = egui::FontId::new((9.5 * scale).max(8.5), egui::FontFamily::Proportional);
                    painter.text(
                        pos2(img_r.center().x, img_r.max.y + 4.0 * scale),
                        egui::Align2::CENTER_TOP,
                        "+ Add caption or drag picture to re-anchor…",
                        cap_font,
                        th.accent.gamma_multiply(0.85),
                    );
                }

                // Visual anchor tether & connected-paragraph highlight when joined image is hovered or selected
                if (is_sel || is_hov) && li_img.anchor.is_joined() {
                    let mut para_rect: Option<Rect> = None;
                    for l in lay.lines.iter().filter(|l| l.para == li_img.para && l.page == li_img.page) {
                        let lo = lay.line_origin(l, canvas.min, canvas.width());
                        let lw = l.xs.last().copied().unwrap_or(40.0).max(40.0);
                        let lr = Rect::from_min_size(lo, vec2(lw, l.height));
                        para_rect = Some(para_rect.map_or(lr, |acc| acc.union(lr)));
                    }
                    if let Some(pr) = para_rect {
                        let pr_exp = pr.expand(3.0);
                        painter.rect_filled(pr_exp, 4.0, th.accent.gamma_multiply(0.06));
                        painter.rect_stroke(pr_exp, 4.0, Stroke::new(1.0, th.accent.gamma_multiply(0.45)), StrokeKind::Outside);
                        let (p_from, p_to) = if img_r.center().x < pr_exp.center().x {
                            (pos2(img_r.max.x, img_r.center().y), pos2(pr_exp.min.x, pr_exp.center().y))
                        } else {
                            (pos2(img_r.min.x, img_r.center().y), pos2(pr_exp.max.x, pr_exp.center().y))
                        };
                        painter.line_segment([p_from, p_to], Stroke::new(1.5, th.accent.gamma_multiply(0.75)));
                        painter.circle_filled(p_to, 3.0, th.accent);
                    }
                    let anchor_badge = Rect::from_min_size(pos2(img_r.min.x + 4.0, img_r.min.y + 4.0), vec2(74.0, 17.0));
                    painter.rect_filled(anchor_badge, 4.0, th.accent.gamma_multiply(0.9));
                    painter.text(
                        anchor_badge.center(),
                        egui::Align2::CENTER_CENTER,
                        format!("⚓ {}", li_img.anchor.label()),
                        egui::FontId::proportional(9.5),
                        Color32::WHITE,
                    );
                }

                if is_sel || is_hov || self.drag.resizing_image_id() == Some(li_img.image_id) {
                    let stroke_w = if is_sel { 2.0 } else { 1.2 };
                    painter.rect_stroke(img_r, 2.0, Stroke::new(stroke_w, th.accent), StrokeKind::Outside);
                    for (hi, hpt) in image_handle_points(img_r).into_iter().enumerate() {
                        let hr = Rect::from_center_size(hpt, vec2(8.5, 8.5));
                        let active_h = self.drag.resizing_image_handle() == Some((li_img.image_id, hi as u8))
                            || hover_handle.is_some_and(|(id, idx, _)| id == li_img.image_id && idx == hi as u8);
                        painter.rect_filled(hr, 2.0, if active_h { th.accent } else { Color32::WHITE });
                        painter.rect_stroke(hr, 2.0, Stroke::new(1.5, th.accent), StrokeKind::Inside);
                    }
                    if is_sel || self.drag.resizing_image_id() == Some(li_img.image_id) {
                        let dim_txt = format!("{:.2} × {:.2} in", doc_img.width_in, doc_img.height_in);
                        let badge_rect = Rect::from_min_size(
                            pos2((img_r.max.x - 94.0).max(img_r.min.x + 4.0), (img_r.max.y - 24.0).max(img_r.min.y + 4.0)),
                            vec2(88.0, 18.0),
                        );
                        painter.rect_filled(badge_rect, 4.0, Color32::from_black_alpha(175));
                        painter.text(
                            badge_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            dim_txt,
                            egui::FontId::proportional(10.5),
                            Color32::WHITE,
                        );
                    }
                }
            }

            // Live Magnetic Drop-Zone Overlay while dragging an image to re-anchor it to another paragraph
            if let CanvasDrag::MovingImage {
                hover_target: Some((tp, prop_anchor)),
                ..
            } = self.drag
            {
                let mut target_rect: Option<Rect> = None;
                for l in lay.lines.iter().filter(|l| l.para == tp) {
                    let lo = lay.line_origin(l, canvas.min, canvas.width());
                    let lr = Rect::from_min_size(
                        pos2(canvas.min.x + lay.page_origin(l.page, canvas.width()).x + lay.content_offset.x, lo.y),
                        vec2(lay.content_size.x, l.height),
                    );
                    target_rect = Some(target_rect.map_or(lr, |acc| acc.union(lr)));
                }
                if let Some(tr) = target_rect {
                    let tr_exp = tr.expand(3.0);
                    painter.rect_filled(tr_exp, 5.0, th.accent.gamma_multiply(0.10));
                    painter.rect_stroke(tr_exp, 5.0, Stroke::new(2.0, th.accent), StrokeKind::Outside);
                    let drop_w = (tr_exp.width() * 0.28).clamp(50.0, 140.0);
                    let ghost = match prop_anchor {
                        crate::doc::ImageAnchor::JoinLeft => Rect::from_min_size(tr_exp.min, vec2(drop_w, tr_exp.height().max(32.0))),
                        crate::doc::ImageAnchor::JoinRight => Rect::from_min_size(pos2(tr_exp.max.x - drop_w, tr_exp.min.y), vec2(drop_w, tr_exp.height().max(32.0))),
                        _ => Rect::from_center_size(tr_exp.center(), vec2(drop_w, tr_exp.height().max(26.0))),
                    };
                    painter.rect_filled(ghost, 4.0, th.accent.gamma_multiply(0.24));
                    painter.rect_stroke(ghost, 4.0, Stroke::new(1.5, th.accent), StrokeKind::Inside);
                    let msg = match prop_anchor {
                        crate::doc::ImageAnchor::JoinLeft => format!("⚓ Drop to join LEFT of ¶{}", tp + 1),
                        crate::doc::ImageAnchor::JoinRight => format!("⚓ Drop to join RIGHT of ¶{}", tp + 1),
                        crate::doc::ImageAnchor::Inline => format!("⚓ Drop INLINE with ¶{}", tp + 1),
                        crate::doc::ImageAnchor::Block => format!("Drop standalone at ¶{}", tp + 1),
                    };
                    let pill_r = Rect::from_min_size(pos2(tr_exp.min.x, (tr_exp.min.y - 24.0).max(canvas.min.y + 4.0)), vec2(196.0, 20.0));
                    painter.rect_filled(pill_r, 5.0, th.accent);
                    painter.text(pill_r.center(), egui::Align2::CENTER_CENTER, msg, egui::FontId::proportional(11.0), Color32::WHITE);
                }
            }
        }

        // Paint active table row/column selection headers & resize edge highlight guides
        if opts.mode != DocMode::Viewing {
            for &(t, c, hr, ref lbl) in &col_header_rects {
                let col_sel = !self.selected_cells.is_empty()
                    && self
                        .selected_cells
                        .iter()
                        .all(|&(st, _, sc)| st == t && sc == c)
                    && self.selected_cells.len() >= self.doc.table(t).map_or(1, |tb| tb.rows.len());
                let hov = hover_col_hdr == Some((t, c as usize));
                let bg = if col_sel || hov { th.accent } else { th.surface_elevated };
                let fg = if col_sel || hov { Color32::WHITE } else { th.subtle };
                painter.rect_filled(hr, 3.0, bg);
                painter.rect_stroke(hr, 3.0, Stroke::new(1.0, if col_sel || hov { th.accent } else { th.border }), StrokeKind::Inside);
                painter.text(hr.center(), egui::Align2::CENTER_CENTER, lbl, egui::FontId::proportional(9.5), fg);
            }
            for &(t, r, hr, ref lbl) in &row_header_rects {
                let row_sel = !self.selected_cells.is_empty()
                    && self
                        .selected_cells
                        .iter()
                        .all(|&(st, sr, _)| st == t && sr == r)
                    && self.selected_cells.len()
                        >= self
                            .doc
                            .table(t)
                            .and_then(|tb| tb.rows.get(r as usize))
                            .map_or(1, |rw| rw.cells.len());
                let hov = hover_row_hdr == Some((t, r as usize));
                let bg = if row_sel || hov { th.accent } else { th.surface_elevated };
                let fg = if row_sel || hov { Color32::WHITE } else { th.subtle };
                painter.rect_filled(hr, 3.0, bg);
                painter.rect_stroke(hr, 3.0, Stroke::new(1.0, if row_sel || hov { th.accent } else { th.border }), StrokeKind::Inside);
                painter.text(hr.center(), egui::Align2::CENTER_CENTER, lbl, egui::FontId::proportional(9.5), fg);
            }
            if let Some((_, _, _, x_scr, y0, y1)) = hover_col_edge {
                painter.line_segment([pos2(x_scr, y0), pos2(x_scr, y1)], Stroke::new(2.4, th.accent));
            }
            if let Some((_, _, y_scr, x0, x1)) = hover_row_edge {
                painter.line_segment([pos2(x0, y_scr), pos2(x1, y_scr)], Stroke::new(2.4, th.accent));
            }
            if let CanvasDrag::ResizingTableCol {
                table_id: tid,
                row: r_idx,
                col: c_idx,
                ..
            } = self.drag
            {
                if let Some(&(_, _, _, cr)) = cell_screen_rects
                    .iter()
                    .find(|&&(t, r, c, _)| t == tid && r as usize == r_idx && c as usize == c_idx)
                {
                    painter.line_segment([pos2(cr.max.x, cr.min.y - 8.0), pos2(cr.max.x, cr.max.y + 8.0)], Stroke::new(2.4, th.accent));
                    let w_in = self
                        .doc
                        .table(tid)
                        .and_then(|tb| tb.rows.get(r_idx))
                        .and_then(|rw| rw.cells.get(c_idx))
                        .map_or(1.0, |cs| cs.width_in);
                    let badge = Rect::from_center_size(pos2(cr.max.x, cr.min.y - 12.0), vec2(58.0, 17.0));
                    painter.rect_filled(badge, 4.0, Color32::from_black_alpha(185));
                    painter.text(
                        badge.center(),
                        egui::Align2::CENTER_CENTER,
                        format!("{w_in:.2} in"),
                        egui::FontId::proportional(10.0),
                        Color32::WHITE,
                    );
                }
            }
            if let CanvasDrag::ResizingTableRow {
                table_id: tid,
                row: r_idx,
                ..
            } = self.drag
            {
                if let Some(&(_, _, _, cr)) = cell_screen_rects
                    .iter()
                    .find(|&&(t, r, _, _)| t == tid && r as usize == r_idx)
                {
                    painter.line_segment([pos2(cr.min.x - 8.0, cr.max.y), pos2(cr.max.x + 8.0, cr.max.y)], Stroke::new(2.4, th.accent));
                    let h_pt = self
                        .doc
                        .table(tid)
                        .and_then(|tb| tb.rows.get(r_idx))
                        .map_or(0.0, |rw| rw.min_height_pt);
                    let badge = Rect::from_center_size(pos2(cr.max.x + 34.0, cr.max.y), vec2(58.0, 17.0));
                    painter.rect_filled(badge, 4.0, Color32::from_black_alpha(185));
                    painter.text(
                        badge.center(),
                        egui::Align2::CENTER_CENTER,
                        format!("{h_pt:.0} pt"),
                        egui::FontId::proportional(10.0),
                        Color32::WHITE,
                    );
                }
            }
        }

        // caret
        let focused = ui.memory(|m| m.has_focus(focus_id) || m.focused().is_none());
        if let Some(cr) = caret_rect {
            if focused && opts.mode != DocMode::Viewing && self.selected_image.is_none() {
                let t = ui.input(|i| i.time);
                let since = (t - self.last_edit_time.min(t)).max(0.0);
                let on_duration = 0.53_f32;
                let off_duration = 0.53_f32;
                let total_duration = on_duration + off_duration;
                let time_in_cycle = (since % (total_duration as f64)) as f32;
                let wake_in = if time_in_cycle < on_duration {
                    if opts.block_cursor {
                        let left_col = Color32::from_rgba_unmultiplied(105, 112, 122, 175);
                        let right_col = Color32::from_rgba_unmultiplied(220, 224, 230, 55);
                        let mut mesh = egui::Mesh::default();
                        let uv = egui::epaint::WHITE_UV;
                        mesh.vertices.push(egui::epaint::Vertex { pos: cr.left_top(), uv, color: left_col });
                        mesh.vertices.push(egui::epaint::Vertex { pos: cr.right_top(), uv, color: right_col });
                        mesh.vertices.push(egui::epaint::Vertex { pos: cr.right_bottom(), uv, color: right_col });
                        mesh.vertices.push(egui::epaint::Vertex { pos: cr.left_bottom(), uv, color: left_col });
                        mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
                        painter.add(egui::Shape::mesh(mesh));
                        painter.rect_stroke(cr, 0.0, Stroke::new(1.0, Color32::from_gray(128)), StrokeKind::Inside);
                    } else {
                        let caret_col = if opts.mode == DocMode::Suggesting { Color32::from_rgb(22, 163, 74) } else { th.caret };
                        painter.rect_filled(Rect::from_min_size(cr.min, vec2(1.6, cr.height())), 0.0, caret_col);
                    }
                    on_duration - time_in_cycle
                } else {
                    total_duration - time_in_cycle
                };
                ui.ctx().request_repaint_after_secs(wake_in + 0.005);
            }
        }
        if let Some(pg) = self.scroll_to_page.take() {
            if let Some(r) = page_rects.get(pg) {
                ui.scroll_to_rect(Rect::from_min_size(r.min, vec2(r.width(), 40.0)), Some(egui::Align::TOP));
            }
        } else if self.scroll_to_caret {
            if let Some(cr) = caret_rect {
                if opts.focus_mode {
                    ui.scroll_to_rect(cr, Some(egui::Align::Center));
                } else {
                    ui.scroll_to_rect(cr.expand2(vec2(40.0, 30.0)), None);
                }
            }
            self.scroll_to_caret = false;
        }
        let _ = Vec2::ZERO;
        (resp, caret_rect)
    }
}

/// Snaps a logical point to the nearest physical screen pixel so pre-rasterized
/// font atlas glyphs and downscaled images render razor-sharp without bilinear blur.
#[inline]
fn snap_pos(p: Pos2, ppp: f32) -> Pos2 {
    let ppp = ppp.max(0.5);
    pos2((p.x * ppp).round() / ppp, (p.y * ppp).round() / ppp)
}

/// High-quality trilinear texture options (linear filtering + mipmaps) so downscaled
/// screenshots, diagrams, and PDF pages stay crisp without aliasing grain.
#[inline]
fn crisp_image_texture_options() -> egui::TextureOptions {
    egui::TextureOptions {
        magnification: egui::TextureFilter::Linear,
        minification: egui::TextureFilter::Linear,
        mipmap_mode: Some(egui::TextureFilter::Linear),
        ..Default::default()
    }
}

fn squiggle(p: &egui::Painter, x0: f32, x1: f32, y: f32) {
    let col = Color32::from_rgb(220, 38, 38);
    let step = 2.0;
    let mut pts = Vec::new();
    let mut x = x0;
    let mut up = false;
    while x <= x1 {
        pts.push(pos2(x, if up { y - 1.2 } else { y + 1.2 }));
        up = !up;
        x += step;
    }
    if pts.len() >= 2 {
        p.add(egui::Shape::line(pts, Stroke::new(1.0, col)));
    }
}

fn image_handle_points(r: Rect) -> [Pos2; 8] {
    [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
        pos2(r.center().x, r.min.y),
        pos2(r.center().x, r.max.y),
        pos2(r.min.x, r.center().y),
        pos2(r.max.x, r.center().y),
    ]
}

fn handle_cursor(idx: u8) -> egui::CursorIcon {
    match idx {
        0 | 2 => egui::CursorIcon::ResizeNwSe,
        1 | 3 => egui::CursorIcon::ResizeNeSw,
        4 | 5 => egui::CursorIcon::ResizeVertical,
        _ => egui::CursorIcon::ResizeHorizontal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sc() -> SmartCorrect<'static> {
        static TABLE: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
        SmartCorrect {
            enabled: true,
            quotes: true,
            markdown: true,
            auto_links: true,
            table: TABLE.get_or_init(crate::doc::smartcorrect_table),
        }
    }

    #[test]
    fn typing_enter_backspace_undo() {
        let mut t = Tab::new(1, "Untitled1".into(), Document::default());
        for ch in "Hello teh ".chars() {
            t.type_char(&ch.to_string(), 0.0, &sc());
        }
        assert_eq!(t.doc.plain_text(), "Hello the "); // SmartCorrect from ltscorrt.reg
        t.enter(10.0);
        t.type_char("\"", 20.0, &sc());
        t.type_char("x", 20.0, &sc());
        assert_eq!(t.doc.paras.len(), 2);
        assert_eq!(t.doc.paras[1].string(), "“x");
        t.backspace(false, 30.0);
        t.backspace(false, 30.1);
        t.backspace(false, 30.2);
        assert_eq!(t.doc.paras.len(), 1);
        t.undo();
        assert_eq!(t.doc.paras.len(), 2);
        t.redo();
        assert_eq!(t.doc.paras.len(), 1);
    }

    #[test]
    fn bold_toggle_applies_to_selection_and_typing() {
        let mut t = Tab::new(1, "a".into(), Document::default());
        t.insert("word one", 0.0);
        t.anchor = Pos::new(0, 0);
        t.caret = Pos::new(0, 4);
        t.toggle(1.0, |s| s.bold, |s, v| s.bold = v);
        assert!(t.doc.paras[0].styles[0].bold);
        assert!(!t.doc.paras[0].styles[5].bold);
        t.set_caret(Pos::new(0, 8), false);
        t.toggle(2.0, |s| s.italic, |s, v| s.italic = v);
        t.insert("!", 3.0);
        assert!(t.doc.paras[0].styles[8].italic);
    }

    #[test]
    fn markdown_auto_format_and_checklists() {
        let mut t = Tab::new(1, "Untitled1".into(), Document::default());
        for ch in "# Heading".chars() {
            t.type_char(&ch.to_string(), 0.0, &sc());
        }
        assert_eq!(t.doc.paras[0].fmt.style, 4); // Heading 1
        assert_eq!(t.doc.paras[0].string(), "Heading");
        t.enter(1.0);
        for ch in "[] Buy milk".chars() {
            t.type_char(&ch.to_string(), 2.0, &sc());
        }
        assert_eq!(t.doc.paras[1].fmt.list, ListKind::Checklist);
        assert!(!t.doc.paras[1].fmt.checked);
        assert_eq!(t.doc.paras[1].string(), "Buy milk");
    }

    #[test]
    fn layout_paginates_and_maps_positions() {
        let ctx = egui::Context::default();
        let book = crate::fonts::FontBook::default();
        let mut doc = Document::default();
        let long = "lorem ipsum dolor sit amet ".repeat(400);
        doc.insert_text(Pos::new(0, 0), &long, CharStyle::default());
        let mut pages = 0;
        let mut ok = false;
        let mut out = ctx.run_ui(Default::default(), |_ui| {
            let lay = crate::layout::build(&ctx, &doc, &book, 1.0, false);
            pages = lay.pages;
            // every char boundary must be reachable
            let total: usize = lay.lines.iter().map(|l| l.end - l.start).sum();
            ok = total == doc.paras[0].len();
            let li = lay.line_of(0, 500);
            assert!(lay.lines[li].start <= 500 && 500 <= lay.lines[li].end);
        });
        out.textures_delta.clear();
        assert!(ok, "glyphs map 1:1 to characters");
        assert!(pages >= 2, "long text flows onto more pages");
    }

    #[test]
    fn shortcut_presets_dispatch_expected_actions() {
        let mut t = Tab::new(1, "Untitled1".into(), Document::default());
        t.insert("hello", 0.0);
        let ctx = egui::Context::default();
        let book = crate::fonts::FontBook::default();
        let mut cmds = Vec::new();
        let mut out = ctx.run_ui(Default::default(), |_ui| {
            let lay = crate::layout::build(&ctx, &t.doc, &book, 1.0, false);
            let m_ctrl = Modifiers { ctrl: true, ..Default::default() };
            let m_ctrl_shift = Modifiers { ctrl: true, shift: true, ..Default::default() };
            let m_none = Modifiers::default();

            // MS Word: Ctrl+E centers paragraph, F12 saves as
            t.key_mode(Key::E, m_ctrl, 1.0, &lay, 20, &mut cmds, DocMode::Editing, ShortcutPreset::MsWord);
            assert_eq!(t.doc.paras[0].fmt.align, Align::Center);
            t.key_mode(Key::F12, m_none, 2.0, &lay, 20, &mut cmds, DocMode::Editing, ShortcutPreset::MsWord);
            assert!(matches!(cmds.pop(), Some(Cmd::SaveAs)));

            // WordPro: Ctrl+R right-aligns, Ctrl+F2 opens spellcheck
            t.key_mode(Key::R, m_ctrl, 3.0, &lay, 20, &mut cmds, DocMode::Editing, ShortcutPreset::WordPro);
            assert_eq!(t.doc.paras[0].fmt.align, Align::Right);
            t.key_mode(Key::F2, m_ctrl, 4.0, &lay, 20, &mut cmds, DocMode::Editing, ShortcutPreset::WordPro);
            assert!(matches!(cmds.pop(), Some(Cmd::Spell)));

            // Google Docs: Ctrl+Shift+L left-aligns, Ctrl+Shift+C opens word count
            t.key_mode(Key::L, m_ctrl_shift, 5.0, &lay, 20, &mut cmds, DocMode::Editing, ShortcutPreset::GoogleDocs);
            assert_eq!(t.doc.paras[0].fmt.align, Align::Left);
            t.key_mode(Key::C, m_ctrl_shift, 6.0, &lay, 20, &mut cmds, DocMode::Editing, ShortcutPreset::GoogleDocs);
            assert!(matches!(cmds.pop(), Some(Cmd::WordCount)));
        });
        out.textures_delta.clear();
    }

    #[test]
    fn highlight_pill_is_vertically_centered_around_glyphs() {
        let ctx = egui::Context::default();
        let mut book = crate::fonts::FontBook::default();
        let mut doc = Document::default();
        doc.insert_text(
            Pos::new(0, 0),
            "Andrew Thomas",
            CharStyle {
                highlight: Some([254, 240, 138]),
                highlight_to: Some([253, 186, 116]),
                ..CharStyle::default()
            },
        );
        let mut out = ctx.run_ui(Default::default(), |_ui| {
            book = crate::fonts::install(&ctx);
        });
        out.textures_delta.clear();
        let mut out = ctx.run_ui(Default::default(), |_ui| {
            let lay = crate::layout::build(&ctx, &doc, &book, 1.0, false);
            let l = &lay.lines[0];
            let (y0, y1) = crate::layout::highlight_pill_y(&l.galley, l.start, l.end, l.height);
            let glyphs = &l.galley.rows[0].row.glyphs;
            let ink_top = glyphs
                .iter()
                .filter(|g| !g.chr.is_whitespace() && !g.uv_rect.is_nothing())
                .map(|g| g.pos.y + g.uv_rect.offset.y)
                .fold(f32::INFINITY, f32::min);
            let ink_bot = glyphs
                .iter()
                .filter(|g| !g.chr.is_whitespace() && !g.uv_rect.is_nothing())
                .map(|g| g.pos.y + g.uv_rect.offset.y + g.uv_rect.size.y)
                .fold(f32::NEG_INFINITY, f32::max);
            let pill_mid = (y0 + y1) * 0.5;
            let ink_mid = (ink_top + ink_bot) * 0.5;
            assert!(
                (pill_mid - ink_mid).abs() < 0.05,
                "Expected pill midpoint {pill_mid} to match glyph ink midpoint {ink_mid}"
            );
            assert!(y0 < ink_top && y1 > ink_bot, "Expected equal padding above {ink_top} ({y0}) and below {ink_bot} ({y1})");
        });
        out.textures_delta.clear();
    }

    #[test]
    fn image_insert_resize_caption_and_roundtrip() {
        let mut raw_png = Vec::new();
        let rgba = image::RgbaImage::from_pixel(40, 20, image::Rgba([43, 87, 151, 255]));
        image::DynamicImage::ImageRgba8(rgba)
            .write_to(&mut std::io::Cursor::new(&mut raw_png), image::ImageFormat::Png)
            .expect("encode test png");

        let img = DocImage::from_file_bytes(1, "diagram.png".into(), &raw_png, 6.5).expect("decode test png");
        assert_eq!(img.natural_size, [40, 20]);
        assert!((img.aspect_ratio() - 2.0).abs() < 0.01);

        let mut t = Tab::new(1, "Untitled1".into(), Document::default());
        t.insert_image(img, 1.0);
        assert_eq!(t.selected_image, Some(1));
        assert_eq!(t.doc.paras[0].fmt.image_id, 1);

        if let Some(im) = t.doc.image_mut(1) {
            im.width_in = 3.2;
            im.height_in = 1.6;
            im.caption = "Figure 1: System Architecture".into();
        }
        let json = crate::doc::to_json(&t.doc);
        let restored = crate::doc::from_json(&json).expect("roundtrip json");
        let r_img = restored.image(1).expect("restored image");
        assert_eq!(r_img.caption, "Figure 1: System Architecture");
        assert!((r_img.width_in - 3.2).abs() < 0.001);
        assert!((r_img.height_in - 1.6).abs() < 0.001);
        let (dw, dh, drgba) = r_img.decode_rgba().expect("decode restored rgba");
        assert_eq!((dw, dh), (40, 20));
        assert_eq!(&drgba[0..4], &[43, 87, 151, 255]);
    }

    #[test]
    fn table_tab_arrows_and_backspace_stay_inside_cells() {
        let mut t = Tab::new(1, "TableTest".into(), Document::default());
        let first_pos = t.doc.insert_table(Pos::new(0, 0), 2, 2);
        let tid = t.doc.paras[first_pos.p].fmt.table_id;
        assert!(tid > 0);
        t.set_caret(first_pos, false);

        // Populate cells (0,0)="A1", (0,1)="B1", (1,0)="A2", (1,1)="B2" via Tab navigation
        t.insert("A1", 1.0);
        assert!(t.tab_in_table(false, 2.0));
        assert_eq!((t.doc.paras[t.caret.p].fmt.table_row, t.doc.paras[t.caret.p].fmt.table_col), (0, 1));
        t.insert("B1", 2.1);

        assert!(t.tab_in_table(false, 3.0));
        assert_eq!((t.doc.paras[t.caret.p].fmt.table_row, t.doc.paras[t.caret.p].fmt.table_col), (1, 0));
        t.insert("A2", 3.1);

        assert!(t.tab_in_table(false, 4.0));
        assert_eq!((t.doc.paras[t.caret.p].fmt.table_row, t.doc.paras[t.caret.p].fmt.table_col), (1, 1));
        t.insert("B2", 4.1);

        // Tab on the very last cell (1,1) appends row 2 and moves into (2,0)
        assert!(t.tab_in_table(false, 5.0));
        assert_eq!(t.doc.table(tid).unwrap().rows.len(), 3);
        assert_eq!((t.doc.paras[t.caret.p].fmt.table_row, t.doc.paras[t.caret.p].fmt.table_col), (2, 0));

        // Shift+Tab moves back to (1,1) -> (1,0) -> (0,1)
        assert!(t.tab_in_table(true, 6.0));
        assert_eq!((t.doc.paras[t.caret.p].fmt.table_row, t.doc.paras[t.caret.p].fmt.table_col), (1, 1));
        assert!(t.tab_in_table(true, 7.0));
        assert_eq!((t.doc.paras[t.caret.p].fmt.table_row, t.doc.paras[t.caret.p].fmt.table_col), (1, 0));
        assert!(t.tab_in_table(true, 8.0));
        assert_eq!((t.doc.paras[t.caret.p].fmt.table_row, t.doc.paras[t.caret.p].fmt.table_col), (0, 1));

        // Backspace at col 0 of cell (0,1) MUST NOT merge into (0,0) or jump caret
        t.set_caret(Pos::new(t.caret.p, 0), false);
        t.backspace(false, 9.0);
        assert_eq!((t.doc.paras[t.caret.p].fmt.table_row, t.doc.paras[t.caret.p].fmt.table_col), (0, 1));
        assert_eq!(t.doc.cell_text(tid, 0, 0), "A1");
        assert_eq!(t.doc.cell_text(tid, 0, 1), "B1");

        // Delete at end of cell (0,0) MUST NOT swallow (0,1)
        let p00 = t.doc.table_cell_para(tid, 0, 0).unwrap();
        t.set_caret(Pos::new(p00, 2), false);
        t.delete_forward(false, 10.0);
        assert_eq!((t.doc.paras[t.caret.p].fmt.table_row, t.doc.paras[t.caret.p].fmt.table_col), (0, 0));
        assert_eq!(t.doc.cell_text(tid, 0, 0), "A1");
        assert_eq!(t.doc.cell_text(tid, 0, 1), "B1");

        // ArrowDown from (0,0) must move vertically to (1,0), NOT sideways to (0,1)
        let ctx = egui::Context::default();
        let book = crate::fonts::FontBook::default();
        let mut out = ctx.run_ui(Default::default(), |_ui| {
            let lay = layout::build(&ctx, &t.doc, &book, 1.0, false);
            t.move_vert(&lay, 1, false);
        });
        out.textures_delta.clear();
        assert_eq!((t.doc.paras[t.caret.p].fmt.table_row, t.doc.paras[t.caret.p].fmt.table_col), (1, 0));

        // ArrowUp from (1,0) must move straight back to (0,0)
        let mut out = ctx.run_ui(Default::default(), |_ui| {
            let lay = layout::build(&ctx, &t.doc, &book, 1.0, false);
            t.move_vert(&lay, -1, false);
        });
        out.textures_delta.clear();
        assert_eq!((t.doc.paras[t.caret.p].fmt.table_row, t.doc.paras[t.caret.p].fmt.table_col), (0, 0));

        // Cross-cell range deletion clears text in both cells without destroying cell paragraphs
        let p01 = t.doc.table_cell_para(tid, 0, 1).unwrap();
        t.anchor = Pos::new(p00, 1);
        t.caret = Pos::new(p01, 1);
        t.backspace(false, 11.0);
        assert_eq!(t.doc.cell_text(tid, 0, 0), "A");
        assert_eq!(t.doc.cell_text(tid, 0, 1), "1");
        assert!(t.doc.table_cell_para(tid, 0, 1).is_some());
    }

    #[test]
    fn pdf_exact_search_and_read_selection_copy() {
        let mut tab = Tab::new(1, "spec.pdf".into(), Document::default());
        let blocks = vec![
            crate::pdf_import::PdfTextBlock {
                id: 1,
                page: 0,
                x_pt: 72.0,
                y_pt: 72.0,
                orig_x_pt: 72.0,
                orig_y_pt: 72.0,
                orig_w_pt: 200.0,
                w_pt: 200.0,
                h_pt: 14.0,
                original_text: "Syllabary renders PDFs fast".into(),
                text: "Syllabary renders PDFs fast".into(),
                font: crate::doc::DEFAULT_FONT,
                size_pt: 12.0,
                bold: false,
                italic: false,
                align: Align::Left,
                color: [0, 0, 0],
                bg_color: [255, 255, 255],
                deleted: false,
                is_added: false,
                modified: false,
            },
            crate::pdf_import::PdfTextBlock {
                id: 2,
                page: 1,
                x_pt: 72.0,
                y_pt: 120.0,
                orig_x_pt: 72.0,
                orig_y_pt: 120.0,
                orig_w_pt: 200.0,
                w_pt: 200.0,
                h_pt: 14.0,
                original_text: "Another fast pdf page".into(),
                text: "Another fast pdf page".into(),
                font: crate::doc::DEFAULT_FONT,
                size_pt: 12.0,
                bold: false,
                italic: false,
                align: Align::Left,
                color: [0, 0, 0],
                bg_color: [255, 255, 255],
                deleted: false,
                is_added: false,
                modified: false,
            },
        ];
        tab.attach_prepared_pdf_view(std::sync::Arc::new(Vec::new()), vec![(612.0, 792.0); 2], blocks);
        let pv = tab.pdf_view.as_mut().unwrap();
        let hits = pv.search_blocks("pdf", false);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].page, 0);
        assert_eq!(hits[1].page, 1);
        assert_eq!(pv.search_blocks("PDF", true).len(), 1);

        pv.read_selected_blocks = vec![2, 1];
        assert_eq!(tab.selected_text(), "Syllabary renders PDFs fast\nAnother fast pdf page");
    }

    #[test]
    fn slash_command_detection_filtering_and_prefix_clear() {
        let mut t = Tab::new(1, "Untitled".into(), Document::default());
        assert_eq!(t.slash_query(), None);
        t.insert("/tab", 0.0);
        assert_eq!(t.slash_query(), Some((0, "tab".into())));
        let hits = filter_slash_items("tab");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "table");
        assert!(t.clear_slash_prefix(1.0));
        assert_eq!(t.doc.paras[0].string(), "");
        assert_eq!(t.slash_query(), None);
    }

    #[test]
    fn enter_exits_callout_quote_and_code_blocks_to_default_text() {
        let mut t = Tab::new(1, "Untitled".into(), Document::default());
        // Simulate a GFM NOTE callout on paragraph 0
        t.doc.paras[0].fmt.style = 7;
        t.doc.paras[0].fmt.callout = 1;
        t.doc.paras[0].fmt.shading = Some([239, 246, 255]);
        t.doc.paras[0].fmt.left_in = 0.22;
        t.insert("Important note", 0.0);
        t.enter(1.0);

        assert_eq!(t.caret, Pos::new(1, 0));
        let p1 = &t.doc.paras[1];
        assert_eq!(p1.fmt.style, 0);
        assert_eq!(p1.fmt.callout, 0);
        assert_eq!(p1.fmt.shading, None);
        assert_eq!(p1.fmt.left_in, 0.0);

        // Simulate a Rust Code block on paragraph 1
        t.doc.paras[1].fmt.style = 10;
        t.doc.paras[1].fmt.code_lang = crate::syntax::CodeLang::Rust as u8;
        t.insert("let x = 1;", 2.0);
        t.enter(3.0);

        let p2 = &t.doc.paras[2];
        assert_eq!(p2.fmt.style, 0);
        assert_eq!(p2.fmt.code_lang, 0);
    }

    #[test]
    fn anchored_inline_image_joins_moves_with_text_resizes_and_roundtrips() {
        // Create a tiny 4x4 RGBA PNG in memory
        let mut png_bytes = Vec::new();
        let raw = image::RgbaImage::from_pixel(4, 4, image::Rgba([40, 120, 220, 255]));
        raw.write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png).unwrap();

        let mut t = Tab::new(1, "AnchoredTest".into(), Document::default());
        t.insert("Key diagram point explaining the architecture clearly.", 0.0);
        t.doc.paras[0].fmt.list = ListKind::Bullet;

        // 1. Insert image while caret is on non-empty bullet point -> automatically joins inline (JoinRight)
        let img = DocImage::from_file_bytes(1, "diagram.png".into(), &png_bytes, 6.0).unwrap();
        t.insert_image(img, 1.0);
        assert_eq!(t.doc.paras[0].fmt.image_id, 1);
        assert_eq!(t.doc.image(1).unwrap().anchor, crate::doc::ImageAnchor::JoinRight);
        assert!(t.doc.paras[0].string().contains("Key diagram point"));

        // 2. Layout verifies image & connected text sit side-by-side in lockstep
        let ctx = egui::Context::default();
        let book = crate::fonts::FontBook::default();
        let mut lay1 = None;
        let mut out = ctx.run_ui(Default::default(), |_ui| {
            lay1 = Some(crate::layout::build(&ctx, &t.doc, &book, 1.0, false));
        });
        out.textures_delta.clear();
        let lay1 = lay1.unwrap();
        assert_eq!(lay1.images.len(), 1);
        let im1 = &lay1.images[0];
        let l1 = lay1.lines.iter().find(|l| l.para == 0).expect("text line beside image");
        assert!(im1.img_rect.min.x > l1.x, "JoinRight image must sit to the right of its text");
        let y_diff_before = l1.y - im1.full_rect.min.y;

        // 3. Insert paragraphs ABOVE -> both text and anchored image move down in exact lockstep!
        t.doc.paras.insert(0, crate::doc::Para::new(CharStyle::default(), ParaFmt::default()));
        t.doc.insert_text(Pos::new(0, 0), "New intro paragraph inserted above the anchored figure.", CharStyle::default());
        t.doc.paras.insert(1, crate::doc::Para::new(CharStyle::default(), ParaFmt::default()));
        t.doc.insert_text(Pos::new(1, 0), "Second intro paragraph pushing everything down.", CharStyle::default());
        assert_eq!(t.doc.image_owner_para(1), Some(2));

        let mut lay2 = None;
        let mut out = ctx.run_ui(Default::default(), |_ui| {
            lay2 = Some(crate::layout::build(&ctx, &t.doc, &book, 1.0, false));
        });
        out.textures_delta.clear();
        let lay2 = lay2.unwrap();
        let im2 = &lay2.images[0];
        let l2 = lay2.lines.iter().find(|l| l.para == 2).expect("moved text line");
        assert!(im2.full_rect.min.y > im1.full_rect.min.y + 20.0, "image moved down with its paragraph");
        assert!((l2.y - im2.full_rect.min.y - y_diff_before).abs() < 0.5, "relative alignment stayed locked");

        // 4. Switch to JoinLeft via reanchor_image -> image moves to left of paragraph 0
        let new_owner = t.doc.reanchor_image(1, 0, crate::doc::ImageAnchor::JoinLeft).expect("reanchor");
        assert_eq!(new_owner, 0);
        assert_eq!(t.doc.paras[2].fmt.image_id, 0);
        assert_eq!(t.doc.paras[0].fmt.image_id, 1);

        let mut lay3 = None;
        let mut out = ctx.run_ui(Default::default(), |_ui| {
            lay3 = Some(crate::layout::build(&ctx, &t.doc, &book, 1.0, false));
        });
        out.textures_delta.clear();
        let lay3 = lay3.unwrap();
        let im3 = &lay3.images[0];
        let l3 = lay3.lines.iter().find(|l| l.para == 0).expect("text line right of JoinLeft image");
        assert!(l3.x >= im3.img_rect.max.x, "JoinLeft text must flow cleanly to the right of the image");

        // 5. Detach back to standalone Block preserves all text intact, and JSON roundtrips anchor metadata
        let json = crate::doc::to_json(&t.doc);
        let reloaded = crate::doc::from_json(&json).expect("wpx roundtrip");
        assert_eq!(reloaded.image(1).unwrap().anchor, crate::doc::ImageAnchor::JoinLeft);

        let detached_p = t.doc.detach_image_to_block(1).expect("detach");
        assert_eq!(detached_p, 1);
        assert_eq!(t.doc.paras[0].fmt.image_id, 0);
        assert!(t.doc.paras[0].string().contains("New intro paragraph"));
        assert_eq!(t.doc.paras[1].fmt.image_id, 1);
        assert_eq!(t.doc.image(1).unwrap().anchor, crate::doc::ImageAnchor::Block);
    }

    #[test]
    fn two_page_hit_testing_and_carousel_render_multi_page() {
        let ctx = egui::Context::default();
        let mut book = crate::fonts::FontBook::default();
        let mut out = ctx.run_ui(Default::default(), |_| {
            book = crate::fonts::install(&ctx);
        });
        out.textures_delta.clear();

        let mut doc = Document::default();
        doc.insert_text(Pos::new(0, 0), "Page One Alpha", CharStyle::default());
        for (i, label) in ["Page Two Beta", "Page Three Gamma", "Page Four Delta", "Page Five Epsilon"].iter().enumerate() {
            let mut p = crate::doc::Para::new(CharStyle::default(), ParaFmt { page_break_before: true, ..ParaFmt::default() });
            p.text = label.chars().collect();
            p.styles = vec![CharStyle::default(); p.text.len()];
            doc.paras.push(p);
            let _ = i;
        }
        let mut tab = Tab::new(42, "MultiPage".into(), doc);
        let th = Theme::light();
        let doc_id = egui::Id::unique("carousel-test-doc");
        let mut cmds = Vec::new();

        // 1. Two-page hit testing: clicking inside Page 2 (right column) must hit paragraph 1, not paragraph 0!
        let opts_two = ViewOpts {
            zoom: 0.7,
            draft: false,
            show_marks: false,
            margin_guides: true,
            block_cursor: false,
            header_footer: true,
            matches: &[],
            theme: &th,
            book: &book,
            fonts_rev: 1,
            speller: None,
            mode: DocMode::Editing,
            shortcuts: ShortcutPreset::default(),
            pdf_filter: crate::pdf::PdfReadFilter::Original,
            pdf_matches: &[],
            pdf_active_match: None,
            two_page: true,
            carousel: false,
            focus_mode: false,
        };
        let mut hit_p1 = Pos::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let lay = tab.layout(ui.ctx(), &opts_two);
            assert_eq!(lay.pages, 5);
            let csz = lay.canvas_size(1400.0);
            let canvas = Rect::from_min_size(Pos2::ZERO, csz);
            let p1_origin = lay.page_origin(1, canvas.width());
            let click_on_p1 = canvas.min + p1_origin.to_vec2() + lay.content_offset + vec2(12.0, 6.0);
            hit_p1 = tab.hit(&lay, canvas, click_on_p1);
            tab.show(ui, &opts_two, doc_id, &mut cmds);
        });
        out.textures_delta.clear();
        assert_eq!(hit_p1.p, 1, "Clicking on right-hand page 2 in two-page layout must hit paragraph 1");

        // 2. Carousel view renders page 0 centered + receding right pages, then glides cleanly to page 2!
        let opts_carousel = ViewOpts {
            two_page: false,
            carousel: true,
            ..opts_two
        };
        let mut out = ctx.run_ui(Default::default(), |ui| {
            tab.show(ui, &opts_carousel, doc_id, &mut cmds);
        });
        out.textures_delta.clear();
        assert_eq!(tab.carousel_page, 0);

        tab.carousel_page = 2;
        tab.carousel_anim = 1.4; // mid-transition frame
        let mut out = ctx.run_ui(Default::default(), |ui| {
            tab.show(ui, &opts_carousel, doc_id, &mut cmds);
        });
        out.textures_delta.clear();
        // Settled frame on page 2
        tab.carousel_anim = 2.0;
        let mut out = ctx.run_ui(Default::default(), |ui| {
            tab.show(ui, &opts_carousel, doc_id, &mut cmds);
        });
        out.textures_delta.clear();
        assert_eq!(tab.current_page, 2);
    }
}
