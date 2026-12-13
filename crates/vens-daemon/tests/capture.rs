use vens_core::scan::Side;
use vens_daemon::capture::Pdf;
use vens_emulator::network::FixtureNetwork;
use vens_net::{host::DirectorySink, operation, scan::PageSink, trace};

fn object(pdf: &str, reference: u32) -> Option<&str> {
    let (_, start) = pdf.split_once(&format!("\n{reference} 0 obj\n"))?;
    start.split_once("\nendobj").map(|(object, _)| object)
}

fn after_bytes<'a>(bytes: &'a [u8], marker: &[u8]) -> Option<&'a [u8]> {
    let start = bytes
        .windows(marker.len())
        .position(|part| part == marker)?;
    bytes.get(start.saturating_add(marker.len())..)
}

fn button_capture(events: Vec<trace::Event>) -> Option<(Vec<String>, usize)> {
    let mut network = FixtureNetwork::new(events)?;
    let mut connected = operation::open(&mut network, std::net::Ipv4Addr::BROADCAST).ok()?;
    let prepared = connected.prepare().ok()?;
    let reserved = connected.reserve(prepared).ok()?;
    let folder = tempfile::tempdir().ok()?;
    let (send, receive) = std::sync::mpsc::channel();
    vens_daemon::button::save(reserved, folder.path(), &|line| {
        assert!(send.send(line.to_owned()).is_ok());
    });
    Some((
        receive.try_iter().collect(),
        std::fs::read_dir(folder.path()).ok()?.count(),
    ))
}

#[test]
fn a_misnumbered_back_leaves_no_partial_button_document() {
    let result = vens_emulator::repeated_front().and_then(button_capture);
    assert!(result.is_some_and(|(messages, count)| {
        count == 0
            && messages
                .iter()
                .any(|line| line.contains("PageMismatch") && line.contains("release: Ok"))
    }));
}

#[test]
fn a_two_mebibyte_image_fits_in_a_button_scan() {
    let mut pdf = Pdf::default();
    for _ in 0..512 {
        assert_eq!(pdf.append(0, Side::Front, &[0; 4096]), Ok(()));
    }
}

const FRAME: &[u8] = &[
    0xFF, 0xD8, 0xFF, 0xC0, 0, 11, 8, 0, 1, 0x01, 0x2C, 1, 1, 0x11, 0, 0xFF, 0xD9,
];

#[test]
fn a_scan_at_three_hundred_dots_per_inch_preserves_its_physical_size() {
    let result = (|| {
        let mut pdf = Pdf::default();
        pdf.append(0, Side::Front, FRAME).ok()?;
        pdf.finish(0, Side::Front, 600).ok()?;
        let folder = tempfile::tempdir().ok()?;
        let bytes = std::fs::read(pdf.publish(folder.path()).ok()?).ok()?;
        let objects = String::from_utf8_lossy(&bytes);
        Some((
            object(&objects, 3)?.contains("/MediaBox [0 0 72 144]"),
            object(&objects, 5)?.contains("72 0 0 144 0 0 cm"),
        ))
    })();
    assert_eq!(result, Some((true, true)));
}

#[test]
fn a_zero_height_cannot_create_a_document_page() {
    let mut pdf = Pdf::default();
    assert_eq!(pdf.append(0, Side::Front, FRAME), Ok(()));
    assert_eq!(
        pdf.finish(0, Side::Front, 0),
        Err(vens_daemon::capture::CaptureError::Dimensions)
    );
}

#[test]
fn a_complete_front_and_an_unfinished_back_cannot_be_published() {
    let result = (|| {
        let mut pdf = Pdf::default();
        pdf.append(0, Side::Front, FRAME).ok()?;
        pdf.finish(0, Side::Front, 600).ok()?;
        pdf.append(0, Side::Back, &[0xFF, 0xD8]).ok()?;
        let folder = tempfile::tempdir().ok()?;
        let failure = pdf.publish(folder.path()).err()?.kind();
        Some((failure, std::fs::read_dir(folder.path()).ok()?.count()))
    })();
    assert_eq!(result, Some((std::io::ErrorKind::InvalidData, 0)));
}

#[test]
fn the_button_publishes_one_document_after_a_complete_scan() {
    let result = vens_emulator::marked_stack().and_then(button_capture);
    assert!(result.is_some_and(|(messages, count)| {
        count == 1
            && messages
                .iter()
                .filter_map(|line| line.strip_prefix("saved "))
                .any(|path| {
                    std::path::Path::new(path)
                        .extension()
                        .is_some_and(|ext| ext == "pdf")
                })
    }));
}

