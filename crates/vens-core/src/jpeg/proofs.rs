use super::{FrameSize, finish_page, frame_size};

// Figure B.2 ends the frame after its last scan.
// The scanner profile also permits zero padding after the end marker.
#[kani::proof]
#[kani::unwind(11)]
fn scan_termination() {
    let tail: [u8; 10] = kani::any();
    let length: usize = kani::any();
    kani::assume(length <= tail.len());
    let mut pending = [super::Component::default(); 256];
    let result = super::scans(&tail[..length], 0, &mut pending, kani::any());
    let mut expected = length >= 2;
    for index in 0..length {
        expected &= tail[index] == [255, 217, 0, 0, 0, 0, 0, 0, 0, 0][index];
    }
    assert_eq!(result.is_some(), expected);
    kani::cover!(expected && length == 2, "end without padding");
    kani::cover!(expected && length == 10, "eight padding bytes");
    kani::cover!(
        length == 6 && tail[..6] == [255, 254, 0, 2, 255, 217],
        "comment after final scan"
    );
    kani::cover!(
        length == 10 && tail[..9] == [255, 217, 0, 0, 0, 0, 0, 0, 0] && tail[9] != 0,
        "nonzero final padding byte"
    );
}

#[kani::proof]
#[kani::unwind(22)]
fn restart_cycle() {
    let numbers: [u8; 9] = kani::any();
    let mut coded = [1_u8; 30];
    for index in 0..9 {
        kani::assume(numbers[index] < 8);
        coded[3 * index + 1] = 255;
        coded[3 * index + 2] = 208 + numbers[index];
    }
    coded[28..].copy_from_slice(&[255, 217]);
    let end = super::after_scan(&coded, true);
    let valid = numbers == [0, 1, 2, 3, 4, 5, 6, 7, 0];
    assert_eq!(end.is_some(), valid);
    if let Some(marker) = end {
        assert_eq!(marker, &coded[28..]);
    }
    kani::cover!(valid, "counter wraps to zero");
    kani::cover!(
        numbers == [0, 1, 2, 3, 4, 5, 6, 7, 7],
        "repeated last number"
    );
}

// Sections B.2.1 and B.2.4.4 require a nonzero interval and consecutive marker numbers.
#[kani::proof]
#[kani::unwind(9)]
fn restart_order() {
    let interval: u16 = kani::any();
    let [hi, lo] = interval.to_be_bytes();
    let enabled = super::restart_interval(&[0, 4, hi, lo]);
    assert_eq!(enabled, Some(interval != 0));
    let first: u8 = kani::any();
    let second: u8 = kani::any();
    kani::assume((0xd0..=0xd7).contains(&first) && (0xd0..=0xd7).contains(&second));
    let scan = [1, 0xff, first, 2, 0xff, 0xff, second, 3, 0xff, 0xd9];
    let end = super::after_scan(&scan, enabled == Some(true));
    let valid = interval != 0 && first == 0xd0 && second == 0xd1;
    assert_eq!(end.is_some(), valid);
    if let Some(marker) = end {
        assert_eq!(marker, &[0xff, 0xd9]);
    }
    kani::cover!(valid && interval == u16::MAX, "largest restart interval");
    kani::cover!(
        interval == 0 && first == 0xd0 && second == 0xd1,
        "disabled restart interval"
    );
    kani::cover!(
        interval > 0 && first == 0xd0 && second == first,
        "repeated restart number"
    );
    kani::cover!(
        interval > 0 && first == 0xd7,
        "last restart number used first"
    );
}

#[kani::proof]
#[kani::unwind(6)]
fn frame_fill() {
    let sample: [u8; 4] = kani::any();
    let bytes = [
        0xff, 0xd8, 0xff, 0xff, 0xff, 0xff, 0xff, 0xc0, 0, 11, 8, sample[0], sample[1], sample[2],
        sample[3], 1, 1, 0x11, 0,
    ];
    let size: usize = kani::any();
    kani::assume(size <= bytes.len());
    let frame = frame_size(&bytes[..size]);
    assert_eq!(frame.is_ok(), size >= 15);
    if let Ok(size) = frame {
        assert_eq!(size.width, u16::from_be_bytes([sample[2], sample[3]]));
        assert_eq!(size.height, u16::from_be_bytes([sample[0], sample[1]]));
    }
    kani::cover!(size == 7, "truncated fill run");
    kani::cover!(
        size == 15 && sample == [255; 4],
        "dimensions after marker fill"
    );
}

