//! Compare the rules with the redacted recordings without calling a production decoder.
extern crate std;

use core::str::Lines;
use std::{format, string::String, vec::Vec};

use super::requests::{Operation, decode};
use super::{
    End, Feed, Finding, Height, Origin, Position, Read, Recovery, Reply, Sense, diagnose,
    dimensions, end, preflight, read, recover, unique,
};

const EMPTY: &str = include_str!("../../../../../fixtures/emulator/traces/empty-chute.trace");
const ONE: &str = include_str!("../../../../../fixtures/emulator/traces/one-duplex-sheet.trace");
const THREE: &str =
    include_str!("../../../../../fixtures/emulator/traces/three-duplex-sheets.trace");

type Check<T> = Result<T, String>;

#[track_caller]
fn compare<T: Copy + PartialEq + core::fmt::Debug>(actual: T, expected: T) -> Check<()> {
    if actual == expected {
        Ok(())
    } else {
        let location = core::panic::Location::caller();
        Err(format!("{location} expected {expected:?}, got {actual:?}"))
    }
}

struct Recording<'a>(Lines<'a>);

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
        let line = self
            .0
            .find(|line| direction.starts_with("discovery") || !line.starts_with("discovery "))
            .ok_or("missing packet")?;
        let (label, hex) = line.rsplit_once(' ').ok_or("missing payload")?;
        compare(label, direction)?;
        let (pairs, tail) = hex.as_bytes().as_chunks::<2>();
        if !tail.is_empty() {
            return Err("incomplete hex pair".into());
        }
        pairs
            .iter()
            .map(|pair| {
                let digits = core::str::from_utf8(pair).map_err(|_| "non-ASCII digit")?;
                u8::from_str_radix(digits, 16).map_err(|_| String::from("invalid hex pair"))
            })
            .collect()
    }

    fn frame(&mut self, direction: &str, length: usize, operation: u32) -> Check<()> {
        let bytes = self.packet(direction)?;
        compare(bytes.len(), length)?;
        compare(usize::try_from(word(&bytes, 0)?), Ok(length))?;
        compare(bytes.get(4..8), Some(b"VENS".as_slice()))?;
        compare(word(&bytes, 8)?, operation)?;
        if length == 16 {
            compare(word(&bytes, 12)?, 0)?;
        }
        Ok(())
    }

    fn command(&mut self, expected: Operation) -> Check<Exchange> {
        let request = self.packet("command >")?;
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

    fn paper(&mut self, expected: Feed) -> Check<()> {
        let status = self.good(Operation::Status)?;
        let [_, _, feed, chute, ..] = status.data.as_slice() else {
            return Err("missing sensors".into());
        };
        compare(
            unique(preflight(status.data.len(), *feed, *chute)),
            Ok(expected),
        )?;
        Ok(())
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
            sheets: u32::from(page / 2),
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
    let mut recording = Recording(source.lines());
    compare(recording.packet("discovery >")?.len(), 32)?;
    compare(recording.packet("discovery <")?.len(), 144)?;
    recording.frame("command <", 16, 0)?;
    recording.frame("control <", 16, 0)?;
    let expected = if sheets.is_empty() {
        Feed::Empty
    } else {
        Feed::Chute
    };
    recording.paper(expected)?;
    recording.frame("control >", 128, 0x11)?;
    recording.frame("control <", 20, 0)?;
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
    recording.frame("control >", 32, 0x12)?;
    recording.frame("control <", 16, 0)?;
    compare(recording.0.next(), None)?;
    Ok(())
}

#[test]
fn the_empty_chute_never_starts_a_scan() {
    assert_eq!(recorded_scan(EMPTY, &[]), Ok(()));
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
