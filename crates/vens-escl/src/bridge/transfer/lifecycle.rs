use super::{Run, request};
use crate::bridge::{Effect, Ending, Input, JobState, Moment, Request, Response, Side};

#[kani::proof]
#[kani::unwind(17)]
fn page_retention() {
    use crate::bridge::Unavailable;
    use crate::settings::{Requested, accept};

    let start: u64 = kani::any();
    let end: u64 = kani::any();
    kani::assume(start <= end);
    let elapsed = end - start;
    let then = Moment::from_millis(start);
    let now = Moment::from_millis(end);
    let Some(run) = Run::reserved(true) else {
        panic!("missing reservation");
    };
    let (bridge, _) = run.bridge.handle(
        Input::Page {
            side: Side::Front,
            page: 1,
        },
        then,
    );
    let (bridge, _) = bridge.handle(Input::Finished(Ending::Completed), then);
    let state: u8 = kani::any();
    let bridge = if state == 0 {
        bridge
    } else {
        let (writing, _) = bridge.handle(request(Request::NextDocument(run.id)), then);
        if state == 1 {
            writing
        } else {
            let returned = (state != 2).then_some(1);
            writing
                .handle(
                    Input::PageWritten {
                        id: run.id,
                        returned,
                    },
                    then,
                )
                .0
        }
    };
    let (bridge, effects) = bridge.handle(request(Request::Status), now);
    let [
        Some(Effect::Reply {
            response: Response::Status(status),
            ..
        }),
        None,
    ] = effects.0
    else {
        panic!("missing status response");
    };
    let job = status.job;
    let done = state == 2;
    let kept = state == 1 || elapsed < if done { 10_000 } else { 60_000 };
    assert_eq!(job.is_some(), kept);
    if let Some(job) = job {
        assert_eq!(job.id, run.id);
        assert_eq!(job.images_completed, u32::from(done));
        assert_eq!(job.images_to_transfer, u32::from(!done));
        assert_eq!(
            job.state,
            if done {
                JobState::Completed
            } else {
                JobState::Processing
            }
        );
    }
    let create = request(Request::CreateJob(accept(&Requested::default())));
    let (bridge, effects) = bridge.handle(create, now);
    if kept && !done {
        let busy = Effect::Reply {
            responder: (),
            response: Response::Unavailable(Unavailable::JobInProgress),
        };
        assert_eq!(effects.0, [Some(busy.clone()), None]);
        let (_, next) = bridge.handle(request(Request::NextDocument(run.id)), now);
        let expected = if state == 1 {
            busy
        } else {
            Effect::Transfer {
                responder: (),
                id: run.id,
                page: 1,
            }
        };
        assert_eq!(next.0, [Some(expected), None]);
        kani::cover!(state > 2 && elapsed == 59_999, "retry blocks another job");
    } else {
        assert!(matches!(effects.0, [Some(Effect::Start(_)), None]));
        let (bridge, created) = bridge.handle(Input::Reserved, now);
        assert!(matches!(
            created.0,
            [Some(Effect::Reply { response: Response::Created(path), .. }), None] if path.job() != run.id
        ));
        let (_, stale) = bridge.handle(request(Request::NextDocument(run.id)), now);
        assert_eq!(
            stale.0,
            [
                Some(Effect::Reply {
                    responder: (),
                    response: Response::NotFound
                }),
                None
            ]
        );
        kani::cover!(done && elapsed == 0, "new job after last write");
    }
    kani::cover!(state == 0 && elapsed == 59_999, "unread last millisecond");
    kani::cover!(state == 1 && elapsed > 60_000, "slow page write");
    kani::cover!(done && elapsed == 10_000, "completed hint expires");
    kani::cover!(state > 2 && elapsed == 60_000, "retry expires");
    kani::cover!(
        end == u64::MAX && state == 0 && elapsed == 1,
        "late unread page"
    );
}

