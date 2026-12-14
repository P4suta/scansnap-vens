use super::{
    CommandChannel, ControlChannel, ControlError, Host, Ipv4Address, LocalTime, MacAddress,
    PaperPath, Port, PrepareError, Stream, prepare, reserve,
};

enum Reply {
    Status {
        bytes: [u8; 64],
        length: u8,
        status: u32,
    },
    Reservation {
        registered: [u8; 8],
        result: i32,
    },
}

struct Peer {
    host: Host,
    reply: Reply,
    step: u8,
}

impl Stream for Peer {
    type Error = ();

    fn send(&mut self, bytes: &[u8]) -> Result<(), ()> {
        let valid = match self.reply {
            Reply::Status { .. } => {
                bytes.len() == 64
                    && bytes[24..28] == self.host.address.octets()
                    && bytes[36..40] == 48_u32.to_be_bytes()
                    && bytes[48..58] == [0xc2, 0, 0, 0, 0, 0, 0, 0, 48, 0]
            }
            Reply::Reservation { registered, .. } => {
                bytes.len() == 128
                    && bytes[8..12] == 0x11_u32.to_be_bytes()
                    && bytes[36..44] == [0; 8]
                    && bytes[44..48] == self.host.address.octets()
                    && bytes[48..52] == u32::from(self.host.trigger_port.number()).to_be_bytes()
                    && bytes[100..107] == [7, 234, 1, 1, 0, 0, 0]
                    && bytes[108..116] == registered
                    && bytes[116..120] == [0; 4]
            }
        };
        assert!(self.step == 1 && valid && bytes[16..22] == self.host.mac.octets());
        self.step = 2;
        Ok(())
    }

    fn receive(&mut self, bytes: &mut [u8]) -> Result<(), ()> {
        if self.step == 0 {
            assert_eq!(bytes.len(), 16);
            bytes[..4].copy_from_slice(&16_u32.to_be_bytes());
            bytes[4..8].copy_from_slice(b"VENS");
            self.step = 1;
            return Ok(());
        }
        match (&self.reply, self.step) {
            (Reply::Status { length, status, .. }, 2) => {
                assert_eq!(bytes.len(), 40);
                bytes[..4].copy_from_slice(&(40 + u32::from(*length)).to_be_bytes());
                bytes[4..8].copy_from_slice(b"VENS");
                bytes[12..16].copy_from_slice(&status.to_be_bytes());
                self.step = 3;
            }
            (
                Reply::Status {
                    bytes: data,
                    length,
                    ..
                },
                3,
            ) => {
                assert_eq!(bytes.len(), usize::from(*length));
                bytes.copy_from_slice(&data[..bytes.len()]);
                self.step = 4;
            }
            (Reply::Reservation { result, .. }, 2) => {
                assert_eq!(bytes.len(), 20);
                bytes[..4].copy_from_slice(&20_u32.to_be_bytes());
                bytes[4..8].copy_from_slice(b"VENS");
                bytes[8..12].copy_from_slice(&result.to_be_bytes());
                self.step = 4;
            }
            _ => panic!("unexpected channel read"),
        }
        Ok(())
    }
}

fn host() -> Host {
    let Some(time) = LocalTime::new(2026, 1, 1, 0, 0, 0) else {
        panic!("invalid recording time")
    };
    Host {
        mac: MacAddress::new(kani::any()),
        address: Ipv4Address::new(kani::any()),
        trigger_port: Port::new(kani::any()),
        time,
    }
}

// Both proofs exercise the same command channel for all reply lengths that fit.
fn read_status(
    bytes: [u8; 64],
    length: u8,
    status: u32,
) -> Result<super::Prepared, PrepareError<()>> {
    let host = host();
    kani::assume(length <= 64);
    let open = |reply| Peer {
        host,
        reply,
        step: 0,
    };
    let stream = open(Reply::Status {
        bytes,
        length,
        status,
    });
    let Ok(mut channel) = CommandChannel::open(stream, host.mac, host.address) else {
        panic!("command greeting refused")
    };
    let prepared = prepare(&mut channel);
    assert_eq!(channel.into_stream().step, 4);
    prepared
}

