// Vary the busy streak and the point of expiry independently for both requests.
#[kani::proof]
#[kani::unwind(103)]
fn recheck_retries() {
    use super::Pause;
    use core::cell::Cell;
    use vens_core::job::{Handoff, Inquiry};

    let inquiry: Inquiry = kani::any();
    let busy: u8 = kani::any();
    let live_attempts: u8 = kani::any();
    let final_status: u32 = kani::any();
    kani::assume(final_status != 8);

    // Even steps poll the reservation and odd steps send one command.
    let step = Cell::new(0_u8);
    let result = super::run_attempts(
        &mut |pause| {
            let at = step.get();
            assert!(at % 2 == 0);
            assert!(if at == 0 {
                pause.is_none()
            } else {
                matches!(pause, Some(Pause::Busy))
            });
            step.set(at + 1);
            at / 2 < live_attempts
        },
        || {
            let at = step.get();
            assert!(at % 2 == 1);
            step.set(at + 1);
            if at / 2 < busy { 8 } else { final_status }
        },
        |&status| status == 8,
    );
    let attempts = 1 + busy.min(100);
    let sent = step.get() / 2;
    let polled = sent + step.get() % 2;
    kani::assert(
        sent == attempts.min(live_attempts),
        "Each live attempt through the last retry must send one command.",
    );
    assert_eq!(polled, attempts.min(live_attempts.saturating_add(1)));
    let status = if busy >= attempts { 8 } else { final_status };
    match inquiry.decide(live_attempts >= attempts, status, attempts - 1) {
        Some(Handoff::Expired) => assert_eq!(result, None),
        Some(Handoff::RequestSense | Handoff::Refuse | Handoff::InspectStatus) => {
            assert_eq!(result, Some(status))
        }
        _ => panic!("unexpected handoff outcome"),
    }
    kani::cover!(
        sent == 0 && inquiry == Inquiry::Status,
        "status stopped before the first send"
    );
    kani::cover!(
        sent == 100 && polled == 101 && inquiry == Inquiry::Sense,
        "expired during a busy wait"
    );
    kani::cover!(
        sent == 101 && busy == 100 && final_status == 2 && inquiry == Inquiry::Status,
        "status check on attempt 101"
    );
    kani::cover!(
        sent == 101 && busy == 100 && final_status == 0 && inquiry == Inquiry::Sense,
        "diagnosis succeeded on attempt 101"
    );
    kani::cover!(
        sent == 101 && busy == 101 && inquiry == Inquiry::Status,
        "status exhausted its retries"
    );
    kani::cover!(
        sent == 101 && busy == 101 && inquiry == Inquiry::Sense,
        "diagnosis exhausted its retries"
    );
}