#[kani::proof]
#[kani::unwind(17)]
fn fault_retention() {
    use crate::bridge::{AdfState, Fault, Observation};

    let start: u64 = kani::any();
    let written: u64 = kani::any();
    let query: u64 = kani::any();
    kani::assume(start <= written && written <= query);
    let success = kani::any();
    let now = Moment::from_millis(start);
    let Some(run) = Run::reserved(kani::any()) else {
        panic!("missing reservation");
    };
    let id = run.id;
    let (waiting, _) = run.bridge.handle(request(Request::NextDocument(id)), now);
    let (ended, effects) = waiting.handle(Input::Finished(Ending::Failed(Fault::Jam)), now);
    let observation = Observation::Fault(Fault::Jam);
    assert!(
        matches!(effects.0, [Some(Effect::Observation { id: job, observation: fault, .. }), None]
        if job == id && fault == observation)
    );
    let (settled, _) = ended.handle(
        Input::ObservationWritten {
            id,
            observation,
            success,
        },
        Moment::from_millis(written),
    );
    let (_, effects) = settled.handle(request(Request::Status), Moment::from_millis(query));
    let [
        Some(Effect::Reply {
            response: Response::Status(status),
            ..
        }),
        None,
    ] = effects.0
    else {
        panic!("missing fault status");
    };
    let visible = if success {
        query - written < 10_000
    } else {
        query - start < 60_000
    };
    if visible {
        assert_eq!(status.adf, AdfState::Jam);
        assert!(matches!(status.job, Some(job) if job.id == id && job.state == JobState::Aborted));
    } else {
        assert_eq!(status.adf, AdfState::Loaded);
        assert!(status.job.is_none());
    }
    kani::cover!(
        success && written - start > 60_000 && visible,
        "late fault acknowledgement"
    );
    kani::cover!(
        success && query - written == 10_000,
        "acknowledged fault expires"
    );
    kani::cover!(!success && query - start == 59_999, "unread fault retained");
    kani::cover!(!success && query - start == 60_000, "unread fault expires");
}

#[kani::proof]
#[kani::unwind(17)]
fn delete_during_transfer() {
    use super::NOW;
    use crate::bridge::Unavailable;

    let Some(run) = Run::reserved(true) else {
        panic!("missing reservation");
    };
    let id = run.id;
    let page: u8 = kani::any();
    let (waiting, _) = run.bridge.handle(request(Request::NextDocument(id)), NOW);
    let (writing, effects) = waiting.handle(
        Input::Page {
            side: Side::Front,
            page,
        },
        NOW,
    );
    assert!(
        matches!(effects.0, [Some(Effect::Transfer { page: value, .. }), None] if value == page)
    );
    let (queued, _) = writing.handle(
        Input::Page {
            side: Side::Back,
            page: kani::any(),
        },
        NOW,
    );
    let (deleted, effects) = queued.handle(request(Request::DeleteJob(id)), NOW);
    assert!(matches!(
        effects.0,
        [
            Some(Effect::Reply {
                response: Response::Deleted,
                ..
            }),
            None
        ]
    ));
    let returned = kani::any::<bool>().then_some(page);
    let (late, _) = deleted.handle(Input::PageWritten { id, returned }, NOW);
    let (late, _) = late.handle(
        Input::Page {
            side: Side::Front,
            page: kani::any(),
        },
        NOW,
    );
    let Some(job) = late.status(NOW).job else {
        panic!("the feeder is still running");
    };
    assert_eq!(job.state, JobState::Canceled);
    assert_eq!((job.images_completed, job.images_to_transfer), (0, 0));
    let (late, effects) = late.handle(request(Request::NextDocument(id)), NOW);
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
    let create = request(Request::CreateJob(crate::settings::accept(
        &crate::settings::Requested::default(),
    )));
    let (late, effects) = late.handle(create.clone(), NOW);
    assert!(matches!(
        effects.0,
        [
            Some(Effect::Reply {
                response: Response::Unavailable(Unavailable::JobInProgress),
                ..
            }),
            None
        ]
    ));
    let (idle, _) = late.handle(Input::Finished(Ending::Completed), NOW);
    assert!(idle.status(NOW).job.is_none());
    let (_, effects) = idle.handle(create, NOW);
    assert!(matches!(effects.0, [Some(Effect::Start(_)), None]));
    kani::cover!(returned.is_none(), "late success after deletion");
    kani::cover!(returned.is_some(), "late failure after deletion");
}

fn any_fault() -> crate::bridge::Fault {
    use crate::bridge::Fault;

    match kani::any::<u8>() {
        0 => Fault::Jam,
        1 => Fault::DoubleFeed,
        2 => Fault::Scanner,
        3 => Fault::CoverOpen,
        _ => Fault::Lost,
    }
}

