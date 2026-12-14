use super::specification::{
    End, Finding, Origin, Position, Read, Recovery, Reply, Sense, Violation, diagnose, end, read,
    recover, unique,
};

// Compare the rule selector with a bit count for every table size in the profile.
// Rule outcomes may be equal even when their predicates overlap.
fn selection<const N: usize>(mask: u16, outcomes: &[u8; 9]) {
    let active = mask & ((1 << N) - 1);
    let rules: [(bool, u8); N] = core::array::from_fn(|i| (active & (1 << i) != 0, outcomes[i]));
    let expected = match active.count_ones() {
        0 => Err(Violation::Missing),
        1 => Ok(outcomes[active.trailing_zeros() as usize]),
        _ => Err(Violation::Overlap),
    };
    assert_eq!(unique(rules), expected);
}

#[kani::proof]
#[kani::unwind(12)]
fn rule_selection() {
    let mask: u16 = kani::any();
    let outcomes: [u8; 9] = kani::any();
    selection::<3>(mask, &outcomes);
    selection::<4>(mask, &outcomes);
    selection::<5>(mask, &outcomes);
    selection::<9>(mask, &outcomes);
    kani::cover!(mask == 0, "no matching predicates");
    kani::cover!(mask == 256, "only the last predicate matches");
    kani::cover!(
        mask == 257 && outcomes[0] == outcomes[8],
        "nonadjacent predicates with equal outcomes"
    );
}

#[kani::proof]
#[kani::unwind(7)]
fn preflight_partition() {
    use super::specification::{Feed, preflight};

    let length: usize = kani::any();
    let feed: u8 = kani::any();
    let chute: u8 = kani::any();
    let Ok(choice) = unique(preflight(length, feed, chute)) else {
        panic!("preflight rules must be exhaustive and disjoint");
    };
    assert_eq!(choice == Feed::Short, length < 48);
    assert_eq!(choice == Feed::Chute, length >= 48 && chute < 128);
    assert_eq!(
        choice == Feed::Slot,
        length >= 48 && chute >= 128 && feed >= 128
    );
    assert_eq!(
        choice == Feed::Empty,
        length >= 48 && chute >= 128 && feed < 128
    );
    assert_eq!(unique(preflight(length, feed, chute ^ 1)), Ok(choice));
    kani::cover!(
        choice == Feed::Short && chute == 0,
        "short status with apparent paper"
    );
    kani::cover!(choice == Feed::Chute && length == 49, "extra status byte");
    kani::cover!(
        choice == Feed::Chute && feed >= 128,
        "top chute before feed sensor"
    );
    kani::cover!(choice == Feed::Slot && chute == 0x81, "front slot and exit");
    kani::cover!(
        choice == Feed::Empty && chute == 0x81,
        "exit alone is empty"
    );
}

#[kani::proof]
#[kani::unwind(11)]
fn registration_partition() {
    use super::specification::{Registration, registration, station::Station};

    let length: usize = kani::any();
    let id: [u8; 8] = kani::any();
    let Ok(choice) = unique(registration(length, id)) else {
        panic!("registration rules must be exhaustive and disjoint");
    };
    let word = u64::from_be_bytes(id);
    assert_eq!(choice == Registration::Short, length < 48);
    kani::assert(
        (choice == Registration::Missing) == (length >= 48 && word == u64::MAX),
        "Only all eight FF bytes mean no registered host.",
    );
    if let Registration::Host(registered) = choice {
        kani::assert(
            length >= 48 && word != u64::MAX && registered == id,
            "A present registration must preserve all 64 bits.",
        );
        let station = Station {
            mac: kani::any(),
            address: kani::any(),
        };
        let reservation = station.reserve(registered, kani::any(), kani::any());
        kani::assert(
            reservation[108..116] == id,
            "The reservation must carry the exact registered identifier.",
        );
    }
    kani::cover!(
        length == 47 && word != u64::MAX,
        "registration requires complete status"
    );
    kani::cover!(
        length == 48 && word == u64::MAX,
        "all registration bits set"
    );
    kani::cover!(
        length == 64 && word == u64::MAX - 1,
        "one clear registration bit"
    );
    kani::cover!(length == 48 && word == 0, "zero registration is present");
}

