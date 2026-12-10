//! The state machines' behaviour cases, driven directly: connect, chunking, rate commands,
//! repeats, polls and the exchange toggle, pairs (m10 / m11), chat links, setup levels. The
//! lossy links draw from a local random source.

use std::collections::BTreeMap;

use verityrf_modem::levels;
use verityrf_modem::link_sm::{CallerSM, CallerState, FrameKind, Send};
use verityrf_modem::listen_sm::{LinkEvent, ListenerSM, ListenerState, RxFrame, ack_name};
use verityrf_modem::name::{Name, n};
use verityrf_modem::rules::{self, Compression, PAIR_RUN};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        z ^ (z >> 31)
    }
    fn random(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}

fn sizes() -> BTreeMap<i32, usize> {
    levels::sizes(2300, 16)
}

/// A caller sending pairs at L5-L9 only (the cases below that hold at L4 count on its
/// one-frame-left field after five holds); `pairs_at_every_level` covers the default.
fn caller(payload: Vec<u8>) -> CallerSM {
    let mut sm = CallerSM::new(payload, sizes());
    sm.pair_levels = (5..=9).collect();
    sm
}

/// (kind, name, level, pos, payload length, control) per transmission.
type Sent = Vec<(bool, String, i32, usize, usize, u8)>;

fn run_sm(mut sm: CallerSM, mut replies: impl FnMut(&Send, &CallerSM) -> Option<Name>) -> (CallerSM, Vec<u8>, Sent) {
    let mut got = Vec::new();
    let mut sent = Vec::new();
    for _ in 0..500 {
        let Some(s) = sm.next() else { break };
        sent.push((s.is_frame(), s.name(), s.level, s.pos, s.payload.len(), s.control));
        if s.control_name() == Some(n("caller f0 m46")) {
            sm.sent_disconnect();
            break;
        }
        let r = replies(&s, &sm);
        let before = sm.pos;
        sm.reply_action(r);
        if sm.pos > before {
            got.extend_from_slice(&s.payload);
        }
    }
    (sm, got, sent)
}

fn conn(name: &str) -> Option<&'static str> {
    Some(match name {
        "request" => "response",
        "caller f0 m26" => "listener f1 m18",
        "caller f1 m56" => "listener f2 m49 s4",
        "caller f0 m56" => "listener f2 m50 s4",
        "caller f0 m49" => "listener f2 m14 s4",
        _ => return None,
    })
}

fn plain(s: &Send) -> Option<Name> {
    let nm = s.name();
    if nm.starts_with("caller f2 m1") || nm == "caller f0 m12" || nm == "caller f0 m13" {
        return Some(n("listener f1 m19"));
    }
    if s.is_control() {
        return conn(&nm).map(n);
    }
    Some(n(if s.frame_kind() == Some(FrameKind::Handshake) { "listener f2 m49 s4" } else { "listener f2 m14 s4" }))
}

#[test]
fn chunking_and_reassembly() {
    let mut rng = Rng(3);
    for len in [89usize, 90, 86, 1, 2000, 2000 + 3 * 89, 5000] {
        let data = rng.bytes(len);
        let (sm, got, sent) = run_sm(caller(data.clone()), |s, _| plain(s));
        let frames: Vec<_> = sent.iter().filter(|x| x.0).collect();
        let last = frames.last().unwrap();
        assert_eq!(sm.state, CallerState::Done, "{len}");
        assert_eq!(got, data, "{len}");
        assert_eq!(last.1 == "eod", len % 89 == 0, "{len}");
        assert_eq!(frames[0].1, "handshake");
    }
}

#[test]
fn control_bytes_and_rest_field() {
    let n_all = 2000 + 3 * 89;
    let (sm0, _, sent) = run_sm(caller(vec![0; n_all]), |s, _| plain(s));
    let fulls: Vec<_> = sent.iter().filter(|x| x.1 == "full").collect();
    let mut run = 0;
    for x in &fulls {
        let mut f = sm0.rest_field(n_all - x.3 - x.4, x.2);
        if run >= PAIR_RUN - 1 {
            f = f.min(2);
        }
        run = if f == 2 { 0 } else { run + 1 };
        assert_eq!(x.5, 0x81 | f << 2);
    }
    assert_eq!((sm0.rest_field(485, 4), sm0.rest_field(229, 7), sm0.rest_field(0, 4), sm0.rest_field(5000, 4)), (5, 2, 0, 6));
    let (_, _, sent) = run_sm(caller(vec![0; 89]), |s, _| plain(s));
    let fr: Vec<_> = sent.iter().filter(|x| x.0).skip(1).map(|x| (x.1.clone(), x.5)).collect();
    assert_eq!(fr, vec![("full".to_string(), 0x81), ("eod".to_string(), 0x81)]);
}

#[test]
fn handshake_m2_and_idle_family() {
    let mut seen = vec![];
    let (_, got, _) = run_sm(caller(vec![0; 300]), |s, _| {
        if s.frame_kind() == Some(FrameKind::Handshake) {
            seen.push(s.level);
            if seen.len() == 1 {
                return Some(n("listener f1 m2"));
            }
        }
        plain(s)
    });
    assert_eq!(&seen[..2], &[4, 3]);
    assert_eq!(got, vec![0; 300]);
    let mut smi = caller(vec![0; 10]);
    smi.hold_open = true;
    smi.state = CallerState::HandOver;
    let c = smi.adopt(Send::control(n("caller f0 m14")));
    smi.current = Some(c);
    smi.reply_action(Some(n("listener f0 m50")));
    assert_ne!(smi.state, CallerState::HandOver);
}

#[test]
fn rate_commands() {
    for (msg, step) in [(7, 1), (5, 2), (8, 3), (9, 4), (6, -1), (1, 0), (14, 0)] {
        let mut first = true;
        let mut sm = caller(vec![0; 3000]);
        sm.max_level = 16;
        let (_, _, sent) = run_sm(sm, |s, _| {
            if s.is_control() || s.frame_kind() == Some(FrameKind::Handshake) {
                return plain(s);
            }
            if first {
                first = false;
                return Some(Name::two_tone(verityrf_modem::name::Sender::Listener, msg, 1));
            }
            Some(n("listener f2 m14 s4"))
        });
        let lv: Vec<i32> = sent.iter().filter(|x| ["full", "partial", "eod"].contains(&x.1.as_str())).map(|x| x.2).collect();
        assert_eq!(lv[1], 4 + step, "m{msg}");
    }
    let mut sm = caller(vec![0; 1000]);
    sm.max_level = 4;
    let (_, got, sent) = run_sm(sm, |s, _| {
        if s.is_control() || s.frame_kind() == Some(FrameKind::Handshake) { plain(s) } else { Some(n("listener f2 m9 s1")) }
    });
    assert!(sent.iter().filter(|x| x.1 == "full" || x.1 == "partial").all(|x| x.2 == 4));
    assert_eq!(got, vec![0; 1000]);
}

