# Limits

`Limits` is a plain struct with public fields. Every public function that parses or writes takes
`&Limits` and a `&AtomicBool` cancel flag.

| Field | Default | Unit | Error when exceeded |
|---|---|---|---|
| `max_alloc` | 1 MiB | bytes | `LimitExceeded` |
| `max_threads` | `available_parallelism()` | threads | none (never used) |

## What is checked, and when

- An RPU payload over 64 KiB is `LimitExceeded` before any parsing, whatever `max_alloc` is.
- `av1::rpu_from_t35` takes T.35 bytes of at most 64 KiB plus 16 bytes and an EMDF payload size
  under 64 KiB, so that the RPU it gives fits `Rpu::parse`; more is `LimitExceeded`.
  `av1::t35_from_rpu` writes 6 to 512 bytes of payload only; any other size is
  `Unsupported(Av1PayloadSize)`, not a limit.
- `config::DoviConfig::parse` takes exactly 24 bytes; a longer input is `Malformed(TooLarge)`,
  not a limit. `config::level` does a fixed amount of work and takes no cancel flag.
- `max_alloc` is the peak working memory of one call. The vectors that the parsed `Rpu` owns
  (mapping curves, NLQ tables, extension blocks and their raw bytes) and the output `Vec` of
  `Rpu::write` count. Each is charged before it is allocated, with `try_reserve_exact`, and the
  size is computed with `checked_mul`. The caller's input slice is not charged.
- A failed allocation that the limits allowed is also `LimitExceeded`.
- `BitWriter` has its own byte cap; growing past it is `LimitExceeded`.
- `max_threads` is a ceiling for later versions. The crate never spawns a thread.
- `rewrite::Rewriter::push` allocates nothing: the `Rpu` is moved in and moved out. The limits
  are given once, to `Rewriter::new`.

## Cancellation

The flag is read with a relaxed load at the start of each call and in the loops over mapping
pieces and extension blocks. A set flag gives `Error::Cancelled`.
