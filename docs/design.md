# dovi-rs design

dovi-rs reads and writes Dolby Vision RPUs (reference processing units) and their carriage in
HEVC and AV1, so a video copier can carry a source's Dolby Vision metadata into a re-encoded copy
and a checker can verify it. It has no dependencies and runs no external tool.

## Scope

- RPU parse and write, byte exact.
- The rewrite of a source's RPUs for a copy whose frames were dropped (decimation) or scaled.
- HEVC carriage: the RPU in a NAL unit of type 62.
- AV1 carriage: the RPU in an ITU-T T.35 metadata OBU with the EMDF wrapper.
- `dvcC`, `dvvC` and `dvwC` configuration records, read and write, and the level from the coded
  size and frame rate.

The target sources are profile 8.4 (HLG base layer, compatibility id 4). A copy is 8.4 in HEVC
and 10.4 in AV1. Not in scope: making new metadata from pictures (an analyser), the enhancement
layer (NAL 63, refused), Matroska.

## What the sources say

SPEC is a published specification, IMPL an implementation, INFERRED a deduction of this
document. Sources: dovi_tool and its `dolby_vision` crate (MIT), FFmpeg (LGPL, read as a design
reference only; no FFmpeg code is copied), ETSI GS CCM 001 v1.1.1, ETSI TS 103 572 v1.3.1, the
Dolby profiles and levels pages, mp4ra, the Apple HLS authoring specification.

1. **No public specification for most of the RPU.** CCM 001 gives the meaning of the composer
   fields; TS 103 572 gives the extension-block framing and the L1-L5 payloads (SPEC). The 0x19
   prefix, `rpu_data_header`, the mapping and DM-data syntax, L6 and L8-L255, the CRC range, the
   0x80 terminator and the AV1 EMDF constants exist only in implementations (IMPL). dovi-rs
   ports this syntax from the `dolby_vision` crate; `NOTICE` names each Rust file that carries
   ported code.
2. **Byte-exact round trips** (IMPL): the parsed extension-block order is kept (never
   re-sorted), and so are the variable lengths of L8, L9 and L10, the per-block zero padding, the
   unparsed tail bits, the alignment zeros and the trailing zero bytes after 0x80. The CRC is
   CRC-32/MPEG-2 (polynomial 0x04C11DB7, init 0xFFFFFFFF, no reflection, xorout 0, check value
   0x0376E6E7) over the bytes after 0x19 up to the CRC, on the payload without emulation
   prevention. Emulation prevention is applied after the CRC, for HEVC only. CM v4.0 blocks are
   read only if at least 56 bits remain after CM v2.9 (an implementation heuristic; kept).
3. **The RPU has no compatibility id and no profile 10.** 8.1 and 8.4 RPUs have the same syntax
   (`vdr_rpu_profile` 1, `rpu_format` 18); the compatibility id is only in the configuration
   record (IMPL). The profile is read from the header: `vdr_rpu_profile` 0 is profile 5; 1 with
   `disable_residual_flag` 1 is profile 8; 1 with a residual (NLQ) is profile 7. The AV1 RPU is
   the same RPU without the 0x19 byte (IMPL). The Dolby profiles page (SPEC) lists `dav1.10` with
   compatibility ids 0, 1 or 4, carried "in ITU-T T.35 metadata OBU with an EMDF wrapper".
   Fetched again before the AV1 work: Dolby's "Dolby Vision Streams Within the ISO Base Media
   File Format" v2.7.1 (web help, 11 March 2026) and "Dolby Vision Profiles and Levels" v1.5
   (12 December 2024) are public (SPEC); no public Dolby AV1 carriage document was found (its
   low-level detail is in a licensee-only decoder specification). From the ISO-BMFF document
   (SPEC): the configuration record is `dv_version_major(8)`, `dv_version_minor(8)`,
   `dv_profile(7)`, `dv_level(6)`, `rpu_present_flag`, `el_present_flag`, `bl_present_flag`,
   `dv_bl_signal_compatibility_id(4)`, `dv_md_compression(2)`, `dv_feature_flags[10]` (flag 0:
   "authored for a Dolby Vision 2 experience"; 1 to 9 reserved), `reserved(16)` and
   `4 x reserved(32)`: 24 bytes. FFmpeg writes the 10 flags as reserved zeros. `dvcC` is for
   profiles up to 7 and profile 20, `dvvC` for profiles 8 to 10; `dvwC` is "reserved for future
   use" (FFmpeg writes `dvwC` for every profile over 10, so also for 20). `dv_version_major` is 3
   for profile 20 and 1 otherwise, `dv_version_minor` 0; `dv_md_compression` 2 is reserved and it
   is 0 for profiles up to 7. In an `av01` or `dav1` sample entry the record is next to `av1C`,
   and the T.35 OBU is never in `av1C`'s `configOBUs`.
