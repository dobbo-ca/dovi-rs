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
   compatibility ids 0, 1 or 4, carried "in ITU-T T.35 metadata OBU with an EMDF wrapper". The
   Dolby ISO-BMFF and AV1 carriage documents were not available; they are fetched again before
   the AV1 work and the result is recorded here.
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
7. **Placement.** HEVC: one NAL 62 per access unit, header `7C 01`, the last NAL unit of the
   access unit (IMPL). AV1: no Dolby rule was found; by analogy with the AV1 HDR10+
   specification (one T.35 OBU before the first frame header OBU of each shown frame, never in
   `av1C`), the same rule is used (INFERRED). FFmpeg's EMDF reader takes payload sizes 6 to 512
   bytes only, so an AV1 payload outside that range is refused.
8. **AV1 payload.** The T.35 payload is the RPU without 0x19 and without the trailing zero bytes
   after 0x80, with the CRC and 0x80 kept (IMPL); readers add 0x19 back. The EMDF bit padding
   is with 1-bits (IMPL).
9. **Sample entry.** `av01` with a `dvvC` record: Chromium keeps the base codec for
   compatibility ids 1, 2 and 4 and plays the track as AV1 HLG (IMPL). Firefox has no `dav1`
   handling, so a `dav1` sample entry is probably not playable there (INFERRED).

## Crate layout and API

Edition 2024, toolchain 1.99.1, `#![forbid(unsafe_code)]` (the work per RPU is small; no SIMD),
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
  dropped, `variable_bits(8)` size, 1-bit padding; a payload outside 6..512 bytes is refused).
  The OBU header and size are the caller's.
- `config`: `DoviConfig::parse` and `write` for the 24-byte `dvcC`, `dvvC` and `dvwC` payloads,
  and `level(limits, width, height, rate)` from Dolby's levels table, with FFmpeg's `dv_levels` as a
  cross-check in a test. Known difference: level 12 high tier, Dolby 480 against FFmpeg 450.
- `rewrite` (later): the RPUs keyed by source presentation order in, the RPUs of the copy's
  frames in presentation order out. An RPU of profile 5 or 7 is refused. A dropped frame's RPU
  goes; its `scene_refresh_flag` moves to the next kept frame (refused if that RPU has no DM
  data). An RPU with `use_prev_vdr_rpu_flag` 1 is refused: it names decoder state by id, which a
  re-encode does not keep. A mapping with more than one partition is refused. L5 is scaled
  (round half up, clamped to 8191). L1, L3 and L4 are kept byte for byte in this version, and
  the tests measure how far a recompute on the scaled picture would move L1; whether to
  recompute L1 is an open question.
  `affected_dm_metadata_id` and `current_dm_metadata_id` are copied.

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
5. Rewrite (later): L5 equals the scaled values exactly; every other field, parsed, equals the
   source's except L5, `scene_refresh_flag` and the CRC; raw blocks and tail bits byte for
   byte; the written bytes equal `Rpu::write` of that value (for AV1 without the 0x19 byte and
   the trailing zeros); the CRC is valid; and a report of how far a recompute would move L1.

Fuzz targets (weekly): `rpu`, then `hevc`, `av1` and `config`.
