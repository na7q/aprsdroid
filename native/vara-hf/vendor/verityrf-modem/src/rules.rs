//! The link-level rules both state machines share: rate steps, the levels a resend, a poll
//! drop and a turn go at, the caller's control families. Pure functions.

use crate::code;
use crate::levels;
use crate::snr;

/// Rate commands: listener message -> level step (the holds and acknowledgements step 0).
pub fn rate_step(msg: u8) -> Option<i32> {
    code::rate_step(msg)
}

pub fn is_rate_msg(msg: u8) -> bool {
    rate_step(msg).is_some()
}

/// The repeat request.
pub const REPEAT: u8 = code::REPEAT;

/// `n`, or one lower when `n` is a flagged level above `floor` (a drop onto a flagged level
/// goes one level further).
pub fn off_flagged(n: i32, floor: i32, flagged: impl Fn(i32) -> bool) -> i32 {
    if flagged(n) && n > floor { n - 1 } else { n }
}

/// One level down from `level` (not below L1), and off a flagged level.
pub fn one_down(level: i32, flagged: &[i32]) -> i32 {
    off_flagged((level - 1).max(1), 1, |l| flagged.contains(&l))
}

/// The level of the handshake frame, of the first data frame after the setup, and of the
/// connect response without a level prefix.
pub const HANDSHAKE_LEVEL: i32 = 4;

/// The highest level a poll's drop lands on (the caller's resend after the listener's
/// [`code::RESYNC`], and the listener's expectation).
pub const POLL_DROP_CAP: i32 = 9;

/// The level a caller re-sends at straight after a repeat request at 2300 Hz, by level
/// (`repeat_level` is the rule the state machines use).
pub fn repeat_level_table(level: i32) -> Option<i32> {
    Some(match level {
        2 => 1,
        3 => 2,
        4 => 2,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 6,
        9 => 7,
        10 => 9,
        11 => 10,
        12 => 10,
        13 => 12,
        14 => 12,
        15 => 14,
        16 => 14,
        _ => return None,
    })
}

/// The level the listener expects a resend at after its repeat request: down 1, 2 after a
/// climb of 4 or more since its last hold or drop, 3 after 6; then one more off a flagged
/// level.
pub fn repeat_level(level: i32, climb: i32, flagged: &[i32]) -> i32 {
    repeat_level_by(level, climb, |l| flagged.contains(&l))
}

/// [`repeat_level`] with the flagged levels given as a test.
pub fn repeat_level_by(level: i32, climb: i32, flagged: impl Fn(i32) -> bool) -> i32 {
    let step = if climb >= 6 {
        3
    } else if climb >= 4 {
        2
    } else {
        1
    };
    off_flagged((level - step).max(1), 1, flagged)
}

/// The turn cap per compression (the listener's expectation for this station's first frame of
/// a turn).
pub fn turn_level_cap(compression: Compression) -> i32 {
    match compression {
        Compression::Text => 5,
        _ => 6,
    }
}

pub const FS_LEVEL_CAP: i32 = 14;
/// dB over a level's S/N threshold for that level to be chosen
pub const SNR_MARGIN: f64 = 3.0;

/// The link's COMPRESSION mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Compression {
    #[default]
    Off,
    Text,
    Files,
}

impl Compression {
    pub fn as_str(self) -> &'static str {
        match self {
            Compression::Off => "OFF",
            Compression::Text => "TEXT",
            Compression::Files => "FILES",
        }
    }
    pub fn parse(s: &str) -> Option<Compression> {
        match s {
            "OFF" => Some(Compression::Off),
            "TEXT" => Some(Compression::Text),
            "FILES" => Some(Compression::Files),
            _ => None,
        }
    }
}

/// A B2F `FS ...` answer as a station recognises it in its host's write: one write of at least
/// five bytes that starts `FS ` and ends with CR.
pub fn is_fs_line(data: &[u8]) -> bool {
    data.len() >= 5 && &data[..3] == b"FS " && data[data.len() - 1] == b'\r'
}

