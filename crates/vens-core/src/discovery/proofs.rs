use super::{Availability, FrameError, KeepaliveReply, Password, SearchReply, SearchReplyError};

#[kani::proof]
#[kani::unwind(7)]
fn discovery_replies() {
    let bytes: [u8; 512] = kani::any();
    let size: usize = kani::any();
    kani::assume(size <= bytes.len());
    let data = &bytes[..size];
    let key = &bytes[..4] == b"VENS";
    let marker = bytes[4] == 0x80 && bytes[5] == 1;
    let alive = KeepaliveReply::decode(data).is_ok();
    assert_eq!(alive, size == 12 && key && marker);
    kani::cover!(size == 12 && key && marker, "keepalive reply");

    let command = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    let control = u32::from_be_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let search = SearchReply::decode(data);
    assert!(!(alive && search.is_ok()));
    kani::cover!(size == 13 && key && marker, "extended keepalive");
    kani::cover!(
        size == 144 && marker && search.is_ok(),
        "discovery with keepalive marker"
    );
    kani::cover!(size == 512 && key && marker, "full datagram buffer");
    if size < 144 {
        assert_eq!(
            search.err(),
            Some(SearchReplyError::Frame(FrameError::Truncated {
                expected: 144,
                actual: size,
            }))
        );
        kani::cover!(size == 143 && key, "short discovery reply");
    } else if !key {
        assert_eq!(
            search.err(),
            Some(SearchReplyError::Frame(FrameError::ForeignKey))
        );
    } else if size > 144 {
        assert_eq!(search.err(), Some(SearchReplyError::NotAReply));
    } else if bytes[6] == 0xff && bytes[7] == 0xff {
        assert_eq!(search.err(), Some(SearchReplyError::NotAReply));
        kani::cover!(true, "invalid reply marker");
    } else if command > 65535 || control > 65535 {
        let value = if command > 65535 { command } else { control };
        assert_eq!(
            search.err(),
            Some(SearchReplyError::PortOutOfRange { value })
        );
        kani::cover!(
            command == 65535 && control == 65536,
            "oversized control port"
        );
    } else {
        let Ok(reply) = search else {
            panic!("missing discovery reply")
        };
        assert_eq!(
            reply.address().octets(),
            [bytes[16], bytes[17], bytes[18], bytes[19]]
        );
        assert_eq!(u32::from(reply.command_port().number()), command);
        assert_eq!(u32::from(reply.control_port().number()), control);
        assert_eq!(
            reply.password() == Password::Required,
            bytes[12..16] != [0; 4]
        );
        let status = u16::from_be_bytes([bytes[38], bytes[39]]);
        assert_eq!(
            reply.availability(),
            match status {
                0 => Availability::Ready,
                2 => Availability::Busy,
                other => Availability::Unrecognized(other),
            }
        );
        kani::cover!(
            size == 144 && command != control && status == 2,
            "busy scanner with distinct ports"
        );
    }
}