#[test]
fn repeat_request_and_losses() {
    let mut rng = Rng(4);
    let data = rng.bytes(1000);
    let mut k = 0;
    let (_, got, sent) = run_sm(caller(data.clone()), |s, _| {
        if s.is_control() || s.frame_kind() == Some(FrameKind::Handshake) {
            return plain(s);
        }
        k += 1;
        Some(n(if k == 2 { "listener f2 m2 s1" } else { "listener f2 m14 s4" }))
    });
    let fr: Vec<_> = sent.iter().filter(|x| x.1 == "full" || x.1 == "partial").collect();
    assert_eq!(fr[1].3, fr[2].3);
    assert_eq!(fr[2].2, rules::repeat_level(4, 0, &[]));
    assert_eq!(got, data);

    let mut k = 0;
    let (sm, got, sent) = run_sm(caller(data.clone()), |s, _| {
        if s.is_control() || s.frame_kind() == Some(FrameKind::Handshake) {
            return plain(s);
        }
        k += 1;
        if k == 2 || k == 3 { None } else { Some(n("listener f2 m14 s4")) }
    });
    let fr: Vec<_> = sent.iter().filter(|x| x.1 == "full" || x.1 == "partial").collect();
    assert!(fr[1].3 == fr[2].3 && fr[2].3 == fr[3].3);
    assert_eq!([fr[1].2, fr[2].2, fr[3].2], [4, 2, 1]);
    assert_eq!(got, data);
    assert_eq!(sm.state, CallerState::Done);

    let (sm, _, sent) = run_sm(caller(data.clone()), |_, _| None);
    assert_eq!(sm.state, CallerState::Failed);
    assert_eq!(sent.len(), 15);
    assert_eq!(sent[0].1, "request");
    assert_eq!(sent[1].1, "caller f0 m26");

    let (sm, _, sent) = run_sm(caller(data), |s, _| if s.is_control() { plain(s) } else { None });
    let nhs = sent.iter().filter(|x| x.1 == "handshake").count();
    let npoll = sent.iter().filter(|x| x.1 == "caller f0 m12" || x.1 == "caller f0 m13").count();
    assert_eq!(sm.state, CallerState::Failed);
    assert!(nhs >= 4 && npoll + 1 >= nhs);
}

#[test]
fn hand_back_with_nothing_to_send() {
    let sizes: BTreeMap<i32, usize> = (1..17).map(|l| (l, 40)).collect();
    let mut sm = CallerSM::new(Vec::new(), sizes);
    sm.hold_open = true;
    sm.level = 6;
    sm.go(CallerState::IdleAck);
    let a = sm.next().unwrap().name();
    sm.reply_action(None);
    assert_eq!(a, "caller f2 m50 s4");
    assert_eq!(sm.state, CallerState::Idle);
}

/// The host writes while the caller's partial frame is out and the listener answers it m49: the
/// frame is taken, the turn ends (m14), and the late bytes go after the listener has had the
/// channel (its m50, the caller's m49, its m14), never as a frame straight after its m49.
#[test]
fn late_write_after_m49_goes_next_turn() {
    let sizes: BTreeMap<i32, usize> = (1..17).map(|l| (l, 40)).collect();
    let mut sm = CallerSM::new(b"message".to_vec(), sizes);
    sm.hold_open = true;
    sm.max_level = 16;
    sm.level = 5;
    sm.go(CallerState::Data);
    let f = sm.next().unwrap();
    assert_eq!(f.frame_kind(), Some(FrameKind::Partial));
    sm.payload.extend_from_slice(&[0x04, 0x46]);
    sm.reply_action(Some(n("listener f2 m49 s4")));
    assert_eq!(sm.pos, 7);
    assert_eq!(sm.state, CallerState::HandOver);
    let mut seq = Vec::new();
    for r in ["listener f2 m50 s4", "listener f2 m14 s4", "listener f2 m49 s4"] {
        let s = sm.next().unwrap();
        seq.push((s.name(), s.payload.clone()));
        sm.reply_action(Some(n(r)));
    }
    assert_eq!(seq[0].0, "caller f2 m14 s4", "{seq:?}");
    assert_eq!(seq[1].0, "caller f2 m49 s4");
    assert_eq!(seq[2], ("partial".to_string(), vec![0x04, 0x46]));
    assert_eq!(sm.pos, 9);
    assert_eq!(sm.state, CallerState::HandOver);

    // the same answer with nothing more written: the turn ends as before
    let sizes: BTreeMap<i32, usize> = (1..17).map(|l| (l, 40)).collect();
    let mut sm = CallerSM::new(b"message".to_vec(), sizes);
    sm.hold_open = true;
    sm.max_level = 16;
    sm.level = 5;
    sm.go(CallerState::Data);
    sm.next().unwrap();
    sm.reply_action(Some(n("listener f2 m49 s4")));
    assert_eq!(sm.state, CallerState::HandOver);
}

/// A listener's toggle rules (and pairs when `pairs`) against the caller under test over a
/// lossy channel: the bytes it takes are a prefix of the caller's, all of them when the link
/// is done.
fn lossy_link(seed: u64, len: usize, pairs: bool) -> (bool, usize) {
    let mut rng = Rng(seed);
    let data = rng.bytes(len);
    let mut toggle = 12u8;
    let mut last: Option<String> = None;
    let mut got: Vec<u8> = Vec::new();
    let mut ended = false;
    let mut held: Option<(Vec<u8>, usize)> = None;
    let mut parts = 0;
    let mut sm = caller(data.clone());
    if pairs {
        sm.max_level = 9;
    }
    let deliver = |b: &[u8], got: &mut Vec<u8>, held: &mut Option<(Vec<u8>, usize)>| {
        let mut b = b.to_vec();
        if let Some((h, need)) = held.take() {
            if b.len() >= need {
                got.extend_from_slice(&b[..need]);
                got.extend_from_slice(&h);
                b = b[need..].to_vec();
            } else {
                *held = Some((h, need - b.len()));
            }
        }
        got.extend_from_slice(&b);
    };
    for _ in 0..3000 {
        let Some(s) = sm.next() else { break };
        if s.control_name() == Some(n("caller f0 m46")) {
            break;
        }
        let nm = s.name();
        let lose = if pairs { 0.2 } else { 0.25 };
        let answer = |ans: &str, rng: &mut Rng, toggle: &mut u8, last: &mut Option<String>| -> Option<Name> {
            *toggle = 25 - *toggle;
            *last = Some(ans.to_string());
            if rng.random() < lose { None } else { Some(n(ans)) }
        };
        let r: Option<Name> = if s.is_control() && conn(&nm).is_some() {
            if nm == "caller f0 m49" {
                toggle = 12;
            }
            conn(&nm).map(n)
        } else if let Some(m) = s.control_name().and_then(|c| c.msg()).filter(|m| *m == 12 || *m == 13) {
            if pairs && rng.random() < 0.15 {
                None
            } else if ended {
                if rng.random() < lose { None } else { last.as_deref().map(n) }
            } else if m == toggle {
                answer("listener f1 m19", &mut rng, &mut toggle, &mut last)
            } else {
                let a = last.as_deref().map(|l| n(l).with_family(if pairs { 0 } else { n(l).fam().unwrap() }));
                if rng.random() < lose { None } else { a }
            }
        } else if s.is_control() {
            None
        } else if s.frame_kind() == Some(FrameKind::Handshake) {
            Some(n("listener f2 m49 s4"))
        } else if let Some(sec) = s.second.as_deref().filter(|_| pairs) {
            let fate = |rng: &mut Rng| {
                let r = rng.random();
                if r < 0.12 { 0 } else if r < 0.2 { 1 } else { 2 }
            };
            let (a, b) = (fate(&mut rng), fate(&mut rng));
            let rate = if s.level < 9 { "listener f2 m7 s1" } else { "listener f2 m1 s1" };
            if a == 2 && b == 2 {
                deliver(&s.payload, &mut got, &mut held);
                deliver(&sec.payload, &mut got, &mut held);
                answer(rate, &mut rng, &mut toggle, &mut last)
            } else if a == 2 {
                deliver(&s.payload, &mut got, &mut held);
                parts += 1;
                answer("listener f2 m11 s1", &mut rng, &mut toggle, &mut last)
            } else if b == 2 && a == 0 && held.is_none() {
                held = Some((sec.payload.clone(), s.payload.len()));
                parts += 1;
                answer("listener f2 m10 s1", &mut rng, &mut toggle, &mut last)
            } else if a == 0 && b == 0 {
                None
            } else {
                answer("listener f2 m2 s1", &mut rng, &mut toggle, &mut last)
            }
        } else if pairs {
            let r = rng.random();
            if r < 0.12 {
                None
            } else if r < 0.2 {
                answer("listener f2 m2 s1", &mut rng, &mut toggle, &mut last)
            } else {
                deliver(&s.payload, &mut got, &mut held);
                if s.frame_kind() != Some(FrameKind::Full) {
                    ended = got.len() >= data.len();
                }
                let a = if ended { "listener f2 m49 s4" } else if s.level < 9 { "listener f2 m7 s1" } else { "listener f2 m1 s1" };
                answer(a, &mut rng, &mut toggle, &mut last)
            }
        } else if rng.random() < 0.25 {
            None
        } else {
            got.extend_from_slice(&s.payload);
            if s.frame_kind() == Some(FrameKind::Full) {
                answer("listener f2 m1 s1", &mut rng, &mut toggle, &mut last)
            } else {
                ended = true;
                // (the answer after the turn's end is repeated as it is)
                answer("listener f2 m49 s4", &mut rng, &mut toggle, &mut last)
            }
        };
        sm.reply_action(r);
    }
    let ok = data.starts_with(&got) && (sm.state != CallerState::Done || got == data);
    (ok, parts)
}

