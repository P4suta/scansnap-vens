//! The correction follows section 8.4 of the `ix1300-wifi` protocol document.
//! The marker segments and the frame header follow annex B of `ITU-T T.81`.

use vens_core::jpeg::{FrameSize, JpegError, components, frame_size, set_height};

const HEIGHT_OFFSET: usize = 18;
const WIDTH_END: usize = 22;
const COMPONENTS: usize = 22;

fn image(frame_marker: u8) -> [u8; 40] {
    [
        0xFF,
        0xD8, // start of image
        0xFF,
        0xE0,
        0x00,
        0x04,
        0xAA,
        0xBB, // `APP0` segment
        0xFF,
        0xDB,
        0x00,
        0x03,
        0xCC, // quantization table
        0xFF,
        frame_marker,
        0x00,
        0x0B,
        0x08,
        0x29,
        0x50,
        0x0A,
        0x20,
        0x01,
        0x01,
        0x11,
        0x00, // frame header: 10576 lines, 2592 samples
        0xFF,
        0xDA,
        0x00,
        0x08, // start of scan
        0x01,
        0x01,
        0x00,
        0x00,
        0x3F,
        0x00,
        0x12,
        0x34,
        0xFF,
        0xD9, // end of image
    ]
}

fn replaced(mut bytes: [u8; 40], offset: usize, values: &[u8]) -> [u8; 40] {
    bytes
        .iter_mut()
        .skip(offset)
        .zip(values)
        .for_each(|(slot, value)| *slot = *value);
    bytes
}

#[test]
fn the_real_height_replaces_the_padded_height_and_nothing_else() {
    for frame_marker in [0xC0, 0xC2] {
        let mut bytes = image(frame_marker);
        assert_eq!(set_height(&mut bytes, 9856), Ok(()));
        assert_eq!(
            bytes,
            replaced(image(frame_marker), HEIGHT_OFFSET, &[0x26, 0x80])
        );
    }
}

#[test]
fn bytes_that_do_not_start_an_image_are_refused() {
    let mut bytes = replaced(image(0xC0), 0, &[0x00, 0x00]);
    assert_eq!(set_height(&mut bytes, 9856), Err(JpegError::NotJpeg));
    assert_eq!(set_height(&mut [], 9856), Err(JpegError::NotJpeg));
}

#[test]
fn an_image_whose_scan_starts_before_a_frame_header_is_refused() {
    let mut bytes = replaced(image(0xC0), 14, &[0xDA]);
    assert_eq!(set_height(&mut bytes, 9856), Err(JpegError::NoFrameHeader));
}

#[test]
fn an_image_cut_before_the_height_is_refused_at_every_length() {
    let bytes = image(0xC0);
    for length in 2..HEIGHT_OFFSET + 2 {
        let mut cut = bytes;
        assert_eq!(
            set_height(cut.get_mut(..length).unwrap_or_default(), 9856),
            Err(JpegError::Truncated)
        );
    }
}

#[test]
fn a_segment_without_a_marker_prefix_is_refused_with_its_position() {
    let mut bytes = replaced(image(0xC0), 8, &[0x00]);
    assert_eq!(
        set_height(&mut bytes, 9856),
        Err(JpegError::InvalidSegment { offset: 8 })
    );
}

#[test]
fn the_frame_size_comes_from_the_frame_header() {
    for frame_marker in [0xC0, 0xC2] {
        assert_eq!(
            frame_size(&image(frame_marker)),
            Ok(FrameSize {
                width: 2592,
                height: 10576
            })
        );
    }
}

#[test]
fn the_frame_size_of_an_image_without_a_frame_header_is_refused() {
    assert_eq!(
        frame_size(&replaced(image(0xC0), 14, &[0xDA])),
        Err(JpegError::NoFrameHeader)
    );
    assert_eq!(frame_size(&[]), Err(JpegError::NotJpeg));
}

#[test]
fn the_frame_size_of_an_image_cut_before_the_width_is_refused_at_every_length() {
    let bytes = image(0xC0);
    for length in 2..WIDTH_END {
        assert_eq!(
            frame_size(bytes.get(..length).unwrap_or_default()),
            Err(JpegError::Truncated)
        );
    }
}

#[test]
fn the_component_count_comes_from_the_frame_header() {
    assert_eq!(
        [
            components(&image(0xC0)),
            components(&replaced(image(0xC2), COMPONENTS, &[0x03])),
        ],
        [Ok(1), Ok(3)]
    );
}

