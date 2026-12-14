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
        && job.lost == model.lost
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

fn aligned_run() -> Run {
    let Some(mut run) = Run::reserved(kani::any()) else {
        panic!("missing job");
    };
    run.model = kani::any();
    run.fed = kani::any();
    let Activity::Busy(job) = &mut run.bridge.activity else {
        panic!("missing reservation");
    };
    let model = &run.model;
    job.phase = Phase::Scanning {
        waiter: model.waiting.then_some(()),
    };
    job.delivered = model.completed;
    job.lost = model.lost;
    job.transfer = match (model.writing, model.assigned) {
        (true, _) => Transfer::Writing,
        (false, Some(page)) => Transfer::Retry(page),
        (false, None) => Transfer::Idle,
    };
    job.pages.head = usize::from(kani::any::<bool>());
    job.pages.slots = if job.pages.head == 0 {
        [model.first, model.second]
    } else {
        [model.second, model.first]
    };
    job.pages.len = usize::from(model.first.is_some()) + usize::from(model.second.is_some());
    kani::assume(aligned(&run));
    run
}

// Any aligned state after the first three operations can enter the second segment.
#[kani::proof]
#[kani::unwind(17)]
fn transfer_continuation() {
    let run = aligned_run();
    kani::assume(run.fed <= 3 && run.model.completed <= 1);
    let failed_first = run.fed == 1
        && !run.model.writing
        && run.model.assigned == Some(1)
        && run.model.first.is_none()
        && run.model.completed == 0;
    let run = three_actions(run);
    kani::cover!(
        failed_first
            && run.model.writing
            && run.model.assigned == Some(1)
            && run.model.first == Some(2),
        "retry with queued successor"
    );
    kani::cover!(run.model.completed == 2, "two successful writes");
    kani::cover!(run.model.pending() == 3, "in flight with full queue");
}

// `transfer_order` checks the initial agreement.
// One permitted action preserves the agreement regardless of the history length.
#[kani::proof]
#[kani::unwind(17)]
fn transfer_invariant() {
    use crate::bridge::Side;

    let run = aligned_run();
    let action: Action = kani::any();
    kani::assume(run.accepts(action));
    let side = if kani::any() { Side::Front } else { Side::Back };
    let page: u8 = kani::any();
    let completed = run.model.completed;
    let lost = run.model.lost;
    let full = run.model.second.is_some();
    let wanted = run.duplex || side == Side::Front;
    let incoming = matches!(action, Action::Feed) && wanted;
    let dropped = incoming && (full || lost > 0);
    let pending = run.model.pending();
    let waiting = run.model.waiting;
    let retry =
        matches!(action, Action::Next) && !run.model.writing && run.model.assigned.is_some();

    let next = run.apply(action, side, page);
    assert!(aligned(&next));
    let written = matches!(action, Action::Success);
    assert_eq!(
        next.model.completed,
        if written && completed < u32::MAX {
            completed + 1
        } else {
            completed
        }
    );
    assert_eq!(
        next.model.lost,
        if dropped && lost < u32::MAX {
            lost + 1
        } else {
            lost
        }
    );
    assert_eq!(
        pending + u32::from(incoming),
        next.model.pending() + u32::from(written) + u32::from(dropped)
    );
    if incoming && lost > 0 {
        assert_eq!(next.model.waiting, waiting);
        assert_eq!(next.model.pending(), pending);
    }
    kani::cover!(retry && full, "retry ahead of two successors");
    kani::cover!(dropped && lost == 1 && full, "second lost page");
    kani::cover!(dropped && lost == u32::MAX, "saturated loss count");
    kani::cover!(dropped && !full && pending > 0, "gap with room in queue");
    kani::cover!(dropped && waiting, "gap with waiting reader");
    kani::cover!(written && completed == u32::MAX, "saturated delivery count");
    kani::cover!(
        matches!(action, Action::Feed) && !wanted && full,
        "simplex skips full queue"
    );
}

#[kani::proof]
#[kani::unwind(17)]
fn foreign_job() {
    use super::request;
    use crate::bridge::{Effect, Input, Moment, Request, Response};
    use crate::uuid::Uuid;

    let mut run = aligned_run();
    let id = Uuid::from_bytes(kani::any());
    kani::assume(id != run.id);
    let now = Moment::from_millis(kani::any());
    let operation: u8 = kani::any();
    let input = match operation {
        0 => request(Request::NextDocument(id)),
        1 => request(Request::DeleteJob(id)),
        _ => Input::PageWritten {
            id,
            returned: kani::any(),
        },
    };
    let (bridge, effects) = run.bridge.handle(input, now);
    if operation < 2 {
        assert!(matches!(
            effects.0,
            [
                Some(Effect::Reply {
                    response: Response::NotFound,
                    ..
                }),
                None
            ]
        ));
    } else {
        assert!(matches!(effects.0, [None, None]));
    }
    run.bridge = bridge;
    assert!(aligned(&run));
    kani::cover!(
        operation == 0 && run.model.first.is_some(),
        "foreign read with a queued page"
    );
    kani::cover!(
        operation == 1 && run.model.waiting,
        "foreign deletion with a waiting reader"
    );
    kani::cover!(operation > 1 && run.model.writing, "stale page completion");
}
