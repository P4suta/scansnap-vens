use super::{FrameSize, finish_page, frame_size};

#[kani::proof]
#[kani::unwind(5)]
fn frame_fields() {
    use super::{JpegError, components, set_height};

    let mut bytes: [u8; 15] = kani::any();
    bytes[..3].copy_from_slice(&[0xff, 0xd8, 0xff]);
    kani::assume((0xc0..=0xc2).contains(&bytes[3]));
    let length: usize = kani::any();
    kani::assume(length <= bytes.len());
    let original = bytes;
    let declared = u16::from_be_bytes([original[4], original[5]]);
    let field = |end: usize| {
        if length < 2 {
            Err(JpegError::NotJpeg)
        } else if length < 6 {
            Err(JpegError::Truncated)
        } else if declared < 11 {
            Err(JpegError::InvalidSegment { offset: 2 })
        } else if length < end {
            Err(JpegError::Truncated)
        } else {
            Ok(())
        }
    };
    let frame = &mut bytes[..length];
    let expected_size = field(11).map(|()| FrameSize {
        height: u16::from_be_bytes([original[7], original[8]]),
        width: u16::from_be_bytes([original[9], original[10]]),
    });
    assert!(
        frame_size(frame) == expected_size,
        "frame size must respect the declared length and available dimensions"
    );
    assert!(
        components(frame) == field(12).map(|()| original[11]),
        "component count must fit within a valid frame header"
    );
    let height: u16 = kani::any();
    let result = set_height(frame, height);
    assert!(
        result == field(9),
        "height correction requires a complete field in a valid header"
    );
    let probe: usize = kani::any();
    kani::assume(probe < bytes.len());
    let expected = match probe {
        7 if result.is_ok() => height.to_be_bytes()[0],
        8 if result.is_ok() => height.to_be_bytes()[1],
        _ => original[probe],
    };
    assert!(
        bytes[probe] == expected,
        "height correction must preserve all other bytes"
    );
    kani::cover!(
        length == 15 && declared == 10,
        "one byte short of a component"
    );
    kani::cover!(declared == 11 && length == 8, "half a height field");
    kani::cover!(
        declared == 11 && length == 9 && result.is_ok(),
        "complete height field"
    );
    kani::cover!(
        declared == 11 && length == 11,
        "width before component count"
    );
    kani::cover!(
        declared == 11 && length == 12 && original[3] == 0xc1,
        "extended frame count"
    );
}

#[kani::proof]
#[kani::unwind(3)]
fn jpeg_height() {
    let mut page: [u8; 40] = kani::any();
    page[..3].copy_from_slice(&[0xff, 0xd8, 0xff]);
    kani::assume((0xc0..=0xc2).contains(&page[3]));
    page[12..21].copy_from_slice(&[1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0]);
    let size = match page[11] {
        1 => {
            page[15..30]
                .copy_from_slice(&[0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0, 0, 0xff, 0xd9, 0, 0]);
            30
        }
        2 => {
            page[18..35].copy_from_slice(&[
                0xff, 0xda, 0, 10, 2, 1, 0, 2, 0, 0, 63, 0, 0, 0xff, 0xd9, 0, 0,
            ]);
            35
        }
        _ => {
            page[21..].copy_from_slice(&[
                0xff, 0xda, 0, 12, 3, 1, 0, 2, 0, 3, 0, 0, 63, 0, 0, 0xff, 0xd9, 0, 0,
            ]);
            40
        }
    };
    let original = page;
    let height: u16 = kani::any();
    let declared = u16::from_be_bytes([page[4], page[5]]);
    let padded = u16::from_be_bytes([page[7], page[8]]);
    let width = u16::from_be_bytes([page[9], page[10]]);
    let count = u16::from(page[11]);
    let fits = (1..=3).contains(&count) && declared == 8 + 3 * count;
    let baseline = page[3] == 0xc0 && page[6] == 8;
    let valid = baseline && fits && width != 0 && height != 0 && height <= padded;
    let result = finish_page(&mut page[..size], height);
    assert_eq!(result.is_ok(), valid);
    if valid {
        assert_eq!(frame_size(&page), Ok(FrameSize { width, height }));
    }
    let index: usize = kani::any();
    kani::assume(index < page.len());
    match index {
        7 if valid => assert_eq!(page[index], height.to_be_bytes()[0]),
        8 if valid => assert_eq!(page[index], height.to_be_bytes()[1]),
        _ => assert_eq!(page[index], original[index]),
    }
    kani::cover!(valid && count == 1 && height == 1, "minimum grayscale page");
    kani::cover!(
        fits && page[3] == 0xc2 && page[6] == 8 && height == 1 && padded > 0 && width > 0,
        "progressive scanner output"
    );
    kani::cover!(
        fits && page[3] == 0xc0 && page[6] == 12 && height == 1 && padded > 0 && width > 0,
        "unsupported sample precision"
    );
    kani::cover!(
        valid && count == 3 && height == 65535,
        "maximum color height"
    );
    kani::cover!(
        baseline && count == 3 && declared == 11,
        "short component table"
    );
    kani::cover!(baseline && fits && width == 0 && height > 0, "zero width");
    kani::cover!(valid && index == size - 1, "padding preserved");
    kani::cover!(valid && height == padded, "no filler lines");
    kani::cover!(
        baseline && fits && width > 0 && padded == 10576 && height == 10577,
        "one line beyond the frame"
    );
}

