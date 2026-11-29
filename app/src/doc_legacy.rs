//! Native Microsoft Word 97–2003 (`.doc`, MS-DOC / OLE2 CFBF) reader and writer.
//!
//! Pure-Rust, zero external dependencies, 100% offline:
//! - Parses OLE2 Compound File Binary Format (CFBF v3 & v4, including Mini-FAT streams).
//! - Reads MS-DOC File Information Block (FIB), Piece Table (`CLX` / `PlcPcd`, both
//!   compressed CP1252 and UTF-16LE pieces), `CHPX` character formatting (bold, italic,
//!   underline, strikethrough, font size, RGB/legacy colors), `PAPX` paragraph formatting
//!   (alignment, heading outline level, spacing), page breaks, hyperlinks, and tables.
//! - Transparently handles `.doc` files that are actually RTF (`{\rtf`) or DOCX (`PK\x03\x04`)
//!   saved with a `.doc` extension.
//! - Writes spec-compliant OLE2/CFBF Word 97–2003 `.doc` binaries with UTF-16LE text,
//!   Piece Table, `CHPX` FKP pages, and `PAPX` FKP pages.

use std::collections::HashMap;

use crate::doc::{Align, CharStyle, Document, Para, ParaFmt, DEFAULT_FONT, DEFAULT_SIZE};

const CFBF_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const FREESECT: u32 = 0xFFFF_FFFF;
const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
const FATSECT: u32 = 0xFFFF_FFFD;

// ───────────────────────── Little-endian helpers ─────────────────────────

