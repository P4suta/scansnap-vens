use super::{Command, Sequence, SheetIndex, Side};

#[kani::proof]
#[kani::unwind(3)]
fn page_cycle() {
    let index: u8 = kani::any();
    let sheet = SheetIndex(index);
    let back: bool = kani::any();
    let side = if back { Side::Back } else { Side::Front };
    let sequence = Sequence(kani::any());
    let page = (2 * u16::from(index) + u16::from(back)).to_le_bytes()[0];

    let image = Command::read_image(side, sheet, sequence);
    let size = Command::read_pixel_size(side, sheet);
    assert_eq!(image.cdb().bytes()[10], page);
    assert_eq!(size.cdb().bytes()[10], page);
    assert_eq!(image.cdb().bytes()[11], sequence.0);
    assert_eq!(sheet.next().0, (u16::from(index) + 1).to_le_bytes()[0]);

    kani::cover!(index == 127 && back && page == 255, "last page");
    kani::cover!(index == 128 && !back && page == 0, "page wrap");
    kani::cover!(index == 255 && sheet.next().0 == 0, "sheet wrap");
}
