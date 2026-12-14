use core::cell::Cell;

use super::{
    CommandChannel, Condition, HostId, Ipv4Address, MacAddress, PaperPath, Pause, PrepareError,
    Prepared, RecheckError, Reserved, ScsiStatus, SenseError, Stream,
};
use vens_core::job::{Handoff, Inquiry};

struct Peer<'a> {
    mac: MacAddress,
    address: Ipv4Address,
    allowed: &'a Cell<bool>,
    status: u32,
    sense: u32,
    diagnosis: [u8; 64],
    length: u8,
    step: u8,
}

impl Stream for Peer<'_> {
    type Error = ();

    fn send(&mut self, bytes: &[u8]) -> Result<(), ()> {
        assert!(self.allowed.replace(false));
        let request = match self.step {
            1 => Inquiry::Status,
            4 => Inquiry::Sense,
            _ => panic!("unexpected command on a held reservation"),
        };
        assert!(request.sent(bytes, self.mac.octets(), self.address.octets()));
        self.step += 1;
        Ok(())
    }

    fn receive(&mut self, bytes: &mut [u8]) -> Result<(), ()> {
        match self.step {
            0 | 2 | 5 => {
                let (size, total, status) = match self.step {
                    0 => (16, 16_u32, 0),
                    2 => (40, 88, self.status),
                    _ => (40, 40 + u32::from(self.length), self.sense),
                };
                assert_eq!(bytes.len(), size);
                bytes[..4].copy_from_slice(&total.to_be_bytes());
                bytes[4..8].copy_from_slice(b"VENS");
                bytes[12..16].copy_from_slice(&status.to_be_bytes());
            }
            3 => {
                assert_eq!(bytes.len(), 48);
                bytes.copy_from_slice(&[0; 48]);
            }
            6 => bytes.copy_from_slice(&self.diagnosis[..usize::from(self.length)]),
            _ => panic!("unexpected reply on a held reservation"),
        }
        self.step += 1;
        Ok(())
    }
}

// Stop on the first busy pause here.
// The retry proof covers every point of expiry through both retry budgets.
#[kani::proof]
#[kani::unwind(12)]
fn reserved_status() {
    let status: u32 = kani::any();
    let live: bool = kani::any();
    let renewed: bool = kani::any();
    let mut diagnosis = [0; 64];
    diagnosis[0] = 0x70;
    diagnosis[2] = 3;
    diagnosis[7] = 10;
    diagnosis[12] = 0x80;
    diagnosis[13] = 1;
    let mac = MacAddress::new(kani::any());
    let address = Ipv4Address::new(kani::any());
    let allowed = Cell::new(false);
    let peer = Peer {
        mac,
        address,
        allowed: &allowed,
        status,
        sense: 2,
        diagnosis,
        length: 18,
        step: 0,
    };
    let Ok(mut channel) = CommandChannel::open(peer, mac, address) else {
        panic!("command greeting refused")
    };
    let mut polls = 0_u8;
    let mut paused = false;
    let outcome = super::recheck(&Reserved { mac }, &mut channel, |pause| {
        assert!(!allowed.get() && !paused);
        polls += 1;
        let send = match (polls, pause) {
            (1, None) => live,
            (2, None) => renewed,
            (2, Some(Pause::Busy)) => {
                paused = true;
                false
            }
            _ => panic!("unexpected status poll"),
        };
        allowed.set(send);
        send
    });
    let action = Inquiry::Status.decide(live, status, 0);
    let asks = action == Some(Handoff::RequestSense);
    let answered = asks && renewed;
    let final_action = if asks {
        Inquiry::Sense.decide(renewed, 2, 0)
    } else {
        action
    };
    assert!(!allowed.get());
    assert_eq!(paused, final_action == Some(Handoff::Wait));
    assert_eq!(polls, 1 + u8::from(asks) + u8::from(paused));
    assert_eq!(
        channel.into_stream().step,
        1 + 3 * (u8::from(live) + u8::from(answered))
    );
    let expected = match final_action {
        Some(Handoff::Expired | Handoff::Wait) => Err(RecheckError::Expired),
        Some(Handoff::InspectStatus) => Ok(Prepared {
            host_id: HostId::new([0; 8]),
            paper: PaperPath::TopChute,
        }),
        Some(Handoff::Refuse) if !asks => Err(RecheckError::Status(PrepareError::StatusRefused(
            ScsiStatus::Unrecognized(status),
        ))),
        Some(Handoff::Refuse) => Err(RecheckError::SenseRefused(ScsiStatus::CheckCondition)),
        _ => panic!("status decision must end the handoff"),
    };
    kani::assert(
        outcome == expected,
        "The handoff must preserve the first status decision.",
    );
    kani::cover!(!live && status == 2, "expired before a reserved status");
    kani::cover!(asks && !renewed, "expired after a checked status");
    kani::cover!(
        paused && status == 8,
        "first status retry needs a live reservation"
    );
    kani::cover!(outcome.is_ok(), "paper available on a held reservation");
    kani::cover!(
        live && status == 0x10002,
        "unknown status on a held reservation"
    );
}

