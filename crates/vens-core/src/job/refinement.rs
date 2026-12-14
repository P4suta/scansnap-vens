use super::{
    Awaiting, Job, JobError, Phase, ScsiStatus, Side, Stage, Step,
    proofs::{failed, read},
    specification::{Action, Cleanup},
};

// Every edge within an image transfer decreases a natural number.
// A stored fragment can only await its final diagnosis, so it ranks below every other read.
fn rank(job: Job) -> u64 {
    let (reading, serial, remaining, command) = match job.phase {
        Phase::Read { sequence, .. } => (1, !sequence.byte(), !job.no_data, 1),
        Phase::SenseAfterRead {
            read: super::ImageRead::Empty(sequence),
            ..
        } => (1, !sequence.byte(), !job.no_data, 0),
        Phase::SenseAfterRead {
            read: super::ImageRead::Stored,
            ..
        } => (0, 0, 0, 0),
        _ => panic!("rank outside a side"),
    };
    u64::from_be_bytes([0, 0, 0, reading, serial, remaining, command, !job.busy])
}

fn progress(before: Job, step: Step<'_>) {
    let job = match step {
        Step::Execute(next) => next.job,
        Step::Pause(retry) => {
            let Step::Execute(next) = retry.resumed() else {
                panic!("retry must resume");
            };
            next.job
        }
        _ => panic!("unexpected read continuation"),
    };
    assert_eq!(
        (job.sheet, job.sheets, job.stage),
        (before.sheet, before.sheets, Stage::Running)
    );
    match job.phase {
        Phase::Read { .. } | Phase::SenseAfterRead { .. } => assert!(rank(job) < rank(before)),
        Phase::PixelSize { .. } | Phase::SenseAfterRejectedRead { .. } | Phase::EndJob { .. } => {}
        _ => panic!("unexpected exit from a side"),
    }
}

pub(super) fn wire_status(status: u32, length: usize) -> ScsiStatus {
    let mut frame = [0; 40];
    let Ok(size) = u32::try_from(length) else {
        panic!("oversize transport length");
    };
    frame[0..4].copy_from_slice(&(40 + size).to_be_bytes());
    frame[4..8].copy_from_slice(b"VENS");
    frame[12..16].copy_from_slice(&status.to_be_bytes());
    let Ok(header) = crate::command::ReplyHeader::decode(&frame) else {
        panic!("valid transport header rejected");
    };
    assert_eq!(usize::try_from(header.payload_length()), Ok(length));
    header.status()
}

// Storage can't cancel a required diagnosis or advance the page position.
pub(super) fn storage_failed(
    before: Job,
    operation: super::specification::requests::Operation,
    status: u32,
    step: Step<'_>,
) {
    use super::specification::{Diagnosis, Exchange, diagnosis, unique};

    let error = JobError::StorageFailed;
    let phase = match unique(diagnosis(Exchange::Reserved(operation), status)) {
        Ok(Diagnosis::Request) => Phase::SenseAfterRejectedRead { error },
        Ok(Diagnosis::Unchecked) => Phase::EndJob {
            outcome: Err(error),
        },
        _ => panic!("storage outside a reserved job"),
    };
    let Step::Execute(next) = step else {
        panic!("storage failure must start cleanup");
    };
    assert_eq!(next.prior_failure(), Some(error));
    assert_eq!(
        next.job,
        Job {
            phase,
            busy: 0,
            ..before
        }
    );
}

fn image_request(at: super::specification::Position) -> Awaiting {
    let side = if at.back { Side::Back } else { Side::Front };
    let (sheet, serial) = crate::scan::counters(at.ordinal, at.sequence);
    Awaiting {
        job: Job {
            stage: Stage::Running,
            phase: Phase::Read {
                side,
                sequence: serial,
            },
            sheet,
            sheets: kani::any(),
            no_data: kani::any(),
            busy: kani::any(),
        },
    }
}

