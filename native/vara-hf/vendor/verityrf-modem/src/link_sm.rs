//! The caller's link state machine: what to send next, decided by the listener's last reply.
//!
//! Pure logic, no audio or timing: [`CallerSM::next`] says what to transmit (a control burst
//! by link-codebook name, or a frame: kind, level, body), and [`CallerSM::reply`] takes the
//! listener's answer as the matcher named it (`None`: no reply in time, or nothing
//! recognised). The live driver does the I/O and the timing.
//!
//! The caller's sequence:
//!
//! ```text
//! request (prefix + f0 m26)       -> response (prefix + f1 m18)
//! (no response in time: the bare request f0 m26 -> the short response f1 m18)
//! handshake frame (L4, header)    -> frame ack (f2 m49/m50)
//! f1 m56, f0 m56|m54, f0 m49      -> each answered (m49/m50 acks, m14 rate hold)
//! data frames                     -> rate command or repeat request after each
//! end-of-data (partial, empty)    -> only if the data ended on a full frame
//! disconnect (f0 m46)             -> no reply
//! ```
//!
//! Rate commands: m7 +1, m5 +2, m8 +3, m9 +4, m6 -1, m1 and m14 hold; m49/m50 acknowledge;
//! m2 is the repeat request. Chunking: a full frame carries size - 1 payload bytes, a partial
//! one up to size - 4; the data ends with a partial frame, or an empty end-of-data frame when
//! it ends on a full one. A full frame's control byte is 0x81 | f << 2, f where the bytes after
//! the frame fit (`rest_field`); bits 6-7 of every frame's control byte carry the family the
//! listener is asked to answer in (`reply_family`).

use std::collections::BTreeMap;

use crate::code::{self, Poll};
use crate::frames;
use crate::link;
use crate::name::{self, Name, Sender, Who};
use crate::rules::{self, Compression, PAIR_RUN, REPEAT};

/// A TEXT coder's position: (the table the next block starts in, no block sent yet).
pub type TextState = (i32, bool);

/// The sender's TEXT coder over a session (the COMPRESSION TEXT encoder); a TEXT link
/// without one set gets [`CoderText`] at its first frame.
pub trait TextStream: std::marker::Send {
    fn state(&self) -> TextState;
    fn set_state(&mut self, s: TextState);
    /// The table a session (and every turn) starts in.
    fn start(&self) -> i32;
    /// The frame payload for data[pos..] in `room` bytes from the current state, coded when
    /// that carries more plaintext than storing would: (bytes, plaintext consumed, coded,
    /// table state after). Does not commit.
    fn chunk(&self, data: &[u8], pos: usize, room: usize) -> (Vec<u8>, usize, bool, i32);
    /// A coded block filled out to `room` bytes with its own pad.
    fn fill(&self, blk: &[u8], room: usize) -> Vec<u8>;
}

/// The COMPRESSION TEXT encoder of `vara-dsp` (its built-in table).
pub struct CoderText {
    inner: vara_dsp::compress::TextStream<'static>,
}

impl Default for CoderText {
    fn default() -> Self {
        CoderText { inner: vara_dsp::compress::TextStream::new(vara_dsp::compress::TextCoder::builtin()) }
    }
}

impl TextStream for CoderText {
    fn state(&self) -> TextState {
        (self.inner.state as i32, self.inner.first)
    }
    fn set_state(&mut self, s: TextState) {
        self.inner.state = s.0 as u8;
        self.inner.first = s.1;
    }
    fn start(&self) -> i32 {
        self.inner.coder.start as i32
    }
    fn chunk(&self, data: &[u8], pos: usize, room: usize) -> (Vec<u8>, usize, bool, i32) {
        let (b, n, coded, st) = self.inner.chunk(data, pos, room);
        (b, n, coded, st as i32)
    }
    fn fill(&self, blk: &[u8], room: usize) -> Vec<u8> {
        self.inner.coder.fill(blk, room)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    Handshake,
    Full,
    Partial,
    Eod,
}

impl FrameKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FrameKind::Handshake => "handshake",
            FrameKind::Full => "full",
            FrameKind::Partial => "partial",
            FrameKind::Eod => "eod",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendKind {
    Control(Name),
    Frame(FrameKind),
}

/// One transmission: a control burst, or a frame (with a second frame for a pair).
#[derive(Clone, Debug)]
pub struct Send {
    pub what: SendKind,
    pub level: i32,
    pub payload: Vec<u8>,
    /// full frames' control byte
    pub control: u8,
    /// stream offset of the payload
    pub pos: usize,
    pub attempt: u32,
    /// a second frame in the same transmission (pairs)
    pub second: Option<Box<Send>>,
    /// TEXT: plaintext bytes this frame carries (else the payload's length)
    pub consumed: Option<usize>,
    /// TEXT: the payload is a coded block (control bit 5)
    pub coded: bool,
    /// TEXT: the coder's state after this frame's block
    pub text_state: Option<TextState>,
    /// identity of this transmission (a retry is the same one)
    pub id: u64,
    /// partial and end-of-data frames: the 3-bit field (control byte bits 2-4)
    pub field: u8,
}

impl Send {
    pub fn control(name: Name) -> Send {
        Send::new(SendKind::Control(name), 0)
    }
    pub fn frame(kind: FrameKind, level: i32) -> Send {
        Send::new(SendKind::Frame(kind), level)
    }
    fn new(what: SendKind, level: i32) -> Send {
        Send {
            what,
            level,
            payload: Vec::new(),
            control: 0x81,
            pos: 0,
            attempt: 0,
            second: None,
            consumed: None,
            coded: false,
            text_state: None,
            id: 0,
            field: 0,
        }
    }
    pub fn is_control(&self) -> bool {
        matches!(self.what, SendKind::Control(_))
    }
    pub fn is_frame(&self) -> bool {
        matches!(self.what, SendKind::Frame(_))
    }
    pub fn control_name(&self) -> Option<Name> {
        match self.what {
            SendKind::Control(n) => Some(n),
            _ => None,
        }
    }
    pub fn frame_kind(&self) -> Option<FrameKind> {
        match self.what {
            SendKind::Frame(k) => Some(k),
            _ => None,
        }
    }
    /// The name as the logs give it: the codebook name, or handshake/full/partial/eod.
    pub fn name(&self) -> String {
        match self.what {
            SendKind::Control(n) => n.to_string(),
            SendKind::Frame(k) => k.as_str().to_string(),
        }
    }
    pub fn used(&self) -> usize {
        self.consumed.unwrap_or(self.payload.len())
    }
}

/// The caller's states, each named after what it sends and waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallerState {
    /// The connect request (prefixed first, bare on a retry); waits for a response.
    Request,
    /// The bare request after a prefixed response; waits for the short response.
    Short,
    /// The handshake frame (or its poll); waits for the listener's ack.
    Handshake,
    /// The first setup burst (family 1 or 0, `SETUP_BASE + L`); waits for the listener's claim.
    SetupAnnounce,
    /// The second setup burst (family 0, `SETUP_BASE + L`); waits for the listener's ack.
    SetupConfirm,
    /// The setup claim (or "nothing queued"); waits for the listener's go-ahead.
    SetupClaim,
    /// Data frames (or the poll after an unanswered one); waits for each frame's answer.
    Data,
    /// The disconnect; no answer.
    Disconnect,
    /// The go-ahead to the listener's claim; waits for its turn to start.
    Grant,
    /// The go-ahead at the end of the caller's data on an open link; waits for the
    /// listener's ack or claim.
    HandOver,
    /// "Nothing queued"; waits for nothing, or the listener's claim.
    NothingQueued,
    /// The claim with data queued again; waits for the listener's go-ahead.
    Resume,
    /// The acknowledgement while idle; waits for nothing, or the listener's claim.
    IdleAck,
    /// Nothing to send: the link is open and quiet.
    Idle,
    /// A chat link's "nothing queued" at the end of the caller's turn.
    ChatNothingQueued,
    /// A chat link's go-ahead to the listener's claim.
    ChatGrant,
    /// A chat link's keep-alive.
    ChatPing,
    Done,
    Failed,
}

