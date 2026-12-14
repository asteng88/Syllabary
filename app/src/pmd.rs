//! Portable Markdown (`.pmd`, version 0.1) reader and writer.
//!
//! Built on the official `portable-markdown/pmd-rs` reference crates (`pmd-parser` and `pmd-style`),
//! implementing the full Portable Markdown container, strict CommonMark-subset body dialect,
//! CSS style cascade (`@page`, `@font-face`, margin boxes, element/class/id selectors),
//! embedded assets (PNG, JPEG, SVG, and static TrueType/OpenType fonts), tables with typed
//! columns / joined cells (`<`, `^`) / number formatting, form fields (`%PMD:form`), and
//! anchored/quoted comments & replies (`%PMD:comments`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use pmd_parser::{
    Align as PmdAlign, Attrs, Block as PmdBlock, BlockKind as PmdBlockKind, ColumnKind,
    Document as PmdDocument, Inline as PmdInline, Join, Table as PmdTable, TableRow,
};
use pmd_style::{
    Border as PmdBorder, Break, Cascade, ContentPart, Element, LineHeight, MarginPosition, Size,
    Style as PmdStyle, Stylesheet, TextAlign, Units,
};

use crate::doc::{
    base64_decode, base64_encode, font_category, font_index, font_name, named_styles, Align,
    BorderSpec, CellBorders, CharStyle, DocComment, DocImage, DocTable, Document, FontCat,
    ListDef, ListKind, ListLevel, NumFmt, PageSetup, Para, ParaFmt, TableCellSpec, TableRowSpec,
    DEFAULT_FONT, MAX_SIZE, MIN_SIZE,
};

const UNITS_PER_PT: f32 = 1_000.0;
const UNITS_PER_IN: f32 = 72_000.0;
const CODE_BG: [u8; 3] = [243, 243, 240];
const DEFAULT_MARK_BG: [u8; 3] = [255, 233, 138];
const DEFAULT_LINK_COLOR: [u8; 3] = [26, 79, 139];

// ───────────────────────── Public entry points ─────────────────────────

/// Parses raw bytes of a Portable Markdown (`.pmd`) file into an editable Syllabary [`Document`].
pub fn read(bytes: &[u8]) -> Result<Document, String> {
    let raw = std::str::from_utf8(bytes)
        .map_err(|_| "File is not valid UTF-8 text (not a Portable Markdown .pmd file).".to_string())?;
    from_pmd(raw)
}

/// Parses Portable Markdown (`.pmd`) UTF-8 source text into an editable Syllabary [`Document`].
pub fn from_pmd(src: &str) -> Result<Document, String> {
    let trimmed_bom = src.strip_prefix('\u{feff}').unwrap_or(src);
    if !trimmed_bom.starts_with("%PMD-") {
        return Err(
            "Not a Portable Markdown (.pmd) file: missing `%PMD-0.1` header on line 1.".to_string(),
        );
    }

    // Strict parse first; if CRLF line endings were introduced (e.g. by a Windows text editor),
    // gracefully normalize to LF so the user can still open the file.
    let normalized;
    let pmd = match pmd_parser::parse(src) {
        Ok(doc) => doc,
        Err(strict_err) => {
            if src.contains('\r') || src.starts_with('\u{feff}') {
                normalized = trimmed_bom.replace("\r\n", "\n").replace('\r', "\n");
                pmd_parser::parse(&normalized).map_err(|e| format!("PMD parse error (line {}): {}", e.line, e.message))?
            } else {
                return Err(format!(
                    "PMD parse error (line {}): {}",
                    strict_err.line, strict_err.message
                ));
            }
        }
    };

    Ok(convert_pmd_to_doc(&pmd))
}

/// Serializes a Syllabary [`Document`] to valid Portable Markdown (`.pmd`, UTF-8, LF-only) bytes.
pub fn write(doc: &Document) -> Vec<u8> {
    to_pmd(doc).into_bytes()
}

/// Serializes a Syllabary [`Document`] to a valid Portable Markdown (`.pmd`, version 0.1) string.
pub fn to_pmd(doc: &Document) -> String {
    PmdWriter::new(doc).build()
}

// ───────────────────────── PMD -> Syllabary Reader ─────────────────────────

fn units_to_pt(u: Units) -> f32 {
    u as f32 / UNITS_PER_PT
}

fn units_to_in(u: Units) -> f32 {
    u as f32 / UNITS_PER_IN
}

fn pmd_font_index(families: &[String], fallback: u16) -> u16 {
    let Some(fam) = families.first() else {
        return fallback;
    };
    let lower = fam.to_ascii_lowercase();
    if lower.contains("noto serif") {
        font_index("Source Serif 4")
    } else if lower.contains("noto sans mono") {
        font_index("JetBrains Mono")
    } else if lower.contains("noto sans") {
        font_index("Inter")
    } else {
        font_index(fam)
    }
}

fn style_to_char_style(st: &PmdStyle, fallback_font: u16, is_inline: bool) -> CharStyle {
    CharStyle {
        font: pmd_font_index(&st.font_family, fallback_font),
        size: units_to_pt(st.font_size).clamp(MIN_SIZE, MAX_SIZE),
        bold: st.font_weight >= 600,
        italic: st.italic,
        underline: st.underline,
        strike: false,
        color: st.color,
        color_to: None,
        highlight: if is_inline { st.background } else { None },
        highlight_to: None,
        script: 0,
        link: 0,
        caps: 0,
        spacing_pt: 0.0,
    }
}

fn map_align(a: TextAlign) -> Align {
    match a {
        TextAlign::Start => Align::Left,
        TextAlign::End => Align::Right,
        TextAlign::Center => Align::Center,
        TextAlign::Justify => Align::Justify,
    }
}

fn map_border(b: Option<PmdBorder>) -> Option<BorderSpec> {
    b.filter(|bd| bd.width > 0).map(|bd| BorderSpec {
        width_pt: units_to_pt(bd.width).clamp(0.25, 12.0),
        color: bd.color,
    })
}

fn map_borders(st: &PmdStyle) -> CellBorders {
    CellBorders {
        top: map_border(st.border.top),
        bottom: map_border(st.border.bottom),
        left: map_border(st.border.start),
        right: map_border(st.border.end),
    }
}

fn apply_block_style_to_para_fmt(st: &PmdStyle, pf: &mut ParaFmt, extra_left_in: f32) {
    pf.align = map_align(st.text_align);
    pf.space_before = units_to_pt(st.margin.top.unwrap_or(0)).clamp(0.0, 144.0);
    pf.space_after = units_to_pt(st.margin.bottom.unwrap_or(0)).clamp(0.0, 144.0);
    match st.line_height {
        LineHeight::Number(scaled) => {
            pf.line_spacing = (scaled as f32 / 10_000.0).clamp(0.8, 3.0);
        }
        LineHeight::Length(u) => {
            let pt = units_to_pt(u);
            if pt > 1.0 {
                pf.line_exact_pt = pt.clamp(6.0, 144.0);
            }
        }
    }
    let m_start = units_to_in(st.margin.start.unwrap_or(0)).max(0.0);
    let p_start = units_to_in(st.padding.start).max(0.0);
    let m_end = units_to_in(st.margin.end.unwrap_or(0)).max(0.0);
    let p_end = units_to_in(st.padding.end).max(0.0);
    pf.left_in = (extra_left_in + m_start + p_start).clamp(0.0, 4.0);
    pf.right_in = (m_end + p_end).clamp(0.0, 4.0);
    pf.first_in = units_to_in(st.text_indent).clamp(-2.0, 2.0);
    if st.background.is_some() {
        pf.shading = st.background;
    }
    let borders = map_borders(st);
    if !borders.is_empty() {
        pf.pborders = borders;
    }
    if st.break_before == Break::Page {
        pf.page_break_before = true;
    }
    if st.break_after == Break::Avoid {
        pf.keep_next = true;
    }
    if st.break_inside_avoid {
        pf.keep_lines = true;
    }
    pf.widow_control = st.orphans > 1 || st.widows > 1;
}

fn margin_box_to_template(parts: &[ContentPart], pmd: &PmdDocument<'_>) -> String {
    let mut out = String::new();
    for part in parts {
        match part {
            ContentPart::Text(s) => out.push_str(s),
            ContentPart::Page(_) => out.push_str("{page}"),
            ContentPart::Pages(_) => out.push_str("{pages}"),
            ContentPart::Meta(key) => {
                if key == "title" {
                    out.push_str("{title}");
                } else if let Some(val) = pmd.meta_value(key) {
                    out.push_str(val);
                }
            }
        }
    }
    out
}

fn collect_margin_band(
    sheet: &Stylesheet,
    pmd: &PmdDocument<'_>,
    positions: [MarginPosition; 3],
    first_page: bool,
    fallback_font: u16,
) -> (String, Align, Option<CharStyle>, bool) {
    let mut entries: Vec<(Align, String, CharStyle)> = Vec::new();
    for (idx, pos) in positions.into_iter().enumerate() {
        if let Some(mb) = sheet.margin_box(pos, first_page) {
            if !mb.content.is_empty() {
                let text = margin_box_to_template(&mb.content, pmd);
                if !text.trim().is_empty() {
                    let st = sheet.margin_box_style(mb);
                    let cs = style_to_char_style(&st, fallback_font, false);
                    let align = match idx {
                        0 => Align::Left,
                        1 => Align::Center,
                        _ => Align::Right,
                    };
                    entries.push((align, text, cs));
                }
            }
        }
    }
    match entries.len() {
        0 => (String::new(), Align::Center, None, false),
        1 => {
            let (align, text, cs) = entries.remove(0);
            let italic = cs.italic;
            (text, align, Some(cs), italic)
        }
        _ => {
            let cs = entries[0].2;
            let italic = cs.italic;
            let joined = entries
                .into_iter()
                .map(|(_, t, _)| t)
                .collect::<Vec<_>>()
                .join("    ");
            (joined, Align::Center, Some(cs), italic)
        }
    }
}

/// Rasterizes an embedded SVG asset into a PNG byte buffer plus its natural `(width, height)` in CSS px.
fn rasterize_svg_to_png(svg_bytes: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let opt = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_data(svg_bytes, &opt).ok()?;
    let sz = tree.size();
    let nat_w = sz.width().ceil().max(1.0) as u32;
    let nat_h = sz.height().ceil().max(1.0) as u32;
    // Render at 2x (clamped to reasonable bounds) for sharp HiDPI output
    let scale = if nat_w < 600 && nat_h < 600 { 2.0_f32 } else { 1.0_f32 };
    let px_w = ((nat_w as f32 * scale).round() as u32).clamp(1, 2048);
    let px_h = ((nat_h as f32 * scale).round() as u32).clamp(1, 2048);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px_w, px_h)?;
    let sx = px_w as f32 / sz.width().max(1.0);
    let sy = px_h as f32 / sz.height().max(1.0);
    let ts = resvg::tiny_skia::Transform::from_scale(sx, sy);
    resvg::render(&tree, ts, &mut pixmap.as_mut());
    let png = pixmap.encode_png().ok()?;
    Some((png, nat_w, nat_h))
}

struct ContainerStyle {
    shading: Option<[u8; 3]>,
    borders: CellBorders,
    extra_left_in: f32,
}

impl Default for ContainerStyle {
    fn default() -> Self {
        Self {
            shading: None,
            borders: CellBorders::default(),
            extra_left_in: 0.0,
        }
    }
}

struct PmdReader<'a, 's> {
    pmd: &'a PmdDocument<'a>,
    cascade: Cascade<'s>,
    doc: Document,
    fallback_font: u16,
    next_img_id: u64,
    next_tbl_id: u32,
    next_list_id: u16,
    pending_page_break: bool,
    /// Maps 1-based file line of a body block -> first Syllabary paragraph index emitted for it.
    file_line_to_para: HashMap<usize, usize>,
    /// Tracks whether we are currently inside a list (depth, kind, list_id).
    list_stack: Vec<(ListKind, u16)>,
    /// Inherited container box styling (from directives like `note` or `blockquote`).
    container_stack: Vec<ContainerStyle>,
}

impl<'a, 's> PmdReader<'a, 's> {
    fn new(pmd: &'a PmdDocument<'a>, sheet: &'s Stylesheet) -> Self {
        let mut doc = Document::default();
        doc.paras.clear();

        // 1. Metadata
        let mut authors = Vec::new();
        let mut keywords = Vec::new();
        let mut extra_notes = Vec::new();
        for &(k, v) in &pmd.meta {
            match k {
                "title" => doc.info.title = v.to_string(),
                "author" => authors.push(v),
                "subject" => doc.info.subject = v.to_string(),
                "keyword" => keywords.push(v),
                _ => extra_notes.push(format!("{k}: {v}")),
            }
        }
        if !authors.is_empty() {
            doc.info.author = authors.join(", ");
        }
        if !keywords.is_empty() {
            doc.info.keywords = keywords.join(", ");
        }
        if !extra_notes.is_empty() {
            doc.info.notes = extra_notes.join("\n");
        }

        // 2. Page setup from `@page`
        let pg = sheet.page;
        if pg.width > 0 && pg.height > 0 {
            doc.page = PageSetup {
                width: units_to_in(pg.width).clamp(2.0, 24.0),
                height: units_to_in(pg.height).clamp(2.0, 36.0),
                margin_top: units_to_in(pg.margin_top).clamp(0.0, 4.0),
                margin_bottom: units_to_in(pg.margin_bottom).clamp(0.0, 4.0),
                margin_left: units_to_in(pg.margin_left).clamp(0.0, 4.0),
                margin_right: units_to_in(pg.margin_right).clamp(0.0, 4.0),
                background: [255, 255, 255],
                page_numbers: false,
            };
        }

        // 3. Body cascade & fallback font
        let mut cascade = Cascade::new(sheet);
        let body_st = cascade.enter(Element {
            name: "body",
            id: None,
            classes: &[],
        });
        let fallback_font = pmd_font_index(&body_st.font_family, DEFAULT_FONT);

        // 4. Headers & footers from `@page` margin boxes
        let top_pos = [
            MarginPosition::TopLeft,
            MarginPosition::TopCenter,
            MarginPosition::TopRight,
        ];
        let bot_pos = [
            MarginPosition::BottomLeft,
            MarginPosition::BottomCenter,
            MarginPosition::BottomRight,
        ];
        let (hdr, hdr_align, hdr_style, hdr_italic) =
            collect_margin_band(sheet, pmd, top_pos, false, fallback_font);
        let (hdr_first, _, _, _) = collect_margin_band(sheet, pmd, top_pos, true, fallback_font);
        doc.header = hdr;
        doc.header_align = hdr_align;
        doc.header_style = hdr_style;
        doc.header_italic = hdr_italic;
        if hdr_first != doc.header {
            doc.header_different_first = true;
            doc.header_first = hdr_first;
        }

        let (ftr, ftr_align, ftr_style, ftr_italic) =
            collect_margin_band(sheet, pmd, bot_pos, false, fallback_font);
        let (ftr_first, _, _, _) = collect_margin_band(sheet, pmd, bot_pos, true, fallback_font);
        doc.footer = ftr;
        doc.footer_align = ftr_align;
        doc.footer_style = ftr_style;
        doc.footer_italic = ftr_italic;
        if ftr_first != doc.footer {
            doc.footer_different_first = true;
            doc.footer_first = ftr_first;
        }

        Self {
            pmd,
            cascade,
            doc,
            fallback_font,
            next_img_id: 1,
            next_tbl_id: 1,
            next_list_id: 1,
            pending_page_break: false,
            file_line_to_para: HashMap::new(),
            list_stack: Vec::new(),
            container_stack: Vec::new(),
        }
    }

