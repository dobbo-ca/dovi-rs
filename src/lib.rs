//! Dolby Vision RPUs: parse and write, byte for byte, with strict resource limits.
//!
//! The crate has no dependencies, no unsafe code and no panic paths on hostile input. Every call
//! that parses or writes takes a [`Limits`] and a cancel flag (`&AtomicBool`, set from another
//! thread). See [`rpu`] for the RPU parser and writer, [`hevc`] for the HEVC NAL unit, [`av1`]
//! for the AV1 T.35 payload, [`config`] for the `dvcC`/`dvvC` record and [`rewrite`] for the
//! RPU changes a re-encoded copy needs.
//!
//! ```
//! use dovi::Limits;
//! use dovi::rpu::Rpu;
//! use std::sync::atomic::AtomicBool;
//!
//! let limits = Limits::default();
//! let cancel = AtomicBool::new(false);
//! // Not an RPU: the first byte must be 0x19.
//! assert!(Rpu::parse(&[0; 8], &limits, &cancel).is_err());
//! ```
#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::todo,
        clippy::unimplemented
    )
)]

pub mod av1;
mod bits;
pub mod config;
mod crc;
mod error;
pub mod hevc;
mod limits;
pub mod rewrite;
pub mod rpu;

pub use error::{Error, Reason};
pub use limits::Limits;