4. **Fields that depend on size or rate.** L5 (4 x u(13), at most 8191) is the only field that
   holds a picture position (IMPL). No field holds the frame rate. The mapping has
   `num_x_partitions_minus1` and `num_y_partitions_minus1`; profile 8 RPUs are expected to use
   one partition (INFERRED), so the rewrite refuses any other value rather than scale it.
5. **Tools.** dovi_tool's command line reads HEVC Annex B and Matroska only, not AV1 or MP4; its
   `dolby_vision` library reads and writes the AV1 form. FFmpeg exports for HEVC the raw RPU
   ("Dolby Vision RPU Data", escaped) and the parsed one ("Dolby Vision Metadata"); for AV1 only
   the parsed one, and only when the decoder's profile is 10 (the default without a `dvvC`): a
   profile 8 `dvvC` on an AV1 track makes FFmpeg read the payload as an HEVC RPU, log "RPU
   validation failed" and export nothing. FFmpeg ignores RPU parse errors; with `-err_detect
   crccheck` a CRC mismatch is only logged, and only `crccheck+explode` drops the RPU (IMPL).
6. **FFmpeg version and decoder.** The AV1 T.35 Dolby Vision parse is in recent FFmpeg only
   (`libdav1d.c`, `itut35.c`); Debian 12's FFmpeg 5.1.3 predates it, so CI builds one pinned
   recent FFmpeg (with libdav1d and libaom) for all FFmpeg tests. FFmpeg's native AV1 decoder
   needs hardware acceleration, so on CI runners only libdav1d produces the metadata (IMPL).
   For AV1 it exports only the parsed metadata, not the raw RPU data. After one AV1 RPU fails
   to parse, FFmpeg 9.1 also drops every later one: `ff_dovi_ctx_unref` clears the profile 10
   default that turns on the EMDF unwrap. The AV1 CRC check in CI thus flips the last RPU.
7. **Placement.** HEVC: one NAL 62 per access unit, header `7C 01`, the last NAL unit of the
   access unit (IMPL). AV1: no Dolby rule was found; by analogy with the AV1 HDR10+
   specification (one T.35 OBU before the first frame header OBU of each shown frame, never in
   `av1C`), the same rule is used (INFERRED). FFmpeg's libaom wrapper attaches the RPU to any
   frame (`AOM_MIF_ANY_FRAME`) (IMPL).
8. **AV1 payload.** Dolby's public text gives only the country code 0xB5 and the provider code
   0x003B (SPEC). The rest is IMPL, and FFmpeg and dovi_tool agree on it: provider-oriented code
   0x00000800, EMDF header 0x01BE6841 (27 bits), the payload size as `variable_bits(8)`, the
   payload, the footer 0x400 (17 bits), then 1-bits to the byte boundary. The T.35 payload is
   the RPU without 0x19 and without the trailing zero bytes after 0x80, with the CRC and 0x80
   kept; readers add 0x19 back. FFmpeg's reader takes payload sizes 6 to 512 bytes only, but its
   writer goes up to 64 KiB, and dovi_tool has no upper limit: dovi-rs writes at most 512 bytes
   (so FFmpeg players keep the RPU) and reads up to the 64 KiB RPU limit.
9. **Sample entry.** `av01` with a `dvvC` record: Chromium keeps the base codec for
   compatibility ids 1, 2 and 4 and plays the track as AV1 HLG (IMPL). Firefox has no `dav1`
   handling, so a `dav1` sample entry is probably not playable there (INFERRED).

## Crate layout and API

Edition 2024, toolchain 1.101.0, `#![forbid(unsafe_code)]` (the work per RPU is small; no SIMD),
no dependencies. `Limits { max_alloc, max_threads }`; no thread is spawned. Every function
that parses, writes or scans takes `&Limits` and a cancel flag (`&AtomicBool`); `level` takes
only `&Limits`; getters on a parsed value (`Rpu::profile`) take neither. Checked arithmetic, no
panic paths. One RPU is at most 64 KiB, and each call stays within `max_alloc`.

Bytes in, bytes out; nothing reads a file.

