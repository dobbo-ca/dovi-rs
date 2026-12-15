# Safety

## No `unsafe`

The crate root has `#![forbid(unsafe_code)]`. There is no `unsafe` block anywhere in `src/`, and
no FFI.

## Hostile input

- No `unwrap`, `expect`, `panic!`, `todo!` or `unimplemented!` in non-test code (denied by
  clippy). Slices are read with `get`, iterators and `split_at_checked`. Clippy does not check
  `[]` indexing (`clippy::indexing_slicing` is not denied), so non-test code does not use it on
  input-sized data.
- Every size from the input uses `checked_*` arithmetic.
- Nothing is allocated from an input size before it passes `Limits`. Allocation uses
  `try_reserve_exact`, never `vec![0; n]` on an unchecked `n`.
- A payload over 64 KiB is refused before it is parsed.
- Each loop makes progress per input bit, and the cancel flag is checked in the loops over
  mapping pieces and extension blocks.
- A parsed value writes back the bytes it came from; a value that cannot be written gives an
  error, never a panic.
- Fuzzing runs with `-rss_limit_mb=2048 -malloc_limit_mb=512` (see [fuzzing.md](fuzzing.md)).