impl CallerState {
    pub const ALL: [CallerState; 19] = [
        CallerState::Request,
        CallerState::Short,
        CallerState::Handshake,
        CallerState::SetupAnnounce,
        CallerState::SetupConfirm,
        CallerState::SetupClaim,
        CallerState::Data,
        CallerState::Disconnect,
        CallerState::Grant,
        CallerState::HandOver,
        CallerState::NothingQueued,
        CallerState::Resume,
        CallerState::IdleAck,
        CallerState::Idle,
        CallerState::ChatNothingQueued,
        CallerState::ChatGrant,
        CallerState::ChatPing,
        CallerState::Done,
        CallerState::Failed,
    ];
    /// The state's name in the logs and transcripts.
    pub fn as_str(self) -> &'static str {
        use CallerState::*;
        match self {
            Request => "request",
            Short => "short",
            Handshake => "handshake",
            SetupAnnounce => "setup_announce",
            SetupConfirm => "setup_confirm",
            SetupClaim => "setup_claim",
            Data => "data",
            Disconnect => "disconnect",
            Grant => "grant",
            HandOver => "hand_over",
            NothingQueued => "nothing_queued",
            Resume => "resume",
            IdleAck => "idle_ack",
            Idle => "idle",
            ChatNothingQueued => "chat_nothing_queued",
            ChatGrant => "chat_grant",
            ChatPing => "chat_ping",
            Done => "done",
            Failed => "failed",
        }
    }
    pub fn parse(s: &str) -> Option<CallerState> {
        Self::ALL.iter().copied().find(|x| x.as_str() == s)
    }
}

/// What the caller did on a reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// On to the next state's burst.
    Next,
    /// The channel held once more for the host (the same claim again).
    Hold,
    /// The handshake was acknowledged.
    Connected,
    /// The go-ahead to the listener's claim.
    Grant,
    /// The link went idle (or on to resume or disconnect).
    Idle,
    /// Too many tries: the link failed.
    GiveUp,
    /// The same burst again.
    Retry,
    /// The frame again, lower, after a repeat request.
    Repeat,
    /// The frame again, lower, after the listener's resync.
    Resync,
    /// The frame (or pair) was taken.
    Ack,
    /// No answer to a frame: the caller polls.
    Poll,
    /// One frame of a pair was taken.
    Part,
}

impl Action {
    /// The action's name in the logs and transcripts.
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Next => "next",
            Action::Hold => "hold",
            Action::Connected => "connected",
            Action::Grant => "grant",
            Action::Idle => "idle",
            Action::GiveUp => "give up",
            Action::Retry => "retry",
            Action::Repeat => "repeat",
            Action::Resync => "resync",
            Action::Ack => "ack",
            Action::Poll => "poll",
            Action::Part => "part",
        }
    }
}

/// A reply as the caller reads it: who sent it, in which family, which message.
#[derive(Clone, Copy, Debug)]
struct Reply {
    who: Option<Who>,
    fam: Option<u8>,
    msg: Option<u8>,
}

impl Reply {
    fn of(name: Option<Name>) -> Reply {
        match name {
            Some(n) => {
                let (who, fam, msg) = n.parse();
                Reply { who: Some(who), fam, msg }
            }
            None => Reply { who: None, fam: None, msg: None },
        }
    }
    fn is_listener(&self) -> bool {
        self.who == Some(Who::Listener)
    }
    /// From the listener, or a connect response.
    fn heard(&self) -> bool {
        matches!(self.who, Some(Who::Listener) | Some(Who::Response))
    }
    /// A burst of either station (not a connect message).
    fn from_station(&self) -> bool {
        matches!(self.who, Some(Who::Listener) | Some(Who::Caller))
    }
}

/// A chat link at rest, between turns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChatRest {
    /// The other station's "nothing queued" was the last word: the keep-alive is the caller's.
    pub ping_owed: bool,
    /// A keep-alive answered at rest: the rest's control bursts go in family 0 until the next
    /// frame.
    pub family0: bool,
}

/// One step of the caller's log.
#[derive(Clone, Debug)]
pub struct CallerEvent {
    pub state: CallerState,
    pub sent: String,
    pub reply: Option<Name>,
    pub action: Action,
    pub level: i32,
    pub pos: usize,
}