#[kani::proof]
#[kani::solver(minisat)]
#[kani::unwind(13)]
fn image_identifiers() {
    use super::{
        ChunkError, ImageRead, Pause,
        specification::{self, Position, PrefixFault, Read, Reply, unique},
    };
    extern crate alloc;

    let at: Position = kani::any();
    let request = image_request(at);
    let Phase::Read {
        side,
        sequence: serial,
    } = request.job.phase
    else {
        panic!("missing image request");
    };
    let wire: Reply = kani::any();
    let length = wire.length;
    kani::assume(length <= 0x0030_0040);
    let mut reply = alloc::vec![0u8; length.max(3)];
    reply[0] = wire.page;
    reply[1] = wire.sequence;
    reply[2] = kani::any();

    let Ok(rule) = unique(specification::read(at, wire, request.job.busy)) else {
        panic!("invalid READ specification");
    };
    let page = at.page();
    let sequence = at.sequence;
    let command = request.command();
    assert_eq!(command.cdb().bytes()[10..12], [page, sequence]);
    let status = wire_status(wire.status, length);
    let check = wire.status == 2;
    let step = request.replied(status, &reply[..length]);
    let store = length > 2 && matches!(rule, Read::Advance | Read::SequenceLimit | Read::Ask);
    assert_eq!(matches!(step, Step::Store(_)), store);
    let next = if let Step::Store(chunk) = step {
        assert_eq!(chunk.data().len(), length - 2);
        assert_eq!(chunk.data().as_ptr(), reply[2..].as_ptr());
        assert_eq!(chunk.job.no_data, 0);
        assert_eq!(chunk.job.busy, 0);
        assert_eq!(
            (chunk.sheet_number(), chunk.side()),
            (request.job.sheets, side)
        );
        chunk.stored()
    } else {
        step
    };
    progress(request.job, next);
    match rule {
        Read::Wait => {
            let Step::Pause(pause) = next else {
                panic!("missing busy retry");
            };
            assert_eq!(pause.pause(), Pause::Busy);
            let retry = Awaiting {
                job: Job {
                    busy: request.job.busy + 1,
                    ..request.job
                },
            };
            assert_eq!(pause.job, retry.job);
            assert_eq!(pause.resumed(), Step::Execute(retry));
            assert_eq!(retry.command(), command);
        }
        Read::BusyLimit => failed(next, JobError::RetriesExhausted(Pause::Busy)),
        Read::Refused => failed(
            next,
            JobError::Refused {
                status: wire.status,
            },
        ),
        Read::Reject { fault, diagnose } => {
            let error = match fault {
                PrefixFault::Short => ChunkError::Truncated {
                    expected: 2,
                    actual: length,
                },
                PrefixFault::WrongPage => ChunkError::PageMismatch {
                    expected: page,
                    actual: wire.page,
                },
                PrefixFault::WrongSequence => ChunkError::SequenceMismatch {
                    expected: sequence,
                    actual: wire.sequence,
                },
            };
            if diagnose {
                let Step::Execute(sense) = next else {
                    panic!("missing sense after a rejected image");
                };
                let diagnose = Awaiting {
                    job: Job {
                        busy: 0,
                        phase: Phase::SenseAfterRejectedRead {
                            error: JobError::Chunk(error),
                        },
                        ..request.job
                    },
                };
                assert_eq!(sense, diagnose);
                assert_eq!(sense.prior_failure(), Some(JobError::Chunk(error)));
                assert_eq!(diagnose.command().cdb().bytes(), &[3, 0, 0, 0, 18, 0]);
            } else {
                failed(next, JobError::Chunk(error));
            }
        }
        Read::SequenceLimit => failed(next, JobError::SequenceExhausted),
        Read::Advance | Read::Ask => {
            let Step::Execute(awaiting) = next else {
                panic!("missing continuation");
            };
            let phase = if rule == Read::Advance {
                Phase::Read {
                    side,
                    sequence: crate::scan::counters(at.ordinal, sequence + 1).1,
                }
            } else {
                Phase::SenseAfterRead {
                    side,
                    read: if store {
                        ImageRead::Stored
                    } else {
                        ImageRead::Empty(serial)
                    },
                }
            };
            assert_eq!(
                awaiting.job,
                Job {
                    phase,
                    busy: 0,
                    no_data: if store { 0 } else { request.job.no_data },
                    ..request.job
                }
            );
        }
    }
    kani::cover!(rule == Read::Wait && length == 34, "busy payload skipped");
    kani::cover!(
        rule == Read::BusyLimit && length > 2,
        "busy limit before storage"
    );
    kani::cover!(
        rule == Read::Refused && length > 2,
        "unknown status before storage"
    );
    kani::cover!(check && length == 0, "empty check condition");
    kani::cover!(check && length == 3 && reply[0] != page, "wrong final page");
    kani::cover!(
        matches!(
            rule,
            Read::Reject {
                fault: PrefixFault::WrongSequence,
                ..
            }
        ) && length == 2,
        "wrong sequence"
    );
    kani::cover!(
        check && sequence == 255 && matches!(step, Step::Store(_)),
        "final chunk"
    );
    kani::cover!(!check && matches!(step, Step::Store(_)), "ordinary chunk");
}