fn u16_le(b: &[u8], off: usize) -> u16 {
    if off + 2 > b.len() {
        return 0;
    }
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn u32_le(b: &[u8], off: usize) -> u32 {
    if off + 4 > b.len() {
        return 0;
    }
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn u64_le(b: &[u8], off: usize) -> u64 {
    if off + 8 > b.len() {
        return 0;
    }
    u64::from_le_bytes([
        b[off],
        b[off + 1],
        b[off + 2],
        b[off + 3],
        b[off + 4],
        b[off + 5],
        b[off + 6],
        b[off + 7],
    ])
}

fn put_u16(b: &mut [u8], off: usize, v: u16) {
    b[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

fn put_u32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn cp1252_char(byte: u8) -> char {
    match byte {
        0x80 => '\u{20AC}',
        0x82 => '\u{201A}',
        0x83 => '\u{0192}',
        0x84 => '\u{201E}',
        0x85 => '\u{2026}',
        0x86 => '\u{2020}',
        0x87 => '\u{2021}',
        0x88 => '\u{02C6}',
        0x89 => '\u{2030}',
        0x8A => '\u{0160}',
        0x8B => '\u{2039}',
        0x8C => '\u{0152}',
        0x8E => '\u{017D}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        0x98 => '\u{02DC}',
        0x99 => '\u{2122}',
        0x9A => '\u{0161}',
        0x9B => '\u{203A}',
        0x9C => '\u{0153}',
        0x9E => '\u{017E}',
        0x9F => '\u{0178}',
        b => b as char,
    }
}

fn legacy_word_color(ico: u8) -> Option<[u8; 3]> {
    match ico {
        1 => Some([0, 0, 0]),
        2 => Some([0, 0, 255]),
        3 => Some([0, 255, 255]),
        4 => Some([0, 255, 0]),
        5 => Some([255, 0, 255]),
        6 => Some([255, 0, 0]),
        7 => Some([255, 255, 0]),
        8 => Some([255, 255, 255]),
        9 => Some([0, 0, 128]),
        10 => Some([0, 128, 128]),
        11 => Some([0, 128, 0]),
        12 => Some([128, 0, 128]),
        13 => Some([128, 0, 0]),
        14 => Some([128, 128, 0]),
        15 => Some([128, 128, 128]),
        16 => Some([192, 192, 192]),
        _ => None,
    }
}

// ───────────────────────── OLE2 / CFBF Reader ─────────────────────────

struct Cfbf {
    streams: HashMap<String, Vec<u8>>,
}

impl Cfbf {
    fn open(data: &[u8]) -> Result<Self, String> {
        if data.len() < 512 || data[..8] != CFBF_MAGIC {
            return Err("Not a valid OLE2 / Word 97-2003 (.doc) compound file.".into());
        }
        let major_ver = u16_le(data, 26);
        let sector_shift = u16_le(data, 30);
        let mini_sector_shift = u16_le(data, 32);
        if !(9..=12).contains(&sector_shift) {
            return Err(format!("Unsupported CFBF sector shift: {sector_shift}"));
        }
        let sector_size = 1usize << sector_shift;
        let mini_sector_size = 1usize << mini_sector_shift.clamp(6, 9);
        let dir_start = u32_le(data, 48);
        let mini_cutoff = u32_le(data, 56) as usize;
        let mini_fat_start = u32_le(data, 60);
        let difat_start = u32_le(data, 68);
        let num_difat_sectors = u32_le(data, 72) as usize;

        let sector_slice = |sid: u32| -> Option<&[u8]> {
            let off = (sid as usize + 1).checked_mul(sector_size)?;
            data.get(off..off + sector_size)
        };

        // 1. Collect FAT sector IDs from header DIFAT (109 entries) + DIFAT chain
        let mut fat_sids: Vec<u32> = Vec::new();
        for i in 0..109 {
            let sid = u32_le(data, 76 + i * 4);
            if sid == FREESECT || sid == ENDOFCHAIN {
                continue;
            }
            fat_sids.push(sid);
        }
        let mut cur_difat = difat_start;
        let mut difat_guard = 0usize;
        while cur_difat != ENDOFCHAIN
            && cur_difat != FREESECT
            && difat_guard < num_difat_sectors.max(1024)
        {
            difat_guard += 1;
            let Some(sec) = sector_slice(cur_difat) else { break };
            let entries = sector_size / 4 - 1;
            for i in 0..entries {
                let sid = u32_le(sec, i * 4);
                if sid != FREESECT && sid != ENDOFCHAIN {
                    fat_sids.push(sid);
                }
            }
            cur_difat = u32_le(sec, entries * 4);
        }

        // 2. Build full FAT table
        let mut fat: Vec<u32> = Vec::with_capacity(fat_sids.len() * (sector_size / 4));
        for &sid in &fat_sids {
            if let Some(sec) = sector_slice(sid) {
                for chunk in sec.chunks_exact(4) {
                    fat.push(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
                }
            }
        }

        let read_chain = |start: u32, max_len: Option<usize>| -> Vec<u8> {
            let mut out = Vec::new();
            let mut cur = start;
            let mut steps = 0usize;
            let limit = fat.len().max(1);
            while cur != ENDOFCHAIN && cur != FREESECT && steps < limit {
                steps += 1;
                if let Some(sec) = sector_slice(cur) {
                    out.extend_from_slice(sec);
                } else {
                    break;
                }
                if let Some(m) = max_len {
                    if out.len() >= m {
                        out.truncate(m);
                        break;
                    }
                }
                cur = fat.get(cur as usize).copied().unwrap_or(ENDOFCHAIN);
            }
            if let Some(m) = max_len {
                out.truncate(m);
            }
            out
        };

        // 3. Build Mini-FAT if present
        let mini_fat_raw = if mini_fat_start != ENDOFCHAIN && mini_fat_start != FREESECT {
            read_chain(mini_fat_start, None)
        } else {
            Vec::new()
        };
        let mini_fat: Vec<u32> = mini_fat_raw
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();

        // 4. Parse directory entries
        let dir_bytes = read_chain(dir_start, None);
        let mut root_mini_stream = Vec::new();
        let mut raw_entries: Vec<(String, u8, u32, usize)> = Vec::new();

        for entry in dir_bytes.chunks_exact(128) {
            let obj_type = entry[66];
            if obj_type == 0 {
                continue;
            }
            let name_len = (u16_le(entry, 64) as usize).min(64);
            let mut u16s = Vec::with_capacity(name_len / 2);
            for i in (0..name_len).step_by(2) {
                let ch = u16_le(entry, i);
                if ch == 0 {
                    break;
                }
                u16s.push(ch);
            }
            let name = String::from_utf16_lossy(&u16s);
            let start_sid = u32_le(entry, 116);
            let size = if major_ver >= 4 {
                u64_le(entry, 120) as usize
            } else {
                u32_le(entry, 120) as usize
            };
            if obj_type == 5 {
                // Root Entry holds the Mini-Stream container
                if start_sid != ENDOFCHAIN && start_sid != FREESECT && size > 0 {
                    root_mini_stream = read_chain(start_sid, Some(size));
                }
            } else if obj_type == 2 {
                raw_entries.push((name, obj_type, start_sid, size));
            }
        }

        // 5. Extract all named streams
        let mut streams = HashMap::new();
        for (name, _ty, start_sid, size) in raw_entries {
            if size == 0 || start_sid == ENDOFCHAIN || start_sid == FREESECT {
                streams.insert(name, Vec::new());
                continue;
            }
            let bytes = if size < mini_cutoff && !root_mini_stream.is_empty() && !mini_fat.is_empty() {
                let mut out = Vec::with_capacity(size);
                let mut cur = start_sid;
                let mut steps = 0usize;
                let limit = mini_fat.len().max(1);
                while cur != ENDOFCHAIN && cur != FREESECT && steps < limit && out.len() < size {
                    steps += 1;
                    let off = (cur as usize).saturating_mul(mini_sector_size);
                    if let Some(chunk) = root_mini_stream.get(off..off + mini_sector_size) {
                        out.extend_from_slice(chunk);
                    } else {
                        break;
                    }
                    cur = mini_fat.get(cur as usize).copied().unwrap_or(ENDOFCHAIN);
                }
                out.truncate(size);
                out
            } else {
                read_chain(start_sid, Some(size))
            };
            streams.insert(name, bytes);
        }

        Ok(Self { streams })
    }

    fn get(&self, name: &str) -> Option<&[u8]> {
        self.streams
            .get(name)
            .or_else(|| {
                self.streams
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v)
            })
            .map(Vec::as_slice)
    }
}

// ───────────────────────── OLE2 / CFBF Writer ─────────────────────────

fn write_cfbf(streams: &[(&str, &[u8])]) -> Vec<u8> {
    const SEC: usize = 512;
    const MIN_REGULAR_STREAM: usize = 4096;

    // Pad every stream to >= 4096 bytes so all streams live in regular FAT sectors
    let mut padded: Vec<(&str, Vec<u8>, usize)> = Vec::with_capacity(streams.len());
    for &(name, data) in streams {
        let orig_len = data.len();
        let alloc_len = orig_len.max(MIN_REGULAR_STREAM);
        let sectors = alloc_len.div_ceil(SEC);
        let mut buf = vec![0u8; sectors * SEC];
        buf[..orig_len].copy_from_slice(data);
        padded.push((name, buf, orig_len));
    }

    // Layout:
    // Sector 0: Directory sector (holds up to 4 entries: Root + up to 3 streams)
    // Sectors 1..1+stream_sectors: stream data sectors
    // Remaining sectors: FAT sectors (and DIFAT if > 109 FAT sectors)
    let dir_sid: u32 = 0;
    let mut next_sid: u32 = 1;
    let mut stream_starts: Vec<u32> = Vec::with_capacity(padded.len());
    let mut stream_sec_counts: Vec<u32> = Vec::with_capacity(padded.len());

    for (_, buf, _) in &padded {
        let count = (buf.len() / SEC) as u32;
        stream_starts.push(next_sid);
        stream_sec_counts.push(count);
        next_sid += count;
    }

    // Determine how many FAT sectors we need (128 u32 entries per 512B sector)
    let data_plus_dir_sectors = next_sid as usize;
    let mut num_fat_sectors = 1usize;
    loop {
        let total = data_plus_dir_sectors + num_fat_sectors;
        let needed = total.div_ceil(128);
        if needed <= num_fat_sectors {
            break;
        }
        num_fat_sectors = needed;
    }

    let fat_start_sid = next_sid;
    let total_sectors = data_plus_dir_sectors + num_fat_sectors;

    // Build FAT table
    let mut fat = vec![FREESECT; num_fat_sectors * 128];
    fat[dir_sid as usize] = ENDOFCHAIN;
    for (&start, &count) in stream_starts.iter().zip(stream_sec_counts.iter()) {
        for i in 0..count {
            let sid = (start + i) as usize;
            fat[sid] = if i + 1 < count { start + i + 1 } else { ENDOFCHAIN };
        }
    }
    for i in 0..num_fat_sectors {
        fat[fat_start_sid as usize + i] = FATSECT;
    }

    // Build Directory sector (128 bytes per entry)
    let mut dir_sec = vec![0u8; SEC];
    let write_dir_entry = |sec: &mut [u8],
                           idx: usize,
                           name: &str,
                           obj_type: u8,
                           color: u8,
                           left: u32,
                           right: u32,
                           child: u32,
                           start_sid: u32,
                           size: u32| {
        let base = idx * 128;
        let utf16: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let byte_len = (utf16.len() * 2).min(64);
        for (i, &u) in utf16.iter().take(32).enumerate() {
            put_u16(sec, base + i * 2, u);
        }
        put_u16(sec, base + 64, byte_len as u16);
        sec[base + 66] = obj_type;
        sec[base + 67] = color; // 0 = red, 1 = black
        put_u32(sec, base + 68, left);
        put_u32(sec, base + 72, right);
        put_u32(sec, base + 76, child);
        put_u32(sec, base + 116, start_sid);
        put_u32(sec, base + 120, size);
    };

    // Entry 0: Root Entry
    write_dir_entry(
        &mut dir_sec,
        0,
        "Root Entry",
        5,
        1,
        FREESECT,
        FREESECT,
        if padded.is_empty() { FREESECT } else { 1 },
        ENDOFCHAIN,
        0,
    );

    // Entries 1..=N: Streams chained via right sibling pointers (valid red-black tree for <= 3 streams)
    for (i, (name, _buf, orig_len)) in padded.iter().enumerate() {
        let entry_idx = i + 1;
        let right = if i + 1 < padded.len() {
            (entry_idx + 1) as u32
        } else {
            FREESECT
        };
        write_dir_entry(
            &mut dir_sec,
            entry_idx,
            name,
            2,
            if i % 2 == 0 { 1 } else { 0 },
            FREESECT,
            right,
            FREESECT,
            stream_starts[i],
            *orig_len as u32,
        );
    }

    // Build 512-byte CFBF Header
    let mut header = vec![0u8; SEC];
    header[..8].copy_from_slice(&CFBF_MAGIC);
    put_u16(&mut header, 24, 0x003E); // Minor version
    put_u16(&mut header, 26, 0x0003); // Major version 3 (512B sectors)
    put_u16(&mut header, 28, 0xFFFE); // Little-endian
    put_u16(&mut header, 30, 9); // Sector shift = 512B
    put_u16(&mut header, 32, 6); // Mini sector shift = 64B
    put_u32(&mut header, 44, num_fat_sectors as u32);
    put_u32(&mut header, 48, dir_sid);
    put_u32(&mut header, 56, MIN_REGULAR_STREAM as u32); // Mini stream cutoff = 4096
    put_u32(&mut header, 60, ENDOFCHAIN); // No Mini-FAT
    put_u32(&mut header, 64, 0);
    put_u32(&mut header, 68, ENDOFCHAIN); // No extra DIFAT
    put_u32(&mut header, 72, 0);
    for i in 0..109 {
        let sid = if i < num_fat_sectors {
            fat_start_sid + i as u32
        } else {
            FREESECT
        };
        put_u32(&mut header, 76 + i * 4, sid);
    }

    // Assemble final output
    let mut out = Vec::with_capacity((total_sectors + 1) * SEC);
    out.extend_from_slice(&header);
    out.extend_from_slice(&dir_sec);
    for (_, buf, _) in padded {
        out.extend_from_slice(&buf);
    }
    for &entry in &fat {
        out.extend_from_slice(&entry.to_le_bytes());
    }
    out
}

// ───────────────────────── MS-DOC Reader ─────────────────────────

#[derive(Clone, Debug)]
struct ChpRun {
    fc_start: u32,
    fc_end: u32,
    style: CharStyle,
}

#[derive(Clone, Debug)]
struct PapRun {
    fc_start: u32,
    fc_end: u32,
    align: Option<Align>,
    style_idx: Option<usize>,
    space_before: Option<f32>,
    space_after: Option<f32>,
}

fn sprm_operand_len(sprm: u16, grpprl: &[u8], pos: usize) -> usize {
    let spra = (sprm >> 13) & 0x7;
    match spra {
        0 | 1 => 1,
        2 | 4 | 5 => 2,
        3 => 4,
        7 => 3,
        6 => {
            // Variable length: first byte is length (except sprmTDefTable 0xD608 which is u16)
            if sprm == 0xD608 {
                u16_le(grpprl, pos) as usize + 1
            } else {
                grpprl.get(pos).copied().unwrap_or(0) as usize + 1
            }
        }
        _ => 1,
    }
}

fn parse_chp_grpprl(grpprl: &[u8]) -> CharStyle {
    let mut st = CharStyle::default();
    let mut pos = 0usize;
    while pos + 2 <= grpprl.len() {
        let sprm = u16_le(grpprl, pos);
        pos += 2;
        let op_len = sprm_operand_len(sprm, grpprl, pos);
        if pos + op_len > grpprl.len() {
            break;
        }
        match sprm {
            0x0835 => st.bold = grpprl[pos] != 0,
            0x0836 => st.italic = grpprl[pos] != 0,
            0x0837 => st.strike = grpprl[pos] != 0,
            0x2A3E => st.underline = grpprl[pos] != 0,
            0x4A43 => {
                let hps = u16_le(grpprl, pos);
                if hps >= 8 && hps <= 288 {
                    st.size = hps as f32 / 2.0;
                }
            }
            0x2A42 => {
                if let Some(rgb) = legacy_word_color(grpprl[pos]) {
                    st.color = rgb;
                }
            }
            0x6870 => {
                if op_len >= 4 {
                    st.color = [grpprl[pos], grpprl[pos + 1], grpprl[pos + 2]];
                }
            }
            0x2A0C => {
                st.highlight = legacy_word_color(grpprl[pos]);
            }
            _ => {}
        }
        pos += op_len;
    }
    st
}

fn parse_pap_grpprl(grpprl: &[u8]) -> (Option<Align>, Option<usize>, Option<f32>, Option<f32>) {
    let mut align = None;
    let mut style_idx = None;
    let mut space_before = None;
    let mut space_after = None;
    let mut pos = 0usize;
    while pos + 2 <= grpprl.len() {
        let sprm = u16_le(grpprl, pos);
        pos += 2;
        let op_len = sprm_operand_len(sprm, grpprl, pos);
        if pos + op_len > grpprl.len() {
            break;
        }
        match sprm {
            0x2403 | 0x2461 => {
                align = match grpprl[pos] {
                    0 => Some(Align::Left),
                    1 => Some(Align::Center),
                    2 => Some(Align::Right),
                    3 | 4 => Some(Align::Justify),
                    _ => None,
                };
            }
            0x2640 => {
                let lvl = grpprl[pos] as usize;
                if lvl <= 5 {
                    style_idx = Some(lvl + 1); // 1..=6 -> Heading 1..=6
                }
            }
            0xA413 => {
                space_before = Some(u16_le(grpprl, pos) as f32 / 20.0);
            }
            0xA414 => {
                space_after = Some(u16_le(grpprl, pos) as f32 / 20.0);
            }
            _ => {}
        }
        pos += op_len;
    }
    (align, style_idx, space_before, space_after)
}

fn parse_chpx_runs(word_doc: &[u8], table_stm: &[u8], fc_plcf: u32, lcb_plcf: u32) -> Vec<ChpRun> {
    let mut runs = Vec::new();
    if lcb_plcf < 12 {
        return runs;
    }
    let start = fc_plcf as usize;
    let end = start.saturating_add(lcb_plcf as usize);
    let Some(plcf) = table_stm.get(start..end) else {
        return runs;
    };
    // PlcfbteChpx: (n + 1) u32 FCs followed by n u32 PnBteChpx (page numbers in WordDocument)
    let n = (plcf.len().saturating_sub(4)) / 8;
    let pn_base = (n + 1) * 4;
    for i in 0..n {
        let pn = (u32_le(plcf, pn_base + i * 4) & 0x003F_FFFF) as usize;
        let page_off = pn.saturating_mul(512);
        let Some(page) = word_doc.get(page_off..page_off + 512) else {
            continue;
        };
        let crun = page[511] as usize;
        if crun == 0 || (crun + 1) * 4 + crun > 511 {
            continue;
        }
        let rgb_base = (crun + 1) * 4;
        for r in 0..crun {
            let fc_a = u32_le(page, r * 4);
            let fc_b = u32_le(page, (r + 1) * 4);
            let b_off = page[rgb_base + r] as usize * 2;
            let style = if b_off > 0 && b_off < 511 {
                let cb = page[b_off] as usize;
                if b_off + 1 + cb <= 511 {
                    parse_chp_grpprl(&page[b_off + 1..b_off + 1 + cb])
                } else {
                    CharStyle::default()
                }
            } else {
                CharStyle::default()
            };
            if fc_b > fc_a {
                runs.push(ChpRun {
                    fc_start: fc_a,
                    fc_end: fc_b,
                    style,
                });
            }
        }
    }
    runs
}

fn parse_papx_runs(word_doc: &[u8], table_stm: &[u8], fc_plcf: u32, lcb_plcf: u32) -> Vec<PapRun> {
    let mut runs = Vec::new();
    if lcb_plcf < 12 {
        return runs;
    }
    let start = fc_plcf as usize;
    let end = start.saturating_add(lcb_plcf as usize);
    let Some(plcf) = table_stm.get(start..end) else {
        return runs;
    };
    let n = (plcf.len().saturating_sub(4)) / 8;
    let pn_base = (n + 1) * 4;
    for i in 0..n {
        let pn = (u32_le(plcf, pn_base + i * 4) & 0x003F_FFFF) as usize;
        let page_off = pn.saturating_mul(512);
        let Some(page) = word_doc.get(page_off..page_off + 512) else {
            continue;
        };
        let crun = page[511] as usize;
        if crun == 0 || (crun + 1) * 4 + crun * 13 > 511 {
            continue;
        }
        let bx_base = (crun + 1) * 4;
        for r in 0..crun {
            let fc_a = u32_le(page, r * 4);
            let fc_b = u32_le(page, (r + 1) * 4);
            // Each BX entry is 13 bytes; first byte * 2 is offset of PapxInFkp
            let b_off = page[bx_base + r * 13] as usize * 2;
            if b_off > 0 && b_off + 2 < 511 {
                let cb_byte = page[b_off] as usize;
                let (grp_start, grp_len) = if cb_byte == 0 {
                    // Extended form: next byte * 2 is length of (istd + grpprl)
                    let ext_bytes = page.get(b_off + 1).copied().unwrap_or(0) as usize * 2;
                    (b_off + 4, ext_bytes.saturating_sub(2))
                } else {
                    // Normal form: cb_byte * 2 - 1 bytes of (istd + grpprl)
                    let total = cb_byte * 2 - 1;
                    (b_off + 3, total.saturating_sub(2))
                };
                if grp_start + grp_len <= 511 {
                    let (align, style_idx, space_before, space_after) =
                        parse_pap_grpprl(&page[grp_start..grp_start + grp_len]);
                    if fc_b > fc_a {
                        runs.push(PapRun {
                            fc_start: fc_a,
                            fc_end: fc_b,
                            align,
                            style_idx,
                            space_before,
                            space_after,
                        });
                    }
                }
            }
        }
    }
    runs
}

/// Parses a `.doc` file (native Word 97–2003 OLE2 binary, or RTF/DOCX renamed to `.doc`)
/// into an editable Syllabary `Document`.
pub fn read(data: &[u8]) -> Result<Document, String> {
    // 1. Sniff non-OLE2 formats commonly saved with a `.doc` extension
    if data.starts_with(b"{\\rtf") {
        let raw: String = data.iter().map(|&b| b as char).collect();
        return Ok(crate::doc::from_rtf(&raw));
    }
    if data.starts_with(b"PK\x03\x04") {
        return crate::docx::read(data);
    }
    if data.len() < 512 || data[..8] != CFBF_MAGIC {
        // Fallback: plain text file saved with `.doc` extension
        let text = crate::doc::decode_text(data);
        return Ok(crate::doc::from_plain(&text));
    }

    // 2. Open OLE2 CFBF container
    let cfbf = Cfbf::open(data)?;
    let word_doc = cfbf
        .get("WordDocument")
        .ok_or_else(|| "This OLE2 file does not contain a WordDocument stream.".to_string())?;
    if word_doc.len() < 0x1B0 {
        return Err("WordDocument stream is truncated.".into());
    }

    let w_ident = u16_le(word_doc, 0);
    if w_ident != 0xA5EC && w_ident != 0xA5DC {
        return Err(format!("Unrecognized Word binary signature: 0x{w_ident:04X}"));
    }

    let flags = u16_le(word_doc, 0x0A);
    let f_encrypted = (flags & 0x0100) != 0;
    if f_encrypted {
        return Err("This .doc file is password-protected/encrypted and cannot be opened.".into());
    }
    let table_name = if (flags & 0x0200) != 0 { "1Table" } else { "0Table" };
    let table_stm = cfbf.get(table_name).unwrap_or(&[]);

    let fc_min = u32_le(word_doc, 0x18);
    let ccp_text = u32_le(word_doc, 0x4C) as usize;
    let fc_plcfbte_chpx = u32_le(word_doc, 0x00FA);
    let lcb_plcfbte_chpx = u32_le(word_doc, 0x00FE);
    let fc_plcfbte_papx = u32_le(word_doc, 0x0102);
    let lcb_plcfbte_papx = u32_le(word_doc, 0x0106);
    let fc_clx = u32_le(word_doc, 0x01A2);
    let lcb_clx = u32_le(word_doc, 0x01A6);

    // 3. Extract character stream (char, byte offset fc in WordDocument)
    let mut chars_with_fc: Vec<(char, u32)> = Vec::new();
    let mut used_clx = false;

    if lcb_clx > 0 && (fc_clx as usize) + (lcb_clx as usize) <= table_stm.len() {
        let clx = &table_stm[fc_clx as usize..fc_clx as usize + lcb_clx as usize];
        let mut pos = 0usize;
        // Skip optional Prc (0x01) entries
        while pos < clx.len() && clx[pos] == 0x01 {
            if pos + 3 > clx.len() {
                break;
            }
            let cb = u16_le(clx, pos + 1) as usize;
            pos = pos.saturating_add(3 + cb);
        }
        // Parse Pcdt (0x02)
        if pos + 5 <= clx.len() && clx[pos] == 0x02 {
            let lcb_pcdt = u32_le(clx, pos + 1) as usize;
            let pcd_start = pos + 5;
            if pcd_start + lcb_pcdt <= clx.len() && lcb_pcdt >= 16 {
                let plc = &clx[pcd_start..pcd_start + lcb_pcdt];
                let n = (lcb_pcdt - 4) / 12;
                let pcd_base = (n + 1) * 4;
                used_clx = true;
                for i in 0..n {
                    let cp_a = u32_le(plc, i * 4) as usize;
                    let cp_b = u32_le(plc, (i + 1) * 4) as usize;
                    if cp_b <= cp_a {
                        continue;
                    }
                    let fc_raw = u32_le(plc, pcd_base + i * 8 + 2);
                    let compressed = (fc_raw & 0x4000_0000) != 0;
                    let fc_masked = fc_raw & 0x3FFF_FFFF;
                    let char_count = cp_b - cp_a;

                    if compressed {
                        let byte_off = (fc_masked / 2) as usize;
                        for k in 0..char_count {
                            if let Some(&b) = word_doc.get(byte_off + k) {
                                chars_with_fc.push((cp1252_char(b), (byte_off + k) as u32));
                            }
                        }
                    } else {
                        let byte_off = fc_masked as usize;
                        let mut k = 0usize;
                        while k < char_count {
                            let off = byte_off + k * 2;
                            if off + 2 > word_doc.len() {
                                break;
                            }
                            let u = u16_le(word_doc, off);
                            let ch = char::from_u32(u as u32).unwrap_or('\u{FFFD}');
                            chars_with_fc.push((ch, off as u32));
                            k += 1;
                        }
                    }
                }
            }
        }
    }

    // Fallback for non-complex / Word 6-95 files
    if !used_clx && ccp_text > 0 {
        let start = fc_min as usize;
        for k in 0..ccp_text {
            if let Some(&b) = word_doc.get(start + k) {
                chars_with_fc.push((cp1252_char(b), (start + k) as u32));
            }
        }
    }

    // Limit to main document body (`ccpText`), excluding footnotes/headers/comments tail
    if ccp_text > 0 && chars_with_fc.len() > ccp_text {
        chars_with_fc.truncate(ccp_text);
    }

    // 4. Parse CHPX and PAPX formatting runs
    let chp_runs = parse_chpx_runs(word_doc, table_stm, fc_plcfbte_chpx, lcb_plcfbte_chpx);
    let pap_runs = parse_papx_runs(word_doc, table_stm, fc_plcfbte_papx, lcb_plcfbte_papx);

    let style_at_fc = |fc: u32| -> CharStyle {
        for r in &chp_runs {
            if fc >= r.fc_start && fc < r.fc_end {
                return r.style.clone();
            }
        }
        CharStyle::default()
    };

    let pap_at_fc = |fc: u32| -> Option<&PapRun> {
        pap_runs.iter().find(|r| fc >= r.fc_start && fc < r.fc_end)
    };

    // 5. Build Syllabary Document (strip Word field instructions, preserve hyperlinks, page breaks, formatting)
    let mut doc = Document::default();
    doc.paras.clear();

    let mut cur_para = Para::new(CharStyle::default(), ParaFmt::default());
    let mut cur_para_fc: Option<u32> = None;
    let mut next_page_break = false;

    // Field state: 0 = normal, 1 = inside field instruction (\x13..\x14), 2 = inside field result (\x14..\x15)
    let mut field_depth = 0usize;
    let mut in_field_instr = false;
    let mut field_instr = String::new();
    let mut active_link: Option<String> = None;

    let flush_para = |doc: &mut Document,
                      cur: &mut Para,
                      para_fc: &mut Option<u32>,
                      next_pb: &mut bool| {
        if let Some(fc) = *para_fc {
            if let Some(pr) = pap_at_fc(fc) {
                if let Some(al) = pr.align {
                    cur.fmt.align = al;
                }
                if let Some(si) = pr.style_idx {
                    cur.fmt.style = si;
                }
                if let Some(sb) = pr.space_before {
                    cur.fmt.space_before = sb;
                }
                if let Some(sa) = pr.space_after {
                    cur.fmt.space_after = sa;
                }
            }
        }
        if *next_pb {
            cur.fmt.page_break_before = true;
            *next_pb = false;
        }
        doc.paras.push(std::mem::replace(
            cur,
            Para::new(CharStyle::default(), ParaFmt::default()),
        ));
        *para_fc = None;
    };

    for &(ch, fc) in &chars_with_fc {
        match ch {
            '\x13' => {
                field_depth += 1;
                in_field_instr = true;
                field_instr.clear();
            }
            '\x14' => {
                in_field_instr = false;
                let trimmed = field_instr.trim();
                if let Some(rest) = trimmed
                    .strip_prefix("HYPERLINK")
                    .or_else(|| trimmed.strip_prefix("hyperlink"))
                {
                    let url = rest.trim().trim_matches('"').trim();
                    if !url.is_empty() {
                        active_link = Some(url.to_string());
                    }
                }
            }
            '\x15' => {
                field_depth = field_depth.saturating_sub(1);
                if field_depth == 0 {
                    in_field_instr = false;
                    active_link = None;
                }
            }
            _ if in_field_instr => {
                field_instr.push(ch);
            }
            '\r' | '\n' => {
                cur_para_fc.get_or_insert(fc);
                flush_para(&mut doc, &mut cur_para, &mut cur_para_fc, &mut next_page_break);
            }
            '\x0C' => {
                if !cur_para.text.is_empty() {
                    cur_para_fc.get_or_insert(fc);
                    flush_para(&mut doc, &mut cur_para, &mut cur_para_fc, &mut next_page_break);
                }
                next_page_break = true;
            }
            '\x07' => {
                // Table cell / row delimiter: separate cells cleanly with a tab or flush empty row marker
                if !cur_para.text.is_empty() {
                    let st = style_at_fc(fc);
                    cur_para.text.push('\t');
                    cur_para.styles.push(st);
                } else {
                    flush_para(&mut doc, &mut cur_para, &mut cur_para_fc, &mut next_page_break);
                }
            }
            '\x0B' => {
                let st = style_at_fc(fc);
                cur_para_fc.get_or_insert(fc);
                cur_para.text.push(' ');
                cur_para.styles.push(st);
            }
            '\x01' | '\x02' | '\x05' | '\x08' => {
                // Inline object / footnote / annotation / drawn object anchor — skip control char
            }
            c if (c as u32) < 0x20 && c != '\t' => {}
            c => {
                let mut st = style_at_fc(fc);
                if let Some(ref url) = active_link {
                    st.link = doc.add_link(url);
                }
                cur_para_fc.get_or_insert(fc);
                cur_para.text.push(c);
                cur_para.styles.push(st);
            }
        }
    }

    if !cur_para.text.is_empty() || doc.paras.is_empty() {
        flush_para(&mut doc, &mut cur_para, &mut cur_para_fc, &mut next_page_break);
    }

    // Trim trailing empty paragraph that Word appends for its final `\r`
    if doc.paras.len() > 1
        && doc.paras.last().is_some_and(|p| p.text.is_empty() && !p.fmt.page_break_before)
    {
        doc.paras.pop();
    }

    Ok(doc)
}

// ───────────────────────── MS-DOC Writer ─────────────────────────

fn encode_chp_grpprl(st: &CharStyle) -> Vec<u8> {
    let mut g = Vec::new();
    if st.bold {
        g.extend_from_slice(&0x0835u16.to_le_bytes());
        g.push(1);
    }
    if st.italic {
        g.extend_from_slice(&0x0836u16.to_le_bytes());
        g.push(1);
    }
    if st.strike {
        g.extend_from_slice(&0x0837u16.to_le_bytes());
        g.push(1);
    }
    if st.underline {
        g.extend_from_slice(&0x2A3Eu16.to_le_bytes());
        g.push(1); // single underline
    }
    if (st.size - DEFAULT_SIZE).abs() > 0.1 {
        let hps = (st.size * 2.0).round().clamp(8.0, 288.0) as u16;
        g.extend_from_slice(&0x4A43u16.to_le_bytes());
        g.extend_from_slice(&hps.to_le_bytes());
    }
    if st.color != [0, 0, 0] {
        g.extend_from_slice(&0x6870u16.to_le_bytes());
        g.extend_from_slice(&[st.color[0], st.color[1], st.color[2], 0]);
    }
    g
}

fn encode_pap_grpprl(fmt: &ParaFmt) -> Vec<u8> {
    let mut g = Vec::new();
    let jc: u8 = match fmt.align {
        Align::Left => 0,
        Align::Center => 1,
        Align::Right => 2,
        Align::Justify => 3,
    };
    if jc != 0 {
        g.extend_from_slice(&0x2403u16.to_le_bytes());
        g.push(jc);
        g.extend_from_slice(&0x2461u16.to_le_bytes());
        g.push(jc);
    }
    let out_lvl: Option<u8> = if (1..=6).contains(&fmt.style) {
        Some((fmt.style - 1) as u8)
    } else {
        None
    };
    if let Some(lvl) = out_lvl {
        g.extend_from_slice(&0x2640u16.to_le_bytes());
        g.push(lvl);
    }
    if fmt.space_before > 0.1 {
        let dya = (fmt.space_before * 20.0).round().clamp(0.0, 31680.0) as u16;
        g.extend_from_slice(&0xA413u16.to_le_bytes());
        g.extend_from_slice(&dya.to_le_bytes());
    }
    if fmt.space_after > 0.1 {
        let dya = (fmt.space_after * 20.0).round().clamp(0.0, 31680.0) as u16;
        g.extend_from_slice(&0xA414u16.to_le_bytes());
        g.extend_from_slice(&dya.to_le_bytes());
    }
    g
}

/// Packs `(fc_start, fc_end, grpprl)` runs into 512-byte CHPX FKP pages.
fn build_chpx_fkps(runs: &[(u32, u32, Vec<u8>)]) -> Vec<(u32, u32, [u8; 512])> {
    let mut pages = Vec::new();
    let mut idx = 0usize;
    while idx < runs.len() {
        let mut page = [0u8; 512];
        let mut data_top = 511usize;
        let mut page_runs: Vec<(u32, u32, u8)> = Vec::new();

        while idx < runs.len() {
            let (a, b, ref g) = runs[idx];
            let next_crun = page_runs.len() + 1;
            let header_needed = (next_crun + 1) * 4 + next_crun;
            let chpx_needed = if g.is_empty() { 0 } else { (1 + g.len() + 1) & !1 };

            if header_needed + chpx_needed > data_top && !page_runs.is_empty() {
                break;
            }
            let b_off_word = if g.is_empty() || header_needed + chpx_needed > data_top {
                0u8
            } else {
                data_top -= chpx_needed;
                // Align to even byte offset
                data_top &= !1;
                page[data_top] = g.len() as u8;
                page[data_top + 1..data_top + 1 + g.len()].copy_from_slice(g);
                (data_top / 2) as u8
            };
            page_runs.push((a, b, b_off_word));
            idx += 1;
            if page_runs.len() >= 100 {
                break;
            }
        }

        if let (Some(first), Some(last)) = (page_runs.first(), page_runs.last()) {
            let crun = page_runs.len();
            for (r, &(a, _, _)) in page_runs.iter().enumerate() {
                put_u32(&mut page, r * 4, a);
            }
            put_u32(&mut page, crun * 4, last.1);
            let rgb_base = (crun + 1) * 4;
            for (r, &(_, _, b_off)) in page_runs.iter().enumerate() {
                page[rgb_base + r] = b_off;
            }
            page[511] = crun as u8;
            pages.push((first.0, last.1, page));
        }
    }
    pages
}

/// Packs `(fc_start, fc_end, grpprl)` paragraph runs into 512-byte PAPX FKP pages.
fn build_papx_fkps(runs: &[(u32, u32, Vec<u8>)]) -> Vec<(u32, u32, [u8; 512])> {
    let mut pages = Vec::new();
    let mut idx = 0usize;
    while idx < runs.len() {
        let mut page = [0u8; 512];
        let mut data_top = 511usize;
        let mut page_runs: Vec<(u32, u32, u8)> = Vec::new();

        while idx < runs.len() {
            let (a, b, ref g) = runs[idx];
            let next_crun = page_runs.len() + 1;
            let header_needed = (next_crun + 1) * 4 + next_crun * 13;
            // PapxInFkp: [cb_byte, istd_lo, istd_hi, grpprl...] padded to even length
            let payload_len = 2 + g.len();
            let cb_words = (payload_len + 1).div_ceil(2);
            let papx_needed = if g.is_empty() { 0 } else { cb_words * 2 };

            if header_needed + papx_needed > data_top && !page_runs.is_empty() {
                break;
            }
            let b_off_word = if g.is_empty() || header_needed + papx_needed > data_top {
                0u8
            } else {
                data_top -= papx_needed;
                data_top &= !1;
                page[data_top] = cb_words as u8;
                put_u16(&mut page, data_top + 1, 0); // istd = Normal
                page[data_top + 3..data_top + 3 + g.len()].copy_from_slice(g);
                (data_top / 2) as u8
            };
            page_runs.push((a, b, b_off_word));
            idx += 1;
            if page_runs.len() >= 28 {
                break;
            }
        }

        if let (Some(first), Some(last)) = (page_runs.first(), page_runs.last()) {
            let crun = page_runs.len();
            for (r, &(a, _, _)) in page_runs.iter().enumerate() {
                put_u32(&mut page, r * 4, a);
            }
            put_u32(&mut page, crun * 4, last.1);
            let bx_base = (crun + 1) * 4;
            for (r, &(_, _, b_off)) in page_runs.iter().enumerate() {
                page[bx_base + r * 13] = b_off;
            }
            page[511] = crun as u8;
            pages.push((first.0, last.1, page));
        }
    }
    pages
}

/// Serializes a Syllabary `Document` into a spec-compliant Microsoft Word 97–2003 (`.doc`)
/// OLE2/CFBF binary document.
pub fn write(doc: &Document) -> Vec<u8> {
    const FC_MIN: u32 = 0x0800; // 2048 bytes reserved for FIB

    // 1. Collect UTF-16LE text stream + CHPX / PAPX run ranges
    let mut text_u16: Vec<u16> = Vec::new();
    let mut chp_runs: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    let mut pap_runs: Vec<(u32, u32, Vec<u8>)> = Vec::new();

    let push_char_with_style = |text_u16: &mut Vec<u16>,
                                chp_runs: &mut Vec<(u32, u32, Vec<u8>)>,
                                ch: char,
                                st: &CharStyle| {
        let fc_start = FC_MIN + (text_u16.len() as u32) * 2;
        let mut buf = [0u16; 2];
        for &u in ch.encode_utf16(&mut buf).iter() {
            text_u16.push(u);
        }
        let fc_end = FC_MIN + (text_u16.len() as u32) * 2;
        let grpprl = encode_chp_grpprl(st);
        if let Some(last) = chp_runs.last_mut() {
            if last.1 == fc_start && last.2 == grpprl {
                last.1 = fc_end;
                return;
            }
        }
        chp_runs.push((fc_start, fc_end, grpprl));
    };

    let default_st = CharStyle::default();

    for para in &doc.paras {
        if para.fmt.page_break_before && !text_u16.is_empty() {
            push_char_with_style(&mut text_u16, &mut chp_runs, '\x0C', &default_st);
        }

        let p_fc_start = FC_MIN + (text_u16.len() as u32) * 2;
        for (i, &ch) in para.text.iter().enumerate() {
            let st = para.styles.get(i).unwrap_or(&default_st);
            push_char_with_style(&mut text_u16, &mut chp_runs, ch, st);
        }
        push_char_with_style(&mut text_u16, &mut chp_runs, '\r', &default_st);
        let p_fc_end = FC_MIN + (text_u16.len() as u32) * 2;
        pap_runs.push((p_fc_start, p_fc_end, encode_pap_grpprl(&para.fmt)));
    }

    if text_u16.is_empty() {
        push_char_with_style(&mut text_u16, &mut chp_runs, '\r', &default_st);
        pap_runs.push((FC_MIN, FC_MIN + 2, Vec::new()));
    }

    let ccp_text = text_u16.len() as u32;
    let fc_mac = FC_MIN + ccp_text * 2;

    // 2. Build WordDocument stream: FIB (0..0x0800) + UTF-16LE text + 512B-aligned CHPX & PAPX FKP pages
    let mut word_doc = vec![0u8; FC_MIN as usize];
    for u in &text_u16 {
        word_doc.extend_from_slice(&u.to_le_bytes());
    }
    // Pad to 512-byte boundary before FKP pages
    while word_doc.len() % 512 != 0 {
        word_doc.push(0);
    }

    let chpx_fkps = build_chpx_fkps(&chp_runs);
    let mut chpx_pns: Vec<(u32, u32, u32)> = Vec::with_capacity(chpx_fkps.len());
    for (a, b, page) in chpx_fkps {
        let pn = (word_doc.len() / 512) as u32;
        word_doc.extend_from_slice(&page);
        chpx_pns.push((a, b, pn));
    }

    let papx_fkps = build_papx_fkps(&pap_runs);
    let mut papx_pns: Vec<(u32, u32, u32)> = Vec::with_capacity(papx_fkps.len());
    for (a, b, page) in papx_fkps {
        let pn = (word_doc.len() / 512) as u32;
        word_doc.extend_from_slice(&page);
        papx_pns.push((a, b, pn));
    }

    // 3. Build 1Table stream: PlcfbteChpx + PlcfbtePapx + Clx (Piece Table)
    let mut table_stm: Vec<u8> = Vec::new();

    let fc_plcfbte_chpx = table_stm.len() as u32;
    if !chpx_pns.is_empty() {
        for &(a, _, _) in &chpx_pns {
            table_stm.extend_from_slice(&a.to_le_bytes());
        }
        table_stm.extend_from_slice(&chpx_pns.last().unwrap().1.to_le_bytes());
        for &(_, _, pn) in &chpx_pns {
            table_stm.extend_from_slice(&pn.to_le_bytes());
        }
    }
    let lcb_plcfbte_chpx = table_stm.len() as u32 - fc_plcfbte_chpx;

    let fc_plcfbte_papx = table_stm.len() as u32;
    if !papx_pns.is_empty() {
        for &(a, _, _) in &papx_pns {
            table_stm.extend_from_slice(&a.to_le_bytes());
        }
        table_stm.extend_from_slice(&papx_pns.last().unwrap().1.to_le_bytes());
        for &(_, _, pn) in &papx_pns {
            table_stm.extend_from_slice(&pn.to_le_bytes());
        }
    }
    let lcb_plcfbte_papx = table_stm.len() as u32 - fc_plcfbte_papx;

    // Clx: 0x02 (Pcdt) + lcb (16 bytes for 1 piece: 2 CPs [8B] + 1 PCD [8B])
    let fc_clx = table_stm.len() as u32;
    table_stm.push(0x02);
    table_stm.extend_from_slice(&16u32.to_le_bytes());
    table_stm.extend_from_slice(&0u32.to_le_bytes()); // cp[0] = 0
    table_stm.extend_from_slice(&ccp_text.to_le_bytes()); // cp[1] = ccpText
    // PCD (8 bytes): ab (u16=0), fc (u32=FC_MIN, fCompressed=0), prm (u16=0)
    table_stm.extend_from_slice(&0u16.to_le_bytes());
    table_stm.extend_from_slice(&FC_MIN.to_le_bytes());
    table_stm.extend_from_slice(&0u16.to_le_bytes());
    let lcb_clx = table_stm.len() as u32 - fc_clx;

    // 4. Populate FIB in WordDocument[0..0x0800]
    put_u16(&mut word_doc, 0x00, 0xA5EC); // wIdent (Word 97-2003)
    put_u16(&mut word_doc, 0x02, 0x00C1); // nFib (Word 97)
    put_u16(&mut word_doc, 0x06, 0x0409); // lid (en-US)
    put_u16(&mut word_doc, 0x0A, 0x0200); // flags: fWhichTblStm = 1 (1Table)
    put_u16(&mut word_doc, 0x0C, 0x00BF); // nFibBack
    put_u32(&mut word_doc, 0x18, FC_MIN); // fcMin
    put_u32(&mut word_doc, 0x1C, fc_mac); // fcMac
    put_u16(&mut word_doc, 0x20, 14); // csw (FibRgW97 = 14 u16s)
    put_u16(&mut word_doc, 0x3E, 22); // cslw (FibRgLw97 = 22 u32s)
    let cb_mac = word_doc.len() as u32;
    put_u32(&mut word_doc, 0x40, cb_mac); // cbMac
    put_u32(&mut word_doc, 0x4C, ccp_text); // ccpText
    put_u16(&mut word_doc, 0x98, 93); // cbRgFcLcb (Word 97 standard = 93 pairs)

    put_u32(&mut word_doc, 0x00FA, fc_plcfbte_chpx);
    put_u32(&mut word_doc, 0x00FE, lcb_plcfbte_chpx);
    put_u32(&mut word_doc, 0x0102, fc_plcfbte_papx);
    put_u32(&mut word_doc, 0x0106, lcb_plcfbte_papx);
    put_u32(&mut word_doc, 0x01A2, fc_clx);
    put_u32(&mut word_doc, 0x01A6, lcb_clx);

    let _ = DEFAULT_FONT;
    write_cfbf(&[("WordDocument", &word_doc), ("1Table", &table_stm)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_doc_roundtrip_preserves_text_formatting_headings_and_unicode() {
        let mut doc = Document::default();
        doc.paras.clear();

        let mut p1 = Para::new(CharStyle::default(), ParaFmt::default());
        p1.fmt.style = 1; // Heading 1
        p1.fmt.align = Align::Center;
        p1.fmt.space_after = 12.0;
        let h_st = CharStyle {
            bold: true,
            size: 20.0,
            color: [30, 64, 175],
            ..CharStyle::default()
        };
        for c in "Syllabary — Legacy .doc Test".chars() {
            p1.text.push(c);
            p1.styles.push(h_st.clone());
        }
        doc.paras.push(p1);

        let mut p2 = Para::new(CharStyle::default(), ParaFmt::default());
        p2.fmt.align = Align::Justify;
        let normal = CharStyle::default();
        let em = CharStyle {
            italic: true,
            underline: true,
            strike: true,
            color: [180, 30, 30],
            ..CharStyle::default()
        };
        for c in "Hello ".chars() {
            p2.text.push(c);
            p2.styles.push(normal.clone());
        }
        for c in "Word 97–2003!".chars() {
            p2.text.push(c);
            p2.styles.push(em.clone());
        }
        doc.paras.push(p2);

        let bytes = write(&doc);
        assert_eq!(&bytes[..8], &CFBF_MAGIC, "Output must be a valid OLE2/CFBF binary");

        let reloaded = read(&bytes).expect("parse generated .doc");
        assert_eq!(reloaded.paras.len(), 2);
        assert_eq!(
            reloaded.paras[0].text.iter().collect::<String>(),
            "Syllabary — Legacy .doc Test"
        );
        assert_eq!(reloaded.paras[0].fmt.style, 1);
        assert_eq!(reloaded.paras[0].fmt.align, Align::Center);
        assert!((reloaded.paras[0].fmt.space_after - 12.0).abs() < 0.5);
        assert!(reloaded.paras[0].styles[0].bold);
        assert!((reloaded.paras[0].styles[0].size - 20.0).abs() < 0.5);
        assert_eq!(reloaded.paras[0].styles[0].color, [30, 64, 175]);

        assert_eq!(
            reloaded.paras[1].text.iter().collect::<String>(),
            "Hello Word 97–2003!"
        );
        assert_eq!(reloaded.paras[1].fmt.align, Align::Justify);
        assert!(!reloaded.paras[1].styles[0].italic);
        assert!(reloaded.paras[1].styles[6].italic);
        assert!(reloaded.paras[1].styles[6].underline);
        assert!(reloaded.paras[1].styles[6].strike);
        assert_eq!(reloaded.paras[1].styles[6].color, [180, 30, 30]);
    }

    #[test]
    fn rtf_disguised_as_doc_opens_cleanly() {
        let rtf = br"{\rtf1\ansi{\b Bold} from WordPad}";
        let doc = read(rtf).expect("RTF saved as .doc should open");
        let text = doc.plain_text();
        assert!(text.contains("Bold") && text.contains("WordPad"));
    }
}