- `bits`: bit reader and writer, `ue(v)`, `se(v)`, `variable_bits`.
- `crc`: CRC-32/MPEG-2, table driven.
- `rpu`: `Rpu::parse(payload, &Limits, &cancel) -> Result<Rpu, Error>`, where `payload` starts
  with 0x19 and has no emulation prevention; `Rpu::write(&self, &Limits, &cancel) ->
  Result<Vec<u8>, Error>`. `Rpu` holds the header, the mapping, the DM data, the extension
  blocks in source order (known levels typed, other levels kept as raw bytes), the tail bits and
  the trailing zeros, and gives `profile()` (finding 3). The parser takes profiles 5, 7 and 8;
  refusing 5 and 7 is the rewrite's job, and 8.1 is told from 8.4 only by the compatibility id
  of the configuration record. An unmodified `Rpu` writes the same bytes, CRC included.
- `hevc`: `rpu_from_nal(nal, ..)` (header `7C 01` checked, emulation prevention removed) and
  `nal_from_rpu(payload, ..)` (emulation prevention added). Removal matches the `dolby_vision`
  crate. Insertion matches it too, except that the crate never escapes the first three payload
  bytes; dovi-rs escapes them, so a payload that starts `00 00 0x` cannot put a start code after
  the header (an RPU starts with 0x19, so its bytes are the same). Like the crate, nothing is
  appended after a final `00 00`: an RPU with trailing zero bytes gives a NAL unit that ends in
  `00`, and Annex B readers drop those zeros.
- `av1`: `rpu_from_t35(payload, ..)` (the payload after the metadata type: country code 0xB5,
  provider code 0x003B, provider-oriented code 0x00000800, EMDF header 0x01BE6841, size, footer
  0x400 checked; 0x19 put back) and `t35_from_rpu(payload, ..)` (0x19 and the trailing zeros
  dropped, `variable_bits(8)` size, 1-bits to the byte boundary; a payload outside 6..512 bytes
  is refused on write, and one of 64 KiB or more on read, so that the RPU fits `Rpu::parse`).
  The OBU header and size are the caller's, and so are the OBU trailing bits: a single `0x80`
  byte after the EMDF padding, which dav1d (`obu.c`) strips before it hands the T.35 bytes to
  FFmpeg. The reader is stricter than FFmpeg and dovi_tool, which stop after the footer: it
  wants the 1-bit padding and nothing after it, so the form is canonical and a write of a read
  payload gives the same bytes. An EMDF payload size of 256 is written in two groups
  (`00000000 1 00000000 0`), as FFmpeg does; the oracle's writer (the `dolby_vision` crate
  3.4.0) refuses that size (its `variable_bits` writer tests `value > 256` and then cannot fit
  256 in 8 bits), so the unit tests check it against FFmpeg's form, not against the oracle.
- `config`: `DoviConfig::parse` and `write` for the 24-byte record (finding 3), all fields kept
  for a byte-exact round trip, the 10 feature flags included; `box_type()` gives `dvcC` or
  `dvvC` by Dolby's rule (never `dvwC`; the parser reads all three); `validate()` checks the
  version and `dv_md_compression` rules, and that the reserved feature flags (1 to 9) and the
  reserved bits are zero, as v2.7.1 says (a later revision that defines them needs a change
  here; `parse` keeps them either way). `level(limits, width, height, rate_num, rate_den)` gives
  the lowest level whose pixel rate (width x height x rate_num / rate_den, rounded up) and width
  fit Dolby's levels table (Dolby has no height limit), with FFmpeg's `dv_levels` as a
  cross-check in a test. Known difference: level 12 high tier, Dolby 480 against FFmpeg 450.
- `rewrite`: `Rewriter::new(scale, limits)`, then `push(rpu, kept, cancel)` for every source
  RPU, in source presentation order; a dropped frame gives `None`, a kept frame its rewritten
  RPU, which the caller writes (`Rpu::write`, then `hevc` or `av1`). The RPU is moved in and
  out, so `push` allocates nothing. In an HEVC stream with B-frames the RPUs come in decode
  order: the caller reorders them by picture order count first, or a scene cut moves to the
  wrong frame. Every pushed RPU is checked, dropped or kept: profile 5 or 7 is
  `Unsupported(Profile)`; `use_prev_vdr_rpu_flag` 1 is `Unsupported(PrevRpu)` (it names
  decoder state by id, which a re-encode does not keep); a mapping with more than one partition
  is `Unsupported(Partitions)`. A dropped frame's `scene_refresh_flag` moves to the next kept
  frame, written as 1; two dropped cuts in a row give one flag; a cut on a dropped frame with no
  kept frame after it is lost. If that next kept frame has no DM data, the flag has no frame to
  go on: `Unsupported(SceneCut)`. L5 offsets are scaled by the width or height factor (round
  half up, clamped to 8191); a frame without L5 gets none. L1, L3 and L4 are kept byte for
  byte, scaled or not: there is no public definition of Dolby's L1 statistic (decision of
  2026-12-15). `affected_dm_metadata_id` and `current_dm_metadata_id` are copied. Expected
  caller behaviour: an `Unsupported` error from the rewrite means the copy is written without
  Dolby Vision metadata, not that the copy fails.
