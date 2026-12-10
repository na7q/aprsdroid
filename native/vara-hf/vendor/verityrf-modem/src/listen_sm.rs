//! The listener's link state machine: what this station answers when a caller calls it.
//!
//! Pure logic, like [`crate::link_sm::CallerSM`]: [`ListenerSM::heard_control`],
//! [`ListenerSM::heard_frame`] and [`ListenerSM::heard_pair`] take what the receive side made
//! of the caller's last transmission (a control burst named by the matcher, a decoded frame
//! with its S/N, a frame that failed its CRC, or nothing) and return the burst to answer with
//! (a link-codebook name) or None; the host-interface events they cause queue in `events`
//! ([`ListenerSM::take_events`]).
//!
//! ```text
//! request (prefix + f0 m26)       -> response (prefix + f1 m18), PENDING
//! short request (f0 m26)          -> short response (f1 m18), PENDING
//! handshake frame (L4)            -> f2 m49 s4, CONNECTED
//! f1 m(50+L), L 1-7               -> f2 m49 s4; L = the level the listener's first frame of a
//!                                    turn goes at
//! f0 m(50+L)                      -> f2 m50 s4
//! f0 m49                          -> f2 m14 s4 (hold)
//! data frame, CRC good            -> rate command (s1), the rate decision (RatePolicy), in the
//!                                    family the frame's control byte asks for (bits 6-7)
//! data frame, CRC failed / lost   -> f2 m2 s1, repeat request
//! partial frame (the turn's last) -> f2 m49 s4
//! poll f2 m12 s1 / m13 s1         -> the last answer again (in f0) if the poll's toggle is not
//!                                    the listener's; else f1 m19 / f0 m19
//! disconnect f0 m46               -> nothing; DISCONNECTED
//! ```

use std::collections::BTreeMap;

use crate::code::{self, Poll};
use crate::frames;
use crate::levels;
use crate::link;
use crate::name::{self, Name, Sender};
use crate::rules::{self, Compression, FAMILY_THRESHOLDS, PAIR_RUN};

/// The level step a rate command gives (the rate commands only, not the holds that also keep
/// the level).
#[cfg(test)]
fn commanded_step(msg: u8) -> Option<i32> {
    (-1..=4).find(|&s| code::rate_command(s) == Some(msg))
}

/// A listener answer in family 2, with the sync length its message takes.
pub fn ack_name(msg: u8) -> Name {
    let sync = if code::ANSWERS_SHORT_SYNC.contains(&msg) { name::SHORT_SYNC } else { name::LONG_SYNC };
    Name::two_tone(Sender::Listener, msg, sync)
}

/// An answer to a frame in family `fam` (2: [`ack_name`]).
pub fn ack_in(msg: u8, fam: u8) -> Name {
    if fam >= name::TWO_TONE { ack_name(msg) } else { Name::listener(fam, msg) }
}

/// The family a frame asks its answer in (control byte bits 6-7); 2 when it has none.
pub fn asked_family(frame: &RxFrame) -> u8 {
    match frame.data.len() {
        n if n >= 3 => (frame.data[n - 3] >> 6).min(2),
        _ => 2,
    }
}

/// A setup burst's level (`caller f1/f0 m51-m57`).
pub fn setup_level(name: &Name) -> i32 {
    name.msg().unwrap_or(code::SETUP_BASE) as i32 - code::SETUP_BASE as i32
}

/// A caller burst of one of `msgs`, in any family (family 2 with either sync length).
fn caller_any(name: &Name, msgs: &[u8]) -> bool {
    match *name {
        Name::Burst { sender: Sender::Caller, fam, msg, sync } => {
            msgs.contains(&msg)
                && (fam < name::TWO_TONE || matches!(sync, Some(name::SHORT_SYNC) | Some(name::LONG_SYNC)))
                && fam <= name::TWO_TONE
        }
        _ => false,
    }
}

fn caller_fam(name: &Name, fams: &[u8], msgs: &[u8]) -> bool {
    match *name {
        Name::Burst { sender: Sender::Caller, fam, msg, .. } => {
            fams.contains(&fam) && fam < name::TWO_TONE && msgs.contains(&msg)
        }
        _ => false,
    }
}

const SETUP_MSGS: [u8; 7] = [
    code::SETUP_BASE + 1,
    code::SETUP_BASE + 2,
    code::SETUP_BASE + 3,
    code::SETUP_BASE + 4,
    code::SETUP_BASE + 5,
    code::SETUP_BASE + 6,
    code::SETUP_BASE + 7,
];

/// The caller's first setup burst (family 1, `SETUP_BASE + L`).
pub fn is_setup_announce(n: &Name) -> bool {
    caller_fam(n, &[1], &SETUP_MSGS)
}
/// The caller's second setup burst (family 0, `SETUP_BASE + L`).
pub fn is_setup_confirm(n: &Name) -> bool {
    caller_fam(n, &[0], &SETUP_MSGS)
}
/// The caller's setup claim (family 0 [`code::CLAIM`]).
pub fn is_setup_claim(n: &Name) -> bool {
    caller_fam(n, &[0], &[code::CLAIM])
}
/// the caller's polls, in any family and either sync length
pub fn is_poll(n: &Name) -> bool {
    caller_any(n, &[code::POLL_A, code::POLL_B])
}
/// The caller's go-ahead, in any family.
pub fn is_idle_done(n: &Name) -> bool {
    caller_any(n, &[code::GO_AHEAD])
}
/// The caller's "nothing queued", in any family.
pub fn is_idle_quiet(n: &Name) -> bool {
    caller_any(n, &[code::NOTHING_QUEUED])
}
/// The caller's claim, in any family.
pub fn is_idle_resume(n: &Name) -> bool {
    caller_any(n, &[code::CLAIM])
}
/// the caller's disconnect: message 46, or 3 when its CW ID follows, in any family
pub fn is_disconnect(n: &Name) -> bool {
    caller_any(n, &[code::DISCONNECT, code::DISCONNECT_CWID])
}

/// Levels the listener does not take a frame at (500 Hz L15).
pub fn not_taken(bw: u32) -> &'static [i32] {
    if bw == 500 { &[15] } else { &[] }
}

/// The top level per bandwidth.
pub fn top_level(bw: u32) -> i32 {
    match bw {
        500 => 13,
        2750 => 17,
        _ => 16,
    }
}

/// The highest level a +2..+4 rate command may land on.
pub fn jump_cap(bw: u32) -> i32 {
    match bw {
        500 => 15,
        2750 => 15,
        _ => 14,
    }
}

pub const UNREGISTERED_TOP: i32 = 4;

/// The rate step from level `l` toward level `t`: up by at most 4, down by 1.
pub fn steer_step(l: i32, t: i32) -> i32 {
    (t - l).clamp(-1, 4)
}

