//! Control-burst names of a link's codebook, as the matcher names them and the state machines
//! answer with them.
//!
//! The textual form is the one used throughout the modem's logs and fixtures:
//! `request`, `response`, `response L1`..`response L3` (the prefixed connect response naming a
//! lower handshake level), and `<caller|listener> f<family> m<message>[ s<sync>]` (family 2
//! carries a 1- or 4-symbol sync). The connect request and response always go by the 2300 Hz
//! numbers (m26 / m18) whatever the mode (see `link::canonical_msg`).

use std::fmt;
use std::str::FromStr;

use crate::code;

/// The two-tone family: its bursts carry a sync field.
pub const TWO_TONE: u8 = 2;
/// The 1-symbol family-2 sync.
pub const SHORT_SYNC: u8 = 1;
/// The 4-symbol family-2 sync.
pub const LONG_SYNC: u8 = 4;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Name {
    /// The first connect request (fixed prefix + `caller f0 m26`).
    Request,
    /// The prefixed connect response announcing the usual handshake level (L4).
    Response,
    /// The prefixed connect response announcing handshake level 1-3.
    ResponseL(u8),
    /// A single burst: family 0/1 (no sync field) or family 2 with its sync length.
    Burst { sender: Sender, fam: u8, msg: u8, sync: Option<u8> },
}

/// The sender field of `parse`: who said it, or which connect message it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    Caller,
    Listener,
    Request,
    Response,
}

impl Name {
    pub fn caller(fam: u8, msg: u8) -> Name {
        Name::burst(Sender::Caller, fam, msg)
    }
    pub fn listener(fam: u8, msg: u8) -> Name {
        Name::burst(Sender::Listener, fam, msg)
    }
    /// A burst in family `fam`; family 2 gets `sync` 4 (use `two_tone` for 1).
    pub fn burst(sender: Sender, fam: u8, msg: u8) -> Name {
        Name::Burst { sender, fam, msg, sync: if fam == TWO_TONE { Some(LONG_SYNC) } else { None } }
    }
    /// A family-2 burst with a `sync`-symbol sync.
    pub fn two_tone(sender: Sender, msg: u8, sync: u8) -> Name {
        Name::Burst { sender, fam: TWO_TONE, msg, sync: Some(sync) }
    }
    /// The caller's poll `p` in family `fam` (family 2 with the 1-symbol sync).
    pub fn poll(fam: u8, p: code::Poll) -> Name {
        if fam == TWO_TONE { Name::two_tone(Sender::Caller, p.msg(), SHORT_SYNC) } else { Name::caller(fam, p.msg()) }
    }

    /// (who, family, message): `listener f2 m49 s4` -> (Listener, 2, 49); any connect
    /// response -> (Response, None, None); `request` -> (Request, None, None).
    pub fn parse(&self) -> (Who, Option<u8>, Option<u8>) {
        match *self {
            Name::Request => (Who::Request, None, None),
            Name::Response | Name::ResponseL(_) => (Who::Response, None, None),
            Name::Burst { sender, fam, msg, .. } => (
                match sender {
                    Sender::Caller => Who::Caller,
                    Sender::Listener => Who::Listener,
                },
                Some(fam),
                Some(msg),
            ),
        }
    }

    pub fn sender(&self) -> Option<Sender> {
        match *self {
            Name::Burst { sender, .. } => Some(sender),
            _ => None,
        }
    }
    pub fn fam(&self) -> Option<u8> {
        match *self {
            Name::Burst { fam, .. } => Some(fam),
            _ => None,
        }
    }
    pub fn msg(&self) -> Option<u8> {
        match *self {
            Name::Burst { msg, .. } => Some(msg),
            _ => None,
        }
    }
    /// A burst of `sender` with message `msg`, in any family.
    pub fn is(&self, sender: Sender, msg: u8) -> bool {
        matches!(*self, Name::Burst { sender: s, msg: m, .. } if s == sender && m == msg)
    }
    /// The same message in another family (family 2 sync 4; 0/1 no sync).
    pub fn with_family(&self, fam: u8) -> Name {
        match *self {
            Name::Burst { sender, msg, .. } => Name::burst(sender, fam, msg),
            other => other,
        }
    }
    /// Is this one of the prefixed or short connect responses (the name starts `response`)?
    pub fn is_prefixed_response(&self) -> bool {
        matches!(self, Name::Response | Name::ResponseL(_))
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Name::Request => f.write_str("request"),
            Name::Response => f.write_str("response"),
            Name::ResponseL(l) => write!(f, "response L{l}"),
            Name::Burst { sender, fam, msg, sync } => {
                write!(f, "{} f{} m{}", sender.as_str(), fam, msg)?;
                if let Some(s) = sync {
                    write!(f, " s{s}")?;
                }
                Ok(())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadName(pub String);

impl fmt::Display for BadName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "not a control-burst name: {:?}", self.0)
    }
}

impl std::error::Error for BadName {}

impl FromStr for Name {
    type Err = BadName;
    fn from_str(s: &str) -> Result<Name, BadName> {
        let bad = || BadName(s.to_string());
        if s == "request" {
            return Ok(Name::Request);
        }
        if s == "response" {
            return Ok(Name::Response);
        }
        if let Some(l) = s.strip_prefix("response L") {
            return l.parse().map(Name::ResponseL).map_err(|_| bad());
        }
        let p: Vec<&str> = s.split_whitespace().collect();
        if p.len() < 3 || p.len() > 4 {
            return Err(bad());
        }
        let sender = match p[0] {
            "caller" => Sender::Caller,
            "listener" => Sender::Listener,
            _ => return Err(bad()),
        };
        let num = |t: &str, c: char| -> Result<u8, BadName> {
            t.strip_prefix(c).and_then(|v| v.parse().ok()).ok_or_else(bad)
        };
        let fam = num(p[1], 'f')?;
        let msg = num(p[2], 'm')?;
        let sync = if p.len() == 4 { Some(num(p[3], 's')?) } else { None };
        if (fam == TWO_TONE) != sync.is_some() {
            return Err(bad());
        }
        Ok(Name::Burst { sender, fam, msg, sync })
    }
}

/// Parse a name; panics on a malformed one (for constants and tests).
pub fn n(s: &str) -> Name {
    s.parse().unwrap_or_else(|e| panic!("{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        for s in [
            "request",
            "response",
            "response L2",
            "caller f0 m26",
            "listener f1 m18",
            "listener f2 m49 s4",
            "caller f2 m12 s1",
        ] {
            assert_eq!(n(s).to_string(), s);
        }
        assert!("caller f2 m12".parse::<Name>().is_err());
        assert!("caller f0 m12 s1".parse::<Name>().is_err());
        assert_eq!(n("listener f2 m49 s4").parse(), (Who::Listener, Some(2), Some(49)));
        assert_eq!(n("response L1").parse(), (Who::Response, None, None));
    }
}
