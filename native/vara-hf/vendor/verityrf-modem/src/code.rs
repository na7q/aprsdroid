//! The control-burst message numbers of a link codebook, by meaning.
//!
//! A control burst is a message number in one of three families (see [`crate::name`]). The
//! same number can mean different things from the caller and from the listener; each constant
//! names the meanings it carries. The connect request and response go by the 2300 Hz numbers
//! whatever the mode ([`crate::link::canonical_msg`]); [`REQUEST_500`] etc. are the numbers the
//! other modes' codebooks give them.

/// Listener: the rate command "stay at this level" (a good full frame).
pub const RATE_HOLD: u8 = 1;
/// Listener: the repeat request (a frame failed its CRC, or its first setup frame was not
/// decoded): the same bytes again, lower.
pub const REPEAT: u8 = 2;
/// Caller: the disconnect when its CW ID follows.
pub const DISCONNECT_CWID: u8 = 3;
/// Listener: rate command, two levels up.
pub const RATE_UP2: u8 = 5;
/// Listener: rate command, one level down.
pub const RATE_DOWN: u8 = 6;
/// Listener: rate command, one level up.
pub const RATE_UP1: u8 = 7;
/// Listener: rate command, three levels up.
pub const RATE_UP3: u8 = 8;
/// Listener: rate command, four levels up.
pub const RATE_UP4: u8 = 9;
/// Listener: of a pair of frames only the second was taken (the first goes again).
pub const PAIR_SECOND_ONLY: u8 = 10;
/// Listener: of a pair of frames only the first was taken (the second goes again).
pub const PAIR_FIRST_ONLY: u8 = 11;
/// Caller: the poll after an unanswered frame or handshake, exchange A ([`Poll::A`]).
pub const POLL_A: u8 = 12;
/// Caller: the poll, exchange B ([`Poll::B`]).
pub const POLL_B: u8 = 13;
/// Either side: the go-ahead, handing the channel to the other station. From the listener in
/// a data turn it is also a rate hold; to the caller's setup claim it starts the data.
pub const GO_AHEAD: u8 = 14;
/// Listener: a poll answered when no frame came since the last answer it gave: both stations
/// drop to the poll-drop level and the caller sends again.
pub const RESYNC: u8 = 19;
/// Either side: nothing queued; needs no answer.
pub const NOTHING_QUEUED: u8 = 21;
/// Caller: the disconnect.
pub const DISCONNECT: u8 = 46;
/// Either side: the claim. The station has data and asks for the channel (or holds it for its
/// host's first words); to a frame it also acknowledges the frame. The listener's answer to the
/// handshake frame and to the first setup burst; the caller's last setup burst.
pub const CLAIM: u8 = 49;
/// Either side: the acknowledgement without a claim. The listener's answer to the second setup
/// burst and to the end of the caller's turn; a chat listener's answer to the handshake.
pub const ACK: u8 = 50;
/// The setup bursts are `SETUP_BASE + L`, L the level the caller expects the listener's first
/// frame of a turn at.
pub const SETUP_BASE: u8 = 50;
/// The setup bursts' message numbers (L 1-7).
pub const SETUP: std::ops::RangeInclusive<u8> = SETUP_BASE + 1..=SETUP_BASE + 7;

/// The connect request (2300 Hz numbering, also the name every mode's request goes by).
pub const REQUEST: u8 = 26;
/// The connect request at 500 Hz.
pub const REQUEST_500: u8 = 31;
/// The connect request at 2750 Hz.
pub const REQUEST_2750: u8 = 36;
/// The connect response naming handshake level 4 (2300 Hz numbering, also the name every mode's
/// response goes by).
pub const RESPONSE: u8 = 18;
/// The connect response at 500 Hz.
pub const RESPONSE_500: u8 = 25;
/// The connect response at 2750 Hz.
pub const RESPONSE_2750: u8 = 44;
/// The connect response naming handshake level L is `RESPONSE_L1 + L - 1` (2300 Hz).
pub const RESPONSE_L1: u8 = 15;
/// The same at 500 Hz.
pub const RESPONSE_L1_500: u8 = 22;
/// The same at 2750 Hz.
pub const RESPONSE_L1_2750: u8 = 41;

/// Message numbers whose answers a poll repeats in their own family (the others go again in
/// family 0).
pub const KEEP_FAMILY_ON_POLL: std::ops::RangeInclusive<u8> = 26..=40;

/// The listener's rate command for a level step (-1..=4).
pub fn rate_command(step: i32) -> Option<u8> {
    Some(match step {
        4 => RATE_UP4,
        3 => RATE_UP3,
        2 => RATE_UP2,
        1 => RATE_UP1,
        0 => RATE_HOLD,
        -1 => RATE_DOWN,
        _ => return None,
    })
}

/// The level step a listener answer commands: the rate commands, and 0 for the holds and
/// acknowledgements ([`GO_AHEAD`], [`CLAIM`], [`ACK`]).
pub fn rate_step(msg: u8) -> Option<i32> {
    match msg {
        RATE_HOLD | GO_AHEAD | CLAIM | ACK => Some(0),
        RATE_UP1 => Some(1),
        RATE_UP2 => Some(2),
        RATE_UP3 => Some(3),
        RATE_UP4 => Some(4),
        RATE_DOWN => Some(-1),
        _ => None,
    }
}

/// An answer to a pair of frames that took only one of them.
pub fn is_pair_part(msg: u8) -> bool {
    msg == PAIR_SECOND_ONLY || msg == PAIR_FIRST_ONLY
}

/// The listener answers sent with the 1-symbol family-2 sync (the rest take the 4-symbol one).
pub const ANSWERS_SHORT_SYNC: [u8; 9] =
    [RATE_HOLD, REPEAT, RATE_UP2, RATE_DOWN, RATE_UP1, RATE_UP3, RATE_UP4, PAIR_SECOND_ONLY, PAIR_FIRST_ONLY];

/// The caller's poll exchange: its polls alternate between two message numbers, one switch per
/// answer, so the listener can tell a poll for a new answer from one repeating the last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Poll {
    /// [`POLL_A`]; every exchange starts here.
    #[default]
    A,
    /// [`POLL_B`].
    B,
}

impl Poll {
    /// The poll's message number.
    pub fn msg(self) -> u8 {
        match self {
            Poll::A => POLL_A,
            Poll::B => POLL_B,
        }
    }
    /// The poll of a message number.
    pub fn from_msg(msg: u8) -> Option<Poll> {
        match msg {
            POLL_A => Some(Poll::A),
            POLL_B => Some(Poll::B),
            _ => None,
        }
    }
    /// The other poll.
    pub fn other(self) -> Poll {
        match self {
            Poll::A => Poll::B,
            Poll::B => Poll::A,
        }
    }
    /// The message number of the other poll of `msg` (`POLL_A` <-> `POLL_B`); the exchange
    /// held as a bare message number flips this way.
    pub fn other_msg(msg: u8) -> u8 {
        POLL_A + POLL_B - msg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_and_commands() {
        for s in -1..=4 {
            assert_eq!(rate_command(s).and_then(rate_step), Some(s));
        }
        assert_eq!(rate_command(5), None);
        assert_eq!(rate_step(REPEAT), None);
        assert_eq!(Poll::A.other().msg(), POLL_B);
        assert_eq!(Poll::other_msg(POLL_B), POLL_A);
        assert_eq!(Poll::from_msg(13), Some(Poll::B));
        assert_eq!(SETUP.clone().collect::<Vec<_>>(), (51..=57).collect::<Vec<_>>());
    }
}