#[kani::proof]
#[kani::unwind(5)]
fn height_partition() {
    use super::specification::{Height, dimensions};

    let bytes: [u8; 34] = kani::any();
    let length: usize = kani::any();
    let Ok(choice) = unique(dimensions(length, &bytes)) else {
        panic!("height rules must be exhaustive and disjoint");
    };
    let layout = length == 32 || length == 34;
    assert_eq!(choice == Height::BadLength, !layout);
    if layout {
        let base = length - 32;
        let lines = (u32::from(bytes[base + 12]) << 24)
            | (u32::from(bytes[base + 13]) << 16)
            | (u32::from(bytes[base + 14]) << 8)
            | u32::from(bytes[base + 15]);
        let fits = lines != 0 && lines >> 16 == 0;
        let expected = if fits {
            Height::Lines(lines)
        } else {
            Height::OutOfRange(lines)
        };
        kani::assert(
            choice == expected,
            "The measured height must fit in 1 to 65535 lines.",
        );
        kani::cover!(lines == 0, "no lines");
        kani::cover!(lines == 65536, "one line beyond JPEG");
        kani::cover!(length == 32 && lines == 9856, "bare receipt length");
        kani::cover!(
            length == 34 && bytes[0] == 255 && lines == 65535,
            "opaque size prefix"
        );
    }
    kani::cover!(length == 33, "no partial size prefix");
}

#[kani::proof]
#[kani::unwind(81)]
fn unique_top_chute_settings() {
    use super::specification::requests::{parameters, pre_read};

    // Existence alone wouldn't rule out a second, untested profile.
    let first: [u8; 32] = kani::any();
    let second: [u8; 32] = kani::any();
    if pre_read(&first) && pre_read(&second) {
        assert!(first == second);
        kani::cover!(first[10..12] == [0x43, 0x50], "one top chute pre-read");
    }
    let left: [u8; 80] = kani::any();
    let right: [u8; 80] = kani::any();
    if parameters(&left) && parameters(&right) {
        assert!(left == right);
        kani::cover!(
            left[6] == 0xc1 && left[48..50] == [0xa5, 0x43],
            "one automatic color window"
        );
    }
    if first[10..12] == [0x44, 0x10] {
        assert!(!pre_read(&first));
        kani::cover!(true, "different pre-read length");
    }
    if left[1] == 6 {
        assert!(!parameters(&left));
        kani::cover!(true, "front slot parameters");
    }
}