pub struct CallerSM {
    pub payload: Vec<u8>,
    /// level -> frame size before the CRC (k/8 - 2)
    pub sizes: BTreeMap<i32, usize>,
    pub registered: bool,
    pub hs_level: i32,
    /// the handshake went unanswered: poll before resending it
    pub hs_poll: bool,
    /// the first setup burst's family (0 after an f0 handshake ack)
    pub announce_family: u8,
    /// the disconnect burst's family (the setup burst's, mid-setup)
    pub disc_family: u8,
    /// 46, or 3 when a CW ID follows the disconnect
    pub disc_msg: u8,
    pub min_level: i32,
    /// the highest level this transmitter can send
    pub max_level: i32,
    /// transmissions of one burst without an answer
    pub max_tries: u32,
    /// attempts on an unanswered call
    pub request_tries: u32,
    pub state: CallerState,
    pub level: i32,
    pub pos: usize,
    pub tries: u32,
    pub current: Option<Send>,
    pub log: Vec<CallerEvent>,
    pub eod_needed: bool,
    /// (commanded level, used level)
    pub rate_wanted: Vec<(i32, i32)>,
    /// the listener's climb as it counts it (sets its poll drop)
    pub peer_climb: i32,
    /// the listener's flagged levels
    pub skip_levels: Vec<i32>,
    /// the 2300 Hz cap on a poll's resend level
    pub resync_cap: Option<i32>,
    /// rate holds in a row (m1 / m14)
    pub holds: u32,
    /// two frames per transmission after this many holds
    pub pair_after: u32,
    /// the levels pairs are sent at
    pub pair_levels: Vec<i32>,
    /// the family (0-2) the caller's frames ask the listener to answer in (control byte bits 6-7)
    pub reply_family: u8,
    /// the reading of the listener's handshake ack (sets the setup bursts' level)
    pub setup_snr: Option<f64>,
    /// after an unanswered frame: poll before resending
    pub polling: bool,
    /// level change on a repeat request; None: `repeat_level`
    pub repeat_step: Option<i32>,
    pub compression: Compression,
    /// TEXT: the coder (committed on each ack)
    pub text: Option<Box<dyn TextStream>>,
    /// host mode: when the queue runs dry, go idle instead of disconnecting
    pub hold_open: bool,
    pub want_disconnect: bool,
    pub poll_count: u32,
    /// the poll the caller sends next (the exchange toggle)
    pub toggle: Poll,
    /// after a pair answered m10: (end of the first frame, end of the second)
    pub hole: Option<(usize, usize)>,
    /// the host's CWID ON (with `two_rounds`: the connect takes one round)
    pub cwid: bool,
    /// a prefixed response on an OFF link without CWID is answered with the bare request
    /// (`Short`, then the short response) before the handshake; off: the handshake follows
    /// any response
    pub two_rounds: bool,
    /// host mode: polls go on until the link timeout
    pub poll_until_timeout: bool,
    pub last_frame: Option<Send>,
    /// the highest FSK level (L3 at 500 Hz)
    pub fsk_top: i32,
    /// the level the caller expects the other's next frame at: the extra byte of its partial
    /// frames
    pub expect: Option<i32>,
    /// a chat link (the listener acked the handshake with m50)
    pub chat: bool,
    /// a chat link at rest: who owes the keep-alive, and the family of the rest's bursts
    pub rest: ChatRest,
    /// the link's mode; None: from fsk_top
    pub bw: Option<u32>,
    /// the family of the other station's last control burst
    pub heard_family: Option<u8>,
    /// the field rule for the next frame built (the first frame of a turn)
    pub hint: rules::TurnHint,
    /// the host's last B2F word was `FQ`: the other's m49/m50 to the frame that carried it,
    /// with nothing left to send, ends the link
    pub fq: bool,
    /// the queue length the last small-queue hold was for
    pub last_held: usize,
    /// the level the small-queue hold compares: the expectation byte of the last partial frame
    /// the caller sent, until the other's turn sets it (None: `level`)
    pub hold_level: Option<i32>,
    next_id: u64,
}

impl CallerSM {
    pub fn new(payload: Vec<u8>, sizes: BTreeMap<i32, usize>) -> CallerSM {
        CallerSM {
            payload,
            sizes,
            registered: true,
            hs_level: 4,
            hs_poll: false,
            announce_family: 1,
            disc_family: 0,
            disc_msg: code::DISCONNECT,
            min_level: 1,
            max_level: 4,
            max_tries: 10,
            request_tries: 15,
            state: CallerState::Request,
            level: 4,
            pos: 0,
            tries: 0,
            current: None,
            log: Vec::new(),
            eod_needed: false,
            rate_wanted: Vec::new(),
            peer_climb: 0,
            skip_levels: Vec::new(),
            resync_cap: Some(rules::POLL_DROP_CAP),
            holds: 0,
            pair_after: 6,
            pair_levels: (1..=17).collect(),
            reply_family: 2,
            setup_snr: None,
            polling: false,
            repeat_step: None,
            compression: Compression::Off,
            text: None,
            hold_open: false,
            want_disconnect: false,
            poll_count: 0,
            toggle: Poll::A,
            hole: None,
            cwid: false,
            two_rounds: false,
            poll_until_timeout: false,
            last_frame: None,
            fsk_top: 4,
            expect: None,
            chat: false,
            rest: ChatRest::default(),
            bw: None,
            heard_family: None,
            hint: rules::TurnHint::Normal,
            fq: false,
            last_held: 0,
            hold_level: None,
            next_id: 0,
        }
    }

    fn link_bw(&self) -> u32 {
        self.bw.unwrap_or(if self.fsk_top == 3 { 500 } else { 2300 })
    }

    fn mk(&mut self, mut s: Send) -> Send {
        self.next_id += 1;
        s.id = self.next_id;
        s
    }

    fn ctl(&mut self, name: Name) -> Send {
        self.mk(Send::control(name))
    }

    /// Give a transmission made outside (a host or a test) its own identity.
    pub fn adopt(&mut self, s: Send) -> Send {
        self.mk(s)
    }

    // --- what to send ----------------------------------------------------------------------

    /// What to transmit now (the same burst again on a retry), or None when there is nothing.
    pub fn next(&mut self) -> Option<Send> {
        if matches!(self.state, CallerState::Done | CallerState::Failed | CallerState::Idle) {
            return None;
        }
        let tries = self.tries;
        if let Some(c) = self.current.as_mut() {
            c.attempt = tries;
            return Some(c.clone());
        }
        let mut s = self.build();
        if s.is_frame() && s.frame_kind() != Some(FrameKind::Handshake) {
            self.apply_hint(&mut s);
            if matches!(s.frame_kind(), Some(FrameKind::Partial) | Some(FrameKind::Eod)) {
                self.hold_level = Some(self.expect.unwrap_or(self.level));
            }
        }
        self.current = Some(s.clone());
        Some(s)
    }

    /// The turn's first frame: its field raised by the turn's rule (then the rule is spent).
    fn apply_hint(&mut self, s: &mut Send) {
        let hint = std::mem::take(&mut self.hint);
        let min = match hint {
            rules::TurnHint::Normal => return,
            rules::TurnHint::Max => 6,
            rules::TurnHint::TableMinimum => rules::hint_table_minimum(self.link_bw(), self.compression, s.level),
        };
        if s.frame_kind() == Some(FrameKind::Full) {
            let f = ((s.control >> 2) & 7).max(min);
            s.control = (s.control & !0x1c) | (f << 2);
        } else {
            s.field = s.field.max(min);
        }
    }

    /// The other station's go-ahead (m14) to the caller's claim: true when it holds once more
    /// (m49) for the host to add to a queue that fits one frame above the turn cap; else the turn's
    /// first frame takes the go-ahead's field rule.
    pub fn go_ahead(&mut self) -> bool {
        if self.compression == Compression::Files {
            return false;
        }
        let left = self.payload.len().saturating_sub(self.pos);
        let bw = self.link_bw();
        let hl = self.hold_level.unwrap_or(self.level);
        if rules::small_queue_hold(bw, self.compression, hl, left, self.last_held) {
            self.last_held = left;
            return true;
        }
        self.hint = rules::go_ahead_hint(bw, self.compression, self.level);
        false
    }