// The identifier proof establishes that precisely these replies reach storage.
// A separate proof keeps the full buffer cases within the memory limit.
#[kani::proof]
#[kani::solver(minisat)]
#[kani::unwind(7)]
fn fragment_storage_failure() {
    use super::specification::{Position, requests::Operation};
    extern crate alloc;

    let at: Position = kani::any();
    let page = at.page();
    let sequence = at.sequence;
    let request = image_request(at);
    let check = kani::any();
    let status = if check { 2 } else { 0 };
    let length: usize = kani::any();
    kani::assume((3..=0x0030_0040).contains(&length));
    let mut reply = alloc::vec![0u8; length];
    reply[0] = page;
    reply[1] = sequence;
    reply[2] = kani::any();
    let Step::Store(chunk) = request.replied(wire_status(status, length), &reply) else {
        panic!("matching image data must reach storage");
    };
    storage_failed(
        Job {
            no_data: 0,
            ..request.job
        },
        Operation::Image { page, sequence },
        status,
        chunk.rejected(),
    );
    kani::cover!(
        check && sequence == 255,
        "storage refused the last sequence"
    );
    kani::cover!(!check && at.back, "storage refused a back fragment");
    kani::cover!(
        request.job.sheets == u32::MAX && page == 0,
        "first front after count saturation"
    );
    kani::cover!(length == 0x0030_0040, "full image buffer");
}

