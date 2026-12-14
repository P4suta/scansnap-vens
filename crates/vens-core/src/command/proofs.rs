use super::{FrameError, ReplyHeader, ReplyHeaderError, ScsiStatus};

#[kani::proof]
#[kani::unwind(5)]
fn reply_header() {
    let frame: [u8; 41] = kani::any();
    let length: usize = kani::any();
    kani::assume(length <= frame.len());
    let decoded = ReplyHeader::decode(&frame[..length]);
    let declared = u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]);
    let transport = u32::from_be_bytes([frame[8], frame[9], frame[10], frame[11]]);
    let scsi = u32::from_be_bytes([frame[12], frame[13], frame[14], frame[15]]);
    if length < 40 {
        assert_eq!(
            decoded,
            Err(ReplyHeaderError::Frame(FrameError::Truncated {
                expected: 40,
                actual: length,
            }))
        );
        kani::cover!(length == 39, "incomplete response header");
    } else if &frame[4..8] != b"VENS" {
        assert_eq!(
            decoded,
            Err(ReplyHeaderError::Frame(FrameError::ForeignKey))
        );
        kani::cover!(length == 40, "foreign response header");
    } else if transport != 0 {
        assert_eq!(
            decoded,
            Err(ReplyHeaderError::Refused { status: transport })
        );
        kani::cover!(scsi == 0, "refused frame with good status");
    } else if declared < 40 {
        assert_eq!(
            decoded,
            Err(ReplyHeaderError::LengthBelowHeader { declared })
        );
        kani::cover!(declared == 39, "declared length too small");
    } else {
        let Ok(header) = decoded else {
            panic!("missing response");
        };
        assert_eq!(header.payload_length(), declared - 40);
        let status = match scsi {
            0 => ScsiStatus::Good,
            2 => ScsiStatus::CheckCondition,
            8 => ScsiStatus::Busy,
            value => ScsiStatus::Unrecognized(value),
        };
        assert_eq!(header.status(), status);
        kani::cover!(declared == 40 && scsi == 2, "empty check response");
        kani::cover!(declared == u32::MAX, "maximum declared length");
    }
}

#[kani::proof]
#[kani::unwind(65)]
fn request_header() {
    use super::{Cdb, Ipv4Address, MacAddress, Request};

    let mac = kani::any();
    let host = kani::any();
    let receive: u32 = kani::any();
    let send: u16 = kani::any();
    let block = match kani::any::<u8>() {
        0 => Cdb::Six(kani::any()),
        1 => Cdb::Ten(kani::any()),
        _ => Cdb::Twelve(kani::any()),
    };
    let frame = Request::new(MacAddress::new(mac), Ipv4Address::new(host), block)
        .expecting(receive)
        .sending(send)
        .encode();

    let mut expected = [0_u8; 64];
    expected[0..4].copy_from_slice(&(64 + u32::from(send)).to_be_bytes());
    expected[4..8].copy_from_slice(b"VENS");
    expected[11] = 1;
    expected[16..22].copy_from_slice(&mac);
    expected[24..28].copy_from_slice(&host);
    expected[36..40].copy_from_slice(&receive.to_be_bytes());
    expected[42..44].copy_from_slice(&send.to_be_bytes());
    match block {
        Cdb::Six(bytes) => {
            expected[35] = 6;
            expected[48..54].copy_from_slice(&bytes);
            kani::cover!(send == 80 && receive == 0, "six byte parameter command");
        }
        Cdb::Ten(bytes) => {
            expected[35] = 10;
            expected[48..58].copy_from_slice(&bytes);
            kani::cover!(send == 0 && receive == 48, "ten byte status command");
        }
        Cdb::Twelve(bytes) => {
            expected[35] = 12;
            expected[48..60].copy_from_slice(&bytes);
            kani::cover!(
                send == 0 && receive == 0x0030_0000 && bytes[11] == 255,
                "last read sequence on wire"
            );
        }
    }
    assert!(
        frame == expected,
        "the encoded request must match all 64 header bytes"
    );
    kani::cover!(
        send == u16::MAX && receive == u32::MAX,
        "maximum request lengths"
    );
}
