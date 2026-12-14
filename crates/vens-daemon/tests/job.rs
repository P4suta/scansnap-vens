//! The job thread reports the reservation, each page, and the scan result to the server.
//! A refusal before the reserve frees the job request at once, and the scanner stays free for its other hosts.
//! The occupied, unregistered, jammed, and silent cases change recorded replies, because the scanner never showed them during the recordings.

use std::{
    net::Ipv4Addr,
    sync::atomic::{AtomicU64, Ordering},
};

use vens_core::{job::Pause, jpeg::frame_size, keepalive::Elapsed};
use vens_daemon::job::{JobEvent, Report, run_job};
use vens_emulator::network::FixtureNetwork;
use vens_escl::{
    bridge::{Conflict, Ending, Fault, FeederFault, Refusal, Side},
    document::{AdfState, ScannerStatus},
};
use vens_net::{
    scan::Clock,
    trace::{self, Channel, Event},
};

const THREE_SHEETS: &str =
    include_str!("../../../fixtures/emulator/traces/three-duplex-sheets.trace");
const ONE_SHEET: &str = include_str!("../../../fixtures/emulator/traces/one-duplex-sheet.trace");
const EMPTY_CHUTE: &str = include_str!("../../../fixtures/emulator/traces/empty-chute.trace");
const STATUS_REPLY: usize = 6;
const RESERVE_REPLY: usize = 8;
const LAST_SENSE: usize = 158;
const RELEASE_REPLY: usize = 162;
const HOST_ID: usize = 0x20;
const RESULT: usize = 8;
const QUALIFIER: usize = 13;
const ONE_SHEET_FRONT_IMAGE: usize = 76;
const ONE_SHEET_LAST_SENSE: usize = 96;
const ONE_SHEET_RELEASE_REPLY: usize = 100;
/// The height field follows the two leading bytes and the comment segment in the recorded front image.
const FRAME_HEIGHT: usize = 28;

#[derive(Default)]
struct Reports(Vec<JobEvent>);

impl Report for Reports {
    fn report(&mut self, event: JobEvent) {
        self.0.push(event);
    }
}

/// An event with each page reduced to whether its image has a readable frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    Reserved,
    Abandoned,
    Refused(Refusal),
    Page(Side, bool),
    Finished(Ending, bool),
}

fn events(fixture: &str) -> Vec<Event> {
    trace::parse(fixture).unwrap_or_default()
}

fn changed(fixture: &str, index: usize, offset: usize, bytes: &[u8]) -> Vec<Event> {
    let mut events = events(fixture);
    if let Some(event) = events.get_mut(index) {
        event
            .bytes
            .iter_mut()
            .skip(offset)
            .zip(bytes)
            .for_each(|(slot, byte)| *slot = *byte);
    }
    events
}

fn silent() -> Vec<Event> {
    let recorded = events(THREE_SHEETS);
    let mut discovery = recorded
        .iter()
        .filter(|event| event.channel == Channel::Discovery)
        .take(2);
    let probe = discovery.next().cloned();
    let reply = discovery.next().cloned();
    std::iter::repeat_n(probe, 21)
        .chain([reply])
        .flatten()
        .collect()
}

fn seen(events: Vec<Event>) -> Option<Vec<Seen>> {
    let mut network = FixtureNetwork::new(events)?;
    let mut reports = Reports::default();
    run_job(&mut network, Ipv4Addr::BROADCAST, &mut reports);
    Some(
        reports
            .0
            .into_iter()
            .map(|event| match event {
                JobEvent::Reserved => Seen::Reserved,
                JobEvent::Abandoned { .. } => Seen::Abandoned,
                JobEvent::Refused { refusal, .. } => Seen::Refused(refusal),
                JobEvent::Page { side, page } => Seen::Page(side, frame_size(&page).is_ok()),
                JobEvent::Finished { ending, detail } => Seen::Finished(ending, detail.is_some()),
            })
            .collect(),
    )
}

