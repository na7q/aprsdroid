//! KISS broadcasts: a host's KISS frame as unconnected frames on the air, and back.
//!
//! A KISS client writes `c0 TYPE ... c0`; the modem sends it as one or more back-to-back data
//! frames with no link, and the receiving modem hands the same KISS frame to its own client. The
//! air form is a bit-packed message: a header byte, then a bit stream packed MSB first.
//!
//! Header: 0x40 a UI frame (control 03 + PID f0, then left out); 0x30 the KISS type (0x00
//! AX.25 with 6-character calls, 0x10 type 1 with 7-character calls, 0x20 type 2 raw data);
//! 0x08 digipeaters present, count - 1 in bits 0-2; 0x01 (type 2) the data is 7-bit ASCII;
//! 0x80 set on the air in every frame but the last.
//!
//! Type 0 / 1 bit stream: one H bit per digipeater, the destination, the source, the
//! digipeaters, the info coding, the info. A destination starting `AP` (APRS) adds a path bit
//! before the digipeaters (`1` + a 3-bit path code for NAME1-1, NAME2-1, ... of WIDE, PNW, MW,
//! OR, WA; or `0` and the digis coded). The info coding is 1 bit for other destinations (0 =
//! 7 bits a byte, 1 = 8 bits) and 3 bits for `AP` ones (`000` / `001` the same two; for KISS
//! type 0 `010` position, `011` timed position, `100` message, `110` third party). The 7-bit
//! coding ends with one bit the complement of the last, repeated to the byte boundary; the
//! others pad with 0s. Type 2: the payload, 7 bits a byte (ASCII, same ending) or as is.
//!
//! Callsign code: 6 bits from ` A-Z 0-9 !:#$%&'()*+,-./;` (the first 37 are characters, the
//! rest name WIDEn-k, PNW/MW/OR/WA n-k, ALL, CQ, numbered tocalls APIN20-35 / APWW11-18 /
//! APDR16-47, APBPQ1, APJYC1, APOPYT, APU25N, APVARA, `AP` + characters). An ordinary call is
//! its characters, one more space if shorter than the address field, and a 4-bit SSID.
//!
//! Frames: level 1 if the message fits 2 frames of it (3 for APRS positions), else level 2,
//! else level 4. A frame's body (CRC excluded) is `d` = frame bytes - 3 data bytes and a
//! control byte; the first of several carries `frames - 2` (low nibble) and the high nibble of
//! the message CRC's high byte in its second byte; a full frame ends in control 0x01, a shorter
//! one ends its data with 0x14, zero padding and control 0x00.
//!
//! On the air: a 32-symbol single-tone lead-in (message 45 / 47 / 58 of the unconnected
//! codebook for L1 / L2 / L4), [`LEAD_GAP`] samples of silence, then the frames
//! [`FRAME_GAP`] apart, their preambles from the LCG state the unconnected codebook draw
//! leaves ([`unconnected_state`]).

use vara_dsp::fec;
use vara_dsp::table_set::TableSet;
use vara_dsp::tables::Tables;
use vara_dsp::callsign_air::{raw_codebook, sender_index, Sender, View, CODEBOOK_SEED_OWN, MESSAGE_45_SEED};
use vara_dsp::lcg24::Lcg24;
use vara_dsp::callsign_air::CALL_CHARS;

use crate::link::PreambleStream;
use crate::tx;

pub const FEND: u8 = 0xC0;
pub const UI: u8 = 0x40;
pub const TYPE_MASK: u8 = 0x30;
pub const DIGIS: u8 = 0x08;
pub const ASCII7: u8 = 0x01;
pub const MORE: u8 = 0x80;
pub const MARKER: u8 = 0x14;
pub const CTL_FULL: u8 = 0x01;
pub const CTL_SHORT: u8 = 0x00;

/// The callsign code above the call characters ([`CALL_CHARS`], codes 0-36): codes 37-52.
pub const CODE_NAMES: &str = "!:#$%&'()*+,-./;";
/// Codes 0-36 are callsign characters.
pub const CHARS: usize = CALL_CHARS.len();
const WIDE: [&str; 8] = ["WIDE1-1", "WIDE1", "WIDE1-2", "WIDE1-3", "WIDE2", "WIDE2-1", "WIDE2-2", "WIDE2-3"];
const REGION: [(&str, char); 4] = [("PNW", ':'), ("MW", '#'), ("OR", '$'), ("WA", '%')];
const TOCALL: [(&str, char); 5] = [("APBPQ1", '+'), ("APJYC1", ','), ("APOPYT", '-'), ("APU25N", '.'), ("APVARA", '/')];
/// Numbered tocall classes: (prefix, code, first number, bits).
const NUMBERED: [(&str, char, i64, u32); 3] = [("APIN", '(', 20, 4), ("APWW", ')', 11, 3), ("APDR", '*', 16, 5)];
/// Compressed path k (1-5): NAME1-1, NAME2-1, ...
pub const DIGI_PATHS: [&str; 5] = ["WIDE", "PNW", "MW", "OR", "WA"];

pub const APRS_POS: u8 = 2;
pub const APRS_TIMED: u8 = 3;
pub const APRS_MSG: u8 = 4;
pub const APRS_THIRD: u8 = 6;
/// 3-bit symbol table codes.
pub const TABLES: &str = "/\\IRVTDS";
/// The tables sent as 3 bits (others as `0` + 7 bits).
pub const TABLES_SHORT: &str = "/\\IRVDS";
/// The text coder's words: a 7-bit code below 32 names WORDS[code] ('' for 0 and 10-31).
pub const WORDS: [&str; 10] = ["", "/A=00", "VARA", "PinPoint", "HF ", "ack", "APRS", "ping{", "Digi", "Gate"];
/// `/A=00` + 4 digits: 14 bits in positions.
pub const ALTITUDE: usize = 1;

type R<T> = Result<T, String>;

fn code_index(ch: char) -> R<usize> {
    CALL_CHARS
        .iter()
        .position(|&c| c as char == ch)
        .or_else(|| CODE_NAMES.find(ch).map(|i| CHARS + i))
        .ok_or_else(|| format!("{ch:?} has no callsign code"))
}