fn drain<const OVERFLOW: bool>() -> (Ending, [u8; 2]) {
    use super::NOW;
    use crate::bridge::{Fault, Observation};

    let Some(run) = Run::reserved(true) else {
        panic!("missing reservation");
    };
    let id = run.id;
    let mut bridge = run.bridge;
    let pages: [u8; 2] = kani::any();
    for (side, page) in [(Side::Front, pages[0]), (Side::Back, pages[1])] {
        bridge = bridge.handle(Input::Page { side, page }, NOW).0;
    }
    if OVERFLOW {
        bridge = bridge
            .handle(
                Input::Page {
                    side: Side::Front,
                    page: kani::any(),
                },
                NOW,
            )
            .0;
    }
    let ending = if kani::any() {
        Ending::Completed
    } else {
        Ending::Failed(any_fault())
    };
    bridge = bridge.handle(Input::Finished(ending), NOW).0;
    for (index, expected) in pages.into_iter().enumerate() {
        let (writing, effects) = bridge.handle(request(Request::NextDocument(id)), NOW);
        assert!(
            matches!(effects.0, [Some(Effect::Transfer { page, id: job, .. }), None]
            if page == expected && job == id)
        );
        let Some(info) = writing.status(NOW).job else {
            panic!("missing active job");
        };
        assert_eq!(info.state, JobState::Processing);
        assert_eq!(usize::try_from(info.images_completed), Ok(index));
        assert_eq!(usize::try_from(info.images_to_transfer), Ok(2 - index));
        bridge = writing
            .handle(Input::PageWritten { id, returned: None }, NOW)
            .0;
    }
    let Some(job) = bridge.status(NOW).job else {
        panic!("missing terminal job");
    };
    assert_eq!((job.images_completed, job.images_to_transfer), (2, 0));
    let (_, effects) = bridge.handle(request(Request::NextDocument(id)), NOW);
    let expected = match ending {
        Ending::Failed(fault) => Some(fault),
        Ending::Completed => OVERFLOW.then_some(Fault::Lost),
    };
    if let Some(fault) = expected {
        assert_eq!(job.state, JobState::Aborted);
        assert!(
            matches!(effects.0, [Some(Effect::Observation { id: terminal, observation: Observation::Fault(actual), .. }), None]
            if terminal == id && actual == fault)
        );
    } else {
        assert_eq!(job.state, JobState::Completed);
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
    }
    (ending, pages)
}

#[kani::proof]
#[kani::unwind(17)]
fn drain_before_end() {
    use crate::bridge::Fault;

    let (ending, pages) = drain::<false>();
    kani::cover!(
        ending == Ending::Completed && pages[0] != pages[1],
        "completed after drain"
    );
    kani::cover!(ending == Ending::Failed(Fault::Jam), "jam after both pages");
    kani::cover!(
        ending == Ending::Failed(Fault::CoverOpen),
        "cover warning after both pages"
    );
    kani::cover!(
        ending == Ending::Failed(Fault::DoubleFeed),
        "overlap after both pages"
    );
    kani::cover!(
        ending == Ending::Failed(Fault::Scanner),
        "scanner failure after both pages"
    );
    kani::cover!(
        ending == Ending::Failed(Fault::Lost),
        "reported loss after both pages"
    );
}

#[kani::proof]
#[kani::unwind(17)]
fn drain_after_overflow() {
    use crate::bridge::Fault;

    let (ending, _) = drain::<true>();
    kani::cover!(
        ending == Ending::Failed(Fault::CoverOpen),
        "cover warning after a gap"
    );
    kani::cover!(
        ending == Ending::Failed(Fault::DoubleFeed),
        "overlap after a gap"
    );
    kani::cover!(
        ending == Ending::Failed(Fault::Scanner),
        "scanner failure after a gap"
    );
    kani::cover!(
        ending == Ending::Failed(Fault::Jam),
        "scanner fault takes precedence"
    );
    kani::cover!(
        ending == Ending::Failed(Fault::Lost),
        "reported loss after a gap"
    );
    kani::cover!(ending == Ending::Completed, "lost page aborts after drain");
}

