//! Compare the rules with the redacted recordings without calling a production decoder.
extern crate std;

use core::str::Lines;
use std::{format, string::String, vec::Vec};

use super::requests::{Operation, decode};
use super::station::Station;
use super::{
    End, Feed, Finding, Height, Origin, Position, Read, Recovery, Registration, Reply, Sense,
    diagnose, dimensions, end, preflight, read, recover, registration, unique,
};

const EMPTY: &str = include_str!("../../../../../fixtures/emulator/traces/empty-chute.trace");
const ONE: &str = include_str!("../../../../../fixtures/emulator/traces/one-duplex-sheet.trace");
const THREE: &str =
    include_str!("../../../../../fixtures/emulator/traces/three-duplex-sheets.trace");

type Check<T> = Result<T, String>;

// The redactor fixes the network addresses, date, and port in all three captures.
const HOST: Station = Station {
    address: [192, 0, 2, 12],
    mac: [2, 0x76, 0x65, 0x6e, 0x73, 1],
};

#[track_caller]
fn compare<T: Copy + PartialEq + core::fmt::Debug>(actual: T, expected: T) -> Check<()> {
    if actual == expected {
        Ok(())
    } else {
        let location = core::panic::Location::caller();
        Err(format!("{location} expected {expected:?}, got {actual:?}"))
    }
}

struct Recording<'a> {
    events: Lines<'a>,
    reserved: bool,
}

struct Exchange {
    status: u32,
    data: Vec<u8>,
}

fn word(data: &[u8], offset: usize) -> Check<u32> {
    let bytes = data
        .get(offset..)
        .and_then(<[u8]>::first_chunk)
        .ok_or("missing word")?;
    Ok(u32::from_be_bytes(*bytes))
}