#[test]
fn poll_toggle_lossy_links() {
    let bad: Vec<u64> = (0..40).filter(|&s| !lossy_link(1000 + s, 1500, false).0).collect();
    assert!(bad.is_empty(), "seeds {bad:?}");
}

#[test]
fn poll_toggle_lossy_links_with_pairs() {
    let mut parts = 0;
    let mut bad = vec![];
    for s in 0..40 {
        let (ok, p) = lossy_link(2000 + s, 12000, true);
        parts += p;
        if !ok {
            bad.push(s);
        }
    }
    assert!(bad.is_empty() && parts > 0, "seeds {bad:?}, parts {parts}");
}

const VR4_EXCHANGE: &str = concat!(
    "F:8 F:7*2 F:6 F:1 F:7*2 F:2 F:1*6 P:7 F:1 F:-:0 13:1 F:6 F:1 F:-:0 12:19 F:8 F:6 F:7 F:6 F:7 ",
    "F:1 F:6*2 F:7*2 F:1*3 F:6 F:1 F:7 F:1*6 P:1*2 P:6 F:7 F:1*6 P:1*5 P:7 F:6 F:1*4 F:7 F:2 F:6 ",
    "F:1*2 F:7 F:1 F:6 F:1 F:7 F:1*6 P:1 F:11 12:19 F:-:0 13:19 F:-:0 12:19 F:-:0 13:19 F:9 F:8 ",
    "F:7 F:1*2 F:6 F:7 F:1*5 F:7 F:1 F:6 F:1*2 F:7*2 F:2 F:6 F:1*4 F:6*2 F:7*2 F:1 F:7*2 F:-:0 ",
    "12:19 F:1*2 F:6 F:7 F:1 F:6 F:7 F:1*6 P:1*2 F:11 13:19 F:-:0 12:19 F:-:0 13:19 F:-:0 12:19 ",
    "F:9 F:5 F:7*2 F:1*6 P:7 F:-:0 13:7 F:-:0 12:19 F:-:0 13:19 F:-:0 12:19 F:-:0 13:19 F:-:0 ",
    "12:19 F:7 F:9 F:8 F:1*6 P:1 P:6 F:7 F:1*4 F:6 F:7 F:-:1 13:1 F:1*5 P:6 F:7 F:1*6 P:7 F:6 ",
    "F:1*3 F:7 F:1*2 F:2 F:1*5 F:6 F:1 F:6 F:7*2 F:1*2 F:6 F:7*2 F:-:0 13:19 F:7 F:1 F:7 F:1*3 ",
    "F:7*2 F:2 F:6 F:1*3 F:6*3 F:7 F:5 F:1*6 P:1*2 P:7 F:2 F:1*4 F:6 F:7 F:1*6 P:6 F:7 F:1*6 P:1 ",
    "P:5 F:2*2 F:1 F:6 F:7 F:1*5 F:7 F:6 F:1*6 P:-:1 12:7 F:2 F:1*6 P:1*9 P:7 F:6 F:1 F:6 F:7*2 ",
    "F:6 F:1*6 P:7 F:6 F:1*6 P:1 P:6 F:7*2 F:6 F:1*6 P:1*4 P:7 F:6 F:1*2 F:7 F:2 F:7 F:6 F:1*6 ",
    "P:7 F:6 F:1*4 F:6 F:7 F:1*6 P:7 F:6 F:1*2 F:-:1 12:1f F:1 F:7 F:6 F:7 F:1 F:6 F:1*3 F:7 ",
    "F:1*2 F:2 F:7 F:-:0 13:7 F:-:0 12:19 F:-:0 13:19 F:-:0 12:19 F:-:0 13:- 13:19 F:-:0 12:19 ",
    "F:7 F:-:1 12:5 F:5 F:1 F:7 F:1 F:7 F:6 F:7 F:1 F:6 F:7*2 F:1*6 P:1*2 P:6 F:7 F:1 F:7 F:6 ",
    "F:1*3 F:7*2 F:2*2 F:1*3 F:2 F:7*2 F:1 F:6 F:7 F:6*2 F:1 F:5 F:1*3 F:2 F:7 F:1*2 F:6*2 F:7*2 ",
    "F:1 F:7 F:1*6 P:1*3 P:-:1 13:1f P:1*6 P:7 F:2 F:1*5 F:6 F:7 F:1*5 F:7 F:6 F:1*6 P:1*8 P:6 ",
    "F:7*2 F:6 F:1*6 P:1*4 P:7 F:6 F:1*2 F:6 F:7 F:1 F:7 F:6 F:7 F:-:0 12:19 F:7*2 F:1*6 P:6 F:6 ",
    "F:5 F:1*6 P:7 F:-:0 13:19 F:7*2 F:1 F:7 F:6 F:2 F:5 F:1 F:7 F:-:0 13:19 F:7*2 F:1*2 F:6 F:7 ",
    "F:1*6 P:1*10 F:10 13:19 F:-:0 12:19 F:-:0 13:19 F:-:0 12:19 F:9*2 F:1*4 F:7 F:6 F:7 F:-:0 ",
    "12:19 F:7*2 F:1 F:7 F:1*2 F:2 F:6*3 F:1 F:7 F:1*2 F:6 F:7*3 F:1*3 F:6 F:7*2 F:-:0 13:19 ",
    "F:7*2 F:1*2 F:6 F:7 F:6*2 F:7*2 F:1*3 F:7 F:1*2 F:6 F:1*5 F:7 F:6 F:1 F:7*2 F:-:0 13:19 F:7 ",
    "F:6*2 F:7 F:6 F:1 F:6 F:5 F:1*6 P:1*2 P:6 F:7*2 F:1 F:6*2 F:7 F:1*2 F:7 F:2 F:1*3 F:-:1 ",
    "13:1f F:1*2 P:1*3 P:6 F:7 F:1*5 F:7 F:6 F:1*2 F:6 "
);