#[test]
fn the_component_count_of_an_image_cut_before_it_is_refused_at_every_length() {
    let bytes = image(0xC0);
    for length in 2..=COMPONENTS {
        assert_eq!(
            components(bytes.get(..length).unwrap_or_default()),
            Err(JpegError::Truncated)
        );
    }
}

#[test]
fn a_segment_length_below_its_own_field_is_refused_with_its_position() {
    let mut bytes = replaced(image(0xC0), 4, &[0x00, 0x01]);
    assert_eq!(
        set_height(&mut bytes, 9856),
        Err(JpegError::InvalidSegment { offset: 2 })
    );
}

#[test]
fn only_tables_and_metadata_can_precede_the_frame() {
    // Annex B.2.4 lists the marker segments that can precede a frame or scan.
    for marker in 0..=u8::MAX {
        let original = replaced(image(0xc0), 3, &[marker]);
        let mut page = original;
        let allowed = matches!(marker, 0xc4 | 0xcc | 0xdb | 0xdd | 0xe0..=0xef | 0xfe);
        assert_eq!(
            vens_core::jpeg::finish_page(&mut page, 9856).is_ok(),
            allowed,
            "{marker:#x}"
        );
        let expected = if allowed {
            replaced(original, HEIGHT_OFFSET, &9856_u16.to_be_bytes())
        } else {
            original
        };
        assert_eq!(page, expected);
    }
}

#[test]
fn marker_fill_bytes_keep_the_height_in_the_frame_header() {
    // Section B.1.1.2 permits `FF` fill bytes before a marker.
    for position in [2, 8, 13, 26, 38] {
        for count in [1, 2, 255] {
            let original = image(0xc0);
            let mut page = original.to_vec();
            page.splice(position..position, std::iter::repeat_n(0xff, count));
            let mut expected = replaced(original, HEIGHT_OFFSET, &9856_u16.to_be_bytes()).to_vec();
            expected.splice(position..position, std::iter::repeat_n(0xff, count));
            assert_eq!(vens_core::jpeg::finish_page(&mut page, 9856), Ok(()));
            assert_eq!(page, expected);
        }
    }
}

#[test]
fn an_empty_comment_leaves_the_frame_header_readable() {
    let mut bytes = [0xFF, 0xD8, 0xFF, 0xFE, 0, 2].to_vec();
    bytes.extend(image(0xC0).into_iter().skip(2));
    assert_eq!(set_height(&mut bytes, 9856), Ok(()));
    assert_eq!(
        frame_size(&bytes),
        Ok(FrameSize {
            height: 9856,
            width: 2592
        })
    );
}

#[test]
fn a_short_frame_must_not_overwrite_the_following_segment() {
    let original = replaced(image(0xC0), 15, &[0, 3, 8, 0xFF, 0xDA]);
    let mut bytes = original;
    let error = Err(JpegError::InvalidSegment { offset: 13 });
    assert_eq!(set_height(&mut bytes, 9856), error);
    assert_eq!(bytes, original);
    assert_eq!(frame_size(&bytes).map(drop), error);
    assert_eq!(components(&bytes).map(drop), error);
}

#[test]
fn every_frame_marker_requires_room_for_the_first_component() {
    let error = Err(JpegError::InvalidSegment { offset: 13 });
    for marker in 0xC0..=0xC2 {
        let frame = image(marker);
        for length in 0..11 {
            let original = replaced(frame, 15, &[0, length]);
            let mut bytes = original;
            assert_eq!(frame_size(&bytes).map(drop), error);
            assert_eq!(components(&bytes).map(drop), error);
            assert_eq!(set_height(&mut bytes, 9856), error);
            assert_eq!(bytes, original);
        }
        assert_eq!(components(&frame), Ok(1));
    }
}

#[test]
fn scanner_output_must_use_eight_bit_baseline_coding() {
    // Table B.2 of `ITU-T T.81` limits the baseline process to eight bits per sample.
    for (offset, byte) in [(14, 0xc1), (14, 0xc2), (17, 12), (17, 0)] {
        let original = replaced(image(0xc0), offset, &[byte]);
        let mut bytes = original;
        assert!(vens_core::jpeg::finish_page(&mut bytes, 9856).is_err());
        assert_eq!(bytes, original);
    }
}

