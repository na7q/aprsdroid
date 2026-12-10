//! The COMPRESSION modes' formats: TEXT (dictionary code) and FILES (raw DEFLATE units).
//!
//! * **TEXT** — eight prefix-free dictionary tables, each with its own escape; every entry
//!   names the table the next symbol comes from (0 = stay). A stream starts in table 2.
//!   Every frame is its own bit-aligned block, opened by the 11-bit header (first block) or a
//!   3-bit prelude (start table minus one), padded to the byte boundary with the complement
//!   of the last code bit; the expander strips the trailing run of whichever bit the block
//!   ends on. [`TextTable`] holds the code ([`TextTable::builtin`]), [`decompress_text`]
//!   expands, [`TextCoder`] / [`TextStream`] encode.
//! * **FILES** — units of a 2-byte big-endian header (bit 15 = deflated, bits 0-14 = body
//!   length) and the body, raw DEFLATE or stored. [`decompress_files`] expands.
//!
//! [`blocks_of`] and [`expand_session`] take a session's frames (with
//! [`crate::frames::place_chunks`]'s placements) to the plaintext it delivered.

use crate::frames::{self, Frame, FrameKind, Placement};
use std::collections::HashMap;
use std::sync::OnceLock;

/// End-of-payload marker.
pub const MARKER: u8 = 0x14;
/// Bit 15 of a FILES unit header: the body is deflated.
pub const FILES_FLAG: u16 = 0x8000;
/// The body length the other fifteen bits can hold.
pub const FILES_MAX: u16 = 0x7fff;

/// One TEXT table: its escape (code word, next table) and its code words.
#[derive(Clone, Debug, Default)]
pub struct TextSubTable {
    pub escape: Option<String>,
    pub escape_next: u8,
    /// code word ('0'/'1' string) -> (symbol bytes, next table; 0 = stay).
    pub codes: HashMap<String, (Vec<u8>, u8)>,
    /// Code words in the table's order.
    pub order: Vec<String>,
    /// (shortest, longest) word, escape included.
    pub bounds: (usize, usize),
}

/// The TEXT code: eight dictionary tables with a context switch.
#[derive(Clone, Debug)]
pub struct TextTable {
    /// The 11 bits that open a stream's first block.
    pub header: String,
    /// The bits that open every later block.
    pub prelude: usize,
    /// The byte a block is padded out with.
    pub filler: u8,
    /// The table a stream starts in.
    pub start: u8,
    pub tables: HashMap<u8, TextSubTable>,
}

impl TextTable {
    /// Parse the line format of `data/text_code.txt`.
    pub fn parse(text: &str) -> Result<TextTable, String> {
        let mut t = TextTable { header: String::new(), prelude: 0, filler: 0, start: 0, tables: HashMap::new() };
        let hexb = |s: &str| -> Result<Vec<u8>, String> {
            if s == "-" {
                return Ok(vec![]);
            }
            (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| e.to_string())).collect()
        };
        for line in text.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            let num = |i: usize| -> Result<u64, String> { f.get(i).ok_or("short line")?.parse::<u64>().map_err(|e| e.to_string()) };
            match f.first().copied() {
                None | Some("#") => {}
                Some("header") => t.header = f[1].to_string(),
                Some("prelude") => t.prelude = num(1)? as usize,
                Some("filler") => t.filler = num(1)? as u8,
                Some("start") => t.start = num(1)? as u8,
                Some("table") => {
                    let e = t.tables.entry(num(1)? as u8).or_default();
                    e.escape = (f[2] != "-").then(|| f[2].to_string());
                    e.escape_next = num(3)? as u8;
                }
                Some("code") => {
                    let e = t.tables.entry(num(1)? as u8).or_default();
                    e.codes.insert(f[2].to_string(), (hexb(f[3])?, num(4)? as u8));
                    e.order.push(f[2].to_string());
                }
                Some(x) if x.starts_with('#') => {}
                Some(x) => return Err(format!("unknown line {x}")),
            }
        }
        for e in t.tables.values_mut() {
            let lens = e.codes.keys().map(|w| w.len()).chain(e.escape.iter().map(|w| w.len()));
            let (mut lo, mut hi) = (usize::MAX, 0);
            for l in lens {
                lo = lo.min(l);
                hi = hi.max(l);
            }
            e.bounds = (lo, hi);
        }
        Ok(t)
    }

    /// The TEXT code built into the crate.
    pub fn builtin() -> &'static TextTable {
        static T: OnceLock<TextTable> = OnceLock::new();
        T.get_or_init(|| TextTable::parse(include_str!("../data/text_code.txt")).expect("text_code.txt"))
    }
}