/// The rate decision's S/N margin (dB) at the start of a link.
const MARGIN_START: f64 = 2.0;
/// The margin never decays below this (dB).
const MARGIN_FLOOR: f64 = 1.5;
/// A failed frame spreads its raise of the margin over this many good frames; a failure within
/// that many good frames of the last raises it further.
const MARGIN_FRAMES: i32 = 15;
/// The margin's decay per good frame at the start of a link (dB).
const MARGIN_DECAY_START: f64 = 0.5 / MARGIN_FRAMES as f64;
/// The raise of the margin by a failed frame (dB).
const MARGIN_RAISE: f64 = 1.0;
/// The extra raise per failure, in a row, at a level above the last frame's (dB).
const MARGIN_RAISE_PER_FAILED_UP: i32 = 4;
/// The most a failure soon after the last raises the margin by further (dB, falling to 0 over
/// [`MARGIN_FRAMES`] good frames).
const MARGIN_RAISE_YOUNG: f64 = 3.0;
/// The up steps the rate decision tries, largest first: (step, least field of the sender's
/// frame that allows it).
const UP_STEPS: [(i32, u8); 4] = [(4, 6), (3, 5), (2, 4), (1, 3)];
/// A frame's field (control byte bits 2-4) of 0: the sender has nothing more for this level.
const FIELD_NONE: u8 = 0;
/// A frame's field of 2: one frame of this level is left (the pair count restarts).
const FIELD_ONE_LEFT: u8 = 2;
/// The S/N a good full frame without a reading is decided at (dB).
const SNR_UNREAD: f64 = 30.0;

/// A full frame's 3-bit field (control byte bits 2-4): where the sender's bytes after it fit.
fn turn_field(frame: &RxFrame) -> u8 {
    (frame.data[frame.data.len() - 3] >> 2) & 7
}

/// What a link has shown of its QAM levels ([`RatePolicy::qam`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QamHistory {
    /// No QAM frame yet, good or failed.
    Unknown,
    /// The first QAM frame failed (and none has come through): no single steps above the
    /// jump cap.
    FailedFirst,
    /// A QAM frame came through.
    Good,
}

impl QamHistory {
    /// `"unknown"`, `"failed_first"` or `"good"`.
    pub fn as_str(self) -> &'static str {
        match self {
            QamHistory::Unknown => "unknown",
            QamHistory::FailedFirst => "failed_first",
            QamHistory::Good => "good",
        }
    }
}

/// The listener's rate decision after a good full frame, and its running S/N margin.
#[derive(Clone, Debug)]
pub struct RatePolicy {
    pub thr: BTreeMap<i32, f64>,
    pub qam: BTreeMap<i32, bool>,
    pub skip: BTreeMap<i32, bool>,
    pub top: i32,
    pub jump_cap: i32,
    pub top_cmd: i32,
    /// the S/N margin (dB) a level's threshold is raised by
    pub margin_db: f64,
    /// the margin's decay per good frame (dB)
    pub margin_decay_db: f64,
    /// good frames since the last raise of the margin
    pub good_since: i32,
    /// what the link has shown of its QAM levels
    pub qam_history: QamHistory,
    pub last_good: i32,
    pub last_level: i32,
    pub failed_ups: i32,
    pub rise: i32,
    pub prev: Option<i32>,
    pub holds: i32,
}

impl RatePolicy {
    pub fn new(bw: u32, registered: bool) -> RatePolicy {
        let rec = levels::records(bw);
        let mut thr = BTreeMap::new();
        let mut qam = BTreeMap::new();
        let mut skip = BTreeMap::new();
        for (i, r) in rec.iter().enumerate() {
            let l = i as i32 + 1;
            thr.insert(l, r.thr());
            qam.insert(l, r.qam);
            skip.insert(l, r.skip);
        }
        let top = top_level(bw);
        RatePolicy {
            thr,
            qam,
            skip,
            top,
            jump_cap: jump_cap(bw),
            top_cmd: if registered { top } else { top.min(UNREGISTERED_TOP) },
            margin_db: MARGIN_START,
            margin_decay_db: MARGIN_DECAY_START,
            good_since: 1,
            qam_history: QamHistory::Unknown,
            last_good: 1,
            last_level: 1,
            failed_ups: 0,
            rise: 0,
            prev: None,
            holds: 0,
        }
    }

    fn is_qam(&self, l: i32) -> bool {
        self.qam.get(&l).copied().unwrap_or(false)
    }

    pub fn good(&mut self, l: i32) {
        self.good_since += 1;
        if self.is_qam(l) {
            self.qam_history = QamHistory::Good;
        }
        self.margin_db = (self.margin_db - self.margin_decay_db).max(MARGIN_FLOOR);
        self.last_good = l;
        if l > self.last_level {
            self.failed_ups = 0;
        }
        self.last_level = l;
    }

    /// The margin and climb state of `base` again (the rest kept): what a speed test's
    /// steering added by the levels it tried is dropped.
    pub fn restore_margin(&mut self, base: &RatePolicy) {
        self.margin_db = base.margin_db;
        self.margin_decay_db = base.margin_decay_db;
        self.good_since = base.good_since.max(1);
        self.failed_ups = base.failed_ups;
        self.qam_history = base.qam_history;
        self.rise = 0;
        self.prev = None;
        self.holds = 0;
    }

    /// A frame at L failed its CRC: raise the margin; returns the level to expect the resend
    /// at (down 1, 2 or 3 by the climb since the last hold or drop).
    pub fn failed(&mut self, l: i32) -> i32 {
        if l >= self.last_good && l > 1 && self.good_since > 0 {
            if self.qam_history == QamHistory::Unknown && self.is_qam(l) {
                self.qam_history = QamHistory::FailedFirst;
            }
            let old = self.margin_db;
            self.margin_db = old + MARGIN_RAISE;
            if l > self.last_level {
                self.margin_db += (MARGIN_RAISE_PER_FAILED_UP * self.failed_ups) as f64;
            }
            if self.good_since < MARGIN_FRAMES {
                self.margin_db += MARGIN_RAISE_YOUNG * (MARGIN_FRAMES - self.good_since) as f64 / MARGIN_FRAMES as f64;
            }
            self.margin_decay_db = (self.margin_db - old) / MARGIN_FRAMES as f64;
        }
        self.good_since = 0;
        if l > self.last_level {
            self.failed_ups += 1;
        }
        self.last_level = l;
        let n = rules::repeat_level_by(l, self.rise, |x| self.skip.get(&x).copied().unwrap_or(false));
        self.set(n);
        self.holds = 0;
        n
    }

    fn set(&mut self, n: i32) {
        match self.prev {
            Some(p) if n > p => self.rise += n - p,
            _ => self.rise = 0,
        }
        self.prev = Some(n);
    }