    /// The burst for the current state (without making it current).
    pub fn build(&mut self) -> Send {
        use CallerState::*;
        let st = self.state;
        match st {
            Request => {
                let n = if self.tries == 0 { Name::Request } else { Name::caller(0, code::REQUEST) };
                return self.ctl(n);
            }
            Short => return self.ctl(Name::caller(0, code::REQUEST)),
            Handshake => {
                if self.hs_poll {
                    return self.ctl(Name::caller(0, self.toggle.msg()));
                }
                let mut s = Send::frame(FrameKind::Handshake, self.hs_level);
                s.control = self.asking(s.control);
                return self.mk(s);
            }
            _ => {}
        }
        // the setup bursts, both message 50 + L: L the level the caller expects the listener's
        // first frame of a turn at, from the reading of its handshake ack (3 dB margin, up to
        // the turn cap; the cap without a reading)
        let l = self.setup_level();
        let fsk = self.level <= self.fsk_top;
        match st {
            SetupAnnounce => self.ctl(Name::caller(self.announce_family, (code::SETUP_BASE as i32 + l) as u8)),
            SetupConfirm => self.ctl(Name::caller(0, (code::SETUP_BASE as i32 + l) as u8)),
            SetupClaim => {
                if self.hold_open && !self.chat && !self.want_disconnect && self.pos >= self.payload.len() {
                    // nothing queued: the caller says so (m21, which needs no answer)
                    return self.ctl(Name::caller(0, code::NOTHING_QUEUED));
                }
                self.ctl(Name::caller(0, code::CLAIM))
            }
            Data => {
                if self.polling {
                    let n = if fsk {
                        Name::caller(0, self.toggle.msg())
                    } else {
                        Name::two_tone(Sender::Caller, self.toggle.msg(), name::SHORT_SYNC)
                    };
                    return self.ctl(n);
                }
                let s = self.chunk();
                self.mk(s)
            }
            Disconnect => self.ctl(Name::caller(self.disc_family, self.disc_msg)),
            Grant => self.ctl(if fsk { Name::caller(0, code::GO_AHEAD) } else { Name::caller(2, code::GO_AHEAD) }),
            HandOver | NothingQueued | Resume => {
                let msg = match st {
                    HandOver => code::GO_AHEAD,
                    NothingQueued => code::NOTHING_QUEUED,
                    _ => code::CLAIM,
                };
                if self.chat && st == Resume && self.tries > 0 {
                    // the m49 went unanswered: the most robust family again
                    return self.ctl(Name::caller(0, code::CLAIM));
                }
                if self.chat {
                    let n = self.chat_ctl(msg);
                    return self.ctl(n);
                }
                if self.tries > 0 {
                    // unanswered: again in the most robust family
                    return self.ctl(Name::caller(0, msg));
                }
                self.ctl(if fsk { Name::caller(0, msg) } else { Name::caller(2, msg) })
            }
            IdleAck => self.ctl(if fsk { Name::caller(0, code::ACK) } else { Name::caller(2, code::ACK) }),
            ChatNothingQueued => {
                let n = self.chat_ctl(code::NOTHING_QUEUED);
                self.ctl(n)
            }
            ChatGrant => {
                let n = self.chat_ctl(code::GO_AHEAD);
                self.ctl(n)
            }
            ChatPing => self.ctl(Name::caller(2, code::ACK)),
            Idle | Done | Failed | Request | Short | Handshake => {
                panic!("no burst in state {}", st.as_str())
            }
        }
    }

    /// The level the setup bursts name (message 50 + L).
    pub fn setup_level(&self) -> i32 {
        let bw = self.link_bw();
        let thr = crate::levels::thresholds(bw);
        let t = self.setup_snr.map(|_| thr.as_slice());
        rules::expect_level(self.compression, false, self.setup_snr, t, self.registered, 17, bw, None)
    }

    /// `control` with bits 6-7 set to the family asked for.
    fn asking(&self, control: u8) -> u8 {
        (control & 0x3f) | (self.reply_family.min(2) << 6)
    }

    /// A chat link's own control bursts (m21, m14, m49) in the level's control family, f1
    /// turned f2 after an f1 burst heard.
    pub fn chat_ctl(&self, msg: u8) -> Name {
        if self.rest.family0 {
            return Name::caller(0, msg);
        }
        let mut fam = rules::ctl_family(self.link_bw(), self.level);
        if fam == 1 && self.heard_family == Some(1) {
            fam = 2;
        }
        Name::caller(fam, msg)
    }

    /// The other station had the channel: under TEXT the caller's next block starts afresh.
    pub fn new_turn(&mut self) {
        self.rest.family0 = false;
        if let Some(t) = self.text.as_mut() {
            let s = t.start();
            t.set_state((s, true));
        }
    }

    // --- host mode -------------------------------------------------------------------------

    /// The host's ABORT on a link: the bytes not yet sent are dropped and the disconnect goes
    /// next.
    pub fn abort(&mut self) {
        self.payload.truncate(self.pos);
        self.want_disconnect = true;
        self.polling = false;
        self.go(CallerState::Disconnect);
    }

    /// The host's last B2F word was `FQ`.
    pub fn fq_written(&mut self) {
        self.fq = true;
    }

    /// The level the caller asks the other's next frame at, carried in frame `s`; a partial or
    /// end-of-data frame's is also the level the small-queue hold compares.
    pub fn set_expect(&mut self, expect: i32, s: &Send) {
        self.expect = Some(expect);
        if matches!(s.frame_kind(), Some(FrameKind::Partial) | Some(FrameKind::Eod)) {
            self.hold_level = Some(expect);
        }
    }

    /// The other station's turn is over: the next turn's expectation and hold level are unset,
    /// and on a chat link the keep-alive is the caller's.
    pub fn other_turn_done(&mut self) {
        self.new_turn();
        self.expect = None;
        self.hold_level = None;
        if self.chat {
            self.rest.ping_owed = true;
        }
    }

    /// A chat link at rest: the other station's acknowledgement to the caller's keep-alive.
    /// The rest's bursts go in family 0; on to the claim with data queued, else "nothing
    /// queued".
    pub fn chat_ack_heard(&mut self) {
        self.rest.ping_owed = false;
        self.rest.family0 = true;
        let st = if self.pos < self.payload.len() { CallerState::Resume } else { CallerState::ChatNothingQueued };
        self.go(st);
    }

    /// The host queued data while the link was idle.
    pub fn more_data(&mut self) {
        if self.state == CallerState::Idle && self.pos < self.payload.len() {
            self.go(CallerState::Resume);
        }
    }

    /// The host asked for DISCONNECT: after the queue is sent.
    pub fn disconnect(&mut self) {
        use CallerState::*;
        self.want_disconnect = true;
        if self.chat && self.state == ChatNothingQueued {
            // an m21 owed still goes; the claim follows the moment it has played
        } else if self.chat && matches!(self.state, Idle | ChatPing) {
            self.go(Resume);
        } else if matches!(self.state, Idle | HandOver | NothingQueued | IdleAck | Grant) {
            self.go(Disconnect);
        }
    }