#[kani::proof]
#[kani::unwind(4)]
fn jpeg_truncation() {
    // A comment may contain an end marker that doesn't belong to the page.
    let mut page = [
        0xff, 0xd8, 0xff, 0xfe, 0, 4, 0xff, 0xd9, 0xff, 0xc0, 0, 11, 8, 4, 0, 0, 1, 1, 1, 0x11, 0,
        0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0, 0, 0xff, 0xd9,
    ];
    let size: usize = kani::any();
    kani::assume(size <= page.len());
    let high: u8 = kani::any();
    let low: u8 = kani::any();
    page[32] = high;
    page[33] = low;
    let original = page;
    let valid = size == 34 && (high, low) == (0xff, 0xd9);
    assert_eq!(finish_page(&mut page[..size], 1000).is_ok(), valid);
    let probe: usize = kani::any();
    kani::assume(probe < page.len());
    if valid {
        assert_eq!([page[13], page[14]], [3, 232]);
    }
    if !valid || !matches!(probe, 13 | 14) {
        assert_eq!(page[probe], original[probe]);
    }
    kani::cover!(size == 8, "comment end marker");
    kani::cover!(size == 33 && high == 0xff, "split end marker");
    kani::cover!(
        size == 34 && high != 0xff && low == 0xd9,
        "wrong marker prefix"
    );
    kani::cover!(valid, "complete page after comment");
}

// The shortest page needs `SOI`, a 13-byte frame, a 10-byte scan header, data, and `EOI`.
#[kani::proof]
#[kani::unwind(3)]
fn short_jpeg_inputs() {
    let mut bytes: [u8; 27] = kani::any();
    let size: usize = kani::any();
    let probe: usize = kani::any();
    kani::assume(size <= bytes.len() && probe < bytes.len());
    let before = bytes;
    let height: u16 = kani::any();
    assert!(finish_page(&mut bytes[..size], height).is_err());
    assert_eq!(bytes[probe], before[probe]);
    kani::cover!(size == 0, "empty image stays unchanged");
    kani::cover!(
        size == 27 && matches!(before, [255, 216, ..]),
        "damaged image stays unchanged"
    );
    kani::cover!(
        size == 17
            && matches!(before, [0xff, 0xd8, 0xff, 0xc0, 0, 11, 8, ..])
            && before[11] == 1
            && before[15] == 0xff
            && before[16] == 0xd9,
        "minimal frame and end marker"
    );
    kani::cover!(
        size == 21
            && matches!(
                before,
                [0xff, 0xd8, 0xff, 0xfe, 0, 2, 0xff, 0xc0, 0, 11, ..]
            ),
        "empty segment before short frame"
    );
    kani::cover!(
        size == 27
            && matches!(
                before,
                [
                    0xff, 0xd8, 0xff, 0xc0, 0, 11, 8, 0, 1, 0, 1, 1, 1, 0x11, 0, 0xff, 0xda, 0, 8,
                    1, 1, 0, 0, 63, 0, 0xff, 0xd9
                ]
            )
            && height == 1,
        "missing scan data"
    );
}
