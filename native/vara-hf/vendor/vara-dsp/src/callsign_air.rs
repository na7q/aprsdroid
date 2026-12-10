//! The callsigns on the air: the link's control codebook, regenerated from the two calls.
//!
//! The listener's call is never sent as characters in a connect: its 24-bit hash
//! ([`call_hash`]) is the **seed** of the link's control codebook. Every control burst of a
//! link is a pseudo-random tone pattern drawn from the LCG ([`Lcg24`]) after a reseed from that hash;
//! messages 49 and 50 are redrawn from the **caller's** hash, and 45, 47, 48 and 58 from
//! constants. A station hearing a connect request learns the hash of the call being called;
//! [`listener_hashes`] recovers it from the request's tones (one to three candidates).
//!
//! Families: 0 = 32 symbols of one tone (sync 74 + 31), 1 = 16 of one tone (sync 62 + 15),
//! 2 = 8 two-tone symbols (sync + 7). Tones are FFT bins at N = 512, 12 kHz. The bandwidth
//! mode enters only through the tone alphabet of messages without a fixed one.
//!
//! The caller's call is also in plain form in the session header ([`header_callsign`]).
//!
//! Every reseed adds the table set's seed offset ([`TableSet::seed_offset`]: 0 before 2027,
//! [`crate::table_set::Y2027_SEED_OFFSET`] from 2027), so the codebook, the hash searches and the LCG state the codebook leaves
//! all depend on the set.

use crate::fec::crc16_genibus;
use crate::table_set::TableSet;
use crate::lcg24::{int_below_at, lcg_back, lcg_step, seed_mix_bits, Lcg24, RESTART_MINUS_ONE};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock};

/// Which station sends a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Sender {
    Caller,
    Listener,
}

impl Sender {
    pub fn as_str(self) -> &'static str {
        match self {
            Sender::Caller => "caller",
            Sender::Listener => "listener",
        }
    }
}

/// The bandwidth mode's number (1 = 500 Hz, 2 = 2300, 3 = 2750).
pub fn mode_index(bw: u32) -> Option<u8> {
    match bw {
        500 => Some(1),
        2300 => Some(2),
        2750 => Some(3),
        _ => None,
    }
}

/// Symbols incl. sync, tones per symbol, per family.
pub const FAMILIES: [(usize, usize); 3] = [(32, 1), (16, 1), (8, 2)];
/// The single-tone families' first (sync) symbol.
pub fn sync_tone(family: usize) -> Option<u16> {
    match family {
        0 => Some(74),
        1 => Some(62),
        _ => None,
    }
}
/// The connect request's message number per bandwidth.
pub fn request_msg(bw: u32) -> u8 {
    match bw {
        2300 => 26,
        2750 => 36,
        _ => 31,
    }
}
/// The connect response's message number per bandwidth.
pub fn response_msg(bw: u32) -> u8 {
    match bw {
        2300 => 18,
        2750 => 44,
        _ => 25,
    }
}
/// Drawn from the caller's hash.
pub const FRAME_ACKS: [u8; 2] = [49, 50];
/// The constant message 45 is redrawn from, plus the family and the sender's codebook offset.
pub const MESSAGE_45_SEED: i64 = 0x2D2_77B0;
/// The fixed opening of the connect request.
pub const REQUEST_PREFIX: [u16; 10] = crate::control::CONNECT_PREFIX;
/// The fixed opening of the connect response.
pub const RESPONSE_PREFIX: [u16; 8] = crate::control::CONNECT_RESPONSE_PREFIX;

/// The meaning of a catalogued message (sender, family, message), where known.
pub fn label(sender: Sender, family: usize, msg: u8) -> Option<&'static str> {
    use Sender::*;
    Some(match (sender, family, msg) {
        (Listener, 2, 1) | (Listener, 2, 14) => "rate hold",
        (Listener, 2, 2) => "repeat request",
        (Listener, 2, 5) | (Listener, 2, 7) | (Listener, 2, 8) | (Listener, 2, 9) => "rate up",
        (Listener, 2, 6) => "rate down",
        (Listener, 2, 49) | (Listener, 2, 50) => "frame ack",
        (Caller, 0, 26) | (Caller, 0, 36) | (Caller, 0, 31) => "connect request (short)",
        (Listener, 1, 18) | (Listener, 1, 44) | (Listener, 1, 25) => "connect response (short)",
        (Listener, 1, 16) => "pending m16 (unexplained)",
        (Listener, 1, 17) => "pending m17 (unexplained)",
        (Caller, 2, 12) | (Caller, 2, 13) => "poll",
        (Listener, 1, 19) | (Listener, 0, 19) => "poll reply",
        (Listener, 2, 11) => "after a missed frame (m11, unexplained)",
        _ => return None,
    })
}

/// All catalogued labels (sender, family, message, label).
pub fn labels() -> Vec<(Sender, usize, u8, &'static str)> {
    let mut v = Vec::new();
    for s in [Sender::Caller, Sender::Listener] {
        for f in 0..3 {
            for m in 1..=58u8 {
                if let Some(l) = label(s, f, m) {
                    v.push((s, f, m, l));
                }
            }
        }
    }
    v
}

/// Whose arrays a codebook is drawn as: each station draws both senders' messages, its own
/// with the own-sender seed offsets and the other station's with the other-sender ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum View {
    /// The listener's arrays.
    Listener,
    /// The caller's arrays.
    Caller,
}

impl View {
    /// The station whose arrays these are, as a sender.
    pub fn own(self) -> Sender {
        match self {
            View::Listener => Sender::Listener,
            View::Caller => Sender::Caller,
        }
    }
}