    pub fn full_bytes(&self, level: i32) -> usize {
        self.sizes[&level] - 1
    }

    pub fn partial_bytes(&self, level: i32) -> usize {
        self.sizes[&level] - 4
    }

    fn chunk(&mut self) -> Send {
        self.rest.family0 = false;
        let left = self.left(self.pos);
        let l = self.level;
        let pos = self.pos;
        if self.compression == Compression::Text {
            return self.single(pos, l, None);
        }
        if left == 0 {
            return self.pframe(FrameKind::Eod, l, Vec::new(), pos);
        }
        if left <= self.partial_bytes(l) + 2 {
            let b = self.bytes_at(pos, left);
            return self.pframe(FrameKind::Partial, l, b, pos);
        }
        if left < self.full_bytes(l) {
            let n = self.partial_bytes(l);
            let b = self.bytes_at(pos, n);
            return self.pframe(FrameKind::Partial, l, b, pos);
        }
        if self.holds >= self.pair_after && self.pair_levels.contains(&l) && left > self.full_bytes(l) && self.hole.is_none() {
            let mut first = self.single(pos, l, None);
            if first.frame_kind() == Some(FrameKind::Full) {
                let ts = first.text_state;
                let sec = self.single(pos + first.used(), l, ts);
                let sec = self.mk(sec);
                first.second = Some(Box::new(sec));
            }
            return first;
        }
        self.single(pos, l, None)
    }

    fn pframe(&self, kind: FrameKind, level: i32, payload: Vec<u8>, pos: usize) -> Send {
        let mut s = Send::frame(kind, level);
        s.payload = payload;
        s.pos = pos;
        s.control = self.asking(s.control);
        s
    }

    fn single(&mut self, pos: usize, l: i32, text_state: Option<TextState>) -> Send {
        if self.compression == Compression::Text {
            return self.text_single(pos, l, text_state);
        }
        let left = self.left(pos);
        if left == 0 {
            return self.pframe(FrameKind::Eod, l, Vec::new(), pos);
        }
        if left <= self.partial_bytes(l) + 2 {
            let b = self.bytes_at(pos, left);
            return self.pframe(FrameKind::Partial, l, b, pos);
        }
        if left < self.full_bytes(l) {
            let n = self.partial_bytes(l);
            let b = self.bytes_at(pos, n);
            return self.pframe(FrameKind::Partial, l, b, pos);
        }
        let n = self.full_bytes(l);
        let mut f = self.rest_field(left - n, l);
        if self.break_run(l) {
            f = f.min(2);
        }
        let b = self.bytes_at(pos, n);
        let mut s = self.pframe(FrameKind::Full, l, b, pos);
        s.control = self.asking(0x01 | (f << 2));
        s
    }

    /// A full frame's 3-bit field (control byte bits 2-4), the caller's rule: where the
    /// `rest` bytes after this frame fit. One frame at L-1 -> 0, at L -> 2, at L+k -> 2+k
    /// (k 1-4); else two frames at L-1 -> 0, at L -> 1, at L+k -> 2+k; else 6.
    pub fn rest_field(&self, rest: usize, l: i32) -> u8 {
        for per in [1usize, 2] {
            for k in -1..5 {
                let x = l + k;
                let Some(&size) = self.sizes.get(&x) else { continue };
                if x < 1 {
                    continue;
                }
                if rest + 1 <= per * size {
                    return match k {
                        -1 => 0,
                        0 => {
                            if per == 1 {
                                2
                            } else {
                                1
                            }
                        }
                        _ => (2 + k) as u8,
                    };
                }
            }
        }
        6
    }

    /// Would this frame, answered with a hold, be the PAIR_RUN-th good frame in a row at a
    /// level the caller cannot send pairs at? Then it says one frame is left (field at most 2).
    fn break_run(&self, l: i32) -> bool {
        self.holds + 1 >= PAIR_RUN
            && (!self.pair_levels.contains(&l) || self.compression == Compression::Text || self.hole.is_some())
    }

    fn text_single(&mut self, pos: usize, l: i32, text_state: Option<TextState>) -> Send {
        if self.text.is_none() {
            self.text = Some(Box::new(CoderText::default()));
        }
        let full = self.full_bytes(l);
        let part = self.partial_bytes(l);
        let plen = self.payload.len();
        let ts = self.text.as_mut().unwrap();
        let saved = ts.state();
        if let Some(t) = text_state {
            ts.set_state(t);
        }
        let left = plen - pos;
        let out = if left == 0 {
            let mut s = Send::frame(FrameKind::Eod, l);
            s.pos = pos;
            s.consumed = Some(0);
            s
        } else {
            let (blk, n, coded, st) = ts.chunk(&self.payload, pos, full);
            let after = (st, ts.state().1 && !coded);
            let room = if coded { part } else { part + 2 };
            if pos + n == plen && blk.len() <= room {
                let mut s = Send::frame(FrameKind::Partial, l);
                s.payload = blk;
                s.pos = pos;
                s.consumed = Some(n);
                s.coded = coded;
                s.text_state = Some(after);
                s
            } else if !coded && blk.len() < full {
                // stored and too short for a full frame: a partial with what it can carry
                let take = if left <= part + 2 { left } else { part };
                let end = (pos + take).min(plen);
                let mut s = Send::frame(FrameKind::Partial, l);
                s.payload = self.payload[pos..end].to_vec();
                s.pos = pos;
                s.consumed = Some(take.min(left));
                s.text_state = Some(after);
                s
            } else {
                let body = if coded { ts.fill(&blk, full) } else { blk };
                let mut s = Send::frame(FrameKind::Full, l);
                s.payload = body;
                s.pos = pos;
                s.consumed = Some(n);
                s.coded = coded;
                s.text_state = Some(after);
                s
            }
        };
        self.text.as_mut().unwrap().set_state(saved);
        let mut out = out;
        if out.frame_kind() == Some(FrameKind::Full) {
            let n = out.consumed.unwrap_or(0);
            let mut f = self.rest_field(plen - pos - n, l);
            if self.break_run(l) {
                f = f.min(2);
            }
            out.control = 0x01 | (f << 2) | if out.coded { 0x20 } else { 0 };
        }
        out.control = self.asking(out.control);
        out
    }

    // --- what the listener said -------------------------------------------------------------