#[test]
fn a_scan_must_select_the_declared_component_and_baseline_tables() {
    // Tables B.2 and B.3 of `ITU-T T.81` constrain the frame and scan fields.
    for (offset, value) in [
        (23, 2),
        (24, 0),
        (24, 0x01),
        (24, 0x10),
        (24, 0x50),
        (24, 0x51),
        (24, 0x15),
        (25, 4),
        (29, 7),
        (29, 9),
        (30, 0),
        (30, 2),
        (30, 5),
        (31, 2),
        (32, 2),
        (32, 0x20),
        (33, 1),
        (34, 62),
        (35, 1),
    ] {
        let original = replaced(image(0xc0), offset, &[value]);
        let mut bytes = original;
        assert!(
            vens_core::jpeg::finish_page(&mut bytes, 9856).is_err(),
            "invalid field at {offset}"
        );
        assert_eq!(bytes, original);
    }
}

fn three_components() -> Vec<u8> {
    let base = replaced(image(0xc0), COMPONENTS, &[3]);
    let mut bytes = replaced(base, 15, &[0, 17]).to_vec();
    bytes.splice(28..33, [0, 12, 3, 1, 0, 2, 0, 3, 0]);
    bytes.splice(26..26, [2, 0x11, 0, 3, 0x11, 0]);
    bytes
}

#[test]
fn each_component_must_appear_once_in_frame_order_within_a_scan() {
    for (offset, selectors) in [
        (26, &[1][..]),
        (37, &[2, 0, 1]),
        (37, &[1, 0, 1]),
        (37, &[1, 0, 4]),
    ] {
        let mut original = three_components();
        for (byte, replacement) in original.iter_mut().skip(offset).zip(selectors) {
            *byte = *replacement;
        }
        let mut bytes = original.clone();
        assert!(
            vens_core::jpeg::finish_page(&mut bytes, 9856).is_err(),
            "selector at {offset}"
        );
        assert_eq!(bytes, original);
    }
}

#[test]
fn separate_scans_must_cover_each_component_once() {
    let mut prefix = three_components();
    prefix.truncate(32);
    for (ids, valid) in [([1, 2, 3], true), ([3, 1, 2], true), ([1, 2, 2], false)] {
        let mut page = prefix.clone();
        for id in ids {
            page.extend_from_slice(&[0xff, 0xda, 0, 8, 1, id, 0, 0, 63, 0, 1]);
        }
        page.extend_from_slice(&[0xff, 0xd9]);
        assert_eq!(vens_core::jpeg::finish_page(&mut page, 9856).is_ok(), valid);
    }
}

#[test]
fn an_interleaved_scan_has_at_most_ten_units_per_group() {
    for (sampling, valid) in [(0x42, true), (0x33, false), (0x44, false)] {
        let mut page = three_components();
        page.splice(24..25, [sampling]);
        let original = page.clone();
        assert_eq!(vens_core::jpeg::finish_page(&mut page, 9856).is_ok(), valid);
        if !valid {
            assert_eq!(page, original);
        }
    }

    // Section A.2.2 uses one unit regardless of the factors for a single component.
    let mut gray = replaced(image(0xc0), 24, &[0x44, 3]);
    gray = replaced(gray, 32, &[0x11]);
    assert_eq!(vens_core::jpeg::finish_page(&mut gray, 9856), Ok(()));
}

#[test]
fn component_numbers_are_labels_instead_of_positions() {
    let mut page = three_components();
    page.splice(23..24, [255]);
    page.splice(26..27, [0]);
    page.splice(37..40, [255, 0x10, 0]);
    assert_eq!(vens_core::jpeg::finish_page(&mut page, 9856), Ok(()));
}

#[test]
fn a_scanned_page_needs_space_for_every_component_in_its_frame() {
    let gray = image(0xC0);
    let original = replaced(gray, COMPONENTS, &[3]);
    let mut short = original;
    assert_eq!(
        vens_core::jpeg::finish_page(&mut short, 9856),
        Err(JpegError::InvalidSegment { offset: 13 })
    );
    assert_eq!(short, original);
    let mut color = three_components();
    assert_eq!(vens_core::jpeg::finish_page(&mut color, 9856), Ok(()));
    assert_eq!(components(&color), Ok(3));
}

#[test]
fn published_images_need_nonzero_dimensions() {
    for (width, height) in [(0_u16, 1), (1, 0)] {
        let original = replaced(image(0xC0), 20, &width.to_be_bytes());
        let mut bytes = original;
        assert_eq!(
            vens_core::jpeg::finish_page(&mut bytes, height),
            Err(JpegError::InvalidSegment { offset: 13 })
        );
        assert_eq!(bytes, original);
    }
}