/// Codebook seed offset of a station's own messages.
pub const CODEBOOK_SEED_OWN: i64 = 50;
/// Codebook seed offset of the other station's messages.
pub const CODEBOOK_SEED_OTHER: i64 = 278;
/// Frame-ack (messages 49-50) seed offset of a station's own messages.
pub const ACK_SEED_OWN: i64 = 850;
/// Frame-ack (messages 49-50) seed offset of the other station's messages.
pub const ACK_SEED_OTHER: i64 = 1078;

/// The index a sender's messages have in [`RawTables`] keys: 0 listener, 1 caller.
pub fn sender_index(sender: Sender) -> u8 {
    match sender {
        Sender::Listener => 0,
        Sender::Caller => 1,
    }
}

fn sender_of_index(index: u8) -> Sender {
    if index == 1 { Sender::Caller } else { Sender::Listener }
}

/// The codebook seed offset of `sender`'s messages drawn as `view`'s arrays.
fn codebook_seed(view: View, sender: Sender) -> i64 {
    if view.own() == sender { CODEBOOK_SEED_OWN } else { CODEBOOK_SEED_OTHER }
}

/// The frame-ack seed offset of `sender`'s messages drawn as `view`'s arrays.
fn ack_seed(view: View, sender: Sender) -> i64 {
    if view.own() == sender { ACK_SEED_OWN } else { ACK_SEED_OTHER }
}

fn view_dependent(c: u8) -> bool {
    (27..31).contains(&c) || (32..36).contains(&c) || (37..41).contains(&c)
}

/// The 24-bit callsign hash: `hi(crc(last 3 chars)) << 16 | crc(call)` over the ANSI
/// (Latin-1) bytes; case and SSID matter. `None` for a character outside Latin-1.
pub fn call_hash(call: &str) -> Option<u32> {
    let raw: Vec<u8> = call.chars().map(|c| u8::try_from(c as u32).ok()).collect::<Option<_>>()?;
    let tail = &raw[raw.len().saturating_sub(3)..];
    Some(((crc16_genibus(tail) as u32 >> 8) << 16) | crc16_genibus(&raw) as u32)
}

/// (choices - 1, step, first tone) of a message's tone class.
fn alphabet(cls: u8) -> (i64, u16, u16) {
    match cls {
        1 => (1, 14, 50),
        2 => (4, 14, 29),
        _ => (5, 14, 22),
    }
}

/// The lowest and highest tone the messages of mode `bw` draw from their tone class (a sync
/// tone and the fixed connect prefixes aside).
pub fn mode_tones(bw: u32) -> Option<(u16, u16)> {
    let cls = mode_index(bw)?;
    let (top, step, first) = alphabet(cls);
    let lift = (cls != 1) as u16;
    Some((first, top as u16 * step + first + lift + 2 * 6))
}

fn class(msg: u8, mode: u8) -> u8 {
    if (15..=18).contains(&msg) || (26..=30).contains(&msg) || (36..=40).contains(&msg) {
        2
    } else if (22..=25).contains(&msg) || (31..=35).contains(&msg) || [47, 48, 58].contains(&msg) {
        1
    } else if (41..=44).contains(&msg) {
        3
    } else {
        mode
    }
}

/// One message's tones per symbol after the sync, in draw order.
pub type Tones = Vec<Vec<u16>>;

fn symbols(rng: &mut Lcg24, family: usize, cls: u8) -> Tones {
    symbols_counted(rng, family, cls, &mut 0)
}

/// [`symbols`], adding the draws taken to `draws`.
fn symbols_counted(rng: &mut Lcg24, family: usize, cls: u8, draws: &mut usize) -> Tones {
    let (nsym, nt) = FAMILIES[family];
    (2..=nsym).map(|d| symbol(rng, nt, d, cls, draws)).collect()
}

/// Symbol `d` (2 = the first after the sync) of `nt` tones, in draw order; the draws taken
/// are added to `draws`.
fn symbol(rng: &mut Lcg24, nt: usize, d: usize, cls: u8, draws: &mut usize) -> Vec<u16> {
    let (top, step, first) = alphabet(cls);
    let mut base: Vec<u16> = Vec::with_capacity(nt);
    for _ in 0..nt {
        let v = loop {
            *draws += 1;
            let v = rng.int_below(top + 1) as u16 * step + first;
            if !base.contains(&v) {
                break v;
            }
        };
        base.push(v);
    }
    if d % 2 == 0 && cls != 1 {
        for v in base.iter_mut() {
            *v += 1;
        }
    }
    *draws += nt;
    base.into_iter().map(|v| v + 2 * rng.int_below(7) as u16).collect()
}

/// The transmitted codebook: ([`sender_index`], family, message) -> tones.
pub type RawTables = BTreeMap<(u8, usize, u8), Tones>;

/// The codebook as drawn ([`sender_index`], family, message), messages 49-50 redrawn from
/// `caller_hash` unless `None`, as `view`'s arrays (for the caller, `slots` are its own call
/// hashes). Drawn in table set `set`.
pub fn raw_codebook(listener_hash: i64, caller_hash: Option<i64>, view: View, mode: u8, slots: &[i64], set: TableSet) -> Arc<RawTables> {
    type Key = (i64, Option<i64>, View, u8, Vec<i64>, TableSet);
    static CACHE: OnceLock<Mutex<HashMap<Key, Arc<RawTables>>>> = OnceLock::new();
    let key = (listener_hash, caller_hash, view, mode, slots.to_vec(), set);
    let cache = CACHE.get_or_init(Default::default);
    if let Some(t) = cache.lock().unwrap().get(&key) {
        return t.clone();
    }
    let out = Arc::new(draw_codebook(listener_hash, caller_hash, view, mode, slots, &[0, 1, 2], set));
    cache.lock().unwrap().insert(key, out.clone());
    out
}