/// Replay an exchange against the listener's toggle rule: (fitting polls, polls answered).
fn toggle_fit(tokens: &[String], pair_flips: u32) -> (usize, usize) {
    let (mut t, mut fit, mut nn) = (12u8, 0, 0);
    for tok in tokens {
        let p: Vec<&str> = tok.split(':').collect();
        if p[0] == "F" || p[0] == "P" {
            if p[1] != "-" || p.get(2) == Some(&"1") {
                t = 25 - t;
                if p[0] == "P" && pair_flips == 2 && p[1] != "10" && p[1] != "11" {
                    t = 25 - t;
                }
            }
            continue;
        }
        if p[1] == "-" {
            continue;
        }
        nn += 1;
        if p[1].ends_with('f') {
            fit += 1;
            continue;
        }
        if (p[1] == "19") == (p[0].parse::<u8>().unwrap() == t) {
            fit += 1;
        }
        if p[1] == "19" {
            t = 25 - t;
        }
    }
    (fit, nn)
}

#[test]
fn toggle_replay() {
    let mut toks = Vec::new();
    for tok in VR4_EXCHANGE.split_whitespace() {
        let (name, k) = tok.split_once('*').unwrap_or((tok, "1"));
        for _ in 0..k.parse::<usize>().unwrap() {
            toks.push(name.to_string());
        }
    }
    let (fit, nn) = toggle_fit(&toks, 1);
    let (fit2, _) = toggle_fit(&toks, 2);
    assert_eq!((fit, nn), (40, 40));
    assert!(fit2 < 40);
}

fn pair_replies(seq: &mut std::vec::IntoIter<Option<&'static str>>, s: &Send) -> Option<Name> {
    if let Some(c) = s.control_name().map(|c| c.to_string()).and_then(|c| conn(&c)) {
        return Some(n(c));
    }
    if s.frame_kind() == Some(FrameKind::Handshake) {
        return Some(n("listener f2 m49 s4"));
    }
    match seq.next() {
        Some(r) => r.map(n),
        None => Some(n("listener f2 m1 s1")),
    }
}

#[test]
fn pairs_after_six_holds() {
    let data = Rng(9).bytes(6000);
    let mut sm = caller(data.clone());
    sm.max_level = 9;
    let mut seq = vec![Some("listener f2 m9 s1"), Some("listener f2 m7 s1")].into_iter();
    let mut got = Vec::new();
    let mut kinds = Vec::new();
    for _ in 0..200 {
        let Some(s) = sm.next() else { break };
        if s.control_name() == Some(n("caller f0 m46")) {
            break;
        }
        kinds.push((s.is_frame(), s.level, s.second.is_some()));
        let before = sm.pos;
        let r = pair_replies(&mut seq, &s);
        sm.reply_action(r);
        if sm.pos > before {
            got.extend_from_slice(&s.payload);
            if let Some(sec) = &s.second {
                got.extend_from_slice(&sec.payload);
            }
        }
    }
    let frames: Vec<_> = kinds.iter().filter(|k| k.0).skip(1).collect();
    let singles9 = frames.iter().take_while(|k| !k.2).filter(|k| k.1 == 9).count();
    assert_eq!(singles9, 6);
    assert!(frames.iter().any(|k| k.2));
    assert_eq!(got, data);
}

#[test]
fn pairs_at_every_level() {
    for (start, top) in [(4, 4), (10, 10), (14, 14)] {
        let data = Rng(11).bytes(30000);
        let mut sm = CallerSM::new(data.clone(), sizes());
        sm.level = start;
        sm.max_level = top;
        sm.state = CallerState::Data;
        let mut seq = Vec::<Option<&'static str>>::new().into_iter();
        let mut got = Vec::new();
        let mut kinds = Vec::new();
        for _ in 0..60 {
            let Some(s) = sm.next() else { break };
            if s.is_control() {
                break;
            }
            kinds.push((s.level, s.second.is_some(), (s.control >> 2) & 7));
            let before = sm.pos;
            let r = pair_replies(&mut seq, &s);
            sm.reply_action(r);
            if sm.pos > before {
                got.extend_from_slice(&s.payload);
                if let Some(sec) = &s.second {
                    got.extend_from_slice(&sec.payload);
                }
            }
        }
        // six single frames held (none says one frame is left), then pairs
        let singles = kinds.iter().take_while(|k| !k.1).count();
        assert_eq!(singles, 6, "L{start}: {kinds:?}");
        assert!(kinds[..6].iter().all(|k| k.2 > 2), "L{start}: {kinds:?}");
        assert!(kinds[6..].iter().take(5).all(|k| k.1), "L{start}");
        assert_eq!(&got[..], &data[..got.len()]);
    }
    // TEXT keeps the run below six (no pairs)
    let mut sm = CallerSM::new(b"x".repeat(9000), sizes());
    sm.compression = Compression::Text;
    sm.level = 10;
    sm.max_level = 10;
    sm.state = CallerState::Data;
    let mut seq = Vec::<Option<&'static str>>::new().into_iter();
    for _ in 0..12 {
        let Some(s) = sm.next() else { break };
        assert!(s.second.is_none());
        let r = pair_replies(&mut seq, &s);
        sm.reply_action(r);
    }
}

#[test]
fn reply_family_bits() {
    let mut sm = CallerSM::new(Rng(5).bytes(3000), sizes());
    sm.state = CallerState::Data;
    sm.max_level = 16;
    for (fam, ctl) in [(2u8, 0x80u8), (1, 0x40), (0, 0x00)] {
        sm.reply_family = fam;
        sm.current = None;
        let s = sm.next().unwrap();
        assert_eq!(s.control & 0xc0, ctl);
        let b = sm.body(&s, "N0CALL", Compression::Off).unwrap();
        assert_eq!(b[b.len() - 1] & 0xc0, ctl);
        // the answer in the family asked is the frame's ack
        let lv = sm.level;
        let pos = sm.pos;
        let ack = if fam == 2 { n("listener f2 m7 s1") } else { Name::listener(fam, 7) };
        assert_eq!(sm.reply_action(Some(ack)).as_str(), "ack");
        assert!(sm.pos > pos);
        assert_eq!(sm.level, lv + 1);
    }
    // an f1 rate answer to a frame that asked f2 is not its ack
    sm.reply_family = 2;
    sm.current = None;
    let _ = sm.next().unwrap();
    assert_eq!(sm.reply_action(Some(Name::listener(1, 7))).as_str(), "poll");
    // the partial frames' trailer carries the family too
    let mut sm = CallerSM::new(vec![1; 20], sizes());
    sm.state = CallerState::Data;
    sm.reply_family = 1;
    let s = sm.next().unwrap();
    assert_eq!(s.frame_kind(), Some(FrameKind::Partial));
    let b = sm.body(&s, "N0CALL", Compression::Off).unwrap();
    assert_eq!(b[b.len() - 1], 0x42);
}

#[test]
fn listener_answers_in_the_family_asked() {
    for (ctl, want) in [(0x99u8, "listener f2 m7 s1"), (0x59, "listener f1 m7"), (0x19, "listener f0 m7")] {
        let mut sm = listener_at(9);
        sm.rate = Some(verityrf_modem::listen_sm::RatePolicy::new(2300, true));
        let a = sm.heard_frame(Some(&fr(vec![1; 20], 9, ctl, true)), Some(10.0));
        assert_eq!(a.map(|a| a.to_string()).as_deref(), Some(want));
    }
    let mut sm = listener_at(9);
    let mut f = fr(vec![1; 20], 9, 0x42, true);
    f.partial = true;
    assert_eq!(sm.heard_frame(Some(&f), Some(10.0)).map(|a| a.to_string()).as_deref(), Some("listener f1 m49"));
}

