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

    let request = read();
    let command = request.command();
    let page = command.cdb().bytes()[10];
    let sequence = command.cdb().bytes()[11];
    let check = kani::any();
    let status = if check {
        ScsiStatus::CheckCondition
    } else {
        ScsiStatus::Good
    };
    let reply: [u8; 3] = kani::any();
    let length: usize = kani::any();
    kani::assume(length <= reply.len());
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
        assert!(matches!(chunk.data(), [byte] if *byte == reply[2]));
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
}

fn rejected(step: Step<'_>, expected: super::ChunkError) {
    let Step::Execute(end) = step else {
        panic!("missing cleanup");
    };
    assert!(matches!(end.job.phase, Phase::EndJob {
        outcome: Err(JobError::Chunk(actual))
    } if actual == expected));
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
    let no_data = [0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80, 0x13];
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