#[cfg_attr(kani, inline(always))]
fn jam_diagnosis() -> [u8; 64] {
    let mut diagnosis = [0; 64];
    diagnosis[0] = 0x70;
    diagnosis[2] = 3;
    diagnosis[7] = 10;
    diagnosis[12] = 0x80;
    diagnosis[13] = 1;
    diagnosis
}

#[cfg_attr(kani, inline(always))]
fn run_reserved_diagnosis(
    sense: u32,
    diagnosis: [u8; 64],
    length: u8,
) -> (Result<Prepared, RecheckError<()>>, u8, bool, u8) {
    let mac = MacAddress::new([0; 6]);
    let address = Ipv4Address::new([0; 4]);
    let allowed = Cell::new(false);
    let peer = Peer {
        mac,
        address,
        allowed: &allowed,
        status: 2,
        sense,
        diagnosis,
        length,
        step: 0,
    };
    let Ok(mut channel) = CommandChannel::open(peer, mac, address) else {
        panic!("command greeting refused")
    };
    let mut polls = 0_u8;
    let mut paused = false;
    let outcome = super::recheck(&Reserved { mac }, &mut channel, |pause| {
        assert!(!allowed.get() && !paused);
        polls += 1;
        let send = match (polls, pause) {
            (1 | 2, None) => true,
            (3, Some(Pause::Busy)) => {
                paused = true;
                false
            }
            _ => panic!("unexpected diagnosis poll"),
        };
        allowed.set(send);
        send
    });
    assert!(!allowed.get());
    (outcome, polls, paused, channel.into_stream().step)
}

#[kani::proof]
#[kani::unwind(12)]
fn reserved_good_diagnosis_status() {
    let (outcome, polls, paused, step) = run_reserved_diagnosis(0, jam_diagnosis(), 18);
    assert_eq!(polls, 2);
    assert!(!paused);
    assert_eq!(step, 7);
    kani::assert(
        outcome == Err(RecheckError::CheckCondition(Condition::PaperJam)),
        "A good diagnosis status must decode the diagnosis.",
    );
    kani::cover!(polls == 2, "checked status followed by a jam");
    kani::cover!(step == 7, "complete diagnosis on handoff");
}

#[kani::proof]
#[kani::unwind(12)]
fn reserved_checked_diagnosis_status() {
    let (outcome, polls, paused, step) = run_reserved_diagnosis(2, jam_diagnosis(), 18);
    assert_eq!(polls, 2);
    assert!(!paused);
    assert_eq!(step, 7);
    kani::assert(
        outcome == Err(RecheckError::SenseRefused(ScsiStatus::CheckCondition)),
        "A checked diagnosis command must refuse without recursion.",
    );
    kani::cover!(polls == 2, "failed diagnosis without recursion");
}

#[kani::proof]
#[kani::unwind(12)]
fn reserved_busy_diagnosis_status() {
    let (outcome, polls, paused, step) = run_reserved_diagnosis(8, jam_diagnosis(), 18);
    assert_eq!(polls, 3);
    assert!(paused);
    assert_eq!(step, 7);
    kani::assert(
        outcome == Err(RecheckError::Expired),
        "A busy diagnosis command must recheck the reservation before retrying.",
    );
    kani::cover!(paused, "first diagnosis retry needs a live reservation");
}

#[kani::proof]
#[kani::unwind(12)]
fn reserved_unknown_diagnosis_status() {
    let sense: u32 = kani::any();
    kani::assume(!matches!(sense, 0 | 2 | 8));
    let (outcome, polls, paused, step) = run_reserved_diagnosis(sense, jam_diagnosis(), 18);
    assert_eq!(polls, 2);
    assert!(!paused);
    assert_eq!(step, 7);
    kani::assert(
        outcome == Err(RecheckError::SenseRefused(ScsiStatus::Unrecognized(sense))),
        "The handoff must preserve every bit of an unknown diagnosis status.",
    );
    kani::cover!(
        sense == 0x10008,
        "unknown diagnosis status preserves upper bits"
    );
}