#[test]
fn a_button_scan_with_no_sheet_reports_the_empty_feed() {
    let result = (|| {
        let mut events = vens_emulator::marked_stack()?;
        let next_sheet = |event: &trace::Event| {
            event.channel == trace::Channel::Command
                && event.direction == trace::Direction::Sent
                && event.bytes.get(48) == Some(&0xE0)
        };
        let first = events.iter().position(next_sheet)?;
        let empty = events.iter().rposition(next_sheet)?;
        events.drain(first..empty);
        button_capture(events)
    })();
    assert!(result.is_some_and(|(messages, count)| {
        count == 0
            && messages
                .iter()
                .any(|line| line == "the scanner fed no sheet")
    }));
}

#[test]
fn a_refused_release_preserves_the_complete_button_document() {
    let result = (|| {
        let mut events = vens_emulator::marked_stack()?;
        let release = events.last_mut()?;
        release
            .bytes
            .get_mut(8..12)?
            .copy_from_slice(&(-1_i32).to_be_bytes());
        button_capture(events)
    })();
    assert!(result.is_some_and(|(messages, count)| {
        count == 1
            && messages
                .iter()
                .any(|line| line.starts_with("release after the button scan failed"))
            && messages.iter().any(|line| line.starts_with("saved "))
    }));
}

#[test]
fn a_recorded_stack_publishes_one_pdf_with_six_embedded_jpegs() {
    let result = (|| {
        let output = tempfile::tempdir().ok()?;
        let frames = vens_emulator::marked_stack()?;
        let mut network = FixtureNetwork::new(frames.clone())?;
        let mut pdf = Pdf::default();
        operation::scan(&mut network, std::net::Ipv4Addr::BROADCAST, &mut pdf)
            .outcome
            .ok()?;
        let published = pdf.publish(output.path()).ok()?;
        let pdf = std::fs::read(published).ok()?;
        let entries = std::fs::read_dir(output.path()).ok()?.count();
        let images = pdf
            .windows(2)
            .filter(|bytes| *bytes == [0xFF, 0xD8])
            .count();
        let ends = pdf.strip_suffix(b"\n").unwrap_or(&pdf).ends_with(b"%%EOF");
        let objects = String::from_utf8_lossy(&pdf);
        let page_tree = object(&objects, 2)?;
        let ordered_pages = page_tree.contains("/Kids [3 0 R 6 0 R 9 0 R 12 0 R 15 0 R 18 0 R]")
            && page_tree.contains("/Count 6");
        let reference = tempfile::tempdir().ok()?;
        let mut fixture = FixtureNetwork::new(frames)?;
        let mut images_on_disk = DirectorySink::new(reference.path().to_path_buf());
        operation::scan(
            &mut fixture,
            std::net::Ipv4Addr::BROADCAST,
            &mut images_on_disk,
        )
        .outcome
        .ok()?;
        let names = [
            "sheet-001-front.jpg",
            "sheet-001-back.jpg",
            "sheet-002-front.jpg",
            "sheet-002-back.jpg",
            "sheet-003-front.jpg",
            "sheet-003-back.jpg",
        ];
        let linked_images = [3_u32, 6, 9, 12, 15, 18]
            .into_iter()
            .zip(names)
            .all(|(page, name)| {
                let image = page.saturating_add(1);
                let Ok(jpeg) = std::fs::read(reference.path().join(name)) else {
                    return false;
                };
                let header = format!("\n{image} 0 obj\n");
                let stream = after_bytes(&pdf, header.as_bytes())
                    .and_then(|bytes| after_bytes(bytes, b"\nstream\n"));
                object(&objects, page)
                    .is_some_and(|entry| entry.contains(&format!("/Scan {image} 0 R")))
                    && object(&objects, image)
                        .is_some_and(|entry| entry.contains("/Filter /DCTDecode"))
                    && stream
                        .and_then(|bytes| bytes.strip_prefix(jpeg.as_slice()))
                        .is_some_and(|rest| rest.starts_with(b"\nendstream"))
            });
        Some((
            entries,
            images,
            pdf.starts_with(b"%PDF-"),
            ends,
            ordered_pages,
            linked_images,
        ))
    })();
    assert_eq!(result, Some((1, 6, true, true, true, true)));
}