fn duplex(sheets: usize) -> Vec<Seen> {
    std::iter::repeat_n(
        [Seen::Page(Side::Front, true), Seen::Page(Side::Back, true)],
        sheets,
    )
    .flatten()
    .collect()
}

fn scanned(sheets: usize, ending: Seen) -> Vec<Seen> {
    [[Seen::Reserved].to_vec(), duplex(sheets), [ending].to_vec()].concat()
}

#[test]
fn a_recorded_stack_reports_the_reserve_each_page_and_the_end() {
    assert_eq!(
        seen(events(THREE_SHEETS)),
        Some(scanned(3, Seen::Finished(Ending::Completed, false)))
    );
}

#[test]
fn a_client_that_departs_before_reserve_or_declines_creation_gets_no_pages() {
    struct Closed {
        waiting_checks: u8,
        reserved: bool,
        reports: Vec<JobEvent>,
    }

    impl Report for Closed {
        fn report(&mut self, event: JobEvent) {
            self.reports.push(event);
        }

        fn client_waiting(&mut self) -> bool {
            let remaining = self.waiting_checks;
            self.waiting_checks = remaining.saturating_sub(1);
            remaining > 0
        }

        fn created(&mut self, _: impl FnMut()) -> bool {
            self.reserved = true;
            false
        }
    }

    let outcome = |waiting_checks, script| {
        let mut network = FixtureNetwork::new(script)?;
        let mut report = Closed {
            waiting_checks,
            reserved: false,
            reports: Vec::new(),
        };
        run_job(&mut network, Ipv4Addr::BROADCAST, &mut report);
        match report.reports.as_slice() {
            [JobEvent::Abandoned { detail }] => Some((report.reserved, detail.is_some())),
            _ => None,
        }
    };
    let occupied = changed(ONE_SHEET, RESERVE_REPLY, RESULT, &(-4_i32).to_be_bytes());
    assert_eq!(outcome(0, occupied.clone()), Some((false, false)));
    assert_eq!(outcome(1, occupied), Some((false, false)));
    assert_eq!(outcome(3, events(ONE_SHEET)), Some((true, false)));
    let refused_release = changed(
        ONE_SHEET,
        ONE_SHEET_RELEASE_REPLY,
        RESULT,
        &(-1_i32).to_be_bytes(),
    );
    assert_eq!(outcome(3, refused_release), Some((true, true)));
}

#[test]
fn a_client_departing_during_handoff_stops_before_a_busy_retry() {
    struct Departing {
        waiting_checks: u8,
        reports: Vec<JobEvent>,
    }

    impl Report for Departing {
        fn report(&mut self, event: JobEvent) {
            self.reports.push(event);
        }

        fn client_waiting(&mut self) -> bool {
            let remaining = self.waiting_checks;
            self.waiting_checks = remaining.saturating_sub(1);
            remaining > 0
        }
    }

    let result = (|| {
        let recorded = events(ONE_SHEET);
        let busy = changed(ONE_SHEET, 5, 12, &8_u32.to_be_bytes());
        let mut script = recorded.get(..=RESERVE_REPLY)?.to_vec();
        script.extend_from_slice(busy.get(4..=STATUS_REPLY)?);
        script.extend_from_slice(recorded.get(99..=ONE_SHEET_RELEASE_REPLY)?);
        let mut network = FixtureNetwork::new(script)?;
        let mut connected = vens_net::operation::open(&mut network, Ipv4Addr::BROADCAST).ok()?;
        let prepared = connected.prepare().ok()?;
        let reserved = connected.reserve(prepared).ok()?;
        let mut report = Departing {
            waiting_checks: 2,
            reports: Vec::new(),
        };
        vens_daemon::job::run_reserved(reserved, &mut report);
        Some(report.reports)
    })();
    assert!(
        matches!(
            result.as_deref(),
            Some([JobEvent::Abandoned { detail: None }])
        ),
        "{result:?}"
    );
}

