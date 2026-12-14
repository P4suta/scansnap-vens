use super::{
    End, Finding, Origin, Position, Read, Recovery, Registration, Reply, Sense, Violation,
    diagnose, end, read, recover, registration, unique,
};

const FRONT: Position = Position {
    ordinal: 0,
    back: false,
    sequence: 0,
};
const LAST: Reply = Reply {
    status: 2,
    length: 49,
    page: 0,
    sequence: 0,
};
const END_OF_SIDE: Sense = Sense {
    length: 18,
    response: 0xf0,
    additional: 10,
    flags: 0x60,
    code: 0,
    qualifier: 0,
};

#[test]
fn only_all_ff_bytes_mean_that_no_host_is_registered() {
    assert_eq!(
        unique(registration(48, [u8::MAX; 8])),
        Ok(Registration::Missing)
    );
    assert_eq!(unique(registration(47, [0; 8])), Ok(Registration::Short));
    for bit in 0..64 {
        let id = (u64::MAX ^ 1_u64.rotate_left(bit)).to_be_bytes();
        assert_eq!(unique(registration(48, id)), Ok(Registration::Host(id)));
    }
}

#[test]
fn feeder_notices_require_current_sense_and_an_exact_vendor_code() {
    use super::FeederNotice::{CheckCover, CheckOverlap, Empty, Jam, Unspecified};

    let report = Sense {
        flags: 0x43,
        code: 0x80,
        qualifier: 1,
        ..END_OF_SIDE
    };
    for (qualifier, notice) in [
        (1, Jam),
        (2, CheckCover),
        (3, Empty),
        (7, CheckOverlap),
        (0x13, Unspecified),
        (0xff, Unspecified),
    ] {
        let sense = Sense {
            qualifier,
            ..report
        };
        assert_eq!(sense.feeder(), Some(notice));
        for other in [
            Sense {
                length: 17,
                ..sense
            },
            Sense {
                response: 0x71,
                ..sense
            },
            Sense {
                flags: 0x40,
                ..sense
            },
            Sense {
                code: 0x81,
                ..sense
            },
        ] {
            assert_eq!(other.feeder(), Some(Unspecified));
        }
    }
}

#[test]
fn the_real_length_excludes_padding_and_the_secondary_length() {
    use super::{Height, dimensions};

    // Section 8.4 reports three distinct lengths for the same receipt.
    let mut bare = [0_u8; 34];
    for (offset, value) in [(4, 10576_u32), (12, 9856), (24, 9863)] {
        for (byte, source) in bare.iter_mut().skip(offset).zip(value.to_be_bytes()) {
            *byte = source;
        }
    }
    let mut prefixed = bare;
    prefixed.rotate_right(2);
    prefixed[0] = 0xff;
    prefixed[1] = 0x80;
    assert_eq!(unique(dimensions(32, &bare)), Ok(Height::Lines(9856)));
    assert_eq!(unique(dimensions(34, &prefixed)), Ok(Height::Lines(9856)));
    assert_eq!(unique(dimensions(33, &prefixed)), Ok(Height::BadLength));
    assert_eq!(
        unique(dimensions(34, &bare)),
        Ok(Height::OutOfRange(9856 << 16))
    );
    assert_eq!(unique(dimensions(32, &prefixed)), Ok(Height::OutOfRange(0)));
}

#[test]
fn both_measurement_layouts_accept_the_full_nonzero_height_range() {
    use super::{Height, dimensions};

    for (lines, expected) in [
        (0_u32, Height::OutOfRange(0)),
        (1, Height::Lines(1)),
        (65535, Height::Lines(65535)),
        (65536, Height::OutOfRange(65536)),
        (u32::MAX, Height::OutOfRange(u32::MAX)),
    ] {
        for (length, offset) in [(32, 12), (34, 14)] {
            let mut data = [0xff; 34];
            for (byte, source) in data.iter_mut().skip(offset).zip(lines.to_be_bytes()) {
                *byte = source;
            }
            assert_eq!(unique(dimensions(length, &data)), Ok(expected));
        }
    }
}