#[kani::proof]
#[kani::unwind(11)]
fn read_partition() {
    use super::specification::PrefixFault;

    let at: Position = kani::any();
    let reply: Reply = kani::any();
    let busy: u8 = kani::any();
    let Ok(choice) = unique(read(at, reply, busy)) else {
        panic!("image rules must be exhaustive and disjoint");
    };
    let number = (2 * u64::from(at.ordinal) + u64::from(at.back)) % 256;
    let identified =
        reply.length >= 2 && u64::from(reply.page) == number && reply.sequence == at.sequence;
    let valid_data = matches!(reply.status, 0 | 2) && identified;
    let accepted = matches!(choice, Read::Advance | Read::SequenceLimit | Read::Ask);
    assert_eq!(accepted && reply.length > 2, valid_data && reply.length > 2);
    let asks = matches!(choice, Read::Ask | Read::Reject { diagnose: true, .. });
    kani::assert(
        asks == (reply.status == 2),
        "Every checked image read requires sense even after a prefix error.",
    );
    assert_eq!(
        choice == Read::Ask,
        reply.status == 2 && (identified || reply.length == 0)
    );
    assert_eq!(
        choice == Read::Advance,
        reply.status == 0 && identified && at.sequence < 255
    );
    assert_eq!(
        choice == Read::SequenceLimit,
        reply.status == 0 && identified && at.sequence == 255
    );
    assert_eq!(choice == Read::Wait, reply.status == 8 && busy < 100);
    assert_eq!(choice == Read::BusyLimit, reply.status == 8 && busy >= 100);
    assert_eq!(choice == Read::Refused, !matches!(reply.status, 0 | 2 | 8));
    let rejected = |expected| matches!(choice, Read::Reject { fault, .. } if fault == expected);
    assert_eq!(
        rejected(PrefixFault::Short),
        matches!((reply.status, reply.length), (0, 0 | 1) | (2, 1))
    );
    if matches!(reply.status, 0 | 2) && reply.length >= 2 && !identified {
        assert_eq!(
            rejected(PrefixFault::WrongPage),
            u64::from(reply.page) != number
        );
        assert_eq!(
            rejected(PrefixFault::WrongSequence),
            u64::from(reply.page) == number
        );
    }
    kani::cover!(
        rejected(PrefixFault::Short) && reply.status == 2,
        "one byte on check"
    );
    kani::cover!(
        rejected(PrefixFault::WrongPage)
            && at.ordinal == 1
            && at.back
            && reply.page == 2
            && reply.status == 2,
        "repeated front on fourth side"
    );
    kani::cover!(
        rejected(PrefixFault::WrongSequence) && reply.status == 0,
        "out of order fragment"
    );
    kani::cover!(
        rejected(PrefixFault::WrongSequence) && reply.status == 2,
        "diagnosis after rejected sequence"
    );
    kani::cover!(
        choice == Read::Ask && at.sequence == 255 && reply.length > 2,
        "last fragment with final sequence"
    );
    kani::cover!(
        choice == Read::Advance && at.ordinal == 128 && !at.back && reply.page == 0,
        "page zero after wrap"
    );
    kani::cover!(choice == Read::SequenceLimit, "refuse sequence reuse");
    kani::cover!(
        choice == Read::Wait && reply.length == 34,
        "ignore busy bytes"
    );
    kani::cover!(choice == Read::BusyLimit, "bounded busy streak");
    kani::cover!(
        choice == Read::Refused && reply.status == u32::MAX,
        "unknown wire status"
    );
}

#[kani::proof]
#[kani::unwind(8)]
fn handoff_partition() {
    use super::specification::{
        Diagnosis, Exchange, Handoff, Inquiry, diagnosis, requests::Operation,
    };

    let inquiry: Inquiry = kani::any();
    let live = kani::any();
    let status = kani::any();
    let retries: u8 = kani::any();
    let Some(action) = inquiry.decide(live, status, retries) else {
        panic!("handoff rules must be exhaustive and disjoint");
    };
    let operation = match inquiry {
        Inquiry::Status => Operation::Status,
        Inquiry::Sense => Operation::Sense,
    };
    let Ok(diagnose) = unique(diagnosis(Exchange::Reserved(operation), status)) else {
        panic!("missing diagnosis rule");
    };
    assert_eq!(action == Handoff::Expired, !live);
    assert_eq!(
        action == Handoff::RequestSense,
        live && diagnose == Diagnosis::Request
    );
    assert_eq!(
        action == Handoff::Wait,
        live && status == 8 && retries < 100
    );
    assert_eq!(
        action == Handoff::InspectStatus,
        live && operation == Operation::Status && status == 0
    );
    if live && (status != 8 || retries >= 100) && inquiry == Inquiry::Sense {
        assert_eq!(action, Handoff::Refuse);
    }

    // A status check can add one diagnostic command, never a second one.
    let budget = |request, used: u8| {
        let attempts: u16 = if request == Inquiry::Status { 202 } else { 101 };
        attempts - u16::from(used.min(100))
    };
    let remaining = match action {
        Handoff::Wait => budget(inquiry, retries + 1),
        Handoff::RequestSense => budget(Inquiry::Sense, 0),
        Handoff::Expired | Handoff::InspectStatus | Handoff::Refuse => 0,
    };
    assert!(remaining < budget(inquiry, retries));
    kani::cover!(
        action == Handoff::Expired && inquiry == Inquiry::Sense,
        "expired before a diagnosis"
    );
    kani::cover!(remaining == 201, "first busy status leaves 201 attempts");
    kani::cover!(
        action == Handoff::RequestSense && retries == 100,
        "checked status on the last attempt"
    );
    kani::cover!(
        action == Handoff::Refuse && status == 8 && inquiry == Inquiry::Sense && retries == 100,
        "busy diagnosis reaches its limit"
    );
    kani::cover!(
        action == Handoff::Refuse && status == 0,
        "successful diagnosis still refuses the job"
    );
    kani::cover!(
        action == Handoff::Refuse && status == 0x10008 && retries == 0,
        "unknown status with busy low bits"
    );
}

