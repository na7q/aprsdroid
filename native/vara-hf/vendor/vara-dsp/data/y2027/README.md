# 2027 table data

The protocol tables that VARA HF uses from 1 January 2027 (`TableSet::Y2027` in
`src/table_set.rs`). They are random numbers with no generator behind them, so they are shipped
as data. Each file is a raw deflate stream (no zlib header) of the layout below, stored as
base64 text (`*.deflate.b64`) so the source holds no binary files; `src/table_set.rs`
(`unpack_text`) decodes and inflates each once, at first use.

| file | inflated bytes | contents |
|---|---|---|
| `levels_500.deflate.b64` | 187 394 | per-level tables of the 500 Hz mode, levels 1-17 |
| `levels_2300.deflate.b64` | 720 716 | the same, 2300 Hz |
| `levels_2750.deflate.b64` | 872 206 | the same, 2750 Hz |
| `phase_ofdm.deflate.b64` | 60 032 | OFDM phase scrambling: 128 runs of 409 phase indices, then 128 runs of 60 |
| `phase_psk13.deflate.b64` | 6 123 | 13-carrier PSK phase scrambling: 13 runs of 411, then 13 runs of 60 |

Level files: big-endian 16-bit values; per level the turbo interleaver, the bit interleaver,
then the FSK hop, pilot positions, pilot flags and values (FSK levels) or the pilot marks and
mask (PSK/OFDM levels); a 2-byte check word (CRC-16/GENIBUS of all but the last three bytes)
ends each file. Phase files: one byte per cell, the index v (0-128) of `exp(2 pi i v / 128)`.