#[test]
fn a_keepalive_failure_completes_the_job_with_a_detail() {
    assert_eq!(
        seen(events(ONE_SHEET)),
        Some(scanned(1, Seen::Finished(Ending::Completed, true)))
    );
}

#[test]
fn an_empty_chute_is_refused_before_the_reserve() {
    assert_eq!(
        seen(events(EMPTY_CHUTE)),
        Some([Seen::Refused(Refusal::NoPaper)].to_vec())
    );
}

#[test]
fn a_busy_status_before_reserve_reports_contention_without_a_diagnosis() {
    for (status, expected) in [
        (8_u32, Refusal::Busy),
        (2, Refusal::Unreachable),
        (0x10008, Refusal::Unreachable),
    ] {
        assert_eq!(
            seen(changed(ONE_SHEET, 5, 12, &status.to_be_bytes())),
            Some([Seen::Refused(expected)].to_vec())
        );
    }
}

#[test]
fn a_scanner_held_by_another_host_is_busy() {
    assert_eq!(
        seen(changed(
            ONE_SHEET,
            RESERVE_REPLY,
            RESULT,
            &(-4_i32).to_be_bytes()
        )),
        Some([Seen::Refused(Refusal::Busy)].to_vec())
    );
}

#[test]
fn a_silent_scanner_is_unreachable_and_an_unregistered_one_needs_pairing() {
    assert_eq!(
        [
            seen(silent()),
            seen(changed(THREE_SHEETS, STATUS_REPLY, HOST_ID, &[0xFF; 8])),
        ],
        [
            Some([Seen::Refused(Refusal::Unreachable)].to_vec()),
            Some([Seen::Refused(Refusal::Unregistered)].to_vec()),
        ]
    );
}

/// Runs a job and keeps the frame height of each page and the detail of the end.
fn heights_and_detail(events: Vec<Event>) -> Option<(Vec<Option<u16>>, Option<String>)> {
    let mut network = FixtureNetwork::new(events)?;
    let mut reports = Reports::default();
    run_job(&mut network, Ipv4Addr::BROADCAST, &mut reports);
    let mut heights = Vec::new();
    let mut ending = None;
    for event in reports.0 {
        match event {
            JobEvent::Page { page, .. } => {
                heights.push(frame_size(&page).ok().map(|frame| frame.height));
            }
            JobEvent::Finished { detail, .. } => ending = detail,
            JobEvent::Reserved | JobEvent::Refused { .. } | JobEvent::Abandoned { .. } => {}
        }
    }
    Some((heights, ending))
}

#[test]
fn each_page_takes_the_real_height_from_the_pixel_size_reply() {
    let padded_front = changed(
        ONE_SHEET,
        ONE_SHEET_FRONT_IMAGE,
        FRAME_HEIGHT,
        &[0x29, 0x50],
    );
    assert_eq!(
        heights_and_detail(padded_front).map(|(heights, _)| heights),
        Some([Some(3648), Some(3648)].to_vec())
    );
}

#[test]
fn a_failed_job_keeps_its_keepalive_failure_in_the_detail() {
    let jammed = changed(ONE_SHEET, ONE_SHEET_LAST_SENSE, QUALIFIER, &[0x01]);
    assert_eq!(
        heights_and_detail(jammed)
            .and_then(|(_, detail)| detail)
            .map(|detail| (
                detail.contains("PaperJam"),
                detail.contains("keepalive failed")
            )),
        Some((true, true))
    );
}

