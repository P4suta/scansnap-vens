use vens_core::scan::Side;
use vens_daemon::capture::{CaptureError, Pdf};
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

fn capture_in(events: Vec<trace::Event>, folder: &std::path::Path) -> Option<Vec<String>> {
    let mut network = FixtureNetwork::new(events)?;
    let mut connected = operation::open(&mut network, std::net::Ipv4Addr::BROADCAST).ok()?;
    let prepared = connected.prepare().ok()?;
    let reserved = connected.reserve(prepared).ok()?;
    let (send, receive) = std::sync::mpsc::channel();
    vens_daemon::button::save(reserved, folder, &|line| {
        assert!(send.send(line.to_owned()).is_ok());
    });
    Some(receive.try_iter().collect())
}

fn button_capture(events: Vec<trace::Event>) -> Option<(Vec<String>, usize)> {
    let folder = tempfile::tempdir().ok()?;
    Some((
        capture_in(events, folder.path())?,
        std::fs::read_dir(folder.path()).ok()?.count(),
    ))
}

#[test]
fn a_missing_destination_after_feeding_explains_how_to_retry() {
    let result = (|| {
        let root = tempfile::tempdir().ok()?;
        let folder = root.path().join("missing");
        let messages = capture_in(vens_emulator::marked_stack()?, &folder)?;
        let log = messages.join("\n");
        Some(
            !folder.exists()
                && log.contains(&folder.display().to_string())
                && log.contains("Check the destination folder and available disk space.")
                && log.contains("Rescan from the first sheet.")
                && !messages.iter().any(|line| line.starts_with("saved ")),
        )
    })();
    assert_eq!(result, Some(true));
}

#[test]
fn a_misnumbered_back_leaves_no_partial_button_document() {
    for refused in [false, true] {
        let result = vens_emulator::repeated_front().and_then(if refused {
            refuse_release
        } else {
            button_capture
        });
        assert!(result.is_some_and(|(messages, count)| {
            let log = messages.join("\n");
            assert_eq!(count, 0);
            assert!(
                log.contains("expected image page ID 3, received 2."),
                "{log}"
            );
            assert!(!log.contains("PageMismatch"), "{log}");
            assert_eq!(
                log.contains("release after the button scan failed"),
                refused,
                "{log}"
            );
            assert_eq!(log.contains("result -1"), refused, "{log}");
            log.ends_with("No PDF was saved.\nRescan from the first sheet.")
        }));
    }
}

#[test]
fn an_unfinished_second_back_leaves_no_button_pdf() {
    let result = vens_emulator::incomplete_back().and_then(button_capture);
    assert!(result.is_some_and(|(messages, count)| {
        count == 0
            && messages
                .iter()
                .any(|line| line.contains("the scanner sent an incomplete JPEG."))
            && !messages.iter().any(|line| line.contains("Truncated"))
            && !messages.iter().any(|line| line.starts_with("saved "))
    }));
}

fn interrupted_feed(qualifier: u8) -> Option<(Vec<String>, usize)> {
    let mut events = vens_emulator::marked_stack()?;
    let sense = events.iter_mut().rfind(|event| {
        event.channel == trace::Channel::Command
            && event.direction == trace::Direction::Received
            && event.bytes.get(12..14) == Some(&[0x80, 0x03])
    })?;
    *sense.bytes.get_mut(13)? = qualifier;
    button_capture(events)
}

#[test]
fn a_button_feed_error_explains_how_to_prepare_the_stack_for_a_retry() {
    for (qualifier, detail, advice) in [
        (
            1,
            "3/80/01",
            "Open the top of the feeder and gently remove the jammed paper.",
        ),
        (
            2,
            "3/80/02",
            "Check that the top of the document feeder is closed.",
        ),
        (
            7,
            "3/80/07",
            "Check for overlapping sheets.\nFan the sheets before reloading them.",
        ),
    ] {
        let result = interrupted_feed(qualifier);
        assert!(result.is_some_and(|(messages, count)| {
            let log = messages.join("\n");
            assert_eq!(count, 0);
            assert!(log.contains(detail), "{log}");
            assert!(log.contains(advice), "{log}");
            assert!(!log.contains("Job(Condition("), "{log}");
            log.contains("No PDF was saved.") && log.contains("Rescan from the first sheet.")
        }));
    }
}

