//! One link's control vocabulary and the caller's preamble stream.
//!
//! * [`Link`]: every control burst the two stations can send, as tone sequences (sync
//!   included), by name, built from the link codebook ([`Link::from_book`]: the listener's
//!   call seeds almost everything, the caller's call messages 49-50).
//! * [`PreambleStream`]: the caller's LCG state from which its frame preambles are drawn.
//! * The connect response's naming of the handshake level ([`response_name`],
//!   [`response_level`]).

use std::collections::BTreeMap;

use vara_dsp::table_set::TableSet;

use crate::code;
use crate::name::{Name, Sender};
use crate::rules::HANDSHAKE_LEVEL;

/// The connect request's message number per mode.
pub fn request_msg(bw: u32) -> u8 {
    match bw {
        2750 => code::REQUEST_2750,
        500 => code::REQUEST_500,
        _ => code::REQUEST,
    }
}

/// The connect response's message number per mode.
pub fn response_msg(bw: u32) -> u8 {
    match bw {
        2750 => code::RESPONSE_2750,
        500 => code::RESPONSE_500,
        _ => code::RESPONSE,
    }
}

/// The connect response naming handshake level L is message base + L - 1.
pub fn response_base(bw: u32) -> u8 {
    match bw {
        500 => code::RESPONSE_L1_500,
        2750 => code::RESPONSE_L1_2750,
        _ => code::RESPONSE_L1,
    }
}

/// The single-tone families' first (sync) symbol.
pub const SYNC_TONE: [u16; 2] = [74, 62];
/// The family-2 sync symbols (two tones each); a 1-symbol sync is the first.
pub const SYNC: [[u16; 2]; 4] = [[64, 67], [56, 74], [64, 69], [68, 78]];
pub const REQUEST_PREFIX: [u16; 10] = vara_dsp::callsign_air::REQUEST_PREFIX;
pub const RESPONSE_PREFIX: [u16; 8] = vara_dsp::callsign_air::RESPONSE_PREFIX;

/// The mode's message number <-> its name in the link book (the connect response swapped
/// with 18); its own inverse.
pub fn canonical_msg(bw: u32, msg: u8) -> u8 {
    let r = response_msg(bw);
    if msg == r {
        code::RESPONSE
    } else if msg == code::RESPONSE {
        r
    } else {
        msg
    }
}

/// The 2300 Hz numbering of a book entry: family 0 swaps 26 with the mode's request, family 1
/// 18 with its response (a renaming only).
pub fn canonical_entry(bw: u32, fam: u8, msg: u8) -> u8 {
    let (a, b) = match fam {
        0 => (code::REQUEST, request_msg(bw)),
        1 => (code::RESPONSE, response_msg(bw)),
        _ => return msg,
    };
    if msg == a {
        b
    } else if msg == b {
        a
    } else {
        msg
    }
}

/// The listener's connect response announcing handshake level `level`.
pub fn response_name(bw: u32, level: i32, prefixed: bool) -> Name {
    if level == HANDSHAKE_LEVEL {
        return if prefixed { Name::Response } else { Name::listener(1, code::RESPONSE) };
    }
    if prefixed {
        return Name::ResponseL(level as u8);
    }
    Name::listener(1, canonical_msg(bw, (response_base(bw) as i32 + level - 1) as u8))
}

/// The handshake level a connect response (prefixed or short) announces, else None.
pub fn response_level(name: &Name, bw: u32) -> Option<i32> {
    match *name {
        Name::Response => Some(HANDSHAKE_LEVEL),
        Name::ResponseL(l) => Some(l as i32),
        Name::Burst { sender: Sender::Listener, fam: 1, msg, .. } => {
            let l = canonical_msg(bw, msg) as i32 - response_base(bw) as i32 + 1;
            (1..=HANDSHAKE_LEVEL).contains(&l).then_some(l)
        }
        _ => None,
    }
}

/// A control symbol's tones (one, or two for family 2).
pub type Symbol = Vec<u16>;

/// A link's control bursts by name.
#[derive(Clone, Debug)]
pub struct Link {
    pub caller: String,
    pub listener: String,
    pub bw: u32,
    /// The table set the codebook is drawn in.
    pub set: TableSet,
    /// (sender, family, message, 2300 Hz numbering) -> payload symbols (no sync)
    pub book: BTreeMap<(Sender, u8, u8), Vec<Symbol>>,
    /// the connect request's message symbols (bare, without the prefix)
    request: Vec<u16>,
}

impl Link {
    /// The link `caller -> listener` in mode `bw` (500, 2300 or 2750), its codebook drawn
    /// from the two calls in table set `set`.
    pub fn new(caller: &str, listener: &str, bw: u32, set: TableSet) -> Result<Link, String> {
        let cb = vara_dsp::callsign_air::link_codebook(caller, listener, bw, set)?;
        let raw = cb
            .into_iter()
            .map(|((s, f, m), v)| {
                let s = match s {
                    vara_dsp::callsign_air::Sender::Caller => Sender::Caller,
                    vara_dsp::callsign_air::Sender::Listener => Sender::Listener,
                };
                ((s, f as u8, m), v)
            })
            .collect();
        let mut lk = Link::from_book(caller, listener, bw, raw, set);
        lk.request = vara_dsp::callsign_air::connect_request(listener, bw, set)?[REQUEST_PREFIX.len()..].to_vec();
        Ok(lk)
    }

