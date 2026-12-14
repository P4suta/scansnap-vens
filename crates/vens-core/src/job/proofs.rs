use super::{Awaiting, Job, JobError, Phase, ScsiStatus, Side, Stage, Step};

pub(super) fn read() -> Awaiting {
    let side = if kani::any() { Side::Front } else { Side::Back };
    Awaiting {
        job: Job {
            stage: Stage::Running,
            phase: Phase::Read {
                side,
                sequence: kani::any(),
            },
            sheet: kani::any(),
            sheets: kani::any(),
            no_data: 0,
            busy: 0,
        },
    }
}

#[kani::proof]
#[kani::unwind(3)]
fn sequence_exhaustion() {
    let request = read();
    let command = request.command();
    let page = command.cdb().bytes()[10];
    let current = command.cdb().bytes()[11];
    let data = [page, current, 42];
    let step = if kani::any() {
        let Step::Store(chunk) = request.replied(ScsiStatus::Good, &data) else {
            panic!("missing image bytes");
        };
        chunk.stored()
    } else {
        request.replied(ScsiStatus::Good, &data[..2])
    };
    let Step::Execute(next) = step else {
        panic!("missing continuation");
    };
    if current == u8::MAX {
        assert!(matches!(
            next.job.phase,
            Phase::EndJob {
                outcome: Err(JobError::SequenceExhausted)
            }
        ));
    } else {
        assert!(matches!(next.job.phase, Phase::Read { .. }));
        let bytes = next.command();
        assert_eq!(bytes.cdb().bytes()[10], page);
        assert_eq!(bytes.cdb().bytes()[11], current + 1);
    }
    kani::cover!(current == 0, "first chunk");
    kani::cover!(current == 254, "last increment");
    kani::cover!(current == 255, "sequence exhausted");
}

pub(super) fn failed(step: Step<'_>, expected: JobError) {
    assert!(matches!(
        step,
        Step::Execute(end) if end.job.busy == 0
            && end.job.phase == Phase::EndJob { outcome: Err(expected) }
    ));
}

#[kani::proof]
#[kani::unwind(3)]
fn busy_limit() {
    let count: u8 = kani::any();
    let mut request = read();
    request.job.busy = count;
    request.job.no_data = kani::any();
    let step = request.replied(ScsiStatus::Busy, &[]);
    if count < 100 {
        let Step::Pause(delay) = step else {
            panic!("missing busy retry");
        };
        assert_eq!(delay.pause(), super::Pause::Busy);
        let Step::Execute(next) = delay.resumed() else {
            panic!("missing retry command");
        };
        assert_eq!(
            next.job,
            Job {
                busy: count + 1,
                ..request.job
            }
        );
    } else {
        failed(step, JobError::RetriesExhausted(super::Pause::Busy));
    }
    kani::cover!(count == 0, "first busy retry");
    kani::cover!(count == 99, "last busy retry");
    kani::cover!(count == 100, "busy limit");
}

#[kani::proof]
#[kani::unwind(4)]
fn no_data_limit() {
    let count: u8 = kani::any();
    let mut request = read();
    request.job.no_data = count;
    request.job.busy = kani::any();
    let Step::Execute(sense) = request.replied(ScsiStatus::CheckCondition, &[]) else {
        panic!("missing sense request");
    };
    assert_eq!(sense.job.busy, 0);
    let no_data = [0xf0, 0, 3, 0, 0, 0, 0, 6, 0, 0, 0, 0, 0x80, 0x13];
    let step = sense.replied(ScsiStatus::Good, &no_data);
    if count < 100 {
        let Step::Pause(delay) = step else {
            panic!("missing data retry");
        };
        assert_eq!(delay.pause(), super::Pause::NoDataYet);
        let Step::Execute(next) = delay.resumed() else {
            panic!("missing retry command");
        };
        assert_eq!(
            next.job,
            Job {
                busy: 0,
                no_data: count + 1,
                ..request.job
            }
        );
    } else {
        assert!(
            matches!(step, Step::Execute(next) if matches!(next.job.phase, Phase::EndJob {
                outcome: Err(JobError::RetriesExhausted(super::Pause::NoDataYet))
            }))
        );
    }
    kani::cover!(count == 0, "first data retry");
    kani::cover!(count == 99, "last data retry");
    kani::cover!(count == 100, "data limit");
}