#[test]
fn an_unfinished_second_back_stops_delivery_after_three_pages() {
    let events = vens_emulator::incomplete_back();
    assert_eq!(
        events.clone().and_then(seen).as_deref(),
        Some(
            [
                Seen::Reserved,
                Seen::Page(Side::Front, true),
                Seen::Page(Side::Back, true),
                Seen::Page(Side::Front, true),
                Seen::Finished(Ending::Failed(Fault::Scanner), true),
            ]
            .as_slice()
        )
    );
    assert_eq!(
        events
            .and_then(heights_and_detail)
            .and_then(|(_, detail)| detail)
            .map(|detail| (
                detail.contains("Sink(Truncated)"),
                detail.contains("release: Ok(())")
            )),
        Some((true, true))
    );
}

#[test]
fn a_jam_ends_the_job_with_its_fault_after_the_scanned_pages() {
    assert_eq!(
        seen(changed(THREE_SHEETS, LAST_SENSE, QUALIFIER, &[0x01])),
        Some(scanned(3, Seen::Finished(Ending::Failed(Fault::Jam), true)))
    );
}

#[test]
fn a_cover_warning_preserves_the_delivered_pages_and_names_the_fault() {
    assert_eq!(
        seen(changed(THREE_SHEETS, LAST_SENSE, QUALIFIER, &[2])),
        Some(scanned(
            3,
            Seen::Finished(Ending::Failed(Fault::CoverOpen), true)
        ))
    );
}

#[test]
fn a_double_feed_ends_the_job_with_its_fault_after_the_scanned_pages() {
    assert_eq!(
        seen(changed(THREE_SHEETS, LAST_SENSE, QUALIFIER, &[0x07])),
        Some(scanned(
            3,
            Seen::Finished(Ending::Failed(Fault::DoubleFeed), true)
        ))
    );
}

#[test]
fn a_refused_release_after_a_good_scan_keeps_the_pages_and_names_the_refusal() {
    assert_eq!(
        seen(changed(
            THREE_SHEETS,
            RELEASE_REPLY,
            RESULT,
            &(-1_i32).to_be_bytes()
        )),
        Some(scanned(3, Seen::Finished(Ending::Completed, true)))
    );
}

fn checked_handoff<C: Clock>(
    clock: impl FnMut() -> C,
    busy_status: usize,
    busy_sense: usize,
) -> Option<Vec<JobEvent>> {
    diagnosed_handoff(clock, busy_status, busy_sense, 1)
}

fn diagnosed_handoff<C: Clock>(
    clock: impl FnMut() -> C,
    busy_status: usize,
    busy_sense: usize,
    qualifier: u8,
) -> Option<Vec<JobEvent>> {
    let diagnosis = changed(ONE_SHEET, ONE_SHEET_LAST_SENSE, QUALIFIER, &[qualifier]);
    handoff_with_reply(clock, busy_status, busy_sense, &diagnosis)
}

fn handoff_with_reply<C: Clock>(
    clock: impl FnMut() -> C,
    busy_status: usize,
    busy_sense: usize,
    diagnosis: &[Event],
) -> Option<Vec<JobEvent>> {
    let recorded = events(ONE_SHEET);
    let checked = changed(ONE_SHEET, 5, 12, &2_u32.to_be_bytes());
    let mut script = recorded.get(..=RESERVE_REPLY)?.to_vec();
    let busy = changed(ONE_SHEET, 5, 12, &8_u32.to_be_bytes());
    for _ in 0..busy_status {
        script.extend_from_slice(busy.get(4..=STATUS_REPLY)?);
    }
    script.extend_from_slice(checked.get(4..=STATUS_REPLY)?);
    let busy = changed(ONE_SHEET, 95, 12, &8_u32.to_be_bytes());
    for _ in 0..busy_sense {
        script.extend_from_slice(busy.get(94..=ONE_SHEET_LAST_SENSE)?);
    }
    script.extend_from_slice(diagnosis.get(94..=ONE_SHEET_LAST_SENSE)?);
    script.extend_from_slice(recorded.get(99..=ONE_SHEET_RELEASE_REPLY)?);
    let mut network = FixtureNetwork::with_clock(script, clock)?;
    let mut connected = vens_net::operation::open(&mut network, Ipv4Addr::BROADCAST).ok()?;
    let prepared = connected.prepare().ok()?;
    let reserved = connected.reserve(prepared).ok()?;
    let mut reports = Reports::default();
    vens_daemon::job::run_reserved(reserved, &mut reports);
    Some(reports.0)
}

