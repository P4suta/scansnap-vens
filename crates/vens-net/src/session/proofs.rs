use super::{
    ChannelError, ControlChannel, ControlError, JobFailure, MacAddress, Reserved, ScanError,
    Stream, Summary,
};
use vens_core::{FrameError, job::JobError};

struct Release {
    sent: bool,
    result: i32,
    mac: [u8; 6],
    lost: bool,
    foreign: bool,
}

impl Stream for Release {
    type Error = u8;

    fn send(&mut self, data: &[u8]) -> Result<(), u8> {
        assert!(!self.sent);
        assert_eq!(data.len(), 32);
        assert_eq!(&data[4..8], b"VENS");
        assert_eq!(data[11], 0x12);
        assert_eq!(data[16..22], self.mac);
        self.sent = true;
        Ok(())
    }

    fn receive(&mut self, bytes: &mut [u8]) -> Result<(), u8> {
        bytes[..4].copy_from_slice(&16u32.to_be_bytes());
        if !self.sent || !self.foreign {
            bytes[4..8].copy_from_slice(b"VENS");
        }
        if self.sent {
            if self.lost {
                return Err(7);
            }
            bytes[8..12].copy_from_slice(&self.result.to_be_bytes());
        }
        Ok(())
    }
}

#[kani::proof]
#[kani::unwind(8)]
fn release_outcome() {
    let mac = MacAddress::new(kani::any());
    let result: i32 = kani::any();
    let lost = kani::any();
    let foreign = kani::any();
    let stream = Release {
        sent: false,
        result,
        mac: mac.octets(),
        lost,
        foreign,
    };
    let Ok(mut control) = ControlChannel::open(stream) else {
        panic!("control greeting refused")
    };
    let kind: u8 = kani::any();
    let code: u8 = kani::any();
    let status: u32 = kani::any();
    let summary = Summary {
        sheets: kani::any(),
    };
    let scan = || match kind {
        0 => Err(ScanError::Channel(ChannelError::Port(code))),
        1 => Err(ScanError::Sink(code)),
        2 => Err(ScanError::Job(JobError::Refused { status })),
        _ => Ok(summary),
    };
    let outcome = Reserved { mac }.release_after(&mut control, scan());
    assert!(control.into_stream().sent);

    let expected = if lost {
        Err(ControlError::Port(7))
    } else if foreign {
        Err(ControlError::Frame(FrameError::ForeignKey))
    } else if result == 0 {
        Ok(())
    } else {
        Err(ControlError::Release(result))
    };
    match outcome {
        Ok(saved) => {
            assert!(expected.is_ok());
            assert_eq!(scan(), Ok(saved));
            kani::cover!(saved.sheets == u32::MAX, "full sheet count retained");
        }
        Err(JobFailure::Release {
            summary: saved,
            failure,
        }) => {
            assert_eq!(scan(), Ok(saved));
            assert_eq!(expected, Err(failure));
            kani::cover!(
                lost && saved.sheets == 1,
                "missing release after a full sheet"
            );
            kani::cover!(!lost && foreign, "foreign release reply");
        }
        Err(JobFailure::Scan { failure, release }) => {
            assert_eq!(scan(), Err(failure));
            assert_eq!(release, expected);
            kani::cover!(kind == 0 && lost, "command and release disconnected");
            kani::cover!(
                kind == 1 && !lost && !foreign && result == -4,
                "sink failure with refused release"
            );
            kani::cover!(kind == 2 && release.is_ok(), "job refusal with release");
        }
    }
}
