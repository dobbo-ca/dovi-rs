# Fuzzing

`tests/fuzz/` is a cargo-fuzz crate with its own `Cargo.lock`. Run with `--fuzz-dir tests/fuzz`.

| Target | What it checks |
|---|---|
| `rpu` | `Rpu::parse` with `Limits::default()`; no panic; if it parses, `Rpu::write` succeeds, the bytes equal the input, and they parse to an equal `Rpu` |

The input is the RPU payload as it is (it starts with `0x19`). There is no option byte and no
seed corpus: the fuzzer grows its own. Inputs that a run grows go to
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
