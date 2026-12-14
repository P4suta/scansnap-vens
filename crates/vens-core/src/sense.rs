#[cfg(kani)]
pub(crate) mod proofs;

use crate::wire::field;

const REQUIRED_LENGTH: usize = 14;
pub(crate) const ALLOCATION_LENGTH: u8 = 18;
const ADDITIONAL_LENGTH: usize = 7;
const HEADER_LENGTH: usize = 8;
const MAX_ADDITIONAL: u8 = 244;
const CURRENT_FIXED: u8 = 0x70;
const RESPONSE_CODE: u8 = 0x7F;
const FLAGS_AND_KEY: usize = 2;
const CODE: usize = 12;
const QUALIFIER: usize = 13;
const KEY_MASK: u8 = 0x0F;
const END_OF_MEDIUM: u8 = 0x40;

const NO_SENSE: u8 = 0;
const MEDIUM_ERROR: u8 = 3;
const ILLEGAL_REQUEST: u8 = 5;
const VENDOR_PAPER: u8 = 0x80;
const JAM: u8 = 0x01;
const COVER_OPEN: u8 = 0x02;
const NO_PAPER: u8 = 0x03;
const DOUBLE_FEED: u8 = 0x07;
const NO_DATA_YET: u8 = 0x13;
const INVALID_FIELD: u8 = 0x24;
const NO_QUALIFIER: u8 = 0x00;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub enum Condition {
    EndOfSide,
    PaperJam,
    /// The host treats `3/80/02` as a hint to check the feeder.
    CoverOpen,
    NoPaper,
    /// The host treats `3/80/07` as a hint to check for overlapping sheets.
    DoubleFeed,
    NoDataYet,
    InvalidField,
    Unrecognized {
        key: u8,
        code: u8,
        qualifier: u8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub enum SenseError {
    Truncated { expected: usize, actual: usize },
    UnsupportedResponse { byte: u8 },
    InvalidLength { additional: u8, actual: usize },
}

/// # Errors
///
/// Requires current, fixed-format sense data through the qualifier at byte 13.
/// The transfer length must match the declared length up to the request's allocation limit.
pub fn decode(data: &[u8]) -> Result<Condition, SenseError> {
    let truncated = SenseError::Truncated {
        expected: REQUIRED_LENGTH,
        actual: data.len(),
    };
    let [flags_and_key] = field(data, FLAGS_AND_KEY).ok_or(truncated)?;
    let [code] = field(data, CODE).ok_or(truncated)?;
    let [qualifier] = field(data, QUALIFIER).ok_or(truncated)?;
    let [byte] = field(data, 0).ok_or(truncated)?;
    if byte & RESPONSE_CODE != CURRENT_FIXED {
        return Err(SenseError::UnsupportedResponse { byte });
    }
    let [additional] = field(data, ADDITIONAL_LENGTH).ok_or(truncated)?;
    let declared = HEADER_LENGTH.saturating_add(usize::from(additional));
    if additional > MAX_ADDITIONAL || data.len() != declared.min(usize::from(ALLOCATION_LENGTH)) {
        return Err(SenseError::InvalidLength {
            additional,
            actual: data.len(),
        });
    }
    let key = flags_and_key & KEY_MASK;
    let end_of_medium = flags_and_key & END_OF_MEDIUM != 0;
    Ok(match (key, code, qualifier) {
        (NO_SENSE, _, _) if end_of_medium => Condition::EndOfSide,
        (MEDIUM_ERROR, VENDOR_PAPER, JAM) => Condition::PaperJam,
        (MEDIUM_ERROR, VENDOR_PAPER, COVER_OPEN) => Condition::CoverOpen,
        (MEDIUM_ERROR, VENDOR_PAPER, NO_PAPER) => Condition::NoPaper,
        (MEDIUM_ERROR, VENDOR_PAPER, DOUBLE_FEED) => Condition::DoubleFeed,
        (MEDIUM_ERROR, VENDOR_PAPER, NO_DATA_YET) => Condition::NoDataYet,
        (ILLEGAL_REQUEST, INVALID_FIELD, NO_QUALIFIER) => Condition::InvalidField,
        _ => Condition::Unrecognized {
            key,
            code,
            qualifier,
        },
    })
}