    fn content_width_in(&self) -> f32 {
        (self.doc.page.width - self.doc.page.margin_left - self.doc.page.margin_right).max(1.5)
    }

    fn record_line(&mut self, file_line: usize, para_idx: usize) {
        self.file_line_to_para.entry(file_line).or_insert(para_idx);
    }

    fn register_id(&mut self, attrs: &Attrs, para_idx: usize) {
        if let Some(id) = &attrs.id {
            if !self.doc.bookmarks.iter().any(|(name, _)| name == id) {
                self.doc.bookmarks.push((id.clone(), para_idx));
            }
        }
    }

    fn current_container(&self) -> (Option<[u8; 3]>, CellBorders, f32) {
        let mut shading = None;
        let mut borders = CellBorders::default();
        let mut extra_left_in = 0.0;
        for c in &self.container_stack {
            if c.shading.is_some() {
                shading = c.shading;
            }
            if c.borders.top.is_some() {
                borders.top = c.borders.top;
            }
            if c.borders.bottom.is_some() {
                borders.bottom = c.borders.bottom;
            }
            if c.borders.left.is_some() {
                borders.left = c.borders.left;
            }
            if c.borders.right.is_some() {
                borders.right = c.borders.right;
            }
            extra_left_in += c.extra_left_in;
        }
        (shading, borders, extra_left_in)
    }

    fn apply_pending_break(&mut self, pf: &mut ParaFmt) {
        if self.pending_page_break && !self.doc.paras.is_empty() {
            pf.page_break_before = true;
            self.pending_page_break = false;
        }
    }

    fn read_blocks(&mut self, blocks: &[PmdBlock], first_in_list_item: bool) {
        for (idx, block) in blocks.iter().enumerate() {
            let apply_list_marker = first_in_list_item && idx == 0;
            self.read_block(block, apply_list_marker);
        }
    }

    fn read_block(&mut self, block: &PmdBlock, apply_list_marker: bool) {
        match &block.kind {
            PmdBlockKind::Heading {
                level,
                attrs,
                content,
            } => {
                let tag = match level {
                    1 => "h1",
                    2 => "h2",
                    3 => "h3",
                    4 => "h4",
                    5 => "h5",
                    _ => "h6",
                };
                let st = self.cascade.enter(Element {
                    name: tag,
                    id: attrs.id.as_deref(),
                    classes: &attrs.classes,
                });
                let cs = style_to_char_style(&st, self.fallback_font, false);
                let (c_shade, c_borders, c_left) = self.current_container();
                let mut pf = ParaFmt {
                    style: match level {
                        1 => 4,
                        2 => 5,
                        3 => 6,
                        _ => 0,
                    },
                    ..ParaFmt::default()
                };
                apply_block_style_to_para_fmt(&st, &mut pf, c_left);
                if pf.shading.is_none() {
                    pf.shading = c_shade;
                }
                if pf.pborders.is_empty() {
                    pf.pborders = c_borders;
                }
                pf.keep_next = true;
                self.apply_pending_break(&mut pf);
                let mut para = Para::new(cs, pf);
                self.append_inlines(content, cs, &mut para);
                let pidx = self.doc.paras.len();
                self.doc.paras.push(para);
                self.record_line(block.line, pidx);
                self.register_id(attrs, pidx);
                if st.break_after == Break::Page {
                    self.pending_page_break = true;
                }
                self.cascade.leave();
            }

            PmdBlockKind::Paragraph(content) => {
                // Standalone image paragraph -> dedicated DocImage block
                if let [PmdInline::Image { target, alt }] = content.as_slice() {
                    let st = self.cascade.enter(Element {
                        name: "p",
                        id: None,
                        classes: &[],
                    });
                    if let Some(img_id) = self.load_image_asset(target, alt, None) {
                        let mut pf = ParaFmt {
                            image_id: img_id,
                            align: map_align(st.text_align),
                            space_before: units_to_pt(st.margin.top.unwrap_or(0)).clamp(0.0, 72.0),
                            space_after: units_to_pt(st.margin.bottom.unwrap_or(0)).clamp(0.0, 72.0),
                            ..ParaFmt::default()
                        };
                        self.apply_pending_break(&mut pf);
                        let pidx = self.doc.paras.len();
                        self.doc.paras.push(Para::new(
                            style_to_char_style(&st, self.fallback_font, false),
                            pf,
                        ));
                        self.record_line(block.line, pidx);
                        if st.break_after == Break::Page {
                            self.pending_page_break = true;
                        }
                        self.cascade.leave();
                        return;
                    }
                    self.cascade.leave();
                }

                let st = self.cascade.enter(Element {
                    name: "p",
                    id: None,
                    classes: &[],
                });
                let cs = style_to_char_style(&st, self.fallback_font, false);
                let (c_shade, c_borders, c_left) = self.current_container();
                let mut pf = ParaFmt::default();
                apply_block_style_to_para_fmt(&st, &mut pf, c_left);
                if pf.shading.is_none() {
                    pf.shading = c_shade;
                }
                if pf.pborders.is_empty() {
                    pf.pborders = c_borders;
                }
                if apply_list_marker {
                    if let Some(&(lkind, lid)) = self.list_stack.last() {
                        pf.list = lkind;
                        pf.indent = (self.list_stack.len().saturating_sub(1)).min(4) as u8;
                        pf.list_id = lid;
                        pf.left_in = 0.0;
                    }
                } else if !self.list_stack.is_empty() {
                    pf.indent = self.list_stack.len().min(4) as u8;
                }
                self.apply_pending_break(&mut pf);
                let mut para = Para::new(cs, pf);
                self.append_inlines(content, cs, &mut para);
                let pidx = self.doc.paras.len();
                self.doc.paras.push(para);
                self.record_line(block.line, pidx);
                if st.break_after == Break::Page {
                    self.pending_page_break = true;
                }
                self.cascade.leave();
            }

            PmdBlockKind::Code { text, .. } => {
                let st = self.cascade.enter(Element {
                    name: "pre",
                    id: None,
                    classes: &[],
                });
                let mut cs = style_to_char_style(&st, font_index("JetBrains Mono"), false);
                if font_category(cs.font) != FontCat::Mono {
                    cs.font = font_index("JetBrains Mono");
                }
                let (_, _, c_left) = self.current_container();
                let code_lines: Vec<&str> = if text.is_empty() {
                    vec![""]
                } else {
                    text.split('\n').collect()
                };
                let first_pidx = self.doc.paras.len();
                let total = code_lines.len();
                for (li, line) in code_lines.into_iter().enumerate() {
                    let mut pf = ParaFmt {
                        style: 10,
                        shading: st.background.or(Some(CODE_BG)),
                        ..ParaFmt::default()
                    };
                    apply_block_style_to_para_fmt(&st, &mut pf, c_left);
                    if pf.shading.is_none() {
                        pf.shading = Some(CODE_BG);
                    }
                    pf.space_before = if li == 0 {
                        units_to_pt(st.margin.top.unwrap_or(0)).clamp(2.0, 36.0)
                    } else {
                        0.0
                    };
                    pf.space_after = if li + 1 == total {
                        units_to_pt(st.margin.bottom.unwrap_or(0)).clamp(2.0, 36.0)
                    } else {
                        1.0
                    };
                    if li == 0 {
                        self.apply_pending_break(&mut pf);
                    }
                    let mut p = Para::new(cs, pf);
                    push_styled_str(&mut p.text, &mut p.styles, line, cs);
                    self.doc.paras.push(p);
                }
                self.record_line(block.line, first_pidx);
                if st.break_after == Break::Page {
                    self.pending_page_break = true;
                }
                self.cascade.leave();
            }

            PmdBlockKind::Quote(children) => {
                let st = self.cascade.enter(Element {
                    name: "blockquote",
                    id: None,
                    classes: &[],
                });
                let mut borders = map_borders(&st);
                if borders.left.is_none() {
                    borders.left = Some(BorderSpec {
                        width_pt: 2.0,
                        color: [187, 187, 187],
                    });
                }
                let extra_left_in = (units_to_in(st.margin.start.unwrap_or(0))
                    + units_to_in(st.padding.start))
                .max(0.25);
                self.container_stack.push(ContainerStyle {
                    shading: st.background,
                    borders,
                    extra_left_in,
                });
                let start_idx = self.doc.paras.len();
                self.read_blocks(children, false);
                if self.doc.paras.len() > start_idx {
                    self.record_line(block.line, start_idx);
                    for p in &mut self.doc.paras[start_idx..] {
                        if p.fmt.style == 0 {
                            p.fmt.style = 7; // Quote style
                        }
                    }
                }
                self.container_stack.pop();
                if st.break_after == Break::Page {
                    self.pending_page_break = true;
                }
                self.cascade.leave();
            }

            PmdBlockKind::List { start, items } => {
                let (tag, lkind) = if start.is_some() {
                    ("ol", ListKind::Number)
                } else {
                    ("ul", ListKind::Bullet)
                };
                let st = self.cascade.enter(Element {
                    name: tag,
                    id: None,
                    classes: &[],
                });
                let list_id = if let Some(s) = start.filter(|&n| n > 1) {
                    let lid = self.next_list_id;
                    self.next_list_id = self.next_list_id.saturating_add(1);
                    let mut levels = Vec::new();
                    for lvl in 0..5u32 {
                        levels.push(ListLevel {
                            fmt: NumFmt::Decimal,
                            text: format!("%{}.", lvl + 1),
                            start: if lvl == 0 { s as u32 } else { 1 },
                            left_in: 0.35 + lvl as f32 * 0.25,
                            first_in: -0.25,
                            ..ListLevel::default()
                        });
                    }
                    self.doc.list_defs.push(ListDef { id: lid, levels });
                    lid
                } else {
                    0
                };
                self.list_stack.push((lkind, list_id));
                let start_idx = self.doc.paras.len();
                for item in items {
                    let _li_st = self.cascade.enter(Element {
                        name: "li",
                        id: None,
                        classes: &[],
                    });
                    self.read_blocks(item, true);
                    self.cascade.leave();
                }
                if self.doc.paras.len() > start_idx {
                    self.record_line(block.line, start_idx);
                }
                self.list_stack.pop();
                if st.break_after == Break::Page {
                    self.pending_page_break = true;
                }
                self.cascade.leave();
            }

            PmdBlockKind::Table { .. } => {
                if let Some(table) = PmdTable::bare(block) {
                    let empty_attrs = Attrs::default();
                    self.read_table(&table, &empty_attrs, block.line);
                }
            }

            PmdBlockKind::Rule => {
                let st = self.cascade.enter(Element {
                    name: "hr",
                    id: None,
                    classes: &[],
                });
                let mut pf = ParaFmt {
                    hr: true,
                    hr_color: st.border.top.map(|b| b.color),
                    hr_width_pt: st.border.top.map_or(0.5, |b| units_to_pt(b.width)),
                    space_before: units_to_pt(st.margin.top.unwrap_or(0)).clamp(4.0, 36.0),
                    space_after: units_to_pt(st.margin.bottom.unwrap_or(0)).clamp(4.0, 36.0),
                    ..ParaFmt::default()
                };
                self.apply_pending_break(&mut pf);
                let pidx = self.doc.paras.len();
                self.doc.paras.push(Para::new(
                    style_to_char_style(&st, self.fallback_font, false),
                    pf,
                ));
                self.record_line(block.line, pidx);
                self.cascade.leave();
            }

            PmdBlockKind::Directive {
                name,
                attrs,
                children,
            } => {
                if name == "table" {
                    if let Ok(table) = PmdTable::read(block.line, attrs, children) {
                        self.read_table(&table, attrs, block.line);
                        return;
                    }
                }
                let st = self.cascade.enter(Element {
                    name,
                    id: attrs.id.as_deref(),
                    classes: &attrs.classes,
                });
                if name == "page-break" || (children.is_empty() && st.break_before == Break::Page) {
                    self.pending_page_break = true;
                    self.cascade.leave();
                    return;
                }
                if st.break_before == Break::Page {
                    self.pending_page_break = true;
                }
                if name == "figure" {
                    self.read_figure_directive(block.line, attrs, children, &st);
                    if st.break_after == Break::Page {
                        self.pending_page_break = true;
                    }
                    self.cascade.leave();
                    return;
                }

                let borders = map_borders(&st);
                let extra_left_in =
                    (units_to_in(st.margin.start.unwrap_or(0)) + units_to_in(st.padding.start)).max(0.0);
                let pushed = st.background.is_some() || !borders.is_empty() || extra_left_in > 0.0;
                if pushed {
                    self.container_stack.push(ContainerStyle {
                        shading: st.background,
                        borders,
                        extra_left_in,
                    });
                }
                let start_idx = self.doc.paras.len();
                self.read_blocks(children, false);
                if self.doc.paras.len() > start_idx {
                    self.record_line(block.line, start_idx);
                    self.register_id(attrs, start_idx);
                }
                if pushed {
                    self.container_stack.pop();
                }
                if st.break_after == Break::Page {
                    self.pending_page_break = true;
                }
                self.cascade.leave();
            }
        }
    }

    fn read_figure_directive(
        &mut self,
        file_line: usize,
        attrs: &Attrs,
        children: &[PmdBlock],
        fig_st: &PmdStyle,
    ) {
        // Common PMD figure pattern: image paragraph + optional caption paragraph
        if let [img_blk, cap_blk] = children {
            if let (
                PmdBlockKind::Paragraph(img_inlines),
                PmdBlockKind::Paragraph(cap_inlines),
            ) = (&img_blk.kind, &cap_blk.kind)
            {
                if let [PmdInline::Image { target, alt }] = img_inlines.as_slice() {
                    let cap_text = pmd_parser::text_of(cap_inlines);
                    if let Some(img_id) = self.load_image_asset(target, alt, Some(&cap_text)) {
                        let mut pf = ParaFmt {
                            image_id: img_id,
                            align: map_align(fig_st.text_align),
                            space_before: units_to_pt(fig_st.margin.top.unwrap_or(0)).clamp(4.0, 48.0),
                            space_after: units_to_pt(fig_st.margin.bottom.unwrap_or(0)).clamp(4.0, 48.0),
                            keep_lines: fig_st.break_inside_avoid,
                            ..ParaFmt::default()
                        };
                        self.apply_pending_break(&mut pf);
                        let pidx = self.doc.paras.len();
                        self.doc.paras.push(Para::new(
                            style_to_char_style(fig_st, self.fallback_font, false),
                            pf,
                        ));
                        self.record_line(file_line, pidx);
                        self.record_line(img_blk.line, pidx);
                        self.record_line(cap_blk.line, pidx);
                        self.register_id(attrs, pidx);
                        return;
                    }
                }
            }
        }

        // General fallback: render every child block inside the figure cascade
        let start_idx = self.doc.paras.len();
        self.read_blocks(children, false);
        if self.doc.paras.len() > start_idx {
            self.record_line(file_line, start_idx);
            self.register_id(attrs, start_idx);
        }
    }