- The L1 number of the CI report (test 5), which is ours, not Dolby's: each 10-bit luma code of
  a decoded frame goes through the source RPU's luma reshaping curve (absolute pivots are the
  running sum of the coded pivots; the code over 1024, clamped to the first and last pivot; the
  piece is the one with the largest pivot not over it; the polynomial with each coefficient over
  2^`coefficient_log2_denom`; the result clamped to 0..1), times 4095. L1 min, avg and max are
  the minimum, mean and maximum over the whole frame. Chroma is not used.

Errors: one enum, `#[non_exhaustive]`: `Malformed(Reason)` (syntax, CRC, sizes),
`Unsupported(Reason)` (an `rpu_type` other than 2, compressed DM, a profile the rewrite refuses,
the other rewrite refusals, the AV1 size), `LimitExceeded`, `Cancelled`.

## Tests (CI only)

No openly licensed profile 8.4 sample was found, so CI makes the fixtures: dovi_tool `generate`
with its 8.4 preset (an 8-piece luma polynomial and order-3 MMR chroma) with L1, L2, L5, L6,
L8, L9, L11 and L254 blocks and scene cuts at known frames; x265 HLG Main 10 encodes;
`inject-rpu`. 8.1 and profile 5 RPUs also come from `generate`. `generate` cannot make profile
7, so profile 7 is a byte-built RPU (with NLQ fields) and a byte-built `dvcC` in the unit
tests. dovi_tool, FFmpeg, x265, the AV1 encoder and the oracle are pinned, checked by SHA-256
where downloaded, and run in CI only; they are never dependencies.

1. Parse then write gives the same bytes for every fixture RPU (8.4, 8.1, 5).
2. Our field dump (`examples/dump.rs`) equals, line for line, the dump of a CI-only oracle on
   the pinned `dolby_vision` crate (below), which flattens that crate's own serialization so no
   field is left out.
3. HEVC carriage: an x265 HLG stream with our NAL 62 at the end of each access unit;
   `dovi_tool extract-rpu` on that Annex B stream gives our RPU bytes; ffprobe of the pinned
   FFmpeg build with `-err_detect crccheck+explode` shows the RPU on every frame.
4. AV1 carriage: a libaom AV1 encode of the HLG fixture as IVF, with our T.35 OBU before each frame
   header OBU (a test-only helper). ffprobe with `-c:v libdav1d -err_detect crccheck+explode`
   shows "Dolby Vision Metadata" on every frame, equal to our parse field by field. A CI-only
   oracle program in `.github/ci/oracle/` (its own Cargo workspace, never a dependency of this
   crate) uses the pinned `dolby_vision` crate to unwrap our T.35 payloads and compare the RPU
   bytes, and to compare our whole T.35 payload with its own for the same RPU. The ffprobe
   is the pinned FFmpeg build, made in this repository's CI.
5. Rewrite: the p84 RPUs with every frame `i % 4 == 2` dropped (36 kept) and 256x144 scaled
   to 128x72. L5 equals the scaled values exactly; `scene_refresh_flag` is 1 on frames 0, 12, 31
   (moved from 30) and 40 only; every other field, parsed, equals the source's except L5,
   `scene_refresh_flag` and the CRC; raw blocks and tail bits byte for byte; the written bytes
   parse to the same value and the CRC is valid. The rewritten RPUs, injected into an x265
   encode of the scaled kept frames, show on all 36 frames in ffprobe with
   `-err_detect crccheck+explode`. A report, not a gate, gives per kept frame how far our L1
   number (above) on the copy frame is from the same number on the source frame. The test
   pattern has thin lines that a 2x downscale averages away, so a second report does the same
   on a clip closer to real video: 24 frames of 1920x1080 made in CI by FFmpeg (moving soft
   gradients and a square with a radial fill, blurred, with mild noise; all seeds fixed), the
   first 24 p84 RPUs, the same drop rule (18 kept) and 960x540. Its two x265 encodes use `--preset
   ultrafast`, which loses more than a real encode; its report line says so.

Fuzz targets (weekly): `rpu`, then `hevc`, `av1`, `config` and `rewrite`.