/// What a decompression managed: the plaintext and where, if anywhere, it stopped.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Expansion {
    pub data: Vec<u8>,
    /// Blocks fully consumed.
    pub blocks: usize,
    /// Blocks offered.
    pub total: usize,
    pub mode: String,
    /// Blocks after a lost one, left out rather than misplaced.
    pub dropped: usize,
    /// What each block expanded to.
    pub per_block: Vec<Vec<u8>>,
    /// (frame start, the plaintext that frame completed), in first-seen order.
    pub per_frame: Vec<(i64, Vec<u8>)>,
    /// FILES: (stream offset just past the unit, its plaintext), per unit that expanded.
    pub per_unit: Vec<(usize, Vec<u8>)>,
    /// FILES: the stream offset just past every unit.
    pub unit_ends: Vec<usize>,
    /// (frame start, where its bytes sit in the compressed structure), first-seen order.
    pub part_of: Vec<(i64, String)>,
}

fn omap_get<'a, T>(m: &'a mut Vec<(i64, T)>, k: i64, default: impl FnOnce() -> T) -> &'a mut T {
    let i = match m.iter().position(|(x, _)| *x == k) {
        Some(i) => i,
        None => {
            m.push((k, default()));
            m.len() - 1
        }
    };
    &mut m[i].1
}

impl Expansion {
    pub fn complete(&self) -> bool {
        self.blocks == self.total
    }

    pub fn summary(&self) -> String {
        format!(
            "{}: {} bytes from {}/{} blocks{}{}",
            self.mode,
            self.data.len(),
            self.blocks,
            self.total,
            if self.complete() { "" } else { " (stopped early)" },
            if self.dropped != 0 { format!(", {} after a lost frame", self.dropped) } else { String::new() }
        )
    }
}

fn bits_of(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:08b}")).collect()
}

/// Drop a block's padding: the trailing run of whichever bit it ends on.
pub fn trim_padding(bits: &str) -> &str {
    match bits.as_bytes().last() {
        None => bits,
        Some(&c) => bits.trim_end_matches(c as char),
    }
}

/// Expand a TEXT stream block by block, table by table.
pub fn decompress_text(blocks: &[Vec<u8>], table: Option<&TextTable>) -> Expansion {
    let table = table.unwrap_or_else(|| TextTable::builtin());
    let bits: Vec<String> = blocks.iter().map(|b| trim_padding(&bits_of(b)).to_string()).collect();
    let mut per_block: Vec<Vec<u8>> = vec![Vec::new(); bits.len()];
    let mut state = table.start;
    let (mut block, mut pos, mut done) = (0usize, 0usize, 0usize);
    while block < bits.len() {
        let b = &bits[block];
        if pos == 0 {
            // the prelude names the table the block starts in, plus one; an empty block has
            // no prelude and starts in the start table
            let pre = &b[..table.prelude.min(b.len())];
            state = match u32::from_str_radix(pre, 2) {
                Ok(v) if table.tables.contains_key(&((v + 1) as u8)) && v < 255 => (v + 1) as u8,
                _ => table.start,
            };
            pos = table.prelude;
        }
        let tb = &table.tables[&state];
        let (shortest, longest) = tb.bounds;
        if b.len() < pos + shortest {
            done = block + 1;
            block += 1;
            pos = 0;
            continue;
        }
        if let Some(esc) = &tb.escape {
            if b[pos..].starts_with(esc.as_str()) {
                pos += esc.len();
                if tb.escape_next != 0 {
                    state = tb.escape_next;
                }
                continue;
            }
        }
        let mut hit = false;
        for length in shortest..=longest {
            let w = &b[pos..(pos + length).min(b.len())];
            if let Some((sym, nxt)) = tb.codes.get(w) {
                per_block[block].extend_from_slice(sym);
                pos += length;
                if *nxt != 0 {
                    state = *nxt;
                }
                hit = true;
                break;
            }
        }
        if !hit {
            block += 1;
            pos = 0;
        }
    }
    Expansion {
        data: per_block.concat(),
        blocks: done,
        total: bits.len(),
        mode: "TEXT".into(),
        per_block,
        ..Default::default()
    }
}

