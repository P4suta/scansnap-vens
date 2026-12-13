use super::{
    ChannelError, Command, CommandChannel, Ipv4Address, MacAddress, ReplyHeaderError, ScsiStatus,
    Stream,
};
use vens_core::scan::{Sequence, SheetIndex, Side};

struct Response {
    total: u32,
    interrupted: bool,
    check: bool,
    step: u8,
}

impl Stream for Response {
    type Error = ();

    fn send(&mut self, bytes: &[u8]) -> Result<(), ()> {
        assert_eq!(self.step, 1);
        assert_eq!(bytes.len(), 64);
        assert_eq!(&bytes[4..8], b"VENS");
        self.step = 2;
        Ok(())
    }

    fn receive(&mut self, bytes: &mut [u8]) -> Result<(), ()> {
        match self.step {
            0 => {
                assert_eq!(bytes.len(), 16);
                bytes[..4].copy_from_slice(&16u32.to_be_bytes());
                bytes[4..8].copy_from_slice(b"VENS");
                self.step = 1;
            }
            2 => {
                assert_eq!(bytes.len(), 40);
                bytes[..4].copy_from_slice(&self.total.to_be_bytes());
                bytes[4..8].copy_from_slice(b"VENS");
                bytes[15] = if self.check { 2 } else { 0 };
                self.step = 3;
            }
            3 => {
                assert_eq!(bytes.len() + 40, self.total as usize);
                self.step = 4;
                if let Some(last) = bytes.last_mut() {
                    if self.interrupted {
                        return Err(());
                    }
                    *last = 0xab;
                }
            }
            _ => panic!("unexpected read"),
        }
        Ok(())
    }
}

#[kani::proof]
#[kani::unwind(14)]
fn reply_capacity() {
    let total: u32 = kani::any();
    let interrupted = kani::any();
    let check = kani::any();
    let stream = Response {
        total,
        interrupted,
        check,
        step: 0,
    };
    let Ok(mut channel) =
        CommandChannel::open(stream, MacAddress::new([0; 6]), Ipv4Address::new([0; 4]))
    else {
        panic!("greeting rejected");
    };
    let command = Command::read_image(Side::Front, SheetIndex::FIRST, Sequence::FIRST);
    let capacity: usize = kani::any();
    kani::assume(capacity <= 0x0030_0040);
    let mut buffer = vec![0u8; capacity + 1];
    let start = buffer.as_ptr();
    let result = channel.execute(&command, &mut buffer[..capacity]);
    let step = channel.into_stream().step;
    if total < 40 {
        assert!(
            matches!(result, Err(ChannelError::Header(ReplyHeaderError::LengthBelowHeader { declared })) if declared == total)
        );
        assert_eq!(step, 3);
        kani::cover!(total == 39, "length below header");
    } else if total as usize > capacity + 40 {
        assert!(
            matches!(result, Err(ChannelError::ReplyTooLarge { declared, capacity: available }) if declared == total - 40 && available == capacity)
        );
        assert_eq!(step, 3);
        kani::cover!(total == u32::MAX, "oversized reply without body read");
    } else if total > 40 && interrupted {
        assert!(matches!(result, Err(ChannelError::Port(()))));
        assert_eq!(step, 4);
        kani::cover!(capacity == 1 && total == 41, "interrupted final byte");
    } else {
        let Ok(reply) = result else {
            panic!("missing reply")
        };
        assert_eq!(step, 4);
        assert_eq!(
            reply.status,
            if check {
                ScsiStatus::CheckCondition
            } else {
                ScsiStatus::Good
            }
        );
        assert_eq!(reply.data.len(), total as usize - 40);
        assert_eq!(reply.data.as_ptr(), start);
        if total > 40 {
            assert_eq!(reply.data.last(), Some(&0xab));
        }
        kani::cover!(total == 40 && capacity == 0, "empty reply");
        kani::cover!(
            capacity == 0x0030_0040 && total == 0x0030_0068 && check,
            "full scan buffer"
        );
    }
    assert_eq!(buffer[capacity], 0);
}