macro_rules! diagnosis_length_proof {
    ($name:ident, $length:expr, $expected:expr, $message:literal, $cover:literal) => {
        #[kani::proof]
        #[kani::unwind(12)]
        fn $name() {
            let (outcome, polls, paused, step) =
                run_reserved_diagnosis(0, jam_diagnosis(), $length);
            assert_eq!(polls, 2);
            assert!(!paused);
            assert_eq!(step, 7);
            kani::assert(outcome == Err($expected), $message);
            kani::cover!(step == 7, $cover);
        }
    };
}

diagnosis_length_proof!(
    reserved_empty_diagnosis_length,
    0,
    RecheckError::InvalidSense(SenseError::Truncated {
        expected: 14,
        actual: 0,
    }),
    "The handoff must preserve an empty diagnosis.",
    "empty diagnosis on handoff"
);
diagnosis_length_proof!(
    reserved_last_truncated_diagnosis_length,
    13,
    RecheckError::InvalidSense(SenseError::Truncated {
        expected: 14,
        actual: 13,
    }),
    "The handoff must preserve the longest truncated diagnosis.",
    "truncated diagnosis on handoff"
);
diagnosis_length_proof!(
    reserved_shortest_invalid_diagnosis_length,
    14,
    RecheckError::InvalidSense(SenseError::InvalidLength {
        additional: 10,
        actual: 14,
    }),
    "The handoff must preserve the shortest invalid diagnosis length.",
    "shortest invalid diagnosis on handoff"
);
diagnosis_length_proof!(
    reserved_last_incomplete_diagnosis_length,
    17,
    RecheckError::InvalidSense(SenseError::InvalidLength {
        additional: 10,
        actual: 17,
    }),
    "The handoff must preserve the last incomplete diagnosis length.",
    "last incomplete diagnosis on handoff"
);
diagnosis_length_proof!(
    reserved_first_extra_diagnosis_length,
    19,
    RecheckError::InvalidSense(SenseError::InvalidLength {
        additional: 10,
        actual: 19,
    }),
    "The handoff must preserve the first extra diagnosis byte.",
    "first extra diagnosis byte"
);
diagnosis_length_proof!(
    reserved_full_diagnosis_length,
    64,
    RecheckError::InvalidSense(SenseError::InvalidLength {
        additional: 10,
        actual: 64,
    }),
    "The handoff must preserve the full diagnosis buffer length.",
    "extra bytes after a diagnosis"
);

// The channel proof preserves every declared transport length through the returned slice.
// The decoder proof varies all raw bytes and the eleven reserved proofs cover the handoff.
// Preserve every decoded condition and error at the typed boundary between them.
#[kani::proof]
fn diagnosis_result() {
    let decoded: Result<Condition, SenseError> = kani::any();
    let actual = super::diagnosis_error::<()>(decoded);
    match decoded {
        Ok(condition) => {
            kani::assert(
                actual == RecheckError::CheckCondition(condition),
                "Every decoded condition and its fields must be preserved.",
            );
        }
        Err(error) => {
            kani::assert(
                actual == RecheckError::InvalidSense(error),
                "Every decoding error and its fields must be preserved.",
            );
        }
    }
    kani::cover!(
        decoded == Ok(Condition::EndOfSide),
        "end diagnosis is preserved"
    );
    kani::cover!(
        decoded == Ok(Condition::PaperJam),
        "jam diagnosis is preserved"
    );
    kani::cover!(
        decoded == Ok(Condition::CoverOpen),
        "cover diagnosis is preserved"
    );
    kani::cover!(
        decoded == Ok(Condition::NoPaper),
        "empty diagnosis is preserved"
    );
    kani::cover!(
        decoded == Ok(Condition::DoubleFeed),
        "overlap diagnosis is preserved"
    );
    kani::cover!(
        decoded == Ok(Condition::NoDataYet),
        "pending diagnosis is preserved"
    );
    kani::cover!(
        decoded == Ok(Condition::InvalidField),
        "invalid field diagnosis is preserved"
    );
    kani::cover!(
        decoded
            == Ok(Condition::Unrecognized {
                key: u8::MAX,
                code: u8::MAX,
                qualifier: u8::MAX,
            }),
        "unrecognized diagnosis fields are preserved"
    );
    kani::cover!(
        decoded
            == Err(SenseError::Truncated {
                expected: usize::MAX,
                actual: usize::MAX,
            }),
        "truncated diagnosis fields are preserved"
    );
    kani::cover!(
        decoded == Err(SenseError::UnsupportedResponse { byte: u8::MAX }),
        "unsupported response is preserved"
    );
    kani::cover!(
        decoded
            == Err(SenseError::InvalidLength {
                additional: u8::MAX,
                actual: usize::MAX,
            }),
        "invalid length fields are preserved"
    );
}

// Vary the busy streak and the point of expiry independently for both requests.
#[kani::proof]
#[kani::unwind(103)]
fn recheck_retries() {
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