impl Recording<'_> {
    fn packet(&mut self, direction: &str) -> Check<Vec<u8>> {
        loop {
            let line = self.events.next().ok_or("missing packet")?;
            let (label, hex) = line.rsplit_once(' ').ok_or("missing payload")?;
            let bytes = Self::bytes(hex)?;
            if label == direction {
                return Ok(bytes);
            }
            match label {
                "discovery >" if self.reserved => {
                    compare(bytes.as_slice(), HOST.probe(true).as_slice())?;
                }
                "discovery <" if self.reserved => {
                    compare(bytes.len(), 12)?;
                    compare(bytes.get(..6), Some(b"VENS\x80\x01".as_slice()))?;
                }
                _ => return Err(format!("expected {direction}, got {label}")),
            }
        }
    }

    fn bytes(hex: &str) -> Check<Vec<u8>> {
        let (pairs, tail) = hex.as_bytes().as_chunks::<2>();
        if !tail.is_empty() {
            return Err("incomplete hex pair".into());
        }
        pairs
            .iter()
            .map(|pair| {
                if !pair.iter().all(u8::is_ascii_hexdigit) {
                    return Err(String::from("invalid hex pair"));
                }
                let digits = core::str::from_utf8(pair).map_err(|_| "non-ASCII digit")?;
                u8::from_str_radix(digits, 16).map_err(|_| String::from("invalid hex pair"))
            })
            .collect()
    }

    fn accepted(&mut self, direction: &str, length: usize) -> Check<()> {
        let bytes = self.packet(direction)?;
        compare(bytes.len(), length)?;
        compare(usize::try_from(word(&bytes, 0)?), Ok(length))?;
        compare(bytes.get(4..8), Some(b"VENS".as_slice()))?;
        compare(word(&bytes, 8)?, 0)?;
        if length == 16 && !self.reserved {
            compare(word(&bytes, 12)?, 0)?;
        }
        Ok(())
    }

    fn command(&mut self, expected: Operation) -> Check<Exchange> {
        let request = self.packet("command >")?;
        compare(HOST.sent_command(&request), true)?;
        let payload = if word(&request, 40)? == 0 {
            Vec::new()
        } else {
            self.packet("command >")?
        };
        compare(decode(&request, &payload), Some(expected))?;
        let header = self.packet("command <")?;
        compare(header.len(), 40)?;
        compare(header.get(4..8), Some(b"VENS".as_slice()))?;
        compare(word(&header, 8)?, 0)?;
        let count = word(&header, 0)?
            .checked_sub(40)
            .ok_or("short reply header")?;
        let data = if count == 0 {
            Vec::new()
        } else {
            self.packet("command <")?
        };
        compare(usize::try_from(count), Ok(data.len()))?;
        Ok(Exchange {
            status: word(&header, 12)?,
            data,
        })
    }

    fn good(&mut self, expected: Operation) -> Check<Exchange> {
        let exchange = self.command(expected)?;
        compare(exchange.status, 0)?;
        Ok(exchange)
    }

    fn paper(&mut self, expected: Feed) -> Check<[u8; 8]> {
        let status = self.good(Operation::Status)?;
        let [_, _, feed, chute, ..] = status.data.as_slice() else {
            return Err("missing sensors".into());
        };
        compare(
            unique(preflight(status.data.len(), *feed, *chute)),
            Ok(expected),
        )?;
        let id = *status
            .data
            .get(32..40)
            .and_then(<[u8]>::first_chunk)
            .ok_or("missing registration")?;
        match unique(registration(status.data.len(), id)) {
            Ok(Registration::Host(id)) => Ok(id),
            Ok(Registration::Missing) => Err(String::from("no registered host")),
            Ok(Registration::Short) | Err(_) => Err(String::from("incomplete registration")),
        }
    }

    fn diagnosis(&mut self, expected: Finding) -> Check<()> {
        let response = self.good(Operation::Sense)?;
        let [
            format,
            _,
            flags,
            _,
            _,
            _,
            _,
            count,
            _,
            _,
            _,
            _,
            code,
            qualifier,
            ..,
        ] = response.data.as_slice()
        else {
            return Err("missing sense fields".into());
        };
        let sense = Sense {
            length: response.data.len(),
            response: *format,
            additional: *count,
            flags: *flags,
            code: *code,
            qualifier: *qualifier,
        };
        compare(unique(diagnose(sense)), Ok(expected))?;
        Ok(())
    }

    fn side(&mut self, page: u8, temporary: u8, lines: u32) -> Check<()> {
        let back = page & 1 != 0;
        let position = Position {
            ordinal: u32::from(page / 2),
            back,
            sequence: 0,
        };
        compare(position.page(), page)?;
        let busy: u8 = if page == 0 { 14 } else { 0 };
        let final_read = busy.checked_add(temporary).ok_or("too many reads")?;
        for attempt in 0..=final_read {
            let image = self.command(Operation::Image { page, sequence: 0 })?;
            let [number, sequence, data @ ..] = image.data.as_slice() else {
                return Err("missing image prefix".into());
            };
            let reply = Reply {
                status: image.status,
                length: image.data.len(),
                page: *number,
                sequence: *sequence,
            };
            if attempt < busy {
                // The scanner sends 34 bytes even when it reports `BUSY`.
                compare(reply.length, 34)?;
                compare(unique(read(position, reply, attempt)), Ok(Read::Wait))?;
                continue;
            }
            compare(unique(read(position, reply, 0)), Ok(Read::Ask))?;
            let stored = attempt == final_read;
            compare(!data.is_empty(), stored)?;
            let (finding, action) = if stored {
                (Finding::Boundary, Recovery::Dimensions)
            } else {
                (Finding::Pending, Recovery::Retry)
            };
            self.diagnosis(finding)?;
            let origin = Origin::Image {
                back,
                sequence: 0,
                stored,
            };
            compare(
                unique(recover(origin, finding, attempt.saturating_sub(busy))),
                Ok(action),
            )?;
        }
        let size = self.good(Operation::Measure { page })?;
        let mut bytes = [0; 34];
        compare(size.data.len(), 32)?;
        bytes
            .get_mut(..32)
            .ok_or("short body")?
            .copy_from_slice(&size.data);
        compare(
            unique(dimensions(size.data.len(), &bytes)),
            Ok(Height::Lines(lines)),
        )?;
        Ok(())
    }
}