/// A B2F `FQ` (the session's last word) as one host write of exactly `FQ` CR. The station whose
/// host wrote it disconnects when the other answers the frame that carried it.
pub fn is_fq_line(data: &[u8]) -> bool {
    data == b"FQ\r"
}

/// A host write that ends with a B2F prompt: at least six bytes, the last two `>` CR.
pub fn is_prompt_write(data: &[u8]) -> bool {
    data.len() >= 6 && data.ends_with(b">\r")
}

/// The listener's first turn, when nothing is queued: it answers the caller's setup bursts with
/// m49 (holding the channel for its host's first words) until this long after it took the
/// handshake frame, then with m50 (s).
pub const ANSWER_HOLD_EMPTY: f64 = 3.3;
/// The same with bytes queued that neither end with a prompt nor fill the first frame: the
/// listener holds until this long after the handshake frame, then sends them (s).
pub const ANSWER_HOLD_QUEUED: f64 = 4.5;
/// The host bytes a station keeps for the first-turn fill test.
pub const ANSWER_FILL_KEEP: usize = 500;

/// The first frame of a turn: its 3-bit field (control byte bits 2-4) as the frame builder
/// gives it, or raised.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TurnHint {
    #[default]
    Normal,
    /// 6, whatever follows
    Max,
    /// at least `hint_table_minimum` of the frame's level
    TableMinimum,
}

/// The turn cap the first-frame rules compare with: the turn cap, one lower under TEXT.
pub fn turn_cap_comp(bw: u32, compression: Compression) -> i32 {
    turn_cap_bw(bw) - if compression == Compression::Text { 1 } else { 0 }
}

/// The payload a level's frame carries in the turn rules' measure (frame bytes before the CRC,
/// less one).
fn turn_payload(bw: u32, level: i32) -> usize {
    crate::levels::level(bw, level.clamp(1, 17)).map(|r| r.size.saturating_sub(1)).unwrap_or(0)
}

/// The least field the first frame of a turn at `level` carries when the turn started on a
/// full first frame (or on the hold's timeout): how far the receiver may climb so that two
/// frames reach the turn cap's frame size. 0 at and above the levels where a frame and the one
/// below it already reach it.
pub fn hint_table_minimum(bw: u32, compression: Compression, level: i32) -> u8 {
    let cap = turn_cap_comp(bw, compression);
    let p = |l: i32| turn_payload(bw, l);
    let target = p(cap);
    if level == 1 {
        if 2 * p(1) >= target {
            return 2;
        }
    } else {
        if p(level - 1) + p(level) >= target {
            return 0;
        }
        if 2 * p(level) >= target {
            return 2;
        }
    }
    for (k, f) in [(1, 3u8), (2, 4), (3, 5)] {
        if level + k <= 17 && p(level + k) + p(level) >= target {
            return f;
        }
    }
    6
}

/// A turn that starts on the other station's go-ahead with `queued` bytes for this station's
/// first frame at `level`: true when the station holds the channel once more (m49) for its
/// host to add more — the bytes fit one frame, the level is above the turn cap, and this queue
/// length was not held for already (`last_held`).
pub fn small_queue_hold(bw: u32, compression: Compression, level: i32, queued: usize, last_held: usize) -> bool {
    queued > 0
        && queued <= turn_payload(bw, level)
        && level > turn_cap_comp(bw, compression)
        && queued != last_held
}

/// The first frame's field rule for a turn started on the other's go-ahead: the maximum above
/// the turn cap.
pub fn go_ahead_hint(bw: u32, compression: Compression, level: i32) -> TurnHint {
    if level > turn_cap_comp(bw, compression) { TurnHint::Max } else { TurnHint::Normal }
}

