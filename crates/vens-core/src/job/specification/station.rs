//! Host fields for the scan profile in sections 4 and 5.
//! The host sets the service field to zero and sends Coordinated Universal Time.

#[derive(Clone, Copy)]
pub(crate) struct Station {
    pub address: [u8; 4],
    pub mac: [u8; 6],
}

impl Station {
    pub fn sent_command(self, header: &[u8]) -> bool {
        header.get(16..22) == Some(self.mac.as_slice())
            && header.get(24..28) == Some(self.address.as_slice())
    }

    pub fn probe(self, keepalive: bool) -> [u8; 32] {
        let mut frame = [0; 32];
        frame[..4].copy_from_slice(b"VENS");
        frame[7] = u8::from(keepalive);
        frame[8..12].copy_from_slice(&self.address);
        frame[12..18].copy_from_slice(&self.mac);
        frame[25] = 0x10;
        frame
    }

    pub fn reserve(self, registered: [u8; 8], port: u16, utc: [u8; 7]) -> [u8; 128] {
        let mut frame = [0; 128];
        frame[3] = 128;
        frame[4..8].copy_from_slice(b"VENS");
        frame[11] = 0x11;
        frame[16..22].copy_from_slice(&self.mac);
        frame[33] = 0x10;
        frame[34] = 30;
        frame[44..48].copy_from_slice(&self.address);
        frame[50..52].copy_from_slice(&port.to_be_bytes());
        frame[100..107].copy_from_slice(&utc);
        frame[108..116].copy_from_slice(&registered);
        frame
    }

    pub fn release(self) -> [u8; 32] {
        let mut frame = [0; 32];
        frame[3] = 32;
        frame[4..8].copy_from_slice(b"VENS");
        frame[11] = 0x12;
        frame[16..22].copy_from_slice(&self.mac);
        frame
    }
}
