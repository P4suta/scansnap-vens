use super::{Elapsed, ReservationLiveness};

#[kani::proof]
fn reservation_expiry() {
    let requested: u64 = kani::any();
    let confirmed: u64 = kani::any();
    let now: u64 = kani::any();
    kani::assume(requested <= confirmed && confirmed <= now);
    let mut live = ReservationLiveness::new(
        Elapsed::from_millis(requested),
        Elapsed::from_millis(confirmed),
    );
    let clock = Elapsed::from_millis(now);
    let age = now - requested;
    let remaining = if age < 30_000 { 30_000 - age } else { 0 };
    assert_eq!(live.remaining(clock), remaining);
    let continuous = now - confirmed < 30_000 && age < 30_000;
    assert_eq!(live.is_live(clock), continuous);
    let answer: bool = kani::any();
    let mut polled = false;
    let ok = live.refresh(clock, || {
        polled = true;
        answer
    });
    assert_eq!(polled, continuous);
    assert_eq!(ok, continuous);
    assert_eq!(
        live.remaining(clock),
        if continuous && answer {
            30_000
        } else {
            remaining
        }
    );
    if !ok {
        let later: u64 = kani::any();
        kani::assume(later >= now);
        let mut retried = false;
        assert!(!live.refresh(Elapsed::from_millis(later), || {
            retried = true;
            true
        }));
        assert!(!retried);
        kani::cover!(later == now, "expiry survives immediate recheck");
        kani::cover!(
            later > now && later == u64::MAX,
            "expiry survives delayed recheck"
        );
    }
    kani::cover!(ok && !answer && age == 29_999, "last valid millisecond");
    kani::cover!(
        !ok && answer && now - confirmed == 30_000,
        "late poll cannot renew"
    );
    kani::cover!(
        !ok && answer && confirmed - requested == 30_000,
        "late confirmation cannot renew"
    );
    kani::cover!(
        !ok && answer && age == 30_000 && now - confirmed < 30_000,
        "frequent poll cannot consume an answer at the deadline"
    );
    kani::cover!(
        !ok && !polled && !answer && age == 30_000,
        "unanswered deadline"
    );
}