#[kani::proof]
#[kani::unwind(3)]
fn leading_segment() {
    let marker: u8 = kani::any();
    let [first, last]: [u8; 2] = kani::any();
    let bytes = [
        0xff, 0xd8, 0xff, marker, 0, 4, first, last, 0xff, 0xc0, 0, 11, 8, 1, 0, 1, 0, 1, 1, 0x11,
        0,
    ];
    let tables = matches!(marker, 196 | 204 | 219 | 221);
    let metadata = marker >> 4 == 14 || marker == 254;
    let header = super::frame_header(&bytes, 0);
    assert_eq!(header.is_ok(), tables || metadata);
    if let Ok(header) = header {
        assert_eq!(header.marker, 8);
        assert_eq!(header.height, 13);
        kani::cover!(
            marker == 0xfe && [first, last] == [0xff, 0xd9],
            "end marker inside a comment"
        );
    }
    kani::cover!(marker == 0xd8, "second start marker");
    kani::cover!(marker == 0xd7, "restart outside a scan");
    kani::cover!(marker == 0xef, "last application segment");
}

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
fn grayscale_scan() {
    let [
        id,
        factors,
        quantizer,
        selector,
        tables,
        first,
        last,
        approximation,
    ]: [u8; 8] = kani::any();
    let mut page = [
        0xff,
        0xd8,
        0xff,
        0xc0,
        0,
        11,
        8,
        1,
        0,
        1,
        0,
        1,
        id,
        factors,
        quantizer,
        0xff,
        0xda,
        0,
        8,
        1,
        selector,
        tables,
        first,
        last,
        approximation,
        0,
        0xff,
        0xd9,
    ];
    let before = page;
    let sampling = matches!(factors, 0x11..=0x14 | 0x21..=0x24 | 0x31..=0x34 | 0x41..=0x44);
    let coding = matches!(tables, 0 | 1 | 16 | 17) && (first, last, approximation) == (0, 63, 0);
    let valid = sampling && quantizer < 4 && id == selector && coding;
    assert_eq!(finish_page(&mut page, 255).is_ok(), valid);
    let i: usize = kani::any();
    kani::assume(i < page.len());
    match (valid, i) {
        (true, 7) => assert_eq!(page[i], 0),
        (true, 8) => assert_eq!(page[i], 255),
        _ => assert_eq!(page[i], before[i]),
    }
    kani::cover!(
        valid && id == 0 && factors == 0x44,
        "noninterleaved maximum factors"
    );
    kani::cover!(
        valid && id == 255 && tables == 17 && quantizer == 3,
        "largest baseline table numbers"
    );
    kani::cover!(
        sampling && coding && quantizer == 0 && id != selector,
        "undeclared selector"
    );
    kani::cover!(
        sampling
            && quantizer == 0
            && id == selector
            && tables == 0x20
            && (first, last, approximation) == (0, 63, 0),
        "unavailable baseline table"
    );
}

#[kani::proof]
#[kani::unwind(5)]
fn color_scan() {
    let [a, b, c, i, j, k]: [u8; 6] = kani::any();
    let [x, y, z]: [u8; 3] = kani::any();
    let frame = [[a, x, 0], [b, y, 1], [c, z, 1]];
    let units = |byte: u8| {
        let h = u16::from(byte / 16);
        let v = u16::from(byte % 16);
        if (1..=4).contains(&h) && (1..=4).contains(&v) {
            h * v
        } else {
            0
        }
    };
    let (first, second, third) = (units(x), units(y), units(z));
    let sum = first + second + third;
    let valid = a != b && a != c && b != c && first > 0 && second > 0 && third > 0;
    let declared = super::frame_components(&frame);
    assert_eq!(declared.is_some(), valid);
    if let Some(mut pending) = declared {
        let scan = [3, i, 0, j, 0x11, k, 0x11, 0, 63, 0];
        let selected = super::select_components(&scan, &mut pending);
        let ordered = (a, b, c) == (i, j, k);
        assert_eq!(selected, (ordered && sum <= 10).then_some(3));
        if selected.is_some() {
            let repeat: u8 = kani::any();
            assert_eq!(
                super::select_components(&[1, repeat, 0, 0, 63, 0], &mut pending),
                None
            );
            kani::cover!(a > b && b > c && sum == 10, "ten units in frame order");
        }
        kani::cover!(ordered && sum == 11, "eleven interleaved units");
        kani::cover!(
            sum == 3 && (i, j, k) == (b, a, c),
            "permuted color selectors"
        );
    }
    kani::cover!(
        a == b && x == 17 && y == 17 && z == 17,
        "duplicate frame label"
    );
}

