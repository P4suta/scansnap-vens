use super::{FrameError, Greeting, GreetingError, ReleaseReply, ReserveRefusal, ReserveReply};

#[kani::proof]
#[kani::unwind(5)]
fn control_replies() {
    let bytes: [u8; 21] = kani::any();
    let size: usize = kani::any();
    kani::assume(size <= bytes.len());
    let data = &bytes[..size];
    let key = &bytes[4..8] == b"VENS";
    let declared = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let short_frame = size == 16 && declared == 16 && key;
    let status = i32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let greeting = Greeting::decode(data);
    let zero = bytes[12..16] == [0; 4];
    assert_eq!(greeting.is_ok(), short_frame && status == 0 && zero);
    if short_frame && status != 0 {
        assert_eq!(
            greeting,
            Err(GreetingError::Refused {
                status: u32::from_be_bytes(status.to_be_bytes()),
            })
        );
    }
    assert_eq!(
        greeting == Err(GreetingError::UnexpectedTrailer),
        short_frame && status == 0 && !zero
    );
    kani::cover!(greeting.is_ok(), "complete greeting");
    kani::cover!(
        short_frame && status == 0 && !zero,
        "nonzero greeting trailer"
    );
    let release = ReleaseReply::decode(data);
    assert_eq!(release.is_ok(), short_frame);
    if let Ok(reply) = release {
        assert_eq!(
            reply.outcome(),
            if status == 0 { Ok(()) } else { Err(status) }
        );
        kani::cover!(size == 16 && status == -1, "release refused");
    }
    let reserve = ReserveReply::decode(data);
    assert_eq!(reserve.is_ok(), size == 20 && declared == 20 && key);
    assert!(!(reserve.is_ok() && release.is_ok()));
    kani::cover!(
        key && size == 16 && declared == 20 && status == 0,
        "reservation prefix cannot release"
    );
    if size < 20 {
        assert_eq!(
            reserve,
            Err(FrameError::Truncated {
                expected: 20,
                actual: size
            })
        );
        kani::cover!(size == 19 && declared == 20 && key, "short reservation");
    } else if !key {
        assert_eq!(reserve, Err(FrameError::ForeignKey));
        kani::cover!(status == 0, "foreign acceptance");
    } else if size != 20 || declared != 20 {
        assert_eq!(
            reserve,
            Err(FrameError::InvalidLength {
                expected: 20,
                declared,
                actual: size
            })
        );
        kani::cover!(size == 20 && declared == 16, "short control declaration");
        kani::cover!(size == 21 && declared == 20, "extra reservation byte");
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