#[kani::proof]
#[kani::unwind(3)]
fn sheet_order() {
    use super::{Finishing, NonZeroU16, Sequence};

    let ordinal: u32 = kani::any();
    let job = Job {
        phase: Phase::NextSheet,
        sheet: crate::scan::counters(ordinal, 0).0,
        sheets: kani::any(),
        ..read().job
    };
    let page = |offset: u64| (2 * u64::from(ordinal) + offset).to_le_bytes()[0];
    let Step::Execute(front) = (Awaiting { job }).replied(ScsiStatus::Good, &[]) else {
        panic!("missing front command");
    };
    assert_eq!(&front.command().cdb().bytes()[10..], &[page(0), 0]);
    assert_eq!(
        front.job,
        Job {
            phase: Phase::Read {
                side: Side::Front,
                sequence: Sequence::FIRST
            },
            ..job
        }
    );

    let finish = |side| Finishing {
        job: Job {
            phase: Phase::PixelSize { side },
            ..job
        },
        side,
        height: NonZeroU16::MIN,
    };
    let Step::Execute(back) = finish(Side::Front).finished() else {
        panic!("missing back command");
    };
    assert_eq!(&back.command().cdb().bytes()[10..], &[page(1), 0]);
    assert_eq!(
        back.job,
        Job {
            phase: Phase::Read {
                side: Side::Back,
                sequence: Sequence::FIRST
            },
            ..job
        }
    );

    let Step::Execute(next) = finish(Side::Back).finished() else {
        panic!("missing sheet command");
    };
    let sheets = if job.sheets == u32::MAX {
        u32::MAX
    } else {
        job.sheets + 1
    };
    assert_eq!(
        next.job,
        Job {
            sheet: crate::scan::counters(ordinal.wrapping_add(1), 0).0,
            sheets,
            ..job
        }
    );
    assert_eq!(next.command().cdb().bytes()[0], 0xe0);
    let Step::Execute(following) = next.replied(ScsiStatus::Good, &[]) else {
        panic!("missing next front after feed");
    };
    assert_eq!(&following.command().cdb().bytes()[10..], &[page(2), 0]);
    assert_eq!(following.job.sheets, sheets);
    assert_eq!(following.job.sheet, next.job.sheet);
    // Before saturation, the low byte of the summary tracks the wire index.
    // After saturation, every wire index is possible.
    let aligned = |state: Job| {
        state.sheets == u32::MAX || state.sheet == crate::scan::counters(state.sheets, 0).0
    };
    if aligned(job) {
        assert!(aligned(following.job));
    }
    kani::cover!(
        ordinal == 0 && job.sheets == 0 && sheets == 1,
        "first sheet"
    );
    kani::cover!(ordinal == 127 && page(2) == 0, "front after page 255");
    kani::cover!(ordinal == 255 && page(2) == 0, "second page wrap");
    kani::cover!(job.sheets == u32::MAX, "saturated sheet count");
    kani::cover!(
        job.sheets == u32::MAX && page(0) == 0 && page(2) == 2,
        "next front while count stays saturated"
    );
}