/// [`raw_codebook`] for the families `families` only, not cached.
fn draw_codebook(listener_hash: i64, caller_hash: Option<i64>, view: View, mode: u8, slots: &[i64], families: &[usize], set: TableSet) -> RawTables {
    let o = set.seed_offset();
    let mut seeds = slots.to_vec();
    seeds.resize(5.max(seeds.len()), 0);
    let mut out = RawTables::new();
    for sender in [Sender::Listener, Sender::Caller] {
        let index = sender_index(sender);
        let offset = codebook_seed(view, sender);
        for &s in families {
            let si = s as i64;
            let mut rng = Lcg24::new();
            rng.reseed(listener_hash + 10 + si + offset + o);
            for c in 1..=58u8 {
                let n = if c == 41 {
                    Some(listener_hash + 300 + si + offset)
                } else if c == 51 {
                    Some(listener_hash + 1500 + si + offset)
                } else if (26..=40).contains(&c) {
                    let (k, extra) = if c <= 30 {
                        (c - 26, 0)
                    } else if c <= 35 {
                        (c - 31, 7)
                    } else {
                        (c - 36, 8)
                    };
                    let head = if sender == Sender::Caller && k == 0 { listener_hash } else { seeds[k as usize] };
                    Some(head + si + offset + extra)
                } else if [47, 48, 58].contains(&c) {
                    let k = match c {
                        47 => 0xCD80A4,
                        48 => 0xA3CE37,
                        _ => 0x49E730,
                    };
                    Some(si + k + offset)
                } else {
                    None
                };
                if let Some(n) = n {
                    rng.reseed(n + o);
                }
                out.insert((index, s, c), symbols(&mut rng, s, class(c, mode)));
            }
            rng.reseed(si + MESSAGE_45_SEED + offset + o);
            out.insert((index, s, 45), symbols(&mut rng, s, 1));
        }
    }
    if let Some(ch) = caller_hash {
        for sender in [Sender::Listener, Sender::Caller] {
            for &s in families {
                let mut rng = Lcg24::new();
                rng.reseed(ch + s as i64 + ack_seed(view, sender) + o);
                for c in FRAME_ACKS {
                    out.insert((sender_index(sender), s, c), symbols(&mut rng, s, mode));
                }
            }
        }
    }
    out
}

/// A link's codebook: (sender, family, message) -> tones per symbol after the sync (one tone
/// for families 0 and 1, the two tones sorted ascending for family 2).
pub type Codebook = BTreeMap<(Sender, usize, u8), Tones>;

/// Every control message of the link `caller -> listener` in mode `bw` (500/2300/2750) and
/// table set `set`.
pub fn link_codebook(caller: &str, listener: &str, bw: u32, set: TableSet) -> Result<Codebook, String> {
    let ch = call_hash(caller).ok_or("caller not Latin-1")? as i64;
    let lh = call_hash(listener).ok_or("listener not Latin-1")? as i64;
    hash_codebook(Some(ch), lh, bw, set)
}

/// Every control message of the link whose listener hashes to `listener_hash` and whose caller
/// hashes to `caller_hash`, in mode `bw`; without the caller's hash, messages 49 and 50 (drawn
/// from it) are left out.
pub fn hash_codebook(caller_hash: Option<i64>, listener_hash: i64, bw: u32, set: TableSet) -> Result<Codebook, String> {
    let mode = mode_index(bw).ok_or_else(|| format!("unknown bandwidth {bw}"))?;
    let t = match caller_hash {
        Some(ch) => raw_codebook(listener_hash, Some(ch), View::Caller, mode, &[ch], set),
        None => raw_codebook(listener_hash, None, View::Caller, mode, &[], set),
    };
    let mut out = Codebook::new();
    for (&(index, s, c), tones) in t.iter() {
        let sender = sender_of_index(index);
        if view_dependent(c) || (sender == Sender::Listener && [26, 31, 36].contains(&c)) {
            continue;
        }
        if caller_hash.is_none() && FRAME_ACKS.contains(&c) {
            continue;
        }
        let tones = tones
            .iter()
            .map(|p| {
                let mut p = p.clone();
                if p.len() == 2 {
                    p.sort();
                }
                p
            })
            .collect();
        out.insert((sender, s, c), tones);
    }
    Ok(out)
}

/// The messages of one family drawn from the listener's hash alone (as [`hash_codebook`]
/// without the caller's hash), not cached.
pub fn family_codebook(listener_hash: i64, bw: u32, family: usize, set: TableSet) -> Result<Codebook, String> {
    let mode = mode_index(bw).ok_or_else(|| format!("unknown bandwidth {bw}"))?;
    let t = draw_codebook(listener_hash, None, View::Caller, mode, &[], &[family], set);
    let mut out = Codebook::new();
    for ((index, s, c), tones) in t {
        let sender = sender_of_index(index);
        if view_dependent(c) || FRAME_ACKS.contains(&c) || (sender == Sender::Listener && [26, 31, 36].contains(&c)) {
            continue;
        }
        let tones = tones
            .into_iter()
            .map(|mut p| {
                if p.len() == 2 {
                    p.sort();
                }
                p
            })
            .collect();
        out.insert((sender, s, c), tones);
    }
    Ok(out)
}