/// Whether the host bytes kept since the last frame received (`kept`, at most
/// [`ANSWER_FILL_KEEP`]) fill the first frame at `level`: more than its payload less one, or,
/// under TEXT, more than that once coded (`coded`: (bytes out, bytes taken) of a coding into
/// that room).
pub fn first_frame_filled(bw: u32, kept: usize, level: i32, coded: Option<(usize, usize)>) -> bool {
    if kept >= ANSWER_FILL_KEEP {
        return true;
    }
    let room = turn_payload(bw, level).saturating_sub(1);
    match coded {
        None => kept > room,
        Some((out, taken)) => out > room || taken < kept,
    }
}

/// The extra margin the S/N choice asks of a level above the last frame it received well:
/// none up to one level above it, then 1, 2 and 3 dB at two, three and four or more above.
pub fn climb_margin(level: i32, base: Option<i32>) -> f64 {
    match base {
        None => 0.0,
        Some(b) => (level - b - 1).clamp(0, 3) as f64,
    }
}

/// The S/N -> level choice: the highest level L <= hi, going up from L1, whose threshold
/// (`thresholds[L]`) the S/N exceeds by more than the margin (+ `climb_margin(L, base)`).
pub fn snr_level(snr: f64, hi: i32, thresholds: &[f64], margin: Option<f64>, base: Option<i32>) -> i32 {
    let mut lvl = 1;
    let m = margin.unwrap_or(SNR_MARGIN);
    while lvl < hi && snr - thresholds[(lvl + 1) as usize] > m + climb_margin(lvl + 1, base) {
        lvl += 1;
    }
    lvl
}

/// This station's first data level after the listener's turn whose first frame was at `first`.
pub fn turn_level(
    first: i32,
    compression: Compression,
    fs_answer: bool,
    snr: Option<f64>,
    thresholds: Option<&[f64]>,
) -> i32 {
    if fs_answer {
        return match (snr, thresholds) {
            (Some(s), Some(t)) => snr_level(s, FS_LEVEL_CAP, t, None, None),
            _ => FS_LEVEL_CAP,
        };
    }
    first.min(turn_level_cap(compression)).max(1)
}

/// an unregistered link's partial frames carry 4
pub const UNREGISTERED_CAP: i32 = 4;

/// The turn cap per bandwidth (one lower on a TEXT link).
pub fn turn_cap_bw(bw: u32) -> i32 {
    match bw {
        500 => 7,
        _ => 6,
    }
}

/// The cap after a B2F `FS` per bandwidth.
pub fn fs_cap_bw(bw: u32) -> i32 {
    match bw {
        500 => 15,
        2300 => 14,
        2750 => 15,
        _ => FS_LEVEL_CAP,
    }
}

fn hi_for(compression: Compression, fs: bool, bw: u32) -> i32 {
    if fs {
        fs_cap_bw(bw)
    } else {
        turn_cap_bw(bw) - if compression == Compression::Text { 1 } else { 0 }
    }
}

/// The level a station expects the other's next frame at (the extra byte of its partial
/// frames): its S/N choice up to the turn cap (L5 TEXT), up to the FS cap after its host's
/// B2F `FS` line.
#[allow(clippy::too_many_arguments)]
pub fn expect_level(
    compression: Compression,
    fs_written: bool,
    snr: Option<f64>,
    thresholds: Option<&[f64]>,
    registered: bool,
    top: i32,
    bw: u32,
    base: Option<i32>,
) -> i32 {
    let mut hi = hi_for(compression, fs_written, bw);
    if !registered {
        hi = hi.min(UNREGISTERED_CAP);
    }
    hi = hi.min(top);
    match (snr, thresholds) {
        (Some(s), Some(t)) => snr_level(s, hi, t, None, base),
        _ => hi,
    }
}

/// The S/N reading of a control burst on a clean link (dB, the low end of 4-11).
pub const CTL_SNR_STANDIN: f64 = 6.5;
/// The 3 dB margin plus the extra 0-3 dB at levels well above the base.
pub const CTL_MARGIN: f64 = 6.0;