    /// Advance on the listener's reply (`None`: no reply in time, or nothing recognised);
    /// returns the action taken.
    pub fn reply_action(&mut self, name: Option<Name>) -> Action {
        use CallerState::*;
        let r = Reply::of(name);
        if r.is_listener() && r.fam.is_some() {
            self.heard_family = r.fam;
        }
        let st = self.state;
        if st == Data && self.poll_answered_for_frame(&r) {
            // the frame did arrive and its answer was lost: the answer to the poll is the
            // frame's
            self.current = self.last_frame.clone();
            self.polling = false;
        }
        let sent = self.current.clone();
        let sent_name = sent.as_ref().map(|s| s.name()).unwrap_or_default();
        let sent_nothing_queued =
            sent.as_ref().and_then(|s| s.control_name()) == Some(Name::caller(0, code::NOTHING_QUEUED));
        let action = match st {
            ChatNothingQueued | ChatPing | ChatGrant => self.on_chat_answer(st, &r),
            SetupClaim if sent_nothing_queued => self.on_nothing_queued_at_setup(&r),
            _ if !r.heard() && !matches!(st, Data | NothingQueued | IdleAck) => self.on_unanswered(st),
            Request | Short => self.on_connect_response(st, name),
            Handshake => self.on_handshake_answer(&r),
            SetupAnnounce | SetupConfirm | SetupClaim => self.on_setup_answer(st, &r, sent.as_ref()),
            HandOver | Grant => self.on_hand_over_answer(st, &r),
            IdleAck | NothingQueued => self.on_idle_answer(&r),
            Resume => self.on_resume_answer(&r),
            Data => self.on_data_answer(&r, sent.as_ref()),
            // an answer to a disconnect, or with nothing out: nothing changes
            Disconnect | Idle | Done | Failed => Action::Retry,
        };
        self.push_log(st, sent_name, name, action);
        action
    }

    /// The listener's rate or pair answer to the caller's poll after an unanswered frame.
    fn poll_answered_for_frame(&self, r: &Reply) -> bool {
        let sent_poll = self.current.as_ref().is_some_and(|s| s.is_control());
        sent_poll
            && r.is_listener()
            && r.msg.is_some_and(|m| rules::is_rate_msg(m) || (rules::is_pair_part(m) && self.last_frame.is_some()))
    }

    /// No answer, or one from neither the listener nor a connect response: the same burst
    /// again; an unanswered handshake is polled, not sent again.
    fn on_unanswered(&mut self, st: CallerState) -> Action {
        let action = self.retry();
        if st == CallerState::Handshake && action == Action::Retry && !self.hs_poll {
            self.hs_poll = true;
            self.current = None;
        }
        action
    }

    /// The caller's last setup burst said nothing is queued: no answer, or the listener's claim
    /// (answered with the caller's go-ahead).
    fn on_nothing_queued_at_setup(&mut self, r: &Reply) -> Action {
        use CallerState::*;
        if r.is_listener() && r.msg == Some(code::CLAIM) && !self.want_disconnect {
            self.go(Grant);
            return Action::Grant;
        }
        let to = if self.want_disconnect {
            Disconnect
        } else if self.pos < self.payload.len() {
            Resume
        } else {
            Idle
        };
        self.go(to);
        Action::Idle
    }

    /// The answer to the connect request: a response naming the handshake level.
    fn on_connect_response(&mut self, st: CallerState, name: Option<Name>) -> Action {
        use CallerState::*;
        let Some(hs) = name.and_then(|n| link::response_level(&n, self.link_bw())) else {
            return self.retry();
        };
        self.hs_level = hs;
        // a response heard: the handshake frame next; with `two_rounds`, a prefixed response on
        // an OFF link without CWID gets the bare request first
        let prefixed = name.map(|n| n.is_prefixed_response()).unwrap_or(false);
        let to = if self.two_rounds && st == Request && prefixed && self.compression == Compression::Off && !self.cwid {
            Short
        } else {
            Handshake
        };
        self.go(to);
        Action::Next
    }

    /// The answer to the handshake frame (or to its poll).
    fn on_handshake_answer(&mut self, r: &Reply) -> Action {
        use CallerState::*;
        let two_tone = r.fam == Some(name::TWO_TONE);
        if two_tone && r.msg == Some(code::ACK) {
            // a chat listener acks the handshake with m50: no setup bursts
            self.chat = true;
            let to = if self.pos < self.payload.len() { Resume } else { ChatNothingQueued };
            self.go(to);
            return Action::Connected;
        }
        if r.msg == Some(code::CLAIM) || (two_tone && r.msg != Some(REPEAT)) {
            // the ack in any family; an f0 ack puts the first setup burst in f0 too
            if r.fam == Some(0) {
                self.announce_family = 0;
            }
            self.go(SetupAnnounce);
            return Action::Connected;
        }
        if r.msg == Some(REPEAT) || (self.hs_poll && r.msg == Some(code::RESYNC)) {
            self.hs_poll = false;
            // the handshake again one level down (the listener's failed-frame drop)
            self.hs_level = rules::repeat_level(self.hs_level, 0, &self.skip_levels);
            self.current = None;
        }
        self.retry()
    }

    /// The answer to a setup burst.
    fn on_setup_answer(&mut self, st: CallerState, r: &Reply, sent: Option<&Send>) -> Action {
        use CallerState::*;
        let taken = r.fam == Some(name::TWO_TONE) && r.msg != Some(REPEAT);
        if !taken {
            return self.retry();
        }
        if self.want_disconnect && self.pos >= self.payload.len() {
            // DISCONNECT during the setup: the disconnect burst in the family of the setup
            // burst just sent
            let sent_fam = match sent.and_then(|s| s.control_name()) {
                Some(n) => n.fam().unwrap_or(0),
                None => 0,
            };
            self.disc_family = if sent_fam <= 1 { sent_fam } else { 0 };
            self.go(Disconnect);
            return Action::Next;
        }
        match st {
            SetupClaim => {
                self.step(r.msg);
                let to = if self.pos < self.payload.len() {
                    if !self.chat && r.msg == Some(code::GO_AHEAD) && self.go_ahead() { Resume } else { Data }
                } else if self.want_disconnect {
                    Disconnect
                } else if !self.hold_open {
                    Data
                } else {
                    HandOver
                };
                self.go(to);
            }
            SetupConfirm if r.msg == Some(code::CLAIM) => {
                // the listener holds the channel for its host's first words: the setup burst
                // again; its m50 (or its first frame) ends the setup
                self.current = None;
                self.tries = 0;
            }
            SetupAnnounce => self.go(SetupConfirm),
            _ => self.go(SetupClaim),
        }
        Action::Next
    }

    /// The answer to the caller's go-ahead (its turn ended, or the listener's claim granted).
    fn on_hand_over_answer(&mut self, st: CallerState, r: &Reply) -> Action {
        use CallerState::*;
        if r.msg == Some(code::CLAIM) {
            // the listener has data but no frame ready: the channel to it again (m14)
            let kept = if st == Grant { self.tries } else { 0 };
            self.go(Grant);
            self.tries = kept;
            return if self.retry_grant() { Action::Grant } else { Action::GiveUp };
        }
        if (r.fam == Some(name::TWO_TONE) || (r.is_listener() && r.msg == Some(code::ACK))) && r.msg != Some(REPEAT) {
            let to = if self.pos < self.payload.len() && !self.want_disconnect { Resume } else { NothingQueued };
            self.go(to);
            return Action::Next;
        }
        self.retry()
    }