// Sections 7.3 and 8.1 distinguish the first status command from a check after reservation.
#[test]
fn a_checked_status_on_a_button_reservation_reports_the_diagnosis_before_release() {
    let now = AtomicU64::new(0);
    let result = checked_handoff(|| Manual(&now), 0, 0);
    assert!(
        matches!(result.as_deref(),
            Some([JobEvent::Refused { refusal: Refusal::Feeder(FeederFault::Jam), detail }])
                if detail.contains("CheckCondition") && detail.contains("PaperJam") && detail.contains("Ok(())")
        ),
        "{result:?}"
    );
}

fn handoff_response(events: &[JobEvent]) -> Option<(Conflict, Vec<u8>, ScannerStatus)> {
    use vens_escl::{
        bridge::{Bridge, Effect, Input, Moment, Request, Response},
        settings::{Requested, accept},
        uuid::Uuid,
    };

    let [JobEvent::Refused { refusal, .. }] = events else {
        return None;
    };
    let bridge = Bridge::<(), Vec<u8>, 2>::new(Uuid::from_bytes([0; 16]), [1; 16]);
    let request = |request| Input::Request {
        request,
        responder: (),
    };
    let time = Moment::from_millis(0);
    let (starting, _) = bridge.handle(
        request(Request::CreateJob(accept(&Requested::default()))),
        time,
    );
    let (idle, responses) = starting.handle(Input::Refused(*refusal), time);
    let Effect::Observation {
        id, observation, ..
    } = responses.into_iter().next()?
    else {
        return None;
    };
    let mut wire = Vec::new();
    vens_daemon::http::write_response(&mut wire, &Response::Conflict(observation.conflict()))
        .ok()?;
    let (idle, _) = idle.handle(
        Input::ObservationWritten {
            id,
            observation,
            success: true,
        },
        time,
    );
    let (_, responses) = idle.handle(request(Request::Status), time);
    let Effect::Reply {
        response: Response::Status(status),
        ..
    } = responses.into_iter().next()?
    else {
        return None;
    };
    Some((observation.conflict(), wire, status))
}

#[test]
fn a_missing_registration_on_a_held_reservation_still_requires_pairing() {
    let result = (|| {
        let recorded = events(ONE_SHEET);
        let unregistered = changed(ONE_SHEET, STATUS_REPLY, HOST_ID, &[0xff; 8]);
        let script = [
            recorded.get(..=RESERVE_REPLY)?,
            unregistered.get(4..=STATUS_REPLY)?,
            recorded.get(99..=ONE_SHEET_RELEASE_REPLY)?,
        ]
        .concat();
        let mut network = FixtureNetwork::new(script)?;
        let mut connected = vens_net::operation::open(&mut network, Ipv4Addr::BROADCAST).ok()?;
        let prepared = connected.prepare().ok()?;
        let reserved = connected.reserve(prepared).ok()?;
        let mut reports = Reports::default();
        vens_daemon::job::run_reserved(reserved, &mut reports);
        Some(reports.0)
    })();
    assert!(
        matches!(result.as_deref(),
        Some([JobEvent::Refused { refusal: Refusal::Unregistered, detail }])
            if detail.contains("NotRegistered") && detail.contains("Ok(())")),
        "{result:?}"
    );
}

