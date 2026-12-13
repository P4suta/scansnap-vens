use super::{Command, Side, counters};

#[kani::proof]
#[kani::unwind(17)]
fn page_cycle() {
    use crate::{Ipv4Address, MacAddress};

    let completed: u32 = kani::any();
    let index = completed.to_be_bytes()[3];
    let serial: u8 = kani::any();
    let (sheet, sequence) = counters(completed, serial);
    assert_eq!(sheet.0, index);
    assert_eq!(sequence.0, serial);
    let back: bool = kani::any();
    let side = if back { Side::Back } else { Side::Front };
    let page = (2 * u16::from(index) + u16::from(back)).to_le_bytes()[0];

    let image = Command::read_image(side, sheet, sequence);
    let size = Command::read_pixel_size(side, sheet);
    assert_eq!(image.cdb().bytes()[10], page);
    assert_eq!(size.cdb().bytes()[10], page);
    assert_eq!(image.cdb().bytes()[11], serial);
    assert_eq!(sheet.next().0, (u16::from(index) + 1).to_le_bytes()[0]);

    let mac = MacAddress::new(kani::any());
    let host = Ipv4Address::new(kani::any());
    let window = if back { 0x80 } else { 0 };
    let read = image.request(mac, host).encode();
    let dimensions = size.request(mac, host).encode();
    assert_eq!(&read[36..44], &[0, 0x30, 0, 0, 0, 0, 0, 0]);
    assert_eq!(&dimensions[36..44], &[0, 0, 0, 32, 0, 0, 0, 0]);
    assert_eq!(
        &read[48..60],
        &[0x28, 0, 0, 0, 0, window, 0x30, 0, 0, 0, page, serial]
    );
    assert_eq!(
        &dimensions[48..60],
        &[0x28, 0, 0x80, 0, 0, window, 0, 0, 32, 0, page, 0]
    );

    kani::cover!(index == 127 && back && page == 255, "last page");
    kani::cover!(index == 128 && !back && page == 0, "page wrap");
    kani::cover!(index == 255 && sheet.next().0 == 0, "sheet wrap");
    kani::cover!(
        completed == u32::MAX && back && serial == 255 && page == 255,
        "saturated count and last sequence"
    );
}
