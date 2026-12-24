//! Markdown (CommonMark + GitHub tables / task lists / strikethrough) reader and writer.

use crate::doc::*;

const CODE_BG: [u8; 3] = [246, 248, 250];
const INLINE_CODE_BG: [u8; 3] = [239, 242, 246];
const CODE_BORDER: [u8; 3] = [208, 215, 222];
const HEADING_RULE: [u8; 3] = [216, 222, 228];
const QUOTE_BG: [u8; 3] = [248, 250, 252];
const QUOTE_TEXT: [u8; 3] = [87, 96, 106];
const HEADING_TEXT: [u8; 3] = [17, 24, 39];
const LINK_BLUE: [u8; 3] = [9, 105, 218];

fn md_body_font() -> u16 {
    font_index("Inter")
}

fn code_font() -> u16 {
    font_index("JetBrains Mono")
}

fn is_code_font(f: u16) -> bool {
    font_category(f) == FontCat::Mono
}

// ───────────────────────── writer ─────────────────────────

/// Escapes characters that would otherwise start Markdown syntax.
fn md_escape(s: &str, at_line_start: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.chars().enumerate() {
        match c {
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '|' | '~' => {
                out.push('\\');
                out.push(c);
            }
            '#' | '+' | '-' | '=' if i == 0 && at_line_start => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

fn inline_md(doc: &Document, p: &Para, style_bold: bool, style_italic: bool) -> String {
    let mut out = String::new();
    let runs = p.runs();
    for (k, (a, b, s)) in runs.iter().enumerate() {
        let raw: String = p.text[*a..*b].iter().collect();
        let mono = is_code_font(s.font);
        let mut parts: Vec<String> = Vec::new();
        for (li, line) in raw.split('\n').enumerate() {
            if li > 0 {
                parts.push("  \n".into());
            }
            if line.is_empty() {
                continue;
            }
            let body = if mono {
                let ticks = if line.contains('`') { "``" } else { "`" };
                // CommonMark strips one space from each side when both are present
                if line.starts_with([' ', '`']) || line.ends_with([' ', '`']) {
                    format!("{ticks} {line} {ticks}")
                } else {
                    format!("{ticks}{line}{ticks}")
                }
            } else {
                let at_start = k == 0 && li == 0 && out.is_empty();
                let mut e = md_escape(line, at_start).replace('\t', "&#9;");
                if at_start || li > 0 {
                    let n = e.chars().take_while(|c| *c == ' ').count();
                    if n > 0 {
                        e = format!("{}{}", "&#32;".repeat(n), &e[n..]);
                    }
                }
                e
            };
            // keep surrounding spaces outside the emphasis markers (CommonMark flanking rules)
            let lead: String = body.chars().take_while(|c| *c == ' ').collect();
            let trail: String = body.chars().rev().take_while(|c| *c == ' ').collect();
            let core = body.trim_matches(' ').to_string();
            if core.is_empty() {
                parts.push(body);
                continue;
            }
            let mut seg = core;
            if s.script > 0 {
                seg = format!("<sup>{seg}</sup>");
            } else if s.script < 0 {
                seg = format!("<sub>{seg}</sub>");
            }
            if s.underline && s.link == 0 {
                seg = format!("<u>{seg}</u>");
            }
            if s.strike {
                seg = format!("~~{seg}~~");
            }
            if s.italic && !style_italic {
                seg = format!("*{seg}*");
            }
            if s.bold && !style_bold {
                seg = format!("**{seg}**");
            }
            if s.highlight.is_some() && !mono {
                seg = format!("<mark>{seg}</mark>");
            }
            if let Some(url) = doc.link_url(s.link) {
                seg = format!("[{seg}]({})", url.replace(' ', "%20").replace(')', "%29"));
            }
            parts.push(format!("{lead}{seg}{trail}"));
        }
        out.push_str(&parts.concat());
    }
    out
}

fn image_md(img: &DocImage) -> String {
    let alt = if img.caption.trim().is_empty() {
        img.name.clone()
    } else {
        img.caption.trim().to_string()
    };
    let mime = match base64_decode(&img.png_b64).as_deref() {
        Some([0xFF, 0xD8, ..]) => "image/jpeg",
        _ => "image/png",
    };
    format!(
        "![{}](data:{mime};base64,{})",
        alt.replace([']', '['], ""),
        img.png_b64
    )
}

pub fn to_markdown(doc: &Document) -> String {
    let styles = named_styles();
    let mut out = String::new();
    let mut pi = 0;
    while pi < doc.paras.len() {
        let p = &doc.paras[pi];
        if p.fmt.table_id > 0 {
            let tid = p.fmt.table_id;
            let mut end = pi + 1;
            while end < doc.paras.len() && doc.paras[end].fmt.table_id == tid {
                end += 1;
            }
            let nrows = doc.paras[pi..end]
                .iter()
                .map(|x| x.fmt.table_row as usize + 1)
                .max()
                .unwrap_or(1);
            let ncols = doc
                .table(tid)
                .map(|t| t.rows.iter().map(|r| r.cells.len()).max().unwrap_or(1))
                .unwrap_or_else(|| {
                    doc.paras[pi..end]
                        .iter()
                        .map(|x| x.fmt.table_col as usize + 1)
                        .max()
                        .unwrap_or(1)
                })
                .max(1);
            for r in 0..nrows {
                out.push('|');
                for c in 0..ncols {
                    let cell: Vec<String> = doc.paras[pi..end]
                        .iter()
                        .filter(|cp| {
                            cp.fmt.table_row as usize == r && cp.fmt.table_col as usize == c
                        })
                        .map(|cp| {
                            inline_md(doc, cp, r == 0, false)
                                .replace("  \n", "<br>")
                                .replace('\n', " ")
                        })
                        .collect();
                    out.push(' ');
                    out.push_str(&cell.join("<br>"));
                    out.push_str(" |");
                }
                out.push('\n');
                if r == 0 {
                    out.push('|');
                    for c in 0..ncols {
                        let al = doc.paras[pi..end]
                            .iter()
                            .find(|cp| cp.fmt.table_col as usize == c && cp.fmt.table_row == 1)
                            .map(|cp| cp.fmt.align);
                        out.push_str(match al {
                            Some(Align::Center) => " :---: |",
                            Some(Align::Right) => " ---: |",
                            _ => " --- |",
                        });
                    }
                    out.push('\n');
                }
            }
            out.push('\n');
            pi = end;
            continue;
        }
        if p.fmt.hr && p.text.is_empty() {
            out.push_str("---\n\n");
            pi += 1;
            continue;
        }
        if p.fmt.image_id > 0 {
            if let Some(img) = doc.image(p.fmt.image_id) {
                out.push_str(&image_md(img));
                out.push_str("\n\n");
                pi += 1;
                continue;
            }
        }
        let sname = styles.get(p.fmt.style).map_or("Default Text", |s| s.name);
        // Code blocks: consecutive Code-style paragraphs become one fenced block.
        if sname == "Code"
            || (!p.text.is_empty()
                && p.styles.iter().all(|s| is_code_font(s.font))
                && p.fmt.shading.is_some())
        {
            let fence = crate::syntax::CodeLang::from_id(p.fmt.code_lang).fence_name();
            out.push_str("```");
            out.push_str(fence);
            out.push('\n');
            while pi < doc.paras.len() {
                let q = &doc.paras[pi];
                let qn = styles.get(q.fmt.style).map_or("", |s| s.name);
                if !(qn == "Code"
                    || (!q.text.is_empty()
                        && q.styles.iter().all(|s| is_code_font(s.font))
                        && q.fmt.shading.is_some()))
                    || q.fmt.table_id > 0
                {
                    break;
                }
                out.push_str(&q.string());
                out.push('\n');
                pi += 1;
            }
            out.push_str("```\n\n");
            continue;
        }
        // GitHub-style Callout / Admonition blocks (`> [!NOTE]` .. `> [!CAUTION]`)
        if let Some((tag, _, _, _)) = callout_meta(p.fmt.callout) {
            let prev_same = pi > 0 && doc.paras[pi - 1].fmt.callout == p.fmt.callout;
            if !prev_same {
                out.push_str(&format!("> [!{tag}]\n"));
            }
            let body = inline_md(doc, p, false, false).replace("  \n", "  \n> ");
            out.push_str("> ");
            out.push_str(&body);
            out.push('\n');
            let next_same = doc.paras.get(pi + 1).is_some_and(|np| np.fmt.callout == p.fmt.callout);
            if !next_same {
                out.push('\n');
            }
            pi += 1;
            continue;
        }
        let (style_bold, style_italic) = styles
            .get(p.fmt.style)
            .map_or((false, false), |ns| (ns.chr.bold, ns.chr.italic));
        let mut prefix = String::new();
        match sname {
            "Title" | "Heading 1" => prefix.push_str("# "),
            "Subtitle" | "Heading 2" => prefix.push_str("## "),
            "Heading 3" => prefix.push_str("### "),
            "Quote" => prefix.push_str("> "),
            _ => {}
        }
        let is_heading = prefix.starts_with('#');
        if p.fmt.list != ListKind::None {
            let indent = "    ".repeat(p.fmt.indent as usize);
            match p.fmt.list {
                ListKind::Bullet => prefix.push_str(&format!("{indent}- ")),
                ListKind::Number => {
                    let marker = doc.list_marker(pi);
                    let n: String = marker.chars().filter(|c| c.is_ascii_digit()).collect();
                    let n = if n.is_empty() {
                        doc.list_number(pi).to_string()
                    } else {
                        n
                    };
                    prefix.push_str(&format!("{indent}{n}. "));
                }
                ListKind::Checklist => prefix.push_str(&format!(
                    "{indent}- [{}] ",
                    if p.fmt.checked { "x" } else { " " }
                )),
                ListKind::None => {}
            }
        }
        let body = inline_md(doc, p, style_bold || is_heading, style_italic);
        if body.is_empty() && p.fmt.list == ListKind::None && prefix.is_empty() {
            // an intentionally empty paragraph
            out.push_str("&nbsp;\n\n");
            pi += 1;
            continue;
        }
        let body = if sname == "Quote" {
            body.replace("  \n", "  \n> ")
        } else {
            body
        };
        out.push_str(&prefix);
        out.push_str(&body);
        out.push('\n');
        let next_is_list = doc
            .paras
            .get(pi + 1)
            .is_some_and(|np| np.fmt.list != ListKind::None && np.fmt.table_id == 0);
        let next_is_quote = doc
            .paras
            .get(pi + 1)
            .is_some_and(|np| styles.get(np.fmt.style).is_some_and(|s| s.name == "Quote"));
        if p.fmt.list != ListKind::None && next_is_list {
            // tight list
        } else if sname == "Quote" && next_is_quote {
            out.push_str(">\n");
        } else {
            out.push('\n');
        }
        pi += 1;
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}


// ───────────────────────── reader (pulldown-cmark CommonMark + GFM) ─────────────────────────

use pulldown_cmark::{Alignment, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

fn heading_style(level: HeadingLevel) -> usize {
    match level {
        HeadingLevel::H1 => 4,
        HeadingLevel::H2 => 5,
        _ => 6,
    }
}

/// Paragraph spacing and typography defaults matching standard GitHub-Flavored Markdown.
const MD_BODY_SIZE: f32 = 11.0;
const MD_LINE_SPACING: f32 = 1.35;
const MD_GAP: f32 = 8.0;
const MD_LIST_ITEM_GAP: f32 = 3.5;

fn heading_spec(level: HeadingLevel, first_block: bool) -> (CharStyle, ParaFmt) {
    let idx = heading_style(level);
    let (size, color, space_before, space_after, bottom_rule) = match level {
        HeadingLevel::H1 => (22.0, HEADING_TEXT, if first_block { 0.0 } else { 18.0 }, 8.0, Some(0.75)),
        HeadingLevel::H2 => (16.0, HEADING_TEXT, if first_block { 0.0 } else { 16.0 }, 6.0, Some(0.5)),
        HeadingLevel::H3 => (13.0, HEADING_TEXT, if first_block { 0.0 } else { 12.0 }, 4.0, None),
        HeadingLevel::H4 => (11.5, [31, 35, 40], if first_block { 0.0 } else { 10.0 }, 3.0, None),
        HeadingLevel::H5 => (10.5, [31, 35, 40], if first_block { 0.0 } else { 8.0 }, 2.0, None),
        HeadingLevel::H6 => (10.0, QUOTE_TEXT, if first_block { 0.0 } else { 8.0 }, 2.0, None),
    };
    let chr = CharStyle {
        font: md_body_font(),
        size,
        bold: true,
        italic: false,
        color,
        ..CharStyle::default()
    };
    let mut pborders = CellBorders::default();
    if let Some(width_pt) = bottom_rule {
        pborders.bottom = Some(BorderSpec {
            width_pt,
            color: HEADING_RULE,
        });
    }
    let fmt = ParaFmt {
        style: idx,
        space_before,
        space_after,
        line_spacing: if matches!(level, HeadingLevel::H1) { 1.2 } else { 1.25 },
        keep_next: true,
        pborders,
        ..ParaFmt::default()
    };
    (chr, fmt)
}

#[derive(Clone)]
struct ListState {
    kind: ListKind,
    list_id: u16,
}

#[derive(Default)]
struct TableBuilder {
    aligns: Vec<Align>,
    rows: Vec<Vec<Vec<(char, CharStyle)>>>,
    cur_row: Vec<Vec<(char, CharStyle)>>,
    cur_cell: Vec<(char, CharStyle)>,
    in_head: bool,
    in_cell: bool,
}

fn push_styled_str(target_text: &mut Vec<char>, target_styles: &mut Vec<CharStyle>, s: &str, st: CharStyle) {
    for c in s.chars() {
        target_text.push(c);
        target_styles.push(st);
    }
}

fn push_code_block(doc: &mut Document, code: &str, extra_left_in: f32, code_lang: u8) {
    let st = CharStyle {
        font: code_font(),
        size: 8.8,
        color: [31, 35, 40],
        ..CharStyle::default()
    };
    // Alternate border blue channel by 1/255 when back-to-back code blocks occur so
    // `para_border_rects` keeps each fenced block in its own separate box.
    let prev_is_same_border = doc
        .paras
        .last()
        .is_some_and(|p| p.fmt.pborders.top.is_some_and(|b| b.color == CODE_BORDER));
    let border_color = if prev_is_same_border {
        [CODE_BORDER[0], CODE_BORDER[1], CODE_BORDER[2].saturating_add(1)]
    } else {
        CODE_BORDER
    };
    let pborders = CellBorders::all(BorderSpec {
        width_pt: 0.5,
        color: border_color,
    });
    let left_in = extra_left_in + 0.12;
    let right_in = 0.12;
    let trimmed = code.strip_suffix('\n').unwrap_or(code);
    let lines: Vec<&str> = if trimmed.is_empty() {
        Vec::new()
    } else {
        trimmed.split('\n').collect()
    };
    let n = lines.len().max(1);
    for (k, l) in lines.iter().enumerate() {
        let mut p = Para::new(
            st,
            ParaFmt {
                style: 10,
                shading: Some(CODE_BG),
                pborders,
                left_in,
                right_in,
                line_spacing: 1.25,
                space_before: if k == 0 { 4.0 } else { 0.0 },
                space_after: if k + 1 == n { MD_GAP } else { 0.0 },
                keep_lines: true,
                code_lang,
                ..ParaFmt::default()
            },
        );
        push_styled_str(&mut p.text, &mut p.styles, l, st);
        doc.paras.push(p);
    }
    if lines.is_empty() {
        doc.paras.push(Para::new(
            st,
            ParaFmt {
                style: 10,
                shading: Some(CODE_BG),
                pborders,
                left_in,
                right_in,
                line_spacing: 1.25,
                space_before: 4.0,
                space_after: MD_GAP,
                keep_lines: true,
                ..ParaFmt::default()
            },
        ));
    }
}

fn percent_decode_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn add_image(
    doc: &mut Document,
    alt: &str,
    src: &str,
    base_dir: Option<&std::path::Path>,
) -> Option<u64> {
    let (bytes, b64) = if let Some((_, raw_b64)) = src.split_once("base64,") {
        let trimmed = raw_b64.trim().to_string();
        let decoded = base64_decode(&trimmed)?;
        (decoded, trimmed)
    } else {
        let cleaned = src.trim().split('#').next()?.split('?').next()?;
        let lower = cleaned.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            return None;
        }
        let stripped = cleaned
            .strip_prefix("file:///")
            .or_else(|| cleaned.strip_prefix("file://"))
            .unwrap_or(cleaned);
        let decoded_path = percent_decode_path(stripped);
        let rel = std::path::Path::new(&decoded_path);
        let full_path = if rel.is_absolute() {
            rel.to_path_buf()
        } else {
            base_dir?.join(rel)
        };
        let file_bytes = std::fs::read(&full_path).ok()?;
        let encoded = base64_encode(&file_bytes);
        (file_bytes, encoded)
    };
    let img = image::load_from_memory(&bytes).ok()?;
    let id = doc.images.iter().map(|i| i.id).max().unwrap_or(0) + 1;
    let (w, h) = (img.width().max(1), img.height().max(1));
    let max_w = (doc.page.width - doc.page.margin_left - doc.page.margin_right).max(1.0);
    let max_h = (doc.page.height - doc.page.margin_top - doc.page.margin_bottom - 0.5).max(1.0);
    let mut w_in = (w as f32 / 96.0).min(max_w);
    let mut h_in = w_in * h as f32 / w as f32;
    if h_in > max_h {
        let scale = max_h / h_in;
        w_in *= scale;
        h_in = max_h;
    }
    doc.images.push(DocImage {
        id,
        name: if alt.is_empty() {
            format!("Image {id}")
        } else {
            alt.to_string()
        },
        natural_size: [w, h],
        width_in: w_in,
        height_in: h_in,
        caption: String::new(),
        png_b64: b64,
        seamless: false,
        anchor: ImageAnchor::Block,
        valign: 0,
        gap_pt: 12.0,
    });
    Some(id)
}

fn compute_table_col_widths(rows: &[Vec<Vec<(char, CharStyle)>>], ncols: usize, avail: f32) -> Vec<f32> {
    if ncols <= 1 {
        return vec![avail];
    }
    let mut weights = vec![0.0_f32; ncols];
    for c in 0..ncols {
        let mut header_len = 0usize;
        let mut body_lens: Vec<usize> = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            let len = row.get(c).map_or(0, Vec::len);
            if r == 0 {
                header_len = len;
            } else {
                body_lens.push(len);
            }
        }
        body_lens.sort_unstable();
        let rep_body = if body_lens.is_empty() {
            0
        } else {
            // 85th percentile avoids a single outlier distorting narrow columns
            let idx = ((body_lens.len() - 1) * 85) / 100;
            body_lens[idx]
        };
        let eff_len = header_len.max(rep_body).clamp(4, 90) as f32;
        weights[c] = eff_len.powf(0.75);
    }
    let sum: f32 = weights.iter().sum::<f32>().max(1.0);
    let min_col = (0.65_f32).min(avail / ncols as f32);
    let mut widths: Vec<f32> = weights.iter().map(|w| (avail * (*w / sum)).max(min_col)).collect();
    let total: f32 = widths.iter().sum();
    if total > 0.0 {
        let scale = avail / total;
        for w in &mut widths {
            *w *= scale;
        }
    }
    widths
}

fn flush_table(doc: &mut Document, tb: TableBuilder) {
    if tb.rows.is_empty() {
        return;
    }
    let ncols = tb
        .rows
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(1)
        .max(tb.aligns.len())
        .max(1);
    let tid = doc.tables.iter().map(|t| t.id).max().unwrap_or(0) + 1;
    let avail = (doc.page.width - doc.page.margin_left - doc.page.margin_right).max(1.0);
    let col_widths = compute_table_col_widths(&tb.rows, ncols, avail);
    let border = BorderSpec {
        width_pt: 0.5,
        color: CODE_BORDER,
    };
    let mut specs = Vec::with_capacity(tb.rows.len());
    for (r, row) in tb.rows.into_iter().enumerate() {
        let row_shading = if r == 0 {
            Some([241, 245, 249])
        } else if r % 2 == 0 {
            Some([248, 250, 252])
        } else {
            None
        };
        let mut cells = Vec::with_capacity(ncols);
        for c in 0..ncols {
            cells.push(TableCellSpec {
                width_in: col_widths[c],
                shading: row_shading,
                borders: CellBorders::all(border),
                pad_left_in: 0.09,
                pad_right_in: 0.09,
                pad_top_in: 0.055,
                pad_bottom_in: 0.055,
                ..TableCellSpec::default()
            });
            let cell_chars = row.get(c).cloned().unwrap_or_default();
            let base = CharStyle {
                font: md_body_font(),
                size: 10.0,
                bold: r == 0,
                color: if r == 0 { HEADING_TEXT } else { [0, 0, 0] },
                ..CharStyle::default()
            };
            let fmt = ParaFmt {
                table_id: tid,
                table_row: r as u16,
                table_col: c as u16,
                align: tb.aligns.get(c).copied().unwrap_or(Align::Left),
                line_spacing: 1.25,
                ..ParaFmt::default()
            };
            let mut p = Para::new(base, fmt);
            for (ch, mut st) in cell_chars {
                if r == 0 {
                    st.bold = true;
                    if st.link == 0 && st.color == [0, 0, 0] {
                        st.color = HEADING_TEXT;
                    }
                }
                p.text.push(ch);
                p.styles.push(st);
            }
            doc.paras.push(p);
        }
        specs.push(TableRowSpec {
            cells,
            min_height_pt: 0.0,
            grid_after: 0,
            cant_split: true,
            is_header: r == 0,
        });
    }
    doc.tables.push(DocTable {
        id: tid,
        grid_cols_in: col_widths,
        rows: specs,
        indent_in: 0.0,
    });
}

/// Parses CommonMark + GitHub Flavored Markdown (tables, strikethrough, task lists,
/// footnotes, superscript/subscript, reference links, nested lists/blockquotes, and
/// inline HTML tags `<mark>`, `<u>`, `<sup>`, `<sub>`, `<br>`) into a `Document`.
pub fn from_markdown(src: &str) -> Document {
    from_markdown_with_base(src, None)
}

/// Same as [`from_markdown`], additionally resolving relative image paths against `base_dir`.
pub fn from_markdown_with_base(src: &str, base_dir: Option<&std::path::Path>) -> Document {
    let mut doc = Document {
        paras: Vec::new(),
        ..Default::default()
    };
    let base = CharStyle {
        font: md_body_font(),
        size: MD_BODY_SIZE,
        ..CharStyle::default()
    };
    let quote_chr = CharStyle {
        font: md_body_font(),
        size: 10.5,
        italic: false,
        color: QUOTE_TEXT,
        ..CharStyle::default()
    };

    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_FOOTNOTES);
    opts.insert(Options::ENABLE_SUPERSCRIPT);
    opts.insert(Options::ENABLE_SUBSCRIPT);
    opts.insert(Options::ENABLE_GFM);

    let parser = Parser::new_ext(src, opts);

    let mut list_stack: Vec<ListState> = Vec::new();
    let mut quote_depth: usize = 0;
    let mut callout_stack: Vec<u8> = Vec::new();
    let mut style_stack: Vec<CharStyle> = vec![base];
    let mut para_pushed_style: Vec<bool> = Vec::new();
    let mut cur_para: Option<Para> = None;
    let mut in_code_block = false;
    let mut cur_code_lang: u8 = 0;
    let mut code_buf = String::new();
    let mut table: Option<TableBuilder> = None;
    let mut pending_image: Option<(String, String)> = None;
    let mut pending_item_open = false;

    let flush_para = |doc: &mut Document, cur_para: &mut Option<Para>| {
        if let Some(p) = cur_para.take() {
            doc.paras.push(p);
        }
    };

    let open_item_para = |list_stack: &[ListState],
                          quote_depth: usize,
                          base: CharStyle,
                          quote_chr: CharStyle|
     -> (Para, CharStyle) {
        let lvl = list_stack.len().saturating_sub(1).min(8) as u8;
        let (kind, lid) = list_stack
            .last()
            .map_or((ListKind::Bullet, 0), |ls| (ls.kind, ls.list_id));
        let mut fmt = ParaFmt {
            list: kind,
            indent: lvl,
            list_id: lid,
            space_after: MD_LIST_ITEM_GAP,
            line_spacing: MD_LINE_SPACING,
            ..ParaFmt::default()
        };
        let chr = if quote_depth > 0 {
            fmt.style = 7;
            fmt.left_in += (quote_depth as f32) * 0.22;
            fmt.shading = Some(QUOTE_BG);
            quote_chr
        } else {
            base
        };
        (Para::new(chr, fmt), chr)
    };

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    if table.is_some() {
                        para_pushed_style.push(false);
                    } else if pending_item_open && cur_para.is_some() {
                        pending_item_open = false;
                        para_pushed_style.push(false);
                    } else {
                        flush_para(&mut doc, &mut cur_para);
                        let (fmt, chr) = if quote_depth > 0 {
                            let ck = callout_stack.last().copied().unwrap_or(0);
                            let (bg, left_bdr) = if let Some((_, _, acc, tint)) = callout_meta(ck) {
                                (
                                    tint,
                                    CellBorders {
                                        left: Some(BorderSpec { width_pt: 3.0, color: acc }),
                                        ..CellBorders::default()
                                    },
                                )
                            } else {
                                (QUOTE_BG, CellBorders::default())
                            };
                            (
                                ParaFmt {
                                    style: 7,
                                    left_in: (quote_depth as f32) * 0.22,
                                    shading: Some(bg),
                                    pborders: left_bdr,
                                    callout: ck,
                                    space_before: 4.0,
                                    space_after: MD_GAP,
                                    line_spacing: MD_LINE_SPACING,
                                    ..ParaFmt::default()
                                },
                                quote_chr,
                            )
                        } else if !list_stack.is_empty() {
                            let lvl = list_stack.len().saturating_sub(1).min(8) as u8;
                            (
                                ParaFmt {
                                    left_in: (lvl as f32 + 1.0) * 0.5,
                                    space_after: MD_GAP,
                                    line_spacing: MD_LINE_SPACING,
                                    ..ParaFmt::default()
                                },
                                base,
                            )
                        } else {
                            (
                                ParaFmt {
                                    space_after: MD_GAP,
                                    line_spacing: MD_LINE_SPACING,
                                    ..ParaFmt::default()
                                },
                                base,
                            )
                        };
                        cur_para = Some(Para::new(chr, fmt));
                        style_stack.push(chr);
                        para_pushed_style.push(true);
                    }
                }
                Tag::Heading { level, .. } => {
                    flush_para(&mut doc, &mut cur_para);
                    let (chr, fmt) = heading_spec(level, doc.paras.is_empty());
                    cur_para = Some(Para::new(chr, fmt));
                    style_stack.push(chr);
                }
                Tag::BlockQuote(kind_opt) => {
                    flush_para(&mut doc, &mut cur_para);
                    quote_depth += 1;
                    let ck = match kind_opt {
                        Some(pulldown_cmark::BlockQuoteKind::Note) => 1,
                        Some(pulldown_cmark::BlockQuoteKind::Tip) => 2,
                        Some(pulldown_cmark::BlockQuoteKind::Important) => 3,
                        Some(pulldown_cmark::BlockQuoteKind::Warning) => 4,
                        Some(pulldown_cmark::BlockQuoteKind::Caution) => 5,
                        None => 0,
                    };
                    callout_stack.push(ck);
                }
                Tag::CodeBlock(kind) => {
                    flush_para(&mut doc, &mut cur_para);
                    in_code_block = true;
                    cur_code_lang = match kind {
                        pulldown_cmark::CodeBlockKind::Fenced(info) => {
                            crate::syntax::CodeLang::from_fence(&info) as u8
                        }
                        pulldown_cmark::CodeBlockKind::Indented => 0,
                    };
                    code_buf.clear();
                }
                Tag::List(start_opt) => {
                    if cur_para.is_some() {
                        flush_para(&mut doc, &mut cur_para);
                        pending_item_open = false;
                    }
                    let lvl = list_stack.len().min(8);
                    let (kind, list_id) = match start_opt {
                        Some(start) => {
                            let lid = if start != 1 {
                                let def_id = doc.list_defs.len() as u16 + 1;
                                let levels = (0..9)
                                    .map(|n| ListLevel {
                                        fmt: NumFmt::Decimal,
                                        text: format!("%{}.", n + 1),
                                        start: if n == lvl { start as u32 } else { 1 },
                                        left_in: n as f32 * 0.5 + 0.25,
                                        first_in: -0.25,
                                        ..ListLevel::default()
                                    })
                                    .collect();
                                doc.list_defs.push(ListDef { id: def_id, levels });
                                def_id
                            } else {
                                0
                            };
                            (ListKind::Number, lid)
                        }
                        None => (ListKind::Bullet, 0),
                    };
                    list_stack.push(ListState { kind, list_id });
                }
                Tag::Item => {
                    flush_para(&mut doc, &mut cur_para);
                    let (p, chr) = open_item_para(&list_stack, quote_depth, base, quote_chr);
                    cur_para = Some(p);
                    style_stack.push(chr);
                    pending_item_open = true;
                }
                Tag::Table(aligns) => {
                    flush_para(&mut doc, &mut cur_para);
                    let mapped = aligns
                        .into_iter()
                        .map(|a| match a {
                            Alignment::Center => Align::Center,
                            Alignment::Right => Align::Right,
                            Alignment::Left | Alignment::None => Align::Left,
                        })
                        .collect();
                    table = Some(TableBuilder {
                        aligns: mapped,
                        ..Default::default()
                    });
                }
                Tag::TableHead => {
                    if let Some(tb) = table.as_mut() {
                        tb.in_head = true;
                        tb.cur_row.clear();
                    }
                }
                Tag::TableRow => {
                    if let Some(tb) = table.as_mut() {
                        tb.cur_row.clear();
                    }
                }
                Tag::TableCell => {
                    if let Some(tb) = table.as_mut() {
                        tb.in_cell = true;
                        tb.cur_cell.clear();
                        let mut st = CharStyle {
                            size: 10.0,
                            ..base
                        };
                        if tb.in_head {
                            st.bold = true;
                            st.color = HEADING_TEXT;
                        }
                        style_stack.push(st);
                    }
                }
                Tag::FootnoteDefinition(label) => {
                    flush_para(&mut doc, &mut cur_para);
                    let mut p = Para::new(
                        CharStyle { size: 9.5, ..base },
                        ParaFmt {
                            space_after: 4.0,
                            line_spacing: MD_LINE_SPACING,
                            left_in: 0.25,
                            first_in: -0.25,
                            ..ParaFmt::default()
                        },
                    );
                    let prefix = format!("[{label}] ");
                    push_styled_str(
                        &mut p.text,
                        &mut p.styles,
                        &prefix,
                        CharStyle {
                            size: 9.5,
                            bold: true,
                            ..base
                        },
                    );
                    cur_para = Some(p);
                    style_stack.push(CharStyle { size: 9.5, ..base });
                }
                Tag::Strong => {
                    let mut st = *style_stack.last().unwrap_or(&base);
                    st.bold = true;
                    style_stack.push(st);
                }
                Tag::Emphasis => {
                    let mut st = *style_stack.last().unwrap_or(&base);
                    st.italic = true;
                    style_stack.push(st);
                }
                Tag::Strikethrough => {
                    let mut st = *style_stack.last().unwrap_or(&base);
                    st.strike = true;
                    style_stack.push(st);
                }
                Tag::Superscript => {
                    let mut st = *style_stack.last().unwrap_or(&base);
                    st.script = 1;
                    style_stack.push(st);
                }
                Tag::Subscript => {
                    let mut st = *style_stack.last().unwrap_or(&base);
                    st.script = -1;
                    style_stack.push(st);
                }
                Tag::Link { dest_url, .. } => {
                    let mut st = *style_stack.last().unwrap_or(&base);
                    st.link = doc.add_link(&dest_url);
                    st.color = LINK_BLUE;
                    style_stack.push(st);
                }
                Tag::Image { dest_url, .. } => {
                    pending_image = Some((dest_url.to_string(), String::new()));
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => {
                    let pushed = para_pushed_style.pop().unwrap_or(false);
                    if table.is_none() {
                        flush_para(&mut doc, &mut cur_para);
                        if pushed && style_stack.len() > 1 {
                            style_stack.pop();
                        }
                    }
                }
                TagEnd::Heading(_) => {
                    flush_para(&mut doc, &mut cur_para);
                    if style_stack.len() > 1 {
                        style_stack.pop();
                    }
                }
                TagEnd::BlockQuote(_) => {
                    flush_para(&mut doc, &mut cur_para);
                    quote_depth = quote_depth.saturating_sub(1);
                    callout_stack.pop();
                }
                TagEnd::CodeBlock => {
                    in_code_block = false;
                    let extra_left = (quote_depth as f32) * 0.22 + (list_stack.len() as f32) * 0.35;
                    push_code_block(&mut doc, &code_buf, extra_left, cur_code_lang);
                    cur_code_lang = 0;
                    code_buf.clear();
                }
                TagEnd::List(_) => {
                    flush_para(&mut doc, &mut cur_para);
                    list_stack.pop();
                    if list_stack.is_empty() {
                        if let Some(last) = doc.paras.last_mut() {
                            last.fmt.space_after = MD_GAP;
                        }
                    }
                }
                TagEnd::Item => {
                    flush_para(&mut doc, &mut cur_para);
                    pending_item_open = false;
                    if style_stack.len() > 1 {
                        style_stack.pop();
                    }
                }
                TagEnd::TableHead => {
                    if let Some(tb) = table.as_mut() {
                        tb.in_head = false;
                        if !tb.cur_row.is_empty() {
                            let row = std::mem::take(&mut tb.cur_row);
                            tb.rows.push(row);
                        }
                    }
                }
                TagEnd::TableRow => {
                    if let Some(tb) = table.as_mut() {
                        let row = std::mem::take(&mut tb.cur_row);
                        tb.rows.push(row);
                    }
                }
                TagEnd::TableCell => {
                    if let Some(tb) = table.as_mut() {
                        tb.in_cell = false;
                        let cell = std::mem::take(&mut tb.cur_cell);
                        tb.cur_row.push(cell);
                        if style_stack.len() > 1 {
                            style_stack.pop();
                        }
                    }
                }
                TagEnd::Table => {
                    if let Some(tb) = table.take() {
                        flush_table(&mut doc, tb);
                    }
                }
                TagEnd::FootnoteDefinition => {
                    flush_para(&mut doc, &mut cur_para);
                    if style_stack.len() > 1 {
                        style_stack.pop();
                    }
                }
                TagEnd::Strong
                | TagEnd::Emphasis
                | TagEnd::Strikethrough
                | TagEnd::Superscript
                | TagEnd::Subscript
                | TagEnd::Link => {
                    if style_stack.len() > 1 {
                        style_stack.pop();
                    }
                }
                TagEnd::Image => {
                    if let Some((url, alt)) = pending_image.take() {
                        if let Some(id) = add_image(&mut doc, &alt, &url, base_dir) {
                            let standalone = cur_para.as_ref().is_some_and(|p| p.text.is_empty());
                            if standalone {
                                cur_para = None;
                            } else {
                                flush_para(&mut doc, &mut cur_para);
                            }
                            doc.paras.push(Para::new(
                                base,
                                ParaFmt {
                                    image_id: id,
                                    space_before: 4.0,
                                    space_after: MD_GAP,
                                    ..ParaFmt::default()
                                },
                            ));
                        } else if !alt.is_empty() {
                            let st = *style_stack.last().unwrap_or(&base);
                            if let Some(tb) = table.as_mut().filter(|t| t.in_cell) {
                                for c in alt.chars() {
                                    tb.cur_cell.push((c, st));
                                }
                            } else if let Some(p) = cur_para.as_mut() {
                                push_styled_str(&mut p.text, &mut p.styles, &alt, st);
                            }
                        }
                    }
                }
                _ => {}
            },
            Event::TaskListMarker(checked) => {
                if let Some(p) = cur_para.as_mut() {
                    p.fmt.list = ListKind::Checklist;
                    p.fmt.checked = checked;
                }
            }
            Event::Text(text) => {
                if let Some((_, ref mut alt)) = pending_image {
                    alt.push_str(&text);
                } else if in_code_block {
                    code_buf.push_str(&text);
                } else {
                    let st = *style_stack.last().unwrap_or(&base);
                    if let Some(tb) = table.as_mut().filter(|t| t.in_cell) {
                        for c in text.chars() {
                            tb.cur_cell.push((c, st));
                        }
                    } else {
                        if cur_para.is_none() {
                            cur_para = Some(Para::new(
                                st,
                                ParaFmt {
                                    space_after: MD_GAP,
                                    line_spacing: MD_LINE_SPACING,
                                    ..ParaFmt::default()
                                },
                            ));
                        }
                        if let Some(p) = cur_para.as_mut() {
                            push_styled_str(&mut p.text, &mut p.styles, &text, st);
                        }
                    }
                }
            }
            Event::Code(code) => {
                if let Some((_, ref mut alt)) = pending_image {
                    alt.push_str(&code);
                } else {
                    let mut st = *style_stack.last().unwrap_or(&base);
                    st.font = code_font();
                    st.size = (st.size * 0.88).max(8.5);
                    st.highlight = Some(INLINE_CODE_BG);
                    if let Some(tb) = table.as_mut().filter(|t| t.in_cell) {
                        for c in code.chars() {
                            tb.cur_cell.push((c, st));
                        }
                    } else {
                        if cur_para.is_none() {
                            cur_para = Some(Para::new(
                                st,
                                ParaFmt {
                                    space_after: MD_GAP,
                                    line_spacing: MD_LINE_SPACING,
                                    ..ParaFmt::default()
                                },
                            ));
                        }
                        if let Some(p) = cur_para.as_mut() {
                            push_styled_str(&mut p.text, &mut p.styles, &code, st);
                        }
                    }
                }
            }
            Event::SoftBreak => {
                if let Some((_, ref mut alt)) = pending_image {
                    alt.push(' ');
                } else {
                    let st = *style_stack.last().unwrap_or(&base);
                    if let Some(tb) = table.as_mut().filter(|t| t.in_cell) {
                        tb.cur_cell.push((' ', st));
                    } else if let Some(p) = cur_para.as_mut() {
                        p.text.push(' ');
                        p.styles.push(st);
                    }
                }
            }
            Event::HardBreak => {
                let st = *style_stack.last().unwrap_or(&base);
                if let Some(tb) = table.as_mut().filter(|t| t.in_cell) {
                    tb.cur_cell.push(('\n', st));
                } else if let Some(p) = cur_para.as_mut() {
                    p.text.push('\n');
                    p.styles.push(st);
                }
            }
            Event::Rule => {
                flush_para(&mut doc, &mut cur_para);
                doc.paras.push(Para::new(
                    base,
                    ParaFmt {
                        hr: true,
                        hr_color: Some(HEADING_RULE),
                        hr_width_pt: 1.0,
                        space_before: 8.0,
                        space_after: 8.0,
                        ..ParaFmt::default()
                    },
                ));
            }
            Event::FootnoteReference(label) => {
                let mut st = *style_stack.last().unwrap_or(&base);
                st.script = 1;
                let s = format!("[{label}]");
                if let Some(tb) = table.as_mut().filter(|t| t.in_cell) {
                    for c in s.chars() {
                        tb.cur_cell.push((c, st));
                    }
                } else if let Some(p) = cur_para.as_mut() {
                    push_styled_str(&mut p.text, &mut p.styles, &s, st);
                }
            }
            Event::InlineHtml(html) | Event::Html(html) => {
                let tag = html.trim().to_ascii_lowercase();
                match tag.as_str() {
                    "<u>" => {
                        let mut st = *style_stack.last().unwrap_or(&base);
                        st.underline = true;
                        style_stack.push(st);
                    }
                    "<mark>" => {
                        let mut st = *style_stack.last().unwrap_or(&base);
                        st.highlight = Some([254, 240, 138]);
                        style_stack.push(st);
                    }
                    "<sup>" => {
                        let mut st = *style_stack.last().unwrap_or(&base);
                        st.script = 1;
                        style_stack.push(st);
                    }
                    "<sub>" => {
                        let mut st = *style_stack.last().unwrap_or(&base);
                        st.script = -1;
                        style_stack.push(st);
                    }
                    "</u>" | "</mark>" | "</sup>" | "</sub>" => {
                        if style_stack.len() > 1 {
                            style_stack.pop();
                        }
                    }
                    "<br>" | "<br/>" | "<br />" => {
                        let st = *style_stack.last().unwrap_or(&base);
                        if let Some(tb) = table.as_mut().filter(|t| t.in_cell) {
                            tb.cur_cell.push(('\n', st));
                        } else if let Some(p) = cur_para.as_mut() {
                            p.text.push('\n');
                            p.styles.push(st);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    flush_para(&mut doc, &mut cur_para);
    if doc.paras.is_empty() {
        doc.paras.push(Para::new(base, ParaFmt::default()));
    }
    doc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_joins_wrapped_lines_and_reads_blocks() {
        let md = "# Title\n\nFirst line\nsecond line  \nhard break\n\n- a\n- b\n    - nested\n\n3. three\n4. four\n\n```\nfn main() {}\n```\n\n| A | B |\n|---|--:|\n| 1 | 2 |\n";
        let d = from_markdown(md);
        assert_eq!(d.paras[0].fmt.style, 4);
        assert_eq!(d.paras[1].string(), "First line second line\nhard break");
        assert_eq!(d.paras[2].fmt.list, ListKind::Bullet);
        assert_eq!(d.paras[4].fmt.indent, 1);
        assert_eq!(d.list_marker(5), "3.");
        assert_eq!(d.paras[7].string(), "fn main() {}");
        assert_eq!(d.tables.len(), 1);
        assert!(d.paras[8].styles[0].bold);
    }

    #[test]
    fn markdown_roundtrip_escapes_and_emphasis() {
        let md = "Some **bold** and *it* and a [link](https://x.y) with 2 \\* stars\n";
        let d = from_markdown(md);
        assert_eq!(
            d.paras[0].string(),
            "Some bold and it and a link with 2 * stars"
        );
        let back = to_markdown(&d);
        let d2 = from_markdown(&back);
        assert_eq!(d2.paras[0].string(), d.paras[0].string());
        assert!(d2.paras[0].styles[5].bold);
    }

    #[test]
    fn markdown_gfm_reference_links_tasklists_escaped_pipes_and_keep_next() {
        let md = "## Section\n\nSee [Rust][r], ~~old~~, <mark>hi</mark>, and note[^1].\n\n- [x] Done\n- [ ] Todo\n\n| Expr | Val |\n|---|---|\n| a \\| b | 1 |\n\n[r]: https://www.rust-lang.org\n\n[^1]: Footnote body\n";
        let d = from_markdown(md);
        assert!(d.paras[0].fmt.keep_next, "headings set keep_next");
        assert!(d.links.iter().any(|u| u == "https://www.rust-lang.org"), "reference link resolved");
        assert!(d.paras.iter().any(|p| p.fmt.list == ListKind::Checklist && p.fmt.checked && p.string() == "Done"));
        assert!(d.paras.iter().any(|p| p.fmt.list == ListKind::Checklist && !p.fmt.checked && p.string() == "Todo"));
        assert!(d.paras.iter().any(|p| p.fmt.table_id > 0 && p.string() == "a | b"), "escaped pipe inside GFM table cell");
        assert!(d.tables[0].rows[0].is_header, "GFM table header row marked as repeating header");
        assert!(d.paras.iter().any(|p| p.string().contains("Footnote body")));
    }

    #[test]
    fn markdown_gfm_headings_quotes_proportional_tables_and_local_images() {
        let md = "\
# Main Title

> **Version 1.0** — Upright callout quote.

## Section Two

### Upright Subsection (`Ctrl+K`)

1. First item
   - Nested bullet
2. Second item

| Shortcut | Action |
| :--- | :--- |
| **`F3`** | Open File / Disk Browser with a much longer description column |
| **`F5`** | Build and instantly deploy binary over HTTP DMA |
";
        let d = from_markdown(md);
        // H1 has bottom rule and 22pt bold
        assert_eq!(d.paras[0].fmt.style, 4);
        assert!(d.paras[0].fmt.pborders.bottom.is_some());
        assert_eq!(d.paras[0].styles[0].size, 22.0);
        // Blockquote is upright (not italic) and styled as Quote (7)
        assert_eq!(d.paras[1].fmt.style, 7);
        assert!(!d.paras[1].styles[0].italic);
        assert!(d.paras[1].styles[0].bold);
        // H2 has bottom rule; H3 is upright (not italic) and inline code is scaled down
        let h2 = d.paras.iter().find(|p| p.string() == "Section Two").unwrap();
        assert!(h2.fmt.pborders.bottom.is_some());
        let h3 = d.paras.iter().find(|p| p.string().starts_with("Upright Subsection")).unwrap();
        assert!(!h3.styles[0].italic);
        let code_idx = h3.string().find("Ctrl+K").unwrap();
        assert!(h3.styles[code_idx].size < h3.styles[0].size);
        // Ordered list numbering continues across nested bullets
        let second_idx = d.paras.iter().position(|p| p.string() == "Second item").unwrap();
        assert_eq!(d.list_marker(second_idx), "2.");
        // Table gives the wide Action column significantly more width than Shortcut
        assert_eq!(d.tables.len(), 1);
        let cols = &d.tables[0].grid_cols_in;
        assert_eq!(cols.len(), 2);
        assert!(cols[1] > cols[0] * 1.4, "expected Action column wider than Shortcut: {cols:?}");
        assert!(d.tables[0].rows[0].cant_split);
    }

    #[test]
    fn markdown_callouts_and_fenced_code_lang_roundtrip() {
        let src = "> [!WARNING]\n> Watch out for edge cases.\n\n```rust\nfn main() { let x = 42; }\n```\n";
        let d = from_markdown(src);
        let warn = d.paras.iter().find(|p| p.string().contains("Watch out")).expect("warning para");
        assert_eq!(warn.fmt.callout, 4);
        assert!(warn.fmt.pborders.left.is_some());
        let code = d.paras.iter().find(|p| p.string().contains("fn main")).expect("code para");
        assert_eq!(code.fmt.code_lang, crate::syntax::CodeLang::Rust as u8);

        let md = to_markdown(&d);
        assert!(md.contains("> [!WARNING]"), "expected GFM callout tag in:\n{md}");
        assert!(md.contains("```rust"), "expected fenced rust lang in:\n{md}");
    }
}