#[kani::proof]
#[kani::unwind(11)]
fn diagnosis_partition() {
    use super::specification::{
        Action, Cleanup, Diagnosis, Exchange, cleanup, diagnosis, requests::Operation,
    };

    let exchange: Exchange = kani::any();
    let status: u32 = kani::any();
    let busy: u8 = kani::any();
    let Ok(choice) = unique(diagnosis(exchange, status)) else {
        panic!("diagnosis rules must be exhaustive and disjoint");
    };
    let request = choice == Diagnosis::Request;
    assert_eq!(choice == Diagnosis::Unchecked, status != 2);
    match exchange {
        Exchange::UnreservedStatus => {
            kani::assert(
                !request,
                "A sense request before reservation would close the connection.",
            );
            kani::cover!(status == 2, "checked status without a reservation");
        }
        Exchange::Reserved(Operation::Sense) => {
            kani::assert(
                !request,
                "A failed sense request must stop the diagnostic chain.",
            );
            for pending in [Cleanup::ReadSense, Cleanup::EndSense] {
                let Ok(action) = unique(cleanup(pending, status, busy)) else {
                    panic!("missing response to diagnosis");
                };
                assert_ne!(action, Action::DiagnoseEnd);
            }
            kani::cover!(status == 2, "checked diagnosis cannot recurse");
        }
        Exchange::Reserved(operation) => {
            assert_eq!(request, status == 2);
            if let Operation::Image { page, sequence } = operation {
                let at = Position {
                    ordinal: u32::from(page / 2),
                    back: page % 2 == 1,
                    sequence,
                };
                let reply = Reply {
                    status,
                    ..kani::any::<Reply>()
                };
                let Ok(rule) = unique(read(at, reply, busy)) else {
                    panic!("missing image decision");
                };
                assert_eq!(
                    request,
                    matches!(rule, Read::Ask | Read::Reject { diagnose: true, .. })
                );
                kani::cover!(
                    request && matches!(rule, Read::Reject { .. }),
                    "invalid checked image"
                );
            }
            if operation == Operation::End {
                let outcome = unique(end(status, busy, kani::any()));
                let failed = unique(cleanup(Cleanup::End, status, busy));
                assert_eq!(outcome == Ok(End::Ask), request);
                assert_eq!(failed == Ok(Action::DiagnoseEnd), request);
                kani::cover!(request && busy == 100, "checked end after busy replies");
            }
            kani::cover!(
                request && operation == Operation::Status,
                "checked status with a reservation"
            );
            kani::cover!(status == 0x102, "high status bits are significant");
        }
    }
}

#[kani::proof]
#[kani::unwind(7)]
fn sense_partition() {
    let sense: Sense = kani::any();
    let Ok(finding) = unique(diagnose(sense)) else {
        panic!("sense rules must be exhaustive and disjoint");
    };
    let current = sense.response & 127 == 0x70;
    let returned = (usize::from(sense.additional) + 8).min(18);
    let valid = current && sense.additional <= 244 && returned >= 14 && sense.length == returned;
    let key = sense.flags % 16;
    let codes = (key, sense.code, sense.qualifier);
    kani::assert(
        (finding != Finding::Invalid) == valid,
        "Current fixed sense must declare 6 to 244 additional bytes and match the 18-byte allocation limit.",
    );
    assert_eq!(finding == Finding::Empty, valid && codes == (3, 128, 3));
    assert_eq!(finding == Finding::Pending, valid && codes == (3, 128, 19));
    assert_eq!(
        finding == Finding::Boundary,
        valid && key == 0 && sense.flags & 64 != 0
    );
    kani::cover!(
        finding == Finding::Invalid && codes == (3, 128, 3) && !current,
        "foreign format with empty bytes"
    );
    kani::cover!(
        finding == Finding::Empty && sense.response == 0xf0,
        "current exhaustion"
    );
    kani::cover!(
        finding == Finding::Boundary && sense.flags == 0x60,
        "end with residual"
    );
    kani::cover!(
        finding == Finding::Pending && sense.flags == 0x23,
        "pending with residual"
    );
    kani::cover!(
        finding == Finding::Fault && sense.flags == 0x43,
        "error overrides end flag"
    );
}