fn code_char(c: usize) -> R<char> {
    CALL_CHARS.get(c).or_else(|| CODE_NAMES.as_bytes().get(c.wrapping_sub(CHARS))).map(|&b| b as char)
        .ok_or_else(|| format!("callsign code {c}"))
}

// --- bits ------------------------------------------------------------------------------------

/// A bit stream, most significant bit first; displayed as '0' / '1' characters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bits(Vec<bool>);

impl Bits {
    pub fn new() -> Bits {
        Bits(Vec::new())
    }

    /// The low `n` bits of `v`.
    pub fn of(v: i64, n: u32) -> Bits {
        let mut b = Bits::new();
        b.push(v, n);
        b
    }

    /// The low `n` bits of `v` appended.
    pub fn push(&mut self, v: i64, n: u32) {
        self.0.extend((0..n).rev().map(|i| (v >> i) & 1 == 1));
    }

    pub fn bit(&mut self, b: bool) {
        self.0.push(b);
    }

    pub fn append(&mut self, other: &Bits) {
        self.0.extend_from_slice(&other.0);
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The ending: with `fill`, one bit the complement of the last (0 after an empty stream),
    /// repeated to the byte boundary; without it zeros to the boundary.
    fn ending(mut self, fill: bool) -> Bits {
        let f = fill && self.0.last() == Some(&false);
        if fill {
            self.0.push(f);
        }
        let pad = (8 - self.0.len() % 8) % 8;
        self.0.extend(std::iter::repeat_n(f, pad));
        self
    }

    /// Bytes, eight bits each (a short last group packed as it stands).
    fn pack(&self) -> Vec<u8> {
        self.0.chunks(8).map(|c| c.iter().fold(0u8, |a, &x| a << 1 | x as u8)).collect()
    }

    fn unpack(data: &[u8]) -> Bits {
        Bits(data.iter().flat_map(|&b| (0..8).rev().map(move |i| (b >> i) & 1 == 1)).collect())
    }

    /// The stream without its fill: every trailing bit equal to the last one dropped.
    fn strip_fill(&self) -> &[bool] {
        match self.0.last() {
            Some(&last) => {
                let n = self.0.iter().rposition(|&b| b != last).map_or(0, |i| i + 1);
                &self.0[..n]
            }
            None => &self.0,
        }
    }
}

impl std::fmt::Display for Bits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for &b in &self.0 {
            f.write_str(if b { "1" } else { "0" })?;
        }
        Ok(())
    }
}

/// The value of a run of bits, most significant first (0 for none).
fn value(bits: &[bool]) -> i64 {
    bits.iter().fold(0i64, |a, &b| a << 1 | b as i64)
}

/// A reader over a bit stream.
struct Reader<'a> {
    bits: &'a [bool],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bits: &'a [bool]) -> Self {
        Reader { bits, pos: 0 }
    }
    fn take(&mut self, n: usize) -> R<i64> {
        if self.pos + n > self.bits.len() {
            return Err("bit stream ends early".into());
        }
        let v = value(&self.bits[self.pos..self.pos + n]);
        self.pos += n;
        Ok(v)
    }
    fn remaining(&self) -> usize {
        self.bits.len() - self.pos
    }
}

/// Every full `n`-bit group from the start, as bytes.
fn groups(b: &[bool], n: usize) -> Vec<u8> {
    b.chunks_exact(n).map(|g| value(g) as u8).collect()
}

// --- numbers from text ----------------------------------------------------------------------

/// The SSID of a path alias (`NAMEn-k`): `k`, or 0 without one.
fn alias_ssid(call: &str) -> i64 {
    call.split_once('-').and_then(|(_, k)| k.parse().ok()).unwrap_or(0)
}

/// The number a text field starts with, as the air message reads numbers: blanks and tabs
/// skipped, an optional sign, then digits with at most one decimal point; 0 if there is none.
pub fn decimal_prefix(s: &str) -> f64 {
    let mut t = String::new();
    let mut dot = false;
    for ch in s.chars().filter(|&c| c != ' ' && c != '\t') {
        if ch.is_ascii_digit() || ((ch == '+' || ch == '-') && t.is_empty()) {
            t.push(ch);
        } else if ch == '.' && !dot {
            t.push(ch);
            dot = true;
        } else {
            break;
        }
    }
    t.parse::<f64>().unwrap_or(0.0)
}

/// A float to an integer: rounded half to even.
pub fn round_half_even(x: f64) -> i64 {
    x.round_ties_even() as i64
}

fn latin1(b: &[u8]) -> String {
    b.iter().map(|&c| c as char).collect()
}

// --- callsigns -------------------------------------------------------------------------------

fn c6(ch: char) -> R<Bits> {
    Ok(Bits::of(code_index(ch)? as i64, 6))
}

fn numbered(call: &str) -> R<Option<Bits>> {
    if call.contains('-') {
        return Ok(None);
    }
    for (pre, ch, base, n) in NUMBERED {
        let Some(digits) = call.strip_prefix(pre) else { continue };
        if digits.len() != 2 || !digits.bytes().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let v: i64 = digits.parse().unwrap();
        if (base..base + (1 << n)).contains(&v) {
            let mut b = c6(ch)?;
            b.push(v - base, n);
            return Ok(Some(b));
        }
    }
    Ok(None)
}

/// A path alias's code, its digit (`n` of NAMEn: 1 or 2) as one bit, then its SSID in `ssid_bits`.
fn alias_bits(ch: char, n_digit: &str, ssid: i64, ssid_bits: u32) -> R<Bits> {
    let mut b = c6(ch)?;
    b.bit(n_digit == "2");
    b.push(ssid, ssid_bits);
    Ok(b)
}