// Section 7.3 rules out a sense request before the host reserves the scanner.
#[kani::proof]
#[kani::unwind(11)]
fn registration_refusal() {
    use super::ScsiStatus;

    let status: u32 = kani::any();
    kani::assume(status != 0);
    let length = kani::any();
    let prepared = read_status(kani::any(), length, status);
    let expected = match status {
        2 => ScsiStatus::CheckCondition,
        8 => ScsiStatus::Busy,
        _ => ScsiStatus::Unrecognized(status),
    };
    assert_eq!(prepared, Err(PrepareError::StatusRefused(expected)));
    kani::cover!(status == 2 && length == 48, "no sense before reservation");
    kani::cover!(status == 8 && length == 48, "busy status before reserve");
    kani::cover!(
        status == 0x0001_0002 && length == 64,
        "unknown status with check condition low bits"
    );
}

// Section 2.1 gives the source of the identifier used for the reservation.
#[kani::proof]
#[kani::unwind(11)]
fn registration_status() {
    let bytes: [u8; 64] = kani::any();
    let length = kani::any();
    let prepared = read_status(bytes, length, 0);
    let mut registered = [0; 8];
    registered.copy_from_slice(&bytes[32..40]);
    let paper = match (bytes[3] >> 7, bytes[2] >> 7) {
        (0, _) => PaperPath::TopChute,
        (1, 1) => PaperPath::FrontSlot,
        _ => PaperPath::Absent,
    };
    let expected = if length < 48 {
        Err(PrepareError::Status(super::StatusError::Truncated {
            expected: 48,
            actual: usize::from(length),
        }))
    } else if registered == [255; 8] {
        Err(PrepareError::NotRegistered)
    } else {
        Ok(super::Prepared {
            host_id: super::HostId::new(registered),
            paper,
        })
    };
    assert_eq!(prepared, expected);
    if let Ok(prepared) = prepared {
        assert_eq!(prepared.paper(), paper);
        assert_eq!(prepared.host_id().bytes(), registered);
    }
    kani::cover!(length == 47, "truncated status before reserve");
    kani::cover!(
        registered == [255; 8] && bytes[40] != 255 && length == 64,
        "extra bytes cannot register a host"
    );
    kani::cover!(
        length == 48 && registered[0] == 255 && prepared.is_ok(),
        "nonempty registration starting with FF"
    );
    kani::cover!(
        length == 50 && registered == [0; 8],
        "zero identifier with extended status"
    );
}

// The status proof establishes the input for every accepted reply.
// Prove the reservation for all prepared values, including any that a status read would refuse.
#[kani::proof]
#[kani::unwind(11)]
fn registered_reservation() {
    let host = host();
    let registered: [u8; 8] = kani::any();
    let prepared = super::Prepared {
        host_id: super::HostId::new(registered),
        paper: match kani::any::<u8>() {
            0 => PaperPath::TopChute,
            1 => PaperPath::FrontSlot,
            _ => PaperPath::Absent,
        },
    };
    let open = |reply| Peer {
        host,
        reply,
        step: 0,
    };
    let result: i32 = kani::any();
    let stream = open(Reply::Reservation { registered, result });
    let Ok(mut control) = ControlChannel::open(stream) else {
        panic!("control greeting refused")
    };
    let reserved = reserve(&mut control, host, prepared);
    assert_eq!(control.into_stream().step, 4);
    if result == 0 {
        let Ok(lease) = reserved else {
            panic!("reservation refused")
        };
        assert_eq!(lease.mac, host.mac);
        kani::cover!(
            registered[7] == 255 && registered[6] != 255,
            "accepted registration ending with FF"
        );
    } else {
        assert!(matches!(reserved, Err(ControlError::Reserve(_))));
        kani::cover!(result == -6, "registration refused by scanner");
    }
}