#[test]
fn setup_level_from_the_ack_reading() {
    let th = levels::thresholds(2300);
    for (snr, comp, reg, want) in [
        (None, Compression::Off, true, 6),
        (Some(20.0), Compression::Off, true, 6),
        (Some(20.0), Compression::Text, true, 5),
        (Some(20.0), Compression::Off, false, 4),
        (Some(-30.0), Compression::Off, true, 1),
    ] {
        let mut sm = caller(vec![b'x'; 100]);
        sm.bw = Some(2300);
        sm.compression = comp;
        sm.registered = reg;
        sm.setup_snr = snr;
        assert_eq!(sm.setup_level(), want, "{snr:?} {comp:?} {reg}");
    }
    // in between: the highest level whose threshold the reading clears by more than 3 dB
    for l in 2..=6 {
        let mut sm = caller(vec![b'x'; 100]);
        sm.bw = Some(2300);
        sm.setup_snr = Some(th[l as usize] + 3.05);
        assert_eq!(sm.setup_level(), l, "L{l}");
        sm.state = CallerState::SetupAnnounce;
        assert!(sm.build().name().ends_with(&format!(" m{}", 50 + l)));
    }
}

fn fr(body: Vec<u8>, level: i32, ctl: u8, ok: bool) -> RxFrame {
    let mut data = body.clone();
    data.extend([ctl, 0, 0]);
    RxFrame { level, crc_ok: ok, partial: false, payload: body, data, extra: None, compressed: false }
}

fn listener_at(level: i32) -> ListenerSM {
    let mut sm = ListenerSM::new("N0CALL");
    sm.registered = true;
    sm.set_state(ListenerState::Data);
    sm.level = Some(level);
    sm
}

fn delivered(sm: &mut ListenerSM) -> Vec<u8> {
    sm.take_events()
        .into_iter()
        .filter_map(|e| if let LinkEvent::Data(d) = e { Some(d) } else { None })
        .flatten()
        .collect()
}

#[test]
fn polled_hold_counts_for_pairs() {
    let data = Rng(9).bytes(9000);
    let mut sm = caller(data);
    sm.max_level = 9;
    let mut seq = vec![
        Some("listener f2 m9 s1"),
        Some("listener f2 m7 s1"),
        Some("listener f2 m1 s1"),
        Some("listener f2 m1 s1"),
        None,
        Some("listener f0 m1"),
    ]
    .into_iter();
    let mut kinds = Vec::new();
    for _ in 0..60 {
        let Some(s) = sm.next() else { break };
        if s.control_name() == Some(n("caller f0 m46")) {
            break;
        }
        kinds.push((s.is_frame(), s.level, s.second.is_some()));
        let r = pair_replies(&mut seq, &s);
        sm.reply_action(r);
    }
    let frames: Vec<_> = kinds.iter().filter(|k| k.0 && k.1 == 9).collect();
    assert_eq!(frames.iter().position(|k| k.2), Some(6));

    let mut lsm = listener_at(9);
    for i in 0..3u8 {
        lsm.heard_frame(Some(&fr(vec![i; 20], 9, 0x99, true)), Some(4.0));
    }
    let ans = lsm.heard_control(Some(n("caller f2 m12 s1")));
    for i in 3..6u8 {
        lsm.heard_frame(Some(&fr(vec![i; 20], 9, 0x99, true)), Some(4.0));
    }
    assert_eq!(ans, Some(n("listener f0 m1")));
    assert!(lsm.pair_mode());
}

#[test]
fn handshake_poll() {
    for (ans, want) in [("listener f1 m2", (true, Some(3))), ("listener f2 m49 s4", (false, None))] {
        let mut sm = caller(vec![b'x'; 300]);
        sm.max_level = 9;
        sm.next();
        sm.reply_action(Some(n("response")));
        let mut s = sm.next().unwrap();
        while s.is_control() {
            sm.reply_action(Some(n("listener f1 m18")));
            s = sm.next().unwrap();
        }
        assert_eq!((s.is_frame(), s.level), (true, 4));
        sm.reply_action(None);
        let poll = sm.next().unwrap();
        assert_eq!(poll.name(), "caller f0 m12");
        sm.reply_action(Some(n(ans)));
        let nx = sm.next().unwrap();
        assert_eq!((nx.is_frame(), if nx.is_frame() { Some(nx.level) } else { None }), want);
        assert!(ans.ends_with("m2") || sm.state == CallerState::SetupAnnounce);
    }
}

#[test]
fn listener_turn_candidates() {
    let mut sm = ListenerSM::new("N0CALL-1");
    sm.set_state(ListenerState::Data);
    sm.level = Some(16);
    sm.open_levels = true;
    sm.heard_control(Some(n("caller f2 m49 s4")));
    assert_eq!(sm.candidates, (1..17).collect::<Vec<_>>());
    sm.open_levels = false;
    sm.heard_control(Some(n("caller f2 m49 s4")));
    assert_eq!(sm.candidates, vec![16]);
}

#[test]
fn listener_pair_mode() {
    let mut sm = listener_at(9);
    let answers: Vec<_> = (0..6u8).map(|i| sm.heard_frame(Some(&fr(vec![i; 20], 9, 0x99, true)), Some(4.0))).collect();
    assert!(answers.iter().all(|a| *a == Some(ack_name(1))));
    assert!(sm.pair_mode());
    let a = sm.heard_pair(Some(&fr(vec![6; 20], 9, 0x99, true)), Some(&fr(vec![7; 20], 9, 0x99, true)), Some(4.0), false);
    assert_eq!(a, Some(ack_name(1)));
    let got = delivered(&mut sm);
    assert_eq!(&got[got.len() - 40..], &[vec![6u8; 20], vec![7u8; 20]].concat()[..]);
    let a = sm.heard_pair(None, Some(&fr(vec![8; 20], 9, 0x99, true)), Some(4.0), false);
    assert_eq!(a, Some(ack_name(10)));
    assert_eq!(sm.expected_level(), 7);
    assert!(!sm.pair_mode());
    assert!(delivered(&mut sm).is_empty());
    let mut sm2 = listener_at(9);
    for i in 0..5u8 {
        sm2.heard_frame(Some(&fr(vec![i; 20], 9, 0x99, true)), Some(4.0));
    }
    sm2.heard_frame(Some(&fr(vec![5; 20], 9, 0x89, true)), Some(4.0));
    assert!(!sm2.pair_mode());
}

#[test]
fn listener_toggle_and_m10_hold() {
    let mut sm = listener_at(9);
    let a1 = sm.heard_frame(Some(&fr(vec![1; 20], 9, 0x99, true)), Some(4.0)).unwrap();
    let p1 = sm.heard_control(Some(n("caller f2 m13 s1"))).unwrap();
    sm.heard_frame(Some(&fr(vec![2; 20], 9, 0x99, true)), Some(4.0));
    let p2 = sm.heard_control(Some(n("caller f2 m12 s1"))).unwrap();
    assert_eq!(p1.msg(), Some(19));
    assert_eq!(p2, a1.with_family(0));

    let mut sm = listener_at(9);
    for i in 0..6u8 {
        sm.heard_frame(Some(&fr(vec![i; 20], 9, 0x99, true)), Some(4.0));
    }
    let f1: Vec<u8> = (100..120).collect();
    let f2: Vec<u8> = (120..140).collect();
    sm.heard_pair(None, Some(&fr(f2.clone(), 9, 0x99, true)), Some(4.0), false);
    sm.take_events();
    sm.heard_frame(Some(&fr(f1[..12].to_vec(), 7, 0x99, true)), Some(4.0));
    let mut b = f1[12..].to_vec();
    b.extend(140..152);
    sm.heard_frame(Some(&fr(b, 7, 0x99, true)), Some(4.0));
    let got = delivered(&mut sm);
    let mut want = f1.clone();
    want.extend(&f2);
    want.extend(140..152);
    assert_eq!(got, want);
}