/// Raw DEFLATE inflate (no zlib header, 2^15 window): an incomplete stream is an error,
/// data after the final block is ignored.
pub fn inflate_raw(body: &[u8]) -> Option<Vec<u8>> {
    use miniz_oxide::inflate::core::{decompress, inflate_flags, DecompressorOxide};
    use miniz_oxide::inflate::TINFLStatus;
    let mut st = Box::<DecompressorOxide>::default();
    let mut out = vec![0u8; (body.len() * 4).max(1024)];
    let (mut inp, mut opos) = (0usize, 0usize);
    loop {
        let flags = inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
        let (status, nin, nout) = decompress(&mut st, &body[inp..], &mut out, opos, flags);
        inp += nin;
        opos += nout;
        match status {
            TINFLStatus::Done => {
                out.truncate(opos);
                return Some(out);
            }
            TINFLStatus::HasMoreOutput => {
                let n = out.len() * 2;
                out.resize(n, 0);
            }
            _ => return None,
        }
    }
}

/// Expand a FILES stream: a chain of `[flag|length][body]` units. A unit that fails to
/// inflate costs only itself; a truncated last unit ends the walk.
pub fn decompress_files(stream: &[u8]) -> Expansion {
    let (mut out, mut units, mut good, mut pos) = (Vec::new(), 0usize, 0usize, 0usize);
    let mut per_unit = Vec::new();
    let mut ends = Vec::new();
    while pos + 2 <= stream.len() {
        let head = u16::from_be_bytes([stream[pos], stream[pos + 1]]);
        let length = (head & FILES_MAX) as usize;
        let body = &stream[pos + 2..(pos + 2 + length).min(stream.len())];
        if length == 0 || body.len() < length {
            break;
        }
        units += 1;
        pos += 2 + length;
        ends.push(pos);
        if head & FILES_FLAG == 0 {
            out.extend_from_slice(body);
            per_unit.push((pos, body.to_vec()));
            good += 1;
            continue;
        }
        if let Some(text) = inflate_raw(body) {
            out.extend_from_slice(&text);
            per_unit.push((pos, text));
            good += 1;
        }
    }
    Expansion { data: out, blocks: good, total: units, mode: "FILES".into(), per_unit, unit_ends: ends, ..Default::default() }
}

/// Guess the compression mode from the data, for a session whose handshake was missed.
pub fn sniff(blocks: &[Vec<u8>], stream: &[u8]) -> Option<&'static str> {
    let (mut pos, mut deflated) = (0usize, true);
    while pos + 2 <= stream.len() {
        let head = u16::from_be_bytes([stream[pos], stream[pos + 1]]);
        let length = (head & FILES_MAX) as usize;
        let end = (pos + 2 + length).min(stream.len());
        if length == 0 || end - (pos + 2) < length {
            break;
        }
        if head & FILES_FLAG != 0 && inflate_raw(&stream[pos + 2..end]).is_none() {
            deflated = false;
        }
        pos += 2 + length;
    }
    if !stream.is_empty() && pos == stream.len() && deflated {
        return Some("FILES");
    }
    if blocks.is_empty() { None } else { Some("TEXT") }
}

/// The compressed blocks of a session in order, one per frame that carries one; a
/// retransmission (placement status `repeat`) is dropped, and with `strict` the list stops at
/// a burst that failed its CRC between two coded frames. A trailing marker byte is not part
/// of a block.
pub fn blocks_of(frames: &[Frame], strict: bool, placements: Option<&[Placement]>) -> Vec<Vec<u8>> {
    let owned;
    let placements = match placements {
        Some(p) => p,
        None => {
            owned = frames::place_chunks(frames, &[], &[]);
            &owned
        }
    };
    let mut status: HashMap<usize, frames::ChunkStatus> = HashMap::new();
    for p in placements {
        status.insert(p.frame, p.status);
    }
    let coded: Vec<usize> = (0..frames.len()).filter(|i| status.contains_key(i) && frames[*i].compressed()).collect();
    if coded.is_empty() {
        return vec![];
    }
    let (first, last) = (coded[0], *coded.last().unwrap());
    let gap = if strict {
        (0..frames.len()).find(|&i| frames[i].kind() == FrameKind::Undecoded && first < i && i < last)
    } else {
        None
    };
    let mut out: Vec<Vec<u8>> = Vec::new();
    for &i in &coded {
        if gap.is_some_and(|g| i > g) {
            break;
        }
        let mut chunk = frames[i].payload();
        if chunk.last() == Some(&MARKER) {
            chunk = &chunk[..chunk.len() - 1];
        }
        if !out.is_empty() && status[&i] == frames::ChunkStatus::Repeat {
            continue;
        }
        out.push(chunk.to_vec());
    }
    out
}