    /// A link from its codebook in the mode's own numbering (as
    /// `vara_dsp::callsign_air::link_codebook` gives it); renamed to the 2300 Hz numbers here.
    pub fn from_book(caller: &str, listener: &str, bw: u32, raw: BTreeMap<(Sender, u8, u8), Vec<Symbol>>, set: TableSet) -> Link {
        let book: BTreeMap<_, _> = raw.into_iter().map(|((s, f, m), v)| ((s, f, canonical_entry(bw, f, m)), v)).collect();
        let request = book.get(&(Sender::Caller, 0, code::REQUEST)).map(|v| v.iter().map(|s| s[0]).collect()).unwrap_or_default();
        Link { caller: caller.into(), listener: listener.into(), bw, set, book, request }
    }

    /// The first request: the 10-symbol fixed prefix and the 31-symbol message.
    pub fn connect_request(&self) -> Vec<Symbol> {
        let mut v: Vec<Symbol> = REQUEST_PREFIX.iter().map(|&t| vec![t]).collect();
        v.extend(self.request.iter().map(|&t| vec![t]));
        v
    }

    /// The prefixed connect response announcing handshake level `level`.
    pub fn response_at(&self, level: i32) -> Option<Vec<Symbol>> {
        let msg = canonical_msg(self.bw, (response_base(self.bw) as i32 + level - 1) as u8);
        let body = self.book.get(&(Sender::Listener, 1, msg))?;
        let mut v: Vec<Symbol> = RESPONSE_PREFIX.iter().map(|&t| vec![t]).collect();
        v.extend(body.iter().map(|s| vec![s[0]]));
        Some(v)
    }

    pub fn connect_response(&self) -> Option<Vec<Symbol>> {
        self.response_at(HANDSHAKE_LEVEL)
    }

    /// A single-tone burst (family 0 or 1), sync tone included.
    pub fn single(&self, sender: Sender, family: u8, msg: u8) -> Option<Vec<Symbol>> {
        let body = self.book.get(&(sender, family, msg))?;
        let mut v = vec![vec![SYNC_TONE[family as usize]]];
        v.extend(body.iter().map(|s| vec![s[0]]));
        Some(v)
    }

    /// A family-2 burst with a 1- or 4-symbol sync.
    pub fn two_tone(&self, sender: Sender, msg: u8, sync: u8) -> Option<Vec<Symbol>> {
        let body = self.book.get(&(sender, 2, msg))?;
        let mut v: Vec<Symbol> = SYNC[..sync as usize].iter().map(|s| s.to_vec()).collect();
        v.extend(body.iter().cloned());
        Some(v)
    }

    /// A burst by name.
    pub fn message(&self, name: &Name) -> Option<Vec<Symbol>> {
        match *name {
            Name::Request => Some(self.connect_request()),
            Name::Response => self.connect_response(),
            Name::ResponseL(l) => self.response_at(l as i32),
            Name::Burst { sender, fam, msg, sync } => {
                if fam < 2 {
                    self.single(sender, fam, msg)
                } else {
                    self.two_tone(sender, msg, sync.unwrap_or(4))
                }
            }
        }
    }

    /// Every burst of the link by name (both sync lengths for family 2), request and responses
    /// first, then the book in key order.
    pub fn all_messages(&self) -> Vec<(Name, Vec<Symbol>)> {
        let mut out = vec![(Name::Request, self.connect_request())];
        if let Some(r) = self.connect_response() {
            out.push((Name::Response, r));
        }
        for l in 1..=3u8 {
            if let Some(r) = self.response_at(l as i32) {
                out.push((Name::ResponseL(l), r));
            }
        }
        for &(sender, fam, msg) in self.book.keys() {
            if fam < 2 {
                out.push((Name::burst(sender, fam, msg), self.single(sender, fam, msg).unwrap()));
            } else {
                for k in [1u8, 4] {
                    out.push((Name::two_tone(sender, msg, k), self.two_tone(sender, msg, k).unwrap()));
                }
            }
        }
        out
    }
}

/// The seed term of the caller's own draw of messages 49-50.
const CALLER_PASS_SEED: i64 = vara_dsp::callsign_air::ACK_SEED_OWN;
/// The seed term of the listener's draw of messages 49-50.
const LISTENER_PASS_SEED: i64 = vara_dsp::callsign_air::ACK_SEED_OTHER;
/// Symbols of a family-2 message.
const TWO_TONE_SYMBOLS: usize = 7;
/// Tones of a family-2 symbol.
const TONES_PER_SYMBOL: usize = 2;
/// The highest tone offset within a block (each tone takes one offset draw).
const TONE_OFFSET_MAX: i64 = 6;