#[kani::proof]
#[kani::unwind(3)]
fn frame_limits() {
    let mut bytes: [u8; 28] = kani::any();
    bytes[..3].copy_from_slice(&[0xff, 0xd8, 0xff]);
    kani::assume(matches!(bytes[3], 0xc0..=0xc2));
    let height: u16 = kani::any();
    let declared = u16::from_be_bytes([bytes[4], bytes[5]]);
    let padded = u16::from_be_bytes([bytes[7], bytes[8]]);
    let width = u16::from_be_bytes([bytes[9], bytes[10]]);
    let count = bytes[11];
    let fields = count != 0 && declared == 8 + 3 * u16::from(count);
    let baseline = bytes[3] == 0xc0 && bytes[6] == 8;
    let valid = baseline && fields && width > 0 && height > 0 && height <= padded;
    let result = super::checked_frame(&bytes, height);
    assert_eq!(result.is_ok(), valid);
    if let Ok(frame) = result {
        assert_eq!(frame.height, 7);
        assert_eq!(frame.length, usize::from(declared));
    }
    kani::cover!(valid && count == 255, "largest component table");
    kani::cover!(
        fields && bytes[3] == 0xc2 && bytes[6] == 8 && height == 1 && padded > 0 && width > 0,
        "progressive scanner output"
    );
    kani::cover!(
        fields && bytes[3] == 0xc0 && bytes[6] == 12 && height == 1 && padded > 0 && width > 0,
        "unsupported sample precision"
    );
    kani::cover!(
        baseline && count == 3 && declared == 11,
        "short component table"
    );
    kani::cover!(baseline && fields && width == 0 && height > 0, "zero width");
    kani::cover!(
        baseline && fields && width > 0 && padded == 10576 && height == 10577,
        "one line beyond the frame"
    );
}

fn corrected<const N: usize>(mut page: [u8; N]) -> (bool, u16, u16, usize) {
    let height: u16 = kani::any();
    let padded: u16 = kani::any();
    let width: u16 = kani::any();
    [page[7], page[8]] = padded.to_be_bytes();
    [page[9], page[10]] = width.to_be_bytes();
    let original = page;
    let valid = height != 0 && height <= padded && width != 0;
    assert_eq!(finish_page(&mut page, height).is_ok(), valid);
    if valid {
        assert_eq!([page[7], page[8]], height.to_be_bytes());
        assert_eq!([page[9], page[10]], width.to_be_bytes());
    }
    let index: usize = kani::any();
    kani::assume(index < page.len());
    match index {
        7 if valid => assert_eq!(page[index], height.to_be_bytes()[0]),
        8 if valid => assert_eq!(page[index], height.to_be_bytes()[1]),
        _ => assert_eq!(page[index], original[index]),
    }
    (valid, height, padded, index)
}

#[kani::proof]
#[kani::unwind(3)]
fn grayscale_height() {
    let page = [
        0xff, 0xd8, 0xff, 0xc0, 0, 11, 8, 0, 0, 0, 0, 1, 1, 0x11, 0, 0xff, 0xda, 0, 8, 1, 1, 0, 0,
        63, 0, 0, 0xff, 0xd9, 0, 0,
    ];
    let (valid, height, _, _) = corrected(page);
    kani::cover!(valid && height == 1, "minimum grayscale page");
}

#[kani::proof]
#[kani::unwind(3)]
fn paired_height() {
    let page = [
        0xff, 0xd8, 0xff, 0xc0, 0, 14, 8, 0, 0, 0, 0, 2, 1, 0x11, 0, 2, 0x11, 0, 0xff, 0xda, 0, 10,
        2, 1, 0, 2, 0, 0, 63, 0, 0, 0xff, 0xd9, 0, 0,
    ];
    let (valid, _, _, _) = corrected(page);
    kani::cover!(valid, "paired components");
}

// MiniSAT keeps the three-component proof within the memory limit of the verification image.
#[kani::proof]
#[kani::solver(minisat)]
#[kani::unwind(4)]
fn jpeg_height() {
    let page = [
        0xff, 0xd8, 0xff, 0xc0, 0, 17, 8, 0, 0, 0, 0, 3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0, 0xff,
        0xda, 0, 12, 3, 1, 0, 2, 0, 3, 0, 0, 63, 0, 0, 0xff, 0xd9, 0, 0,
    ];
    let (valid, height, padded, index) = corrected(page);
    kani::cover!(valid && height == 65535, "maximum color height");
    kani::cover!(valid && index == 39, "padding preserved");
    kani::cover!(valid && height == padded, "no filler lines");
}

#[kani::proof]
#[kani::unwind(3)]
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
    let error = if size >= 2 && before[..2] == [255, 216] {
        super::JpegError::Truncated
    } else {
        super::JpegError::NotJpeg
    };
    assert_eq!(finish_page(&mut bytes[..size], height), Err(error));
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