/// One address as the air message codes it; `field` is the address field's character count (6, or 7
/// for KISS type 1).
pub fn call_bits(call: &str, field: usize) -> R<Bits> {
    if !call.is_ascii() {
        return Err(format!("{call:?}: not a callsign VARA can send"));
    }
    if WIDE.contains(&call) {
        return alias_bits('!', &call[4..5], alias_ssid(call), 2);
    }
    for (pre, ch) in REGION {
        let n = pre.len();
        if [format!("{pre}1"), format!("{pre}1-1"), format!("{pre}2"), format!("{pre}2-1")].iter().any(|c| c == call) {
            return alias_bits(ch, &call[n..n + 1], alias_ssid(call), 1);
        }
    }
    if call == "ALL" {
        return c6('&');
    }
    if call == "CQ" {
        return c6('\'');
    }
    if let Some(b) = numbered(call)? {
        return Ok(b);
    }
    if let Some((_, ch)) = TOCALL.iter().find(|(c, _)| *c == call) {
        return c6(*ch);
    }
    let is_char = |c: char| CALL_CHARS.contains(&(c as u8)) && c.is_ascii();
    if call.starts_with("AP") && !call.contains('-') {
        if !call[2..].chars().all(is_char) {
            return Err(format!("{call:?}: not a callsign VARA can send"));
        }
        let mut out = c6(';')?;
        for ch in call[2..].chars() {
            out.append(&c6(ch)?);
        }
        if call.len() < field {
            out.append(&c6(' ')?);
        }
        return Ok(out);
    }
    let (base, ssid) = call.split_once('-').unwrap_or((call, ""));
    let base = base.to_uppercase();
    if base.is_empty() || !base.chars().all(is_char) || base.len() > field {
        return Err(format!("{call:?}: not a callsign VARA can send"));
    }
    let mut out = Bits::new();
    for ch in base.chars() {
        out.append(&c6(ch)?);
    }
    if base.len() < field {
        out.append(&c6(' ')?);
    }
    let s = if !ssid.is_empty() && ssid.bytes().all(|c| c.is_ascii_digit()) { ssid.parse::<i64>().unwrap_or(0) } else { 0 };
    out.push(s, 4);
    Ok(out)
}

fn read_call(r: &mut Reader, field: usize) -> R<String> {
    let mut c = r.take(6)? as usize;
    if c < CHARS {
        let mut s = String::new();
        while c != 0 && s.len() < field {
            s.push(code_char(c)?);
            if s.len() == field {
                break;
            }
            c = r.take(6)? as usize;
        }
        let ssid = r.take(4)?;
        return Ok(if ssid != 0 { format!("{s}-{ssid}") } else { s });
    }
    let ch = code_char(c)?;
    if ch == '!' {
        // WIDEn-k: n - 1 in one bit, the SSID k in two
        let n = r.take(1)? + 1;
        let k = r.take(2)?;
        return Ok(format!("WIDE{n}") + &if k != 0 { format!("-{k}") } else { String::new() });
    }
    for (pre, cc) in REGION {
        if ch == cc {
            let n = r.take(1)? + 1;
            let k = r.take(1)?;
            return Ok(format!("{pre}{n}") + if k != 0 { "-1" } else { "" });
        }
    }
    if ch == '&' {
        return Ok("ALL".into());
    }
    if ch == '\'' {
        return Ok("CQ".into());
    }
    for (pre, cc, base, n) in NUMBERED {
        if ch == cc {
            return Ok(format!("{pre}{:02}", r.take(n as usize)? + base));
        }
    }
    for (name, cc) in TOCALL {
        if ch == cc {
            return Ok(name.into());
        }
    }
    if ch == ';' {
        let mut s = String::from("AP");
        while s.len() < field {
            let c = r.take(6)? as usize;
            if c == 0 {
                break;
            }
            s.push(code_char(c)?);
        }
        return Ok(s);
    }
    Err(format!("callsign code {ch:?}"))
}

/// The compressed path's code (1-5) if the digis are NAME1-1, NAME2-1, ..., else 0.
pub fn digi_path_code(digis: &[String]) -> i64 {
    for (k, name) in DIGI_PATHS.iter().enumerate() {
        if !digis.is_empty() && digis.iter().enumerate().all(|(i, d)| *d == format!("{name}{}-1", i + 1)) {
            return k as i64 + 1;
        }
    }
    0
}

pub fn digi_path(k: usize, n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("{}{i}-1", DIGI_PATHS[k - 1])).collect()
}

// --- AX.25 addresses in the KISS payload ----------------------------------------------------------

/// A KISS payload's AX.25 view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ax25 {
    pub dest: String,
    pub src: String,
    pub digis: Vec<String>,
    /// H bit per digipeater.
    pub repeated: Vec<u8>,
    /// control 03, PID f0
    pub ui: bool,
    pub info: Vec<u8>,
}

/// The characters an address's padding is stripped of: tab, line feed, vertical tab, form
/// feed, carriage return, the four information separators (0x1C-0x1F) and space.
fn is_padding(c: char) -> bool {
    matches!(c as u32, 9..=13 | 28..=32)
}

fn addr_call(a: &[u8]) -> String {
    let base: String = a[..a.len() - 1].iter().map(|&b| (b >> 1) as char).collect();
    let base = base.trim_matches(is_padding);
    let ssid = (a[a.len() - 1] >> 1) & 0x0F;
    if ssid != 0 { format!("{base}-{ssid}") } else { base.to_string() }
}

/// The address fields (each `field` characters + an SSID byte), then 03 f0 when present, then
/// the info. The destination and the source are always read; digipeaters follow while the last
/// address read has bit 0 clear (at most ten addresses).
pub fn parse_ax25(payload: &[u8], field: usize) -> R<Ax25> {
    let w = field + 1;
    let mut addrs: Vec<&[u8]> = Vec::new();
    let mut i = 0;
    loop {
        if i + w > payload.len() {
            return Err("address fields run past the frame".into());
        }
        let a = &payload[i..i + w];
        addrs.push(a);
        i += w;
        if (addrs.len() >= 2 && a[w - 1] & 1 == 1) || addrs.len() == 10 {
            break;
        }
    }
    let ui = payload.get(i..i + 2) == Some(&[0x03, 0xF0][..]);
    Ok(Ax25 {
        dest: addr_call(addrs[0]),
        src: addr_call(addrs[1]),
        digis: addrs[2..].iter().map(|a| addr_call(a)).collect(),
        repeated: addrs[2..].iter().map(|a| a[w - 1] >> 7).collect(),
        ui,
        info: payload[if ui { i + 2 } else { i }..].to_vec(),
    })
}

