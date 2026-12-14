use super::{
    ControlError, Failure, JobFailure, Recovery, ScanError, Scanned, SessionError, recovery,
};
use vens_core::{
    job::{JobError, Summary},
    sense::Condition,
};

#[kani::proof]
fn recovery_sheet() {
    let count: usize = kani::any();
    // The caller reports saved images only when at least one file exists.
    kani::assume(count > 0);
    let sheets: u32 = kani::any();
    let release_failed = kani::any();
    let overlap: bool = kani::any();
    let error = if release_failed {
        JobFailure::Release {
            summary: Summary { sheets },
            failure: ControlError::Release(-1),
        }
    } else if overlap {
        JobFailure::Scan {
            failure: ScanError::Job(JobError::Condition(Condition::DoubleFeed)),
            release: if kani::any() {
                Ok(())
            } else {
                Err(ControlError::Release(-1))
            },
        }
    } else {
        JobFailure::Scan {
            failure: ScanError::Sink(()),
            release: Ok(()),
        }
    };
    let trace_only: bool = kani::any();
    let outcome = if trace_only {
        Ok(Scanned {
            sheets,
            keepalive_replies: kani::any(),
        })
    } else {
        Err(Failure::<(), ()>::Session(SessionError::Job(error)))
    };
    let expected = (trace_only || release_failed) && count as u128 == u128::from(sheets) * 2;
    let advice = recovery(&outcome, count);
    assert_eq!(
        matches!(advice, Recovery::CompareOriginals),
        !trace_only && !release_failed && overlap
    );
    match advice {
        Recovery::CompareOriginals => {
            assert!(!expected);
            kani::cover!(count == 6, "check originals after paired images");
            kani::cover!(count == 3, "check originals after an unpaired image");
        }
        Recovery::AllSaved => {
            assert!(expected);
            kani::cover!(
                !trace_only && sheets == u32::MAX,
                "complete maximum sheet count"
            );
            kani::cover!(trace_only && sheets == 1, "trace failed after both sides");
        }
        Recovery::Reload(sheet) => {
            assert!(!expected);
            assert_eq!(2 * sheet as u128, count as u128 + 1);
            kani::cover!(count == 1, "first front saved");
            kani::cover!(count == usize::MAX, "last possible unpaired front");
        }
        Recovery::Resume(sheet) => {
            assert!(!expected);
            assert_eq!(2 * sheet as u128, count as u128 + 2);
            kani::cover!(
                !trace_only && release_failed && count == 4 && sheets == 3,
                "missing pair after release"
            );
            kani::cover!(
                !trace_only && !release_failed && count == 2,
                "continue after both sides"
            );
            kani::cover!(
                trace_only && count == 2 && sheets == 2,
                "trace failed with missing pair"
            );
        }
    }
}
