//! The two table sets differ where the 2027 set redraws its tables: every interleaver is
//! new (and still a permutation), the FSK pilot positions and flags, the whitening PRBS stay.

use vara_dsp::table_set::TableSet;
use vara_dsp::tables::Tables;
use vara_dsp::vara_tables::{level_tables_in, LEVELS};

#[test]
fn the_sets_differ_where_they_should() {
    for mode in 0..3 {
        let (a, b) = (level_tables_in(mode, TableSet::Pre2027), level_tables_in(mode, TableSet::Y2027));
        for l in 0..LEVELS {
            assert_ne!(a[l].bit_interleaver, b[l].bit_interleaver, "mode {mode} L{}", l + 1);
            assert_ne!(a[l].turbo_interleaver, b[l].turbo_interleaver, "mode {mode} L{}", l + 1);
            // FSK pilot positions (and so the flags) are the same in both sets
            assert_eq!(a[l].pilot_positions, b[l].pilot_positions, "mode {mode} L{}", l + 1);
            assert_eq!(a[l].pilot_flags, b[l].pilot_flags, "mode {mode} L{}", l + 1);
            for il in [&b[l].bit_interleaver, &b[l].turbo_interleaver] {
                let mut s = il.clone();
                s.sort();
                assert!(s.iter().enumerate().all(|(i, &v)| v == i as i32), "mode {mode} L{} not a permutation", l + 1);
            }
        }
    }
    let (a, b) = (Tables::new_in("2300", TableSet::Pre2027).unwrap(), Tables::new_in("2300", TableSet::Y2027).unwrap());
    assert_eq!(a.prbs, b.prbs);
    assert_ne!(a.scr13, b.scr13);
}
