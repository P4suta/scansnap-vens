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
