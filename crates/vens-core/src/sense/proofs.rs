use super::{Condition, SenseError, decode};

#[kani::proof]
#[kani::unwind(3)]
fn sense_conditions() {
    let bytes: [u8; 18] = kani::any();
    let length: usize = kani::any();
    kani::assume(length <= bytes.len());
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