/// The messages drawn from the caller's hash `caller_hash` alone (49 and 50 of either sender,
/// the listener's short connect requests), every family, keyed as [`hash_codebook`] keys them.
pub fn caller_codebook(caller_hash: i64, bw: u32, set: TableSet) -> Result<Codebook, String> {
    let mode = mode_index(bw).ok_or_else(|| format!("unknown bandwidth {bw}"))?;
    let mut out = Codebook::new();
    for family in 0..3 {
        for r in runs(family, set).into_iter().filter(|r| r.caller_hash) {
            let mut rng = Lcg24::new();
            rng.reseed(caller_hash + r.offset);
            for m in r.first..=r.last {
                let tones = symbols(&mut rng, family, class(m, mode))
                    .into_iter()
                    .map(|mut p| {
                        p.sort();
                        p
                    })
                    .collect();
                out.insert((r.sender, family, m), tones);
            }
        }
    }
    Ok(out)
}

/// Parse a bandwidth given as `2300`, `"2300"` or `"BW2300"`.
pub fn parse_bw(bw: &str) -> Result<u32, String> {
    let s = bw.to_uppercase();
    let s = s.strip_prefix("BW").unwrap_or(&s);
    let m: u32 = s.trim().parse().map_err(|_| format!("unknown bandwidth {bw:?}"))?;
    mode_index(m).map(|_| m).ok_or_else(|| format!("unknown bandwidth {bw:?}"))
}

/// One single-tone message as the whole burst's tones, sync included.
pub fn single_tone(caller: &str, listener: &str, bw: u32, sender: Sender, family: usize, msg: u8, set: TableSet) -> Result<Vec<u16>, String> {
    let cb = link_codebook(caller, listener, bw, set)?;
    let tones = cb.get(&(sender, family, msg)).ok_or("no such message")?;
    let mut v = vec![sync_tone(family).ok_or("not a single-tone family")?];
    v.extend(tones.iter().map(|p| p[0]));
    Ok(v)
}

/// The caller's 41-symbol connect request to `listener` (caller-independent).
pub fn connect_request(listener: &str, bw: u32, set: TableSet) -> Result<Vec<u16>, String> {
    let mode = mode_index(bw).ok_or("unknown bandwidth")?;
    let t = raw_codebook(call_hash(listener).ok_or("not Latin-1")? as i64, None, View::Caller, mode, &[], set);
    let mut v = REQUEST_PREFIX.to_vec();
    v.extend(t[&(sender_index(Sender::Caller), 0, request_msg(bw))].iter().map(|p| p[0]));
    Ok(v)
}

/// The listener's 23-symbol connect response (caller-independent).
pub fn connect_response(listener: &str, bw: u32, set: TableSet) -> Result<Vec<u16>, String> {
    let mode = mode_index(bw).ok_or("unknown bandwidth")?;
    let t = raw_codebook(call_hash(listener).ok_or("not Latin-1")? as i64, None, View::Caller, mode, &[], set);
    let mut v = RESPONSE_PREFIX.to_vec();
    v.extend(t[&(sender_index(Sender::Listener), 1, response_msg(bw))].iter().map(|p| p[0]));
    Ok(v)
}

// --- from the request back to the hash ------------------------------------------------------

/// The 15-bit seeds by the middle state bits their seed mix writes.
fn seeds_by_mix_bits() -> &'static HashMap<u32, Vec<i64>> {
    static T: OnceLock<HashMap<u32, Vec<i64>>> = OnceLock::new();
    T.get_or_init(|| {
        let mut out: HashMap<u32, Vec<i64>> = HashMap::new();
        for n in 0..32768i64 {
            out.entry(seed_mix_bits(n)).or_default().push(n);
        }
        out
    })
}

fn request_offset(bw: u32, set: TableSet) -> i64 {
    set.seed_offset() + CODEBOOK_SEED_OWN + match bw {
        500 => 7,
        2750 => 8,
        _ => 0,
    }
}

/// The 31 tones after the prefix of a connect request to the listener hashing to `h`.
pub fn request_tones(h: i64, bw: u32, set: TableSet) -> Vec<u16> {
    let mut rng = Lcg24::new();
    rng.reseed(h + request_offset(bw, set));
    symbols(&mut rng, 0, class(request_msg(bw), mode_index(bw).unwrap())).iter().map(|p| p[0]).collect()
}

/// Per heard tone, the (`int_below(top + 1)`, `int_below(7)`) draws of tone class `cls` that sound it within
/// `slack` bins; `idx` 0 is the first tone after the sync. None if a tone fits no draw.
fn tone_draws(tones: &[u16], cls: u8, slack: i64) -> Option<Vec<Vec<(i64, i64)>>> {
    let (top, step, first) = alphabet(cls);
    let mut out = Vec::with_capacity(tones.len());
    for (idx, &tone) in tones.iter().enumerate() {
        let d = idx + 2;
        let par = if d % 2 == 0 && cls != 1 { 1 } else { 0 };
        let mut ij = Vec::new();
        for t in tone as i64 - slack..=tone as i64 + slack {
            let v = t - first as i64 - par;
            let (i, j) = (v.div_euclid(step as i64), v.rem_euclid(step as i64));
            if 0 <= i && i <= top && j <= 12 && j % 2 == 0 {
                ij.push((i, j / 2));
            }
        }
        if ij.is_empty() {
            return None;
        }
        out.push(ij);
    }
    Some(out)
}

