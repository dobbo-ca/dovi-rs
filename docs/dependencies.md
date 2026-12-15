# Dependencies

The crate has none. `[dependencies]` and `[build-dependencies]` are empty, and there is no C code.

Other crates and tools in the repo, none of them linked into the crate:

| Where | Dependency | Why |
|---|---|---|
| `tests/fuzz/` | `libfuzzer-sys` | the fuzz targets; the only place the port convention allows it |
| CI image | `dovi_tool` 2.3.4 | makes the test RPUs (`generate`) and is a reference; the release tarball is checked by SHA-256, one per architecture |
| `.github/ci/oracle/` | `dolby_vision` 3.4.0 (CI only) | the oracle the field dump is compared with; its own Cargo workspace and `Cargo.lock` |

Tools added later, CI only and pinned the same way (checked by SHA-256 where downloaded): FFmpeg
and x265.