#[test]
fn a_reserved_status_and_its_diagnosis_have_separate_retry_budgets() {
    use super::{Handoff, Inquiry};

    for inquiry in [Inquiry::Status, Inquiry::Sense] {
        for retries in 0..=u8::MAX {
            let decide = |status| inquiry.decide(true, status, retries);
            for status in [0, 2, 8, 0x10002, u32::MAX] {
                assert_eq!(
                    inquiry.decide(false, status, retries),
                    Some(Handoff::Expired)
                );
            }
            let busy = if retries < 100 {
                Handoff::Wait
            } else {
                Handoff::Refuse
            };
            assert_eq!(decide(8), Some(busy));
            assert_eq!(decide(0x10002), Some(Handoff::Refuse));
            if inquiry == Inquiry::Status {
                assert_eq!(decide(0), Some(Handoff::InspectStatus));
                assert_eq!(decide(2), Some(Handoff::RequestSense));
            } else {
                assert_eq!(decide(0), Some(Handoff::Refuse));
                assert_eq!(decide(2), Some(Handoff::Refuse));
            }
        }
    }
}

#[test]
fn the_same_checked_status_requires_sense_only_after_reservation() {
    use super::{Diagnosis, Exchange, diagnosis, requests::Operation};

    for (exchange, expected) in [
        (Exchange::UnreservedStatus, Diagnosis::Withhold),
        (Exchange::Reserved(Operation::Status), Diagnosis::Request),
        (Exchange::Reserved(Operation::Sense), Diagnosis::Withhold),
        (Exchange::Reserved(Operation::End), Diagnosis::Request),
    ] {
        assert_eq!(unique(diagnosis(exchange, 2)), Ok(expected));
        for status in [0, 8, 0x102, u32::MAX] {
            assert_eq!(
                unique(diagnosis(exchange, status)),
                Ok(Diagnosis::Unchecked)
            );
        }
    }
}

#[test]
fn the_exit_sensor_never_decides_where_a_sheet_is() {
    use super::{Feed, preflight};

    for feed in 0..=255 {
        for chute in 0..=255 {
            let expected = match (feed >> 7, chute >> 7) {
                (_, 0) => Feed::Chute,
                (1, _) => Feed::Slot,
                _ => Feed::Empty,
            };
            assert_eq!(unique(preflight(48, feed, chute)), Ok(expected));
        }
    }
    assert_eq!(unique(preflight(47, 0, 0)), Ok(Feed::Short));
    assert_eq!(unique(preflight(49, 0, 0)), Ok(Feed::Chute));
}

#[test]
fn missing_and_conflicting_rules_fail_even_when_the_first_match_is_correct() {
    let mut rules = read(FRONT, LAST, 0);
    assert_eq!(unique(rules), Ok(Read::Ask));
    for (guard, action) in &mut rules {
        if *action == Read::Ask {
            *guard = false;
        }
    }
    assert_eq!(unique(rules), Err(Violation::Missing));
    let mut rules = read(FRONT, LAST, 0);
    for (guard, action) in &mut rules {
        if *action == Read::Advance {
            *guard = true;
        }
    }
    assert_eq!(unique(rules), Err(Violation::Overlap));
    assert_eq!(
        unique([(true, Read::Ask), (true, Read::Ask)]),
        Err(Violation::Overlap)
    );
}

#[test]
fn the_fourth_side_cannot_be_identified_by_the_sheet_number_or_by_the_front() {
    let back = Position {
        ordinal: 1,
        back: true,
        sequence: 0,
    };
    for page in 0..=u8::MAX {
        let expected = if page == 3 {
            Read::Ask
        } else {
            Read::Reject {
                fault: super::PrefixFault::WrongPage,
                diagnose: true,
            }
        };
        assert_eq!(unique(read(back, Reply { page, ..LAST }, 0)), Ok(expected));
    }
}