/// The plaintext a session delivered, from one sender's frames (`mode` `"TEXT"` or
/// `"FILES"`; FILES expands the reassembled `stream`).
pub fn expand_session(mode: Option<&str>, frames: &[Frame], stream: &[u8], placements: Option<&[Placement]>) -> Option<Expansion> {
    let owned;
    let placements = match placements {
        Some(p) => p,
        None => {
            owned = frames::place_chunks(frames, &[], &[]);
            &owned
        }
    };
    match mode {
        Some("FILES") => {
            if stream.is_empty() {
                return None;
            }
            let mut files = decompress_files(stream);
            files.per_frame = Vec::new();
            for p in placements {
                omap_get(&mut files.per_frame, frames[p.frame].start, Vec::new).clear();
            }
            for (end, text) in files.per_unit.clone() {
                if let Some(p) = placements.iter().find(|p| p.new_from < end && end <= p.end()) {
                    omap_get(&mut files.per_frame, frames[p.frame].start, Vec::new).extend_from_slice(&text);
                }
            }
            for p in placements {
                if p.status == frames::ChunkStatus::Repeat {
                    continue;
                }
                let done: Vec<usize> =
                    files.unit_ends.iter().enumerate().filter(|x| p.new_from < *x.1 && *x.1 <= p.end()).map(|(k, _)| k + 1).collect();
                let s = if !done.is_empty() {
                    if done.len() == 1 {
                        format!("compressed, unit {}", done[0])
                    } else {
                        format!("compressed, units {}-{}", done[0], done[done.len() - 1])
                    }
                } else {
                    let k = 1 + files.unit_ends.iter().filter(|&&e| e <= p.new_from).count();
                    format!("compressed, part of unit {k}")
                };
                *omap_get(&mut files.part_of, frames[p.frame].start, String::new) = s;
            }
            Some(files)
        }
        Some("TEXT") => {
            let blocks = blocks_of(frames, true, Some(placements));
            let dropped = blocks_of(frames, false, Some(placements)).len() - blocks.len();
            if blocks.is_empty() {
                return None;
            }
            let mut chain = decompress_text(&blocks, None);
            let placed: HashMap<usize, &Placement> = placements.iter().map(|p| (p.frame, p)).collect();
            let (mut out, mut taken) = (Vec::new(), 0usize);
            let mut per_frame: Vec<(i64, Vec<u8>)> = Vec::new();
            for (i, frame) in frames.iter().enumerate() {
                if frame.kind() == FrameKind::Undecoded && taken != 0 {
                    break;
                }
                let Some(p) = placed.get(&i) else { continue };
                let mut text: Vec<u8> = Vec::new();
                if p.status == frames::ChunkStatus::Repeat {
                } else if !frame.compressed() {
                    text = p.new_bytes(frames).to_vec();
                } else if taken < chain.per_block.len() {
                    text = chain.per_block[taken].clone();
                    taken += 1;
                    *omap_get(&mut chain.part_of, frame.start, String::new) = format!("TEXT block {taken}");
                }
                *omap_get(&mut per_frame, frame.start, Vec::new) = text.clone();
                out.extend_from_slice(&text);
            }
            chain.data = out;
            chain.dropped = dropped;
            chain.per_frame = per_frame;
            Some(chain)
        }
        _ => None,
    }
}

/// Expand a session's data for whichever compression mode it announced.
pub fn decompress(mode: Option<&str>, blocks: &[Vec<u8>], stream: &[u8], dropped: usize) -> Option<Expansion> {
    let mut e = match mode {
        Some("TEXT") if !blocks.is_empty() => decompress_text(blocks, None),
        Some("FILES") if !stream.is_empty() => decompress_files(stream),
        _ => return None,
    };
    e.dropped = dropped;
    Some(e)
}

// --- the TEXT encoder -----------------------------------------------------------------------