fn recorded_scan(source: &str, sheets: &[(u8, u32)]) -> Check<()> {
    let mut recording = Recording {
        events: source.lines(),
        reserved: false,
    };
    compare(
        recording.packet("discovery >")?.as_slice(),
        HOST.probe(false).as_slice(),
    )?;
    let scanner = recording.packet("discovery <")?;
    compare(scanner.len(), 144)?;
    compare(scanner.get(..4), Some(b"VENS".as_slice()))?;
    compare(scanner.get(6..8) == Some(&[255, 255]), false)?;
    compare(word(&scanner, 12)?, 0)?;
    compare(word(&scanner, 16)?, u32::from_be_bytes([192, 0, 2, 7]))?;
    compare(word(&scanner, 20)?, 53_218)?;
    compare(word(&scanner, 24)?, 53_219)?;
    recording.accepted("command <", 16)?;
    recording.accepted("control <", 16)?;
    let expected = if sheets.is_empty() {
        Feed::Empty
    } else {
        Feed::Chute
    };
    let registered = recording.paper(expected)?;
    let reserve = HOST.reserve(registered, 55_265, [7, 234, 1, 1, 0, 0, 0]);
    compare(
        recording.packet("control >")?.as_slice(),
        reserve.as_slice(),
    )?;
    recording.accepted("control <", 20)?;
    recording.reserved = true;
    for operation in [Operation::Cancel, Operation::PreRead, Operation::Parameters] {
        recording.good(operation)?;
    }
    recording.paper(expected)?;
    if !sheets.is_empty() {
        recording.good(Operation::Start)?;
        for (index, &(temporary, lines)) in sheets.iter().enumerate() {
            recording.good(Operation::Feed)?;
            let front = u8::try_from(index)
                .ok()
                .and_then(|sheet| sheet.checked_mul(2))
                .ok_or("too many sheets")?;
            recording.side(front, temporary, lines)?;
            recording.side(front | 1, 0, lines)?;
        }
        compare(recording.command(Operation::Feed)?.status, 2)?;
        recording.diagnosis(Finding::Empty)?;
        compare(
            unique(recover(Origin::Feed, Finding::Empty, 0)),
            Ok(Recovery::EndStack),
        )?;
        let done = recording.command(Operation::End)?;
        compare(unique(end(done.status, 0, false)), Ok(End::Complete))?;
    }
    compare(
        recording.packet("control >")?.as_slice(),
        HOST.release().as_slice(),
    )?;
    recording.accepted("control <", 16)?;
    compare(recording.events.next(), None)?;
    Ok(())
}

#[test]
fn the_empty_chute_never_starts_a_scan() {
    assert_eq!(recorded_scan(EMPTY, &[]), Ok(()));
}

#[test]
fn a_sign_is_not_a_hex_digit_in_a_recorded_greeting() {
    let signed = EMPTY.replacen("command < 00", "command < +0", 1);
    assert_ne!(signed, EMPTY);
    assert_eq!(
        recorded_scan(&signed, &[]),
        Err(String::from("invalid hex pair"))
    );
}

#[test]
fn the_initial_status_request_fixes_every_header_byte() {
    let header = EMPTY
        .lines()
        .find_map(|line| line.strip_prefix("command > "))
        .unwrap_or_default();
    assert_eq!(header.len(), 128);
    assert!(header.is_ascii());
    for (offset, digit) in header.char_indices() {
        let mut changed = String::from(header);
        changed.replace_range(offset..=offset, if digit == '0' { "1" } else { "0" });
        let altered = EMPTY.replacen(header, &changed, 1);
        assert!(recorded_scan(&altered, &[]).is_err(), "digit {offset}");
    }
}

