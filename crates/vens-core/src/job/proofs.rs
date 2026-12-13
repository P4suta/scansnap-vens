use super::{Awaiting, Job, JobError, Phase, ScsiStatus, Side, Stage, Step};

fn read() -> Awaiting {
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

#[kani::proof]
#[kani::unwind(4)]
fn image_identifiers() {
    use super::ChunkError;

    let mut request = read();
    request.job.no_data = kani::any();
    request.job.busy = kani::any();
    let command = request.command();
    let page = command.cdb().bytes()[10];
    let sequence = command.cdb().bytes()[11];
    let check = kani::any();
    let status = if check {
        ScsiStatus::CheckCondition
    } else {
        ScsiStatus::Good
    };
    extern crate alloc;
    let length: usize = kani::any();
    kani::assume(length <= 0x0030_0040);
    let mut reply = alloc::vec![0u8; length.max(3)];
    reply[0] = kani::any();
    reply[1] = kani::any();
    reply[2] = kani::any();
    let step = request.replied(status, &reply[..length]);

    if length == 0 && check {
        assert!(
            matches!(step, Step::Execute(next) if matches!(next.job.phase,
            Phase::SenseAfterRead { read: super::ImageRead::Empty(_), .. }))
        );
    } else if length < 2 {
        rejected(
            step,
            ChunkError::Truncated {
                expected: 2,
                actual: length,
            },
        );
    } else if reply[0] != page {
        rejected(
            step,
            ChunkError::PageMismatch {
                expected: page,
                actual: reply[0],
            },
        );
    } else if reply[1] != sequence {
        rejected(
            step,
            ChunkError::SequenceMismatch {
                expected: sequence,
                actual: reply[1],
            },
        );
    } else if length == 2 {
        assert!(matches!(step, Step::Execute(_)));
    } else {
        let Step::Store(chunk) = step else {
            panic!("missing matching image");
        };
        assert_eq!(chunk.data().len(), length - 2);
        assert_eq!(chunk.data().as_ptr(), reply[2..].as_ptr());
        assert_eq!(chunk.job.no_data, 0);
        assert_eq!(chunk.job.busy, 0);
        assert_eq!(chunk.sheet_number(), request.job.sheets);
        assert!(matches!(request.job.phase, Phase::Read { side, .. } if chunk.side() == side));
        if check {
            assert!(
                matches!(chunk.stored(), Step::Execute(next) if matches!(next.job.phase,
                Phase::SenseAfterRead { read: super::ImageRead::Stored, .. }))
            );
        }
    }
    kani::cover!(check && length == 0, "empty check condition");
    kani::cover!(check && length == 3 && reply[0] != page, "wrong final page");
    kani::cover!(
        !check && length == 2 && reply[0] == page && reply[1] != sequence,
        "wrong sequence"
    );
    kani::cover!(
        check && sequence == 255 && matches!(step, Step::Store(_)),
        "final chunk"
    );
    kani::cover!(!check && matches!(step, Step::Store(_)), "ordinary chunk");
    kani::cover!(
        length == 0x0030_0040 && matches!(step, Step::Store(_)),
        "full image buffer"
    );
}

fn rejected(step: Step<'_>, expected: super::ChunkError) {
    failed(step, JobError::Chunk(expected));
}

fn failed(step: Step<'_>, expected: JobError) {
    assert!(matches!(
        step,
        Step::Execute(end) if end.job.phase == Phase::EndJob { outcome: Err(expected) }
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
        assert!(
            matches!(step, Step::Execute(next) if matches!(next.job.phase, Phase::EndJob {
                outcome: Err(JobError::RetriesExhausted(super::Pause::Busy))
            }))
        );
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

    let job = Job {
        phase: Phase::NextSheet,
        ..read().job
    };
    let Step::Execute(front) = (Awaiting { job }).replied(ScsiStatus::Good, &[]) else {
        panic!("missing front command");
    };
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
            sheet: job.sheet.next(),
            sheets,
            ..job
        }
    );
    kani::cover!(job.sheets == 0 && sheets == 1, "first sheet");
    kani::cover!(job.sheets == u32::MAX, "saturated sheet count");
}

#[kani::proof]
#[kani::unwind(4)]
fn page_dimensions() {
    extern crate alloc;
    use super::PixelSizeError;

    let mut request = read();
    let Phase::Read { side, .. } = request.job.phase else {
        panic!("missing side");
    };
    request.job.phase = Phase::PixelSize { side };
    let prefix: [u8; 34] = kani::any();
    let length: usize = kani::any();
    kani::assume(length <= 0x0030_0040);
    let mut reply = alloc::vec![0_u8; length.max(prefix.len())];
    reply[..prefix.len()].copy_from_slice(&prefix);
    let step = request.replied(ScsiStatus::Good, &reply[..length]);
    let lines = match length {
        32 => u32::from_be_bytes([reply[12], reply[13], reply[14], reply[15]]),
        34 => u32::from_be_bytes([reply[14], reply[15], reply[16], reply[17]]),
        _ => {
            failed(
                step,
                JobError::PixelSize(PixelSizeError::UnexpectedLength { actual: length }),
            );
            kani::cover!(length == 33, "incomplete dimension prefix");
            kani::cover!(length == 0x0030_0040, "oversized dimension reply");
            return;
        }
    };
    if (1..=65535).contains(&lines) {
        let Step::Finish(page) = step else {
            panic!("missing valid page");
        };
        assert_eq!(page.side(), side);
        assert_eq!(page.sheet_number(), request.job.sheets);
        assert_eq!(u32::from(page.height()), lines);
    } else {
        failed(step, JobError::HeightOutOfRange { lines });
    }
    kani::cover!(lines == 0, "zero height");
    kani::cover!(length == 32 && lines == 1, "bare minimum height");
    kani::cover!(length == 34 && lines == 65535, "prefixed maximum height");
    kani::cover!(lines == 65536, "height overflow");
}

#[kani::proof]
#[kani::unwind(4)]
fn read_sense() {
    use super::{Condition, Pause};

    let mut request = read();
    request.job.no_data = kani::any();
    let Phase::Read { side, sequence } = request.job.phase else {
        panic!("missing read");
    };
    let image = [request.job.sheet.page(side), sequence.byte(), kani::any()];
    let length: usize = kani::any();
    kani::assume(matches!(length, 0 | 2 | 3));
    let reply = request.replied(ScsiStatus::CheckCondition, &image[..length]);
    let Step::Execute(sense) = (match reply {
        Step::Store(chunk) => chunk.stored(),
        step => step,
    }) else {
        panic!("missing sense command");
    };
    assert!(
        matches!(sense.job.phase, Phase::SenseAfterRead { side: actual, .. } if actual == side)
    );

    let bytes: [u8; 18] = kani::any();
    let size: usize = kani::any();
    kani::assume(size <= bytes.len());
    let data = &bytes[..size];
    let next = sense.replied(ScsiStatus::Good, data);
    let empty = length != 3;
    let first = side == Side::Front && sequence.byte() == 0;
    match super::sense::decode(data) {
        Ok(Condition::EndOfSide) => {
            let Step::Execute(dimensions) = next else {
                panic!("missing dimensions");
            };
            assert_eq!(dimensions.job.phase, Phase::PixelSize { side });
            assert_eq!(dimensions.job.no_data, 0);
            kani::cover!(!empty, "last bytes before dimensions");
        }
        Ok(Condition::NoPaper) if empty && first => {
            assert!(
                matches!(next, Step::Execute(end) if end.job.phase == Phase::EndJob { outcome: Ok(()) })
            );
            kani::cover!(length == 2, "paper exhausted after prefix");
        }
        Ok(Condition::NoDataYet) if empty => {
            if request.job.no_data < 100 {
                assert!(
                    matches!(next, Step::Pause(retry) if retry.pause() == Pause::NoDataYet && retry.job.phase == request.job.phase)
                );
            } else {
                failed(next, JobError::RetriesExhausted(Pause::NoDataYet));
            }
        }
        Ok(condition) => {
            failed(next, JobError::Condition(condition));
            kani::cover!(
                !empty && condition == Condition::NoDataYet,
                "data contradicts wait"
            );
            kani::cover!(
                !empty && first && condition == Condition::NoPaper,
                "data contradicts empty feeder"
            );
            kani::cover!(
                empty && side == Side::Back && condition == Condition::NoPaper,
                "missing back"
            );
        }
        Err(error) => {
            failed(next, JobError::Sense(error));
            kani::cover!(size == 13, "short sense after read");
        }
    }
}

#[kani::proof]
#[kani::unwind(7)]
fn job_cleanup() {
    let mut request = read();
    request.job.phase = Phase::NextSheet;
    let first: u32 = kani::any();
    let failed_scan: bool = kani::any();
    let end = if failed_scan {
        request.replied(ScsiStatus::Unrecognized(first), &[])
    } else {
        let Step::Execute(sense) = request.replied(ScsiStatus::CheckCondition, &[]) else {
            panic!("missing sheet sense");
        };
        sense.replied(
            ScsiStatus::Good,
            &[0xf0, 0, 3, 0, 0, 0, 0, 6, 0, 0, 0, 0, 0x80, 3],
        )
    };
    let Step::Execute(mut end) = end else {
        panic!("missing job cleanup");
    };
    assert!(matches!(end.job.phase, Phase::EndJob { .. }));
    end.job.busy = 100;

    let last: u32 = kani::any();
    let (status, cleanup) = match kani::any::<u8>() {
        0 => (ScsiStatus::Good, None),
        1 => (
            ScsiStatus::CheckCondition,
            Some(JobError::Condition(super::Condition::PaperJam)),
        ),
        2 => (
            ScsiStatus::Busy,
            Some(JobError::RetriesExhausted(super::Pause::Busy)),
        ),
        _ => (
            ScsiStatus::Unrecognized(last),
            Some(JobError::Refused { status: last }),
        ),
    };
    let result = end.replied(status, &[]);
    let result = if status == ScsiStatus::CheckCondition {
        let Step::Execute(sense) = result else {
            panic!("missing end command diagnosis");
        };
        assert_eq!(sense.command().cdb().bytes(), &[3, 0, 0, 0, 18, 0]);
        assert_eq!(sense.job.busy, 0);
        sense.replied(
            ScsiStatus::Good,
            &[0xf0, 0, 3, 0, 0, 0, 0, 6, 0, 0, 0, 0, 0x80, 1],
        )
    } else {
        result
    };
    if failed_scan {
        assert_eq!(result, Step::Failed(JobError::Refused { status: first }));
    } else if let Some(error) = cleanup {
        assert_eq!(result, Step::Failed(error));
    } else {
        assert_eq!(
            result,
            Step::Done(super::Summary {
                sheets: request.job.sheets
            })
        );
    }
    kani::cover!(
        !failed_scan && status == ScsiStatus::CheckCondition,
        "end command requires diagnosis"
    );
    kani::cover!(
        failed_scan && status == ScsiStatus::CheckCondition,
        "first error survives end diagnosis"
    );
    kani::cover!(
        failed_scan && first != last && matches!(status, ScsiStatus::Unrecognized(_)),
        "first error survives refusal"
    );
    kani::cover!(
        failed_scan && status == ScsiStatus::Busy,
        "first error survives busy limit"
    );
    kani::cover!(
        !failed_scan && matches!(result, Step::Failed(_)),
        "cleanup failure"
    );
    kani::cover!(
        !failed_scan && matches!(result, Step::Done(_)),
        "completed count"
    );
}

#[kani::proof]
#[kani::unwind(9)]
fn feed_and_registration() {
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
    let bytes: [u8; 49] = kani::any();
    let length: usize = kani::any();
    kani::assume(length <= bytes.len());
    let reply = &bytes[..length];
    let next = request.replied(ScsiStatus::Good, reply);
    if length < 48 {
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
    if bytes[3] < 128 {
        assert_eq!(status.paper(), PaperPath::TopChute);
        assert!(matches!(next, Step::Execute(start) if start.job.phase == Phase::Start));
        kani::cover!(bytes[2] >= 128, "chute takes precedence");
    } else if bytes[2] >= 128 {
        assert_eq!(status.paper(), PaperPath::FrontSlot);
        assert_eq!(next, Step::Failed(JobError::UnsupportedPaperPath));
        kani::cover!(length == 48, "front slot refused");
    } else {
        assert_eq!(status.paper(), PaperPath::Absent);
        assert_eq!(next, Step::Failed(JobError::NoPaper));
        kani::cover!(length > 48, "empty feeder");
    }
    kani::cover!(host == [255; 8], "no registered host");
    kani::cover!(host[7] == 0 && host[0] == 255, "registered host");
}

fn setup_command(accepted: u8) -> Option<(Awaiting, Phase)> {
    let awaiting = |step: Step<'_>| {
        let Step::Execute(request) = step else {
            return None;
        };
        Some(request)
    };
    let advance = |current: Awaiting| awaiting(current.replied(ScsiStatus::Good, &[]));
    let cancel = awaiting(super::start())?;
    let pre_read = advance(cancel)?;
    let parameters = advance(pre_read)?;
    let status = advance(parameters)?;
    let start = awaiting(status.replied(ScsiStatus::Good, &[0; 48]))?;
    let feed = awaiting(start.replied(ScsiStatus::Good, &[0; 8]))?;
    Some(match accepted {
        0 => (cancel, Phase::CancelRead),
        1 => (pre_read, Phase::PreRead),
        2 => (parameters, Phase::Parameters),
        3 => (status, Phase::Status),
        4 => (start, Phase::Start),
        5 => (feed, Phase::NextSheet),
        _ => return None,
    })
}

#[kani::proof]
#[kani::unwind(5)]
fn setup_boundary() {
    let accepted: u8 = kani::any();
    kani::assume(accepted <= 5);
    let Some((request, phase)) = setup_command(accepted) else {
        panic!("missing setup command");
    };
    assert!(request.job.phase == phase);
    let started = accepted == 5;
    let Step::Execute(sense) = request.replied(ScsiStatus::CheckCondition, &[]) else {
        panic!("missing sense after refusal");
    };
    assert!(matches!(
        (started, sense.job.phase),
        (false, Phase::SenseAfterRefusal) | (true, Phase::SenseAfterNextSheet)
    ));
    let unavailable = kani::any();
    let code = kani::any();
    let (status, error) = if unavailable {
        (ScsiStatus::CheckCondition, JobError::SenseUnavailable)
    } else {
        (
            ScsiStatus::Unrecognized(code),
            JobError::Refused { status: code },
        )
    };
    let failure = sense.replied(status, &[]);
    assert!(matches!(failure, Step::Execute(_)) == started);
    let result = if started {
        let Step::Execute(cleanup) = failure else {
            panic!("missing cleanup after feed refusal");
        };
        assert!(
            matches!(cleanup.job.phase, Phase::EndJob { outcome: Err(first) } if first == error)
        );
        cleanup.replied(ScsiStatus::Good, &[])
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
#[kani::unwind(4)]
fn sheet_end() {
    use super::{Condition, Summary};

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
    if qualifier == 3 {
        assert_eq!(outcome, Ok(()));
        assert_eq!(result, Step::Done(Summary { sheets }));
        kani::cover!(sheets == 0, "no sheets fed");
        kani::cover!(sheets == u32::MAX, "full count at end of stack");
    } else {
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
fn side_completion() {
    use super::Sequence;

    let mut request = read();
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
    let data = [sheet.page(side), sequence.byte(), payload];
    let Step::Store(chunk) = request.replied(ScsiStatus::CheckCondition, &data) else {
        panic!("missing final image chunk");
    };
    assert_eq!((chunk.sheet_number(), chunk.side()), (sheets, side));
    assert_eq!(chunk.data(), [payload]);
    let Step::Execute(sense) = chunk.stored() else {
        panic!("missing sense after final chunk");
    };
    let mut end = [0; 14];
    end[0] = 0xf0;
    end[7] = 6;
    end[2] = 0x40;
    let Step::Execute(size) = sense.replied(ScsiStatus::Good, &end) else {
        panic!("missing dimension request");
    };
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
        Side::Back => (Phase::NextSheet, sheet.next(), sheets.saturating_add(1)),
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
        side == Side::Back && height == 65535 && sheets == 1,
        "first sheet fully delivered"
    );
    kani::cover!(
        side == Side::Back && request.job.sheets == u32::MAX,
        "saturated count after back"
    );
}