/// The TEXT coder: the longest symbol of the current table, escaping until a table holds
/// one; one block per frame.
#[derive(Clone, Debug)]
pub struct TextCoder {
    pub header: String,
    pub prelude: usize,
    pub start: u8,
    /// per table: escape, escape_next, symbol -> (word, next), longest symbol
    tables: HashMap<u8, (Option<String>, u8, HashMap<Vec<u8>, (String, u8)>, usize)>,
}

/// A coded block: (block bytes, plaintext bytes consumed, table state after).
pub type Block = (Vec<u8>, usize, u8);

/// Pad a bit string to whole bytes with 1..8 bits of the complement of its last bit.
pub fn pad_bits(bits: &str) -> Vec<u8> {
    let pad = if bits.ends_with('0') { '1' } else { '0' };
    let n = 8 - bits.len() % 8;
    let mut s = bits.to_string();
    s.extend(std::iter::repeat_n(pad, n));
    s.as_bytes().chunks(8).map(|c| c.iter().fold(0u8, |a, &b| (a << 1) | (b - b'0'))).collect()
}

impl TextCoder {
    pub fn new(table: &TextTable) -> TextCoder {
        let mut tables = HashMap::new();
        for (&name, e) in &table.tables {
            let mut syms = HashMap::new();
            for w in &e.order {
                let (s, n) = &e.codes[w];
                if s.is_empty() {
                    continue;
                }
                syms.insert(s.clone(), (w.clone(), *n));
            }
            let maxlen = syms.keys().map(|s| s.len()).max().unwrap_or(0);
            tables.insert(name, (e.escape.clone(), e.escape_next, syms, maxlen));
        }
        TextCoder { header: table.header.clone(), prelude: table.prelude, start: table.start, tables }
    }

    /// The coder of the built-in table.
    pub fn builtin() -> &'static TextCoder {
        static C: OnceLock<TextCoder> = OnceLock::new();
        C.get_or_init(|| TextCoder::new(TextTable::builtin()))
    }

    fn symbol(&self, data: &[u8], pos: usize, state: u8) -> Option<(&str, usize, u8)> {
        let t = &self.tables[&state];
        let top = t.3.min(data.len() - pos);
        for n in (1..=top).rev() {
            if let Some((w, nx)) = t.2.get(&data[pos..pos + n]) {
                return Some((w.as_str(), n, if *nx != 0 { *nx } else { state }));
            }
        }
        None
    }

    /// Whether byte `b` has a literal (0x00 does not).
    pub fn codable(&self, b: u8) -> bool {
        self.tables[&3].2.contains_key(&[b][..])
    }

    /// Code `data[pos..]` into one block of at most `room` bytes (padded to whole bytes, not
    /// filled), or `None` if nothing fits.
    pub fn block(&self, data: &[u8], pos: usize, state: u8, first: bool, room: usize) -> Result<Option<Block>, String> {
        if first && state != self.start {
            return Err("a stream starts in its start table".into());
        }
        let mut body = if first && state == self.start {
            self.header.clone()
        } else {
            format!("{:0w$b}", state - 1, w = self.prelude)
        };
        let mut used = body.len();
        let limit = (room * 8) as isize - 1;
        let (mut p, mut s) = (pos, state);
        let mut marks: Vec<(usize, usize, u8)> = Vec::new();
        while p < data.len() {
            let mut steps: Vec<&str> = Vec::new();
            let mut st = s;
            let mut hit = None;
            for _ in 0..8 {
                hit = self.symbol(data, p, st);
                if hit.is_some() {
                    break;
                }
                let t = &self.tables[&st];
                match &t.0 {
                    Some(esc) if !esc.is_empty() => {
                        steps.push(esc.as_str());
                        if t.1 != 0 {
                            st = t.1;
                        }
                    }
                    _ => break,
                }
            }
            let Some((word, n, nxt)) = hit else { break };
            let cost: usize = steps.iter().map(|e| e.len()).sum::<usize>() + word.len();
            if (used + cost) as isize > limit {
                break;
            }
            for e in &steps {
                body.push_str(e);
            }
            body.push_str(word);
            used += cost;
            p += n;
            s = nxt;
            marks.push((used, p, s));
        }
        if p == pos {
            return Ok(None);
        }
        loop {
            let out = pad_bits(&body);
            if out.len() <= room {
                let last = *out.last().unwrap();
                if last != MARKER {
                    return Ok(Some((out, p - pos, s)));
                }
                if out.len() < room {
                    let mut o = out;
                    o.push(if last & 1 != 0 { 0xff } else { 0 });
                    return Ok(Some((o, p - pos, s)));
                }
            }
            marks.pop();
            let Some(&(u, pp, ss)) = marks.last() else { return Ok(None) };
            p = pp;
            s = ss;
            body.truncate(u);
        }
    }

    /// The block filled out to `room` bytes with more of its own pad.
    pub fn fill(&self, blk: &[u8], room: usize) -> Vec<u8> {
        let b = if blk.last().unwrap() & 1 != 0 { 0xff } else { 0x00 };
        let mut v = blk.to_vec();
        v.resize(room.max(blk.len()), b);
        v
    }
}