#[test]
fn a_jam_at_handoff_reaches_the_client_without_creating_a_job() {
    let now = AtomicU64::new(0);
    let events = checked_handoff(|| Manual(&now), 0, 0);
    let response = events.as_deref().and_then(handoff_response);
    assert!(
        matches!(response,
        Some((Conflict::Failed(Fault::Jam), ref wire, status))
            if wire.starts_with(b"HTTP/1.1 409 Conflict\r\n") && status.adf == AdfState::Jam && status.job.is_none()),
        "{events:?} {response:?}"
    );
}

#[test]
fn a_possible_overlap_at_handoff_stops_job_creation() {
    let now = AtomicU64::new(0);
    let events = diagnosed_handoff(|| Manual(&now), 0, 0, 7);
    let response = events.as_deref().and_then(handoff_response);
    assert!(
        matches!(response,
            Some((Conflict::Failed(Fault::DoubleFeed), ref wire, status))
                if wire.starts_with(b"HTTP/1.1 409 Conflict\r\n")
                    && status.adf == AdfState::MultipickDetected && status.job.is_none()),
        "{events:?} {response:?}"
    );
}

#[test]
fn an_empty_feeder_at_handoff_refuses_job_creation() {
    let now = AtomicU64::new(0);
    let events = diagnosed_handoff(|| Manual(&now), 0, 0, 3);
    let response = events.as_deref().and_then(handoff_response);
    assert!(
        matches!(response,
            Some((Conflict::NoPaper, ref wire, status))
                if wire.starts_with(b"HTTP/1.1 409 Conflict\r\n")
                    && status.adf == AdfState::Empty && status.job.is_none()),
        "{events:?} {response:?}"
    );
}

#[test]
fn a_cover_warning_during_handoff_uses_the_sane_airscan_feeder_state() {
    let now = AtomicU64::new(0);
    let events = diagnosed_handoff(|| Manual(&now), 0, 0, 2);
    let response = events.as_deref().and_then(handoff_response);
    assert!(
        matches!(response, Some((_, ref wire, status))
            if wire.starts_with(b"HTTP/1.1 409 Conflict\r\n")
                && status.job.is_none()
                && status.to_string().contains("<scan:AdfState>ScannerAdfDoorOpen</scan:AdfState>")),
        "{events:?} {response:?}"
    );
}

#[test]
fn an_unusable_diagnosis_releases_the_scanner_without_reporting_contention() {
    let now = AtomicU64::new(0);
    for (reply, cause) in [
        (
            changed(ONE_SHEET, 95, 12, &2_u32.to_be_bytes()),
            "SenseRefused(CheckCondition)",
        ),
        (
            changed(ONE_SHEET, 95, 12, &0x10008_u32.to_be_bytes()),
            "SenseRefused(Unrecognized(65544))",
        ),
        (
            changed(ONE_SHEET, ONE_SHEET_LAST_SENSE, 0, &[0x71]),
            "InvalidSense(UnsupportedResponse",
        ),
    ] {
        let result = handoff_with_reply(|| Manual(&now), 0, 0, &reply);
        assert!(
            matches!(result.as_deref(),
                Some([JobEvent::Refused { refusal: Refusal::Unreachable, detail }])
                    if detail.contains(cause) && detail.contains("Ok(())")
            ),
            "{result:?}"
        );
    }
}

#[test]
fn a_status_check_and_its_diagnosis_each_get_one_hundred_busy_retries() {
    struct Waits<'a>(&'a AtomicU64);

    impl Clock for Waits<'_> {
        fn wait(&mut self, pause: Pause) {
            assert_eq!(pause, Pause::Busy);
            self.0.fetch_add(100, Ordering::Relaxed);
        }

        fn now(&mut self) -> Elapsed {
            Elapsed::from_millis(self.0.load(Ordering::Relaxed))
        }
    }

    for (status, sense, millis, expected, reason) in [
        (
            100,
            100,
            20_000,
            Refusal::Feeder(FeederFault::Jam),
            "CheckCondition(PaperJam)",
        ),
        (101, 0, 10_000, Refusal::Busy, "StatusRefused(Busy)"),
        (0, 101, 10_000, Refusal::Busy, "SenseRefused(Busy)"),
    ] {
        let now = AtomicU64::new(0);
        let result = checked_handoff(|| Waits(&now), status, sense);
        assert_eq!(now.load(Ordering::Relaxed), millis, "{result:?}");
        assert!(
            matches!(result.as_deref(), Some([JobEvent::Refused { refusal, detail }])
                if *refusal == expected && detail.contains(reason) && detail.contains("Ok(())")),
            "{result:?}"
        );
    }
}

