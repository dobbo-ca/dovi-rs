# Dependencies

The crate has none. `[dependencies]` and `[build-dependencies]` are empty, and there is no C code.

Other crates and tools in the repo, none of them linked into the crate:

| Where | Dependency | Why |
|---|---|---|
| `tests/fuzz/` | `libfuzzer-sys` | the fuzz targets; only the fuzz crate depends on it |
| CI image | `dovi_tool` 2.3.4 | makes the test RPUs (`generate`) and is a reference; the release tarball is checked by SHA-256, one per architecture |
| `.github/ci/oracle/` | `dolby_vision` 3.4.0 (CI only) | the oracle the field dump is compared with; its own Cargo workspace and `Cargo.lock` |
| CI gate image | FFmpeg 9.1 | `ffprobe` checks that a decoder reads our RPUs (CRC checked) and `ffmpeg` makes the test pattern; built in CI from the release tarball (SHA-256 `1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433`) with Debian bookworm's libdav1d 1.0.0 and libaom 3.6.0, in its own Docker stage; Debian's FFmpeg is not installed |
| CI gate image | x265 3.5 | encodes the HLG Main 10 test stream; the Debian bookworm package `3.5-2` |

FFmpeg, x265 and the Debian libraries are CI only: they are in the gate image, not in the test
image, and none of them is linked into the crate. The FFmpeg stage is cached with the gate job's
layers and is reused while its pinned versions, build script, base image and cache entry are
unchanged. Gate row 4 (AV1) uses this same build, with no new dependency: `ffmpeg` encodes the
test pattern with libaom (`libaom-av1`, IVF output) and `ffprobe` decodes with libdav1d
(`-c:v libdav1d`) to show the parsed Dolby Vision metadata. The IVF muxer pulls in the
`av1_metadata` filter by itself, so the FFmpeg configure line did not change for row 4. Gate
row 5 (rewrite) adds the `rawvideo` demuxer and the `select` and `setpts` filters, to make the
scaled copy without the dropped frames from the decoded source, and the `gradients`, `gblur`,
`overlay` and `noise` filters, to make the 1920x1080 clip of the second L1 report. All are in
the same pinned FFmpeg source; nothing new is downloaded.