    fn read_table(&mut self, table: &PmdTable<'_>, attrs: &Attrs, directive_line: usize) {
        let tbl_st = self.cascade.enter(Element {
            name: "table",
            id: attrs.id.as_deref(),
            classes: &attrs.classes,
        });
        let tbl_borders = map_borders(&tbl_st);
        let first_pidx = self.doc.paras.len();

        // Optional caption above
        if let Some(cap) = table.caption.filter(|c| c.above) {
            self.emit_table_caption(cap.line, cap.content);
        }

        let ncols = table.align.len().max(1);
        let spans = table.spans().ok().flatten();
        let tid = self.next_tbl_id;
        self.next_tbl_id = self.next_tbl_id.saturating_add(1);

        let avail_in = self.content_width_in();
        let target_w_in = match tbl_st.width {
            Size::Length(u) => units_to_in(u).clamp(1.0, avail_in),
            Size::Percent(scaled) => (avail_in * (scaled as f32 / 1_000_000.0)).clamp(1.0, avail_in),
            Size::Auto => avail_in,
        };
        let col_w = (target_w_in / ncols as f32).max(0.45);
        let mut row_specs: Vec<TableRowSpec> = Vec::new();
        let mut out_row_idx: u16 = 0;

        type TableSection<'t> = (&'t [TableRow], bool, Option<&'t [Vec<pmd_parser::Span>]>);
        let sections: [TableSection<'_>; 2] = [
            (table.head, true, spans.as_ref().map(|s| s.head.as_slice())),
            (table.rows, false, spans.as_ref().map(|s| s.rows.as_slice())),
        ];
        let total_rows = table.head.len() + table.rows.len();

        for (sec_rows, is_head, sec_spans) in sections {
            for (r_local, row) in sec_rows.iter().enumerate() {
                let tr_st = self.cascade.enter(Element {
                    name: "tr",
                    id: row.attrs.id.as_deref(),
                    classes: &row.attrs.classes,
                });
                let row_bg = tr_st.background;
                let mut cell_specs: Vec<TableCellSpec> = Vec::new();
                let mut out_col_idx: u16 = 0;
                let mut col_idx = 0usize;
                let row_first_pidx = self.doc.paras.len();

                while col_idx < ncols {
                    let cell_opt = row.cells.get(col_idx);
                    // Skip horizontally joined continuation cells (`<`) — already absorbed by `grid_span`
                    if cell_opt.is_some_and(|c| c.join == Some(Join::Before)) {
                        col_idx += 1;
                        continue;
                    }

                    let span_cols = sec_spans
                        .and_then(|rs| rs.get(r_local))
                        .and_then(|r| r.get(col_idx))
                        .map_or(1, |sp| {
                            if sp.columns > 0 {
                                sp.columns as usize
                            } else {
                                // Vertically joined (`^`) cell: consume any `<` directly to its right
                                let mut c = 1;
                                while col_idx + c < ncols
                                    && row
                                        .cells
                                        .get(col_idx + c)
                                        .is_some_and(|next| next.join == Some(Join::Before))
                                {
                                    c += 1;
                                }
                                c
                            }
                        })
                        .clamp(1, ncols - col_idx);

                    let is_above_join = cell_opt.is_some_and(|c| c.join == Some(Join::Above));
                    let is_hdr_cell = is_head || col_idx < table.header_columns;
                    let col_meta = table.columns.get(col_idx);
                    let col_classes: &[String] = col_meta.map_or(&[], |c| c.classes);
                    let col_align = match table.align.get(col_idx).copied().unwrap_or(PmdAlign::None) {
                        PmdAlign::Left => Some(TextAlign::Start),
                        PmdAlign::Center => Some(TextAlign::Center),
                        PmdAlign::Right => Some(TextAlign::End),
                        PmdAlign::None => {
                            if col_meta
                                .is_some_and(|c| matches!(c.kind, ColumnKind::Number { .. }))
                            {
                                Some(TextAlign::End)
                            } else {
                                None
                            }
                        }
                    };

                    let cell_st = self.cascade.enter_aligned(
                        Element {
                            name: if is_hdr_cell { "th" } else { "td" },
                            id: None,
                            classes: col_classes,
                        },
                        col_align,
                    );
                    let cs = style_to_char_style(&cell_st, self.fallback_font, false);
                    let mut pf = ParaFmt {
                        table_id: tid,
                        table_row: out_row_idx,
                        table_col: out_col_idx,
                        align: map_align(cell_st.text_align),
                        ..ParaFmt::default()
                    };
                    if out_row_idx == 0 && out_col_idx == 0 {
                        self.apply_pending_break(&mut pf);
                    }
                    let mut para = Para::new(cs, pf);

                    if !is_above_join {
                        if let Some(cell) = cell_opt {
                            // Format number columns using `number_marks` (LAYOUT.md section 7.3)
                            let formatted_num = if !is_head {
                                col_meta
                                    .and_then(|cm| cm.number(cell))
                                    .map(|raw| cell_st.number_marks.show(raw))
                            } else {
                                None
                            };
                            if let Some(display_num) = formatted_num {
                                push_styled_str(&mut para.text, &mut para.styles, &display_num, cs);
                            } else {
                                self.append_inlines(&cell.content, cs, &mut para);
                            }
                        }
                    }

                    let mut cb = map_borders(&cell_st);
                    // Apply table outer borders to perimeter cells
                    if out_row_idx == 0 && cb.top.is_none() {
                        cb.top = tbl_borders.top;
                    }
                    if out_row_idx as usize + 1 == total_rows && cb.bottom.is_none() {
                        cb.bottom = tbl_borders.bottom;
                    }
                    if col_idx == 0 && cb.left.is_none() {
                        cb.left = tbl_borders.left;
                    }
                    if col_idx + span_cols >= ncols && cb.right.is_none() {
                        cb.right = tbl_borders.right;
                    }
                    if is_above_join {
                        cb.top = None;
                    }
                    // Fallback subtle horizontal grid if style sets no borders at all
                    if cb.is_empty() && tbl_borders.is_empty() {
                        cb = CellBorders::all(BorderSpec {
                            width_pt: 0.5,
                            color: [204, 204, 204],
                        });
                        if is_above_join {
                            cb.top = None;
                        }
                    }

                    let pad_l = units_to_in(cell_st.padding.start).clamp(0.02, 0.5);
                    let pad_r = units_to_in(cell_st.padding.end).clamp(0.02, 0.5);
                    let pad_t = units_to_in(cell_st.padding.top).clamp(0.01, 0.3);
                    let pad_b = units_to_in(cell_st.padding.bottom).clamp(0.01, 0.3);

                    cell_specs.push(TableCellSpec {
                        width_in: col_w * span_cols as f32,
                        grid_span: span_cols as u16,
                        shading: cell_st.background.or(row_bg),
                        borders: cb,
                        pad_left_in: pad_l,
                        pad_right_in: pad_r,
                        pad_top_in: pad_t,
                        pad_bottom_in: pad_b,
                        ..TableCellSpec::default()
                    });

                    self.doc.paras.push(para);
                    self.cascade.leave();
                    out_col_idx = out_col_idx.saturating_add(1);
                    col_idx += span_cols;
                }

                if self.doc.paras.len() > row_first_pidx {
                    self.record_line(row.line, row_first_pidx);
                    self.register_id(&row.attrs, row_first_pidx);
                }

                row_specs.push(TableRowSpec {
                    cells: cell_specs,
                    is_header: is_head,
                    cant_split: true,
                    ..TableRowSpec::default()
                });
                out_row_idx = out_row_idx.saturating_add(1);
                self.cascade.leave();
            }
        }

        if !row_specs.is_empty() {
            self.doc.tables.push(DocTable {
                id: tid,
                grid_cols_in: vec![col_w; ncols],
                rows: row_specs,
                indent_in: 0.0,
            });
            self.record_line(directive_line, first_pidx);
            self.record_line(table.line, first_pidx);
            self.register_id(attrs, first_pidx);
        }

        // Optional caption below
        if let Some(cap) = table.caption.filter(|c| !c.above) {
            self.emit_table_caption(cap.line, cap.content);
        }

        if tbl_st.break_after == Break::Page {
            self.pending_page_break = true;
        }
        self.cascade.leave();
    }

    fn emit_table_caption(&mut self, line: usize, content: &[PmdInline]) {
        let cap_st = self.cascade.enter(Element {
            name: "caption",
            id: None,
            classes: &[],
        });
        let cs = style_to_char_style(&cap_st, self.fallback_font, false);
        let mut pf = ParaFmt::default();
        apply_block_style_to_para_fmt(&cap_st, &mut pf, 0.0);
        let mut para = Para::new(cs, pf);
        self.append_inlines(content, cs, &mut para);
        let pidx = self.doc.paras.len();
        self.doc.paras.push(para);
        self.record_line(line, pidx);
        self.cascade.leave();
    }

    fn append_inlines(&mut self, inlines: &[PmdInline], cur: CharStyle, para: &mut Para) {
        for inline in inlines {
            match inline {
                PmdInline::Text(text) => push_styled_str(&mut para.text, &mut para.styles, text, cur),
                PmdInline::Emph(children) => {
                    let st = self.cascade.enter(Element {
                        name: "em",
                        id: None,
                        classes: &[],
                    });
                    let mut next = style_to_char_style(&st, cur.font, true);
                    next.italic = true;
                    next.link = cur.link;
                    if next.highlight.is_none() {
                        next.highlight = cur.highlight;
                    }
                    self.append_inlines(children, next, para);
                    self.cascade.leave();
                }
                PmdInline::Strong(children) => {
                    let st = self.cascade.enter(Element {
                        name: "strong",
                        id: None,
                        classes: &[],
                    });
                    let mut next = style_to_char_style(&st, cur.font, true);
                    next.bold = true;
                    next.link = cur.link;
                    if next.highlight.is_none() {
                        next.highlight = cur.highlight;
                    }
                    self.append_inlines(children, next, para);
                    self.cascade.leave();
                }
                PmdInline::Code(code) => {
                    let st = self.cascade.enter(Element {
                        name: "code",
                        id: None,
                        classes: &[],
                    });
                    let mut next = style_to_char_style(&st, font_index("JetBrains Mono"), true);
                    if font_category(next.font) != FontCat::Mono {
                        next.font = font_index("JetBrains Mono");
                    }
                    next.link = cur.link;
                    if next.highlight.is_none() {
                        next.highlight = Some(CODE_BG);
                    }
                    push_styled_str(&mut para.text, &mut para.styles, code, next);
                    self.cascade.leave();
                }
                PmdInline::Link { target, content } => {
                    let st = self.cascade.enter(Element {
                        name: "a",
                        id: None,
                        classes: &[],
                    });
                    let lid = self.doc.add_link(target);
                    let mut next = style_to_char_style(&st, cur.font, true);
                    next.link = lid;
                    next.underline = true;
                    if next.color == [0, 0, 0] {
                        next.color = DEFAULT_LINK_COLOR;
                    }
                    if next.highlight.is_none() {
                        next.highlight = cur.highlight;
                    }
                    self.append_inlines(content, next, para);
                    self.cascade.leave();
                }
                PmdInline::Image { target, alt } => {
                    // Inline image mixed with text: if para is empty, attach directly; otherwise show alt text
                    if para.text.is_empty() && para.fmt.image_id == 0 && para.fmt.table_id == 0 {
                        if let Some(img_id) = self.load_image_asset(target, alt, None) {
                            para.fmt.image_id = img_id;
                            continue;
                        }
                    }
                    if !alt.is_empty() {
                        push_styled_str(&mut para.text, &mut para.styles, alt, cur);
                    }
                }
                PmdInline::Directive {
                    name,
                    attrs,
                    content,
                } => {
                    self.append_inline_directive(name, attrs, content, cur, para);
                }
                PmdInline::SoftBreak => {
                    para.text.push(' ');
                    para.styles.push(cur);
                }
                PmdInline::HardBreak => {
                    para.text.push('\n');
                    para.styles.push(cur);
                }
            }
        }
    }

    fn append_inline_directive(
        &mut self,
        name: &str,
        attrs: &Attrs,
        content: &[PmdInline],
        cur: CharStyle,
        para: &mut Para,
    ) {
        let pair = |key: &str| {
            attrs
                .pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };
        let st = self.cascade.enter(Element {
            name,
            id: attrs.id.as_deref(),
            classes: &attrs.classes,
        });
        let mut next = style_to_char_style(&st, cur.font, true);
        next.link = cur.link;
        if next.highlight.is_none() {
            next.highlight = cur.highlight;
        }

        match name {
            "field" => {
                let val = pair("name").and_then(|n| self.pmd.form_value(n)).unwrap_or("");
                next.underline = true;
                let shown = if val.is_empty() { "____________" } else { val };
                push_styled_str(&mut para.text, &mut para.styles, shown, next);
            }
            "check" => {
                let checked = pair("name")
                    .and_then(|n| self.pmd.form_value(n))
                    .is_some_and(|v| v == "yes");
                let glyph = if checked { "☑" } else { "☐" };
                push_styled_str(&mut para.text, &mut para.styles, glyph, next);
            }
            "choice" => {
                let selected = match (pair("name").and_then(|n| self.pmd.form_value(n)), pair("value")) {
                    (Some(chosen), Some(opt)) => chosen == opt,
                    _ => false,
                };
                let glyph = if selected { "◉" } else { "○" };
                push_styled_str(&mut para.text, &mut para.styles, glyph, next);
            }
            "page" => {
                if let Some(target_id) = pair("of") {
                    let lid = self.doc.add_link(&format!("#{target_id}"));
                    next.link = lid;
                    next.underline = true;
                    if next.color == [0, 0, 0] {
                        next.color = DEFAULT_LINK_COLOR;
                    }
                    push_styled_str(&mut para.text, &mut para.styles, &format!("[#{target_id}]"), next);
                }
            }
            "mark" => {
                if next.highlight.is_none() {
                    next.highlight = Some(DEFAULT_MARK_BG);
                }
                self.append_inlines(content, next, para);
            }
            _ => {
                self.append_inlines(content, next, para);
            }
        }
        self.cascade.leave();
    }