/// The sender's TEXT state over a session: the table the next block starts in and whether
/// a block has been sent yet.
#[derive(Clone, Debug)]
pub struct TextStream<'a> {
    pub coder: &'a TextCoder,
    pub state: u8,
    pub first: bool,
}

/// One frame's choice: (payload bytes, plaintext consumed, coded?, table state after).
pub type Chunk = (Vec<u8>, usize, bool, u8);

impl<'a> TextStream<'a> {
    pub fn new(coder: &'a TextCoder) -> Self {
        TextStream { coder, state: coder.start, first: true }
    }

    /// The frame payload for `data[pos..]` in `room` bytes: coded when that carries more
    /// plaintext than storing would, else stored. Does not commit.
    pub fn chunk(&self, data: &[u8], pos: usize, room: usize) -> Chunk {
        let stored = room.min(data.len() - pos);
        if let Ok(Some((blk, n, st))) = self.coder.block(data, pos, self.state, self.first, room) {
            if n > stored {
                return (blk, n, true, st);
            }
        }
        (data[pos..pos + stored].to_vec(), stored, false, self.state)
    }

    pub fn commit(&mut self, coded: bool, state: u8) {
        if coded {
            self.first = false;
            self.state = state;
        }
    }
}

// --- FILES encoder ---------------------------------------------------------------------------

/// Plaintext per FILES unit.
pub const FILES_UNIT: usize = 32000;

/// Raw DEFLATE of `data` by zlib at `level` (window 2^15, memory level 8, default strategy).
pub fn deflate_raw(data: &[u8], level: u32) -> Vec<u8> {
    use flate2::{Compress, Compression, FlushCompress, Status};
    let mut c = Compress::new_with_window_bits(Compression::new(level), false, 15);
    let mut out = Vec::with_capacity(data.len() + data.len() / 1000 + 64);
    loop {
        let consumed = c.total_in() as usize;
        let st = c.compress_vec(&data[consumed..], &mut out, FlushCompress::Finish).expect("deflate");
        if st == Status::StreamEnd {
            return out;
        }
        out.reserve(out.capacity().max(64));
    }
}

/// `data` as a FILES stream: units of at most `unit` plaintext bytes, each deflated (zlib,
/// `level`) when that is smaller and fits the 15-bit length, else stored; each unit a
/// big-endian 16-bit header (the length, | 0x8000 when deflated) and its bytes.
pub fn files_units(data: &[u8], level: u32, unit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for part in data.chunks(unit) {
        let body = deflate_raw(part, level);
        if body.len() < part.len() && body.len() <= FILES_MAX as usize {
            out.extend((body.len() as u16 | FILES_FLAG).to_be_bytes());
            out.extend(body);
        } else {
            out.extend((part.len() as u16).to_be_bytes());
            out.extend(part);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_loads() {
        let t = TextTable::builtin();
        assert_eq!(t.tables.len(), 8);
        assert_eq!(t.tables[&3].codes.len(), 256);
        assert_eq!(t.start, 2);
    }

    #[test]
    fn text_roundtrip() {
        let c = TextCoder::builtin();
        let text = b"Hello from VerityRF, this is a test of the TEXT code.\r\nWelcome to the club";
        let (blk, n, _) = c.block(text, 0, c.start, true, 200).unwrap().unwrap();
        assert_eq!(n, text.len());
        let e = decompress_text(&[blk], None);
        assert_eq!(e.data, text);
        assert!(e.complete());
    }

    #[test]
    fn trim() {
        assert_eq!(trim_padding("0101000"), "0101");
        assert_eq!(trim_padding("1111"), "");
        assert_eq!(trim_padding(""), "");
    }
}
