use super::{Due, Elapsed, Schedule};

#[kani::proof]
fn keepalive_retries() {
    let start: u64 = kani::any();
    let last: u64 = kani::any();
    let now: u64 = kani::any();
    kani::assume(start <= last && last <= now);
    // Include every pair of nondecreasing round numbers, even after a missed poll.
    let previous: u64 = kani::any();
    let current: u64 = kani::any();
    kani::assume(previous <= current);
    let count: u8 = kani::any();
    kani::assume((1..=3).contains(&count));
    let schedule = Schedule {
        start,
        round: previous,
        sent: count,
        answered: kani::any(),
        last,
    };
    let (next, due) = schedule.poll_in_round(Elapsed::from_millis(now), current);
    if current > previous {
        assert!(due == Due::Send);
        assert!(next.start == start && next.round == current);
        assert!(next.sent == 1 && !next.answered && next.last == now);
        kani::cover!(
            count == 3 && now == u64::MAX && now - last == 1,
            "fresh budget at clock ceiling"
        );
        kani::cover!(
            schedule.answered && current - previous > 1,
            "answer before missed rounds"
        );
        return;
    }
    let send = !schedule.answered && count < 3 && now - last >= 500;
    if send {
        assert_eq!(due, Due::Send);
        assert_eq!(
            next,
            Schedule {
                last: now,
                sent: count + 1,
                ..schedule
            }
        );
    } else {
        assert_eq!(due, Due::Wait);
        assert_eq!(next, schedule);
    }
    kani::cover!(
        now == u64::MAX && now - last == 499 && !schedule.answered && count == 1,
        "clock ceiling"
    );
    kani::cover!(now - last == 500 && count == 2 && send, "third keepalive");
    kani::cover!(
        now == last && count == 1 && !schedule.answered && !send,
        "no immediate second send"
    );
    kani::cover!(
        !schedule.answered && count == 3 && now - last >= 500,
        "three attempts used"
    );
    kani::cover!(
        schedule.answered && count == 1 && now - last >= 500,
        "answer stops retries"
    );
}

#[kani::proof]
fn keepalive_rounds() {
    let start: u64 = kani::any();
    let now: u64 = kani::any();
    kani::assume(start <= now);
    let first = Elapsed::from_millis(start);
    let (round, due) = Schedule::starting(first).poll(first);
    assert!(due == Due::Send && round.round == 0 && round.last == start);
    let (next, due) = round.answered().poll(Elapsed::from_millis(now));
    let elapsed = now.saturating_sub(start);
    assert!(elapsed == now - start);
    let index = next.round;
    if elapsed < 15_000 {
        assert!(due == Due::Wait && next == round.answered());
    } else {
        assert!(due == Due::Send && next.sent == 1 && !next.answered && next.last == now);
    }
    assert!((index == 0) == (elapsed < 15_000));
    assert!((index == 1) == (15_000..30_000).contains(&elapsed));
    assert!((index == 2) == (30_000..45_000).contains(&elapsed));
    assert!(index <= u64::MAX / 15_000);
    kani::assert(
        index == elapsed / 15_000,
        "The keepalive round must count every complete 15-second interval.",
    );
    if elapsed == u64::MAX {
        assert!(index == u64::MAX / 15_000);
    }
    kani::cover!(elapsed == 14_999 && index == 0, "before round boundary");
    kani::cover!(
        elapsed == 15_000 && now == u64::MAX && index == 1,
        "last possible round"
    );
    kani::cover!(elapsed > 30_000 && index > 1, "skipped round");
    kani::cover!(elapsed == 60_000 && index == 4, "one minute after start");
    kani::cover!(elapsed == 75_000 && index == 5, "round after one minute");
    kani::cover!(elapsed == u64::MAX, "maximum polling gap");
}