#[test]
fn listener_pair_duplicates() {
    let mut rng = Rng(17);
    let blocks: Vec<Vec<u8>> = (0..12).map(|_| rng.bytes(173)).collect();
    let lead_in = || {
        let mut sm = ListenerSM::new("N0CALL-1");
        sm.registered = true;
        sm.set_state(ListenerState::Data);
        sm.level = Some(6);
        let answers: Vec<_> = (0..6).map(|i| sm.heard_frame(Some(&fr(blocks[i].clone(), 6, 0x85, true)), Some(0.3))).collect();
        (sm, answers)
    };
    let cat = |parts: &[&[u8]]| parts.concat();

    let (mut sm, answers) = lead_in();
    assert!(answers.iter().all(|a| *a == Some(ack_name(1))));
    assert!(sm.pair_mode());
    let a8 = sm.heard_frame(Some(&fr(blocks[6].clone(), 6, 0x99, true)), Some(1.93));
    let a9 = sm.heard_frame(Some(&fr(vec![], 6, 0x99, false)), None);
    let lvl = sm.expected_level();
    let a10 = sm.heard_frame(Some(&fr(blocks[7][..132].to_vec(), 5, 0x99, true)), Some(-2.7));
    sm.heard_frame(Some(&fr(cat(&[&blocks[7][132..], &blocks[8][..91]]), 5, 0x99, true)), Some(-2.7));
    assert_eq!(a8, None);
    assert_eq!(a9, Some(n("listener f2 m11 s1")));
    assert_eq!(lvl, 5);
    assert!(a10.is_some());
    assert_eq!(delivered(&mut sm), cat(&[&blocks[..8].concat(), &blocks[8][..91]]));

    let (mut sm, _) = lead_in();
    sm.heard_frame(Some(&fr(blocks[6].clone(), 6, 0x99, true)), Some(1.93));
    sm.heard_frame(None, None);
    let t = sm.toggle;
    let p = sm.heard_control(Some(Name::poll(verityrf_modem::name::TWO_TONE, t))).unwrap();
    sm.heard_frame(Some(&fr(blocks[6][..132].to_vec(), 5, 0x99, true)), Some(0.0));
    sm.heard_frame(Some(&fr(cat(&[&blocks[6][132..], &blocks[7][..91]]), 5, 0x99, true)), Some(0.0));
    sm.heard_frame(Some(&fr(cat(&[&blocks[7][91..], &blocks[8][..50]]), 5, 0x99, true)), Some(0.0));
    assert_eq!(p.msg(), Some(19));
    assert_eq!(delivered(&mut sm), cat(&[&blocks[..8].concat(), &blocks[8][..50]]));

    let (mut sm, _) = lead_in();
    sm.run = 0;
    let a8 = sm.heard_frame(Some(&fr(blocks[6].clone(), 6, 0x99, true)), Some(1.93));
    let back = sm.answer_unheard();
    let a9 = sm.heard_frame(Some(&fr(vec![], 7, 0x99, false)), None);
    sm.heard_frame(Some(&fr(blocks[7][..132].to_vec(), 5, 0x99, true)), Some(-2.7));
    assert!(a8.is_some() && back);
    assert_eq!(a9, Some(n("listener f2 m11 s1")));
    assert_eq!(delivered(&mut sm), cat(&[&blocks[..7].concat(), &blocks[7][..132]]));

    let (mut sm, _) = lead_in();
    let a = sm.heard_pair(Some(&fr(blocks[6].clone(), 6, 0x99, true)), None, Some(1.0), true);
    assert_eq!(a, Some(n("listener f2 m11 s1")));

    let (mut sm, _) = lead_in();
    sm.pair_answers = false;
    let a = sm.heard_pair(Some(&fr(blocks[6].clone(), 6, 0x99, true)), Some(&fr(vec![], 6, 0x99, false)), Some(1.0), false);
    sm.heard_frame(Some(&fr(blocks[6][..132].to_vec(), 5, 0x99, true)), Some(0.0));
    sm.heard_frame(Some(&fr(cat(&[&blocks[6][132..], &blocks[7]]), 5, 0x99, true)), Some(0.0));
    assert_eq!(a, Some(ack_name(2)));
    assert_eq!(delivered(&mut sm), blocks[..8].concat());
}

fn chat_listener(s: &Send) -> Option<Name> {
    let nm = s.name();
    match nm.as_str() {
        "request" => return Some(n("response")),
        "caller f0 m26" => return Some(n("listener f1 m18")),
        "handshake" => return Some(n("listener f2 m50 s4")),
        _ => {}
    }
    if s.is_control() {
        if nm.ends_with(" m49") || nm.contains(" m49 ") {
            return Some(n("listener f2 m14 s4"));
        }
        return None;
    }
    Some(n(if nm == "partial" || nm == "eod" { "listener f2 m50 s4" } else { "listener f2 m1 s1" }))
}

#[test]
fn chat_links() {
    let mut sm = caller(vec![]);
    sm.hold_open = true;
    let mut seq = vec![];
    for _ in 0..6 {
        let Some(s) = sm.next() else { break };
        seq.push(s.name());
        sm.reply_action(chat_listener(&s));
    }
    assert!(sm.chat && sm.state == CallerState::Idle);
    assert_eq!(seq.last().unwrap(), "caller f1 m21");
    assert!(!seq.iter().any(|x| x.contains(" m5")));

    sm.payload.extend(0..60u8);
    sm.more_data();
    let mut seq = vec![];
    for _ in 0..10 {
        let Some(s) = sm.next() else { break };
        seq.push(s.name());
        sm.reply_action(chat_listener(&s));
    }
    assert_eq!(seq[0], "caller f1 m49");
    assert!(seq.last().unwrap().ends_with("m21"));
    assert!(sm.state == CallerState::Idle && sm.pos == 60);

    sm.payload.extend(0..5u8);
    sm.more_data();
    let first = sm.next().unwrap().name();
    sm.reply_action(None);
    let again = sm.next().unwrap().name();
    assert_eq!((first.as_str(), again.as_str()), ("caller f1 m49", "caller f0 m49"));

    sm.rest.family0 = true;
    let a = (sm.chat_ctl(21), sm.chat_ctl(14));
    sm.new_turn();
    assert_eq!(a, (n("caller f0 m21"), n("caller f0 m14")));
    assert_ne!(sm.chat_ctl(21).fam(), Some(0));

    let mut sm2 = caller((0..100u8).collect());
    sm2.hold_open = true;
    let (mut sm, got, sent) = run_sm(sm2, |s, _| chat_listener(s));
    assert_eq!(sent[2].1, "caller f1 m49");
    assert_eq!(got, (0..100u8).collect::<Vec<_>>());
    assert_eq!(sm.state, CallerState::Idle);

    sm.rest.ping_owed = true;
    sm.go(CallerState::ChatPing);
    let a = sm.next().unwrap().name();
    sm.reply_action(Some(n("listener f0 m21")));
    let st1 = sm.state;
    sm.go(CallerState::ChatPing);
    sm.next();
    sm.reply_action(Some(n("listener f1 m49")));
    let b = sm.next().unwrap().name();
    assert_eq!(a, "caller f2 m50 s4");
    assert_eq!(st1, CallerState::Idle);
    assert_eq!(sm.state, CallerState::ChatGrant);
    assert!(b.contains(" m14") && sm.rest.ping_owed);

    sm.go(CallerState::Idle);
    sm.heard_family = Some(1);
    let a = sm.chat_ctl(49);
    sm.heard_family = Some(2);
    assert_eq!((a, sm.chat_ctl(49)), (n("caller f2 m49 s4"), n("caller f1 m49")));

    sm.go(CallerState::Idle);
    sm.disconnect();
    let mut seq = vec![];
    for _ in 0..4 {
        let Some(s) = sm.next() else { break };
        seq.push(s.name());
        if seq.last().unwrap() == "caller f0 m46" {
            break;
        }
        sm.reply_action(chat_listener(&s));
    }
    assert_eq!(seq, vec!["caller f1 m49", "caller f0 m46"]);

    sm.go(CallerState::ChatNothingQueued);
    sm.rest.family0 = true;
    sm.disconnect();
    let a = sm.next().unwrap().name();
    sm.reply_action(None);
    let b = sm.next().unwrap().name();
    assert_eq!((a.as_str(), b.as_str()), ("caller f0 m21", "caller f0 m49"));
    assert_eq!(sm.state, CallerState::Resume);
}