#[test]
fn a_busy_pause_cannot_carry_a_diagnosis_past_the_reservation_deadline() {
    struct Expiring<'a>(&'a AtomicU64);

    impl Clock for Expiring<'_> {
        fn wait(&mut self, pause: Pause) {
            assert_eq!(pause, Pause::Busy);
            self.0.store(30_000, Ordering::Relaxed);
        }

        fn now(&mut self) -> Elapsed {
            Elapsed::from_millis(self.0.load(Ordering::Relaxed))
        }
    }

    let now = AtomicU64::new(0);
    let result = checked_handoff(|| Expiring(&now), 0, 1);
    assert_eq!(now.load(Ordering::Relaxed), 30_000);
    assert!(
        matches!(result.as_deref(),
            Some([JobEvent::Refused { refusal: Refusal::Busy, detail }])
                if detail.contains("reservation expires") && detail.contains("Ok(())")
        ),
        "{result:?}"
    );
}

#[test]
fn an_expired_reservation_cannot_authorize_a_diagnosis() {
    struct DelayedStatus(std::array::IntoIter<u64, 6>);

    impl Clock for DelayedStatus {
        fn wait(&mut self, _: Pause) {}

        fn now(&mut self) -> Elapsed {
            self.0
                .next()
                .map_or(Elapsed::from_millis(30_000), Elapsed::from_millis)
        }
    }

    // Open, request a reservation, confirm it, check the handoff, send status, then diagnose.
    let result = checked_handoff(
        || DelayedStatus([0, 0, 0, 0, 27_000, 30_000].into_iter()),
        0,
        0,
    );
    assert!(
        matches!(result.as_deref(),
            Some([JobEvent::Refused { refusal: Refusal::Busy, detail }])
                if detail.contains("reservation expires") && detail.contains("Ok(())")
        ),
        "{result:?}"
    );
}

#[test]
fn a_status_reply_after_the_reservation_deadline_cannot_authorize_a_job() {
    struct DelayedStatus(std::array::IntoIter<u64, 5>);

    impl Clock for DelayedStatus {
        fn wait(&mut self, _: Pause) {}

        fn now(&mut self) -> Elapsed {
            self.0
                .next()
                .map_or(Elapsed::from_millis(30_001), Elapsed::from_millis)
        }
    }

    let result = (|| {
        let mut recorded = events(ONE_SHEET);
        let status = recorded.get(4..=STATUS_REPLY)?.to_vec();
        let after_reserve = RESERVE_REPLY.saturating_add(1);
        recorded.splice(after_reserve..after_reserve, status);
        let mut network = FixtureNetwork::with_clock(recorded, || {
            DelayedStatus([0, 0, 0, 29_999, 30_001].into_iter())
        })?;
        let mut connected = vens_net::operation::open(&mut network, Ipv4Addr::BROADCAST).ok()?;
        let prepared = connected.prepare().ok()?;
        let reserved = connected.reserve(prepared).ok()?;
        let mut reports = Reports::default();
        vens_daemon::job::run_reserved(reserved, &mut reports);
        Some(reports.0)
    })();
    assert!(
        matches!(result.as_deref(),
            Some([JobEvent::Refused { refusal: Refusal::Busy, detail }])
                if detail.contains("reservation expires") && detail.contains("Ok(())")
        ),
        "{result:?}"
    );
}

