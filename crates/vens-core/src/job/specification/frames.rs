//! Check the packet descriptions independently of the driver's encoders.

use super::specification::{
    requests::{Operation, decode, parameters, pre_read},
    station::Station,
};

// Section 7.1 fixes the header fields.
// Sections 8.1 through 8.4 give each operation a command block and transfer sizes.
// Construct the required block from the operation without consulting the decoder.
fn describes(operation: Operation, header: &[u8], data: &[u8]) -> bool {
    if header.len() != 64 {
        return false;
    }
    let mut block = [0_u8; 16];
    let (opcode, length, incoming, outgoing): (u8, u32, u32, u32) = match operation {
        Operation::Cancel => (0xd8, 6, 0, 0),
        Operation::PreRead => {
            block[7] = 32;
            if !pre_read(data) {
                return false;
            }
            (0xe9, 10, 0, 32)
        }
        Operation::Parameters => {
            block[4] = 80;
            if !parameters(data) {
                return false;
            }
            (0xd4, 6, 0, 80)
        }
        Operation::Status => {
            block[8] = 48;
            (0xc2, 10, 48, 0)
        }
        Operation::Start => {
            block[4] = 8;
            block[5] = 8;
            if data != [0; 8] {
                return false;
            }
            (0xd5, 6, 8, 8)
        }
        Operation::Feed => (0xe0, 6, 0, 0),
        Operation::Image { page, .. } | Operation::Measure { page } => {
            block[5] = if page % 2 == 0 { 0 } else { 128 };
            block[10] = page;
            let amount: u32 = if let Operation::Image { sequence, .. } = operation {
                block[11] = sequence;
                3 * 1024 * 1024
            } else {
                block[2] = 128;
                32
            };
            block[6..9].copy_from_slice(&amount.to_be_bytes()[1..]);
            (0x28, 12, amount, 0)
        }
        Operation::Sense => {
            block[4] = 18;
            (3, 6, 18, 0)
        }
        Operation::End => (0xd6, 6, 0, 0),
    };
    block[0] = opcode;
    u32::try_from(data.len()) == Ok(outgoing)
        && header[..4] == (64 + outgoing).to_be_bytes()
        && header[4..8] == *b"VENS"
        && header[8..12] == [0, 0, 0, 1]
        && header[12..16] == [0; 4]
        && header[22..24] == [0; 2]
        && header[28..32] == [0; 4]
        && header[32..36] == length.to_be_bytes()
        && header[36..40] == incoming.to_be_bytes()
        && header[40..44] == outgoing.to_be_bytes()
        && header[44..48] == [0; 4]
        && header[48..] == block
}

// Quantifying over the operation checks both rejection and unique interpretation.
// Include a 65-byte header and an 81-byte payload to test both limits.
#[kani::proof]
#[kani::unwind(21)]
fn command_encoding() {
    let operation: Operation = kani::any();
    let header: [u8; 65] = kani::any();
    let data: [u8; 81] = kani::any();
    let size: usize = kani::any();
    let sent: usize = kani::any();
    kani::assume(size <= header.len() && sent <= data.len());
    let bytes = &header[..size];
    let payload = &data[..sent];
    let accepted = decode(bytes, payload) == Some(operation);
    assert_eq!(accepted, describes(operation, bytes, payload));
    kani::cover!(accepted && operation == Operation::Cancel, "cancel read");
    kani::cover!(accepted && operation == Operation::PreRead, "pre-read");
    kani::cover!(
        accepted && operation == Operation::Parameters,
        "scan settings"
    );
    kani::cover!(accepted && operation == Operation::Status, "long status");
    kani::cover!(accepted && operation == Operation::Start, "start job");
    kani::cover!(accepted && operation == Operation::Feed, "next sheet");
    kani::cover!(
        accepted
            && operation
                == (Operation::Image {
                    page: 255,
                    sequence: 255
                }),
        "last back and last sequence"
    );
    kani::cover!(
        accepted && operation == (Operation::Measure { page: 0 }),
        "first front measurement"
    );
    kani::cover!(accepted && operation == Operation::Sense, "request sense");
    kani::cover!(accepted && operation == Operation::End, "end job");
}