/// The level a caller expects the listener's first frame of a turn at.
pub fn listener_turn_level(
    compression: Compression,
    fs_answer: bool,
    snr: Option<f64>,
    thresholds: Option<&[f64]>,
    recomputed: bool,
    bw: u32,
) -> i32 {
    let hi = hi_for(compression, fs_answer, bw);
    let (s, t) = match (snr, thresholds) {
        (Some(s), Some(t)) => (s, t),
        _ => return hi,
    };
    if recomputed {
        return snr_level(s.min(CTL_SNR_STANDIN), hi, t, Some(CTL_MARGIN), None);
    }
    snr_level(s, hi, t, None, None)
}

/// Good frames in a row at one level after which the caller sends pairs.
pub const PAIR_RUN: u32 = 6;
/// A pair's answer when only one of its frames was taken ([`code::PAIR_SECOND_ONLY`],
/// [`code::PAIR_FIRST_ONLY`]).
pub fn is_pair_part(msg: u8) -> bool {
    code::is_pair_part(msg)
}

/// The keep-alive after an unanswered "nothing queued" on a chat link (s).
pub const CHAT_PING_AFTER: f64 = 10.1;

/// The part of a level's allowance a control reply also takes (s).
const ALLOW_BASE: f64 = 100.0 * vara_dsp::vara_tables::DECODE_TICK_S;

/// The decode allowance (s) of `level` in mode `bw`: the level record's, the mode's top level's
/// above it ([`crate::listen_sm::top_level`]).
pub fn decode_allowance(bw: u32, level: i32) -> f64 {
    let l = level.clamp(1, crate::listen_sm::top_level(bw)) as usize;
    vara_dsp::vara_tables::level_records(crate::levels::mode_index(bw))[l - 1].decode_allowance()
}

/// The gap (s) from the end of this station's burst to the start of the other's control reply up to
/// which the fixed reply windows hold (a low-latency path, an HF channel's delay and a busy
/// host included); replies later than this on average lengthen them.
pub const NOMINAL_CTRL_GAP: f64 = 1.0;

/// The longest gap (s) after this station's burst at which a burst of the other's counts as
/// its reply.
pub const REPLY_GAP_MAX: f64 = 3.0;

/// A link's reply windows from its measured reply gaps: the running mean gap from the end of
/// this station's control bursts to the start of the other's reply, and per level from the end
/// of its frames to the start of their answers. A window is the fixed one (sized for a
/// low-latency path) lengthened by what the expected gap exceeds that path's: for a control reply
/// the mean gap over [`NOMINAL_CTRL_GAP`]; for a frame's answer at L the level's mean gap
/// (unmeasured levels: the nearest measured level below plus the difference of their decode
/// allowances, else the control gap plus L's allowance) over the nominal control gap plus L's
/// allowance.
#[derive(Clone, Debug)]
pub struct ReplyTiming {
    pub bw: u32,
    ctrl: (f64, u32),
    acks: std::collections::BTreeMap<i32, (f64, u32)>,
}

impl ReplyTiming {
    pub fn new(bw: u32) -> ReplyTiming {
        ReplyTiming { bw, ctrl: (0.0, 0), acks: std::collections::BTreeMap::new() }
    }

    /// A control reply began `gap` s after this station's burst ended (a negative gap is not
    /// counted).
    pub fn ctrl(&mut self, gap: f64) {
        if gap >= 0.0 {
            self.ctrl.0 += gap;
            self.ctrl.1 += 1;
        }
    }

    /// The answer to this station's frame at `level` began `gap` s after it ended.
    pub fn ack(&mut self, level: i32, gap: f64) {
        if gap >= 0.0 {
            let e = self.acks.entry(level).or_insert((0.0, 0));
            e.0 += gap;
            e.1 += 1;
        }
    }