#[kani::proof]
#[kani::unwind(6)]
fn page_dimensions() {
    extern crate alloc;
    use super::PixelSizeError;
    use super::specification::{Height, dimensions, unique};

    let mut request = read();
    let Phase::Read { side, .. } = request.job.phase else {
        panic!("missing side");
    };
    request.job.phase = Phase::PixelSize { side };
    let command = request.command();
    let bytes = command.cdb().bytes();
    assert_eq!(bytes[2], 0x80);
    assert_eq!(bytes[5], if side == Side::Back { 0x80 } else { 0 });
    assert_eq!(&bytes[10..], &[request.job.sheet.page(side), 0]);
    let prefix: [u8; 34] = kani::any();
    let length: usize = kani::any();
    kani::assume(length <= 0x0030_0040);
    let mut reply = alloc::vec![0_u8; length.max(prefix.len())];
    reply[..prefix.len()].copy_from_slice(&prefix);
    let step = request.replied(ScsiStatus::Good, &reply[..length]);
    let Ok(choice) = unique(dimensions(length, &prefix)) else {
        panic!("ambiguous dimensions");
    };
    let lines = match choice {
        Height::BadLength => {
            failed(
                step,
                JobError::PixelSize(PixelSizeError::UnexpectedLength { actual: length }),
            );
            kani::cover!(length == 33, "incomplete dimension prefix");
            kani::cover!(length == 0x0030_0040, "oversized dimension reply");
            return;
        }
        Height::Lines(lines) => {
            let Step::Finish(page) = step else {
                panic!("missing valid page");
            };
            assert_eq!(page.side(), side);
            assert_eq!(page.sheet_number(), request.job.sheets);
            assert_eq!(u32::from(page.height()), lines);
            super::refinement::storage_failed(
                request.job,
                super::specification::requests::Operation::Measure { page: bytes[10] },
                0,
                page.rejected(),
            );
            kani::cover!(
                side == Side::Back && lines == 65535,
                "storage refused a measured back"
            );
            lines
        }
        Height::OutOfRange(lines) => {
            failed(step, JobError::HeightOutOfRange { lines });
            lines
        }
    };
    kani::cover!(lines == 0, "zero height");
    kani::cover!(length == 32 && lines == 1, "bare minimum height");
    kani::cover!(length == 34 && lines == 65535, "prefixed maximum height");
    kani::cover!(lines == 65536, "height overflow");
}

#[kani::proof]
#[kani::unwind(7)]
fn job_cleanup() {
    use super::specification::End;

    let mut request = read();
    request.job.phase = Phase::NextSheet;
    request.job.busy = kani::any();
    let first: u32 = kani::any();
    let failed_scan: bool = kani::any();
    let end = if failed_scan {
        request.replied(ScsiStatus::Unrecognized(first), &[])
    } else {
        let Step::Execute(sense) = request.replied(ScsiStatus::CheckCondition, &[]) else {
            panic!("missing sheet sense");
        };
        let diagnosis = Awaiting {
            job: Job {
                phase: Phase::SenseAfterNextSheet,
                busy: 0,
                ..request.job
            },
        };
        assert_eq!(sense, diagnosis);
        diagnosis.replied(
            ScsiStatus::Good,
            &[0xf0, 0, 3, 0, 0, 0, 0, 6, 0, 0, 0, 0, 0x80, 3],
        )
    };
    let prior = JobError::Refused { status: first };
    let outcome = if failed_scan { Err(prior) } else { Ok(()) };
    let mut cleanup = Awaiting {
        job: Job {
            phase: Phase::EndJob { outcome },
            busy: 0,
            ..request.job
        },
    };
    assert_eq!(end, Step::Execute(cleanup));
    kani::cover!(
        failed_scan && request.job.busy == 100,
        "fresh end retry budget"
    );
    let busy: u8 = kani::any();
    cleanup.job.busy = busy;
    let last: u32 = kani::any();
    let Ok(rule) = super::specification::unique(super::specification::end(last, busy, failed_scan))
    else {
        panic!("invalid end specification");
    };
    assert_eq!(cleanup.prior_failure(), outcome.err());
    let result = cleanup.replied(super::refinement::wire_status(last, 0), &[]);
    match rule {
        End::Wait => {
            let Step::Pause(retry) = result else {
                panic!("missing end retry");
            };
            assert_eq!(retry.pause(), super::Pause::Busy);
            assert_eq!(
                retry.job,
                Job {
                    busy: busy + 1,
                    ..cleanup.job
                }
            );
            assert!(matches!(retry.resumed(), Step::Execute(resume) if resume.job == retry.job));
            kani::cover!(
                failed_scan && busy == 99,
                "retry cleanup without losing failure"
            );
        }
        End::Ask => {
            let sense = Awaiting {
                job: Job {
                    phase: Phase::SenseAfterEnd { outcome },
                    busy: 0,
                    ..cleanup.job
                },
            };
            assert_eq!(result, Step::Execute(sense));
            assert_eq!(sense.command().cdb().bytes(), &[3, 0, 0, 0, 18, 0]);
            assert_eq!(sense.prior_failure(), outcome.err());
            let refusal = sense.replied(
                ScsiStatus::Good,
                &[0xf0, 0, 3, 0, 0, 0, 0, 6, 0, 0, 0, 0, 0x80, 1],
            );
            assert_eq!(
                refusal,
                Step::Failed(
                    outcome
                        .err()
                        .unwrap_or(JobError::Condition(super::Condition::PaperJam))
                )
            );
            kani::cover!(!failed_scan, "end command requires diagnosis");
            kani::cover!(failed_scan, "first error survives end diagnosis");
        }
        End::Complete => {
            assert_eq!(
                result,
                Step::Done(super::Summary {
                    sheets: request.job.sheets
                })
            );
            kani::cover!(request.job.sheets == u32::MAX, "completed count");
        }
        End::Preserve => {
            assert_eq!(result, Step::Failed(prior));
            kani::cover!(
                first != last && !matches!(last, 0 | 2 | 8),
                "first error survives refusal"
            );
            kani::cover!(last == 8 && busy == 100, "first error survives busy limit");
        }
        End::Fail => {
            let error = if last == 8 {
                JobError::RetriesExhausted(super::Pause::Busy)
            } else {
                JobError::Refused { status: last }
            };
            assert_eq!(result, Step::Failed(error));
            kani::cover!(last == 8 && busy == 100, "cleanup failure");
        }
    }
}