#[test]
fn listener_chat() {
    let mut sm = ListenerSM::new("N0CALL");
    sm.registered = true;
    sm.chat = true;
    sm.set_state(ListenerState::SetupAnnounce);
    sm.heard_control(Some(n("caller f1 m54")));
    let b = sm.heard_control(Some(n("caller f1 m21")));
    assert!(b.is_none() && sm.state() == ListenerState::Data);
    sm.set_state(ListenerState::SetupAnnounce);
    let a = sm.heard_control(Some(n("caller f1 m49")));
    assert_eq!(a, Some(ack_name(14)));
    assert!(sm.state() == ListenerState::Data && sm.candidates.len() > 1);
    let body: Vec<u8> = (0..20).collect();
    let mut data = body.clone();
    data.extend([0x14, 0x20, 6, 0x83, 0, 0]);
    let f = RxFrame { level: 4, crc_ok: true, partial: true, payload: body, data, extra: Some(6), compressed: false };
    assert_eq!(sm.heard_frame(Some(&f), Some(10.0)), Some(ack_name(50)));
    let mut sm3 = ListenerSM::new("N0CALL");
    sm3.chat = true;
    assert_eq!(sm3.heard_control(Some(Name::Request)), Some(n("listener f1 m18")));
    assert_eq!(sm3.state(), ListenerState::Linking);
    let mut sm2 = ListenerSM::new("N0CALL");
    assert_eq!(sm2.heard_control(Some(Name::Request)), Some(Name::Response));
    sm2.set_state(ListenerState::Data);
    assert_eq!(sm2.heard_frame(Some(&f), Some(10.0)), Some(ack_name(49)));
    assert_eq!(sm2.heard_control(Some(n("caller f2 m21 s4"))), None);
}

#[test]
fn setup_levels() {
    for m in [51u8, 52, 54, 56, 57] {
        let mut sm = ListenerSM::new("N0CALL");
        sm.set_state(ListenerState::SetupAnnounce);
        sm.peer_expect = Some(6);
        let a = sm.heard_control(Some(Name::caller(1, m)));
        let b = sm.heard_control(Some(Name::caller(0, m)));
        assert_eq!((a, b), (Some(ack_name(49)), Some(ack_name(50))));
        assert_eq!(sm.peer_expect, Some(m as i32 - 50));
    }
    for (bw, c, reg, want) in [
        (2300, Compression::Off, true, 56),
        (2300, Compression::Text, true, 55),
        (2300, Compression::Files, true, 56),
        (500, Compression::Off, true, 57),
        (2750, Compression::Off, true, 56),
        (2300, Compression::Off, false, 54),
    ] {
        let mut sm = caller(vec![b'x'; 100]);
        sm.registered = reg;
        sm.compression = c;
        sm.bw = Some(bw);
        sm.state = CallerState::SetupAnnounce;
        let n1 = sm.build().name();
        sm.state = CallerState::SetupConfirm;
        let n2 = sm.build().name();
        assert!(n1.ends_with(&format!(" m{want}")), "{n1}");
        assert_eq!(n2, format!("caller f0 m{want}"));
    }
}

#[test]
fn empty_setup() {
    for claim in [true, false] {
        let mut sm = caller(vec![]);
        sm.hold_open = true;
        let mut seq = vec![];
        for _ in 0..12 {
            let Some(s) = sm.next() else { break };
            seq.push(s.name());
            if s.name() == "caller f0 m14" {
                break;
            }
            let mut r = conn(&s.name()).filter(|_| s.name() != "caller f0 m49").map(n);
            if s.frame_kind() == Some(FrameKind::Handshake) {
                r = Some(n("listener f2 m49 s4"));
            }
            if s.name() == "caller f0 m21" {
                r = if claim { Some(n("listener f2 m49 s4")) } else { None };
            }
            sm.reply_action(r);
        }
        let want = if claim { "caller f0 m14" } else { "caller f0 m21" };
        assert!(!seq.iter().any(|x| x == "caller f0 m49"));
        assert_eq!(seq.last().unwrap(), want);
        assert!(claim || sm.state == CallerState::Idle);
    }
    let mut sm = caller((0..50u8).collect());
    sm.hold_open = true;
    let (_, got, sent) = run_sm(sm, |s, _| if s.is_control() { conn(&s.name()).map(n) } else { Some(n("listener f2 m49 s4")) });
    assert!(sent.iter().any(|x| x.1 == "caller f0 m49"));
    assert_eq!(got, (0..50u8).collect::<Vec<_>>());
}

/// B2F turn rules: the host-write tests a station applies to each write.
#[test]
fn b2f_host_writes() {
    for (w, fs, fq) in [
        (&b"FQ\r"[..], false, true), (b"FQ\n", false, false), (b"FQ\r\n", false, false),
        (b"fq\r", false, false), (b"FQ", false, false), (b" FQ\r", false, false),
        (b"FF\rFQ\r", false, false), (b"FS Y\r", true, false), (b"FS YYN\r", true, false),
        (b"FS +=-\r", true, false), (b"FS \r", false, false), (b"FSY\r", false, false),
        (b"fs Y\r", false, false), (b"FS Y\r\n", false, false), (b"FS Y\rFF\r", true, false),
        (b";PQ: 12345678\rFS Y\r", false, false), (b"FS Y\r\x00\x01", false, false),
    ] {
        assert_eq!(rules::is_fs_line(w), fs, "{w:?}");
        assert_eq!(rules::is_fq_line(w), fq, "{w:?}");
    }
    assert!(rules::is_prompt_write(b"CMS >\r"));
    assert!(rules::is_prompt_write(b"[App-SID$]\rN0CALL de N0CALL >\r"));
    assert!(!rules::is_prompt_write(b"de >\r"));
    assert!(!rules::is_prompt_write(b"CMS >\r\n"));
    assert!(!rules::is_prompt_write(b"[App-SID$]\r"));
}