    fn load_image_asset(&mut self, target: &str, alt: &str, caption: Option<&str>) -> Option<u64> {
        let asset_id = target.strip_prefix("asset:")?;
        let asset = self.pmd.asset(asset_id)?;
        let raw = asset.bytes().ok()?;
        let img_st = self.cascade.enter(Element {
            name: "img",
            id: None,
            classes: &[],
        });

        let avail_in = self.content_width_in();
        let (png_bytes, nat_w, nat_h) = if asset.media_type == "image/svg+xml" {
            rasterize_svg_to_png(&raw)?
        } else {
            let dyn_img = image::load_from_memory(&raw).ok()?;
            let w = dyn_img.width().max(1);
            let h = dyn_img.height().max(1);
            let mut png = Vec::new();
            dyn_img
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .ok()?;
            (png, w, h)
        };

        // Per LAYOUT.md section 5: 1 px = 750 units = 1/96 in
        let intrinsic_w = nat_w as f32 / 96.0;
        let intrinsic_h = nat_h as f32 / 96.0;
        let aspect = intrinsic_h / intrinsic_w.max(0.01);

        let avail_units = (avail_in * UNITS_PER_IN).round() as Units;
        let styled_w = img_st.width.resolve(avail_units).map(units_to_in);
        let styled_h = img_st.height.resolve(avail_units).map(units_to_in);
        let (mut w_in, mut h_in) = match (styled_w, styled_h) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, w * aspect),
            (None, Some(h)) => (h / aspect.max(0.01), h),
            (None, None) => (intrinsic_w, intrinsic_h),
        };
        if w_in > avail_in {
            let scale = avail_in / w_in;
            w_in = avail_in;
            h_in *= scale;
        }
        w_in = w_in.clamp(0.25, avail_in);
        h_in = h_in.clamp(0.15, 9.5);

        self.cascade.leave();

        let id = self.next_img_id;
        self.next_img_id = self.next_img_id.saturating_add(1);
        let name = if alt.trim().is_empty() {
            asset_id.to_string()
        } else {
            alt.trim().to_string()
        };
        self.doc.images.push(DocImage {
            id,
            name,
            natural_size: [nat_w, nat_h],
            width_in: w_in,
            height_in: h_in,
            caption: caption.unwrap_or("").trim().to_string(),
            png_b64: base64_encode(&png_bytes),
            seamless: false,
        });
        Some(id)
    }

    fn read_comments(&mut self) {
        let pmd_comments = self.pmd.comment_list();
        if pmd_comments.is_empty() {
            return;
        }

        // First pass: create top-level comments and map PMD id -> index in doc.comments
        let mut id_to_idx: HashMap<&str, usize> = HashMap::new();
        let mut next_cid = 1u64;

        for c in &pmd_comments {
            if c.re.is_some() {
                continue;
            }
            let para = c
                .at_line()
                .and_then(|body_line| {
                    let file_line = self.pmd.body_line(body_line);
                    self.file_line_to_para.get(&file_line).copied()
                })
                .unwrap_or(0)
                .min(self.doc.paras.len().saturating_sub(1));

            let quote = c.quote.unwrap_or("").to_string();
            let (start, end) = if !quote.is_empty() {
                let ptxt = self.doc.paras.get(para).map_or_else(String::new, Para::string);
                if let Some(byte_pos) = ptxt.find(&quote) {
                    let ch_start = ptxt[..byte_pos].chars().count();
                    let ch_end = ch_start + quote.chars().count();
                    (ch_start, ch_end)
                } else {
                    (0, 0)
                }
            } else {
                (0, 0)
            };

            let text = blocks_plain_text(c.content);
            let idx = self.doc.comments.len();
            self.doc.comments.push(DocComment {
                id: next_cid,
                para,
                start,
                end,
                quote,
                author: c.by.unwrap_or("Author").to_string(),
                text,
                timestamp: c.date.unwrap_or("").to_string(),
                resolved: false,
                replies: Vec::new(),
                is_suggestion: false,
            });
            next_cid += 1;
            if let Some(id) = c.id {
                id_to_idx.insert(id, idx);
            }
        }

        // Second pass: attach replies to their parent comments
        for c in &pmd_comments {
            let Some(parent_id) = c.re else { continue };
            let reply_text = blocks_plain_text(c.content);
            let author = c.by.unwrap_or("Author").to_string();
            let date = c.date.unwrap_or("").to_string();
            if let Some(&idx) = id_to_idx.get(parent_id) {
                self.doc.comments[idx].replies.push((author, date, reply_text));
            }
        }
    }

    fn finish(mut self) -> Document {
        self.read_blocks(&self.pmd.body, false);
        self.cascade.leave(); // leave `body`
        if self.doc.paras.is_empty() {
            self.doc
                .paras
                .push(Para::new(CharStyle::default(), ParaFmt::default()));
        }
        self.read_comments();
        self.doc
    }
}

fn blocks_plain_text(blocks: &[PmdBlock]) -> String {
    let mut parts = Vec::new();
    for block in blocks {
        match &block.kind {
            PmdBlockKind::Heading { content, .. } | PmdBlockKind::Paragraph(content) => {
                let t = pmd_parser::text_of(content);
                if !t.is_empty() {
                    parts.push(t);
                }
            }
            PmdBlockKind::Code { text, .. } => parts.push(text.clone()),
            PmdBlockKind::Quote(ch) | PmdBlockKind::Directive { children: ch, .. } => {
                let t = blocks_plain_text(ch);
                if !t.is_empty() {
                    parts.push(t);
                }
            }
            PmdBlockKind::List { items, .. } => {
                for item in items {
                    let t = blocks_plain_text(item);
                    if !t.is_empty() {
                        parts.push(t);
                    }
                }
            }
            PmdBlockKind::Table { head, rows, .. } => {
                for row in head.iter().chain(rows) {
                    let line: Vec<String> = row
                        .cells
                        .iter()
                        .map(|c| pmd_parser::text_of(&c.content))
                        .collect();
                    parts.push(line.join(" | "));
                }
            }
            PmdBlockKind::Rule => parts.push("---".to_string()),
        }
    }
    parts.join("\n")
}

fn push_styled_str(text: &mut Vec<char>, styles: &mut Vec<CharStyle>, s: &str, st: CharStyle) {
    for c in s.chars() {
        text.push(c);
        styles.push(st);
    }
}

fn convert_pmd_to_doc(pmd: &PmdDocument<'_>) -> Document {
    let sheet = Stylesheet::new(pmd.style)
        .or_else(|_| Stylesheet::new(None))
        .unwrap_or_default();
    let reader = PmdReader::new(pmd, &sheet);
    reader.finish()
}

// ───────────────────────── Syllabary -> PMD Writer ─────────────────────────

#[derive(Clone)]
struct EmbeddedAsset {
    id: String,
    media_type: &'static str,
    bytes: Vec<u8>,
}

struct FontFaceDecl {
    family: String,
    asset_id: String,
    weight: u16,
    italic: bool,
}

#[derive(Default)]
struct FontNeeds {
    bold: bool,
    italic: bool,
    bold_italic: bool,
    mono: bool,
}

/// Checks whether raw font bytes are a single-face, static, non-color TrueType or OpenType font
/// acceptable to `LAYOUT.md` section 3.5 (`font/ttf` or `font/otf`, no `fvar`/`COLR`/`CBDT`/`sbix`/`SVG `,
/// and has `hhea`).
fn valid_pmd_font_media_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 12 {
        return None;
    }
    let media_type = match &bytes[0..4] {
        [0, 1, 0, 0] | b"true" => "font/ttf",
        b"OTTO" => "font/otf",
        _ => return None, // Rejects `ttcf` font collections and unknown binaries
    };
    let num_tables = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
    if num_tables == 0 || num_tables > 256 || 12 + num_tables * 16 > bytes.len() {
        return None;
    }
    let mut has_hhea = false;
    for i in 0..num_tables {
        let tag = &bytes[12 + i * 16..16 + i * 16];
        if matches!(tag, b"fvar" | b"COLR" | b"CBDT" | b"sbix" | b"SVG ") {
            return None;
        }
        if tag == b"hhea" {
            has_hhea = true;
        }
    }
    has_hhea.then_some(media_type)
}

/// Picks a static TTF/OTF font suitable for PMD embedding for `(font, bold, italic)`.
/// Falls back to Syllabary's bundled open-source fonts of the same category if the active
/// font is a TTC collection, variable font, or unavailable on the host OS.
fn load_pmd_font_bytes(font: u16, bold: bool, italic: bool) -> Option<(String, &'static str, Vec<u8>)> {
    let try_font = |fidx: u16| -> Option<(String, &'static str, Vec<u8>)> {
        let (raw, synth_b, synth_i) = crate::fonts::font_file_bytes(fidx, bold, italic)?;
        if (bold && synth_b) || (italic && synth_i) {
            return None;
        }
        let mt = valid_pmd_font_media_type(&raw)?;
        Some((font_name(fidx).to_string(), mt, (*raw).clone()))
    };

    if let Some(res) = try_font(font) {
        return Some(res);
    }
    let fallback_name = match font_category(font) {
        FontCat::Serif => "Source Serif 4",
        FontCat::Mono => "JetBrains Mono",
        FontCat::Script => "Lora",
        FontCat::Sans => "Inter",
    };
    let fallback_idx = font_index(fallback_name);
    if let Some(res) = try_font(fallback_idx) {
        return Some(res);
    }
    // Last-resort bundled face (regular)
    let (raw, _, _) = crate::fonts::font_file_bytes(fallback_idx, false, false)?;
    let mt = valid_pmd_font_media_type(&raw)?;
    Some((font_name(fallback_idx).to_string(), mt, (*raw).clone()))
}

fn sanitize_id(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        let lo = ch.to_ascii_lowercase();
        if lo.is_ascii_lowercase() || lo.is_ascii_digit() || matches!(lo, '.' | '_' | '-') {
            out.push(lo);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches(['-', '.', '_']).to_string();
    if trimmed.is_empty()
        || !trimmed
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        fallback.to_string()
    } else {
        trimmed
    }
}

fn is_valid_pmd_date(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < 10 {
        return false;
    }
    let ymd_ok = bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(u8::is_ascii_digit);
    if !ymd_ok {
        return false;
    }
    let year: u32 = s[0..4].parse().unwrap_or(0);
    let month: u32 = s[5..7].parse().unwrap_or(0);
    let day: u32 = s[8..10].parse().unwrap_or(0);
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if leap { 29 } else { 28 },
        _ => return false,
    };
    if day > max_day {
        return false;
    }
    if bytes.len() == 10 {
        return true;
    }
    // Optional time + timezone: `THH:MM:SSZ` or `THH:MM:SS+HH:MM`
    if bytes.len() >= 20 && bytes[10] == b'T' {
        let h: u32 = s[11..13].parse().unwrap_or(99);
        let m: u32 = s[14..16].parse().unwrap_or(99);
        let sec: u32 = s[17..19].parse().unwrap_or(99);
        if bytes[13] == b':' && bytes[16] == b':' && h < 24 && m < 60 && sec < 60 {
            let tz = &s[19..];
            if tz == "Z" {
                return true;
            }
            if tz.len() == 6 && matches!(tz.as_bytes()[0], b'+' | b'-') && tz.as_bytes()[3] == b':' {
                let th: u32 = tz[1..3].parse().unwrap_or(99);
                let tm: u32 = tz[4..6].parse().unwrap_or(99);
                return th < 24 && tm < 60;
            }
        }
    }
    false
}

fn has_url_scheme(target: &str) -> bool {
    let Some((scheme, rest)) = target.split_once(':') else {
        return false;
    };
    !rest.is_empty()
        && scheme.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

fn wrap_base64_76(b64: &str) -> String {
    let mut out = String::with_capacity(b64.len() + b64.len() / 76 + 1);
    for (i, chunk) in b64.as_bytes().chunks(76).enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if let Ok(s) = std::str::from_utf8(chunk) {
            out.push_str(s);
        }
    }
    out
}

#[derive(Clone, Copy, Default)]
struct EscapePlace {
    bracketed: bool,
    cell: bool,
    heading: bool,
}