    /// How far S/N `s` clears the threshold of level `l + k` with the margin and 1 dB per level
    /// of the step beyond the first; None when the step is not allowed: past the top, a jump of
    /// 2 or more past the jump cap or after a failed climb, a single step past the jump cap once
    /// the first QAM frame failed.
    fn headroom(&self, l: i32, k: i32, s: f64) -> Option<f64> {
        if l + k > self.top {
            return None;
        }
        if k >= 2 && (l + k > self.jump_cap || self.failed_ups != 0) {
            return None;
        }
        if k == 1 && l + 1 > self.jump_cap && self.qam_history == QamHistory::FailedFirst {
            return None;
        }
        Some(s - self.thr[&(l + k)] - self.margin_db - (k - 1).max(0) as f64)
    }

    /// The step after a good full frame at L with S/N S and the sender's field f.
    pub fn decide(&mut self, l: i32, s: f64, f: u8) -> i32 {
        self.good(l);
        for (k, need) in UP_STEPS {
            if l < self.top_cmd - (k - 1) && self.headroom(l, k, s).is_some_and(|h| h > 0.0) && f >= need {
                self.set(l + k);
                self.holds = 0;
                return k;
            }
        }
        if l > 1 && (s - self.thr[&l] - self.margin_db < 0.0 || f == FIELD_NONE) {
            let n = (l - 1).max(1);
            self.set(n);
            self.holds = 0;
            return -1;
        }
        self.rise = 0;
        self.holds += 1;
        0
    }
}

/// A burst the receiver offered as a frame (CRC good or not).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RxFrame {
    /// its level; 0 when not known
    pub level: i32,
    pub crc_ok: bool,
    pub partial: bool,
    pub payload: Vec<u8>,
    /// the frame's bytes (the control byte third from the end)
    pub data: Vec<u8>,
    /// a partial frame's extra byte
    pub extra: Option<u8>,
    /// TEXT: the control byte marks a coded block
    pub compressed: bool,
}

impl RxFrame {
    fn extra_level(&self) -> Option<i32> {
        match self.extra {
            Some(e) if e != 0 => Some(e as i32),
            _ => None,
        }
    }
}

/// Host-interface events.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkEvent {
    Pending,
    Connected { caller: Option<String>, registered: bool },
    Data(Vec<u8>),
    /// the caller disconnected; `cw_id`: message 3, its CW ID follows
    Disconnected { cw_id: bool },
    Sn(f64),
    Bitrate(i32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListenerState {
    /// No link: waiting for a connect request.
    Listen,
    /// The response to a prefixed request sent; waits for the handshake frame.
    Pending,
    /// The short response to a bare request (or a chat link's request) sent; waits for the
    /// handshake frame.
    Linking,
    /// The handshake taken; waits for the caller's first setup burst.
    SetupAnnounce,
    /// Waits for the caller's second setup burst.
    SetupConfirm,
    /// Waits for the caller's setup claim.
    SetupClaim,
    /// The link carries data.
    Data,
    Done,
}

impl ListenerState {
    pub const ALL: [ListenerState; 8] = [
        ListenerState::Listen,
        ListenerState::Pending,
        ListenerState::Linking,
        ListenerState::SetupAnnounce,
        ListenerState::SetupConfirm,
        ListenerState::SetupClaim,
        ListenerState::Data,
        ListenerState::Done,
    ];
    pub fn as_str(self) -> &'static str {
        use ListenerState::*;
        match self {
            Listen => "listen",
            Pending => "pending",
            Linking => "linking",
            SetupAnnounce => "setup_announce",
            SetupConfirm => "setup_confirm",
            SetupClaim => "setup_claim",
            Data => "data",
            Done => "done",
        }
    }
    pub fn parse(s: &str) -> Option<ListenerState> {
        Self::ALL.iter().copied().find(|x| x.as_str() == s)
    }
}

/// What one step of the listener's log was about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    /// A control burst (or nothing, in its place).
    Control,
    /// A single frame (decoded, failed, or nothing decodable).
    Frame,
    /// A frame taken as a pair's first, unanswered.
    PairFirst,
    /// A pair of frames.
    Pair,
    /// The last answer taken back (the caller never heard it).
    Unheard,
}

/// One step of the listener's log, typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    pub heard: Heard,
    /// the answer given, if any
    pub answer: Option<Name>,
}

/// What an answer changed, kept until the next burst (`answer_unheard` takes it back).

#[derive(Clone, Debug)]
pub struct Undo {
    pub toggle: Poll,
    pub level: Option<i32>,
    pub candidates: Vec<i32>,
    pub run: u32,
    pub run_level: Option<i32>,
    pub caller_climb: i32,
    pub last_answer: Option<Name>,
    pub pair_first: Option<Vec<u8>>,
}

pub struct ListenerSM {
    pub mycall: String,
    pub bw: u32,
    pub top: i32,
    pub bottom: i32,
    state: ListenerState,
    /// the level the next frame should come at; `None` until a request sets one, and the
    /// handshake level applies ([`ListenerSM::expected_level`])
    pub level: Option<i32>,
    pub caller: Option<String>,
    pub registered: bool,
    pub compression: Compression,
    pub last_answer: Option<Name>,
    /// the last data frame was decoded (and answered with a rate)
    pub last_ok: bool,
    /// the next frame repeats the last unacknowledged one
    pub repeating: bool,
    /// the caller's (coded) byte stream
    pub stream: Vec<u8>,
    /// plaintext bytes passed to the host
    pub delivered: usize,
    /// stream offset of the last frame's chunk
    pub last_start: usize,
    pub text_blocks: Vec<Vec<u8>>,
    /// FILES: stream bytes already expanded
    pub files_done: usize,
    pub events: Vec<LinkEvent>,
    pub log: Vec<String>,
    /// what the last step of `log` heard and answered
    last_step: Option<Step>,
    /// levels the next frame may come at
    pub candidates: Vec<i32>,
    /// the handshake level this station's response names (set by the driver from the request's
    /// reading)
    pub req_level: i32,
    pub pairs: u32,
    /// the pair mode count: good frames in a row at one level
    pub run: u32,
    pub run_level: Option<i32>,
    /// the caller's climb as the listener counts it
    pub caller_climb: i32,
    /// a poll or a long silence since the last good frame
    pub recovery: bool,
    pub last_payload: Option<Vec<u8>>,
    /// what a shorter resend left of a frame already taken: due again
    pub dup_tail: Vec<u8>,
    /// a pair's second taken while its first was lost (m10), and the bytes still due before it
    pub held: Option<Vec<u8>>,
    pub held_need: usize,
    /// a pair's first frame, taken and not yet answered
    pub pair_first: Option<Vec<u8>>,
    /// the listener's pair answers (a lone first silent, m11); off: m2
    pub pair_answers: bool,
    pub undo: Option<Undo>,
    /// the exchange toggle: the poll that asks for a new answer is the other one
    pub toggle: Poll,
    /// the level the caller expects this station's next frame at
    pub peer_expect: Option<i32>,
    pub rate: Option<RatePolicy>,
    /// this station's own turn just ended: the caller's next frame may come at any level
    pub open_levels: bool,
    /// a chat link (this station's host sent CHAT ON / LISTEN CQ)
    pub chat: bool,
    /// the family the last good frame asked this station's answers in
    pub asked: u8,
    /// a level to move the caller toward after each good full frame instead of the rate
    /// decision (a speed test's steering; None: the rate decision); set by `set_steer`
    pub steer: Option<i32>,
    /// the rate decision as it was when the steering began
    steer_base: Option<RatePolicy>,
}

