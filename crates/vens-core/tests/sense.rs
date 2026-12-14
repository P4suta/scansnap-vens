//! The conditions follow section 8.7 of the `ix1300-wifi` protocol document.
//! Section 5.3.5 of the `AirScap` iX500 notes supplies the cover and double feed hints.
//! Neither hint has hardware confirmation on the iX1300.

use vens_core::sense::{Condition, SenseError, decode};

const LENGTH: usize = 18;
const END_OF_MEDIUM: u8 = 0x40;

fn sense(flags_and_key: u8, code: u8, qualifier: u8) -> [u8; LENGTH] {
    let mut data = [0_u8; LENGTH];
    let fields = [
        (0, 0x70),
        (2, flags_and_key),
        (7, 10),
        (12, code),
        (13, qualifier),
    ];
    for (offset, value) in fields {
        if let Some(slot) = data.get_mut(offset) {
            *slot = value;
        }
    }
    data
}

#[test]
fn the_documented_conditions_are_named() {
    let conditions = [
        (sense(END_OF_MEDIUM, 0, 0), Condition::EndOfSide),
        (sense(3, 0x80, 0x01), Condition::PaperJam),
        (sense(3, 0x80, 0x02), Condition::CoverOpen),
        (sense(3, 0x80, 0x03), Condition::NoPaper),
        (sense(3, 0x80, 0x07), Condition::DoubleFeed),
        (sense(3, 0x80, 0x13), Condition::NoDataYet),
        (sense(5, 0x24, 0x00), Condition::InvalidField),
    ];
    for (data, condition) in conditions {
        assert_eq!(decode(&data), Ok(condition));
    }
}

#[test]
fn an_undocumented_condition_keeps_its_codes() {
    assert_eq!(
        decode(&sense(4, 0x44, 0x00)),
        Ok(Condition::Unrecognized {
            key: 4,
            code: 0x44,
            qualifier: 0x00,
        })
    );
}

#[test]
fn a_clear_key_without_end_of_medium_is_not_the_end_of_a_side() {
    assert_eq!(
        decode(&sense(0, 0, 0)),
        Ok(Condition::Unrecognized {
            key: 0,
            code: 0,
            qualifier: 0,
        })
    );
}

#[test]
fn end_of_medium_with_an_error_key_reports_the_error() {
    assert_eq!(
        decode(&sense(END_OF_MEDIUM | 3, 0x80, 0x01)),
        Ok(Condition::PaperJam)
    );
}

#[test]
fn only_current_fixed_format_sense_can_end_the_stack() {
    // `SPC-3` sections 4.5.1 and 4.5.3 distinguish the response format from the information validity bit.
    for response in 0..=u8::MAX {
        let mut reply = sense(3, 0x80, 3);
        reply[0] = response;
        if matches!(response, 0x70 | 0xF0) {
            assert_eq!(decode(&reply), Ok(Condition::NoPaper));
        } else {
            assert_eq!(
                decode(&reply),
                Err(SenseError::UnsupportedResponse { byte: response })
            );
        }
    }
}

#[test]
fn a_no_paper_qualifier_must_belong_to_the_declared_sense_data() {
    // `SPC-3` sections 4.3.4.6 and 4.5.3 define the allocation limit and `ADDITIONAL SENSE LENGTH`.
    for additional in 0..=u8::MAX {
        let mut reply = sense(3, 0x80, 3);
        reply[7] = additional;
        let reply = [reply.as_slice(), &[0]].concat();
        for length in 14..=19 {
            let result = decode(reply.get(..length).unwrap_or_default());
            let valid = matches!(
                (additional, length),
                (6, 14) | (7, 15) | (8, 16) | (9, 17) | (10..=244, 18)
            );
            if valid {
                assert_eq!(result, Ok(Condition::NoPaper));
            } else {
                assert_eq!(
                    result,
                    Err(SenseError::InvalidLength {
                        additional,
                        actual: length
                    })
                );
            }
        }
    }
}

#[test]
fn excess_bytes_cannot_turn_a_diagnosis_into_the_end_of_a_side() {
    let mut reply = sense(END_OF_MEDIUM, 0, 0).to_vec();
    for actual in [64, 256 + LENGTH, 65_536 + LENGTH, 0x0030_0040] {
        reply.resize(actual, 0);
        assert_eq!(
            decode(&reply),
            Err(SenseError::InvalidLength {
                additional: 10,
                actual,
            })
        );
    }
}

#[test]
fn sense_data_shorter_than_the_qualifier_is_refused() {
    let data = sense(3, 0x80, 0x03);
    assert_eq!(
        decode(data.get(..13).unwrap_or_default()),
        Err(SenseError::Truncated {
            expected: 14,
            actual: 13,
        })
    );
}