    /// The mean control-reply gap.
    pub fn ctrl_gap(&self) -> Option<f64> {
        (self.ctrl.1 > 0).then(|| self.ctrl.0 / self.ctrl.1 as f64)
    }

    /// The gap expected before the answer to a frame at `level`.
    pub fn ack_gap(&self, level: i32) -> Option<f64> {
        let allow = |l| decode_allowance(self.bw, l);
        if let Some((l0, &(sum, n))) = self.acks.range(..=level).next_back() {
            return Some(sum / n as f64 + allow(level) - allow(*l0));
        }
        self.ctrl_gap().map(|c| c + allow(level) - ALLOW_BASE)
    }

    /// The window after this station's frame at `level` whose fixed length is `fixed`.
    pub fn frame_wait(&self, level: i32, fixed: f64) -> f64 {
        let nominal = NOMINAL_CTRL_GAP + decode_allowance(self.bw, level) - ALLOW_BASE;
        match self.ack_gap(level) {
            Some(d) => fixed + (d - nominal).max(0.0),
            None => fixed,
        }
    }

    /// The window after this station's control burst whose fixed length is `fixed`.
    pub fn ctrl_wait(&self, fixed: f64) -> f64 {
        match self.ctrl_gap() {
            Some(c) => fixed + (c - NOMINAL_CTRL_GAP).max(0.0),
            None => fixed,
        }
    }
}

/// The control families' S/N thresholds (f0, f1, f2).
pub const FAMILY_THRESHOLDS: [f64; 3] = [-21.9, -13.9, -6.9];

/// The most missed tone slots each reply family allows (f0, f1, f2), counted in that family's
/// tones per symbol.
pub const FAMILY_MISSED_MAX: [f64; 3] = [31.0, 1.0, 0.0];

/// The family (0-2) to ask the other station to answer in, from the smoothed control-burst
/// reading `snr` and the `missed` tone slots of a burst heard in family `rx`: going up from
/// f0, each family whose threshold `snr` is above and whose allowance holds the missed slots
/// (scaled by its tones per symbol over `rx`'s, rounded half to even), stopping at the first
/// that fails.
pub fn reply_family(snr: f64, missed: usize, rx: u8) -> u8 {
    let mut out = 0;
    for g in 0..3usize {
        let scaled = (snr::CTL_TONES[g] as f64 / snr::CTL_TONES[rx as usize] as f64 * missed as f64).round_ties_even();
        if snr <= FAMILY_THRESHOLDS[g] || scaled > FAMILY_MISSED_MAX[g] {
            break;
        }
        out = g as u8;
    }
    out
}

/// The reply family a station asks for in its frames' control bytes (bits 6-7): recomputed at
/// every control burst heard from the lower of its reading and the previous burst's, and the
/// larger of its missed slots and the previous burst's. One per link.
#[derive(Clone, Debug, Default)]
pub struct ReplyFamily {
    pub smoother: snr::ControlSmoother,
    prev_missed: usize,
    want: Option<u8>,
}

impl ReplyFamily {
    /// A control burst heard in family `rx` with its reading and missed slots; returns the
    /// family now asked for.
    pub fn heard(&mut self, reading: f64, missed: usize, rx: u8) -> u8 {
        let s = self.smoother.update(reading);
        let m = missed.max(self.prev_missed);
        self.prev_missed = missed;
        let f = reply_family(s, m, rx.min(2));
        self.want = Some(f);
        f
    }
    /// The family asked for: 2 until a burst has been read.
    pub fn family(&self) -> u8 {
        self.want.unwrap_or(2)
    }
    /// The smoothed reading of the last burst heard.
    pub fn snr(&self) -> Option<f64> {
        self.smoother.value
    }
}