/// Every LCG state (of all 2^24) whose next draws are `draws` (one (`int_below(top + 1)`,
/// `int_below(7)`) pair per tone), ascending; stops once more than `limit` are found. Only the
/// states whose second draw (the first tone's `int_below(7)`) gives an allowed value are
/// tried, each stepped back to check the first draw.
fn states_drawing(draws: &[Vec<(i64, i64)>], top: i64, limit: usize) -> Vec<u32> {
    let Some(head) = draws.first() else { return vec![] };
    let mut firsts: Vec<(i64, i64)> = head.clone();
    firsts.sort();
    firsts.dedup();
    let span = (1u64 << 24) as f64 / 7.0;
    let mut survivors = Vec::new();
    'pair: for (i, j) in firsts {
        let lo = ((j as f64 * span).floor() as i64 - 4).max(0) as u32;
        let hi = (((j + 1) as f64 * span).ceil() as i64 + 4).min(1 << 24) as u32;
        'state: for x2 in lo..hi {
            if int_below_at(x2, 7) != j {
                continue;
            }
            let x1 = lcg_back(x2, 1);
            if int_below_at(x1, top + 1) != i {
                continue;
            }
            let mut x = x2;
            for ij in &draws[1..] {
                let x1 = lcg_step(x);
                let r1 = int_below_at(x1, top + 1);
                if !ij.iter().any(|&(i, _)| r1 == i) {
                    continue 'state;
                }
                let x2 = lcg_step(x1);
                let r2 = int_below_at(x2, 7);
                if !ij.iter().any(|&(i, j)| r1 == i && r2 == j) {
                    continue 'state;
                }
                x = x2;
            }
            survivors.push(lcg_back(x1, 1));
            if survivors.len() > limit {
                break 'pair;
            }
        }
    }
    survivors.sort();
    survivors
}

/// The tones a connect request's message symbol `idx` (0: the first after the prefix) can
/// sound in mode `bw`, ascending; empty for an unknown bandwidth.
pub fn request_alphabet(bw: u32, idx: usize) -> Vec<u16> {
    let Some(mode) = mode_index(bw) else { return Vec::new() };
    let cls = class(request_msg(bw), mode);
    let (top, step, first) = alphabet(cls);
    let par = u16::from((idx + 2) % 2 == 0 && cls != 1);
    let mut v: Vec<u16> = (0..=top as u16).flat_map(|i| (0..7u16).map(move |j| first + i * step + par + 2 * j)).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// The listener `call_hash` values a connect request's 31 tones (after the prefix) allow,
/// each heard tone allowed `slack` bins off; empty if nothing (or more than one LCG state)
/// fits. Searches all 2^24 LCG states.
pub fn listener_hashes(suffix: &[u16], bw: u32, slack: i64, set: TableSet) -> Result<Vec<i64>, String> {
    let mode = mode_index(bw).ok_or_else(|| format!("unknown bandwidth {bw}"))?;
    if suffix.len() != 31 {
        return Err("a request suffix has 31 tones".into());
    }
    let cls = class(request_msg(bw), mode);
    let (top, _, _) = alphabet(cls);
    let Some(steps) = tone_draws(suffix, cls, slack) else { return Ok(vec![]) };
    let survivors = states_drawing(&steps, top, 1);
    if survivors.len() != 1 {
        return Ok(vec![]);
    }
    let base = lcg_step(RESTART_MINUS_ONE);
    let mids = seeds_by_mix_bits();
    let offset = request_offset(bw, set);
    let mut y = survivors[0];
    let mut found = Vec::new();
    for k in 1..(1i64 << 10) {
        y = lcg_back(y, 1);
        if (y & 0xFF00_00FF) != (base & 0xFF00_00FF) {
            continue;
        }
        if let Some(ns) = mids.get(&(y & 0xFF_FF00)) {
            for &n15 in ns {
                let h = (k - 1) * 32768 + n15 - offset;
                if (0..1 << 24).contains(&h)
                    && request_tones(h, bw, set).iter().zip(suffix).all(|(&a, &b)| (a as i64 - b as i64).abs() <= slack)
                {
                    found.push(h);
                }
            }
        }
    }
    found.sort();
    Ok(found)
}

// --- any single-tone message back to its hash ------------------------------------------------

/// A single-tone message a heard burst can be, and the hash that draws its tones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MessageHash {
    pub sender: Sender,
    pub family: usize,
    pub msg: u8,
    /// Drawn from the caller's hash (messages 49 and 50), else from the listener's.
    pub caller_hash: bool,
    pub hash: i64,
}

/// Messages drawn one after another after one reseed at `hash + offset`.
struct Run {
    sender: Sender,
    first: u8,
    last: u8,
    offset: i64,
    caller_hash: bool,
}

/// The reseeds of a single-tone family's codebook and the messages each draws, as
/// [`raw_codebook`] draws them for the caller's arrays (message 45 is redrawn from a constant).
fn runs(family: usize, set: TableSet) -> Vec<Run> {
    // the family number and the set's seed offset enter every reseed
    let s = family as i64 + set.seed_offset();
    let mut v = Vec::new();
    for sender in [Sender::Caller, Sender::Listener] {
        let (l, l2) = (codebook_seed(View::Caller, sender), ack_seed(View::Caller, sender));
        v.push(Run { sender, first: 1, last: 25, offset: 10 + s + l, caller_hash: false });
        v.push(Run { sender, first: 41, last: 46, offset: 300 + s + l, caller_hash: false });
        v.push(Run { sender, first: 51, last: 57, offset: 1500 + s + l, caller_hash: false });
        v.push(Run { sender, first: 49, last: 50, offset: s + l2, caller_hash: true });
        // the short connect requests: the caller's from the listener's hash, the listener's
        // from the caller's
        for (m, extra) in [(26u8, 0i64), (31, 7), (36, 8)] {
            v.push(Run { sender, first: m, last: m, offset: s + l + extra, caller_hash: sender == Sender::Listener });
        }
    }
    v
}

