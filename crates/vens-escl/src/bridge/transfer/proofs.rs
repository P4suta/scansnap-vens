use super::{Action, Run};
use crate::bridge::{Activity, Phase, Sides, Transfer};

fn aligned(run: &Run) -> bool {
    let Activity::Busy(job) = &run.bridge.activity else {
        return false;
    };
    let Phase::Scanning { waiter } = job.phase else {
        return false;
    };
    let model = &run.model;
    let (a, b) = match (job.pages.head, job.pages.slots) {
        (0, [a, b]) | (1, [b, a]) => (a, b),
        _ => return false,
    };
    let transfer = match job.transfer {
        Transfer::Idle => !model.writing && model.assigned.is_none(),
        Transfer::Writing => model.writing && model.assigned.is_some(),
        Transfer::Retry(page) => !model.writing && model.assigned == Some(page),
    };
    let sides = if run.duplex {
        Sides::Both
    } else {
        Sides::Front
    };
    job.id == run.id
        && job.sides == sides
        && job.delivered == model.completed
        && job.touched == super::NOW
        && job.fault_until.is_none()
        && job.fault_writes == 0
        && job.pages.len == usize::from(a.is_some()) + usize::from(b.is_some())
        && a == model.first
        && b == model.second
        && (a.is_some() || b.is_none())
        && waiter.is_some() == model.waiting
        && (!model.waiting || model.pending() == 0)
        && transfer
}

fn three_actions(mut run: Run) -> Run {
    let actions: [Action; 3] = kani::any();
    for action in actions {
        if !run.accepts(action) {
            break;
        }
        run = run.step(action);
        assert!(aligned(&run));
    }
    run
}

#[kani::proof]
#[kani::unwind(17)]
fn transfer_order() {
    let Some(start) = Run::reserved(kani::any()) else {
        panic!("missing job");
    };
    assert!(aligned(&start));
    let run = three_actions(start);
    assert!(run.fed <= 3 && run.model.completed <= 1);
    kani::cover!(run.model.completed == 1, "successful write");
    kani::cover!(
        run.model.assigned.is_some() && !run.model.writing,
        "failed write"
    );
    kani::cover!(!run.duplex && run.fed >= 2, "simplex feed");
}