#[test]
fn the_recorded_duplex_job_delivers_two_sides() {
    assert_eq!(recorded_scan(ONE, &[(1, 3648)]), Ok(()));
}

const STACK: &[(u8, u32)] = &[(1, 3648), (2, 3656), (1, 3648)];

#[test]
fn the_recorded_stack_retries_read_without_losing_the_next_sheet() {
    assert_eq!(recorded_scan(THREE, STACK), Ok(()));
}

fn assert_station_matches_registered_scan(capture: &str) {
    let line_break = if capture.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let early = capture.replacen(
        "command < 00000010",
        &format!("discovery < 56454e538001000000000000{line_break}command < 00000010"),
        1,
    );
    assert_ne!(early, capture);
    assert!(recorded_scan(&early, STACK).is_err());
    for (recorded, changed) in [
        ("00101e0000000000", "00101e0000000002"),
        ("c000020c0000d7e1", "c000020c0000d7e0"),
        (
            "07ea0101000000000123456789abcdef",
            "07ea0101000000008123456789abcdef",
        ),
        (
            "07ea0101000000000123456789abcdef",
            "07ea0101000100000123456789abcdef",
        ),
        (
            "control > 0000008056454e5300000011000000000276656e730100000000000000000000",
            "control > 0000008056454e5300000011000000000276656e730100000000000100000000",
        ),
        (
            "00000001c000020c0276656e7301",
            "00000001c000020c0276656e7302",
        ),
        ("56454e538001000000000000", "56454e538000000000000000"),
        ("0276656e73010000c000020c", "0276656e73010000c000020d"),
        ("56454e5300000000c000020c", "56454e5300000001c000020c"),
        ("c00002070000cfe20000cfe3", "c00002070000cfe30000cfe2"),
    ] {
        let altered = capture.replacen(recorded, changed, 1);
        assert_ne!(altered, capture, "{recorded}");
        assert!(recorded_scan(&altered, STACK).is_err(), "{changed}");
    }
}

#[test]
fn the_station_must_match_the_registered_scan_and_release_normally() {
    assert_station_matches_registered_scan(THREE);
}

fn assert_previous_reservation_does_not_choose_registered_id(capture: &str) {
    let previous = capture.replacen("0123456789abcdef4558414d", "fedcba98765432104558414d", 1);
    assert_ne!(previous, capture);
    assert_eq!(recorded_scan(&previous, STACK), Ok(()));
    let status = capture.replacen(
        "command < 00000000000000000000000000000000800000000000000000000000000000000123456789abcdef0000000000000000",
        "command < 0000000000000000000000000000000080000000000000000000000000000000fedcba98765432100000000000000000",
        1,
    );
    assert_ne!(status, capture);
    assert!(recorded_scan(&status, STACK).is_err());
    let reserve = status.replacen(
        "07ea0101000000000123456789abcdef",
        "07ea010100000000fedcba9876543210",
        1,
    );
    assert_eq!(recorded_scan(&reserve, STACK), Ok(()));
    let absent = reserve.replace("fedcba9876543210", "ffffffffffffffff");
    assert!(recorded_scan(&absent, STACK).is_err());
}

#[test]
fn the_previous_reservation_does_not_choose_the_registered_id() {
    assert_previous_reservation_does_not_choose_registered_id(THREE);
}

#[test]
fn recorded_trace_mutations_are_independent_of_line_endings() {
    let crlf = THREE.lines().collect::<Vec<_>>().join("\r\n");
    assert_station_matches_registered_scan(&crlf);
    assert_previous_reservation_does_not_choose_registered_id(&crlf);
}

