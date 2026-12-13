use super::{FrameError, Greeting, ReleaseReply, ReserveRefusal, ReserveReply};

#[kani::proof]
#[kani::unwind(5)]
fn control_replies() {
    let bytes: [u8; 21] = kani::any();
    let size: usize = kani::any();
    kani::assume(size <= bytes.len());
    let data = &bytes[..size];
    let key = &bytes[4..8] == b"VENS";
    let status = i32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    assert_eq!(
        Greeting::decode(data).is_ok(),
        size >= 16 && key && status == 0
    );
    let release = ReleaseReply::decode(data);
    assert_eq!(release.is_ok(), size >= 16 && key);
    if let Ok(reply) = release {
        assert_eq!(
            reply.outcome(),
            if status == 0 { Ok(()) } else { Err(status) }
        );
        kani::cover!(size == 16 && status == -1, "release refused");
    }
    let reserve = ReserveReply::decode(data);
    if size < 20 {
        assert_eq!(
            reserve,
            Err(FrameError::Truncated {
                expected: 20,
                actual: size
            })
        );
        kani::cover!(size == 19 && release.is_ok(), "short reservation");
    } else if !key {
        assert_eq!(reserve, Err(FrameError::ForeignKey));
        kani::cover!(status == 0, "foreign acceptance");
    } else {
        let Ok(reply) = reserve else {
            panic!("missing reserve reply")
        };
        let outcome = reply.outcome();
        assert_eq!(outcome.is_ok(), status == 0);
        assert_eq!(outcome == Err(ReserveRefusal::Occupied), status == -4);
        assert_eq!(
            outcome == Err(ReserveRefusal::HostIdNotRegistered),
            status == -6
        );
        if !(-9..=0).contains(&status) {
            assert_eq!(outcome, Err(ReserveRefusal::Unrecognized(status)));
        }
        kani::cover!(status == 0, "reservation accepted");
        kani::cover!(status == -4, "reservation occupied");
        kani::cover!(status == i32::MIN, "unknown signed refusal");
    }
}