// The command_encoding proof equates the decoder with this layout for every operation.
// Compare two layouts without expanding the entire decoder twice.
#[kani::proof]
#[kani::unwind(21)]
fn unique_command() {
    let operation: Operation = kani::any();
    let first: [u8; 64] = kani::any();
    let second: [u8; 64] = kani::any();
    let left: [u8; 81] = kani::any();
    let right: [u8; 81] = kani::any();
    let m: usize = kani::any();
    let n: usize = kani::any();
    kani::assume(m <= left.len() && n <= right.len());
    if describes(operation, &first, &left[..m]) && describes(operation, &second, &right[..n]) {
        assert!(first[..16] == second[..16]);
        assert!(first[22..24] == second[22..24]);
        assert!(first[28..48] == second[28..48]);
        assert!(first[48..] == second[48..]);
        assert_eq!(m, n);
        let index: usize = kani::any();
        if index < m {
            assert_eq!(left[index], right[index]);
        }
        let same_sender = first[16..22] == second[16..22] && first[24..28] == second[24..28];
        kani::cover!(m == 0 && !same_sender, "different senders without data");
        kani::cover!(m == 8 && same_sender, "identical start requests");
        kani::cover!(m == 32 && !same_sender, "different pre-read senders");
        kani::cover!(m == 80 && same_sender, "identical parameter requests");
    }
}

// Sections 5.1, 5.3, and 5.4 define different uses of the same host identity.
// Read the fields back at their specified widths, including the four-byte trigger port.
#[kani::proof]
#[kani::unwind(17)]
fn station_fields() {
    let station = Station {
        address: kani::any(),
        mac: kani::any(),
    };
    let keepalive: bool = kani::any();
    let probe = station.probe(keepalive);
    assert_eq!(&probe[..4], b"VENS");
    assert_eq!(probe[4..8], u32::from(keepalive).to_be_bytes());
    assert_eq!(probe[8..12], station.address);
    assert_eq!(probe[12..18], station.mac);
    assert_eq!(probe[18..], [0, 0, 0, 0, 0, 0, 0, 16, 0, 0, 0, 0, 0, 0]);

    let release = station.release();
    let registered: [u8; 8] = kani::any();
    let utc: [u8; 7] = kani::any();
    let port: u16 = kani::any();
    let reservation = station.reserve(registered, port, utc);
    for (frame, command, length) in [
        (release.as_slice(), 18_u32, 32_u32),
        (reservation.as_slice(), 17, 128),
    ] {
        assert_eq!(u32::try_from(frame.len()), Ok(length));
        assert_eq!(frame[..4], length.to_be_bytes());
        assert_eq!(&frame[4..8], b"VENS");
        assert_eq!(frame[8..12], command.to_be_bytes());
        assert_eq!(frame[12..16], [0; 4]);
        assert_eq!(frame[16..22], station.mac);
        assert_eq!(frame[22..32], [0; 10]);
    }
    assert_eq!(reservation[32..36], [0, 16, 30, 0]);
    assert_eq!(reservation[36..44], [0; 8]);
    assert_eq!(reservation[44..48], station.address);
    assert_eq!(reservation[48..52], u32::from(port).to_be_bytes());
    assert_eq!(reservation[100..107], utc);
    assert_eq!(reservation[107], 0);
    assert_eq!(reservation[108..116], registered);
    assert_eq!(reservation[116..], [0; 12]);
    let reserved: usize = kani::any();
    kani::assume((52..100).contains(&reserved));
    assert_eq!(reservation[reserved], 0);

    let command: [u8; 64] = kani::any();
    let size: usize = kani::any();
    kani::assume(size <= command.len());
    let sender = command[16..22] == station.mac && command[24..28] == station.address;
    assert_eq!(station.sent_command(&command[..size]), size >= 28 && sender);
    kani::cover!(keepalive && port == 65535, "full trigger port");
    kani::cover!(!keepalive && registered == [0; 8], "all-zero registration");
    kani::cover!(sender && size == 27, "truncated sender");
    kani::cover!(
        sender && size == 64 && station.address != [0; 4],
        "matching sender"
    );
}