/// The tones after the sync of a single-tone message drawn `skip` draws after `reseed(n)`.
fn drawn_tones(n: i64, skip: usize, family: usize, cls: u8) -> Vec<u16> {
    let mut rng = Lcg24::new();
    rng.reseed(n);
    for _ in 0..skip {
        rng.next_unit();
    }
    symbols(&mut rng, family, cls).iter().map(|p| p[0]).collect()
}

/// Whether drawn symbols sound the heard ones: each tone (two-tone symbols sorted) within
/// `slack` bins.
fn sounds(drawn: &[Vec<u16>], heard: &[Vec<u16>], slack: i64) -> bool {
    drawn.len() == heard.len()
        && drawn.iter().zip(heard).all(|(d, h)| {
            let mut d = d.clone();
            d.sort();
            d.len() == h.len() && d.iter().zip(h).all(|(&a, &b)| (a as i64 - b as i64).abs() <= slack)
        })
}

/// [`symbol`] of two tones, without allocating.
#[inline]
fn pair(rng: &mut Lcg24, d: usize, cls: u8) -> [u16; 2] {
    let (top, step, first) = alphabet(cls);
    let a = rng.int_below(top + 1) as u16 * step + first;
    let b = loop {
        let v = rng.int_below(top + 1) as u16 * step + first;
        if v != a {
            break v;
        }
    };
    let par = if d % 2 == 0 && cls != 1 { 1 } else { 0 };
    let ja = rng.int_below(7) as u16;
    let jb = rng.int_below(7) as u16;
    [a + par + 2 * ja, b + par + 2 * jb]
}

/// Every LCG state whose next draws are the two-tone symbols `heard` (each pair sorted) of
/// tone class `cls`, ascending; stops once more than `limit` are found. Only the states whose
/// first draw is an allowed tone are tried.
fn states_sounding(heard: &[Vec<u16>], cls: u8, slack: i64, limit: usize) -> Vec<u32> {
    let (top, step, first) = alphabet(cls);
    let Some(head) = heard.first() else { return vec![] };
    let mut firsts: Vec<i64> = Vec::new();
    for &tone in head {
        for t in tone as i64 - slack..=tone as i64 + slack {
            let v = t - first as i64 - if cls != 1 { 1 } else { 0 };
            for j in 0..=6 {
                let w = v - 2 * j;
                if w >= 0 && w % step as i64 == 0 && w / (step as i64) <= top {
                    firsts.push(w / step as i64);
                }
            }
        }
    }
    firsts.sort();
    firsts.dedup();
    let span = (1u64 << 24) as f64 / (top + 1) as f64;
    let mut survivors = Vec::new();
    'outer: for i in firsts {
        let lo = ((i as f64 * span).floor() as i64 - 4).max(0) as u32;
        let hi = (((i + 1) as f64 * span).ceil() as i64 + 4).min(1 << 24) as u32;
        'state: for x1 in lo..hi {
            if int_below_at(x1, top + 1) != i {
                continue;
            }
            let x0 = lcg_back(x1, 1);
            let mut rng = Lcg24::with_state(x0);
            for (k, want) in heard.iter().enumerate() {
                let [a, b] = pair(&mut rng, k + 2, cls);
                let (a, b) = if a <= b { (a, b) } else { (b, a) };
                if (a as i64 - want[0] as i64).abs() > slack || (b as i64 - want[1] as i64).abs() > slack {
                    continue 'state;
                }
            }
            survivors.push(x0);
            if survivors.len() > limit {
                break 'outer;
            }
        }
    }
    survivors.sort();
    survivors
}