#[kani::proof]
#[kani::unwind(9)]
fn feed_and_registration() {
    use super::specification::{Feed, preflight, unique};
    use super::{HardwareStatus, PaperPath, StatusError};

    let mut setup = super::start();
    for _ in 0..3 {
        let Step::Execute(command) = setup else {
            panic!("missing setup command");
        };
        setup = command.replied(ScsiStatus::Good, &[]);
    }
    let Step::Execute(request) = setup else {
        panic!("missing hardware status");
    };
    assert_eq!(request.job.phase, Phase::Status);
    extern crate alloc;
    let bytes: [u8; 64] = kani::any();
    let length: usize = kani::any();
    kani::assume(length <= 0x0030_0040);
    let mut payload = alloc::vec![0; length.max(bytes.len())];
    payload[..bytes.len()].copy_from_slice(&bytes);
    let reply = &payload[..length];
    let next = request.replied(ScsiStatus::Good, reply);
    let Ok(path) = unique(preflight(length, bytes[2], bytes[3])) else {
        panic!("ambiguous preflight decision");
    };
    if path == Feed::Short {
        assert_eq!(
            next,
            Step::Failed(JobError::Status(StatusError::Truncated {
                expected: 48,
                actual: length,
            }))
        );
        kani::cover!(length == 47, "short hardware status");
        return;
    }
    assert_eq!(
        HardwareStatus::decode(reply),
        HardwareStatus::decode(&bytes[..48])
    );
    kani::cover!(length == 64 && bytes[63] == 255, "extended hardware status");
    let Ok(status) = HardwareStatus::decode(reply) else {
        panic!("missing hardware status fields");
    };
    let host = [
        bytes[32], bytes[33], bytes[34], bytes[35], bytes[36], bytes[37], bytes[38], bytes[39],
    ];
    assert_eq!(
        status.registered_host().map(|id| id.bytes()),
        (host != [255; 8]).then_some(host)
    );
    assert_eq!(status.exit_sensor(), bytes[3] & 1 != 0);
    if path == Feed::Chute {
        assert_eq!(status.paper(), PaperPath::TopChute);
        assert!(matches!(next, Step::Execute(start) if start.job.phase == Phase::Start));
        kani::cover!(bytes[2] >= 128, "chute takes precedence");
    } else if path == Feed::Slot {
        assert_eq!(status.paper(), PaperPath::FrontSlot);
        assert_eq!(next, Step::Failed(JobError::UnsupportedPaperPath));
        kani::cover!(length == 48, "front slot refused");
    } else {
        assert_eq!(status.paper(), PaperPath::Absent);
        assert_eq!(next, Step::Failed(JobError::NoPaper));
        kani::cover!(bytes[3] == 0x81, "empty feeder");
    }
    kani::cover!(host == [255; 8], "no registered host");
    kani::cover!(host[7] == 0 && host[0] == 255, "registered host");
}