impl ListenerSM {
    pub fn new(mycall: &str) -> ListenerSM {
        ListenerSM {
            mycall: mycall.to_string(),
            bw: 2300,
            top: 16,
            bottom: 1,
            state: ListenerState::Listen,
            level: None,
            caller: None,
            registered: false,
            compression: Compression::Off,
            last_answer: None,
            last_ok: false,
            repeating: false,
            stream: Vec::new(),
            delivered: 0,
            last_start: 0,
            text_blocks: Vec::new(),
            files_done: 0,
            events: Vec::new(),
            log: Vec::new(),
            last_step: None,
            candidates: vec![4],
            req_level: 4,
            pairs: 0,
            run: 0,
            run_level: None,
            caller_climb: 0,
            recovery: false,
            last_payload: None,
            dup_tail: Vec::new(),
            held: None,
            held_need: 0,
            pair_first: None,
            pair_answers: true,
            undo: None,
            toggle: Poll::A,
            peer_expect: None,
            rate: None,
            open_levels: false,
            chat: false,
            asked: 2,
            steer: None,
            steer_base: None,
        }
    }

    pub fn state(&self) -> ListenerState {
        self.state
    }

    /// The level the next frame should come at: [`ListenerSM::level`], else the handshake level.
    pub fn expected_level(&self) -> i32 {
        self.level.unwrap_or(rules::HANDSHAKE_LEVEL)
    }

    /// The speed test's steering for the frames to come (None: the rate decision). The rate
    /// decision's margin is kept as it was when the steering began and is taken back when it
    /// ends: the failures of the levels the steering tried do not hold the link down after it.
    pub fn set_steer(&mut self, t: Option<i32>) {
        match (self.steer, t) {
            (None, Some(_)) => self.steer_base = Some(self.rate_mut().clone()),
            (Some(_), None) => {
                if let Some(b) = self.steer_base.take() {
                    self.rate_mut().restore_margin(&b);
                }
            }
            _ => {}
        }
        self.steer = t;
    }

    /// Change the link state: the toggle goes to 12 and a pending pair first is dropped on
    /// every change.
    pub fn set_state(&mut self, s: ListenerState) {
        if s != self.state {
            self.toggle = Poll::A;
            self.pair_first = None;
        }
        self.state = s;
    }

    /// The other station's turn begins (after this station's): both toggles start at 12.
    pub fn receive_start(&mut self) {
        self.toggle = Poll::A;
        self.pair_first = None;
    }

    fn all_levels(&self) -> Vec<i32> {
        (self.bottom..=self.top).collect()
    }

    // --- control bursts --------------------------------------------------------------------

    pub fn heard_control(&mut self, name: Option<Name>) -> Option<Name> {
        use ListenerState::*;
        self.undo = None;
        let st = self.state;
        let mut ans: Option<Name> = None;
        let last_is_listener = self.last_answer.and_then(|a| a.sender()) == Some(Sender::Listener);
        match name {
            Some(Name::Request) => {
                if matches!(st, Listen | Pending | Linking) {
                    let l = self.req_level;
                    if self.chat {
                        // a chat listener answers the first request with the short response
                        self.set_state(Linking);
                        ans = Some(link::response_name(self.bw, l, false));
                    } else {
                        // below L4 the short form even to the prefixed request
                        self.set_state(Pending);
                        ans = Some(link::response_name(self.bw, l, l == 4));
                    }
                    self.level = Some(l);
                    self.candidates = vec![l];
                    self.events.push(LinkEvent::Pending);
                }
            }
            Some(n) if n == Name::caller(0, code::REQUEST) => {
                if matches!(st, Listen | Pending | Linking) {
                    let l = self.req_level;
                    self.set_state(Linking);
                    ans = Some(link::response_name(self.bw, l, false));
                    self.level = Some(l);
                    self.candidates = vec![l];
                    self.events.push(LinkEvent::Pending);
                }
            }
            Some(n) if matches!(st, SetupAnnounce | SetupConfirm | SetupClaim) && is_poll(&n) && last_is_listener && !self.chat => {
                // this station's handshake / setup ack was lost: the same answer again in family 0
                ans = Some(self.last_answer.unwrap().with_family(0));
            }
            Some(n)
                if matches!(st, Linking | Pending)
                    && is_poll(&n)
                    && matches!(self.last_answer, Some(a) if a == Name::listener(1, code::REPEAT) || a == Name::listener(0, code::REPEAT)) =>
            {
                ans = Some(Name::listener(0, code::REPEAT));
            }
            None => {}
            Some(n) if self.chat && st == SetupAnnounce && (is_setup_announce(&n) || is_setup_confirm(&n)) => {}
            Some(n) if st == SetupAnnounce && is_setup_announce(&n) => {
                self.set_state(SetupConfirm);
                ans = Some(ack_name(code::CLAIM));
                self.peer_expect = Some(setup_level(&n));
            }
            Some(n) if matches!(st, SetupAnnounce | SetupConfirm) && is_setup_confirm(&n) => {
                self.set_state(SetupClaim);
                ans = Some(ack_name(code::ACK));
                self.peer_expect = Some(setup_level(&n));
            }
            Some(n) if matches!(st, SetupConfirm | SetupClaim) && is_setup_claim(&n) => {
                self.set_state(Data);
                ans = Some(ack_name(code::GO_AHEAD));
                self.level = Some(rules::HANDSHAKE_LEVEL);
                self.candidates = vec![rules::HANDSHAKE_LEVEL];
            }
            Some(n) if self.chat && matches!(st, SetupAnnounce | Data) && is_idle_quiet(&n) => {
                self.set_state(Data);
            }
            Some(n) if self.chat && matches!(st, SetupAnnounce | Data) && is_idle_resume(&n) => {
                self.set_state(Data);
                ans = Some(ack_name(code::GO_AHEAD));
                self.candidates = if self.open_levels || st == SetupAnnounce { self.all_levels() } else { vec![self.expected_level()] };
            }
            Some(n) if (st == SetupConfirm && is_setup_announce(&n)) || (st == SetupClaim && is_setup_confirm(&n)) => {
                ans = self.last_answer; // the caller repeats: it missed the answer
            }
            Some(n) if st == Data && is_poll(&n) => {
                let pm = n.msg().unwrap();
                // a repeat or a resync goes in f1 to the first poll, f0 to the second
                let fam = if pm == code::POLL_B { 0 } else { 1 };
                let new_exchange = Poll::from_msg(pm) != Some(self.toggle);
                self.recovery = true;
                match self.last_answer {
                    Some(last) if new_exchange && last == ack_name(code::REPEAT) => {
                        // the repeat request was lost: asked again
                        ans = Some(Name::listener(fam, code::REPEAT));
                    }
                    Some(mut a) if new_exchange => {
                        // the frame arrived; its answer was lost: the same answer again, in f0
                        if !self.chat && a.sender() == Some(Sender::Listener) {
                            let m = a.msg().unwrap_or(0);
                            if !code::KEEP_FAMILY_ON_POLL.contains(&m) {
                                a = a.with_family(0);
                            }
                        }
                        ans = Some(a);
                    }
                    _ => {
                        // the poll equals this station's toggle: no frame came since its last
                        // answer heard
                        ans = Some(Name::listener(fam, code::RESYNC));
                        self.toggle = self.toggle.other();
                        self.repeating = true;
                        self.first_again();
                        let lo = (self.expected_level() - 2).min(rules::POLL_DROP_CAP).max(self.bottom);
                        self.candidates = ((lo - 2).max(self.bottom)..=self.expected_level()).collect();
                        self.level = Some(lo);
                    }
                }
            }
            Some(n) if st == Data && is_idle_done(&n) => {
                ans = Some(ack_name(code::ACK));
            }
            Some(n) if st == Data && is_idle_quiet(&n) => {}
            Some(n) if st == Data && is_idle_resume(&n) => {
                ans = Some(ack_name(code::GO_AHEAD));
                self.candidates = if self.open_levels { self.all_levels() } else { vec![self.expected_level()] };
            }
            Some(n) if is_disconnect(&n) && matches!(st, Data | SetupAnnounce | SetupConfirm | SetupClaim) => {
                self.set_state(Done);
                self.events.push(LinkEvent::Disconnected { cw_id: n.msg() == Some(code::DISCONNECT_CWID) });
            }
            _ => {}
        }
        let text = format!(
            "control {} {} -> {}",
            st.as_str(),
            name.map(|n| n.to_string()).unwrap_or("None".into()),
            ans.map(|n| n.to_string()).unwrap_or("None".into())
        );
        self.note(Heard::Control, ans, text);
        if ans.is_some() {
            self.last_answer = ans;
        }
        ans
    }

