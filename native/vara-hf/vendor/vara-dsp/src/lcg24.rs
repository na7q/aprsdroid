//! The protocol's pseudo-random generator: a 24-bit linear congruential generator.
//!
//! Each step is `s = s * 0x43FD43FD + 0xC39EC3 mod 2^24`, and the drawn value is `s / 2^24`.
//! A restart from a negative number replaces the state with the bit pattern of that number
//! as an IEEE single; a seed mix puts the XOR of the two 16-bit halves of the high word of a
//! seed, as a double, into the middle 16 bits of the state.
//!
//! Every random-looking table of the protocol comes from this generator:
//!
//! * the protocol tables (whitening PRBS `floor(u * 2)`, phase indices `floor(u * 129)`,
//!   the OFDM scrambling and pilot comb) after a restart and seed 292 ([`TABLE_SEED`]);
//! * the per-level tables after a restart and seed 43 (see [`crate::vara_tables`]);
//! * the call/link codebooks, preambles and control codebooks, reseeded from callsign hashes.
//!
//! [`Lcg24`] is the stateful generator; [`lcg_states`], [`table_states`] and [`table_ints`]
//! are the bulk forms used to build tables.

use std::sync::OnceLock;

/// LCG multiplier.
pub const LCG_MUL: u32 = 0x43FD_43FD;
/// LCG increment.
pub const LCG_ADD: u32 = 0x00C3_9EC3;
/// The seed of the protocol tables.
pub const TABLE_SEED: i64 = 292;
/// The generator's state before any draw.
pub const INITIAL_STATE: u32 = 0x50000;
/// The state a restart from -1 sets, before its step.
pub const RESTART_MINUS_ONE: u32 = 0x8000BF;

const MODULUS: f64 = 16_777_216.0;
const MASK: u64 = 0xFF_FFFF;

/// One LCG step on a 24-bit state.
#[inline]
pub fn lcg_step(s: u32) -> u32 {
    ((s as u64 * LCG_MUL as u64 + LCG_ADD as u64) & MASK) as u32
}

/// The inverse of [`LCG_MUL`] mod 2^24.
fn lcg_mul_inverse() -> u64 {
    static INV: OnceLock<u64> = OnceLock::new();
    *INV.get_or_init(|| {
        // Newton iteration: each round doubles the number of correct low bits
        let a = LCG_MUL as u64 & MASK;
        let mut x: u64 = 1;
        for _ in 0..5 {
            x = (x * (2u64.wrapping_sub(a * x % (1 << 24)) % (1 << 24))) % (1 << 24);
        }
        x
    })
}

/// The state `steps` LCG steps before `s`.
pub fn lcg_back(s: u32, steps: usize) -> u32 {
    let inv = lcg_mul_inverse();
    let mut x = s as u64;
    for _ in 0..steps {
        x = ((x + (1 << 24) - LCG_ADD as u64) % (1 << 24) * inv) & MASK;
    }
    x as u32
}

/// `floor(u * m)` for the value `u = state / 2^24`, the product rounded to an IEEE single
/// before the floor.
#[inline]
pub fn int_below_at(state: u32, m: i64) -> i64 {
    ((state as f64 / MODULUS * m as f64) as f32).floor() as i64
}

/// The middle 16 bits a seed mix writes for seed `n`: the XOR of the two 16-bit halves of the
/// high word of `n` as a double, shifted into bits 8..24.
#[inline]
pub fn seed_mix_bits(n: i64) -> u32 {
    let hi = ((n as f64).to_bits() >> 32) as u32;
    (((hi & 0xFFFF) ^ (hi >> 16)) << 8) & 0xFF_FF00
}

/// The 24-bit LCG.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lcg24 {
    /// The 24-bit LCG state (the value last drawn, times 2^24).
    pub seed: u32,
}

impl Default for Lcg24 {
    fn default() -> Self {
        Self::new()
    }
}

impl Lcg24 {
    /// The generator at [`INITIAL_STATE`].
    pub fn new() -> Self {
        Lcg24 { seed: INITIAL_STATE }
    }

    /// A generator at the given 24-bit state.
    pub fn with_state(seed: u32) -> Self {
        Lcg24 { seed: seed & MASK as u32 }
    }

    /// One step, returning `state / 2^24` in [0, 1).
    #[inline]
    pub fn next_unit(&mut self) -> f64 {
        self.seed = lcg_step(self.seed);
        self.seed as f64 / MODULUS
    }

    /// A negative `x` first replaces the state with the bits of `x` as an IEEE single plus
    /// their top byte; then one step, returning the drawn value. Zero or positive `x` only
    /// steps.
    pub fn restart(&mut self, x: f64) -> f64 {
        if x < 0.0 {
            let bits = (x as f32).to_bits();
            self.seed = (bits.wrapping_add(bits >> 24)) & MASK as u32;
        }
        self.next_unit()
    }

    /// Writes [`seed_mix_bits`]`(n)` into the middle 16 bits of the state.
    pub fn mix_seed(&mut self, n: i64) {
        self.seed = (self.seed & 0xFF00_00FF) | seed_mix_bits(n);
    }