// The state after each successful step in section 8.1 is the premise of the next step.
fn setup_command(accepted: u8) -> Awaiting {
    let phase = match accepted {
        0 => Phase::CancelRead,
        1 => Phase::PreRead,
        2 => Phase::Parameters,
        3 => Phase::Status,
        4 => Phase::Start,
        5 => Phase::NextSheet,
        _ => panic!("outside setup"),
    };
    Awaiting {
        job: Job {
            phase,
            stage: if accepted == 5 {
                Stage::Running
            } else {
                Stage::Setup
            },
            sheet: super::SheetIndex::FIRST,
            sheets: 0,
            no_data: 0,
            busy: 0,
        },
    }
}

// Fix the phase at each call so the verifier can discard unrelated reply handlers.
fn setup_step<const ACCEPTED: u8>() -> (u8, Awaiting) {
    let mut request = setup_command(ACCEPTED);
    request.job.busy = kani::any();
    let data: &[u8] = match ACCEPTED {
        3 => &[0; 48],
        4 => &[0; 8],
        _ => &[],
    };
    let Step::Execute(next) = request.replied(ScsiStatus::Good, data) else {
        panic!("an accepted setup command must advance");
    };
    assert_eq!(next, setup_command(ACCEPTED + 1));
    (request.job.busy, next)
}

#[kani::proof]
#[kani::unwind(5)]
fn setup_sequence() {
    assert_eq!(super::start(), Step::Execute(setup_command(0)));
    let (_, pre_read) = setup_step::<0>();
    let (_, parameters) = setup_step::<1>();
    let (_, status) = setup_step::<2>();
    let (busy, start) = setup_step::<3>();
    let (_, feed) = setup_step::<4>();
    kani::cover!(
        pre_read.job.phase == Phase::PreRead,
        "cancel before pre-read"
    );
    kani::cover!(
        parameters.job.phase == Phase::Parameters,
        "pre-read before parameters"
    );
    kani::cover!(
        status.job.phase == Phase::Status,
        "parameters before status"
    );
    kani::cover!(
        start.job.phase == Phase::Start && busy == 100,
        "ready after busy status"
    );
    kani::cover!(
        feed.job.stage == Stage::Running,
        "start enters running stage"
    );
}

fn on_wire(awaiting: Awaiting) -> super::specification::requests::Operation {
    use super::specification::station::Station;
    use crate::{Ipv4Address, MacAddress};

    let command = awaiting.command();
    let station = Station {
        address: kani::any(),
        mac: kani::any(),
    };
    let header = command
        .request(
            MacAddress::new(station.mac),
            Ipv4Address::new(station.address),
        )
        .encode();
    assert!(station.sent_command(&header));
    let Some(operation) = super::specification::requests::decode(&header, command.payload()) else {
        panic!("unsupported scan request");
    };
    operation
}

#[kani::proof]
#[kani::unwind(10)]
fn reservation_profile() {
    use super::specification::station::Station;
    use crate::{
        HostId, Ipv4Address, MacAddress, Port,
        control::{LocalTime, Release, Reserve, ReserveMode, UtcOffset},
        discovery::Probe,
    };

    let station = Station {
        address: kani::any(),
        mac: kani::any(),
    };
    let address = Ipv4Address::new(station.address);
    let mac = MacAddress::new(station.mac);
    let keepalive: bool = kani::any();
    let probe = if keepalive {
        Probe::keepalive(address, mac)
    } else {
        Probe::search(address, mac)
    };
    let index: usize = kani::any();
    kani::assume(index < 32);
    assert_eq!(probe.encode()[index], station.probe(keepalive)[index]);
    assert_eq!(Release::new(mac).encode()[index], station.release()[index]);
    kani::cover!(!keepalive && index == 7, "search type");
    kani::cover!(keepalive && index == 25, "keepalive interface version");
    kani::cover!(index == 27, "normal release flag");

    let utc: [u8; 7] = kani::any();
    let [high, low, month, day, hour, minute, second] = utc;
    let year = u16::from_be_bytes([high, low]);
    if let Some(time) = LocalTime::new(year, month, day, hour, minute, second) {
        let registered: [u8; 8] = kani::any();
        let port: u16 = kani::any();
        let reservation = Reserve {
            mode: ReserveMode::Scan,
            mac,
            host: address,
            trigger_port: Port::new(port),
            time,
            host_id: HostId::new(registered),
            offset: UtcOffset::from_seconds(0),
        };
        let byte: usize = kani::any();
        kani::assume(byte < 128);
        assert_eq!(
            reservation.encode()[byte],
            station.reserve(registered, port, utc)[byte]
        );
        kani::cover!(byte == 39 && registered == [0; 8], "normal scan mode");
        kani::cover!(byte == 51 && port == 55265, "default trigger port");
        kani::cover!(
            byte == 103 && year == 2024 && month == 2 && day == 29,
            "leap day"
        );
        kani::cover!(byte == 115 && registered[7] == 255, "last registered byte");
        kani::cover!(byte == 127 && port == 65535, "reservation padding");
    }
}