    /// A setup burst of the caller's (`is_setup_announce` / `is_setup_confirm`) answered by the first-turn hold
    /// rule instead of the setup's order: `hold` m49 (the setup goes on: the caller sends its
    /// setup burst again), else m50 (the setup's last word is the caller's). The burst's level
    /// is this station's first frame's.
    pub fn setup_answer(&mut self, name: Name, hold: bool) -> Name {
        let st = self.state;
        self.undo = None;
        self.peer_expect = Some(setup_level(&name));
        let ans = if hold {
            self.set_state(ListenerState::SetupConfirm);
            ack_name(code::CLAIM)
        } else {
            self.set_state(ListenerState::SetupClaim);
            ack_name(code::ACK)
        };
        self.note(Heard::Control, Some(ans), format!("control {} {} -> {}", st.as_str(), name, ans));
        self.last_answer = Some(ans);
        ans
    }

    // --- frames ----------------------------------------------------------------------------

    /// A burst the receiver offered as a frame (`frame`, CRC good or not), or None (nothing
    /// decoded).
    pub fn heard_frame(&mut self, frame: Option<&RxFrame>, snr: Option<f64>) -> Option<Name> {
        use ListenerState::*;
        self.undo = None;
        let frame = frame.filter(|f| !not_taken(self.bw).contains(&f.level));
        let st = self.state;
        let ok = frame.map(|f| f.crc_ok).unwrap_or(false);
        let mut ans: Option<Name> = None;
        let header = ok && is_header(frame.unwrap());
        if matches!(st, Linking | Pending) || (st == SetupAnnounce && header) {
            let fr = frame;
            if header {
                let fr = fr.unwrap();
                let first = st != SetupAnnounce;
                self.take_header(fr);
                self.set_state(SetupAnnounce);
                ans = Some(ack_name(if self.chat { code::ACK } else { code::CLAIM }));
                if !self.chat {
                    if let Some(s) = snr {
                        // the ack's family follows the handshake's S/N reading
                        let g = (0..3u8).filter(|&k| s > FAMILY_THRESHOLDS[k as usize]).max().unwrap_or(0);
                        if g < 2 {
                            ans = Some(Name::listener(g, code::CLAIM));
                        }
                    }
                }
                if first {
                    if let Some(s) = snr {
                        self.events.push(LinkEvent::Sn(s));
                    }
                    self.events.push(LinkEvent::Connected { caller: self.caller.clone(), registered: self.registered });
                }
            } else if let Some(f) = fr.filter(|f| !ok && st != SetupAnnounce && f.level == self.expected_level()) {
                // a handshake heard but not decoded: asked again, one level down
                ans = Some(Name::listener(1, code::REPEAT));
                let lo = rules::one_down(f.level, rules::poll_skip_levels(self.bw));
                self.level = Some(lo);
                self.candidates = vec![lo, f.level];
            }
        } else if st == Data && frame.is_none() {
            // nothing decodable: say nothing, the caller polls
            self.last_ok = false;
            self.last_answer = None;
        } else if st == Data && !ok && self.pair_first.is_some() && self.pair_answers {
            // a pair: its first taken, its second failed -> m11
            let f = frame.unwrap();
            let text = format!("frame {} L{} failed (pair second) -> m11", st.as_str(), f.level);
            let l = if f.level != 0 { f.level } else { self.expected_level() };
            let a = self.part(code::PAIR_FIRST_ONLY, l);
            self.note(Heard::Frame, Some(a), text);
            return Some(a);
        } else if st == Data && ok && self.pair_mode() && !frame.unwrap().partial && self.pair_first.is_none() && self.pair_answers {
            // pair mode: a frame heard alone is a pair's first, taken without an answer
            let f = frame.unwrap();
            self.take(f);
            self.count(f.level);
            self.pair_first = Some(f.payload.clone());
            self.note(Heard::PairFirst, None, format!("first {} L{}", st.as_str(), f.level));
            return None;
        } else if st == Data {
            let f = frame.unwrap();
            if !ok {
                ans = Some(ack_name(code::REPEAT));
                self.repeating = true;
                self.first_again();
                self.run = 0;
                self.caller_climb = 0;
                let lv = if f.level != 0 { self.rate_mut().failed(f.level) } else { self.expected_level() - 1 };
                self.level = Some(lv.max(self.bottom));
                self.last_ok = false;
                self.candidates = (self.bottom..=self.top.min(self.expected_level() + 1)).collect();
                if self.open_levels {
                    self.candidates = self.all_levels();
                }
            } else {
                ans = Some(self.data(f, snr));
                self.pair_first = None;
            }
        }
        let text = format!(
            "frame {} {} -> {}",
            st.as_str(),
            frame.map(|f| format!("L{} ok={}", f.level, f.crc_ok)).unwrap_or("None".into()),
            ans.map(|n| n.to_string()).unwrap_or("None".into())
        );
        self.note(Heard::Frame, ans, text);
        if ans.is_some() {
            self.last_answer = ans;
            if st == Data {
                self.toggle = self.toggle.other();
            }
        }
        ans
    }