fn latest_reader() -> (
    crate::bridge::Bridge<u8, u8, 2>,
    crate::bridge::Uuid,
    u8,
    u8,
) {
    use super::NOW;
    use crate::bridge::{Bridge, Unavailable, Uuid};
    use crate::settings::{Requested, accept};

    let reader: u8 = kani::any();
    let older: u8 = kani::any();
    let client: u8 = kani::any();
    kani::assume(reader != older && reader != client && older != client);
    let input = |responder, request| Input::Request { request, responder };
    let bridge = Bridge::<u8, u8, 2>::new(Uuid::from_bytes([0; 16]), [1; 16]);
    let create = Request::CreateJob(accept(&Requested::default()));
    let (bridge, _) = bridge.handle(input(client, create), NOW);
    let (bridge, effects) = bridge.handle(Input::Reserved, NOW);
    let [
        Some(Effect::Reply {
            response: Response::Created(path),
            responder,
        }),
        None,
    ] = effects.0
    else {
        panic!("missing job path");
    };
    assert_eq!(responder, client);
    let id = path.job();
    let next = Request::NextDocument(id);
    let (bridge, waiting) = bridge.handle(input(older, next), NOW);
    assert_eq!(waiting.0, [None, None]);
    let (bridge, displaced) = bridge.handle(input(reader, next), NOW);
    assert_eq!(
        displaced.0,
        [
            Some(Effect::Reply {
                responder: older,
                response: Response::Unavailable(Unavailable::Superseded)
            }),
            None
        ]
    );
    let (bridge, skipped) = bridge.handle(
        Input::Page {
            side: Side::Back,
            page: kani::any(),
        },
        NOW,
    );
    assert_eq!(skipped.0, [None, None]);
    (bridge, id, reader, client)
}

#[kani::proof]
#[kani::unwind(17)]
fn waiting_readers() {
    use super::NOW;
    let (bridge, id, reader, client) = latest_reader();
    let page = kani::any();
    let event: u8 = kani::any();
    let input = match event {
        0 => Input::Page {
            side: Side::Front,
            page,
        },
        1 => Input::Request {
            responder: client,
            request: Request::DeleteJob(id),
        },
        2 => Input::Abandoned,
        _ => Input::Finished(Ending::Completed),
    };
    let (bridge, effects) = bridge.handle(input, NOW);
    let not_found = Some(Effect::Reply {
        responder: reader,
        response: Response::NotFound,
    });
    match event {
        0 => assert!(
            matches!(effects.0, [Some(Effect::Transfer { responder, id: job, page: data }), None]
         if responder == reader && job == id && data == page)
        ),
        1 => assert_eq!(
            effects.0,
            [
                Some(Effect::Reply {
                    responder: client,
                    response: Response::Deleted
                }),
                not_found
            ]
        ),
        _ => assert_eq!(effects.0, [not_found, None]),
    }
    let (_, after) = bridge.handle(Input::Finished(Ending::Completed), NOW);
    assert_eq!(after.0, [None, None]);
    kani::cover!(event == 0, "front reaches latest reader");
    kani::cover!(event == 1, "deletion answers latest reader");
    kani::cover!(event == 2, "abandoned request answered");
    kani::cover!(event > 2, "end reaches latest reader");
}

#[kani::proof]
#[kani::unwind(17)]
fn waiting_fault() {
    use super::NOW;
    use crate::bridge::{Fault, Observation};

    let (bridge, id, reader, _) = latest_reader();
    let fault = any_fault();
    let (bridge, effects) = bridge.handle(Input::Finished(Ending::Failed(fault)), NOW);
    assert!(
        matches!(effects.0, [Some(Effect::Observation {responder, id: job, observation: Observation::Fault(actual)}), None]
        if responder == reader && job == id && actual == fault)
    );
    let (_, after) = bridge.handle(Input::Finished(Ending::Completed), NOW);
    assert_eq!(after.0, [None, None]);
    kani::cover!(fault == Fault::Jam, "fault reaches latest reader");
    kani::cover!(
        fault == Fault::CoverOpen,
        "cover warning reaches latest reader"
    );
    kani::cover!(fault == Fault::DoubleFeed, "overlap reaches latest reader");
    kani::cover!(
        fault == Fault::Scanner,
        "scan failure reaches latest reader"
    );
    kani::cover!(fault == Fault::Lost, "gap reaches latest reader");
}