/// Every (sender, message, hash) whose burst of `family` (0: 32 single-tone symbols, 1: 16, 2:
/// the 7 two-tone symbols after a codeword's sync) sounds `heard` (the symbols after the sync,
/// two-tone pairs sorted), each tone within `slack` bins, in mode `bw`. Searches all 2^24 LCG
/// states once per tone class the tones fit; a class that more than four states fit says
/// nothing.
///
/// `of_caller` keeps only the messages drawn from the caller's hash (`Some(true)`) or from the
/// listener's (`Some(false)`).
pub fn message_hashes(heard: &[Vec<u16>], family: usize, bw: u32, slack: i64, of_caller: Option<bool>, set: TableSet) -> Result<Vec<MessageHash>, String> {
    let mode = mode_index(bw).ok_or_else(|| format!("unknown bandwidth {bw}"))?;
    let (nsym, nt) = *FAMILIES.get(family).ok_or("no such family")?;
    if heard.len() != nsym - 1 || heard.iter().any(|p| p.len() != nt) {
        return Err(format!("family {family} has {} symbols of {nt} tones after the sync", nsym - 1));
    }
    let rs: Vec<Run> = runs(family, set).into_iter().filter(|r| of_caller.is_none_or(|c| c == r.caller_hash)).collect();
    let mut classes: Vec<u8> = rs.iter().flat_map(|r| (r.first..=r.last).filter(|&m| m != 45).map(|m| class(m, mode))).collect();
    classes.sort();
    classes.dedup();
    let mut out = Vec::new();
    for cls in classes {
        let survivors = if nt == 1 {
            let tones: Vec<u16> = heard.iter().map(|p| p[0]).collect();
            let Some(steps) = tone_draws(&tones, cls, slack) else { continue };
            states_drawing(&steps, alphabet(cls).0, 4)
        } else {
            states_sounding(heard, cls, slack, 4)
        };
        if survivors.len() > 4 {
            continue;
        }
        for x0 in survivors {
            out.extend(reseeds_before(x0, heard, family, mode, cls, slack, &rs));
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// The messages of `rs` whose draws start at state `x0` after a reseed from a hash in range,
/// sounding `heard`: the reseed found by walking the generator back from `x0`.
fn reseeds_before(x0: u32, heard: &[Vec<u16>], family: usize, mode: u8, cls: u8, slack: i64, rs: &[Run]) -> Vec<MessageHash> {
    let (nsym, nt) = FAMILIES[family];
    let per = 2 * (nsym - 1) * nt;
    let longest = rs.iter().map(|r| (r.last - r.first) as usize * (per + 4 * (nsym - 1))).max().unwrap_or(0);
    let base = lcg_step(RESTART_MINUS_ONE);
    let mids = seeds_by_mix_bits();
    const KMAX: usize = 1 + (((1 << 24) + 4096) >> 15);
    let mut out = Vec::new();
    let mut y = x0;
    for t in 1..=(longest + KMAX) {
        y = lcg_back(y, 1);
        if (y & 0xFF00_00FF) != (base & 0xFF00_00FF) {
            continue;
        }
        let Some(ns) = mids.get(&(y & 0xFF_FF00)) else { continue };
        for r in rs {
            if nt == 1 {
                // single-tone messages take a fixed number of draws
                for m in r.first..=r.last {
                    let skip = (m - r.first) as usize * per;
                    if m == 45 || class(m, mode) != cls || t <= skip {
                        continue;
                    }
                    let k = (t - skip) as i64;
                    for &n15 in ns {
                        let n = (k - 1) * 32768 + n15;
                        let h = n - r.offset;
                        if (0..1 << 24).contains(&h) && sounds(&drawn_tones(n, skip, family, cls).iter().map(|&v| vec![v]).collect::<Vec<_>>(), heard, slack) {
                            out.push(MessageHash { sender: r.sender, family, msg: m, caller_hash: r.caller_hash, hash: h });
                        }
                    }
                }
                continue;
            }
            // two-tone messages take a varying number: draw the run from each possible reseed
            let mut s = y;
            for k in 1..=KMAX.min(t) {
                s = lcg_step(s);
                let want = t - k;
                let mut rng = Lcg24::with_state(s);
                let mut used = 0usize;
                for m in r.first..=r.last {
                    if used > want {
                        break;
                    }
                    let c = class(m, mode);
                    if used == want {
                        if m != 45 && c == cls && sounds(&symbols(&mut rng, family, c), heard, slack) {
                            for &n15 in ns {
                                let n = (k as i64 - 1) * 32768 + n15;
                                let h = n - r.offset;
                                let mut check = Lcg24::new();
                                check.reseed(n);
                                if (0..1 << 24).contains(&h) && check.seed == s {
                                    out.push(MessageHash { sender: r.sender, family, msg: m, caller_hash: r.caller_hash, hash: h });
                                }
                            }
                        }
                        break;
                    }
                    symbols_counted(&mut rng, family, c, &mut used);
                }
            }
        }
    }
    out
}

/// The calls in `calls` a connect request (its 31 tones after the prefix) can be calling.
pub fn name_listener(suffix: &[u16], bw: u32, calls: &[&str], set: TableSet) -> Result<Vec<String>, String> {
    let hs = listener_hashes(suffix, bw, 0, set)?;
    Ok(calls.iter().filter(|c| call_hash(c).is_some_and(|h| hs.contains(&(h as i64)))).map(|c| c.to_string()).collect())
}

// --- the session header ---------------------------------------------------------------------

/// The 6-bit call character code: ' ' = 0, A-Z = 1-26, 0-9 = 27-36.
pub const CALL_CHARS: &[u8; 37] = b" ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// The caller's call from the handshake's 8-byte session header: seven 6-bit characters MSB
/// first (' ' = 0, A-Z = 1-26, 0-9 = 27-36, space padded) and a 6-bit SSID; `None` if not a
/// call.
pub fn header_callsign(header: &[u8]) -> Option<String> {
    if header.len() < 6 {
        return None;
    }
    let bits = header[..6].iter().fold(0u64, |a, &b| (a << 8) | b as u64);
    let codes: Vec<usize> = (0..7).map(|i| ((bits >> (42 - 6 * i)) & 0x3F) as usize).collect();
    if codes.iter().any(|&c| c >= CALL_CHARS.len()) {
        return None;
    }
    let call: String = codes.iter().map(|&c| CALL_CHARS[c] as char).collect();
    let call = call.trim_end_matches(' ');
    if call.is_empty() || call.contains(' ') {
        return None;
    }
    let ssid = bits & 0x3F;
    Some(if ssid != 0 { format!("{call}-{ssid}") } else { call.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: TableSet = TableSet::Pre2027;

    #[test]
    fn the_2027_codebook_is_reseeded_by_the_set_offset() {
        let (ch, lh) = (call_hash("N1CALL").unwrap() as i64, call_hash("N0CALL").unwrap() as i64);
        for bw in [500, 2300, 2750] {
            let old = link_codebook("N1CALL", "N0CALL", bw, P).unwrap();
            let new = link_codebook("N1CALL", "N0CALL", bw, TableSet::Y2027).unwrap();
            assert_eq!(old.len(), new.len());
            assert!(old.iter().all(|(k, v)| new[k] != *v), "{bw}: a message the same in both sets");
            // every run of the 2027 book is the pre-2027 draw from the seed plus the set offset
            for family in [0, 1] {
                let mode = mode_index(bw).unwrap();
                let raw = raw_codebook(lh, Some(ch), View::Caller, mode, &[ch], TableSet::Y2027);
                for (r, r0) in runs(family, TableSet::Y2027).iter().zip(runs(family, P)) {
                    assert_eq!(r.offset, r0.offset + crate::table_set::Y2027_SEED_OFFSET);
                    let h = if r.caller_hash { ch } else { lh };
                    let want: Vec<u16> = raw[&(sender_index(r.sender), family, r.first)].iter().map(|p| p[0]).collect();
                    assert_eq!(drawn_tones(h + r0.offset + crate::table_set::Y2027_SEED_OFFSET, 0, family, class(r.first, mode)), want);
                }
            }
            // a 2027 request names its listener only in the 2027 search
            let req = connect_request("N0CALL", bw, TableSet::Y2027).unwrap();
            let suffix = &req[REQUEST_PREFIX.len()..];
            assert!(listener_hashes(suffix, bw, 0, TableSet::Y2027).unwrap().contains(&lh));
            assert!(!listener_hashes(suffix, bw, 0, P).unwrap().contains(&lh));
        }
    }

    #[test]
    fn hashes() {
        assert_eq!(call_hash("N1CALL"), Some(0xd8a3d7));
        assert_eq!(call_hash("N0CALL"), Some(0xd80986));
        assert_eq!(call_hash("N2CALL"), Some(0xd84d05));
        assert_eq!(call_hash("N0CALL-1"), Some(0x0dffee));
    }

    #[test]
    fn runs_draw_the_codebook() {
        for (caller, listener) in [("N1CALL", "N0CALL"), ("N0CALL-1", "N2CALL")] {
            let (ch, lh) = (call_hash(caller).unwrap() as i64, call_hash(listener).unwrap() as i64);
            for bw in [500, 2300, 2750] {
                let mode = mode_index(bw).unwrap();
                let cb = link_codebook(caller, listener, bw, P).unwrap();
                assert_eq!(cb, hash_codebook(Some(ch), lh, bw, P).unwrap());
                let without = hash_codebook(None, lh, bw, P).unwrap();
                for family in [0, 1] {
                    let per = 2 * (FAMILIES[family].0 - 1);
                    for r in runs(family, P) {
                        for m in r.first..=r.last {
                            if m == 45 {
                                continue;
                            }
                            let h = if r.caller_hash { ch } else { lh };
                            let raw = raw_codebook(lh, Some(ch), View::Caller, mode, &[ch], P);
                            let want: Vec<u16> = raw[&(sender_index(r.sender), family, m)].iter().map(|p| p[0]).collect();
                            let skip = (m - r.first) as usize * per;
                            assert_eq!(drawn_tones(h + r.offset, skip, family, class(m, mode)), want, "{caller}>{listener} {bw} f{family} m{m}");
                            if cb.contains_key(&(r.sender, family, m)) {
                                assert_eq!(without.contains_key(&(r.sender, family, m)), !r.caller_hash);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn caller_messages() {
        let ch = call_hash("N0CALL-1").unwrap() as i64;
        for bw in [500, 2300, 2750] {
            let cb = link_codebook("N0CALL-1", "N2CALL", bw, P).unwrap();
            let own = caller_codebook(ch, bw, P).unwrap();
            let raw = raw_codebook(call_hash("N2CALL").unwrap() as i64, Some(ch), View::Caller, mode_index(bw).unwrap(), &[ch], P);
            for ((sender, family, msg), tones) in &own {
                match cb.get(&(*sender, *family, *msg)) {
                    Some(t) => assert_eq!(t, tones),
                    None => {
                        let mut t = raw[&(sender_index(Sender::Listener), *family, *msg)].clone();
                        t.iter_mut().for_each(|p| p.sort());
                        assert_eq!(&t, tones);
                    }
                }
            }
            assert_eq!(own.len(), 2 * 3 * 2 + 3 * 3);
        }
    }

    #[test]
    fn hashes_from_messages() {
        let (ch, lh) = (call_hash("N0CALL-1").unwrap() as i64, call_hash("N2CALL").unwrap() as i64);
        for (bw, cases) in [
            (500, vec![(Sender::Listener, 1, 1, false), (Sender::Caller, 0, 49, true), (Sender::Caller, 0, 53, false), (Sender::Listener, 2, 7, false)]),
            (2300, vec![(Sender::Listener, 2, 49, true), (Sender::Caller, 1, 14, false)]),
        ] {
            let cb = link_codebook("N0CALL-1", "N2CALL", bw, P).unwrap();
            for (sender, family, msg, of_caller) in cases {
                let t0 = std::time::Instant::now();
                let got = message_hashes(&cb[&(sender, family, msg)], family, bw, 1, None, P).unwrap();
                eprintln!("{bw} f{family} m{msg} {:.2}s {} fits: {:?}", t0.elapsed().as_secs_f64(), got.len(), got.iter().map(|f| (f.msg, f.hash)).collect::<Vec<_>>());
                let want = MessageHash { sender, family, msg, caller_hash: of_caller, hash: if of_caller { ch } else { lh } };
                assert!(got.contains(&want), "{bw} {sender:?} f{family} m{msg}: {got:?}");
                let t0 = std::time::Instant::now();
                let only = message_hashes(&cb[&(sender, family, msg)], family, bw, 1, Some(of_caller), P).unwrap();
                eprintln!("  only {:.2}s {}", t0.elapsed().as_secs_f64(), only.len());
                assert!(only.contains(&want) && only.iter().all(|f| f.caller_hash == of_caller));
            }
        }
    }
}
