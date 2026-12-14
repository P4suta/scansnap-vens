//! The fixture holds a redacted recording of a duplex scan of three different sheets.
//! The session must replay it in feed order and write each side at the height that the scanner reported for it.

use vens_core::{
    Ipv4Address, MacAddress,
    discovery::Probe,
    job::{Pause, Summary},
    jpeg::frame_size,
    scan::Side,
};
use vens_emulator::{
    redact::{HOST_ADDRESS, HOST_MAC},
    session::replay_session,
};
use vens_net::trace::{self, Channel, Direction, Event};

const FIXTURE: &str = include_str!("../traces/three-duplex-sheets.trace");
const FIRST_SIDE_BUSY_REPLIES: usize = 14;

fn events() -> Vec<Event> {
    trace::parse(FIXTURE).unwrap_or_default()
}

#[test]
fn the_fixture_parses() {
    assert_eq!(trace::parse(FIXTURE).map(|events| events.len()), Ok(163));
}

#[test]
fn the_session_replays_three_sheets_in_feed_order_at_their_recorded_heights() {
    let replayed = replay_session(&events(), HOST_ADDRESS);
    assert_eq!(
        replayed.map(|replayed| (
            replayed.outcome,
            replayed
                .images
                .iter()
                .map(|(sheet, side, image)| (
                    *sheet,
                    *side,
                    frame_size(image).map(|size| size.height)
                ))
                .collect::<Vec<_>>(),
            replayed.finished,
        )),
        Some((
            Ok(Summary { sheets: 3 }),
            [
                (0, Side::Front, Ok(3648)),
                (0, Side::Back, Ok(3648)),
                (1, Side::Front, Ok(3656)),
                (1, Side::Back, Ok(3656)),
                (2, Side::Front, Ok(3648)),
                (2, Side::Back, Ok(3648)),
            ]
            .to_vec(),
            (true, true),
        ))
    );
}

fn interrupted_stack(
    recording: Option<Vec<Event>>,
    tail: &[u8],
) -> Option<vens_emulator::session::Outcome> {
    let recording = recording?;
    let run = replay_session(&recording, HOST_ADDRESS)?;
    let recorded = recording
        .iter()
        .filter(|event| event.channel != Channel::Discovery);
    assert_eq!(run.finished, (true, true));
    assert!(run.order.iter().eq(recorded));
    let sent = run
        .order
        .iter()
        .filter(|event| event.direction == Direction::Sent)
        .filter_map(|event| match event.channel {
            Channel::Command => event.bytes.get(48).copied(),
            Channel::Control => event.bytes.get(11).copied(),
            Channel::Discovery => None,
        })
        .collect::<Vec<_>>();
    assert!(sent.ends_with(tail), "{sent:?}");
    let saved = run
        .images
        .iter()
        .map(|(sheet, side, image)| (*sheet, *side, image.get(6).copied()))
        .collect::<Vec<_>>();
    assert_eq!(
        saved,
        [
            (0, Side::Front, Some(b'A')),
            (0, Side::Back, Some(b'B')),
            (1, Side::Front, Some(b'C')),
        ]
    );
    Some(run.outcome)
}

#[test]
fn a_repeated_front_requires_sense_before_ending_and_releasing() {
    use vens_core::{image::ChunkError, job::JobError};
    use vens_net::{
        scan::ScanError,
        session::{JobFailure, SessionError},
    };

    assert_eq!(
        interrupted_stack(vens_emulator::repeated_front(), &[0x28, 3, 0xd6, 0x12]),
        Some(Err(SessionError::Job(JobFailure::Scan {
            failure: ScanError::Job(JobError::Chunk(ChunkError::PageMismatch {
                expected: 3,
                actual: 2,
            })),
            release: Ok(()),
        })))
    );
}

#[test]
fn an_incomplete_back_ends_the_job_after_measurement_and_releases_the_scanner() {
    use vens_core::jpeg::JpegError;
    use vens_net::{
        scan::ScanError,
        session::{JobFailure, SessionError},
    };

    assert_eq!(
        interrupted_stack(
            vens_emulator::incomplete_back(),
            &[0x28, 3, 0x28, 0xd6, 0x12]
        ),
        Some(Err(SessionError::Job(JobFailure::Scan {
            failure: ScanError::Sink(JpegError::Truncated),
            release: Ok(()),
        })))
    );
}

#[test]
fn only_the_first_side_waits_through_busy_replies() {
    let pauses = replay_session(&events(), HOST_ADDRESS).map(|replayed| replayed.pauses);
    let busy = pauses
        .as_deref()
        .map(|pauses| pauses.iter().filter(|pause| **pause == Pause::Busy).count());
    let first_busy_run = pauses.as_deref().map(|pauses| {
        pauses
            .iter()
            .take_while(|pause| **pause == Pause::Busy)
            .count()
    });
    assert_eq!(
        (busy, first_busy_run),
        (Some(FIRST_SIDE_BUSY_REPLIES), Some(FIRST_SIDE_BUSY_REPLIES))
    );
}

#[test]
fn the_session_keeps_the_recorded_order_across_both_connections() {
    let recorded: Vec<Event> = events()
        .into_iter()
        .filter(|event| event.channel != Channel::Discovery)
        .collect();
    assert_eq!(
        replay_session(&events(), HOST_ADDRESS).map(|replayed| replayed.order),
        Some(recorded)
    );
}

#[test]
fn the_fixture_holds_one_keepalive_round_with_documentation_values() {
    let keepalive = Probe::keepalive(Ipv4Address::new(HOST_ADDRESS), MacAddress::new(HOST_MAC))
        .encode()
        .to_vec();
    let mut answer = b"VENS".to_vec();
    answer.extend_from_slice(&[0x80, 0x01]);
    answer.resize(12, 0);
    let discovery: Vec<(Direction, Vec<u8>)> = events()
        .into_iter()
        .filter(|event| event.channel == Channel::Discovery)
        .skip(2)
        .map(|event| (event.direction, event.bytes))
        .collect();
    assert_eq!(
        discovery,
        [
            (Direction::Sent, keepalive),
            (Direction::Received, answer.clone()),
            (Direction::Received, answer.clone()),
            (Direction::Received, answer),
        ]
        .to_vec()
    );
}