#[test]
fn top_chute_commands_cannot_use_another_profile_or_transfer_length() {
    // Section 8.2 distinguishes the front slot from the tested top chute settings.
    for (recorded, changed) in [
        ("000043500500", "000044100500"),
        ("000301018800c180", "000601010000c180"),
        ("012c012c0582", "025802580582"),
        ("0000a5430400", "0000a5400400"),
        ("0000000c00300000", "0000000c00003000"),
        ("030000001200", "030000001100"),
        ("d50000000808", "d50000000008"),
        ("d600000000000000", "d600000100000000"),
    ] {
        let altered = THREE.replacen(recorded, changed, 1);
        assert_ne!(altered, THREE);
        assert!(recorded_scan(&altered, STACK).is_err(), "{changed}");
    }
}

// Flip one bit at a time in every request and in the result and status words of TCP replies.
// For image replies with a prefix, try every other page and sequence byte, including on empty reads.
fn substitutions(capture: &str, sheets: &[(u8, u32)]) -> Check<(usize, usize, usize)> {
    recorded_scan(capture, sheets)?;
    let mut changed = String::from(capture);
    let (mut requests, mut statuses, mut identifiers) = (0_usize, 0_usize, 0_usize);
    let mut line_start = 0_usize;
    for (index, line) in capture.split_inclusive('\n').enumerate() {
        let (label, hex) = line.trim_end().rsplit_once(' ').ok_or("missing payload")?;
        let bytes = Recording::bytes(hex)?;
        let start = line_start.saturating_add(label.len()).saturating_add(1);
        let sent = label.ends_with('>');
        let status = match (label, bytes.len()) {
            ("command <", 40) => 8..16,
            ("command <", 16) | ("control <", 16 | 20) => 8..12,
            _ => 0..0,
        };
        let image =
            label == "command <" && matches!(bytes.as_slice(), [_, _] | [_, _, 0xff, 0xd8, ..]);
        for (offset, &byte) in bytes.iter().enumerate() {
            let from = start.saturating_add(offset.saturating_mul(2));
            let field = from..from.saturating_add(2);
            let mut reject = |other: u8| -> Check<()> {
                let original = capture.get(field.clone()).ok_or("missing byte")?;
                changed.replace_range(field.clone(), &format!("{other:02x}"));
                if recorded_scan(&changed, sheets).is_ok() {
                    let number = index.saturating_add(1);
                    return Err(format!(
                        "accepted {label} on line {number} at byte {offset} with {original} changed to {other:02x}"
                    ));
                }
                changed.replace_range(field.clone(), original);
                Ok(())
            };
            if sent || status.contains(&offset) {
                let counter = if sent { &mut requests } else { &mut statuses };
                for bit in 0..8 {
                    reject(byte ^ (1 << bit))?;
                    *counter = counter.saturating_add(1);
                }
            } else if image && offset < 2 {
                for other in u8::MIN..=u8::MAX {
                    if other != byte {
                        reject(other)?;
                        identifiers = identifiers.saturating_add(1);
                    }
                }
            }
        }
        line_start = line_start.saturating_add(line.len());
    }
    compare(changed.as_str(), capture)?;
    Ok((requests, statuses, identifiers))
}

#[test]
#[ignore = "Run all 66,214 substitutions in the local verification container."]
fn recorded_requests_status_words_and_image_ids_reject_substitutions() {
    assert_eq!(substitutions(EMPTY, &[]), Ok((5248, 448, 0)));
    assert_eq!(substitutions(ONE, &[(1, 3648)]), Ok((18_880, 2176, 1530)));
    assert_eq!(substitutions(THREE, STACK), Ok((29_376, 3456, 5100)));
}

#[test]
fn a_plausible_substitution_in_the_recording_breaks_the_agreement() {
    for (recorded, changed) in [
        ("0300ffd8", "0200ffd8"),
        ("0300ffd8", "0301ffd8"),
        ("f0006000", "f0006300"),
        ("0a2000000e400000012c", "0a2000000e460000012c"),
        ("800300000000", "801300000000"),
    ] {
        let altered = THREE.replacen(recorded, changed, 1);
        assert_ne!(altered, THREE);
        assert!(recorded_scan(&altered, STACK).is_err(), "{changed}");
    }
}