#[test]
fn a_failed_button_scan_says_to_start_over_without_a_partial_pdf() {
    for events in [
        vens_emulator::repeated_front(),
        vens_emulator::incomplete_back(),
    ] {
        let result = events.and_then(button_capture);
        assert!(result.is_some_and(|(messages, count)| {
            count == 0
                && messages.iter().any(|line| {
                    line.contains("No PDF was saved.")
                        && line.contains("Rescan from the first sheet.")
                })
        }));
    }
    let complete = vens_emulator::marked_stack().and_then(button_capture);
    assert!(complete.is_some_and(|(messages, count)| {
        count == 1 && !messages.iter().any(|line| line.contains("Rescan"))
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
    0xFF, 0xD8, 0xFF, 0xC0, 0, 11, 8, 0x29, 0x50, 0x01, 0x2C, 1, 1, 0x11, 0, 0xFF, 0xDA, 0, 8, 1,
    1, 0, 0, 63, 0, 0, 0xFF, 0xD9,
];

fn full_document() -> Pdf {
    let mut pdf = Pdf::default();
    for sheet in 0..128 {
        for side in [Side::Front, Side::Back] {
            assert_eq!(pdf.append(sheet, side, FRAME), Ok(()));
            assert_eq!(pdf.finish(sheet, side, 600), Ok(()));
        }
    }
    pdf
}

#[test]
fn the_last_sheet_at_capacity_links_two_distinct_images_and_content_streams() {
    let result = (|| {
        let folder = tempfile::tempdir().ok()?;
        let bytes = std::fs::read(full_document().publish(folder.path()).ok()?).ok()?;
        let pdf = String::from_utf8_lossy(&bytes);
        let tree = object(&pdf, 2)?;
        Some(
            tree.contains("/Count 256")
                && tree.contains("765 0 R 768 0 R]")
                && object(&pdf, 765)?.contains("/Scan 766 0 R")
                && object(&pdf, 765)?.contains("/Contents 767 0 R")
                && object(&pdf, 768)?.contains("/Scan 769 0 R")
                && object(&pdf, 768)?.contains("/Contents 770 0 R")
                && object(&pdf, 769)?.contains("/BitsPerComponent 8")
                && object(&pdf, 770)?.contains("/Scan Do"),
        )
    })();
    assert_eq!(result, Some(true));
}

#[test]
fn an_empty_side_beyond_the_page_limit_still_reports_the_limit() {
    let mut pdf = full_document();
    assert_eq!(pdf.finish(128, Side::Front, 600), Err(CaptureError::Limit));
}

#[test]
fn the_first_chunk_beyond_the_page_limit_stops_capture() {
    let mut pdf = full_document();
    assert_eq!(
        pdf.append(128, Side::Front, FRAME),
        Err(CaptureError::Limit)
    );
    assert_eq!(pdf.finish(128, Side::Front, 600), Err(CaptureError::Limit));
    let published = tempfile::tempdir().ok().and_then(|folder| {
        let error = pdf.publish(folder.path()).err()?;
        Some((error.kind(), std::fs::read_dir(folder.path()).ok()?.count()))
    });
    assert_eq!(published, Some((std::io::ErrorKind::InvalidData, 0)));
}

// Repeat the third recorded sheet with the page identifiers for each extra sheet.
fn long_stack(sheets: u8) -> Option<Vec<trace::Event>> {
    let events = vens_emulator::marked_stack()?;
    let mut feeds = events.iter().enumerate().filter(|(_, event)| {
        event.channel == trace::Channel::Command
            && event.direction == trace::Direction::Sent
            && event.bytes.get(48) == Some(&0xe0)
    });
    let (third, _) = feeds.nth(2)?;
    let (empty, _) = feeds.next()?;
    let template = events.get(third..empty)?;
    let mut stack = events.get(..third)?.to_vec();
    for sheet in 2..sheets {
        for mut event in template.iter().cloned() {
            let identifier = match event.direction {
                trace::Direction::Sent if event.bytes.get(48) == Some(&0x28) => {
                    event.bytes.get_mut(58)
                }
                trace::Direction::Received if matches!(event.bytes.as_slice(), [4 | 5, 0, ..]) => {
                    event.bytes.first_mut()
                }
                trace::Direction::Sent | trace::Direction::Received => None,
            };
            if let Some(id) = identifier {
                *id = sheet.wrapping_mul(2) | (*id & 1);
            }
            stack.push(event);
        }
    }
    stack.extend_from_slice(events.get(empty..)?);
    Some(stack)
}

fn over_limit_stack() -> Option<Vec<trace::Event>> {
    let mut events = long_stack(129)?;
    let mut commands = events.iter().enumerate().filter(|(_, event)| {
        event.channel == trace::Channel::Command && event.direction == trace::Direction::Sent
    });
    let (measurement, _) = commands
        .by_ref()
        .filter(|(_, event)| event.bytes.get(48..51) == Some(&[0x28, 0, 0x80]))
        .nth(256)?;
    let (end, _) = commands.find(|(_, event)| event.bytes.get(48) == Some(&0xd6))?;
    events.drain(measurement..end);
    Some(events)
}

#[test]
fn the_first_side_over_the_limit_gets_a_diagnosis_and_no_measurement() {
    use vens_core::{Ipv4Address, MacAddress, Port, control::LocalTime};
    use vens_emulator::{
        redact::{HOST_ADDRESS, HOST_MAC, TRIGGER_PORT},
        replay::Replay,
        session::Pauses,
    };
    use vens_net::{
        channel::CommandChannel,
        control::ControlChannel,
        keepalive::Idle,
        scan::ScanError,
        session::{Host, JobFailure, SessionError, scan_once},
    };

    let observed = (|| {
        let events = over_limit_stack()?;
        let host = Host {
            mac: MacAddress::new(HOST_MAC),
            address: Ipv4Address::new(HOST_ADDRESS),
            trigger_port: Port::new(TRIGGER_PORT),
            time: LocalTime::new(2026, 1, 1, 0, 0, 0)?,
        };
        let mut command = CommandChannel::open(
            Replay::new(&events, trace::Channel::Command),
            host.mac,
            host.address,
        )
        .ok()?;
        let mut control =
            ControlChannel::open(Replay::new(&events, trace::Channel::Control)).ok()?;
        let outcome = scan_once(
            &mut command,
            &mut control,
            &mut Idle,
            host,
            &mut Pauses::default(),
            &mut Pdf::default(),
            &mut [0; 256],
        );
        Some((
            outcome,
            command.into_stream().finished(),
            control.into_stream().finished(),
        ))
    })();
    assert_eq!(
        observed,
        Some((
            Err(SessionError::Job(JobFailure::Scan {
                failure: ScanError::Sink(CaptureError::Limit),
                release: Ok(()),
            })),
            true,
            true
        ))
    );
}

#[test]
fn a_stack_over_the_capture_limit_needs_smaller_batches() {
    let exact = long_stack(128).and_then(button_capture);
    assert!(exact.is_some_and(|(_, count)| count == 1));
    let over = over_limit_stack().and_then(button_capture);
    assert!(over.is_some_and(|(lines, count)| {
        let message = lines.join("\n");
        assert_eq!(count, 0);
        assert!(message.contains("256 sides"), "{message}");
        assert!(message.contains("256 MiB"), "{message}");
        assert!(!message.contains("Sink("), "{message}");
        message.contains("Split the stack into smaller batches.")
    }));
}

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
    assert_eq!(pdf.finish(0, Side::Front, 0), Err(CaptureError::Dimensions));
}

#[test]
fn a_scan_without_any_finished_pages_leaves_no_file() {
    let result = tempfile::tempdir().ok().and_then(|folder| {
        let error = Pdf::default().publish(folder.path()).err()?;
        Some((error.kind(), std::fs::read_dir(folder.path()).ok()?.count()))
    });
    assert_eq!(result, Some((std::io::ErrorKind::InvalidData, 0)));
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
fn a_back_without_image_bytes_prevents_publication_even_after_finish_fails() {
    let result = (|| {
        let mut pdf = Pdf::default();
        pdf.append(0, Side::Front, FRAME).ok()?;
        pdf.finish(0, Side::Front, 600).ok()?;
        let failed = pdf.finish(0, Side::Back, 600);
        assert!(failed.is_err());
        assert_eq!(pdf.append(0, Side::Back, FRAME), failed);
        assert_eq!(pdf.finish(0, Side::Back, 600), failed);
        let folder = tempfile::tempdir().ok()?;
        let error = pdf.publish(folder.path()).err().map(|error| error.kind());
        Some((error, std::fs::read_dir(folder.path()).ok()?.count()))
    })();
    assert_eq!(result, Some((Some(std::io::ErrorKind::InvalidData), 0)));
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

fn empty_feed() -> Option<Vec<trace::Event>> {
    let mut events = vens_emulator::marked_stack()?;
    let next_sheet = |event: &trace::Event| {
        event.channel == trace::Channel::Command
            && event.direction == trace::Direction::Sent
            && event.bytes.get(48) == Some(&0xE0)
    };
    let first = events.iter().position(next_sheet)?;
    let empty = events.iter().rposition(next_sheet)?;
    events.drain(first..empty);
    Some(events)
}

#[test]
fn a_button_scan_with_no_sheet_reports_the_empty_feed() {
    let result = empty_feed().and_then(button_capture);
    assert!(result.is_some_and(|(messages, count)| {
        count == 0
            && messages
                .iter()
                .any(|line| line == "the scanner fed no sheet")
    }));
}

fn refuse_release(mut events: Vec<trace::Event>) -> Option<(Vec<String>, usize)> {
    events
        .last_mut()?
        .bytes
        .get_mut(8..12)?
        .copy_from_slice(&(-1_i32).to_be_bytes());
    button_capture(events)
}

#[test]
fn a_refused_release_after_an_empty_feed_does_not_blame_the_destination() {
    let result = empty_feed().and_then(refuse_release);
    assert!(result.is_some_and(|(messages, count)| {
        assert_eq!(count, 0);
        let log = messages.join("\n");
        assert!(
            log.contains("release after the button scan failed"),
            "{log}"
        );
        assert!(log.contains("the scanner fed no sheet"), "{log}");
        !log.contains("disk space")
    }));
}

#[test]
fn a_refused_release_preserves_the_complete_button_document() {
    let result = vens_emulator::marked_stack().and_then(refuse_release);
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