    /// One step of the log: its text, and what was heard and answered.
    fn note(&mut self, heard: Heard, answer: Option<Name>, text: String) {
        self.log.push(text);
        self.last_step = Some(Step { heard, answer });
    }

    /// The last step of the log.
    pub fn last_step(&self) -> Option<Step> {
        self.last_step
    }

    /// The answer of the last step when it was a single frame's (a decoded, failed or missing
    /// frame; `None` when the last step was not a frame's or the frame went unanswered).
    pub fn last_frame_answer(&self) -> Option<Name> {
        match self.last_step {
            Some(Step { heard: Heard::Frame, answer }) => answer,
            _ => None,
        }
    }

    fn rate_mut(&mut self) -> &mut RatePolicy {
        if self.rate.is_none() {
            self.rate = Some(RatePolicy::new(self.bw, self.registered));
        }
        self.rate.as_mut().unwrap()
    }

    fn take_header(&mut self, frame: &RxFrame) {
        let (call, reg, comp) = frames::parse_header(&frame.payload);
        self.caller = Some(call);
        self.registered = reg;
        self.compression = comp;
        if let Some(e) = frame.extra_level() {
            // the handshake's expectation byte: the level the caller listens for this station's at
            self.peer_expect = Some(e);
        }
    }

    /// The caller now sends two frames per transmission (its count and this station's agree).
    pub fn pair_mode(&self) -> bool {
        self.run >= PAIR_RUN
    }

    fn count(&mut self, level: i32) {
        self.run = if Some(level) == self.run_level { self.run + 1 } else { 1 };
        self.run_level = Some(level);
    }

    /// Two frames in one transmission (the caller in pair mode). The first is taken without
    /// an answer and the second decided as any frame; the first lost and the second come:
    /// m10, down one level, the count restarted.
    pub fn heard_pair(&mut self, first: Option<&RxFrame>, second: Option<&RxFrame>, snr: Option<f64>, failed: bool) -> Option<Name> {
        self.undo = None;
        let ok1 = first.map(|f| f.crc_ok).unwrap_or(false);
        let ok2 = second.map(|f| f.crc_ok).unwrap_or(false);
        if self.state != ListenerState::Data {
            return self.heard_frame(if ok2 || !ok1 { second } else { first }, snr);
        }
        if ok1 {
            let f1 = first.unwrap();
            self.take(f1);
            self.count(f1.level);
            self.pair_first = Some(f1.payload.clone());
            if second.is_none() && failed {
                // its energy came, nothing decoded: the second failed (m11)
                let text = format!("pair {} L{} second failed -> m11", self.state.as_str(), f1.level);
                let a = self.part(code::PAIR_FIRST_ONLY, f1.level);
                self.note(Heard::Pair, Some(a), text);
                return Some(a);
            }
            if second.is_none() {
                return None;
            }
            return self.heard_frame(second, snr);
        }
        if !ok2 {
            return self.heard_frame(if second.is_some() { second } else { first }, snr);
        }
        // the first lost, the second good: its data waits for the first's
        let s2 = second.unwrap();
        if !s2.partial && self.held.is_none() && self.compression != Compression::Text {
            self.held = Some(s2.payload.clone());
            self.held_need = s2.payload.len();
        }
        let l = s2.level;
        self.level = Some(rules::one_down(l, rules::poll_skip_levels(self.bw)).max(self.bottom));
        self.candidates = ((self.expected_level() - 1).max(self.bottom)..=self.expected_level()).collect();
        self.repeating = true;
        self.recovery = true;
        self.last_ok = false;
        self.run = 1;
        self.run_level = Some(l);
        self.asked = asked_family(s2);
        let ans = ack_in(code::PAIR_SECOND_ONLY, self.asked);
        self.note(Heard::Pair, Some(ans), format!("pair {} L{} first lost -> m10", self.state.as_str(), l));
        self.last_answer = Some(ans);
        self.toggle = self.toggle.other();
        Some(ans)
    }

    /// m11: a pair's first taken (delivered), its second failed; down one level.
    fn part(&mut self, msg: u8, l: i32) -> Name {
        self.level = Some(rules::one_down(l, rules::poll_skip_levels(self.bw)).max(self.bottom));

        self.candidates = ((self.expected_level() - 1).max(self.bottom)..=self.expected_level()).collect();
        self.repeating = true;
        self.last_ok = false;
        self.run = 1;
        self.run_level = Some(l);
        self.caller_climb = 0;
        self.pair_first = None;
        let ans = ack_in(msg, self.asked);
        self.last_answer = Some(ans);
        self.toggle = self.toggle.other();
        ans
    }

    /// The pair was answered as not taken (m2 / m19): its first frame's bytes are due again.
    fn first_again(&mut self) {
        if let Some(p) = self.pair_first.take() {
            let mut v = p;
            v.extend_from_slice(&self.dup_tail);
            self.dup_tail = v;
        }
    }

    /// The caller's transmission went on through this station's last answer: it never heard it. The
    /// answer is taken back (toggle, level, count) and the frame held as a pair's first. True
    /// if an answer was taken back.
    pub fn answer_unheard(&mut self) -> bool {
        let u = self.undo.take();
        let Some(u) = u else { return false };
        if self.state != ListenerState::Data {
            return false;
        }
        self.toggle = u.toggle;
        self.level = u.level;
        self.candidates = u.candidates;
        self.run = u.run;
        self.run_level = u.run_level;
        self.caller_climb = u.caller_climb;
        self.last_answer = u.last_answer;
        self.pair_first = u.pair_first;
        let text = format!("unheard {}", self.state.as_str());
        self.note(Heard::Unheard, None, text);
        true
    }