/// The KISS payload of an AX.25 view.
pub fn build_ax25(f: &Ax25, field: usize) -> R<Vec<u8>> {
    let mut out = Vec::new();
    let calls: Vec<&String> = [&f.dest, &f.src].into_iter().chain(f.digis.iter()).collect();
    for (j, c) in calls.iter().enumerate() {
        let (base, ssid) = c.split_once('-').unwrap_or((c, ""));
        let padded: Vec<char> = base.chars().chain(std::iter::repeat(' ')).take(field.max(base.chars().count())).take(field).collect();
        for ch in padded {
            let v = (ch as u32) << 1;
            if v > 255 {
                return Err(format!("{c:?}: not a byte call"));
            }
            out.push(v as u8);
        }
        let s = if !ssid.is_empty() && ssid.bytes().all(|b| b.is_ascii_digit()) { ssid.parse::<u32>().unwrap_or(0) } else { 0 };
        let mut b = 0x60 | (s << 1);
        if j == calls.len() - 1 {
            b |= 0x01;
        }
        if j >= 2 && f.repeated[j - 2] != 0 {
            b |= 0x80;
        }
        if b > 255 {
            return Err(format!("{c:?}: SSID out of range"));
        }
        out.push(b as u8);
    }
    if f.ui {
        out.extend([0x03, 0xF0]);
    }
    out.extend(&f.info);
    Ok(out)
}

// --- APRS ------------------------------------------------------------------------------------

fn word(k: usize) -> &'static str {
    WORDS.get(k).copied().unwrap_or("")
}

fn digit(b: u8) -> bool {
    b.is_ascii_digit()
}

/// The APRS classification of a 7-bit info field (KISS type 0, `AP` destination): 2
/// position, 3 timed position, 4 message, 6 third party, else 0.
pub fn aprs_coding(info: &[u8]) -> u8 {
    let n = info.len();
    let ch = |i: usize| info[i] as char;
    if n >= 20 && "!=".contains(ch(0)) && digit(info[1]) && ch(5) == '.' && "NS".contains(ch(8)) && ch(15) == '.' && "WE".contains(ch(18)) {
        return APRS_POS;
    }
    if n >= 27 && "@/".contains(ch(0)) && digit(info[1]) && ch(7) == 'h' && ch(12) == '.' && "NS".contains(ch(15)) && ch(22) == '.' && "WE".contains(ch(25)) {
        return APRS_TIMED;
    }
    if n >= 11 && ch(0) == ':' && ch(10) == ':' {
        return APRS_MSG;
    }
    if n >= 21 && ch(0) == '}' {
        let (mut gt, mut commas) = (0, 0);
        for j in 0..n {
            let c = ch(j);
            if c == '>' {
                gt += 1;
            } else if c == ',' {
                if commas == 0 && info.get(j + 1..(j + 7).min(n)) != Some(&b"TCPIP,"[..]) {
                    return 0;
                }
                commas += 1;
            } else if c == '*' && gt == 1 && commas == 2 && j + 1 < n && ch(j + 1) == ':' {
                return APRS_THIRD;
            }
        }
    }
    0
}

/// The APRS text coder: at each position the last of [`WORDS`] that matches there as its
/// 7-bit index, else the character's 7 bits; `/A=00` + 4 more characters in a position
/// (coding 2 / 3) adds their value in 14 bits.
pub fn text_bits(text: &[u8], coding: u8) -> Bits {
    let mut out = Bits::new();
    let mut pos = 0;
    while pos < text.len() {
        let mut best = 0;
        for k in 1..32 {
            let w = word(k);
            if w.is_empty() {
                break;
            }
            if text[pos..].starts_with(w.as_bytes()) {
                best = k;
            }
        }
        if best != 0 {
            out.push(best as i64, 7);
            if best == ALTITUDE && pos + 8 < text.len() && (coding == APRS_POS || coding == APRS_TIMED) {
                let end = (pos + 9).min(text.len());
                out.push(round_half_even(decimal_prefix(&latin1(&text[pos + 5..end]))), 14);
                pos += 4;
            }
            pos += word(best).len();
        } else {
            out.push(text[pos] as i64, 7);
            pos += 1;
        }
    }
    out
}

fn read_text(r: &mut Reader, coding: u8) -> R<Vec<u8>> {
    let mut out = Vec::new();
    while r.remaining() >= 7 {
        let c = r.take(7)? as usize;
        if c >= 32 {
            out.push(c as u8);
            continue;
        }
        out.extend(word(c).as_bytes());
        if c == ALTITUDE && (coding == APRS_POS || coding == APRS_TIMED) {
            let n = r.remaining().min(14);
            out.extend(format!("{:04}", r.take(n)?).as_bytes());
        }
    }
    Ok(out)
}

/// The number `digits` starts with ([`decimal_prefix`]), rounded half to even, in `n` bits.
fn num_bits(digits: &[u8], n: u32) -> Bits {
    Bits::of(round_half_even(decimal_prefix(&latin1(digits))), n)
}

/// The bytes `a..e` of `b`, both ends clamped to its length.
fn clamped(b: &[u8], a: usize, e: usize) -> &[u8] {
    &b[a.min(b.len())..e.min(b.len())]
}

/// A hemisphere letter as one bit (`one` -> 1, `zero` -> 0, anything else no bit).
fn hemisphere(out: &mut Bits, c: &[u8], one: &[u8], zero: &[u8]) {
    if c == one {
        out.bit(true);
    } else if c == zero {
        out.bit(false);
    }
}