#[kani::proof]
#[kani::unwind(7)]
fn feeder_partition() {
    use super::specification::FeederNotice::{CheckCover, CheckOverlap, Empty, Jam, Unspecified};

    let sense: Sense = kani::any();
    let Some(notice) = sense.feeder() else {
        panic!("feeder rules must be exhaustive and disjoint");
    };
    let current = sense.response & 127 == 112;
    let length = (usize::from(sense.additional) + 8).min(18);
    let valid = current && (6..=244).contains(&sense.additional) && sense.length == length;
    let paper = valid && sense.flags % 16 == 3 && sense.code == 128;
    kani::assert(
        (notice == Jam) == (paper && sense.qualifier == 1),
        "A jam requires and follows from a valid 3/80/01 report.",
    );
    kani::assert(
        (notice == CheckCover) == (paper && sense.qualifier == 2),
        "A cover warning requires and follows from a valid 3/80/02 report.",
    );
    kani::assert(
        (notice == Empty) == (paper && sense.qualifier == 3),
        "An empty feeder requires and follows from a valid 3/80/03 report.",
    );
    kani::assert(
        (notice == CheckOverlap) == (paper && sense.qualifier == 7),
        "An overlap warning requires and follows from a valid 3/80/07 report.",
    );
    kani::assert(
        (notice == Unspecified) == (!paper || !matches!(sense.qualifier, 1..=3 | 7)),
        "All remaining replies must leave the feeder diagnosis unspecified.",
    );
    kani::cover!(notice == Jam && sense.flags == 0x23, "jam with residual");
    kani::cover!(
        notice == CheckCover && sense.length == 14,
        "cover suggestion at minimum length"
    );
    kani::cover!(
        notice == Empty && sense.additional == 244,
        "empty feeder at allocation limit"
    );
    kani::cover!(
        notice == CheckOverlap && sense.flags == 0x43,
        "overlap suggestion with end flag"
    );
    let vendor = sense.flags == 3 && sense.code == 128 && sense.additional == 10;
    kani::cover!(
        notice == Unspecified
            && vendor
            && sense.response == 0x71
            && sense.length == 18
            && sense.qualifier == 1,
        "deferred jam ignored"
    );
    kani::cover!(
        notice == Unspecified && vendor && current && sense.length == 17 && sense.qualifier == 7,
        "truncated overlap ignored"
    );
    kani::cover!(
        notice == Unspecified && paper && sense.qualifier == 255,
        "unknown paper qualifier ignored"
    );
}

#[kani::proof]
#[kani::unwind(7)]
fn recovery_partition() {
    let origin: Origin = kani::any();
    let finding: Finding = kani::any();
    let attempts: u8 = kani::any();
    let Ok(choice) = unique(recover(origin, finding, attempts)) else {
        panic!("recovery rules must be exhaustive and disjoint");
    };
    match origin {
        Origin::Feed => assert_eq!(
            choice,
            if finding == Finding::Empty {
                Recovery::EndStack
            } else {
                Recovery::Abort
            }
        ),
        Origin::Other => assert_eq!(choice, Recovery::Abort),
        Origin::Image {
            back,
            sequence,
            stored,
        } => {
            assert_eq!(
                choice == Recovery::EndStack,
                finding == Finding::Empty && !back && sequence == 0 && !stored
            );
            assert_eq!(choice == Recovery::Dimensions, finding == Finding::Boundary);
            assert_eq!(
                choice == Recovery::Retry,
                finding == Finding::Pending && !stored && attempts < 100
            );
            assert_eq!(
                choice == Recovery::DataLimit,
                finding == Finding::Pending && !stored && attempts >= 100
            );
            kani::cover!(choice == Recovery::EndStack, "empty first front");
            kani::cover!(
                choice == Recovery::Abort && finding == Finding::Empty && back,
                "empty back is incomplete"
            );
            kani::cover!(
                choice == Recovery::Abort && finding == Finding::Pending && stored,
                "no retry after data"
            );
        }
    }
    kani::cover!(choice == Recovery::Dimensions, "end permits dimensions");
    kani::cover!(
        choice == Recovery::EndStack && origin == Origin::Feed,
        "empty feed"
    );
    kani::cover!(
        choice == Recovery::Retry && attempts == 99,
        "last data retry"
    );
    kani::cover!(
        choice == Recovery::DataLimit && attempts == 100,
        "exhausted data retries"
    );
    kani::cover!(
        choice == Recovery::Abort && origin == Origin::Other,
        "refusal stays a failure"
    );
}

