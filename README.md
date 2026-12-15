# dovi-rs

A Dolby Vision RPU parser and writer in Rust. `Rpu::parse` reads one RPU payload (the bytes after
the NAL header, emulation prevention removed, starting with `0x19`) into a struct with the field
names of the `dolby_vision` crate. `Rpu::write` gives the same bytes back for an unmodified
value, including padding and tail bits. Pure Rust, no dependencies, no `unsafe`. Apache-2.0; see
`NOTICE`.

Dependency (not on crates.io; pin a `rev`): `dovi = { git = "https://github.com/dobbo-ca/dovi-rs" }`

## Quick start

```rust
use std::sync::atomic::AtomicBool;
use dovi::Limits;
use dovi::rpu::Rpu;

let payload = std::fs::read("rpu.bin")?;
// One thread and at most 256 KiB for this call.
let limits = Limits {
    max_threads: 1,
    max_alloc: 256 << 10,
};
let cancel = AtomicBool::new(false);
let rpu = Rpu::parse(&payload, &limits, &cancel)?;
println!("profile {:?}", rpu.profile());
let bytes = rpu.write(&limits, &cancel)?;
assert_eq!(bytes, payload);
```

`hevc::rpu_from_nal` and `hevc::nal_from_rpu` convert between a NAL unit (`7C 01`) and a payload.
`av1::rpu_from_t35` and `av1::t35_from_rpu` do the same for the ITU-T T.35 payload of an AV1
metadata OBU. `config::DoviConfig` reads and writes the 24-byte `dvcC`/`dvvC` record, and
`config::level` gives the level for a coded size and frame rate.
`rewrite::Rewriter` edits a stream of RPUs for a copy with dropped frames or a new size.

## Resource limits

There is no unlimited entry point. Every call that parses or writes takes a `Limits` and a
`&AtomicBool` cancel flag.

| Field | Default | Unit | Over it |
|---|---|---|---|
| `max_alloc` | 1 MiB | bytes, peak of one call | `Error::LimitExceeded` |
| `max_threads` | `std::thread::available_parallelism()` | threads | no error; the crate never spawns a thread |

- A payload over 64 KiB is `Error::LimitExceeded`, whatever `max_alloc` is.
- Allocations are charged before they are made, with `try_reserve_exact`.
- A set cancel flag gives `Error::Cancelled`.

## Notices

Dolby Vision is a Dolby format with its own licensing and trademark. This crate is not endorsed
by Dolby, and using the format may need a licence from Dolby.

HEVC is covered by patent pools. This crate does not decode video.

## Docs

- [docs/design.md](docs/design.md): the build spec
- [docs/limits.md](docs/limits.md): limits, charging, errors
- [docs/safety.md](docs/safety.md): no `unsafe`, hostile input
- [docs/dependencies.md](docs/dependencies.md): none, and what CI uses
- [docs/fuzzing.md](docs/fuzzing.md): fuzz targets