#[test]
fn the_shortest_page_needs_28_bytes_before_marker_validation() {
    // Four markers, a frame of length 11, a scan header of length 8, and one coded byte.
    let mut page = [
        0xff, 0xd8, 0xff, 0xc0, 0, 11, 8, 0, 1, 0, 1, 1, 1, 0x11, 0, 0xff, 0xda, 0, 8, 1, 1, 0, 0,
        63, 0, 0x2b, 0xff, 0xd9,
    ];
    assert_eq!(vens_core::jpeg::finish_page(&mut page, 1), Ok(()));
    // Even an early end marker can't describe a full frame in fewer bytes.
    let [_, _, _, marker, ..] = &mut page;
    *marker = 0xd9;
    for length in 2..28 {
        let mut bytes = page.into_iter().take(length).collect::<Vec<_>>();
        let before = bytes.clone();
        assert_eq!(
            vens_core::jpeg::finish_page(&mut bytes, 1),
            Err(JpegError::Truncated),
            "length {length}"
        );
        assert_eq!(bytes, before);
    }
}

#[test]
fn a_frame_and_end_marker_alone_cannot_publish_an_empty_scan() {
    // Section B.2.1 of `ITU-T T.81` requires a scan header and coded data in every frame.
    for suffix in [
        &[0xff, 0xd9][..],
        &[0xff, 0xda, 0, 2, 0x12, 0xff, 0xd9],
        &[0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0, 0xff, 0xd9],
        &[0xff, 0xfe, 0, 6, 0xff, 0xda, 0xff, 0xd9, 0xff, 0xd9],
    ] {
        let mut original = image(0xc0).into_iter().take(26).collect::<Vec<_>>();
        original.extend_from_slice(suffix);
        let mut bytes = original.clone();
        assert!(
            vens_core::jpeg::finish_page(&mut bytes, 9856).is_err(),
            "{suffix:?}"
        );
        assert_eq!(bytes, original);
    }
}

#[test]
fn the_end_of_one_scan_cannot_hide_another_image() {
    let gray = image(0xc0);
    for rest in [gray.as_slice(), &[1, 0xff, 0xd9], &[0, 1]] {
        let mut original = gray.to_vec();
        original.extend_from_slice(rest);
        let mut bytes = original.clone();
        assert!(vens_core::jpeg::finish_page(&mut bytes, 9856).is_err());
        assert_eq!(bytes, original);
    }
}

#[test]
fn restart_markers_need_an_interval_and_a_counter_starting_at_zero() {
    // Sections B.2.1 and B.2.4.4 define the per-scan counter and the effect of zero intervals.
    let interval = [0xff, 0xdd, 0, 4, 0, 1];
    let disabled = [0xff, 0xdd, 0, 4, 0, 0];
    let mut wrap = [0x12].to_vec();
    for code in (0xd0..=0xd7).chain([0xd0]) {
        wrap.extend_from_slice(&[0xff, code, 0x34]);
    }
    for position in [2, 26] {
        let check = |settings: &[u8], data: &[u8], valid: bool| {
            let mut page = image(0xc0).to_vec();
            page.splice(36..38, data.iter().copied());
            page.splice(position..position, settings.iter().copied());
            let before = page.clone();
            let result = vens_core::jpeg::finish_page(&mut page, 9856);
            assert_eq!(result.is_ok(), valid, "{position} {settings:?} {data:?}");
            if valid {
                assert_eq!(frame_size(&page).map(|size| size.height), Ok(9856));
            } else {
                assert_eq!(page, before);
            }
        };
        check(&[], &wrap, false);
        check(&disabled, &wrap, false);
        check(&interval, &wrap, true);
        check(&[interval, disabled].concat(), &wrap, false);
        check(&[disabled, interval].concat(), &wrap, true);
        check(&[0xff, 0xdd, 0, 3, 1], &[0x12], false);
        check(&[0xff, 0xdd, 0, 5, 0, 1, 0], &[0x12], false);
        check(&[0xff, 0xdd, 0, 4, 1, 0], &wrap, true);
        check(&interval, &[0xff, 0xd0, 1], false);
        check(&interval, &[1, 0xff, 0xd0], false);
        check(&interval, &[1, 0xff, 0xd1, 2], false);
        check(&interval, &[1, 0xff, 0xd0, 2, 0xff, 0xd0, 3], false);
        check(&interval, &[1, 0xff, 0xd0, 0xff, 0xd1, 2], false);
        check(&interval, &[1, 0xff, 0xff, 0xd0, 2], true);
        check(&interval, &[1, 0xff, 0xff, 0, 2], false);
    }
}