/// The first-frame field minimum after a full first frame or the hold's end, per mode and
/// compression.
#[test]
fn b2f_hint_table_minimum() {
    let want: [(u32, Compression, &[u8]); 6] = [
        (500, Compression::Off, &[6, 6, 6, 5, 3, 0, 0, 0, 0, 0, 0, 0, 0]),
        (500, Compression::Text, &[6, 6, 5, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
        (2300, Compression::Off, &[6, 6, 4, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
        (2300, Compression::Text, &[6, 5, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
        (2750, Compression::Off, &[6, 6, 4, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
        (2750, Compression::Text, &[6, 5, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
    ];
    for (bw, comp, t) in want {
        let got: Vec<u8> = (1..=t.len() as i32).map(|l| rules::hint_table_minimum(bw, comp, l)).collect();
        assert_eq!(got, t, "{bw} {comp:?}");
    }
}

/// The go-ahead's small-queue hold: the bytes fit one frame above the turn cap (TEXT: at the
/// cap), once per queue length.
#[test]
fn b2f_small_queue_hold() {
    let p14 = levels::level(2300, 14).unwrap().size - 1;
    assert!(rules::small_queue_hold(2300, Compression::Text, 14, 300, 0));
    assert!(!rules::small_queue_hold(2300, Compression::Text, 14, 300, 300));
    assert!(rules::small_queue_hold(2300, Compression::Text, 14, 301, 300));
    assert!(rules::small_queue_hold(2300, Compression::Off, 14, p14, 0));
    assert!(!rules::small_queue_hold(2300, Compression::Off, 14, p14 + 1, 0));
    assert!(!rules::small_queue_hold(2300, Compression::Off, 6, 10, 0));
    assert!(rules::small_queue_hold(2300, Compression::Off, 7, 10, 0));
    assert!(!rules::small_queue_hold(2300, Compression::Text, 5, 10, 0));
    assert!(rules::small_queue_hold(2300, Compression::Text, 6, 10, 0));
    assert!(!rules::small_queue_hold(500, Compression::Off, 7, 10, 0));
    assert_eq!(rules::go_ahead_hint(2300, Compression::Off, 7), rules::TurnHint::Max);
    assert_eq!(rules::go_ahead_hint(2300, Compression::Off, 6), rules::TurnHint::Normal);
    assert_eq!(rules::go_ahead_hint(2300, Compression::Text, 5), rules::TurnHint::Normal);
    assert_eq!(rules::go_ahead_hint(2300, Compression::Text, 6), rules::TurnHint::Max);
    // the first frame fills: OFF by count, TEXT by the coded size, 500 bytes always
    let room = levels::level(2300, 6).unwrap().size - 2;
    assert!(!rules::first_frame_filled(2300, room, 6, None));
    assert!(rules::first_frame_filled(2300, room + 1, 6, None));
    assert!(rules::first_frame_filled(2300, 500, 16, None));
    assert!(!rules::first_frame_filled(2300, 400, 6, Some((100, 400))));
    assert!(rules::first_frame_filled(2300, 400, 6, Some((100, 300))));
}

/// The caller's go-ahead after its resume m49 (the listener's m49, the caller's m14, its m49
/// again, the caller's m14, its L14 frame): a queue that fits one frame above the turn cap is
/// held for once (m49 again), then sent with the field 6 — on a partial frame too
/// (0x82 | 6 << 2 = 0x9a, as an FS turn's frames carry).
#[test]
fn b2f_go_ahead_hold_and_field() {
    let mut sm = caller(vec![b'x'; 300]);
    sm.hold_open = true;
    sm.max_level = 16;
    sm.level = 14;
    sm.go(CallerState::Resume);
    assert_eq!(sm.next().unwrap().name(), "caller f2 m49 s4");
    assert_eq!(sm.reply_action(Some(n("listener f2 m14 s4"))).as_str(), "hold");
    assert_eq!(sm.state, CallerState::Resume);
    assert_eq!(sm.next().unwrap().name(), "caller f2 m49 s4");
    assert_eq!(sm.reply_action(Some(n("listener f2 m14 s4"))).as_str(), "next");
    assert_eq!(sm.state, CallerState::Data);
    let f = sm.next().unwrap();
    assert_eq!(f.frame_kind(), Some(FrameKind::Partial));
    assert_eq!(f.field, 6);
    let body = sm.body(&f, "N2CALL", Compression::Off).unwrap();
    assert_eq!(*body.last().unwrap() & 0x3f, 0x1a);
    // the rule is spent after one frame
    sm.current = None;
    assert_eq!(sm.next().unwrap().field, 0);

    // at or below the turn cap: no hold, no raised field
    let mut sm = caller(vec![b'x'; 300]);
    sm.hold_open = true;
    sm.max_level = 16;
    sm.level = 6;
    sm.go(CallerState::Resume);
    sm.next();
    assert_eq!(sm.reply_action(Some(n("listener f2 m14 s4"))).as_str(), "next");
    let f = sm.next().unwrap();
    assert_eq!((f.frame_kind(), f.field), (Some(FrameKind::Full), 0));
    assert_eq!((f.control >> 2) & 7, sm.rest_field(300 - sm.full_bytes(6), 6), "{f:?}");
}

/// The host's lone FQ: the listener's m49 to the frame that carried it ends the link with the
/// caller's disconnect burst, not the hand-back; with bytes still queued it does not.
#[test]
fn b2f_fq_ends_the_link() {
    let mut sm = caller(b"FQ\r".to_vec());
    sm.hold_open = true;
    sm.fq = true;
    sm.level = 5;
    sm.go(CallerState::Data);
    assert_eq!(sm.next().unwrap().frame_kind(), Some(FrameKind::Partial));
    sm.reply_action(Some(n("listener f2 m49 s4")));
    assert_eq!(sm.state, CallerState::Disconnect);
    assert_eq!(sm.next().unwrap().name(), "caller f0 m46");

    let mut sm = caller(b"FQ\r".to_vec());
    sm.hold_open = true;
    sm.level = 5;
    sm.go(CallerState::Data);
    sm.next();
    sm.reply_action(Some(n("listener f2 m49 s4")));
    assert_eq!(sm.state, CallerState::HandOver, "no FQ written: the hand-back");
}

/// A listener holding at the setup (its host's first words not yet prompted): its m49 to the
/// caller's second setup burst brings that burst again; its m50 then ends the setup.
#[test]
fn b2f_setup_burst_again_on_hold() {
    let mut sm = caller(vec![b'x'; 10]);
    sm.hold_open = true;
    sm.go(CallerState::SetupAnnounce);
    let mut seq = Vec::new();
    for r in ["listener f2 m49 s4", "listener f2 m49 s4", "listener f2 m49 s4", "listener f2 m50 s4"] {
        seq.push(sm.next().unwrap().name());
        sm.reply_action(Some(n(r)));
    }
    seq.push(sm.next().unwrap().name());
    assert_eq!(seq, ["caller f1 m56", "caller f0 m56", "caller f0 m56", "caller f0 m56", "caller f0 m49"]);
}

/// The caller's m21 (nothing more) answered by the listener's m49: its host wrote meanwhile (a
/// B2F FQ after the caller's FF): the channel at once (m14), as a station at rest answers an
/// m49.
#[test]
fn b2f_m49_to_our_m21_is_a_claim() {
    let mut sm = caller(b"FF\r".to_vec());
    sm.hold_open = true;
    sm.level = 5;
    sm.go(CallerState::Data);
    sm.next();
    sm.reply_action(Some(n("listener f2 m49 s4")));
    assert!(sm.next().unwrap().name().ends_with(" m14") || sm.current.as_ref().unwrap().name().ends_with(" m14 s4"));
    sm.reply_action(Some(n("listener f2 m50 s4")));
    assert!(sm.next().unwrap().name().contains(" m21"));
    assert_eq!(sm.reply_action(Some(n("listener f2 m49 s4"))).as_str(), "grant");
    assert!(sm.next().unwrap().name().ends_with(" m14") || sm.current.as_ref().unwrap().name().ends_with(" m14 s4"));
}

/// The hold compares the last expectation byte on the air: after the caller's own partial frame
/// (its byte at the turn cap) a late write (a B2F trailer) is not held for, even at L14: the
/// trailer goes straight after the go-ahead.
#[test]
fn b2f_no_hold_after_own_partial() {
    let mut sm = caller(vec![b'x'; 300]);
    sm.hold_open = true;
    sm.max_level = 16;
    sm.level = 14;
    sm.expect = Some(6);
    sm.go(CallerState::Data);
    assert_eq!(sm.next().unwrap().frame_kind(), Some(FrameKind::Partial));
    sm.reply_action(Some(n("listener f2 m14 s4")));
    sm.payload.extend_from_slice(&[0x04, 0x46]);
    sm.go(CallerState::Resume);
    sm.next();
    assert_eq!(sm.reply_action(Some(n("listener f2 m14 s4"))).as_str(), "next");
    assert_eq!(sm.state, CallerState::Data);
}