    /// The answer (or none) to the caller's "nothing queued" or its idle acknowledgement.
    fn on_idle_answer(&mut self, r: &Reply) -> Action {
        use CallerState::*;
        if r.is_listener() && r.msg == Some(code::CLAIM) && !self.want_disconnect {
            // the listener answers the caller's m50 with m49 (or its m21: its host wrote
            // meanwhile): it has data, the channel at once (m14)
            self.go(Grant);
            self.tries = 0;
            return if self.retry_grant() { Action::Grant } else { Action::GiveUp };
        }
        let to = if self.want_disconnect {
            Disconnect
        } else if self.pos < self.payload.len() {
            Resume
        } else {
            Idle
        };
        self.go(to);
        Action::Idle
    }

    /// The answer to the caller's claim when it has data again.
    fn on_resume_answer(&mut self, r: &Reply) -> Action {
        use CallerState::*;
        if self.chat && r.is_listener() && r.msg == Some(code::NOTHING_QUEUED) {
            // crossed: its m21 while the caller's m49 was out — ask again
            return self.retry();
        }
        let taken = (r.fam == Some(name::TWO_TONE) && r.msg != Some(REPEAT)) || (r.is_listener() && r.msg == Some(code::GO_AHEAD));
        if !taken {
            return self.retry();
        }
        self.step(r.msg);
        if self.chat && self.want_disconnect && self.pos >= self.payload.len() {
            self.go(Disconnect);
            Action::Next
        } else if !self.chat && r.msg == Some(code::GO_AHEAD) && self.go_ahead() {
            // the queue fits one frame above the turn cap: the channel held once more
            self.current = None;
            self.tries = 0;
            Action::Hold
        } else {
            self.go(Data);
            Action::Next
        }
    }

    /// The answer to a data frame, or to the poll after an unanswered one.
    fn on_data_answer(&mut self, r: &Reply, sent: Option<&Send>) -> Action {
        let sent_poll = sent.is_some_and(|s| s.is_control());
        let m = r.msg.unwrap_or(0);
        if r.from_station()
            && r.msg.is_some()
            && !(sent_poll && (rules::is_rate_msg(m) || rules::is_pair_part(m)))
        {
            // one flip per answer
            self.flip_toggle();
        }
        if sent_poll {
            return self.on_poll_answer(r);
        }
        let listener_says = |want: fn(u8) -> bool| r.is_listener() && r.msg.is_some_and(want);
        if r.is_listener() && r.msg == Some(REPEAT) {
            // repeat request: the same stream position, lower, straight away
            self.holds = 0;
            let action = self.retry();
            if self.state == CallerState::Failed {
                return action;
            }
            self.drop_for_repeat();
            return Action::Repeat;
        }
        if listener_says(rules::is_pair_part) && sent.is_some_and(|s| s.is_frame()) {
            return self.pair_part(sent.unwrap(), m);
        }
        if let Some(sent) = sent {
            let answered_in_asked_family = r.fam == Some(name::TWO_TONE)
                || (sent.is_frame() && r.fam == Some(sent.control >> 6))
                || (!self.polling && self.last_frame.as_ref().map(|f| f.id) == Some(sent.id));
            if listener_says(rules::is_rate_msg) && answered_in_asked_family {
                return self.on_frame_taken(sent, m, r.msg);
            }
        }
        // nothing (or nothing known) in answer to a frame: poll. The pair count stays
        let action = self.retry();
        if self.state != CallerState::Failed {
            self.last_frame = sent.cloned();
            self.polling = true;
            self.current = None;
            return Action::Poll;
        }
        action
    }

    /// The answer to the caller's poll that is not the frame's answer.
    fn on_poll_answer(&mut self, r: &Reply) -> Action {
        if r.is_listener() && r.msg == Some(REPEAT) {
            // m2 to the poll: the frame again, one level down (its failed-frame rule)
            self.polling = false;
            self.poll_count = 0;
            self.holds = 0;
            self.drop_for_repeat();
            return Action::Repeat;
        }
        if r.is_listener() {
            // m19: resend lower, as the listener has dropped on answering the poll
            self.polling = false;
            self.holds = 0;
            self.poll_count += 1;
            let mut new = rules::poll_drop_level(self.level, self.peer_climb, &self.skip_levels);
            if let Some(c) = self.resync_cap {
                new = new.min(c);
            }
            self.level = new.max(self.min_level);
            self.peer_climb = 0;
            self.current = None;
            return Action::Resync;
        }
        self.poll_count += 1;
        let action = self.retry();
        self.current = None;
        action
    }

    /// The listener took the frame (or pair) `sent` and answered with rate command `m`.
    fn on_frame_taken(&mut self, sent: &Send, m: u8, msg: Option<u8>) -> Action {
        use CallerState::*;
        let last = sent.second.as_deref().unwrap_or(sent);
        self.pos += sent.used() + sent.second.as_ref().map(|s| s.used()).unwrap_or(0);
        self.past_hole();
        if let (Some(t), Some(ts)) = (self.text.as_mut(), last.text_state) {
            t.set_state(ts);
        }
        let lk = last.frame_kind();
        // m49 to a partial frame ends the turn even when the host wrote more while the
        // frame was out: the listener then takes no more frames until it has had the
        // channel (m14), and the rest goes on the caller's next turn
        let claimed = lk == Some(FrameKind::Partial) && m == code::CLAIM && !self.want_disconnect
            && (self.hold_open || self.chat);
        let ended = lk == Some(FrameKind::Eod)
            || (lk == Some(FrameKind::Partial) && self.pos == self.payload.len())
            || claimed;
        self.holds = if m == code::RATE_HOLD || m == code::GO_AHEAD { self.holds + 1 } else { 0 };
        if lk == Some(FrameKind::Full) && (last.control >> 3) & 3 == 1 {
            self.holds = 0; // one frame left: the listener's count restarts
        }
        self.poll_count = 0;
        self.step(msg);
        if ended && self.chat && m == code::CLAIM && !self.want_disconnect {
            // m49 in place of m50: the frame taken and the listener has data
            self.go(ChatGrant);
        } else if ended && self.chat {
            self.go(if self.want_disconnect { Resume } else { ChatNothingQueued });
        } else if ended && self.fq && (m == code::CLAIM || m == code::ACK) && self.pos >= self.payload.len() {
            self.want_disconnect = true;
            self.go(Disconnect);
        } else if ended {
            self.go(if self.hold_open && !self.want_disconnect { HandOver } else { Disconnect });
        } else {
            self.current = None;
            self.tries = 0;
        }
        Action::Ack
    }

    /// The frame again after a repeat request: lower by the repeat rule (or `repeat_step`).
    fn drop_for_repeat(&mut self) {
        let nxt = match self.repeat_step {
            None => rules::repeat_level(self.level, self.peer_climb, &self.skip_levels),
            Some(s) => self.level + s,
        };
        self.level = nxt.min(self.max_level).max(self.min_level);
        self.peer_climb = 0;
        self.current = None;
    }

