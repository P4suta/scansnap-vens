extern crate alloc;

use super::{Condition, SenseError, decode};

// Vary every byte in the handoff buffer and every length in the larger scan buffer.
pub(crate) fn reply() -> (alloc::vec::Vec<u8>, usize) {
    let prefix: [u8; 64] = kani::any();
    let length: usize = kani::any();
    kani::assume(length <= 0x0030_0040);
    let mut bytes = alloc::vec![0; length.max(prefix.len())];
    bytes[..prefix.len()].copy_from_slice(&prefix);
    (bytes, length)
}

#[kani::proof]
#[kani::unwind(6)]
fn sense_conditions() {
    let (bytes, length) = reply();
    let actual = decode(&bytes[..length]);
    if length < 14 {
        assert_eq!(
            actual,
            Err(SenseError::Truncated {
                expected: 14,
                actual: length
            })
        );
        kani::cover!(length == 13, "missing qualifier");
        return;
    }
    if !matches!(bytes[0], 0x70 | 0xf0) {
        assert_eq!(
            actual,
            Err(SenseError::UnsupportedResponse { byte: bytes[0] })
        );
        kani::cover!(bytes[0] == 0x71, "deferred fixed sense");
        kani::cover!(bytes[0] == 0x72, "descriptor sense");
        return;
    }
    let additional = bytes[7];
    if !matches!(
        (additional, length),
        (6, 14) | (7, 15) | (8, 16) | (9, 17) | (10..=244, 18)
    ) {
        kani::assert(
            actual
                == Err(SenseError::InvalidLength {
                    additional,
                    actual: length,
                }),
            "A diagnosis outside the declared or allocated length must report both lengths.",
        );
        kani::cover!(
            additional == 5 && length == 18,
            "qualifier outside declaration"
        );
        kani::cover!(additional == 10 && length == 17, "missing allocated byte");
        kani::cover!(
            additional == 56 && length == 64,
            "declared beyond allocation"
        );
        kani::cover!(
            additional == 10 && length == 274 && bytes[2] == 0x40,
            "low byte aliases a complete diagnosis"
        );
        kani::cover!(
            additional == 245 && length == 18,
            "sense exceeds standard limit"
        );
        return;
    }
    kani::cover!(
        additional == 244 && length == 18,
        "allocation limits returned bytes"
    );
    let key = bytes[2] & 15;
    let code = bytes[12];
    let qualifier = bytes[13];
    let paper = key == 3 && code == 0x80;
    assert_eq!(actual == Ok(Condition::EndOfSide), bytes[2] & 0x4f == 0x40);
    assert_eq!(actual == Ok(Condition::PaperJam), paper && qualifier == 1);
    assert_eq!(actual == Ok(Condition::CoverOpen), paper && qualifier == 2);
    assert_eq!(actual == Ok(Condition::NoPaper), paper && qualifier == 3);
    assert_eq!(actual == Ok(Condition::DoubleFeed), paper && qualifier == 7);
    assert_eq!(
        actual == Ok(Condition::NoDataYet),
        paper && qualifier == 0x13
    );
    assert_eq!(
        actual == Ok(Condition::InvalidField),
        (key, code, qualifier) == (5, 0x24, 0)
    );
    if let Ok(Condition::Unrecognized { .. }) = actual {
        assert_eq!(
            actual,
            Ok(Condition::Unrecognized {
                key,
                code,
                qualifier
            })
        );
    } else {
        assert!(actual.is_ok());
    }
    kani::cover!(
        bytes[2] == 0x43 && actual == Ok(Condition::PaperJam),
        "jam with end flag"
    );
    kani::cover!(
        length == 14 && actual == Ok(Condition::EndOfSide),
        "minimum end of side"
    );
    kani::cover!(
        matches!(actual, Ok(Condition::Unrecognized { .. })),
        "unknown sense details"
    );
}