#[kani::proof]
#[kani::unwind(21)]
fn command_profile() {
    use super::specification::requests::Operation;

    let index: u8 = kani::any();
    kani::assume(index < 6);
    let request = setup_command(index);
    let expected = [
        Operation::Cancel,
        Operation::PreRead,
        Operation::Parameters,
        Operation::Status,
        Operation::Start,
        Operation::Feed,
    ];
    assert_eq!(on_wire(request), expected[usize::from(index)]);
    kani::cover!(index == 0, "cancel before settings");
    kani::cover!(index == 1, "pre-read settings");
    kani::cover!(index == 2, "automatic color parameters");
    kani::cover!(index == 3, "status before start");
    kani::cover!(index == 4, "start with matching transfer lengths");
    kani::cover!(
        index == 5 && request.job.stage == Stage::Running,
        "first feed after start"
    );
}

#[kani::proof]
#[kani::unwind(12)]
fn end_requests() {
    use super::specification::requests::Operation;

    let mut feed = read();
    feed.job.phase = Phase::NextSheet;
    let Step::Execute(sense) = feed.replied(ScsiStatus::CheckCondition, &[]) else {
        panic!("missing feed diagnosis");
    };
    assert_eq!(on_wire(sense), Operation::Sense);
    let Step::Execute(end) = sense.replied(
        ScsiStatus::Good,
        &[0x70, 0, 3, 0, 0, 0, 0, 6, 0, 0, 0, 0, 0x80, 3],
    ) else {
        panic!("missing end command");
    };
    assert_eq!(on_wire(end), Operation::End);
    kani::cover!(end.prior_failure().is_none(), "end without another feed");
}

#[kani::proof]
#[kani::unwind(17)]
fn image_requests() {
    use super::specification::{Position, requests::Operation};

    let at: Position = kani::any();
    let page = at.page();
    let side = if at.back { Side::Back } else { Side::Front };
    let (sheet, sequence) = crate::scan::counters(at.ordinal, at.sequence);
    let reported = kani::any();
    let command = |phase| Awaiting {
        job: Job {
            phase,
            sheet,
            sheets: reported,
            ..read().job
        },
    };
    let image = on_wire(command(Phase::Read { side, sequence }));
    let size = on_wire(command(Phase::PixelSize { side }));
    assert_eq!(
        image,
        Operation::Image {
            page,
            sequence: at.sequence
        }
    );
    assert_eq!(size, Operation::Measure { page });
    kani::cover!(page == 255 && at.sequence == 255, "last sequence on back");
    kani::cover!(at.ordinal == 128 && page == 0, "measure after wrap");
    kani::cover!(
        reported == u32::MAX && page == 1,
        "measure first back after count saturation"
    );
}