    fn push_log(&mut self, st: CallerState, sent: String, reply: Option<Name>, action: Action) {
        self.log.push(CallerEvent { state: st, sent, reply, action, level: self.level, pos: self.pos });
    }

    /// The last action taken on a reply.
    pub fn last_action(&self) -> Option<Action> {
        self.log.last().map(|e| e.action)
    }

    fn on_chat_answer(&mut self, st: CallerState, r: &Reply) -> Action {
        use CallerState::*;
        if r.is_listener() && r.msg == Some(code::CLAIM) {
            self.go(ChatGrant);
            return Action::Grant;
        }
        if st == ChatNothingQueued {
            let to = if self.pos < self.payload.len() || self.want_disconnect { Resume } else { Idle };
            self.go(to);
            self.rest.ping_owed = false;
            return Action::Idle;
        }
        if st == ChatPing && r.is_listener() && r.msg == Some(code::NOTHING_QUEUED) {
            let to = if self.pos < self.payload.len() || self.want_disconnect { Resume } else { Idle };
            self.go(to);
            self.rest.ping_owed = true;
            return Action::Idle;
        }
        self.retry()
    }

    /// The disconnect needs no answer.
    pub fn sent_disconnect(&mut self) {
        self.go(CallerState::Done);
    }

    fn step(&mut self, msg: Option<u8>) {
        let step = msg.and_then(rules::rate_step).unwrap_or(0);
        let want = self.level + step;
        let new = want.min(self.max_level).max(self.min_level);
        self.rate_wanted.push((want, new));
        self.peer_climb = rules::climb_after(self.peer_climb, self.level, new);
        self.level = new;
    }

    fn retry_grant(&mut self) -> bool {
        self.tries += 1;
        if self.tries >= self.max_tries {
            self.go(CallerState::NothingQueued);
            return false;
        }
        true
    }

    /// m11 / m10 to a pair: one frame of it taken. m11: the first, delivered; the second goes
    /// again. m10: the second, held; the first one's bytes go again, then the stream goes on
    /// after the second. The level drops one (one more onto a flagged level).
    fn pair_part(&mut self, sent: &Send, msg: u8) -> Action {
        let first = sent;
        match first.second.as_deref() {
            None => {
                if msg == code::PAIR_FIRST_ONLY {
                    self.pos += first.used();
                    self.past_hole();
                }
            }
            Some(_) if msg == code::PAIR_FIRST_ONLY => {
                self.pos += first.used();
                if let (Some(t), Some(ts)) = (self.text.as_mut(), first.text_state) {
                    t.set_state(ts);
                }
                self.past_hole();
            }
            Some(second) => {
                let a = first.pos + first.used();
                self.hole = Some((a, a + second.used()));
            }
        }
        self.holds = 0;
        self.poll_count = 0;
        self.polling = false;
        let n = rules::off_flagged((self.level - 1).max(self.min_level), self.min_level, |l| self.skip_levels.contains(&l));
        self.rate_wanted.push((self.level - 1, n));
        self.peer_climb = 0;
        self.level = n;
        self.current = None;
        self.tries = 0;
        Action::Part
    }

    /// The first frame of an m10 pair is through again: on after the held second.
    fn past_hole(&mut self) {
        if let Some((a, b)) = self.hole {
            if self.pos >= a {
                self.pos = b + (self.pos - a);
                self.hole = None;
            }
        }
    }

    /// Bytes still to send from pos (an m10 hole's held second not counted).
    fn left(&self, pos: usize) -> usize {
        let len = self.payload.len();
        match self.hole {
            Some((a, b)) if pos < a => (len - pos).saturating_sub(b - a),
            _ => len.saturating_sub(pos),
        }
    }

    /// n bytes of the stream from pos, an m10 hole skipped.
    fn bytes_at(&self, pos: usize, n: usize) -> Vec<u8> {
        let p = &self.payload;
        let sl = |a: usize, b: usize| -> &[u8] {
            let a = a.min(p.len());
            &p[a..b.min(p.len()).max(a)]
        };
        match self.hole {
            Some((a, b)) if pos < a => {
                let mut v = sl(pos, a.min(pos + n)).to_vec();
                let rest = n - v.len();
                v.extend_from_slice(sl(b, b + rest));
                v
            }
            _ => sl(pos, pos + n).to_vec(),
        }
    }

    /// An answer to the caller's frame or poll came (the poll number's toggle).
    pub fn flip_toggle(&mut self) {
        self.toggle = self.toggle.other();
    }

    /// The poll the caller sends next.
    pub fn poll(&self) -> Poll {
        self.toggle
    }

    /// Change state (the toggle back to 12 on a change), drop the current burst and its tries.
    pub fn go(&mut self, state: CallerState) {
        if state != self.state {
            self.toggle = Poll::A;
        }
        self.state = state;
        self.current = None;
        self.tries = 0;
    }

    fn retry(&mut self) -> Action {
        use CallerState::*;
        self.tries += 1;
        if matches!(self.state, Request | HandOver | NothingQueued | Resume) {
            // a repeated request is the bare message; an unanswered idle / resume burst goes
            // again in f0 (rebuilt)
            self.current = None;
        }
        let limit = if self.state == Request { self.request_tries } else { self.max_tries };
        if self.state == Data && self.polling && self.poll_until_timeout {
            return Action::Retry;
        }
        if self.tries >= limit {
            self.state = Failed;
            self.current = None;
            return Action::GiveUp;
        }
        Action::Retry
    }

    // --- frame bodies ----------------------------------------------------------------------

    /// The frame's bytes before the CRC.
    pub fn body(&self, s: &Send, call: &str, compression: Compression) -> Result<Vec<u8>, frames::FrameError> {
        let size = self.sizes[&s.level];
        let mut b = self.body_bytes(s, call, compression, size)?;
        if let Some(c) = b.last_mut() {
            *c = (*c & 0x3f) | (s.control & 0xc0);
            if matches!(s.frame_kind(), Some(FrameKind::Partial) | Some(FrameKind::Eod)) {
                *c |= (s.field & 7) << 2;
            }
        }
        Ok(b)
    }

    fn body_bytes(&self, s: &Send, call: &str, compression: Compression, size: usize) -> Result<Vec<u8>, frames::FrameError> {
        match s.frame_kind() {
            Some(FrameKind::Handshake) => frames::handshake_body(call, self.registered, size, compression, self.expect),
            Some(FrameKind::Eod) => frames::end_of_data_body(call, self.registered, size, self.expect),
            Some(FrameKind::Partial) => frames::partial_body(
                &s.payload,
                call,
                self.registered,
                size,
                if s.coded { 0xa2 } else { 0x82 },
                self.expect,
            ),
            _ => frames::full_body(&s.payload, size, s.control),
        }
    }
}