// Fix one command at a time so Kani can remove unrelated phases before checking the buffer.
fn check_cleanup(pending: Cleanup) -> (u32, u8, Action, JobError) {
    use super::{
        Pause,
        specification::{cleanup, unique},
    };
    extern crate alloc;

    // Preserve the original value even for error and phase combinations the driver never enters.
    let prior: JobError = kani::any();
    let outcome = Err(prior);
    let phase = match pending {
        Cleanup::ReadSense => Phase::SenseAfterRejectedRead { error: prior },
        Cleanup::End => Phase::EndJob { outcome },
        Cleanup::EndSense => Phase::SenseAfterEnd { outcome },
    };
    let busy: u8 = kani::any();
    let job = Job {
        phase,
        busy,
        no_data: kani::any(),
        ..read().job
    };
    let request = Awaiting { job };
    assert_eq!(request.prior_failure(), Some(prior));
    let opcode = if pending == Cleanup::End {
        [0xd6, 0, 0, 0, 0, 0]
    } else {
        [3, 0, 0, 0, 18, 0]
    };
    assert_eq!(request.command().cdb().bytes(), opcode);

    let status: u32 = kani::any();
    let len: usize = kani::any();
    kani::assume(len <= 0x0030_0040);
    let mut bytes = alloc::vec![0u8; len.max(18)];
    bytes[..18].copy_from_slice(&kani::any::<[u8; 18]>());
    let step = request.replied(wire_status(status, len), &bytes[..len]);
    let Ok(action) = unique(cleanup(pending, status, busy)) else {
        panic!("invalid cleanup specification");
    };
    match action {
        Action::Wait => {
            let Step::Pause(retry) = step else {
                panic!("cleanup must wait before retrying");
            };
            assert_eq!(retry.pause(), Pause::Busy);
            let Step::Execute(resumed) = retry.resumed() else {
                panic!("cleanup retry must resume");
            };
            assert_eq!(
                resumed.job,
                Job {
                    busy: busy + 1,
                    ..job
                }
            );
        }
        Action::SendEnd | Action::DiagnoseEnd => {
            let phase = if action == Action::SendEnd {
                Phase::EndJob { outcome }
            } else {
                Phase::SenseAfterEnd { outcome }
            };
            let Step::Execute(next) = step else {
                panic!("cleanup must proceed to the next command");
            };
            assert_eq!(
                next.job,
                Job {
                    phase,
                    busy: 0,
                    ..job
                }
            );
        }
        Action::Report => {
            assert!(matches!(step, Step::Failed(error) if error == prior));
        }
    }
    (status, busy, action, prior)
}

#[kani::proof]
#[kani::unwind(7)]
fn rejected_read_cleanup() {
    let (status, busy, action, prior) = check_cleanup(Cleanup::ReadSense);
    kani::cover!(
        action == Action::Wait && busy == 99,
        "last rejected read diagnosis retry"
    );
    kani::cover!(
        matches!(prior, JobError::Chunk(_)) && status == 2 && action == Action::SendEnd,
        "diagnosis refused after invalid prefix"
    );
    kani::cover!(
        prior == JobError::StorageFailed && status == 0 && action == Action::SendEnd,
        "end after storage failure and successful diagnosis"
    );
    kani::cover!(
        status == 8 && busy == 100 && action == Action::SendEnd,
        "new end budget after failed diagnosis"
    );
}

#[kani::proof]
#[kani::unwind(7)]
fn end_rejected_read() {
    let (status, busy, action, prior) = check_cleanup(Cleanup::End);
    let prefix = matches!(prior, JobError::Chunk(_));
    kani::cover!(
        prefix && action == Action::DiagnoseEnd,
        "rejected end keeps prefix error"
    );
    kani::cover!(
        prefix && status == 0 && action == Action::Report,
        "successful end keeps prefix error"
    );
    kani::cover!(
        prefix && busy == 99 && action == Action::Wait,
        "last end retry after invalid prefix"
    );
    kani::cover!(
        prior == JobError::StorageFailed && action == Action::DiagnoseEnd,
        "rejected end keeps storage error"
    );
    kani::cover!(
        matches!(
            prior,
            JobError::Chunk(super::ChunkError::Truncated {
                expected: 2,
                actual: 0
            })
        ) && status == 0,
        "empty image error after a successful end"
    );
    kani::cover!(
        prior == JobError::HeightOutOfRange { lines: 0 } && action == Action::DiagnoseEnd,
        "invalid height before end diagnosis"
    );
    kani::cover!(
        prior == JobError::SequenceExhausted && busy == 100 && status == 8,
        "sequence error after end retries run out"
    );
}