#[kani::proof]
#[kani::unwind(5)]
fn setup_boundary() {
    let accepted: u8 = kani::any();
    kani::assume(accepted <= 5);
    let request = setup_command(accepted);
    let started = accepted == 5;
    let Step::Execute(sense) = request.replied(ScsiStatus::CheckCondition, &[]) else {
        panic!("missing sense after refusal");
    };
    let diagnosis = Awaiting {
        job: Job {
            phase: if started {
                Phase::SenseAfterNextSheet
            } else {
                Phase::SenseAfterRefusal
            },
            stage: if started {
                Stage::Running
            } else {
                Stage::Setup
            },
            busy: 0,
            ..request.job
        },
    };
    assert_eq!(sense, diagnosis);
    let unavailable = kani::any();
    let code = kani::any();
    let (failure, error) = if unavailable {
        (
            diagnosis.replied(ScsiStatus::CheckCondition, &[]),
            JobError::SenseUnavailable,
        )
    } else {
        (
            diagnosis.replied(ScsiStatus::Unrecognized(code), &[]),
            JobError::Refused { status: code },
        )
    };
    assert!(matches!(failure, Step::Execute(_)) == started);
    let result = if started {
        let Step::Execute(cleanup) = failure else {
            panic!("missing cleanup after feed refusal");
        };
        let end = Awaiting {
            job: Job {
                phase: Phase::EndJob {
                    outcome: Err(error),
                },
                ..diagnosis.job
            },
        };
        assert_eq!(cleanup, end);
        end.replied(ScsiStatus::Good, &[])
    } else {
        failure
    };
    assert!(result == Step::Failed(error));
    kani::cover!(accepted == 0 && unavailable, "cancel sense unavailable");
    kani::cover!(accepted == 3 && !unavailable, "status sense refused");
    kani::cover!(accepted == 4 && unavailable, "start failed without cleanup");
    kani::cover!(started && unavailable, "first feed needs cleanup");
    kani::cover!(
        started && !unavailable && code == u32::MAX,
        "refusal survives cleanup"
    );
}

#[kani::proof]
#[kani::unwind(7)]
fn sheet_end() {
    use super::{
        Condition, Summary,
        specification::{Origin, Recovery, recover, unique},
    };

    let mut request = read();
    request.job.phase = Phase::NextSheet;
    let sheets = request.job.sheets;
    let Step::Execute(sense) = request.replied(ScsiStatus::CheckCondition, &[]) else {
        panic!("missing feeder sense");
    };
    assert_eq!(sense.job.phase, Phase::SenseAfterNextSheet);
    let qualifier: u8 = kani::any();
    let mut data = [0; 14];
    data[0] = 0xf0;
    data[7] = 6;
    data[2] = 3;
    data[12] = 0x80;
    data[13] = qualifier;
    let Step::Execute(end) = sense.replied(ScsiStatus::Good, &data) else {
        panic!("missing end command");
    };
    assert_eq!(end.job.sheets, sheets);
    let Phase::EndJob { outcome } = end.job.phase else {
        panic!("missing cleanup")
    };
    let result = end.replied(ScsiStatus::Good, &[]);
    let finding = super::refinement::finding(super::sense::decode(&data));
    let choice = unique(recover(Origin::Feed, finding, 0));
    if qualifier == 3 {
        assert_eq!(choice, Ok(Recovery::EndStack));
        assert_eq!(outcome, Ok(()));
        assert_eq!(result, Step::Done(Summary { sheets }));
        kani::cover!(sheets == 0, "no sheets fed");
        kani::cover!(sheets == u32::MAX, "full count at end of stack");
    } else {
        assert_eq!(choice, Ok(Recovery::Abort));
        let Err(JobError::Condition(condition)) = outcome else {
            panic!("missing feeder failure")
        };
        assert_eq!(result, Step::Failed(JobError::Condition(condition)));
        assert_eq!(condition == Condition::PaperJam, qualifier == 1);
        assert_eq!(condition == Condition::DoubleFeed, qualifier == 7);
        kani::cover!(qualifier == 1 && sheets == 1, "jam after one sheet");
        kani::cover!(
            qualifier == 7 && sheets > 0,
            "double feed after completed sheets"
        );
    }
}