/// Where family 2's tones sit in a mode: blocks `0..=last_block` of `width` bins from bin
/// `first`.
struct ToneBlocks {
    last_block: i64,
    width: u16,
    first: u16,
}

/// Family 2's tone blocks by the mode index of `vara_dsp::callsign_air::mode_index`.
fn tone_blocks(mode: usize) -> ToneBlocks {
    match mode {
        1 => ToneBlocks { last_block: 1, width: 14, first: 50 },
        2 => ToneBlocks { last_block: 4, width: 14, first: 29 },
        _ => ToneBlocks { last_block: 5, width: 14, first: 22 },
    }
}

/// The LCG state after messages 49-50 are drawn from the caller's hash in the pass whose
/// seed term is `pass_seed` ([`CALLER_PASS_SEED`] or [`LISTENER_PASS_SEED`]): family 2's seven
/// two-tone symbols each take two distinct tone-block draws (a repeat drawn again) and two
/// offset draws. The reseed is the hash plus the family number plus the pass's term plus the
/// table set's seed offset.
fn frame_ack_state(caller: &str, bw: u32, pass_seed: i64, set: TableSet) -> Result<u32, String> {
    use vara_dsp::lcg24::Lcg24;
    let hash = vara_dsp::callsign_air::call_hash(caller).ok_or("caller not Latin-1")? as i64;
    let mode = vara_dsp::callsign_air::mode_index(bw).ok_or_else(|| format!("unknown bandwidth {bw}"))?;
    let blocks = tone_blocks(mode as usize);
    let mut lcg = Lcg24::new();
    lcg.reseed(hash + crate::name::TWO_TONE as i64 + pass_seed + set.seed_offset());
    for _msg in [code::CLAIM, code::ACK] {
        for _ in 0..TWO_TONE_SYMBOLS {
            let mut base: Vec<u16> = Vec::with_capacity(TONES_PER_SYMBOL);
            for _ in 0..TONES_PER_SYMBOL {
                loop {
                    let v = lcg.int_below(blocks.last_block + 1) as u16 * blocks.width + blocks.first;
                    if !base.contains(&v) {
                        base.push(v);
                        break;
                    }
                }
            }
            for _ in 0..TONES_PER_SYMBOL {
                lcg.int_below(TONE_OFFSET_MAX + 1);
            }
        }
    }
    Ok(lcg.seed)
}

/// The caller's LCG state after it draws messages 49-50 from its own call's hash: the
/// last reseed before its first frame.
pub fn caller_link_state(caller: &str, bw: u32, set: TableSet) -> Result<u32, String> {
    frame_ack_state(caller, bw, CALLER_PASS_SEED, set)
}

/// The listener's LCG state after it draws messages 49-50 from the caller's hash; its first
/// frame of a two-way link is drawn 3 draws on from here.
pub fn listener_link_state(caller: &str, bw: u32, set: TableSet) -> Result<u32, String> {
    frame_ack_state(caller, bw, LISTENER_PASS_SEED, set)
}

/// The caller's LCG stream for frame preambles: `floor(u * 2^bits)` per drawn value `u`.
#[derive(Clone, Debug)]
pub struct PreambleStream {
    pub state: u32,
    pub drawn: u64,
}

impl PreambleStream {
    /// The caller's stream (from its link state).
    pub fn new(caller: &str, bw: u32, set: TableSet) -> Result<PreambleStream, String> {
        Ok(PreambleStream::with_state(caller_link_state(caller, bw, set)?))
    }

    /// From a given LCG state.
    pub fn with_state(state: u32) -> PreambleStream {
        PreambleStream { state, drawn: 0 }
    }

    fn step(s: u32) -> u32 {
        vara_dsp::lcg24::lcg_step(s)
    }

    pub fn peek(&self, n: usize, bits: u32, skip: usize) -> Vec<u32> {
        let mut s = self.state;
        for _ in 0..skip {
            s = Self::step(s);
        }
        (0..n)
            .map(|_| {
                s = Self::step(s);
                (((s as u64) << bits) >> 24) as u32
            })
            .collect()
    }

    pub fn draw(&mut self, n: usize, bits: u32) -> Vec<u32> {
        let out = self.peek(n, bits, 0);
        self.skip(n);
        out
    }

    pub fn skip(&mut self, n: usize) {
        for _ in 0..n {
            self.state = Self::step(self.state);
        }
        self.drawn += n as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::name::n;

    #[test]
    fn response_names() {
        for bw in [500u32, 2300, 2750] {
            for l in 1..=4 {
                for p in [false, true] {
                    let name = response_name(bw, l, p);
                    assert_eq!(response_level(&name, bw), Some(l), "{bw} {l} {p} {name}");
                }
            }
        }
        assert_eq!(response_name(2300, 3, false), n("listener f1 m17"));
        assert_eq!(response_level(&n("listener f2 m49 s4"), 2300), None);
    }
}