#[test]
fn all_status_classes_have_one_rule_including_both_retry_limits() {
    for status in [0, 2, 8, 3, u32::MAX] {
        for attempts in [0, 99, 100, u8::MAX] {
            for failed in [false, true] {
                let result = unique(end(status, attempts, failed));
                assert!(result.is_ok());
                assert_eq!(result == Ok(End::Complete), !failed && status == 0);
                assert_eq!(result == Ok(End::Ask), status == 2);
            }
            for length in [0, 1, 2, 3, 65535, 65536, 0x0030_0040, usize::MAX] {
                for page in [0, 1] {
                    for sequence in [0, 1, 255] {
                        let reply = Reply {
                            status,
                            length,
                            page,
                            sequence,
                        };
                        for requested in [0, 255] {
                            let at = Position {
                                sequence: requested,
                                ..FRONT
                            };
                            let result = unique(read(at, reply, attempts));
                            assert!(result.is_ok());
                            assert_eq!(
                                matches!(
                                    result,
                                    Ok(Read::Ask | Read::Reject { diagnose: true, .. })
                                ),
                                status == 2,
                            );
                            assert_eq!(result == Ok(Read::Wait), status == 8 && attempts < 100);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_diagnosis_cannot_skip_cleanup_or_start_another_diagnosis() {
    use super::{Action, Cleanup, cleanup};

    for busy in 0..=u8::MAX {
        for status in [0, 2, 8, 9, u32::MAX] {
            let ending = if status == 2 {
                Action::DiagnoseEnd
            } else {
                Action::Report
            };
            for (stage, next) in [
                (Cleanup::ReadSense, Action::SendEnd),
                (Cleanup::End, ending),
                (Cleanup::EndSense, Action::Report),
            ] {
                let expected = if status == 8 && busy < 100 {
                    Action::Wait
                } else {
                    next
                };
                assert_eq!(unique(cleanup(stage, status, busy)), Ok(expected));
            }
        }
    }
}

#[test]
fn only_complete_fixed_sense_data_can_confirm_the_end_of_a_side() {
    // `SPC-3` sections 4.3.4.6 and 4.5.3 bound the declared length and the transfer.
    for additional in 0..=u8::MAX {
        let declared = usize::from(additional).saturating_add(8);
        for length in 0..=19 {
            let reply = Sense {
                length,
                additional,
                ..END_OF_SIDE
            };
            let expected = if (14..=252).contains(&declared) && length == declared.min(18) {
                Finding::Boundary
            } else {
                Finding::Invalid
            };
            assert_eq!(unique(diagnose(reply)), Ok(expected));
        }
    }
}

#[test]
fn the_three_recorded_diagnoses_have_different_consequences() {
    // The three-sheet trace has a temporary response at line 78, an end at 84, and an empty feeder at 159.
    let waiting = Sense {
        flags: 0x23,
        code: 0x80,
        qualifier: 0x13,
        ..END_OF_SIDE
    };
    let empty = Sense {
        flags: 3,
        code: 0x80,
        qualifier: 3,
        ..END_OF_SIDE
    };
    assert_eq!(unique(diagnose(waiting)), Ok(Finding::Pending));
    assert_eq!(unique(diagnose(END_OF_SIDE)), Ok(Finding::Boundary));
    assert_eq!(unique(diagnose(empty)), Ok(Finding::Empty));
    let first = Origin::Image {
        back: false,
        sequence: 0,
        stored: false,
    };
    let last = Origin::Image {
        back: false,
        sequence: 0,
        stored: true,
    };
    assert_eq!(
        unique(recover(first, Finding::Pending, 0)),
        Ok(Recovery::Retry)
    );
    assert_eq!(
        unique(recover(last, Finding::Boundary, 0)),
        Ok(Recovery::Dimensions)
    );
    assert_eq!(
        unique(recover(Origin::Feed, Finding::Empty, 0)),
        Ok(Recovery::EndStack)
    );
    assert_eq!(
        unique(recover(Origin::Other, Finding::Empty, 0)),
        Ok(Recovery::Abort)
    );
}

#[test]
fn the_same_sense_bytes_cannot_finish_a_partial_sheet_or_retry_stored_bytes() {
    for back in [false, true] {
        for stored in [false, true] {
            for sequence in 0..=255 {
                let source = Origin::Image {
                    back,
                    sequence,
                    stored,
                };
                for attempts in [0, 99, 100, 255] {
                    let outcome = |report| unique(recover(source, report, attempts));
                    assert_eq!(
                        outcome(Finding::Empty) == Ok(Recovery::EndStack),
                        !back && !stored && sequence == 0
                    );
                    assert_eq!(
                        outcome(Finding::Pending) == Ok(Recovery::Retry),
                        !stored && attempts < 100
                    );
                    assert_eq!(
                        outcome(Finding::Pending) == Ok(Recovery::DataLimit),
                        !stored && attempts >= 100
                    );
                    assert_eq!(outcome(Finding::Boundary), Ok(Recovery::Dimensions));
                    assert_eq!(outcome(Finding::Invalid), Ok(Recovery::Abort));
                    assert_eq!(outcome(Finding::Fault), Ok(Recovery::Abort));
                }
            }
        }
    }
}
