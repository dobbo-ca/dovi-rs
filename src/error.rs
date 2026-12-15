//! The one error enum.

use std::fmt;

/// Why a call failed.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The input is not a valid RPU (syntax, CRC, sizes).
    Malformed(Reason),
    /// The input is valid but this crate does not handle it.
    Unsupported(Reason),
    /// A size or allocation limit was passed.
    LimitExceeded,
    /// The cancel flag was set.
    Cancelled,
}

/// The static reason of a [`Error::Malformed`] or [`Error::Unsupported`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The input ends inside a field.
    Truncated,
    /// The CRC-32 does not match.
    Crc,
    /// The first byte is not 0x19.
    Prefix,
    /// The last non-zero byte is not 0x80.
    Terminator,
    /// A field is outside its allowed values.
    FieldRange,
    /// An extension block has a length its level does not allow.
    ExtensionLength,
    /// `rpu_type` is not 2.
    RpuType,
    /// The DM data is compressed.
    CompressedDm,
    /// A count or size field is larger than the format allows.
    TooLarge,
    /// The NAL unit header is not `7C 01`.
    NalHeader,
    /// The T.35 country code, provider code or provider-oriented code is wrong.
    T35Header,
    /// The EMDF header, footer or padding is wrong.
    Emdf,
    /// An AV1 RPU payload is outside 6 to 512 bytes on write.
    Av1PayloadSize,
    /// The RPU is not profile 8.
    Profile,
    /// The RPU reuses the previous RPU (`use_prev_vdr_rpu_flag`).
    PrevRpu,
    /// The RPU has more than one mapping partition.
    Partitions,
    /// A scene cut has to move to a frame that has no DM data.
    SceneCut,
}

pub(crate) type Res<T> = Result<T, Error>;

impl Error {
    pub(crate) const TRUNCATED: Error = Error::Malformed(Reason::Truncated);
    pub(crate) const FIELD_RANGE: Error = Error::Malformed(Reason::FieldRange);
    pub(crate) const EXT_LENGTH: Error = Error::Malformed(Reason::ExtensionLength);
}

/// `Ok` if `cond` holds, else the field range error.
pub(crate) fn ensure(cond: bool) -> Res<()> {
    cond.then_some(()).ok_or(Error::FIELD_RANGE)
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Truncated => "the input ends inside a field",
            Self::Crc => "the CRC-32 does not match",
            Self::Prefix => "the first byte is not 0x19",
            Self::Terminator => "the last non-zero byte is not 0x80",
            Self::FieldRange => "a field is outside its allowed values",
            Self::ExtensionLength => "an extension block has a length its level does not allow",
            Self::RpuType => "rpu_type is not 2",
            Self::CompressedDm => "the DM data is compressed",
            Self::TooLarge => "a count or size field is too large",
            Self::NalHeader => "the NAL unit header is not 7C 01",
            Self::T35Header => "the T.35 country or provider code is wrong",
            Self::Emdf => "the EMDF header, footer or padding is wrong",
            Self::Av1PayloadSize => "an AV1 RPU payload is outside 6 to 512 bytes",
            Self::Profile => "the RPU is not profile 8",
            Self::PrevRpu => "the RPU reuses the previous RPU",
            Self::Partitions => "the RPU has more than one mapping partition",
            Self::SceneCut => "a scene cut has to move to a frame without DM data",
        })
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(r) => write!(f, "dovi: malformed RPU: {r}"),
            Self::Unsupported(r) => write!(f, "dovi: unsupported: {r}"),
            Self::LimitExceeded => f.write_str("dovi: limit exceeded"),
            Self::Cancelled => f.write_str("dovi: cancelled"),
        }
    }
}

impl std::error::Error for Error {}