    /// A good frame's payload into the stream (resends and their remainders recognised).
    fn take(&mut self, frame: &RxFrame) {
        let payload = &frame.payload;
        self.asked = asked_family(frame);
        let resend = self.recovery
            && match &self.last_payload {
                Some(lp) => {
                    let m = payload.len().min(lp.len());
                    !payload.is_empty() && payload.len() >= 8 && payload[..m] == lp[..m]
                }
                None => false,
            };
        self.repeating = false;
        self.last_ok = true;
        self.recovery = false;
        self.open_levels = false;
        if resend {
            // the same stream position again: only what goes past the last frame is new
            let lp = self.last_payload.take().unwrap();
            let fresh = if payload.len() > lp.len() { payload[lp.len()..].to_vec() } else { Vec::new() };
            self.dup_tail = if lp.len() > payload.len() { lp[payload.len()..].to_vec() } else { Vec::new() };
            self.last_payload = Some(payload.clone());
            self.append(frame, fresh);
        } else if !self.dup_tail.is_empty() && {
            let m = self.dup_tail.len().min(payload.len());
            payload[..m] == self.dup_tail[..m]
        } {
            let n = self.dup_tail.len().min(payload.len());
            let fresh = payload[n..].to_vec();
            self.dup_tail = self.dup_tail[n..].to_vec();
            self.last_start = self.stream.len();
            self.last_payload = Some(payload.clone());
            self.append(frame, fresh);
        } else {
            self.dup_tail.clear();
            self.last_start = self.stream.len();
            self.last_payload = Some(payload.clone());
            self.append(frame, payload.clone());
        }
    }

    /// New stream bytes; a held pair second (m10) goes in once the first one's are in.
    fn append(&mut self, frame: &RxFrame, fresh: Vec<u8>) {
        let mut fresh = fresh;
        if self.held.is_some() && fresh.len() >= self.held_need {
            let k = self.held_need;
            let held = self.held.take().unwrap();
            let mut v = fresh[..k].to_vec();
            v.extend_from_slice(&held);
            v.extend_from_slice(&fresh[k..]);
            fresh = v;
        } else if self.held.is_some() {
            self.held_need -= fresh.len();
        }
        self.stream.extend_from_slice(&fresh);
        self.expand(frame, &fresh);
    }

    fn data(&mut self, frame: &RxFrame, snr: Option<f64>) -> Name {
        let mut undo = if !frame.partial && self.pair_first.is_none() {
            Some(Undo {
                toggle: self.toggle,
                level: self.level,
                candidates: self.candidates.clone(),
                run: self.run,
                run_level: self.run_level,
                caller_climb: self.caller_climb,
                last_answer: self.last_answer,
                pair_first: Some(frame.payload.clone()),
            })
        } else {
            None
        };
        self.take(frame);
        let l = frame.level;
        self.count(l);
        if let Some(u) = undo.as_mut() {
            u.run = self.run; // (the frame counts)
            u.run_level = self.run_level;
        }
        self.undo = undo;
        if let Some(s) = snr {
            self.events.push(LinkEvent::Sn(s));
        }
        self.events.push(LinkEvent::Bitrate(l));
        let ans;
        let step;
        if frame.partial {
            // the caller's last frame of its turn: m49 (m50 on a chat link), no rate command
            if let Some(e) = frame.extra_level() {
                self.peer_expect = Some(e);
            }
            self.rate_mut().good(l);
            if self.steer.is_some() {
                // no rate step: the sender's climb restarts at this level
                let r = self.rate_mut();
                r.rise = 0;
                r.prev = Some(l);
            }
            ans = ack_in(if self.chat { code::ACK } else { code::CLAIM }, self.asked);
            step = 0;
        } else {
            let f = turn_field(frame);
            let before = self.rate.as_ref().map_or((None, 0, 0), |r| (r.prev, r.rise, r.holds));
            let mut s = self.rate_mut().decide(l, snr.unwrap_or(SNR_UNREAD), f);
            if let Some(t) = self.steer {
                s = steer_step(l, t).min(self.top - l).max(self.bottom - l);
                // the climb the failed-frame rule counts is the sender's: the steps commanded
                // from the level its frames come at (a command it did not follow restarts it)
                let r = self.rate_mut();
                (r.prev, r.rise, r.holds) = before;
                if r.prev != Some(l) {
                    r.rise = 0;
                }
                r.prev = Some(l);
                if s != 0 {
                    r.set(l + s);
                    r.holds = 0;
                } else {
                    r.rise = 0;
                    r.holds += 1;
                }
            }
            step = s.min(self.top - l).max(self.bottom - l);
            ans = ack_in(code::rate_command(step).unwrap_or(code::RATE_HOLD), self.asked);
            if step != 0 || f == FIELD_ONE_LEFT {
                self.run = 0;
            }
            self.caller_climb = if step > 0 { self.caller_climb + step } else { 0 };
        }
        self.level = Some(l + step);
        self.candidates = vec![self.expected_level()];
        ans
    }

    /// Pass the frame's plaintext to the host: FILES units as each completes, a TEXT coded
    /// block expanded on arrival, anything else as it came.
    fn expand(&mut self, frame: &RxFrame, payload: &[u8]) {
        use vara_dsp::compress;
        if self.compression == Compression::Files {
            let ex = compress::decompress_files(&self.stream[self.files_done..]);
            if let Some(&end) = ex.unit_ends.last() {
                self.files_done += end;
                let text: Vec<u8> = ex.per_unit.iter().flat_map(|(_, t)| t.iter().copied()).collect();
                self.deliver(text);
            }
            return;
        }
        if self.compression == Compression::Text && frame.compressed && !payload.is_empty() {
            let chunk = if payload[payload.len() - 1] == compress::MARKER { &payload[..payload.len() - 1] } else { payload };
            self.text_blocks.push(chunk.to_vec());
            let ex = compress::decompress_text(&self.text_blocks, None);
            // each block names its own starting table, so the last block's text is its own
            if let Some(t) = ex.per_block.last() {
                let t = t.clone();
                self.deliver(t);
            }
            return;
        }
        self.deliver(payload.to_vec());
    }

    fn deliver(&mut self, data: Vec<u8>) {
        if !data.is_empty() {
            self.delivered += data.len();
            self.events.push(LinkEvent::Data(data));
        }
    }

    pub fn take_events(&mut self) -> Vec<LinkEvent> {
        std::mem::take(&mut self.events)
    }
}

