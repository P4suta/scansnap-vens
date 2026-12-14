use super::job_id;

impl<R, P> super::Effects<R, P> {
    pub fn single(self) -> super::Effect<R, P> {
        let [Some(effect), None] = self.0 else {
            panic!("the request must produce exactly one effect");
        };
        effect
    }
}

#[kani::proof]
#[kani::unwind(17)]
fn job_identifiers() {
    let seed: [u8; 16] = kani::any();
    let current: u32 = kani::any();
    let other: u32 = kani::any();
    let id = job_id(seed, current);
    let bytes = id.bytes();
    assert_eq!(bytes[6] >> 4, 4);
    assert_eq!(bytes[8] >> 6, 2);
    let index: usize = kani::any();
    kani::assume(index < 12);
    let mask = match index {
        6 => 0x0f,
        8 => 0x3f,
        _ => 0xff,
    };
    assert_eq!(bytes[index] & mask, seed[index] & mask);
    assert_eq!(id == job_id(seed, other), current == other);
    kani::cover!(current == 0 && other == u32::MAX, "job number extremes");
    kani::cover!(current == 255 && other == 256, "job number carry");
    kani::cover!(
        seed[6] == 0xff && seed[8] == 0,
        "version and variant changed"
    );
}

#[kani::proof]
#[kani::unwind(4)]
fn page_queue() {
    use super::Queue;

    let head = usize::from(kani::any::<u8>());
    let len: usize = kani::any();
    kani::assume(len <= 256);
    let tail = (head + len) % 256;
    let index = usize::from(kani::any::<u8>());
    // Expand independent inputs without a loop over an unfinished array.
    macro_rules! slots {
        (; $($item:expr),+) => { [$($item),+] };
        ($_step:ident $($rest:ident)*; $($item:expr),+) => {
            slots!($($rest)*; $($item),+, $($item),+)
        };
    }
    let slots = slots!(x x x x x x x x; kani::any());
    let mut queue = Queue::<u8, 256> { slots, head, len };
    let front = queue.slots[head];
    let before = queue.slots[index];
    kani::assume(front.is_some() == (len > 0));
    kani::assume(queue.slots[tail].is_some() == (len == 256));
    kani::assume(before.is_some() == ((index + 256 - head) % 256 < len));

    let append: bool = kani::any();
    let page: u8 = kani::any();
    let accepted = append && len < 256;
    let removed = !append && len > 0;
    if append {
        assert_eq!(queue.push(page), if accepted { Ok(()) } else { Err(page) });
    } else {
        assert_eq!(queue.pop(), front);
    }
    let count = len + usize::from(accepted) - usize::from(removed);
    assert_eq!(queue.head, (head + usize::from(removed)) % 256);
    assert_eq!(queue.len, count);
    assert_eq!(queue.is_empty(), count == 0);
    assert_eq!(usize::try_from(queue.count()), Ok(count));

    let expected = if accepted && index == tail {
        Some(page)
    } else if removed && index == head {
        None
    } else {
        before
    };
    assert_eq!(queue.slots[index], expected);
    assert_eq!(expected.is_some(), (index + 256 - queue.head) % 256 < count);
    kani::cover!(len == 0 && !append, "empty queue");
    kani::cover!(len == 255 && accepted && index == tail, "last free slot");
    kani::cover!(len == 256 && append, "full queue refuses page");
    kani::cover!(
        head == 255 && removed && count == 255,
        "head wraps at capacity"
    );
}

#[kani::proof]
#[kani::unwind(17)]
fn feeder_refusal_hint() {
    use super::{
        AdfState, Bridge, Effect, FeederFault, Input, Moment, Observation, Refusal, Request,
        Response, Uuid,
    };
    use crate::settings::{Requested, accept};

    let (fault, expected) = match kani::any::<u8>() {
        0 => (None, AdfState::Empty),
        1 => (Some(FeederFault::Jam), AdfState::Jam),
        2 => (Some(FeederFault::CoverOpen), AdfState::DoorOpen),
        _ => (Some(FeederFault::DoubleFeed), AdfState::MultipickDetected),
    };
    let refusal = fault.map_or(Refusal::NoPaper, Refusal::Feeder);
    let issued: u64 = kani::any();
    let written: u64 = kani::any();
    let query: u64 = kani::any();
    kani::assume(issued <= written && written <= query);
    let start = Moment::from_millis(issued);
    let now = Moment::from_millis(written);
    let mut bridge = Bridge::<(), u8, 2>::new(Uuid::from_bytes([0; 16]), kani::any());
    bridge.jobs = kani::any();
    let create = Input::Request {
        request: Request::CreateJob(accept(&Requested::default())),
        responder: (),
    };
    let (starting, _) = bridge.handle(create.clone(), start);
    let (idle, effects) = starting.handle(Input::Refused(refusal), start);
    let Effect::Observation {
        id, observation, ..
    } = effects.single()
    else {
        panic!("missing feeder response");
    };
    assert_eq!(
        observation,
        fault.map_or(Observation::NoPaper, Observation::Feeder)
    );
    assert_eq!(idle.status(now).adf, AdfState::Loaded);
    let newer_job: bool = kani::any();
    let idle = if newer_job {
        let (another, _) = idle.handle(create, now);
        another.handle(Input::Abandoned, now).0
    } else {
        idle
    };
    let success = kani::any();
    let (idle, _) = idle.handle(
        Input::ObservationWritten {
            id,
            observation,
            success,
        },
        now,
    );
    let (_, effects) = idle.handle(
        Input::Request {
            request: Request::Status,
            responder: (),
        },
        Moment::from_millis(query),
    );
    let Effect::Reply {
        response: Response::Status(status),
        ..
    } = effects.single()
    else {
        panic!("missing feeder status");
    };
    let visible = success && !newer_job && query - written < 10_000;
    assert!(status.job.is_none());
    kani::assert(
        status.adf == if visible { expected } else { AdfState::Loaded },
        "Only a successful write for the current job starts a ten-second feeder hint.",
    );
    kani::cover!(
        fault.is_none() && success && newer_job && query == written,
        "stale empty feeder response"
    );
    kani::cover!(
        fault.is_none() && !success && !newer_job && query == written,
        "unwritten empty feeder response"
    );
    kani::cover!(
        fault.is_none() && visible && query == u64::MAX,
        "visible empty feeder near clock ceiling"
    );
    kani::cover!(
        fault.is_none() && success && !newer_job && query - written == 10_000,
        "empty feeder hint expires"
    );
    kani::cover!(
        status.adf == AdfState::Jam && written - issued > 10_000,
        "jam starts at delayed write"
    );
    kani::cover!(
        status.adf == AdfState::DoorOpen && query - written == 9_999,
        "last millisecond of cover warning"
    );
    kani::cover!(
        status.adf == AdfState::MultipickDetected && query == u64::MAX,
        "overlap warning at clock ceiling"
    );
    kani::cover!(
        fault.is_some() && success && newer_job && query == written,
        "stale feeder fault response"
    );
    kani::cover!(
        fault.is_some() && !success && !newer_job && query == written,
        "unwritten feeder fault response"
    );
    kani::cover!(
        fault.is_some() && success && !newer_job && query - written == 10_000,
        "feeder fault hint expires"
    );
}