/// `DDMM.mmNtDDDMM.mmWs` (p[0] the first latitude digit).
fn position_bits(p: &[u8]) -> Bits {
    let lat = [clamped(p, 0, 4), clamped(p, 5, 7)].concat();
    let lon = [clamped(p, 9, 14), clamped(p, 15, 17)].concat();
    let table = p[8] as char;
    let mut out = num_bits(&lat, 20);
    hemisphere(&mut out, clamped(p, 7, 8), b"N", b"S");
    if TABLES_SHORT.contains(table) {
        out.bit(true);
        out.push(TABLES.find(table).unwrap() as i64, 3);
    } else {
        out.bit(false);
        out.push(p[8] as i64, 7);
    }
    out.append(&num_bits(&lon, 21));
    hemisphere(&mut out, clamped(p, 17, 18), b"W", b"E");
    out.push(p[18] as i64, 7);
    out
}

fn read_position(r: &mut Reader) -> R<Vec<u8>> {
    let lat = format!("{:06}", r.take(20)?);
    let ns = if r.take(1)? != 0 { 'N' } else { 'S' };
    let table = if r.take(1)? != 0 { TABLES.as_bytes()[r.take(3)? as usize] as char } else { char::from_u32(r.take(7)? as u32).unwrap() };
    let lon = format!("{:07}", r.take(21)?);
    let ew = if r.take(1)? != 0 { 'W' } else { 'E' };
    let sym = char::from_u32(r.take(7)? as u32).unwrap();
    let s = format!("{}.{}{ns}{table}{}.{}{ew}{sym}", &lat[..4], &lat[4..], &lon[..5], &lon[5..]);
    Ok(s.chars().map(|c| c as u8).collect())
}

/// `}SRC>DEST,TCPIP,GATE*:INNER`: the three calls, then the inner info's kind in 2 bits and the
/// inner info in that coding.
fn third_bits(info: &[u8], field: usize) -> R<Bits> {
    let mut pos = 1;
    let mut out = Bits::new();
    for (stop, extra) in [('>', 0), (',', 0), ('*', 1)] {
        let mut s = String::new();
        let mut j = pos;
        while j <= pos + 9 && j < info.len() && info[j] as char != stop {
            s.push(info[j] as char);
            j += 1;
        }
        out.append(&call_bits(&s.trim_matches(' ').to_uppercase(), field)?);
        pos = j + 1 + extra;
        if stop == ',' {
            let hay = clamped(info, pos, pos + 14);
            match hay.iter().position(|&b| b == b',') {
                Some(k) => pos += k + 1,
                None => return Err("third-party header without TCPIP".into()),
            }
        }
    }
    let inner = clamped(info, pos, info.len());
    let t = inner.first().map(|&b| b as char);
    let second_digit = inner.len() > 1 && digit(inner[1]);
    let (kind, rest) = match t {
        Some('!') | Some('=') if second_digit => (0, aprs_bits(inner, APRS_POS, field)?),
        Some('@') | Some('/') if second_digit => (1, aprs_bits(inner, APRS_TIMED, field)?),
        Some(':') => (2, aprs_bits(inner, APRS_MSG, field)?),
        _ => (3, text_bits(inner, 0)),
    };
    out.push(kind, 2);
    out.append(&rest);
    Ok(out)
}

/// The info field of an APRS coding (2, 3, 4, 6) as the air message codes it.
pub fn aprs_bits(info: &[u8], coding: u8, field: usize) -> R<Bits> {
    match coding {
        APRS_THIRD => third_bits(info, field),
        APRS_POS => {
            if info.len() < 20 {
                return Err("position too short".into());
            }
            let mut b = position_bits(&info[1..20]);
            b.append(&text_bits(&info[20..], coding));
            Ok(b)
        }
        APRS_TIMED => {
            if info.len() < 27 {
                return Err("timed position too short".into());
            }
            let mut b = num_bits(&info[1..7], 20);
            b.append(&position_bits(&info[8..27]));
            b.append(&text_bits(&info[27..], coding));
            Ok(b)
        }
        APRS_MSG => {
            let to = latin1(clamped(info, 1, 10)).trim_matches(' ').to_uppercase();
            let mut b = call_bits(&to, field)?;
            b.append(&text_bits(clamped(info, 11, info.len()), coding));
            Ok(b)
        }
        _ => Err(format!("APRS coding {coding}")),
    }
}

fn read_aprs(r: &mut Reader, coding: u8, field: usize) -> R<Vec<u8>> {
    match coding {
        APRS_THIRD => {
            let src = read_call(r, field)?;
            let dest = read_call(r, field)?;
            let gate = read_call(r, field)?;
            let mut head: Vec<u8> = format!("}}{src}>{dest},TCPIP,{gate}*:").chars().map(|c| c as u8).collect();
            let inner = match r.take(2)? {
                0 => APRS_POS,
                1 => APRS_TIMED,
                2 => APRS_MSG,
                _ => 0,
            };
            head.extend(if inner != 0 { read_aprs(r, inner, field)? } else { read_text(r, 0)? });
            Ok(head)
        }
        APRS_POS => {
            let mut out = vec![b'!'];
            out.extend(read_position(r)?);
            out.extend(read_text(r, coding)?);
            Ok(out)
        }
        APRS_TIMED => {
            let ts = format!("{:06}", r.take(20)?);
            let mut out = vec![b'@'];
            out.extend(ts.as_bytes());
            out.push(b'h');
            out.extend(read_position(r)?);
            out.extend(read_text(r, coding)?);
            Ok(out)
        }
        APRS_MSG => {
            let to = read_call(r, field)?;
            let mut out = vec![b':'];
            out.extend(format!("{to:<9}").chars().map(|c| c as u8));
            out.push(b':');
            out.extend(read_text(r, coding)?);
            Ok(out)
        }
        _ => Err(format!("APRS coding {coding}")),
    }
}

// --- the message -----------------------------------------------------------------------------------

/// 0 / 1 (7- / 8-bit info), or the APRS coding (KISS type 0 to an `AP` destination).
pub fn info_coding(kind: u8, f: &Ax25) -> u8 {
    if f.info.iter().any(|&b| b >= 0x80) {
        return 1;
    }
    if !f.dest.starts_with("AP") || kind == 1 {
        return 0;
    }
    aprs_coding(&f.info)
}

/// The 3-bit info coding field of an `AP` destination (third party is 6, anything else above
/// 4 as well).
fn coding_field(coding: u8) -> i64 {
    match coding {
        0..=4 => coding as i64,
        _ => APRS_THIRD as i64,
    }
}