#[kani::proof]
#[kani::unwind(4)]
fn exhaustion_after_prefix() {
    let mut request = read();
    let sheets = request.job.sheets;
    request.job.phase = Phase::Read {
        side: Side::Front,
        sequence: super::Sequence::FIRST,
    };
    request.job.no_data = kani::any();
    let id = [request.job.sheet.page(Side::Front), 0];
    let Step::Execute(sense) = request.replied(ScsiStatus::CheckCondition, &id) else {
        panic!("missing sense after prefix");
    };
    assert_eq!(
        sense.job.phase,
        Phase::SenseAfterRead {
            side: Side::Front,
            read: super::ImageRead::Empty(super::Sequence::FIRST),
        }
    );
    let data = [0xf0, 0, 3, 0, 0, 0, 0, 10, 0, 0, 0, 0, 0x80, 3, 0, 0, 0, 0];
    let Step::Execute(end) = sense.replied(ScsiStatus::Good, &data) else {
        panic!("missing end after exhaustion");
    };
    assert_eq!(end.job.phase, Phase::EndJob { outcome: Ok(()) });
    assert_eq!(end.job.sheets, sheets);
    kani::cover!(
        sheets > 0 && request.job.no_data == 0,
        "paper exhausted after prefix"
    );
    kani::cover!(
        request.job.no_data == 100,
        "empty feed after last data retry"
    );
}

#[kani::proof]
#[kani::unwind(4)]
fn side_completion() {
    use super::Sequence;

    let mut request = read();
    let index = u32::from(kani::any::<u8>());
    request.job.sheet = crate::scan::counters(index, 0).0;
    request.job.no_data = kani::any();
    request.job.busy = kani::any();
    let Phase::Read { side, sequence } = request.job.phase else {
        panic!("missing read");
    };
    let sheet = request.job.sheet;
    let sheets = request.job.sheets;
    let height: u16 = kani::any();
    kani::assume(height != 0);
    let payload: u8 = kani::any();
    let number = (2 * index + u32::from(side == Side::Back)).to_le_bytes()[0];
    let data = [number, sequence.byte(), payload];
    let Step::Store(chunk) = request.replied(ScsiStatus::CheckCondition, &data) else {
        panic!("missing final image chunk");
    };
    assert_eq!((chunk.sheet_number(), chunk.side()), (sheets, side));
    assert_eq!(chunk.data(), [payload]);
    // Check the entire intermediate state before using its known form in the next transition.
    let awaiting = |phase| Awaiting {
        job: Job {
            stage: Stage::Running,
            phase,
            sheet,
            sheets,
            no_data: 0,
            busy: 0,
        },
    };
    let sense = awaiting(Phase::SenseAfterRead {
        side,
        read: super::ImageRead::Stored,
    });
    assert_eq!(chunk.stored(), Step::Execute(sense));
    let mut end = [0; 14];
    end[0] = 0xf0;
    end[7] = 6;
    end[2] = 0x40;
    let size = awaiting(Phase::PixelSize { side });
    assert_eq!(sense.replied(ScsiStatus::Good, &end), Step::Execute(size));
    let mut dimensions = [0; 32];
    dimensions[14..16].copy_from_slice(&height.to_be_bytes());
    let Step::Finish(page) = size.replied(ScsiStatus::Good, &dimensions) else {
        panic!("missing page completion");
    };
    assert_eq!(
        (page.sheet_number(), page.side(), page.height()),
        (sheets, side, height)
    );
    let Step::Execute(next) = page.finished() else {
        panic!("missing command after page completion");
    };
    let (phase, sheet, sheets) = match side {
        Side::Front => (
            Phase::Read {
                side: Side::Back,
                sequence: Sequence::FIRST,
            },
            sheet,
            sheets,
        ),
        Side::Back => (
            Phase::NextSheet,
            crate::scan::counters(index + 1, 0).0,
            sheets.checked_add(1).unwrap_or(u32::MAX),
        ),
    };
    assert_eq!(
        next.job,
        Job {
            stage: Stage::Running,
            phase,
            sheet,
            sheets,
            no_data: 0,
            busy: 0
        }
    );
    kani::cover!(
        side == Side::Front && sequence.byte() == 255 && height == 1,
        "last front chunk before back"
    );
    kani::cover!(
        side == Side::Back
            && height == 65535
            && index == 0
            && request.job.sheets == 0
            && next.job.sheets == 1,
        "first sheet fully delivered"
    );
    kani::cover!(
        side == Side::Back && request.job.sheets == u32::MAX,
        "saturated count after back"
    );
}