/// 0, 1 or 2 (f0/f1/f2): the highest family whose threshold is at or below the level's.
pub fn ctl_family(bw: u32, level: i32) -> u8 {
    let Some(rec) = levels::level(bw, level) else { return 0 };
    let thr = rec.thr_f32();
    (0..3u8).filter(|&f| thr >= FAMILY_THRESHOLDS[f as usize] as f32).max().unwrap_or(0)
}

/// The running climb when a level goes old -> new: rises add up, anything else clears it.
pub fn climb_after(climb: i32, old: i32, new: i32) -> i32 {
    if new > old { climb + (new - old) } else { 0 }
}

/// Levels whose record carries the flag that makes a drop skip one more level.
pub fn poll_skip_levels(bw: u32) -> &'static [i32] {
    static S: std::sync::OnceLock<[Vec<i32>; 3]> = std::sync::OnceLock::new();
    let s = S.get_or_init(|| {
        [500, 2300, 2750].map(|b| (1..=17).filter(|&l| levels::level(b, l).is_some_and(|r| r.skip)).collect())
    });
    match bw {
        500 | 2300 | 2750 => &s[levels::mode_index(bw)],
        _ => &[],
    }
}

/// The receive level a station falls back to when it answers a poll m19: three down after a
/// climb of 6 or more, else two (from L1 stay); one more onto a flagged level.
pub fn poll_drop_level(level: i32, climb: i32, flagged: &[i32]) -> i32 {
    let d = if climb >= 6 {
        3
    } else if level >= 2 {
        2
    } else {
        1
    };
    off_flagged((level - d).max(1), 1, |l| flagged.contains(&l))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_and_poll_drop() {
        assert_eq!(repeat_level(8, 0, poll_skip_levels(500)), 7);
        assert_eq!(repeat_level(8, 0, poll_skip_levels(2300)), 6);
        assert_eq!(repeat_level(9, 0, poll_skip_levels(2300)), 7);
        assert_eq!(repeat_level(12, 6, &[]), 9);
        let fl = [7, 8, 11, 14];
        let (mut lv, mut climb) = (13, climb_after(0, 4, 13));
        let mut seen = vec![];
        for _ in 0..2 {
            let nxt = poll_drop_level(lv, climb, &fl);
            climb = climb_after(climb, lv, nxt);
            lv = nxt;
            seen.push(lv);
        }
        assert_eq!(seen, vec![10, 7]);
        assert_eq!(poll_drop_level(1, 0, &fl), 1);
        assert_eq!((poll_drop_level(5, 0, &fl), poll_drop_level(3, 0, &fl)), (3, 1));
    }

    #[test]
    fn turn_levels() {
        let th = levels::thresholds(2300);
        let th = Some(th.as_slice());
        assert_eq!(turn_level(6, Compression::Text, false, None, None), 5);
        assert_eq!(turn_level(9, Compression::Off, false, None, None), 6);
        assert_eq!(turn_level(6, Compression::Text, true, Some(45.0), th), 14);
        assert_eq!(
            (
                listener_turn_level(Compression::Text, false, Some(45.0), th, false, 2300),
                listener_turn_level(Compression::Text, true, Some(45.0), th, false, 2300),
                listener_turn_level(Compression::Text, true, Some(45.0), th, true, 2300)
            ),
            (5, 14, 8)
        );
        let t = th.unwrap();
        assert_eq!(snr_level(6.54, 14, t, Some(CTL_MARGIN), None), 8);
        assert_eq!(snr_level(11.02, 14, t, Some(CTL_MARGIN), None), 9);
        assert_eq!(expect_level(Compression::Text, true, Some(5.56), th, true, 17, 2300, Some(5)), 8);
        assert_eq!(expect_level(Compression::Text, true, Some(2.23), th, true, 17, 2300, Some(5)), 6);
    }

    #[test]
    fn reply_families() {
        // (reading of the burst in its own family, family heard, missed slots) -> (held, asked)
        let steps: [(f64, u8, usize, f64, u8); 8] = [
            (6.6, 2, 0, 6.6, 2),
            (-7.4, 1, 0, -7.4, 1),
            (-4.4, 2, 0, -7.4, 1),
            (-4.4, 2, 0, -4.4, 2),
            (-5.4, 2, 0, -5.4, 2),
            (-6.8, 2, 0, -6.8, 2),
            (-7.0, 2, 0, -7.0, 1),
            (-7.0, 2, 0, -7.0, 1),
        ];
        let mut r = ReplyFamily::default();
        assert_eq!(r.family(), 2);
        for (i, &(x, rx, m, held, want)) in steps.iter().enumerate() {
            let f = r.heard(x, m, rx);
            assert_eq!((r.snr().unwrap(), f), (held, want), "step {i}");
        }
        // a missed slot holds f1 for that burst and the next
        let mut r = ReplyFamily::default();
        assert_eq!(r.heard(1.6, 0, 2), 2);
        assert_eq!(r.heard(1.6, 1, 2), 1);
        assert_eq!(r.heard(1.6, 0, 2), 1);
        assert_eq!(r.heard(1.6, 0, 2), 2);
        // missed slots of a two-tone burst count half against f0/f1
        assert_eq!(reply_family(1.6, 2, 2), 1);
        assert_eq!(reply_family(1.6, 3, 2), 0);
        assert_eq!(reply_family(1.6, 2, 1), 0);
        assert_eq!(reply_family(-14.0, 0, 2), 0);
        assert_eq!(reply_family(-13.0, 0, 0), 1);
        assert_eq!(reply_family(-30.0, 0, 0), 0);
    }

    #[test]
    fn reply_windows() {
        let mut t = ReplyTiming::new(2300);
        assert_eq!((t.frame_wait(10, 1.4), t.ctrl_wait(1.83)), (1.4, 1.83));
        // a low-latency path keeps the fixed windows at every level, measured or not
        for g in [0.2, 0.9, 0.55] {
            t.ctrl(g);
        }
        t.ack(4, 0.6);
        t.ack(9, 0.8);
        for l in 1..=16 {
            assert_eq!(t.frame_wait(l, 1.4), 1.4, "L{l}");
        }
        assert_eq!(t.ctrl_wait(1.83), 1.83);
        assert_eq!(t.ctrl_wait(1.8), 1.8);
        t.ctrl(-0.1);
        assert!((t.ctrl_gap().unwrap() - 0.55).abs() < 1e-12);
        // replies 0.75 s later than the nominal gap: every window 0.75 s longer
        let mut t = ReplyTiming::new(2300);
        t.ctrl(1.75);
        assert!((t.ctrl_wait(1.83) - 2.58).abs() < 1e-12);
        assert!((t.frame_wait(14, 1.4) - 2.15).abs() < 1e-12);
        // a level's own answers; above it its gap plus the allowances' difference
        t.ack(10, 1.5);
        let d10 = 1.5 - (NOMINAL_CTRL_GAP + decode_allowance(2300, 10) - ALLOW_BASE);
        assert!((t.frame_wait(10, 1.4) - (1.4 + d10)).abs() < 1e-12);
        assert!((t.frame_wait(16, 1.4) - (1.4 + d10)).abs() < 1e-12);
        assert!((t.frame_wait(4, 1.4) - 2.15).abs() < 1e-12);
        assert!((decode_allowance(2300, 16) - 556.0 * 64.0 / 48000.0).abs() < 1e-12);
        assert_eq!(decode_allowance(500, 17), decode_allowance(500, 13));
    }

    #[test]
    fn families() {
        let fams = |bw| (1..18).map(|l| ctl_family(bw, l)).collect::<Vec<_>>();
        assert_eq!(fams(500), vec![0, 0, 0, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 1, 0, 2, 2]);
        let mut want = vec![0, 0, 0, 1];
        want.extend([2; 13]);
        assert_eq!(fams(2300), want);
        assert_eq!(fams(2750), want);
    }
}