#[kani::proof]
#[kani::unwind(7)]
fn end_partition() {
    let status: u32 = kani::any();
    let busy: u8 = kani::any();
    let failed = kani::any();
    let Ok(choice) = unique(end(status, busy, failed)) else {
        panic!("end rules must be exhaustive and disjoint");
    };
    assert_eq!(choice == End::Complete, !failed && status == 0);
    assert_eq!(choice == End::Wait, busy < 100 && status == 8);
    assert_eq!(choice == End::Ask, status == 2);
    if matches!(choice, End::Preserve | End::Fail) {
        assert_eq!(choice == End::Preserve, failed);
    }
    kani::cover!(
        choice == End::Ask && !failed,
        "refused end after exhaustion"
    );
    kani::cover!(choice == End::Wait && failed, "busy after failure");
    kani::cover!(
        choice == End::Preserve && status == 0,
        "cleanup cannot erase an error"
    );
    kani::cover!(
        choice == End::Fail && busy == 100 && status == 8,
        "end retry limit"
    );
    kani::cover!(choice == End::Complete, "successful end");
}

#[kani::proof]
#[kani::unwind(7)]
fn cleanup_partition() {
    use super::specification::{Action, Cleanup, cleanup};

    // Each remaining command can have an initial attempt and up to 100 retries.
    let budget = |pending, busy: u8| {
        let commands: u16 = match pending {
            Cleanup::ReadSense => 3,
            Cleanup::End => 2,
            Cleanup::EndSense => 1,
        };
        101 * commands - u16::from(busy.min(100))
    };
    let pending: Cleanup = kani::any();
    let status: u32 = kani::any();
    let busy: u8 = kani::any();
    let Ok(action) = unique(cleanup(pending, status, busy)) else {
        panic!("cleanup rules must be exhaustive and disjoint");
    };
    assert_eq!(action == Action::Wait, status == 8 && busy < 100);
    match pending {
        Cleanup::ReadSense => kani::assert(
            matches!(action, Action::Wait | Action::SendEnd),
            "After diagnosing a rejected image, the host must retry a busy diagnosis or end the job.",
        ),
        Cleanup::End => {
            let expected = match unique(end(status, busy, true)) {
                Ok(End::Wait) => Action::Wait,
                Ok(End::Ask) => Action::DiagnoseEnd,
                Ok(End::Preserve) => Action::Report,
                _ => panic!("end command lost the initial error"),
            };
            assert_eq!(action, expected);
        }
        Cleanup::EndSense => assert!(matches!(action, Action::Wait | Action::Report)),
    }
    let remaining = match action {
        Action::Wait => budget(pending, busy + 1),
        Action::SendEnd => budget(Cleanup::End, 0),
        Action::DiagnoseEnd => budget(Cleanup::EndSense, 0),
        Action::Report => 0,
    };
    assert!(remaining < budget(pending, busy));
    assert!(budget(pending, busy) <= 303);
    kani::cover!(remaining == 302, "longest cleanup after first busy");
    kani::cover!(
        action == Action::SendEnd && busy == 100 && status == 8,
        "end after busy diagnosis"
    );
    kani::cover!(
        action == Action::DiagnoseEnd && busy == 100,
        "last end attempt needs sense"
    );
    kani::cover!(
        action == Action::Report && status == 2,
        "no recursive diagnosis"
    );
    kani::cover!(
        remaining == 0 && busy == 100 && status == 8,
        "cleanup budget exhausted"
    );
}