fn directive_name_len(text: &str) -> usize {
    if !text.starts_with(|c: char| c.is_ascii_lowercase()) {
        return 0;
    }
    text.bytes()
        .take_while(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
        .count()
}

fn escape_pmd_text(out: &mut String, text: &str, place: EscapePlace, before_link: bool) {
    for (at, ch) in text.char_indices() {
        let rest = &text[at + ch.len_utf8()..];
        let needs_escape = match ch {
            '\\' | '`' | '*' => true,
            '[' => place.bracketed,
            ']' => place.bracketed || rest.starts_with('('),
            '|' => place.cell,
            '{' => place.heading,
            '!' => rest.is_empty() && before_link,
            ':' => {
                let n = directive_name_len(rest);
                let after = &rest[n..];
                n > 0 && (after.starts_with(['[', '{']) || (after.is_empty() && before_link))
            }
            _ => false,
        };
        if needs_escape {
            out.push('\\');
        }
        out.push(ch);
    }
}

fn guard_para_line_start(line: &str) -> String {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let numbered = (1..=9).contains(&digits)
        && (line[digits..].starts_with(". ") || &line[digits..] == ".");
    let first = (1..=6).contains(&hashes) && line[hashes..].starts_with(' ')
        || line.starts_with(['>', '|'])
        || line.starts_with("+ ")
        || line.starts_with("- ")
        || line == "-"
        || line == "---"
        || line.starts_with("::")
        || line.starts_with("%PMD:");
    if first {
        format!("\\{line}")
    } else if numbered {
        format!("{}\\{}", &line[..digits], &line[digits..])
    } else {
        line.to_string()
    }
}

fn format_code_span(text: &str, in_cell: bool) -> String {
    let body = if in_cell {
        text.replace('|', "\\|")
    } else {
        text.to_string()
    };
    let mut longest = 0usize;
    let mut run = 0usize;
    for ch in body.chars() {
        if ch == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let ticks = "`".repeat(longest + 1);
    let spaced = body.starts_with(' ') && body.ends_with(' ') && body.bytes().any(|b| b != b' ');
    let pad = if spaced || body.starts_with('`') || body.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{ticks}{pad}{body}{pad}{ticks}")
}

fn format_link_target(target: &str, in_cell: bool) -> String {
    let mut out = String::with_capacity(target.len());
    for ch in target.chars() {
        match ch {
            ' ' => out.push_str("%20"),
            '\t' | '\n' | '\r' => {}
            '\\' | '(' | ')' => {
                out.push('\\');
                out.push(ch);
            }
            '|' if in_cell => {
                out.push('\\');
                out.push('|');
            }
            c => out.push(c),
        }
    }
    out
}

fn rgb_hex(c: [u8; 3]) -> String {
    format!("{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn quote_attr_value(val: &str) -> String {
    let bare = !val.is_empty() && !val.contains([' ', '"', '{', '}', '\\', '\n', '\r']);
    if bare {
        val.to_string()
    } else {
        let escaped = val
            .replace('\r', "")
            .replace('\n', " ")
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        format!("\"{escaped}\"")
    }
}

fn hf_template_to_pmd_content(template: &str, has_title_meta: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut rest = template;
    while !rest.is_empty() {
        let next_tok = [
            ("{page}", "counter(page)"),
            ("{pages}", "counter(pages)"),
            ("{title}", "meta(title)"),
        ]
        .into_iter()
        .filter_map(|(tok, rep)| {
            if tok == "{title}" && !has_title_meta {
                return None;
            }
            rest.find(tok).map(|pos| (pos, tok.len(), rep))
        })
        .min_by_key(|&(pos, _, _)| pos);

        match next_tok {
            Some((pos, len, rep)) => {
                if pos > 0 {
                    let lit = rest[..pos]
                        .replace(['"', '\\', '\n', '\r'], " ");
                    if !lit.is_empty() {
                        parts.push(format!("\"{lit}\""));
                    }
                }
                parts.push(rep.to_string());
                rest = &rest[pos + len..];
            }
            None => {
                let lit = rest.replace(['"', '\\', '\n', '\r'], " ");
                if !lit.is_empty() {
                    parts.push(format!("\"{lit}\""));
                }
                break;
            }
        }
    }
    if parts.is_empty() {
        "none".to_string()
    } else {
        parts.join(" ")
    }
}

struct PmdWriter<'a> {
    doc: &'a Document,
    body_font: u16,
    body_size_pt: f32,
    body_line_height: f32,
    needs: FontNeeds,
    assets: Vec<EmbeddedAsset>,
    used_asset_ids: BTreeSet<String>,
    used_body_ids: BTreeSet<String>,
    para_bookmarks: HashMap<usize, String>,
    /// 1-based body line where each paragraph's block begins (for `%PMD:comments`).
    para_to_body_line: HashMap<usize, usize>,
    /// Dynamic CSS classes generated for inline text colors (`c-rrggbb`), highlights (`bg-rrggbb`), underline (`ul`).
    color_classes: BTreeSet<[u8; 3]>,
    bg_classes: BTreeSet<[u8; 3]>,
    uses_underline_class: bool,
    uses_note_directive: bool,
    uses_figure_directive: bool,
    uses_table: bool,
    uses_blockquote: bool,
    uses_links: bool,
    has_title_meta: bool,
}

impl<'a> PmdWriter<'a> {
    fn new(doc: &'a Document) -> Self {
        let mut font_counts: HashMap<u16, usize> = HashMap::new();
        let mut all_font_counts: HashMap<u16, usize> = HashMap::new();
        let mut size_counts: HashMap<u32, usize> = HashMap::new();
        let mut lh_sum = 0.0_f32;
        let mut lh_n = 0usize;
        for p in &doc.paras {
            if p.fmt.style == 0 && p.fmt.table_id == 0 && p.fmt.image_id == 0 && !p.text.is_empty() {
                for s in &p.styles {
                    *all_font_counts.entry(s.font).or_insert(0) += 1;
                    *size_counts.entry((s.size * 10.0).round() as u32).or_insert(0) += 1;
                    if font_category(s.font) != FontCat::Mono {
                        *font_counts.entry(s.font).or_insert(0) += 1;
                    }
                }
                if p.fmt.line_spacing >= 1.0 {
                    lh_sum += p.fmt.line_spacing;
                    lh_n += 1;
                }
            }
        }
        let body_font = font_counts
            .into_iter()
            .max_by_key(|&(_, c)| c)
            .or_else(|| all_font_counts.into_iter().max_by_key(|&(_, c)| c))
            .map_or(DEFAULT_FONT, |(f, _)| f);
        let body_is_mono = font_category(body_font) == FontCat::Mono;
        let body_size_pt = size_counts
            .into_iter()
            .max_by_key(|&(_, c)| c)
            .map_or(11.0, |(s, _)| (s as f32 / 10.0).clamp(8.0, 24.0));
        let body_line_height = if lh_n > 0 {
            (lh_sum / lh_n as f32).clamp(1.15, 2.2)
        } else {
            1.4
        };

        // Pre-allocate unique sanitized bookmark ids per emittable paragraph
        let styles = named_styles();
        let mut used_body_ids = BTreeSet::new();
        let mut para_bookmarks = HashMap::new();
        for (name, p_idx) in &doc.bookmarks {
            let Some(p) = doc.paras.get(*p_idx) else {
                continue;
            };
            let sname = styles.get(p.fmt.style).map_or("Default Text", |s| s.name);
            let can_hold_id = p.fmt.table_id > 0
                || p.fmt.image_id > 0
                || matches!(sname, "Title" | "Heading 1" | "Subtitle" | "Heading 2" | "Heading 3")
                || (!p.fmt.hr && !is_code_para(p, sname, body_is_mono) && !p.string().trim().is_empty());
            if !can_hold_id {
                continue;
            }
            let base = sanitize_id(name, "sec");
            let mut id = base.clone();
            let mut n = 2usize;
            while !used_body_ids.insert(id.clone()) {
                id = format!("{base}-{n}");
                n += 1;
            }
            para_bookmarks.entry(*p_idx).or_insert(id);
        }

        Self {
            doc,
            body_font,
            body_size_pt,
            body_line_height,
            needs: FontNeeds::default(),
            assets: Vec::new(),
            used_asset_ids: BTreeSet::new(),
            used_body_ids,
            para_bookmarks,
            para_to_body_line: HashMap::new(),
            color_classes: BTreeSet::new(),
            bg_classes: BTreeSet::new(),
            uses_underline_class: false,
            uses_note_directive: false,
            uses_figure_directive: false,
            uses_table: false,
            uses_blockquote: false,
            uses_links: false,
            has_title_meta: false,
        }
    }

    fn alloc_asset_id(&mut self, hint: &str) -> String {
        let base = sanitize_id(hint, "asset");
        let mut id = base.clone();
        let mut n = 2usize;
        while !self.used_asset_ids.insert(id.clone()) {
            id = format!("{base}-{n}");
            n += 1;
        }
        id
    }

    fn embed_image(&mut self, img: &DocImage) -> Option<String> {
        let bytes = base64_decode(&img.png_b64)?;
        if bytes.is_empty() {
            return None;
        }
        let media_type = match bytes.as_slice() {
            [0xFF, 0xD8, 0xFF, ..] => "image/jpeg",
            _ => "image/png",
        };
        let hint = if img.name.trim().is_empty() {
            format!("image-{}", img.id)
        } else {
            img.name
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or("image")
                .rsplit_once('.')
                .map_or(img.name.as_str(), |(stem, _)| stem)
                .to_string()
        };
        let id = self.alloc_asset_id(&hint);
        self.assets.push(EmbeddedAsset {
            id: id.clone(),
            media_type,
            bytes,
        });
        Some(id)
    }

    fn emit_inlines(
        &mut self,
        p: &Para,
        style_bold: bool,
        style_italic: bool,
        place: EscapePlace,
    ) -> String {
        let mut out = String::new();
        let body_is_mono = font_category(self.body_font) == FontCat::Mono;
        let runs = p.runs();
        for (k, (a, b, s)) in runs.iter().enumerate() {
            let raw: String = p.text[*a..*b].iter().collect();
            let mono = !body_is_mono && font_category(s.font) == FontCat::Mono;
            let next_is_link = runs.get(k + 1).is_some_and(|(_, _, ns)| ns.link > 0);
            let mut parts: Vec<String> = Vec::new();
            let lines: Vec<&str> = raw.split('\n').collect();
            for (li, line) in lines.iter().enumerate() {
                if li > 0 {
                    if place.cell {
                        parts.push(" ".to_string());
                    } else {
                        parts.push("\\\n".to_string());
                    }
                }
                if line.is_empty() {
                    continue;
                }
                let cleaned = line.replace('\r', "").replace('\t', " ");
                if mono {
                    self.needs.mono = true;
                    let mut seg = format_code_span(&cleaned, place.cell);
                    if let Some(target) = self.resolve_valid_link_target(s.link) {
                        self.uses_links = true;
                        let esc_target = format_link_target(&target, place.cell);
                        seg = format!("[{seg}]({esc_target})");
                    }
                    parts.push(seg);
                    continue;
                }
                let lead: String = cleaned.chars().take_while(|c| *c == ' ').collect();
                let trail: String = cleaned.chars().rev().take_while(|c| *c == ' ').collect();
                let core = cleaned.trim_matches(' ');
                if core.is_empty() {
                    parts.push(cleaned);
                    continue;
                }

                let eff_bold = s.bold || style_bold;
                let eff_italic = s.italic || style_italic;
                match (eff_bold, eff_italic) {
                    (true, true) => self.needs.bold_italic = true,
                    (true, false) => self.needs.bold = true,
                    (false, true) => self.needs.italic = true,
                    (false, false) => {}
                }

                let link_target = self.resolve_valid_link_target(s.link);
                let inner_place = EscapePlace {
                    bracketed: place.bracketed
                        || link_target.is_some()
                        || s.highlight.is_some()
                        || s.color != [0, 0, 0]
                        || (s.underline && link_target.is_none()),
                    ..place
                };
                let mut seg = String::new();
                escape_pmd_text(
                    &mut seg,
                    core,
                    inner_place,
                    li + 1 == lines.len() && next_is_link && trail.is_empty(),
                );

                // Emphasis: PMD 0.1 uses `*` and `**` only (never `_`)
                if s.italic && !style_italic && s.bold && !style_bold {
                    seg = format!("***{seg}***");
                } else if s.italic && !style_italic {
                    seg = format!("*{seg}*");
                } else if s.bold && !style_bold {
                    seg = format!("**{seg}**");
                }

                // Inline highlight via `:mark[...]`
                if let Some(bg) = s.highlight {
                    if bg == DEFAULT_MARK_BG {
                        seg = format!(":mark[{seg}]");
                    } else {
                        self.bg_classes.insert(bg);
                        seg = format!(":mark[{seg}]{{.bg-{}}}", rgb_hex(bg));
                    }
                }

                // Custom text color or non-link underline via `:span[...]{.c-...}`
                let mut span_classes = Vec::new();
                if s.color != [0, 0, 0] && link_target.is_none() {
                    self.color_classes.insert(s.color);
                    span_classes.push(format!(".c-{}", rgb_hex(s.color)));
                }
                if s.underline && link_target.is_none() {
                    self.uses_underline_class = true;
                    span_classes.push(".ul".to_string());
                }
                if !span_classes.is_empty() {
                    seg = format!(":span[{seg}]{{{}}}", span_classes.join(" "));
                }

                if let Some(target) = link_target {
                    self.uses_links = true;
                    let esc_target = format_link_target(&target, place.cell);
                    seg = format!("[{seg}]({esc_target})");
                }

                parts.push(format!("{lead}{seg}{trail}"));
            }
            out.push_str(&parts.concat());
        }
        out
    }

    fn resolve_valid_link_target(&self, link_id: u16) -> Option<String> {
        let raw = self.doc.link_url(link_id)?.trim();
        if raw.is_empty() {
            return None;
        }
        if let Some(anchor) = raw.strip_prefix('#') {
            let clean = sanitize_id(anchor, "");
            if !clean.is_empty() && self.used_body_ids.contains(&clean) {
                return Some(format!("#{clean}"));
            }
            return None;
        }
        if has_url_scheme(raw) {
            return Some(raw.to_string());
        }
        if raw.starts_with("www.") {
            return Some(format!("https://{raw}"));
        }
        None
    }

    fn build_meta(&mut self) -> Vec<(String, String)> {
        let mut entries: Vec<(String, String)> = Vec::new();
        let clean_line = |s: &str| {
            s.replace(['\r', '\n'], " ")
                .trim()
                .to_string()
        };

        let mut title = clean_line(&self.doc.info.title);
        if title.is_empty() {
            let styles = named_styles();
            if let Some(h) = self.doc.paras.iter().find(|p| {
                let sname = styles.get(p.fmt.style).map_or("", |s| s.name);
                matches!(sname, "Title" | "Heading 1") && !p.string().trim().is_empty()
            }) {
                title = clean_line(&h.string());
            }
        }
        if !title.is_empty() {
            self.has_title_meta = true;
            entries.push(("title".to_string(), title));
        }

        for author in self.doc.info.author.split([',', ';']) {
            let a = clean_line(author);
            if !a.is_empty() {
                entries.push(("author".to_string(), a));
            }
        }

        let subject = clean_line(&self.doc.info.subject);
        if !subject.is_empty() {
            entries.push(("subject".to_string(), subject));
        }

        for kw in self.doc.info.keywords.split([',', ';']) {
            let k = clean_line(kw);
            if !k.is_empty() {
                entries.push(("keyword".to_string(), k));
            }
        }

        // Preserve valid `date` / `lang` / custom meta entries stored in `info.notes`
        let mut has_date = false;
        let mut has_lang = false;
        for line in self.doc.info.notes.lines() {
            let Some((raw_k, raw_v)) = line.split_once(':') else {
                continue;
            };
            let key = raw_k.trim();
            let val = clean_line(raw_v);
            if val.is_empty()
                || key.is_empty()
                || !key.as_bytes()[0].is_ascii_lowercase()
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                continue;
            }
            match key {
                "title" | "author" | "subject" | "keyword" => {}
                "date" if !has_date && is_valid_pmd_date(&val) => {
                    has_date = true;
                    entries.push(("date".to_string(), val));
                }
                "lang" if !has_lang && pmd_parser::is_language_tag(&val) => {
                    has_lang = true;
                    entries.push(("lang".to_string(), val));
                }
                "date" | "lang" => {}
                other => entries.push((other.to_string(), val)),
            }
        }

        entries
    }

    fn build_body(&mut self) -> String {
        let styles = named_styles();
        let mut body_lines: Vec<String> = Vec::new();
        let mut pi = 0usize;

        let push_blank = |lines: &mut Vec<String>| {
            if !lines.is_empty() && !lines.last().is_some_and(String::is_empty) {
                lines.push(String::new());
            }
        };

        while pi < self.doc.paras.len() {
            let p = &self.doc.paras[pi];

            // Explicit page break before block
            if p.fmt.page_break_before && !body_lines.is_empty() {
                push_blank(&mut body_lines);
                body_lines.push(":: page-break".to_string());
                body_lines.push(String::new());
            }

            // 1. Table block
            if p.fmt.table_id > 0 {
                self.uses_table = true;
                let tid = p.fmt.table_id;
                let mut end = pi + 1;
                while end < self.doc.paras.len() && self.doc.paras[end].fmt.table_id == tid {
                    end += 1;
                }
                push_blank(&mut body_lines);
                let start_line = body_lines.len() + 1;
                for idx in pi..end {
                    self.para_to_body_line.insert(idx, start_line);
                }
                self.emit_table(tid, pi, end, &mut body_lines);
                pi = end;
                continue;
            }

            // 2. Horizontal rule
            if p.fmt.hr && p.text.is_empty() {
                push_blank(&mut body_lines);
                self.para_to_body_line.insert(pi, body_lines.len() + 1);
                body_lines.push("---".to_string());
                pi += 1;
                continue;
            }

            // 3. Image block
            if p.fmt.image_id > 0 {
                if let Some(img) = self.doc.image(p.fmt.image_id) {
                    if let Some(asset_id) = self.embed_image(img) {
                        push_blank(&mut body_lines);
                        let start_line = body_lines.len() + 1;
                        self.para_to_body_line.insert(pi, start_line);
                        let alt_raw = if img.name.trim().is_empty() {
                            "Image"
                        } else {
                            img.name.trim()
                        };
                        let mut alt_esc = String::new();
                        escape_pmd_text(
                            &mut alt_esc,
                            alt_raw,
                            EscapePlace {
                                bracketed: true,
                                ..EscapePlace::default()
                            },
                            false,
                        );
                        let img_line = format!("![{alt_esc}](asset:{asset_id})");
                        let fig_id = self.para_bookmarks.get(&pi).cloned();
                        if !img.caption.trim().is_empty() || fig_id.is_some() {
                            self.uses_figure_directive = true;
                            if let Some(id) = fig_id {
                                body_lines.push(format!("::: figure {{#{id}}}"));
                            } else {
                                body_lines.push("::: figure".to_string());
                            }
                            body_lines.push(img_line);
                            if !img.caption.trim().is_empty() {
                                body_lines.push(String::new());
                                let mut cap_esc = String::new();
                                escape_pmd_text(
                                    &mut cap_esc,
                                    img.caption.trim(),
                                    EscapePlace::default(),
                                    false,
                                );
                                body_lines.push(guard_para_line_start(&cap_esc));
                            }
                            body_lines.push(":::".to_string());
                        } else {
                            body_lines.push(img_line);
                        }
                        pi += 1;
                        continue;
                    }
                }
            }

            let sname = styles.get(p.fmt.style).map_or("Default Text", |s| s.name);

            // 4. Fenced code block (consecutive Code-styled paragraphs)
            let body_is_mono = font_category(self.body_font) == FontCat::Mono;
            if is_code_para(p, sname, body_is_mono) {
                self.needs.mono = true;
                let mut code_lines = Vec::new();
                let start_pi = pi;
                while pi < self.doc.paras.len() {
                    let q = &self.doc.paras[pi];
                    let qn = styles.get(q.fmt.style).map_or("", |s| s.name);
                    if !is_code_para(q, qn, body_is_mono) || q.fmt.table_id > 0 || (pi > start_pi && q.fmt.page_break_before) {
                        break;
                    }
                    code_lines.push(q.string().replace('\r', ""));
                    pi += 1;
                }
                push_blank(&mut body_lines);
                let start_line = body_lines.len() + 1;
                for idx in start_pi..pi {
                    self.para_to_body_line.insert(idx, start_line);
                }
                let longest_ticks = code_lines
                    .iter()
                    .map(|l| {
                        let t = l.trim_end();
                        if !t.is_empty() && t.bytes().all(|b| b == b'`') {
                            t.len()
                        } else {
                            0
                        }
                    })
                    .max()
                    .unwrap_or(0);
                let fence = "`".repeat(3.max(longest_ticks + 1));
                body_lines.push(fence.clone());
                for line in code_lines {
                    if line.trim_start_matches('\\').starts_with("%PMD:") {
                        body_lines.push(format!("\\{line}"));
                    } else {
                        body_lines.push(line);
                    }
                }
                body_lines.push(fence);
                continue;
            }

            // 5. List run (bulleted, checklist, or ordered)
            if p.fmt.list != ListKind::None {
                push_blank(&mut body_lines);
                let list_end = self.emit_list_run(pi, &mut body_lines);
                pi = list_end;
                continue;
            }

            // 6. Blockquote run
            if sname == "Quote" {
                self.uses_blockquote = true;
                push_blank(&mut body_lines);
                let start_pi = pi;
                let quote_start_line = body_lines.len() + 1;
                while pi < self.doc.paras.len() {
                    let q = &self.doc.paras[pi];
                    let qn = styles.get(q.fmt.style).map_or("", |s| s.name);
                    if qn != "Quote" || q.fmt.table_id > 0 || q.fmt.list != ListKind::None {
                        break;
                    }
                    if pi > start_pi && q.fmt.page_break_before {
                        break;
                    }
                    self.para_to_body_line.insert(pi, body_lines.len() + 1);
                    let txt = self.emit_inlines(q, false, true, EscapePlace::default());
                    if pi > start_pi {
                        body_lines.push(">".to_string());
                    }
                    if txt.is_empty() {
                        body_lines.push(">".to_string());
                    } else {
                        for l in txt.split('\n') {
                            body_lines.push(format!("> {}", guard_para_line_start(l)));
                        }
                    }
                    pi += 1;
                }
                let _ = quote_start_line;
                continue;
            }

            // 7. Heading
            let heading_level = match sname {
                "Title" | "Heading 1" => Some(1usize),
                "Subtitle" | "Heading 2" => Some(2usize),
                "Heading 3" => Some(3usize),
                _ => None,
            };
            if let Some(level) = heading_level {
                self.needs.bold = true;
                push_blank(&mut body_lines);
                self.para_to_body_line.insert(pi, body_lines.len() + 1);
                let txt = self.emit_inlines(
                    p,
                    true,
                    level == 3,
                    EscapePlace {
                        heading: true,
                        ..EscapePlace::default()
                    },
                );
                let single_line = txt.replace("\\\n", " ").replace('\n', " ");
                let mut line = format!("{} {}", "#".repeat(level), single_line.trim());
                if let Some(id) = self.para_bookmarks.get(&pi) {
                    line.push_str(&format!(" {{#{id}}}"));
                }
                body_lines.push(line);
                pi += 1;
                continue;
            }

            // 8. Shaded/bordered callout paragraph -> `::: note`
            if p.fmt.shading.is_some() && p.fmt.pborders.left.is_some() && !p.text.is_empty() {
                self.uses_note_directive = true;
                push_blank(&mut body_lines);
                if let Some(id) = self.para_bookmarks.get(&pi) {
                    body_lines.push(format!("::: note {{#{id}}}"));
                } else {
                    body_lines.push("::: note".to_string());
                }
                self.para_to_body_line.insert(pi, body_lines.len() + 1);
                let txt = self.emit_inlines(p, false, false, EscapePlace::default());
                for l in txt.split('\n') {
                    body_lines.push(guard_para_line_start(l));
                }
                body_lines.push(":::".to_string());
                pi += 1;
                continue;
            }

            // 9. Normal paragraph
            let mut txt = self.emit_inlines(p, false, false, EscapePlace::default());
            if txt.trim().is_empty() {
                pi += 1;
                continue;
            }
            if let Some(id) = self.para_bookmarks.get(&pi) {
                txt = format!(":span{{#{id}}}{txt}");
            }
            push_blank(&mut body_lines);
            self.para_to_body_line.insert(pi, body_lines.len() + 1);
            for l in txt.split('\n') {
                body_lines.push(guard_para_line_start(l));
            }
            pi += 1;
        }

        // Trim trailing blank lines
        while body_lines.last().is_some_and(String::is_empty) {
            body_lines.pop();
        }
        body_lines.join("\n")
    }

    fn emit_list_run(&mut self, start_pi: usize, body_lines: &mut Vec<String>) -> usize {
        let mut pi = start_pi;
        let mut counters: [u64; 8] = [0; 8];
        let mut marker_widths: [usize; 8] = [0; 8];
        let mut prev_level: Option<usize> = None;
        let mut root_is_ordered: Option<bool> = None;

        while pi < self.doc.paras.len() {
            let p = &self.doc.paras[pi];
            if p.fmt.list == ListKind::None
                || p.fmt.table_id > 0
                || p.fmt.image_id > 0
                || (pi > start_pi && p.fmt.page_break_before)
            {
                break;
            }
            let raw_level = (p.fmt.indent as usize).min(4);
            // PMD requires every nested level to have an active parent item; never jump > 1 level.
            let level = match prev_level {
                None => 0,
                Some(prev) => raw_level.min(prev + 1),
            };
            let is_ordered = p.fmt.list == ListKind::Number;

            // Separate distinct root list types (e.g. ordered followed by bulleted) with a blank line
            if level == 0 {
                if let Some(prev_ord) = root_is_ordered {
                    if prev_ord != is_ordered {
                        body_lines.push(String::new());
                        counters = [0; 8];
                    }
                }
                root_is_ordered = Some(is_ordered);
            }

            match prev_level {
                Some(prev) if level > prev => {
                    for c in &mut counters[level..] {
                        *c = 0;
                    }
                }
                Some(prev) if level < prev => {
                    for c in &mut counters[level + 1..] {
                        *c = 0;
                    }
                }
                _ => {}
            }

            // Exact indentation required by SPEC.md section 3.1: sum of active ancestor marker widths
            // (`- ` = 2 spaces, `1. ` = 3 spaces, `10. ` = 4 spaces).
            let indent_spaces: usize = marker_widths[..level].iter().sum();
            let indent_str = " ".repeat(indent_spaces);
            let marker = match p.fmt.list {
                ListKind::Number => {
                    counters[level] += 1;
                    format!("{}. ", counters[level])
                }
                ListKind::Bullet | ListKind::Checklist => "- ".to_string(),
                ListKind::None => unreachable!(),
            };
            marker_widths[level] = marker.len();
            let cont_indent = " ".repeat(indent_spaces + marker.len());

            self.para_to_body_line.insert(pi, body_lines.len() + 1);
            let mut txt = self.emit_inlines(p, false, false, EscapePlace::default());
            if p.fmt.list == ListKind::Checklist {
                let box_ch = if p.fmt.checked { "☑ " } else { "☐ " };
                txt = format!("{box_ch}{txt}");
            }
            if txt.is_empty() {
                body_lines.push(format!("{indent_str}{}", marker.trim_end()));
            } else {
                for (li, l) in txt.split('\n').enumerate() {
                    if li == 0 {
                        body_lines.push(format!("{indent_str}{marker}{l}"));
                    } else {
                        body_lines.push(format!("{cont_indent}{l}"));
                    }
                }
            }
            prev_level = Some(level);
            pi += 1;
        }
        pi
    }

    fn emit_table(&mut self, tid: u32, start_pi: usize, end_pi: usize, body_lines: &mut Vec<String>) {
        let tbl_opt = self.doc.table(tid);
        let nrows = tbl_opt
            .map_or_else(
                || {
                    self.doc.paras[start_pi..end_pi]
                        .iter()
                        .map(|p| p.fmt.table_row as usize + 1)
                        .max()
                        .unwrap_or(1)
                },
                |t| t.rows.len(),
            )
            .max(1);

        let ncols = tbl_opt
            .map_or_else(
                || {
                    self.doc.paras[start_pi..end_pi]
                        .iter()
                        .map(|p| p.fmt.table_col as usize + 1)
                        .max()
                        .unwrap_or(1)
                },
                |t| {
                    let from_grid = t.grid_cols_in.len();
                    let from_rows = t
                        .rows
                        .iter()
                        .map(|r| r.cells.iter().map(|c| c.grid_span.max(1) as usize).sum::<usize>())
                        .max()
                        .unwrap_or(1);
                    from_grid.max(from_rows)
                },
            )
            .max(1);

        let has_spans = tbl_opt.is_some_and(|t| {
            t.rows
                .iter()
                .any(|r| r.cells.iter().any(|c| c.grid_span > 1))
        });

        let tbl_id = self.para_bookmarks.get(&start_pi).cloned();
        let wrap_directive = has_spans || tbl_id.is_some();

        let header_rows = tbl_opt.map_or(1, |t| {
            let leading = t.rows.iter().take_while(|r| r.is_header).count();
            leading.max(1).min(nrows)
        });

        if wrap_directive {
            if let Some(id) = tbl_id {
                body_lines.push(format!("::: table {{#{id}}}"));
            } else {
                body_lines.push("::: table".to_string());
            }
        }

        // Determine column alignments from first body row (or header row if single-row table)
        let align_row = if nrows > header_rows { header_rows } else { 0 };
        let mut aligns = vec![PmdAlign::Left; ncols];
        for (c_idx, slot) in aligns.iter_mut().enumerate() {
            if let Some(cp) = self.doc.paras[start_pi..end_pi]
                .iter()
                .find(|p| p.fmt.table_row as usize == align_row && p.fmt.table_col as usize == c_idx)
            {
                *slot = match cp.fmt.align {
                    Align::Center => PmdAlign::Center,
                    Align::Right => PmdAlign::Right,
                    Align::Left | Align::Justify => PmdAlign::Left,
                };
            }
        }

        for r in 0..nrows {
            let is_head = r < header_rows;
            if is_head {
                self.needs.bold = true;
            }
            let row_spec = tbl_opt.and_then(|t| t.rows.get(r));
            let cell_count = row_spec.map_or(ncols, |rs| rs.cells.len());
            let mut rendered_cells: Vec<String> = Vec::with_capacity(ncols);
            let row_id = if r > 0 {
                (start_pi..end_pi)
                    .find(|&idx| self.doc.paras[idx].fmt.table_row as usize == r)
                    .and_then(|idx| self.para_bookmarks.get(&idx).cloned())
            } else {
                None
            };

            for c in 0..cell_count {
                let cell_paras: Vec<&Para> = self.doc.paras[start_pi..end_pi]
                    .iter()
                    .filter(|p| p.fmt.table_row as usize == r && p.fmt.table_col as usize == c)
                    .collect();
                let mut cell_parts = Vec::new();
                for cp in cell_paras {
                    let s = self.emit_inlines(
                        cp,
                        is_head,
                        false,
                        EscapePlace {
                            cell: true,
                            ..EscapePlace::default()
                        },
                    );
                    if !s.is_empty() {
                        cell_parts.push(s);
                    }
                }
                let mut text = cell_parts.join(" ").replace('\n', " ");
                if wrap_directive && matches!(text.trim(), "<" | "^") {
                    text = format!("\\{}", text.trim());
                }
                rendered_cells.push(text);
                let span = row_spec
                    .and_then(|rs| rs.cells.get(c))
                    .map_or(1, |cs| cs.grid_span.max(1) as usize);
                for _ in 1..span {
                    if rendered_cells.len() < ncols {
                        rendered_cells.push(if wrap_directive {
                            "<".to_string()
                        } else {
                            String::new()
                        });
                    }
                }
            }
            while rendered_cells.len() < ncols {
                rendered_cells.push(String::new());
            }
            rendered_cells.truncate(ncols);

            let mut row_line = String::from("|");
            for cell in rendered_cells {
                row_line.push(' ');
                row_line.push_str(&cell);
                row_line.push_str(" |");
            }
            if let Some(id) = row_id {
                row_line.push_str(&format!(" {{#{id}}}"));
            }
            body_lines.push(row_line);

            if r + 1 == header_rows {
                let marks: Vec<&str> = aligns
                    .iter()
                    .map(|a| match a {
                        PmdAlign::Left => ":--",
                        PmdAlign::Center => ":-:",
                        PmdAlign::Right => "--:",
                        PmdAlign::None => "---",
                    })
                    .collect();
                body_lines.push(format!("|{}|", marks.join("|")));
            }
        }

        if wrap_directive {
            body_lines.push(":::".to_string());
        }
    }

    fn build_style(&mut self) -> String {
        let mut style = String::new();
        let mut faces: Vec<FontFaceDecl> = Vec::new();
        let mut primary_family = String::new();
        let mut mono_family = String::new();

        // Embed static TrueType/OpenType faces needed by the document
        let body_variants = [
            (false, false, 400u16, "regular", true),
            (false, true, 400u16, "italic", self.needs.italic),
            (true, false, 700u16, "bold", self.needs.bold),
            (true, true, 700u16, "bold-italic", self.needs.bold_italic),
        ];
        for (bold, italic, weight, suffix, needed) in body_variants {
            if !needed {
                continue;
            }
            if let Some((fam, mt, bytes)) = load_pmd_font_bytes(self.body_font, bold, italic) {
                if primary_family.is_empty() {
                    primary_family = fam;
                }
                let asset_id = self.alloc_asset_id(&format!("font-{suffix}"));
                faces.push(FontFaceDecl {
                    family: primary_family.clone(),
                    asset_id: asset_id.clone(),
                    weight,
                    italic,
                });
                self.assets.push(EmbeddedAsset {
                    id: asset_id,
                    media_type: mt,
                    bytes,
                });
            }
        }
        if self.needs.mono {
            let mono_idx = font_index("JetBrains Mono");
            if let Some((fam, mt, bytes)) = load_pmd_font_bytes(mono_idx, false, false) {
                mono_family = fam;
                let asset_id = self.alloc_asset_id("mono-regular");
                faces.push(FontFaceDecl {
                    family: mono_family.clone(),
                    asset_id: asset_id.clone(),
                    weight: 400,
                    italic: false,
                });
                self.assets.push(EmbeddedAsset {
                    id: asset_id,
                    media_type: mt,
                    bytes,
                });
            }
        }

        for f in &faces {
            let slant = if f.italic { "italic" } else { "normal" };
            style.push_str(&format!(
                "@font-face {{ font-family: \"{}\"; src: url(asset:{}); font-weight: {}; font-style: {}; }}\n",
                f.family.replace('"', ""),
                f.asset_id,
                f.weight,
                slant
            ));
        }
        if !faces.is_empty() {
            style.push('\n');
        }

        // `@page` size, margins, and margin boxes
        let pg = &self.doc.page;
        let size_spec = format_page_size(pg.width, pg.height);
        let mut page_decls = vec![
            format!("size: {size_spec};"),
            format!(
                "margin: {:.2}in {:.2}in {:.2}in {:.2}in;",
                pg.margin_top.clamp(0.0, 4.0),
                pg.margin_right.clamp(0.0, 4.0),
                pg.margin_bottom.clamp(0.0, 4.0),
                pg.margin_left.clamp(0.0, 4.0),
            ),
        ];

        let hdr_box_name = match self.doc.header_align {
            Align::Left | Align::Justify => "@top-left",
            Align::Center => "@top-center",
            Align::Right => "@top-right",
        };
        if !self.doc.header.trim().is_empty() {
            let content = hf_template_to_pmd_content(self.doc.header.trim(), self.has_title_meta);
            let mut extra = String::from(" font-size: 9pt; color: #666;");
            if self.doc.header_italic {
                extra.push_str(" font-style: italic;");
            }
            page_decls.push(format!("{hdr_box_name} {{ content: {content};{extra} }}"));
        }

        let ftr_box_name = match self.doc.footer_align {
            Align::Left | Align::Justify => "@bottom-left",
            Align::Center => "@bottom-center",
            Align::Right => "@bottom-right",
        };
        let footer_template = if !self.doc.footer.trim().is_empty() {
            if self.doc.page.page_numbers && !self.doc.footer.contains("{page}") {
                format!("{}    Page {{page}}", self.doc.footer.trim())
            } else {
                self.doc.footer.trim().to_string()
            }
        } else if self.doc.page.page_numbers {
            "{page} / {pages}".to_string()
        } else {
            String::new()
        };
        if !footer_template.is_empty() {
            let content = hf_template_to_pmd_content(&footer_template, self.has_title_meta);
            let mut extra = String::from(" font-size: 9pt; color: #666;");
            if self.doc.footer_italic {
                extra.push_str(" font-style: italic;");
            }
            page_decls.push(format!("{ftr_box_name} {{ content: {content};{extra} }}"));
        }

        style.push_str("@page {\n");
        for d in &page_decls {
            style.push_str("  ");
            style.push_str(d);
            style.push('\n');
        }
        style.push_str("}\n");

        // `@page :first` overrides if different first-page header/footer
        let mut first_boxes = Vec::new();
        if self.doc.header_different_first && !self.doc.header.trim().is_empty() {
            let c = if self.doc.header_first.trim().is_empty() {
                "none".to_string()
            } else {
                hf_template_to_pmd_content(self.doc.header_first.trim(), self.has_title_meta)
            };
            first_boxes.push(format!("{hdr_box_name} {{ content: {c}; }}"));
        }
        if self.doc.footer_different_first && !footer_template.is_empty() {
            let c = if self.doc.footer_first.trim().is_empty() {
                "none".to_string()
            } else {
                hf_template_to_pmd_content(self.doc.footer_first.trim(), self.has_title_meta)
            };
            first_boxes.push(format!("{ftr_box_name} {{ content: {c}; }}"));
        }
        if !first_boxes.is_empty() {
            style.push_str("@page :first { ");
            style.push_str(&first_boxes.join(" "));
            style.push_str(" }\n");
        }

        // Body & base typography rules
        style.push('\n');
        if !primary_family.is_empty() {
            style.push_str(&format!(
                "body {{ font-family: \"{}\"; font-size: {:.1}pt; line-height: {:.2}; }}\n",
                primary_family.replace('"', ""),
                self.body_size_pt,
                self.body_line_height
            ));
        } else {
            style.push_str(&format!(
                "body {{ font-size: {:.1}pt; line-height: {:.2}; }}\n",
                self.body_size_pt, self.body_line_height
            ));
        }
        style.push_str("h1 { font-size: 18pt; }\n");
        style.push_str("h2 { font-size: 14pt; }\n");
        style.push_str("h3 { font-size: 12pt; }\n");

        if self.needs.mono {
            if !mono_family.is_empty() {
                style.push_str(&format!(
                    "pre, code {{ font-family: \"{}\"; font-size: 0.9em; font-weight: 400; font-style: normal; }}\n",
                    mono_family.replace('"', "")
                ));
            } else {
                style.push_str("pre, code { font-size: 0.9em; }\n");
            }
            style.push_str("pre { background-color: #f3f3f0; padding: 6pt 8pt; line-height: 1.3; }\n");
        }
        if self.uses_blockquote {
            style.push_str(
                "blockquote { color: #464650; font-style: italic; border-inline-start: 2pt solid #bbb; padding-inline-start: 10pt; }\n",
            );
        }
        if self.uses_note_directive {
            style.push_str(
                "note { border-inline-start: 2pt solid #2e6e5a; padding: 6pt 10pt; background-color: #eef5f2; }\n",
            );
        }
        if self.uses_figure_directive {
            style.push_str("figure { text-align: center; font-size: 0.9em; color: #444; }\n");
        }
        if self.uses_table {
            style.push_str(
                "table { width: 100%; border-top: 1pt solid #000; border-bottom: 1pt solid #000; }\n",
            );
            style.push_str("th { border-bottom: 0.75pt solid #333; }\n");
            style.push_str("th, td { padding: 3pt 8pt; }\n");
            style.push_str("td { border-top: 0.25pt solid #ccc; }\n");
        }
        if self.uses_links {
            style.push_str("a { color: #1a4f8b; }\n");
        }
        if self.uses_underline_class {
            style.push_str(".ul { text-decoration: underline; }\n");
        }
        for c in &self.color_classes {
            let hex = rgb_hex(*c);
            style.push_str(&format!(".c-{hex} {{ color: #{hex}; }}\n"));
        }
        for bg in &self.bg_classes {
            let hex = rgb_hex(*bg);
            style.push_str(&format!(".bg-{hex} {{ background-color: #{hex}; }}\n"));
        }

        style.trim_end_matches('\n').to_string()
    }

    fn build_comments(&self, body_text: &str) -> String {
        if self.doc.comments.is_empty() {
            return String::new();
        }
        // Parse our own generated body to get exact valid block lines & `text_of` for quote verification
        let probe = format!("%PMD-0.1\n%PMD:meta\ntitle: -\n%PMD:body\n{body_text}\n%PMD:end\n");
        let parsed_probe = pmd_parser::parse(&probe).ok();
        let mut valid_body_lines: BTreeMap<usize, Option<String>> = BTreeMap::new();
        if let Some(ref pdoc) = parsed_probe {
            collect_block_texts(&pdoc.body, pdoc, &mut valid_body_lines);
        }

        let mut used_ids = self.used_body_ids.clone();
        let mut out_blocks = Vec::new();
        let mut cid_num = 1usize;

        for c in &self.doc.comments {
            let mut cid = format!("c{cid_num}");
            while !used_ids.insert(cid.clone()) {
                cid_num += 1;
                cid = format!("c{cid_num}");
            }
            cid_num += 1;

            let mut attr_parts = vec![format!("#{cid}")];
            if let Some(&body_line) = self.para_to_body_line.get(&c.para) {
                if let Some(block_text_opt) = valid_body_lines.get(&body_line) {
                    attr_parts.push(format!("at={body_line}"));
                    let q = c.quote.trim();
                    if !q.is_empty()
                        && !q.contains(['\n', '\r', '\u{fffc}'])
                        && block_text_opt.as_ref().is_some_and(|bt| bt.contains(q))
                    {
                        attr_parts.push(format!("quote={}", quote_attr_value(q)));
                    }
                }
            }
            let by = if c.author.trim().is_empty() {
                "Author"
            } else {
                c.author.trim()
            };
            attr_parts.push(format!("by={}", quote_attr_value(by)));
            let ts = c.timestamp.trim();
            if is_valid_pmd_date(ts) {
                attr_parts.push(format!("date={ts}"));
            } else if ts.len() >= 10 && is_valid_pmd_date(&ts[..10]) {
                attr_parts.push(format!("date={}", &ts[..10]));
            }

            let comment_body = sanitize_comment_body(&c.text);
            if comment_body.is_empty() {
                out_blocks.push(format!(":: comment {{{}}}", attr_parts.join(" ")));
            } else {
                out_blocks.push(format!(
                    "::: comment {{{}}}\n{comment_body}\n:::",
                    attr_parts.join(" ")
                ));
            }

            for (r_author, r_ts, r_text) in &c.replies {
                let mut r_attrs = vec![format!("re={cid}")];
                let rby = if r_author.trim().is_empty() {
                    "Author"
                } else {
                    r_author.trim()
                };
                r_attrs.push(format!("by={}", quote_attr_value(rby)));
                let rts = r_ts.trim();
                if is_valid_pmd_date(rts) {
                    r_attrs.push(format!("date={rts}"));
                } else if rts.len() >= 10 && is_valid_pmd_date(&rts[..10]) {
                    r_attrs.push(format!("date={}", &rts[..10]));
                }
                let rbody = sanitize_comment_body(r_text);
                if rbody.is_empty() {
                    out_blocks.push(format!(":: comment {{{}}}", r_attrs.join(" ")));
                } else {
                    out_blocks.push(format!(
                        "::: comment {{{}}}\n{rbody}\n:::",
                        r_attrs.join(" ")
                    ));
                }
            }
        }

        out_blocks.join("\n\n")
    }

    fn build(mut self) -> String {
        let meta = self.build_meta();
        let body = self.build_body();
        let style = self.build_style();
        let comments = self.build_comments(&body);

        let mut out = String::from("%PMD-0.1\n%PMD:meta\n");
        for (k, v) in &meta {
            out.push_str(&format!("{k}: {v}\n"));
        }
        out.push_str("%PMD:body\n");
        if !body.is_empty() {
            out.push_str(&body);
            out.push('\n');
        }
        if !style.is_empty() {
            out.push_str("%PMD:style\n");
            out.push_str(&style);
            out.push('\n');
        }
        for asset in &self.assets {
            out.push_str(&format!(
                "%PMD:asset {} {} base64\n",
                asset.id, asset.media_type
            ));
            let encoded = wrap_base64_76(&base64_encode(&asset.bytes));
            if !encoded.is_empty() {
                out.push_str(&encoded);
                out.push('\n');
            }
        }
        if !comments.is_empty() {
            out.push_str("%PMD:comments\n");
            out.push_str(&comments);
            out.push('\n');
        }
        out.push_str("%PMD:end\n");
        out
    }
}

fn is_code_para(p: &Para, sname: &str, body_is_mono: bool) -> bool {
    sname == "Code"
        || (!body_is_mono
            && !p.text.is_empty()
            && p.styles.iter().all(|s| font_category(s.font) == FontCat::Mono)
            && p.fmt.shading.is_some())
}

fn format_page_size(w_in: f32, h_in: f32) -> String {
    let near = |a: f32, b: f32| (a - b).abs() < 0.08;
    if near(w_in, 8.27) && near(h_in, 11.69) {
        "A4".to_string()
    } else if near(w_in, 11.69) && near(h_in, 8.27) {
        "A4 landscape".to_string()
    } else if near(w_in, 5.83) && near(h_in, 8.27) {
        "A5".to_string()
    } else if near(w_in, 8.27) && near(h_in, 5.83) {
        "A5 landscape".to_string()
    } else if near(w_in, 8.5) && near(h_in, 11.0) {
        "letter".to_string()
    } else if near(w_in, 11.0) && near(h_in, 8.5) {
        "letter landscape".to_string()
    } else if near(w_in, 8.5) && near(h_in, 14.0) {
        "legal".to_string()
    } else if near(w_in, 14.0) && near(h_in, 8.5) {
        "legal landscape".to_string()
    } else {
        format!("{:.2}in {:.2}in", w_in.clamp(2.0, 24.0), h_in.clamp(2.0, 36.0))
    }
}

fn sanitize_comment_body(text: &str) -> String {
    let mut lines = Vec::new();
    for raw_line in text.replace('\r', "").split('\n') {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut esc = String::new();
        escape_pmd_text(&mut esc, trimmed, EscapePlace::default(), false);
        lines.push(guard_para_line_start(&esc));
    }
    lines.join("\n")
}

fn collect_block_texts(
    blocks: &[PmdBlock],
    pdoc: &PmdDocument<'_>,
    out: &mut BTreeMap<usize, Option<String>>,
) {
    let body_offset = pdoc.meta.len() + 3;
    for b in blocks {
        if let Some(body_line) = b.line.checked_sub(body_offset).filter(|&n| n >= 1) {
            let text_opt = match &b.kind {
                PmdBlockKind::Paragraph(c) | PmdBlockKind::Heading { content: c, .. } => {
                    Some(pmd_parser::text_of(c))
                }
                PmdBlockKind::Table { head, rows, .. } => {
                    let all: Vec<String> = head
                        .iter()
                        .chain(rows)
                        .flat_map(|r| &r.cells)
                        .map(|c| pmd_parser::text_of(&c.content))
                        .collect();
                    Some(all.join("\n"))
                }
                _ => None,
            };
            out.insert(body_line, text_opt);
        }
        match &b.kind {
            PmdBlockKind::Quote(ch) | PmdBlockKind::Directive { children: ch, .. } => {
                collect_block_texts(ch, pdoc, out);
            }
            PmdBlockKind::List { items, .. } => {
                for item in items {
                    collect_block_texts(item, pdoc, out);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_minimal_pmd() {
        let src = "%PMD-0.1\n%PMD:meta\ntitle: Minimal\n%PMD:body\n# Minimal\n\nHello world.\n%PMD:end\n";
        let doc = from_pmd(src).expect("valid minimal PMD parses");
        assert_eq!(doc.info.title, "Minimal");
        assert_eq!(doc.paras.len(), 2);
        assert_eq!(doc.paras[0].string(), "Minimal");
        assert_eq!(doc.paras[0].fmt.style, 4);
        assert_eq!(doc.paras[1].string(), "Hello world.");
    }

    #[test]
    fn reject_non_pmd_file() {
        let err = read(b"\xD0\xCF\x11\xE0binary pagemaker file").unwrap_err();
        assert!(err.contains("UTF-8") || err.contains("%PMD-"));
    }

    #[test]
    fn write_produces_valid_spec_compliant_pmd() {
        let mut doc = Document::default();
        doc.info.title = "Quarterly Report".into();
        doc.info.author = "Jane Doe, Sam Lee".into();
        doc.info.subject = "Revenue summary".into();
        doc.info.keywords = "finance, Q3".into();
        doc.header = "{title}".into();
        doc.footer = "Page {page} of {pages}".into();
        doc.page.width = 8.27;
        doc.page.height = 11.69;

        let mut h1 = Para::new(CharStyle::default(), ParaFmt { style: 4, ..ParaFmt::default() });
        push_styled_str(&mut h1.text, &mut h1.styles, "Quarterly Report", CharStyle { bold: true, size: 18.0, ..CharStyle::default() });

        let mut p1 = Para::new(CharStyle::default(), ParaFmt::default());
        push_styled_str(&mut p1.text, &mut p1.styles, "Revenue grew ", CharStyle::default());
        push_styled_str(&mut p1.text, &mut p1.styles, "12%", CharStyle { bold: true, ..CharStyle::default() });
        push_styled_str(&mut p1.text, &mut p1.styles, " with ", CharStyle::default());
        push_styled_str(&mut p1.text, &mut p1.styles, "highlight", CharStyle { highlight: Some(DEFAULT_MARK_BG), ..CharStyle::default() });
        push_styled_str(&mut p1.text, &mut p1.styles, " and *stars*.", CharStyle::default());

        let mut code = Para::new(CharStyle::default(), ParaFmt { style: 10, ..ParaFmt::default() });
        push_styled_str(&mut code.text, &mut code.styles, "%PMD:end\nlet x = 1;", CharStyle { font: font_index("JetBrains Mono"), ..CharStyle::default() });

        doc.paras = vec![h1, p1, code];
        doc.comments.push(DocComment {
            id: 1,
            para: 1,
            start: 8,
            end: 16,
            quote: "grew 12%".into(),
            author: "Sam Lee".into(),
            text: "Looks great!".into(),
            timestamp: "2026-10-06".into(),
            resolved: false,
            replies: vec![("Jane Doe".into(), "2026-10-07".into(), "Agreed.".into())],
            is_suggestion: false,
        });

        let pmd_text = to_pmd(&doc);
        assert!(!pmd_text.contains('\r'), "PMD must never contain CR");
        assert!(pmd_text.starts_with("%PMD-0.1\n"));
        assert!(pmd_text.ends_with("%PMD:end\n"));

        let parsed = pmd_parser::parse(&pmd_text).expect("generated PMD must parse");
        let errors = pmd_parser::check(&parsed);
        assert!(errors.is_empty(), "generated PMD must pass pmd_parser::check: {errors:?}");
        let sheet = Stylesheet::new(parsed.style).expect("generated %PMD:style must be valid");
        assert!(!sheet.fonts.is_empty(), "generated PMD should embed font faces");

        // Round-trip back to Syllabary Document
        let round = from_pmd(&pmd_text).expect("round-trip read succeeds");
        assert_eq!(round.info.title, "Quarterly Report");
        assert_eq!(round.info.author, "Jane Doe, Sam Lee");
        assert_eq!(round.paras[0].string(), "Quarterly Report");
        assert!(round.paras[1].string().contains("Revenue grew 12%"));
        assert!(round.paras[1].string().contains("*stars*"));
        assert_eq!(round.comments.len(), 1);
        assert_eq!(round.comments[0].quote, "grew 12%");
        assert_eq!(round.comments[0].replies.len(), 1);
    }

    #[test]
    fn read_tables_forms_and_comments() {
        let sample = "%PMD-0.1\n\
%PMD:meta\n\
title: Order Form\n\
author: Ada Lovelace\n\
date: 2026-12-01\n\
lang: en\n\
%PMD:body\n\
# Order Form {#top}\n\
\n\
Name: :field{name=full-name} :check{name=agree} Agree :choice{name=size value=l} Large\n\
\n\
::: table {#order header-columns=1}\n\
:: column {name=item}\n\
:: column {name=qty type=number}\n\
:: column {name=net type=number decimals=2}\n\
\n\
| Item | Qty | Net |\n\
|:--|--:|--:|\n\
| Paper | 10 | 45.00 |\n\
| Total | < | 45.00 | {is=\"sum(above)\"}\n\
\n\
Summary caption.\n\
:::\n\
\n\
:: page-break\n\
\n\
Second page.\n\
%PMD:style\n\
@page { size: A4; margin: 20mm; @bottom-center { content: counter(page) \" / \" counter(pages); } }\n\
table { number-decimal: \",\"; number-group: \".\"; }\n\
%PMD:form\n\
full-name: Grace Hopper\n\
agree: yes\n\
size: l\n\
%PMD:comments\n\
::: comment {#c1 at=1 quote=\"Order Form\" by=\"Reviewer\" date=2026-12-02}\n\
Verify title.\n\
:::\n\
%PMD:end\n";

        let parsed = pmd_parser::parse(sample).expect("sample parses");
        assert!(pmd_parser::check(&parsed).is_empty(), "sample is valid PMD");

        let doc = from_pmd(sample).expect("from_pmd succeeds");
        assert_eq!(doc.info.title, "Order Form");
        assert_eq!(doc.footer, "{page} / {pages}");
        assert!(doc.paras[1].string().contains("Grace Hopper"));
        assert!(doc.paras[1].string().contains('☑'));
        assert!(doc.paras[1].string().contains('◉'));
        assert_eq!(doc.tables.len(), 1);
        assert_eq!(doc.tables[0].rows.len(), 3);
        // Check joined cell grid_span == 2 on Total row
        assert_eq!(doc.tables[0].rows[2].cells[0].grid_span, 2);
        // Check European number formatting applied by style
        assert!(doc.paras.iter().any(|p| p.string() == "45,00"));
        // Check page break applied to "Second page."
        assert!(doc.paras.iter().any(|p| p.string() == "Second page." && p.fmt.page_break_before));
        // Check comment attached to heading
        assert_eq!(doc.comments.len(), 1);
        assert_eq!(doc.comments[0].para, 0);
        assert_eq!(doc.comments[0].quote, "Order Form");
    }

    #[test]
    fn read_svg_figure_note_lists_and_roundtrip_passes_pmd_check() {
        let sample = r##"%PMD-0.1
%PMD:meta
title: Visual Report
author: Jane Doe
lang: en
%PMD:body
# Visual Report {#top}

See the [chart](#fig-rev) and [example](https://example.com/a(1)).

::: figure {#fig-rev}
![Revenue bar chart](asset:chart)

Quarterly revenue by region.
:::

1. First item
   - nested bullet
   - second nested
2. Second item

> A quoted insight.

::: note
Important :mark[unaudited] note.
:::

---
%PMD:style
figure { text-align: center; }
figure img { width: 50%; }
note { border-inline-start: 2pt solid #2e6e5a; padding: 6pt 10pt; background-color: #eef5f2; }
%PMD:asset chart image/svg+xml utf8
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 130 60">
  <rect x="10" y="12" width="30" height="48" fill="#2e6e5a"/>
  <rect x="50" y="0" width="30" height="60" fill="#2e6e5a"/>
</svg>
%PMD:end
"##;

        let parsed_in = pmd_parser::parse(sample).expect("input parses");
        assert!(pmd_parser::check(&parsed_in).is_empty(), "input valid");

        let doc = from_pmd(sample).expect("reads SVG figure, lists, quote, note");
        assert_eq!(doc.images.len(), 1, "SVG rasterized into DocImage");
        assert_eq!(doc.images[0].caption, "Quarterly revenue by region.");
        assert!(doc.images[0].natural_size[0] >= 100);
        assert!(doc.paras.iter().any(|p| p.fmt.hr));
        assert!(doc.paras.iter().any(|p| p.fmt.list == ListKind::Number));
        assert!(doc.paras.iter().any(|p| p.fmt.list == ListKind::Bullet && p.fmt.indent == 1));
        assert!(doc.paras.iter().any(|p| p.fmt.shading == Some([0xee, 0xf5, 0xf2])));

        // Write back to PMD and verify 100% spec validity
        let out = to_pmd(&doc);
        let parsed_out = pmd_parser::parse(&out).expect("round-trip PMD parses");
        let errs = pmd_parser::check(&parsed_out);
        assert!(errs.is_empty(), "round-trip PMD must pass pmd_parser::check: {errs:?}\n--- PMD ---\n{out}");
        assert!(Stylesheet::new(parsed_out.style).is_ok(), "round-trip style must be valid");
        assert!(
            parsed_out.assets.iter().any(|a| a.media_type == "image/png"),
            "rasterized image embedded as PNG asset"
        );
    }

    #[test]
    fn writer_sanitizes_relative_links_and_block_marker_escapes() {
        let mut doc = Document::default();
        let rel = doc.add_link("local/file.txt");
        let www = doc.add_link("www.example.org/docs");
        let mut p = Para::new(CharStyle::default(), ParaFmt::default());
        push_styled_str(&mut p.text, &mut p.styles, "# Not a heading\n%PMD:end\n", CharStyle::default());
        push_styled_str(&mut p.text, &mut p.styles, "rel", CharStyle { link: rel, ..CharStyle::default() });
        push_styled_str(&mut p.text, &mut p.styles, " and ", CharStyle::default());
        push_styled_str(&mut p.text, &mut p.styles, "web", CharStyle { link: www, ..CharStyle::default() });
        doc.paras = vec![p];

        let pmd_text = to_pmd(&doc);
        let parsed = pmd_parser::parse(&pmd_text).expect("escaped PMD parses");
        let errs = pmd_parser::check(&parsed);
        assert!(errs.is_empty(), "sanitized PMD must have 0 errors: {errs:?}\n{pmd_text}");

        let back = from_pmd(&pmd_text).expect("re-reads escaped PMD");
        assert!(back.paras[0].string().contains("# Not a heading"));
        assert!(back.paras[0].string().contains("%PMD:end"));
        assert!(back.links.iter().any(|l| l == "https://www.example.org/docs"));
    }

    #[test]
    fn roundtrip_external_pmd_samples_if_provided() {
        let Ok(dir) = std::env::var("PMD_SAMPLES_DIR") else {
            return;
        };
        let mut count = 0usize;
        for entry in std::fs::read_dir(&dir).expect("read PMD_SAMPLES_DIR") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("pmd") {
                continue;
            }
            let raw = std::fs::read(&path).expect("read sample .pmd");
            let doc = read(&raw).unwrap_or_else(|e| panic!("failed reading {}: {e}", path.display()));
            assert!(!doc.paras.is_empty(), "{} produced empty doc", path.display());
            let written = to_pmd(&doc);
            assert!(!written.contains('\r'), "{} emitted CR", path.display());
            let parsed = pmd_parser::parse(&written)
                .unwrap_or_else(|e| panic!("{} round-trip failed parse at line {}: {}", path.display(), e.line, e.message));
            let errs = pmd_parser::check(&parsed);
            assert!(
                errs.is_empty(),
                "{} round-trip failed pmd_parser::check: {errs:?}",
                path.display()
            );
            Stylesheet::new(parsed.style)
                .unwrap_or_else(|e| panic!("{} round-trip failed style check at line {}: {}", path.display(), e.line, e.message));
            count += 1;
        }
        assert!(count >= 5, "expected at least 5 official PMD samples, found {count}");
    }

    #[test]
    fn read_invoice_multirow_headers_vertical_joins_and_row_styles() {
        let invoice = r##"%PMD-0.1
%PMD:meta
title: Invoice 2026-0412
author: Northwind Paper Ltd
date: 2026-12-01
lang: en
%PMD:body
# Invoice 2026-0412 {#top}

::: table {#deliveries header-columns=1}
:: column
:: column {type=date}
:: column {type=number}
:: column {type=number}

| Depot | Date | Pallets | < |
| ^ | ^ | Sent | Received |
|:---|:---|---:|---:|
| Leeds | 2026-11-18 | 6 | 6 |
| ^ | 2026-11-25 | 4 | 3 |
| Total | < | 10 | 9 | {#total .sum}

Pallets sent and received.
:::
%PMD:style
table { border-top: 1pt solid #000; border-bottom: 1pt solid #000; }
tr.sum { background-color: #f3f3f0; }
#total { font-weight: 700; }
%PMD:end
"##;

        let parsed = pmd_parser::parse(invoice).expect("invoice PMD parses");
        assert!(pmd_parser::check(&parsed).is_empty(), "invoice PMD is valid");

        let doc = from_pmd(invoice).expect("reads invoice PMD");
        assert_eq!(doc.tables.len(), 1);
        let tbl = &doc.tables[0];
        assert_eq!(tbl.rows.len(), 5);
        assert!(tbl.rows[0].is_header && tbl.rows[1].is_header, "two header rows");
        assert!(!tbl.rows[2].is_header);
        // Header row 0: "Pallets" spans 2 columns
        assert_eq!(tbl.rows[0].cells[2].grid_span, 2);
        // Row 4 ("Total"): row shading from `tr.sum` and bold from `#total`
        assert_eq!(tbl.rows[4].cells[0].grid_span, 2);
        assert_eq!(tbl.rows[4].cells[0].shading, Some([0xf3, 0xf3, 0xf0]));
        assert!(doc.bookmarks.iter().any(|(b, _)| b == "total"));

        let out = to_pmd(&doc);
        let parsed_out = pmd_parser::parse(&out).expect("re-serialized invoice parses");
        let errs = pmd_parser::check(&parsed_out);
        assert!(errs.is_empty(), "re-serialized invoice valid: {errs:?}");
        assert!(Stylesheet::new(parsed_out.style).is_ok());
    }

    #[test]
    fn read_article_first_page_margin_override_and_page_refs() {
        let article = r##"%PMD-0.1
%PMD:meta
title: Fixed Layout Article
lang: en
%PMD:body
# Fixed Layout Article {#top .title}

::: contents
| Section | Page |
|:--|:--:|
| [Why](#why) | :page{of=why} |
:::

## Why {#why}

Body text with\
hard line break.
%PMD:style
@page {
  size: A4;
  margin: 25mm;
  @top-right { content: meta(title); font-size: 9pt; color: #666; }
  @bottom-center { content: counter(page) " / " counter(pages); font-size: 9pt; color: #666; }
}
@page :first { @top-right { content: none; } }
h1.title { font-size: 24pt; text-align: center; }
#why { break-before: page; }
%PMD:end
"##;

        let parsed = pmd_parser::parse(article).expect("article parses");
        assert!(pmd_parser::check(&parsed).is_empty(), "article valid");

        let doc = from_pmd(article).expect("reads article");
        assert_eq!(doc.header, "{title}");
        assert_eq!(doc.header_align, Align::Right);
        assert!(doc.header_different_first);
        assert_eq!(doc.header_first, "");
        assert_eq!(doc.footer, "{page} / {pages}");
        assert_eq!(doc.paras[0].fmt.align, Align::Center);
        assert!(doc.paras.iter().any(|p| p.string() == "Why" && p.fmt.page_break_before));
        assert!(doc.links.iter().any(|l| l == "#why"));
        assert!(doc.paras.iter().any(|p| p.string().contains("with\nhard line break.")));

        let out = to_pmd(&doc);
        let parsed_out = pmd_parser::parse(&out).expect("round-trip article parses");
        assert!(pmd_parser::check(&parsed_out).is_empty());
        assert!(Stylesheet::new(parsed_out.style).is_ok());
    }

    #[test]
    fn disk_write_and_read_bytes_roundtrip() {
        let mut doc = Document::default();
        doc.info.title = "Disk Roundtrip".into();
        doc.info.author = "Syllabary".into();
        let mut p = Para::new(CharStyle::default(), ParaFmt::default());
        push_styled_str(&mut p.text, &mut p.styles, "Portable Markdown file on disk.", CharStyle::default());
        doc.paras = vec![p];

        let bytes = write(&doc);
        let tmp = std::env::temp_dir().join("syllabary_test_roundtrip.pmd");
        std::fs::write(&tmp, &bytes).expect("write .pmd to temp dir");
        let loaded_bytes = std::fs::read(&tmp).expect("read .pmd back");
        let _ = std::fs::remove_file(&tmp);

        let loaded = read(&loaded_bytes).expect("parse .pmd bytes from disk");
        assert_eq!(loaded.info.title, "Disk Roundtrip");
        assert_eq!(loaded.paras[0].string(), "Portable Markdown file on disk.");
    }
}
