# Fuzzing

`tests/fuzz/` is a cargo-fuzz crate with its own `Cargo.lock`. Run with `--fuzz-dir tests/fuzz`.

| Target | What it checks |
|---|---|
| `rpu` | `Rpu::parse` with `Limits::default()`; no panic; if it parses, `Rpu::write` succeeds, the bytes equal the input, and they parse to an equal `Rpu` |
| `hevc` | `hevc::rpu_from_nal` with `Limits::default()`; no panic; if it succeeds, `hevc::nal_from_rpu` of the result succeeds (up to the 64 KiB payload cap), has no `00 00 00`, `00 00 01` or `00 00 02` after the header, and `rpu_from_nal` of it gives the same payload |
| `av1` | `av1::rpu_from_t35` with `Limits::default()`; no panic; if it succeeds and the RPU has 6 to 512 bytes after the `0x19` and ends in `0x80`, `av1::t35_from_rpu` gives the input bytes exactly (the reader checks every bit, so the form is canonical); `t35_from_rpu` of the input with `0x19` in front does not panic, and if it succeeds `rpu_from_t35` gives the RPU without its trailing zero bytes |
| `config` | `DoviConfig::parse` with `Limits::default()`; no panic; if it parses, `write` gives the input bytes; `validate`, `box_type` and `dolby_vision_2` do not panic |
| `rewrite` | `Rewriter::new` with a scale from 4 input bytes and `Limits::default()`, then `push` of a parsed `Rpu` four times (kept, dropped, kept, kept); no panic; errors are allowed; every `Ok(Some(rpu))` writes, and the bytes parse to an equal `Rpu` (the CRC field aside: `write` computes a fresh one) |

The `rpu` input is the RPU payload as it is (it starts with `0x19`). The `hevc` input is a NAL
unit, tried as it is and with `7C 01` put in front. The `av1` input is a T.35 payload, tried as
it is and with the 7 bytes `B5 00 3B 00 00 08 00` in front, and, for the write check, as the bytes
after a `0x19`. The `config` input is a record. The `rewrite` input is 4 scale bytes (each plus 1)
and then an RPU payload, tried as it is and with `0x19`, a CRC and `0x80` put in. There is no
option byte and no seed corpus: the fuzzer grows its own. Inputs that a run grows go to
`tests/fuzz/corpus/<target>`; the workflow keeps them in an Actions cache and uploads them as the
`corpus-<target>` artifact.

The runs use `-max_len=70000`, a little over the 64 KiB payload cap, so the cap is reached. All
targets run with `-rss_limit_mb=2048 -malloc_limit_mb=512`, so an allocation outside the limits
is a crash.

## Schedule and dispatch

`.github/workflows/fuzz.yml` runs weekly (Sunday 00:23 UTC) and on `workflow_dispatch`, on
`ubuntu-24.04` (job `fuzz`) and on `ubuntu-24.04-arm` (job `fuzz-arm64`). It never runs on push
or pull request. To run it by hand:

```
gh workflow run fuzz.yml --ref <branch> -f max_total_time=600
gh run watch
```

`max_total_time` is seconds per target (default 600). Crash inputs are uploaded as artifacts
(`crashers-<target>`).