/// Bytes as `n`-bit groups.
fn byte_bits(out: &mut Bits, data: &[u8], n: u32) {
    for &c in data {
        out.push(c as i64, n);
    }
}

/// KISS content (type byte + payload, unescaped) to the air message: header byte + the packed
/// bit stream.
pub fn encode(content: &[u8]) -> R<Vec<u8>> {
    let (&kind, payload) = content.split_first().ok_or("empty KISS content")?;
    if kind > 2 {
        return Err(format!("KISS type {kind}"));
    }
    if kind == 2 {
        if payload.iter().all(|&b| b < 0x80) {
            let mut b = Bits::new();
            byte_bits(&mut b, payload, 7);
            let mut out = vec![0x20 | ASCII7];
            out.extend(b.ending(true).pack());
            return Ok(out);
        }
        let mut out = vec![0x20];
        out.extend(payload);
        return Ok(out);
    }
    let fld = if kind == 1 { 7 } else { 6 };
    let f = parse_ax25(payload, fld)?;
    let ap = f.dest.starts_with("AP");
    let coding = info_coding(kind, &f);
    let mut hdr = (kind << 4) | if f.ui { UI } else { 0 };
    if !f.digis.is_empty() {
        hdr |= DIGIS | (f.digis.len() as u8 - 1);
    }
    let mut b = Bits::new();
    for &h in &f.repeated {
        b.bit(h != 0);
    }
    b.append(&call_bits(&f.dest, fld)?);
    b.append(&call_bits(&f.src, fld)?);
    let path = if ap && !f.digis.is_empty() { digi_path_code(&f.digis) } else { 0 };
    if ap && !f.digis.is_empty() {
        b.bit(path != 0);
    }
    if path != 0 {
        b.push(path, 3);
    } else {
        for d in &f.digis {
            b.append(&call_bits(d, fld)?);
        }
    }
    if ap {
        b.push(coding_field(coding), 3);
    } else {
        b.bit(coding != 0);
    }
    let b = match coding {
        0 => {
            byte_bits(&mut b, &f.info, 7);
            b.ending(true)
        }
        1 => {
            byte_bits(&mut b, &f.info, 8);
            b.ending(false)
        }
        _ => {
            b.append(&aprs_bits(&f.info, coding, fld)?);
            b.ending(false)
        }
    };
    let mut out = vec![hdr];
    out.extend(b.pack());
    Ok(out)
}

struct Parsed {
    hdr: u8,
    kind: u8,
    coding: u8,
    fld: usize,
    bits: Bits,
    pos: usize,
    dest: String,
    src: String,
    digis: Vec<String>,
    rep: Vec<u8>,
}

fn parse(message: &[u8]) -> R<Parsed> {
    let hdr = message[0] & !MORE;
    let kind = (hdr & TYPE_MASK) >> 4;
    let fld = if kind == 1 { 7 } else { 6 };
    let nd = if hdr & DIGIS != 0 { (hdr & 7) as usize + 1 } else { 0 };
    let b = Bits::unpack(&message[1..]);
    let mut r = Reader::new(&b.0);
    let mut rep = Vec::new();
    for _ in 0..nd {
        rep.push(r.take(1)? as u8);
    }
    let dest = read_call(&mut r, fld)?;
    let src = read_call(&mut r, fld)?;
    let ap = dest.starts_with("AP");
    let digis = if ap && nd > 0 && r.take(1)? != 0 {
        // code 0 names the last path (WA); 6 and 7 none
        let k = match r.take(3)? as usize {
            0 => 5,
            k @ 1..=5 => k,
            k => return Err(format!("digi path code {k}")),
        };
        digi_path(k, nd)
    } else {
        let mut v = Vec::new();
        for _ in 0..nd {
            v.push(read_call(&mut r, fld)?);
        }
        v
    };
    let coding = if ap { r.take(3)? } else { r.take(1)? } as u8;
    let pos = r.pos;
    Ok(Parsed { hdr, kind, coding, fld, bits: b, pos, dest, src, digis, rep })
}

/// The info coding a message carries (for the level rule).
pub fn message_coding(message: &[u8]) -> u8 {
    let hdr = message[0] & !MORE;
    if (hdr & TYPE_MASK) >> 4 == 2 {
        return 0;
    }
    parse(message).map(|p| p.coding).unwrap_or(0)
}

/// The air message back to the KISS content (type byte + payload).
pub fn decode(message: &[u8]) -> R<Vec<u8>> {
    let (&h0, body) = message.split_first().ok_or("empty message")?;
    let hdr = h0 & !MORE;
    let kind = (hdr & TYPE_MASK) >> 4;
    if kind == 2 {
        let mut out = vec![2u8];
        if hdr & ASCII7 != 0 {
            out.extend(groups(Bits::unpack(body).strip_fill(), 7));
        } else {
            out.extend(body);
        }
        return Ok(out);
    }
    let p = parse(message)?;
    let info = match p.coding {
        0 => {
            let s = p.bits.strip_fill();
            groups(&s[p.pos.min(s.len())..], 7)
        }
        1 => groups(&p.bits.0[p.pos..], 8),
        c => {
            let mut r = Reader { bits: &p.bits.0, pos: p.pos };
            read_aprs(&mut r, c, p.fld)?
        }
    };
    let f = Ax25 { dest: p.dest, src: p.src, digis: p.digis, repeated: p.rep, ui: p.hdr & UI != 0, info };
    let mut out = vec![p.kind];
    out.extend(build_ax25(&f, p.fld)?);
    Ok(out)
}

// --- frames ------------------------------------------------------------------------------------

/// Frames for a message of `length` bytes (header included) at `d` data bytes a frame.
pub fn frame_count(length: usize, d: usize) -> usize {
    if length <= d {
        return 1;
    }
    (length - 1 - (d - 2)).div_ceil(d - 1) + 1
}