#[kani::proof]
#[kani::unwind(7)]
fn diagnose_rejected_end() {
    let (status, busy, action, prior) = check_cleanup(Cleanup::EndSense);
    kani::cover!(
        matches!(prior, JobError::Chunk(_)) && status == 2 && action == Action::Report,
        "prefix error after two refused diagnoses"
    );
    kani::cover!(
        prior == JobError::StorageFailed && status == 2 && action == Action::Report,
        "storage error after a refused diagnosis"
    );
    kani::cover!(
        prior == JobError::Condition(super::Condition::PaperJam)
            && status == 0
            && action == Action::Report,
        "jam after successful end diagnosis"
    );
    kani::cover!(
        prior == JobError::RetriesExhausted(super::Pause::NoDataYet) && status == 2,
        "data retry limit after refused end diagnosis"
    );
    kani::cover!(
        matches!(
            prior,
            JobError::Sense(super::SenseError::InvalidLength { .. })
        ) && action == Action::Wait,
        "malformed sense during end diagnosis retry"
    );
    kani::cover!(
        status == 8 && busy == 100 && action == Action::Report,
        "last diagnosis exhausted"
    );
    kani::cover!(action == Action::Wait, "diagnosis retry after rejected end");
}

pub(super) fn finding(
    decoded: Result<super::Condition, super::SenseError>,
) -> super::specification::Finding {
    use super::{Condition, specification::Finding};
    match decoded {
        Err(_) => Finding::Invalid,
        Ok(Condition::EndOfSide) => Finding::Boundary,
        Ok(Condition::NoPaper) => Finding::Empty,
        Ok(Condition::NoDataYet) => Finding::Pending,
        Ok(_) => Finding::Fault,
    }
}

#[kani::proof]
#[kani::unwind(7)]
fn sense_interpretation() {
    use super::specification::{self, Finding, Sense, unique};
    let (bytes, size) = super::sense::proofs::reply();
    let observation = Sense {
        length: size,
        response: bytes[0],
        additional: bytes[7],
        flags: bytes[2],
        code: bytes[12],
        qualifier: bytes[13],
    };
    let Ok(expected) = unique(specification::diagnose(observation)) else {
        panic!("invalid sense specification");
    };
    let decoded = super::sense::decode(&bytes[..size]);
    let actual = finding(decoded);
    assert_eq!(actual, expected);
    kani::cover!(actual == Finding::Boundary, "end classification");
    kani::cover!(actual == Finding::Empty, "exhaustion classification");
    kani::cover!(actual == Finding::Pending, "temporary classification");
    kani::cover!(
        actual == Finding::Fault
            && (bytes[2] & 15, bytes[12], bytes[13]) == (3, 0x80, 7)
            && decoded == Ok(super::Condition::DoubleFeed),
        "multi-feed indication"
    );
    kani::cover!(
        actual == Finding::Invalid && size >= 14,
        "malformed sense framing"
    );
    kani::cover!(
        actual == Finding::Invalid && size == 65_554 && bytes[0] == 0x70 && bytes[7] == 10,
        "low word aliases a complete diagnosis"
    );
}

#[kani::proof]
#[kani::unwind(7)]
fn sense_refusal() {
    use super::{ImageRead, Pause};
    let mut sense = read();
    let Phase::Read { side, sequence } = sense.job.phase else {
        panic!("missing read");
    };
    let stored = kani::any();
    sense.job.phase = Phase::SenseAfterRead {
        side,
        read: if stored {
            ImageRead::Stored
        } else {
            ImageRead::Empty(sequence)
        },
    };
    sense.job.busy = kani::any();
    sense.job.no_data = kani::any();
    let (bytes, size) = super::sense::proofs::reply();
    let data = &bytes[..size];
    let status = kani::any();
    kani::assume(status != 0);
    let next = sense.replied(wire_status(status, size), data);
    progress(sense.job, next);
    match status {
        2 => {
            failed(next, JobError::SenseUnavailable);
            kani::cover!(stored, "recursive sense refused");
        }
        8 if sense.job.busy < 100 => {
            let Step::Pause(pause) = next else {
                panic!("missing busy retry");
            };
            assert_eq!(pause.pause(), Pause::Busy);
            assert_eq!(
                pause.job,
                Job {
                    busy: sense.job.busy + 1,
                    ..sense.job
                }
            );
            kani::cover!(
                stored && sense.job.busy == 99,
                "last busy retry after final data"
            );
        }
        8 => {
            failed(next, JobError::RetriesExhausted(Pause::Busy));
            kani::cover!(sense.job.busy == 100, "busy sense exhausted");
        }
        _ => {
            failed(next, JobError::Refused { status });
            kani::cover!(size == 18, "refusal despite diagnostic bytes");
            kani::cover!(size == 0x0030_0040, "refusal with a full scan buffer");
        }
    }
}