fn is_header(frame: &RxFrame) -> bool {
    frame.partial && frame.payload.len() == 8 && frame.payload[6] == 0 && frame.payload[7] & 0x80 != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steer_steps() {
        assert_eq!(steer_step(1, 12), 4);
        assert_eq!(steer_step(12, 16), 4);
        assert_eq!(steer_step(14, 16), 2);
        assert_eq!(steer_step(9, 9), 0);
        assert_eq!(steer_step(12, 8), -1);
    }

    /// A full data frame at `level` (the sender's field 6, answers asked in family 2).
    fn frame(level: i32, ok: bool, n: u8) -> RxFrame {
        let payload = vec![n; 40];
        let mut data = payload.clone();
        data.extend([(2 << 6) | (6 << 2) | 1, 0, 0]);
        RxFrame { level, crc_ok: ok, payload, data, ..Default::default() }
    }

    fn data_sm() -> ListenerSM {
        let mut sm = ListenerSM::new("N1CALL");
        sm.bw = 2300;
        sm.top = 16;
        sm.registered = true;
        sm.set_state(ListenerState::Data);
        sm.level = Some(10);
        sm
    }

    /// The answer's level step (None: not a rate answer).
    fn step(a: Option<Name>) -> Option<i32> {
        a.and_then(|n| n.msg()).and_then(commanded_step)
    }

    /// Frames failed at the levels the steering tried: each answered with a repeat request, a
    /// good frame steered on; once the steering ends the rate decision holds a level its S/N
    /// carries (the steering's failures do not hold it down).
    #[test]
    fn steering_failures_answered_and_left_behind() {
        let mut sm = data_sm();
        let mut n = 0u8;
        let mut good = |sm: &mut ListenerSM, l: i32| {
            n += 1;
            step(sm.heard_frame(Some(&frame(l, true, n)), Some(20.0)))
        };
        sm.set_steer(Some(16));
        assert_eq!(good(&mut sm, 10), Some(4));
        for l in [14, 16, 15, 14] {
            let a = sm.heard_frame(Some(&frame(l, false, 0)), None);
            assert_eq!(a.and_then(|n| n.msg()), Some(2), "L{l} failed: a repeat request");
            assert!(sm.expected_level() < l && sm.candidates.contains(&sm.expected_level()) && sm.candidates.contains(&1));
            assert_eq!(good(&mut sm, 12), Some(4.min(16 - 12)), "steered up again from L12");
        }
        // steered down: one level at a time
        sm.set_steer(Some(13));
        assert_eq!(good(&mut sm, 14), Some(-1));
        sm.set_steer(None);
        // 20 dB at L13 (threshold 11.2) holds L13 or climbs; the margin the failures raised
        // would have dropped it
        for _ in 0..4 {
            assert!(good(&mut sm, 13).is_some_and(|s| s >= 0), "{:?}", sm.rate);
        }
        // the same without the steering's margin taken back: the rate decision drops
        let mut sm = data_sm();
        sm.steer = Some(16);
        for l in [14, 16, 15, 14] {
            sm.heard_frame(Some(&frame(l, false, 0)), None);
            sm.heard_frame(Some(&frame(12, true, l as u8)), Some(20.0));
        }
        sm.steer = None;
        assert_eq!(step(sm.heard_frame(Some(&frame(13, true, 99)), Some(20.0))), Some(-1));
    }

    /// After steered climbs the expected resend level is the sender's repeat rule's (down 2
    /// after a climb of 4, onto a flagged level one more).
    #[test]
    fn steered_failure_expects_the_senders_repeat_level() {
        let mut sm = data_sm();
        sm.set_steer(Some(12));
        assert_eq!(step(sm.heard_frame(Some(&frame(8, true, 1)), Some(30.0))), Some(4));
        assert_eq!(step(sm.heard_frame(Some(&frame(12, true, 2)), Some(30.0))), Some(0));
        sm.set_steer(Some(16));
        assert_eq!(step(sm.heard_frame(Some(&frame(12, true, 3)), Some(30.0))), Some(4));
        sm.heard_frame(Some(&frame(16, false, 0)), None);
        assert_eq!(sm.expected_level(), rules::repeat_level(16, 4, rules::poll_skip_levels(2300)));
        // the sender stayed at L12 after a +4: the climb counts from L12
        let mut sm = data_sm();
        sm.set_steer(Some(16));
        assert_eq!(step(sm.heard_frame(Some(&frame(8, true, 1)), Some(30.0))), Some(4));
        assert_eq!(step(sm.heard_frame(Some(&frame(12, true, 2)), Some(30.0))), Some(4));
        assert_eq!(step(sm.heard_frame(Some(&frame(12, true, 3)), Some(30.0))), Some(4));
        sm.heard_frame(Some(&frame(16, false, 0)), None);
        assert!(sm.expected_level() <= 14, "L{}", sm.expected_level());
        // a partial frame (the sender's turn ends: m49, no step) restarts the climb
        let mut sm = data_sm();
        sm.set_steer(Some(16));
        assert_eq!(step(sm.heard_frame(Some(&frame(6, true, 1)), Some(30.0))), Some(4));
        let mut part = frame(10, true, 2);
        part.partial = true;
        assert_eq!(sm.heard_frame(Some(&part), Some(30.0)).and_then(|n| n.msg()), Some(49));
        assert_eq!(step(sm.heard_frame(Some(&frame(10, true, 3)), Some(30.0))), Some(4));
        let mut part = frame(14, true, 4);
        part.partial = true;
        sm.heard_frame(Some(&part), Some(30.0));
        assert_eq!(step(sm.heard_frame(Some(&frame(14, true, 5)), Some(30.0))), Some(2));
        sm.heard_frame(Some(&frame(16, false, 0)), None);
        assert_eq!(sm.expected_level(), rules::repeat_level(16, 2, rules::poll_skip_levels(2300)));
    }

    /// A poll after a failed or unheard frame is answered while steering.
    #[test]
    fn polls_answered_while_steering() {
        let mut sm = data_sm();
        sm.set_steer(Some(16));
        assert_eq!(step(sm.heard_frame(Some(&frame(12, true, 1)), Some(25.0))), Some(4));
        // nothing decoded: silent, the caller polls
        assert_eq!(sm.heard_frame(None, None), None);
        let poll = Name::poll(name::TWO_TONE, sm.toggle);
        assert!(sm.heard_control(Some(poll)).is_some());
        // a failed frame: m2; its poll: m2 again
        let mut sm = data_sm();
        sm.set_steer(Some(16));
        sm.heard_frame(Some(&frame(12, true, 1)), Some(25.0));
        assert_eq!(sm.heard_frame(Some(&frame(16, false, 0)), None).and_then(|n| n.msg()), Some(2));
        let poll = Name::poll(name::TWO_TONE, sm.toggle.other());
        assert_eq!(sm.heard_control(Some(poll)).and_then(|n| n.msg()), Some(2));
    }
}
