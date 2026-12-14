use super::{
    Fault, FeederFault, JobError, Refusal, ScanError, prepare_refusal, recheck_refusal, scan_fault,
};
use vens_core::{
    command::{ReplyHeader, ScsiStatus},
    job::{FeederNotice, Sense},
    sense,
};
use vens_escl::{
    bridge::{Bridge, Conflict, Effect, Input, Moment, Request, Response, Unavailable},
    settings::{Requested, accept},
    uuid::Uuid,
};
use vens_net::session::{PrepareError, RecheckError};

fn refused(reason: Refusal) -> Response<u8> {
    let now = Moment::from_millis(0);
    let bridge = Bridge::<(), u8, 2>::new(Uuid::from_bytes([0; 16]), [0; 16]);
    let (starting, _) = bridge.handle(
        Input::Request {
            request: Request::CreateJob(accept(&Requested::default())),
            responder: (),
        },
        now,
    );
    let (_, effects) = starting.handle(Input::Refused(reason), now);
    match effects.single() {
        Effect::Observation { observation, .. } => Response::Conflict(observation.conflict()),
        Effect::Reply { response, .. } => response,
        _ => panic!("the bridge must answer the job request"),
    }
}

#[kani::proof]
#[kani::unwind(17)]
fn command_refusal() {
    let raw: u32 = kani::any();
    kani::assume(raw != 0);
    let mut frame = [0; 40];
    frame[..4].copy_from_slice(&40_u32.to_be_bytes());
    frame[4..8].copy_from_slice(b"VENS");
    frame[12..16].copy_from_slice(&raw.to_be_bytes());
    let Ok(header) = ReplyHeader::decode(&frame) else {
        panic!("valid command reply rejected")
    };
    let status = match raw {
        2 => ScsiStatus::CheckCondition,
        8 => ScsiStatus::Busy,
        _ => ScsiStatus::Unrecognized(raw),
    };
    assert_eq!(header.status(), status);

    let expected = if raw == 8 {
        Refusal::Busy
    } else {
        Refusal::Unreachable
    };
    let before = prepare_refusal(&PrepareError::<()>::StatusRefused(status));
    kani::assert(
        before == expected,
        "Only the exact BUSY status may report scanner contention.",
    );
    let Some(held) = recheck_refusal(&RecheckError::<()>::Status(PrepareError::StatusRefused(
        status,
    ))) else {
        panic!("a command status cannot represent expiry")
    };
    assert_eq!(held, expected);
    let Some(diagnosis) = recheck_refusal(&RecheckError::<()>::SenseRefused(status)) else {
        panic!("a diagnosis status cannot represent expiry")
    };
    assert_eq!(diagnosis, expected);

    let missing_registration: bool = kani::any();
    let reason = if missing_registration {
        Refusal::Unregistered
    } else {
        before
    };
    let response = refused(reason);
    let (expected_response, http) = match reason {
        Refusal::Unregistered => (Response::Conflict(Conflict::Unregistered), 409),
        Refusal::Busy => (Response::Unavailable(Unavailable::ScannerBusy), 503),
        Refusal::Unreachable => (Response::Unavailable(Unavailable::ScannerUnreachable), 503),
        _ => panic!("unexpected command refusal"),
    };
    assert_eq!(response, expected_response);
    assert_eq!(crate::http::status(&response).0, http);
    kani::cover!(
        !missing_registration && raw == 2,
        "checked status is unreachable before reservation"
    );
    kani::cover!(
        !missing_registration && raw == 8,
        "busy status gives service unavailable"
    );
    kani::cover!(
        !missing_registration && raw == 0x0001_0008,
        "busy low bits do not hide an unknown status"
    );
    kani::cover!(
        missing_registration && raw == u32::MAX,
        "missing registration gives conflict"
    );
}

#[kani::proof]
#[kani::unwind(17)]
fn feeder_diagnosis() {
    let bytes: [u8; 64] = kani::any();
    let length: usize = kani::any();
    kani::assume(length <= bytes.len());
    let report = Sense {
        length,
        response: bytes[0],
        flags: bytes[2],
        additional: bytes[7],
        code: bytes[12],
        qualifier: bytes[13],
    };
    let Some(notice) = report.feeder() else {
        panic!("one feeder rule must apply");
    };
    let decoded = sense::decode(&bytes[..length]);
    let (check, failed) = match decoded {
        Ok(condition) => (
            RecheckError::<()>::CheckCondition(condition),
            JobError::Condition(condition),
        ),
        Err(error) => (RecheckError::InvalidSense(error), JobError::Sense(error)),
    };
    let (reason, fault) = match notice {
        FeederNotice::Jam => (Refusal::Feeder(FeederFault::Jam), Fault::Jam),
        FeederNotice::CheckCover => (Refusal::Feeder(FeederFault::CoverOpen), Fault::CoverOpen),
        FeederNotice::Empty => (Refusal::NoPaper, Fault::Scanner),
        FeederNotice::CheckOverlap => (Refusal::Feeder(FeederFault::DoubleFeed), Fault::DoubleFeed),
        FeederNotice::Unspecified => (Refusal::Unreachable, Fault::Scanner),
    };
    let Some(actual) = recheck_refusal(&check) else {
        panic!("a sense reply cannot represent expiry");
    };
    kani::assert(
        actual == reason,
        "The paper check must report the specified reason.",
    );
    // The recovery rules decide whether an active scan fails at all.
    kani::assert(
        scan_fault(&ScanError::<(), ()>::Job(failed)) == fault,
        "A failed scan must preserve the specified feeder fault.",
    );
    let response = refused(actual);
    let (expected, status) = match notice {
        FeederNotice::Unspecified => (Response::Unavailable(Unavailable::ScannerUnreachable), 503),
        FeederNotice::Empty => (Response::Conflict(Conflict::NoPaper), 409),
        _ => (Response::Conflict(Conflict::Failed(fault)), 409),
    };
    assert_eq!(response, expected);
    assert_eq!(crate::http::status(&response).0, status);
    kani::cover!(
        notice == FeederNotice::Jam && length == 18,
        "jam blocks creation"
    );
    kani::cover!(
        notice == FeederNotice::CheckCover && length == 14,
        "short cover report blocks creation"
    );
    kani::cover!(
        notice == FeederNotice::CheckOverlap && report.flags == 0x43,
        "overlap with end flag blocks creation"
    );
    kani::cover!(
        notice == FeederNotice::Empty && report.response == 0xf0,
        "empty feeder blocks creation"
    );
    kani::cover!(
        decoded.is_err() && length == 64 && status == 503,
        "overlong diagnosis gives no hint"
    );
    kani::cover!(
        decoded.is_ok() && report.qualifier == 7 && report.code != 128 && status == 503,
        "foreign code gives no overlap hint"
    );
}