/// The level: 1, else 2, else 4, the first whose frames number at most 2 (3 for the APRS
/// position codings). `frame_bytes(L)` = the level's frame length in bytes, CRC included.
pub fn choose_level(length: usize, frame_bytes: impl Fn(usize) -> usize, coding: u8) -> usize {
    let most = if coding == APRS_POS || coding == APRS_TIMED { 3 } else { 2 };
    for lv in [1, 2] {
        if frame_count(length, frame_bytes(lv) - 3) <= most {
            return lv;
        }
    }
    4
}

/// The message as frames of `nbytes` bytes each, CRC included.
pub fn frames(message: &[u8], nbytes: usize) -> R<Vec<Vec<u8>>> {
    let d = nbytes - 3;
    let n = frame_count(message.len(), d);
    if n > MAX_FRAMES {
        return Err(format!("{n} frames: VARA sends {MAX_FRAMES} at most"));
    }
    let (hdr, data) = (message[0], &message[1..]);
    let crc_nib = ((fec::crc16_genibus(message) >> 8) & 0xF0) as u8;
    let mut pos = 0;
    let mut out = Vec::new();
    for k in 0..n {
        let mut f = vec![hdr | if k < n - 1 { MORE } else { 0 }];
        if k == 0 && n > 1 {
            f.push(crc_nib | (n - 2) as u8);
        }
        let take = d - f.len();
        let chunk = clamped(data, pos, pos + take);
        f.extend(chunk);
        pos += take;
        if f.len() == d {
            f.push(CTL_FULL);
        } else {
            f.push(MARKER);
            f.resize(f.len().max(d), 0);
            f.push(CTL_SHORT);
        }
        out.push(tx::with_crc(&f));
    }
    Ok(out)
}

/// (header byte, data bytes after it) of one received frame (CRC included).
pub fn frame_data(frame: &[u8]) -> R<(u8, Vec<u8>)> {
    if frame.len() < 4 {
        return Err("frame too short".into());
    }
    let body = &frame[..frame.len() - 3];
    let ctl = frame[frame.len() - 3];
    if ctl & CTL_FULL != 0 {
        return Ok((body[0], body[1..].to_vec()));
    }
    let mut data = &body[1..];
    while let [rest @ .., 0] = data {
        data = rest;
    }
    match data.split_last() {
        Some((&MARKER, rest)) => Ok((body[0], rest.to_vec())),
        _ => Err("short frame without its 0x14 marker".into()),
    }
}

/// Received broadcast frames to KISS content: `feed(frame)` returns the content when a message
/// is complete; a frame out of sequence restarts the message.
#[derive(Clone, Debug, Default)]
pub struct Reassembler {
    parts: Vec<Vec<u8>>,
    expect: usize,
    check: u8,
}

impl Reassembler {
    pub fn new() -> Reassembler {
        Reassembler::default()
    }

    pub fn feed(&mut self, frame: &[u8]) -> R<Option<Vec<u8>>> {
        let (hdr, mut data) = frame_data(frame)?;
        let more = hdr & MORE != 0;
        if self.parts.is_empty() {
            if more {
                let first = *data.first().ok_or("first frame without its count")?;
                self.expect = (first & 0x0F) as usize + 2;
                self.check = first & 0xF0;
                data.remove(0);
            } else {
                let mut m = vec![hdr];
                m.extend(data);
                return decode(&m).map(Some);
            }
        }
        self.parts.push(data);
        if more && self.parts.len() < self.expect {
            return Ok(None);
        }
        let mut message = vec![hdr & !MORE];
        for p in &self.parts {
            message.extend(p);
        }
        let ok = !more && self.parts.len() == self.expect && ((fec::crc16_genibus(&message) >> 8) & 0xF0) as u8 == self.check;
        self.parts.clear();
        if !ok {
            return Ok(None);
        }
        decode(&message).map(Some)
    }
}

// --- on the air -----------------------------------------------------------------------------------

pub const BW: u32 = 500;
/// The lead-in's message, by the frames' level.
pub const LEAD_MESSAGE: [(usize, u8); 3] = [(1, 45), (2, 47), (4, 58)];
pub const LEAD_SYNC: u16 = 74;
pub const LEAD_SYMBOLS: usize = 32;
/// The lead-in at 48 kHz.
pub const LEAD_SAMPLES: usize = LEAD_SYMBOLS * 2048;
/// Silence after the lead-in, 48 kHz samples.
pub const LEAD_GAP: usize = 2240;
/// Silence between frames, 48 kHz samples.
pub const FRAME_GAP: usize = 2048;
/// The levels a broadcast is sent at (500 Hz).
pub const LEVELS: [usize; 3] = [1, 2, 4];
pub const MAX_FRAMES: usize = 17;

/// The BITRATE figure of a broadcast level: the 500 Hz level's net rate.
pub fn bps(level: usize) -> Option<u32> {
    LEVELS.contains(&level).then(|| vara_dsp::vara_tables::level_records(0)[level - 1].net_rate() as u32)
}

/// The broadcast level a lead-in message names.
pub fn level_of_lead(msg: u8) -> Option<usize> {
    LEAD_MESSAGE.iter().find(|e| e.1 == msg).map(|e| e.0)
}

/// The lead-in's 32 tones (FFT bins at 512 samples, 12 kHz) for frames of `level` (1, 2 or 4).
pub fn lead_in(level: usize, set: TableSet) -> Option<Vec<u16>> {
    let msg = LEAD_MESSAGE.iter().find(|e| e.0 == level)?.1;
    let t = raw_codebook(0, None, View::Caller, 1, &[], set);
    let mut v = vec![LEAD_SYNC];
    v.extend(t.get(&(sender_index(Sender::Caller), 0, msg))?.iter().map(|s| s[0]));
    Some(v)
}

/// The LCG state the unconnected codebook draw leaves (its last pass, sender index 1,
/// family 2, redraws message 45 from a constant seed): broadcast and CQ frame preambles are
/// drawn from here.
pub fn unconnected_state(set: TableSet) -> u32 {
    let mut lcg = Lcg24::new();
    lcg.reseed(2 + MESSAGE_45_SEED + CODEBOOK_SEED_OWN + set.seed_offset());
    // family 2, class 1: seven symbols of two distinct tones (two choices) and two offsets
    for _ in 0..7 {
        let mut base: Vec<i64> = Vec::new();
        for _ in 0..2 {
            loop {
                let v = lcg.int_below(2);
                if !base.contains(&v) {
                    base.push(v);
                    break;
                }
            }
        }
        for _ in 0..2 {
            lcg.int_below(7);
        }
    }
    lcg.seed
}