#[test]
fn a_new_scan_resets_the_counter_and_keeps_the_interval() {
    for (next, valid) in [(0xd0, true), (0xd1, false)] {
        let mut page = three_components();
        page.truncate(32);
        page.extend_from_slice(&[0xff, 0xdd, 0, 4, 0, 1]);
        for (id, marker) in [(1, 0xd0), (2, next), (3, 0xd0)] {
            page.extend_from_slice(&[0xff, 0xda, 0, 8, 1, id, 0, 0, 63, 0, 1, 0xff, marker, 2]);
        }
        page.extend_from_slice(&[0xff, 0xd9]);
        assert_eq!(vens_core::jpeg::finish_page(&mut page, 9856).is_ok(), valid);
    }
}

#[test]
fn only_tables_and_metadata_can_precede_a_scan() {
    // Figure B.5 lists the segments that can occur between a frame and its first scan.
    for marker in 0..=u8::MAX {
        let mut page = image(0xc0).to_vec();
        page.splice(26..26, [0xff, marker, 0, 4, 0, 1]);
        let mut expected = page.clone();
        let allowed = matches!(marker, 0xc4 | 0xcc | 0xdb | 0xdd | 0xe0..=0xef | 0xfe);
        if allowed {
            expected.splice(18..20, 9856_u16.to_be_bytes());
        }
        assert_eq!(
            vens_core::jpeg::finish_page(&mut page, 9856).is_ok(),
            allowed,
            "{marker:#x}"
        );
        assert_eq!(page, expected);
    }
}

#[test]
fn tables_and_comments_need_a_following_scan() {
    // Figure B.2 ends a nonempty frame after the last scan.
    for marker in [0xc4, 0xcc, 0xdb, 0xdd, 0xe0, 0xef, 0xfe] {
        let segment = [0xff, marker, 0, 4, 0, 1];
        let mut page = image(0xc0).to_vec();
        page.splice(38..38, segment);
        let before = page.clone();
        assert!(
            vens_core::jpeg::finish_page(&mut page, 9856).is_err(),
            "{marker:#x}"
        );
        assert_eq!(page, before);

        let mut split = three_components();
        split.truncate(32);
        for id in 1..=3 {
            split.extend_from_slice(&segment);
            split.extend_from_slice(&[0xff, 0xda, 0, 8, 1, id, 0, 0, 63, 0, 1]);
        }
        split.extend_from_slice(&[0xff, 0xd9]);
        assert_eq!(vens_core::jpeg::finish_page(&mut split, 9856), Ok(()));
    }
}

#[test]
fn a_scan_can_follow_metadata_and_contain_escaped_marker_bytes() {
    let mut page = image(0xc0).to_vec();
    page.splice(36..38, [0xff, 0, 0xd9, 0xff, 0xd0, 0x12]);
    page.splice(
        26..26,
        [0xff, 0xfe, 0, 4, 0xff, 0xd9, 0xff, 0xdd, 0, 4, 0, 1],
    );
    page.extend_from_slice(&[0, 0]);
    let mut expected = page.clone();
    expected.splice(18..20, 9856_u16.to_be_bytes());
    assert_eq!(vens_core::jpeg::finish_page(&mut page, 9856), Ok(()));
    assert_eq!(page, expected);
}

#[test]
fn correcting_the_page_can_remove_filler_but_cannot_add_lines() {
    let mut page = image(0xC0);
    assert_eq!(vens_core::jpeg::finish_page(&mut page, 10576), Ok(()));
    for (padded, reported) in [(0_u16, 1), (10576, 10577), (1, u16::MAX)] {
        let original = replaced(image(0xC0), HEIGHT_OFFSET, &padded.to_be_bytes());
        let mut bytes = original;
        assert_eq!(
            vens_core::jpeg::finish_page(&mut bytes, reported),
            Err(JpegError::HeightExceedsFrame {
                reported,
                available: padded
            })
        );
        assert_eq!(bytes, original);
    }
}

#[test]
fn both_end_marker_bytes_must_match_before_the_height_changes() {
    for marker in [[0xFF, 0xD8], [0xFE, 0xD9]] {
        let original = replaced(image(0xC0), 38, &marker);
        let mut bytes = original;
        assert_eq!(
            vens_core::jpeg::finish_page(&mut bytes, 9856),
            Err(JpegError::Truncated)
        );
        assert_eq!(bytes, original);
    }
}