    /// A restart from -1, a seed mix of `n & 0x7FFF`, then `floor(n / 32768) + 1` steps.
    pub fn reseed(&mut self, n: i64) {
        self.restart(-1.0);
        self.mix_seed(n & 0x7FFF);
        for _ in 0..(n.div_euclid(32768) + 1) {
            self.next_unit();
        }
    }

    /// `floor(u * m)` for the next drawn value `u`, the product rounded to an IEEE single
    /// before the floor.
    pub fn int_below(&mut self, m: i64) -> i64 {
        let v = (self.next_unit() * m as f64) as f32;
        v.floor() as i64
    }
}

/// `(a, c)` such that `k` LCG steps map `s` to `a * s + c mod 2^24`.
pub fn affine(mut k: u64) -> (u32, u32) {
    let (mut a, mut c, mut am, mut cm) = (1u64, 0u64, LCG_MUL as u64 & MASK, LCG_ADD as u64);
    while k != 0 {
        if k & 1 != 0 {
            a = (a * am) & MASK;
            c = (c * am + cm) & MASK;
        }
        // (am, cm) <- the map composed with itself
        let am2 = (am * am) & MASK;
        cm = (cm * am + cm) & MASK;
        am = am2;
        k >>= 1;
    }
    (a as u32, c as u32)
}

/// The `n` LCG states that follow `state` (the drawn values, times 2^24).
pub fn lcg_states(state: u32, n: usize) -> Vec<u32> {
    let mut out = Vec::with_capacity(n);
    let mut s = state;
    for _ in 0..n {
        s = lcg_step(s);
        out.push(s);
    }
    out
}

/// The LCG state after a restart from -1 and a seed mix of `seed`, before the next draw.
pub fn seeded_state(seed: i64) -> u32 {
    let mut g = Lcg24::new();
    g.restart(-1.0);
    g.mix_seed(seed);
    g.seed
}

/// The first `n` 24-bit LCG states after [`seeded_state`]`(seed)`.
pub fn table_states(n: usize, seed: i64) -> Vec<u32> {
    lcg_states(seeded_state(seed), n)
}

/// `floor(u * m)` for `n` draws after [`seeded_state`]`(seed)`.
///
/// Exact in integers: `u = s / 2^24` is dyadic, so `floor(u * m) = (s * m) >> 24`.
pub fn table_ints(n: usize, m: u32, seed: i64) -> Vec<u32> {
    table_states(n, seed)
        .into_iter()
        .map(|s| ((s as u64 * m as u64) >> 24) as u32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_seed_state() {
        // seed 292 leaves the LCG at 0x7286
        assert_eq!(seeded_state(TABLE_SEED), 0x7286);
        // and 74 760 / 149 550 give the same state
        assert_eq!(seeded_state(74_760), 0x7286);
        assert_eq!(seeded_state(149_550), 0x7286);
    }

    #[test]
    fn affine_matches_stepping() {
        for k in [0u64, 1, 2, 3, 17, 4096, 10_000] {
            let (a, c) = affine(k);
            let s0 = 0x123456u32;
            let mut s = s0;
            for _ in 0..k {
                s = lcg_step(s);
            }
            assert_eq!(((a as u64 * s0 as u64 + c as u64) & MASK) as u32, s, "k={k}");
        }
    }

    #[test]
    fn back_inverts_stepping() {
        let s0 = 0x123456u32;
        assert_eq!(lcg_back(lcg_states(s0, 50)[49], 50), s0);
    }

    #[test]
    fn restart_from_minus_one() {
        let mut r = Lcg24::new();
        r.restart(-1.0);
        // -1.0f32 = 0xBF800000; state = (bits + (bits >> 24)) & 0xFFFFFF, then one step
        let s = (0xBF80_0000u32 + 0xBF) & 0xFF_FFFF;
        assert_eq!(s, RESTART_MINUS_ONE);
        assert_eq!(r.seed, lcg_step(s));
    }

    #[test]
    fn table_ints_matches_draws() {
        let mut r = Lcg24::with_state(seeded_state(TABLE_SEED));
        let ints = table_ints(1000, 129, TABLE_SEED);
        for v in ints {
            assert_eq!(v as i64, (r.next_unit() * 129.0).floor() as i64);
        }
    }

    #[test]
    fn int_below_at_matches_int_below() {
        let mut r = Lcg24::with_state(0xABCDEF);
        for m in [2i64, 6, 7, 129, 1000] {
            let s = lcg_step(r.seed);
            assert_eq!(int_below_at(s, m), r.int_below(m));
        }
    }
}

#[cfg(test)]
mod known_values {
    use super::*;

    /// Known generator states and draws.
    #[test]
    fn known_draws() {
        let mut r = Lcg24::new();
        r.reseed(40000);
        assert_eq!(r.seed, 12_099_376);
        let v: Vec<i64> = (0..5).map(|_| r.int_below(101)).collect();
        assert_eq!(v, [32, 52, 12, 18, 8]);
        let mut r = Lcg24::new();
        r.restart(-3.7);
        r.mix_seed(12345);
        assert_eq!(r.seed, 6_047_772);
    }
}