/// The 500 Hz tables of table set `set`.
pub fn tables(set: TableSet) -> &'static Tables {
    Tables::shared_in("500", set).expect("500 Hz tables")
}

/// A level's frame length in bytes, CRC included (the same in both table sets).
pub fn frame_bytes(level: usize) -> usize {
    tables(TableSet::Pre2027).level(level).k / 8
}

/// (level, frames with CRC) for KISS content (type byte + payload).
pub fn plan(content: &[u8]) -> R<(usize, Vec<Vec<u8>>)> {
    let m = encode(content)?;
    let lv = choose_level(m.len(), frame_bytes, message_coding(&m));
    Ok((lv, frames(&m, frame_bytes(lv))?))
}

/// The whole transmission for KISS content: (audio at `rate`, level, each frame's first
/// sample). Lead-in, then the frames, preambles from [`unconnected_state`]; table set `set`.
pub fn broadcast_audio(content: &[u8], rate: usize, amp: f64, set: TableSet) -> R<(Vec<f64>, usize, Vec<usize>)> {
    let (lv, fr) = plan(content)?;
    let t = tables(set);
    let p = t.level(lv);
    let mut st = PreambleStream::with_state(unconnected_state(set));
    let lead: Vec<[u16; 1]> = lead_in(lv, set).ok_or("no lead-in")?.into_iter().map(|k| [k]).collect();
    let mut audio = tx::control_audio(&lead, rate, amp);
    let mut starts = Vec::new();
    for (k, f) in fr.iter().enumerate() {
        let gap = if k == 0 { LEAD_GAP } else { FRAME_GAP } * rate / 48000;
        audio.extend(std::iter::repeat_n(0.0, gap));
        starts.push(audio.len());
        let (a, _) = tx::frame_audio(f, p, t, &mut st, rate, amp, false, None)?;
        audio.extend(a);
    }
    Ok((audio, lv, starts))
}

/// The length of one frame of `level` (as rendered) at `rate`; the same in both table sets.
pub fn frame_samples(level: usize, rate: usize) -> usize {
    use std::sync::{Mutex, OnceLock};
    static LENGTHS: OnceLock<Mutex<std::collections::HashMap<usize, usize>>> = OnceLock::new();
    let m = LENGTHS.get_or_init(Default::default);
    if let Some(&n) = m.lock().unwrap().get(&level) {
        return scale(n, rate);
    }
    let t = tables(TableSet::Pre2027);
    let p = t.level(level);
    let zero = vec![0u8; frame_bytes(level)];
    let (a, _) = tx::frame_audio(&zero, p, t, &mut PreambleStream::with_state(1), 48000, tx::AMP, false, None).expect("frame");
    m.lock().unwrap().insert(level, a.len());
    scale(a.len(), rate)
}

/// `n` samples at 48 kHz as samples at `rate`, in 64-bit (the product exceeds a 32-bit usize).
fn scale(n: usize, rate: usize) -> usize {
    (n as u64 * rate as u64 / 48000) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type2_round_trip() {
        let c = b"\x02hello world, this is text".to_vec();
        assert_eq!(decode(&encode(&c).unwrap()).unwrap(), c);
        let c = vec![2u8, 0x80, 0x01, 0xFF];
        assert_eq!(decode(&encode(&c).unwrap()).unwrap(), c);
    }

    /// Every WIDE alias reads back as itself: WIDE1 and WIDE2 with each SSID the two bits hold
    /// (-1 .. -3; none is 0), written with the SSID's own bits.
    #[test]
    fn wide_aliases_every_ssid() {
        for n in 1..=2 {
            for k in 0..=3i64 {
                let call = if k == 0 { format!("WIDE{n}") } else { format!("WIDE{n}-{k}") };
                let b = call_bits(&call, 6).unwrap();
                let mut want = Bits::of(code_index('!').unwrap() as i64, 6);
                want.push(n - 1, 1);
                want.push(k, 2);
                assert_eq!(b, want, "{call}");
                let mut r = Reader::new(&b.0);
                assert_eq!(read_call(&mut r, 6).unwrap(), call);
                assert_eq!(r.remaining(), 0);
            }
        }
    }

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// UI frames from CQ to N0CALL-7 (one through N1CALL-1, repeated) written to the sending
    /// station's KISS port and the bytes the receiving station's KISS port delivers: the
    /// command/response bits and the SSID bytes' reserved bits are not carried (reserved bits
    /// come back set, C/R clear), the repeated bit is, the end-of-address bit is on the last
    /// address only, and a destination with its end bit set is still followed by the source.
    #[test]
    fn address_bytes_as_vara_delivers_them() {
        let info = "03f0432f52207465737420";
        let cases = [
            ("86a240404040609c60868298986f", "86a240404040609c60868298986f", "31"),
            ("86a240404040e09c60868298986f", "86a240404040609c60868298986f", "32"),
            ("86a240404040609c6086829898ef", "86a240404040609c60868298986f", "33"),
            ("86a240404040e09c6086829898ef", "86a240404040609c60868298986f", "34"),
            ("86a240404040009c60868298980f", "86a240404040609c60868298986f", "35"),
            ("86a240404040209c60868298984f", "86a240404040609c60868298986f", "36"),
            ("86a240404040e09c60868298986e9c6286829898e3", "86a240404040609c60868298986e9c6286829898e3", "37"),
            ("86a240404040619c60868298986f", "86a240404040609c60868298986f", "38"),
        ];
        for (sent, got, n) in cases {
            let mut c = vec![0u8];
            c.extend(unhex(&format!("{sent}{info}{n}")));
            let mut want = vec![0u8];
            want.extend(unhex(&format!("{got}{info}{n}")));
            assert_eq!(decode(&encode(&c).unwrap()).unwrap(), want, "frame {n}");
        }
    }
}