#[test]
fn a_live_button_reservation_scans_for_the_waiting_client() {
    let result = (|| {
        let mut recorded = events(ONE_SHEET);
        let status = recorded.get(4..=STATUS_REPLY)?.to_vec();
        let after_reserve = RESERVE_REPLY.saturating_add(1);
        recorded.splice(after_reserve..after_reserve, status);
        let mut network = FixtureNetwork::new(recorded)?;
        let mut connected = vens_net::operation::open(&mut network, Ipv4Addr::BROADCAST).ok()?;
        let prepared = connected.prepare().ok()?;
        let reserved = connected.reserve(prepared).ok()?;
        let mut reports = Reports::default();
        vens_daemon::job::run_reserved(reserved, &mut reports);
        Some(reports.0)
    })();
    assert!(
        matches!(
            result.as_deref(),
            Some([
                JobEvent::Reserved,
                JobEvent::Page {
                    side: Side::Front,
                    ..
                },
                JobEvent::Page {
                    side: Side::Back,
                    ..
                },
                JobEvent::Finished {
                    ending: Ending::Completed,
                    detail: Some(detail)
                }
            ]) if detail.contains("keepalive failed")
        ),
        "{result:?}"
    );
}

struct Manual<'a>(&'a AtomicU64);

impl Clock for Manual<'_> {
    fn wait(&mut self, _: Pause) {}

    fn now(&mut self) -> Elapsed {
        Elapsed::from_millis(self.0.load(Ordering::Relaxed))
    }
}

#[test]
fn an_expired_button_reservation_releases_the_scanner_and_refuses_the_job() {
    let result = (|| {
        let now = AtomicU64::new(0);
        let mut network = FixtureNetwork::with_clock(events(ONE_SHEET), || Manual(&now))?;
        let mut connected = vens_net::operation::open(&mut network, Ipv4Addr::BROADCAST).ok()?;
        let prepared = connected.prepare().ok()?;
        let reserved = connected.reserve(prepared).ok()?;
        now.store(30_000, Ordering::Relaxed);
        let mut reports = Reports::default();
        vens_daemon::job::run_reserved(reserved, &mut reports);
        Some(reports.0)
    })();
    assert!(
        matches!(result.as_deref(),
            Some([JobEvent::Refused { refusal: Refusal::Busy, detail }])
                if detail.contains("reservation expires") && detail.contains("Ok(())")
        ),
        "{result:?}"
    );
}

#[test]
fn expiry_while_the_client_waits_for_creation_reports_that_no_sheet_was_fed() {
    struct Delayed<'a> {
        clock: &'a AtomicU64,
        poll: bool,
        events: Vec<JobEvent>,
    }

    impl Report for Delayed<'_> {
        fn report(&mut self, event: JobEvent) {
            self.events.push(event);
        }

        fn created(&mut self, mut while_waiting: impl FnMut()) -> bool {
            self.report(JobEvent::Reserved);
            self.clock.store(30_000, Ordering::Relaxed);
            if self.poll {
                while_waiting();
            }
            true
        }
    }

    for poll in [false, true] {
        let now = AtomicU64::new(0);
        let mut reports = Delayed {
            clock: &now,
            poll,
            events: Vec::new(),
        };
        let mut network = FixtureNetwork::with_clock(events(ONE_SHEET), || Manual(&now));
        if let Some(network) = network.as_mut() {
            run_job(network, Ipv4Addr::BROADCAST, &mut reports);
        }
        assert!(
            matches!(reports.events.as_slice(),
                [JobEvent::Reserved, JobEvent::Finished {
                    ending: Ending::Failed(Fault::Scanner),
                    detail: Some(detail),
                }] if detail.contains("reservation expired")
                    && detail.contains("No sheet was fed.\nStart a new scan.")
                    && detail.contains("release: Ok(())")
            ),
            "{:?}",
            reports.events
        );
    }
}