#[kani::proof]
#[kani::unwind(7)]
fn read_sense() {
    use super::{
        Pause,
        specification::{self, Finding, Origin, Recovery, unique},
    };

    let mut request = read();
    request.job.no_data = kani::any();
    let Phase::Read { side, sequence } = request.job.phase else {
        panic!("missing read");
    };
    // The identifier proof separates accepted reads from rejected reads before diagnosis.
    let stored: bool = kani::any();
    let read = if stored {
        super::ImageRead::Stored
    } else {
        super::ImageRead::Empty(sequence)
    };
    let sense = Awaiting {
        job: Job {
            phase: Phase::SenseAfterRead { side, read },
            busy: kani::any(),
            ..request.job
        },
    };
    assert_eq!(sense.command().cdb().bytes(), &[3, 0, 0, 0, 18, 0]);
    let (bytes, size) = super::sense::proofs::reply();
    let data = &bytes[..size];
    let next = sense.replied(ScsiStatus::Good, data);
    progress(sense.job, next);
    let origin = Origin::Image {
        back: side == Side::Back,
        sequence: sequence.byte(),
        stored,
    };
    let decoded = super::sense::decode(data);
    let finding = finding(decoded);
    let Ok(rule) = unique(specification::recover(origin, finding, request.job.no_data)) else {
        panic!("invalid recovery specification");
    };
    match rule {
        Recovery::Dimensions => {
            let Step::Execute(dimensions) = next else {
                panic!("missing dimensions");
            };
            assert_eq!(dimensions.job.phase, Phase::PixelSize { side });
            assert_eq!((dimensions.job.no_data, dimensions.job.busy), (0, 0));
            kani::cover!(stored, "last bytes before dimensions");
        }
        Recovery::EndStack => {
            assert!(
                matches!(next, Step::Execute(end) if end.job.phase == Phase::EndJob { outcome: Ok(()) })
            );
            kani::cover!(request.job.no_data > 0, "paper exhausted after waiting");
        }
        Recovery::Retry => {
            let Step::Pause(retry) = next else {
                panic!("missing no-data retry");
            };
            assert_eq!(retry.pause(), Pause::NoDataYet);
            assert_eq!(
                retry.job,
                Job {
                    no_data: request.job.no_data + 1,
                    ..request.job
                }
            );
            assert!(matches!(retry.resumed(), Step::Execute(read) if read.job == retry.job));
            kani::cover!(
                request.job.no_data == 99 && sense.job.busy == 99,
                "alternating retry limits"
            );
        }
        Recovery::DataLimit => failed(next, JobError::RetriesExhausted(Pause::NoDataYet)),
        Recovery::Abort => {
            failed(
                next,
                decoded.map_or_else(JobError::Sense, JobError::Condition),
            );
            kani::cover!(
                stored && finding == Finding::Pending,
                "data contradicts wait"
            );
            kani::cover!(
                stored && side == Side::Front && sequence.byte() == 0 && finding == Finding::Empty,
                "data contradicts empty feeder"
            );
            kani::cover!(
                !stored && side == Side::Back && finding == Finding::Empty,
                "missing back"
            );
            kani::cover!(size == 13, "short sense after read");
            kani::cover!(
                size == 0x0030_0040 && bytes[0] == 0x70 && bytes[2] == 0x40 && bytes[7] == 10,
                "oversized end of side after read"
            );
        }
    }
}
