//! The emulator replays scanner recordings to test command output, exit status, and saved files.
//! The busy, keepalive, and no-paper cases come from hardware recordings.
//! The occupied, unregistered, jam, refused release, and silent cases change recorded replies, because the scanner never showed them during the recordings.

use std::{
    env, fs,
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
    process,
};

use vens_cli::{
    command::{Exit, Output, run, scan_output},
    invocation::Invocation,
};
use vens_emulator::network::{Contact, FixtureNetwork};
use vens_net::{
    network::Connection,
    operation::{ScanRun, Scanned},
    trace::{self, Channel, Direction, Event},
};

const THREE_SHEETS: &str =
    include_str!("../../../fixtures/emulator/traces/three-duplex-sheets.trace");
const ONE_SHEET: &str = include_str!("../../../fixtures/emulator/traces/one-duplex-sheet.trace");
const EMPTY_CHUTE: &str = include_str!("../../../fixtures/emulator/traces/empty-chute.trace");
const STATUS_REPLY: usize = 6;
const RESERVE_REPLY: usize = 8;
const LAST_SENSE: usize = 158;
const RELEASE_REPLY: usize = 162;
const HOST_ID: usize = 0x20;
const RESULT: usize = 8;
const QUALIFIER: usize = 13;
const SUBFOLDER: &str = "20260101-000000";
const SCANNER: &str = "scanner: ScanSnap iX1300 (iX1300-EXAMPLE001)\naddress: 192.0.2.7\nports: command 53218, control 53219\ndevice status: 1\npassword: not set\n";

fn events(fixture: &str) -> Vec<Event> {
    trace::parse(fixture).unwrap_or_default()
}

fn changed(fixture: &str, index: usize, offset: usize, bytes: &[u8]) -> Vec<Event> {
    let mut events = events(fixture);
    if let Some(event) = events.get_mut(index) {
        event
            .bytes
            .iter_mut()
            .skip(offset)
            .zip(bytes)
            .for_each(|(slot, byte)| *slot = *byte);
    }
    events
}

fn invoke(events: Vec<Event>, invocation: Invocation) -> Option<Output> {
    FixtureNetwork::new(events).map(|network| run(network, invocation))
}

fn contacts(events: Vec<Event>, invocation: Invocation) -> Option<(Output, Vec<Contact>)> {
    FixtureNetwork::observed(events)
        .map(|(network, log)| (run(network, invocation), log.try_iter().collect()))
}

fn scanner(port: u16) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 7), port)
}

fn success(stdout: &str) -> Output {
    Output {
        stdout: stdout.to_owned(),
        stderr: String::new(),
        exit: Exit::Success,
    }
}

fn failure(stderr: &str) -> Output {
    Output {
        stdout: String::new(),
        stderr: stderr.to_owned(),
        exit: Exit::Failure,
    }
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = env::temp_dir().join(format!("vens-cli-{}-{name}", process::id()));
        let _ = fs::remove_dir_all(&path);
        let _ = fs::create_dir_all(&path);
        Self(path)
    }

    fn scan(&self) -> Invocation {
        Invocation::Scan {
            directory: self.0.clone(),
            target: Ipv4Addr::BROADCAST,
            trace: None,
        }
    }

    fn subfolder(&self) -> PathBuf {
        self.0.join(SUBFOLDER)
    }

    fn names(path: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(path).map_or_else(
            |_| Vec::new(),
            |entries| {
                entries
                    .filter_map(Result::ok)
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .collect()
            },
        );
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn images(folder: &Path, sheets: u32) -> String {
    let mut lines = String::new();
    for sheet in 1..=sheets {
        for side in ["front", "back"] {
            let path = folder.join(format!("sheet-{sheet:03}-{side}.jpg"));
            lines.push_str(&path.display().to_string());
            lines.push('\n');
        }
    }
    lines
}

#[test]
fn discover_reports_the_recorded_scanner() {
    assert_eq!(
        invoke(
            events(THREE_SHEETS),
            Invocation::Discover {
                target: Ipv4Addr::BROADCAST
            }
        ),
        Some(success(SCANNER))
    );
}

#[test]
fn discover_marks_a_busy_scanner_and_a_password() {
    const SEARCH_REPLY: usize = 1;
    let busy = changed(THREE_SHEETS, SEARCH_REPLY, 38, &[0x00, 0x02]);
    let protected = changed(THREE_SHEETS, SEARCH_REPLY, 12, &[0x00, 0x00, 0x00, 0x01]);
    let discover = |events| {
        invoke(
            events,
            Invocation::Discover {
                target: Ipv4Addr::BROADCAST,
            },
        )
        .map(|output| output.stdout)
    };
    assert_eq!(
        (discover(busy), discover(protected)),
        (
            Some(SCANNER.replace("device status: 1", "device status: 2 (busy)")),
            Some(SCANNER.replace(
                "password: not set",
                "password: required, which vens doesn't support yet"
            )),
        )
    );
}

#[test]
fn discover_probes_the_target_that_it_is_given() {
    let broadcast = contacts(
        events(THREE_SHEETS),
        Invocation::Discover {
            target: Ipv4Addr::BROADCAST,
        },
    )
    .map(|(_, contacts)| contacts);
    let unicast = contacts(
        events(THREE_SHEETS),
        Invocation::Discover {
            target: Ipv4Addr::new(192, 0, 2, 7),
        },
    )
    .map(|(_, contacts)| contacts);
    assert_eq!(
        (broadcast, unicast),
        (
            Some(
                [Contact::Datagram(SocketAddrV4::new(
                    Ipv4Addr::BROADCAST,
                    52217
                ))]
                .to_vec()
            ),
            Some([Contact::Datagram(scanner(52217))].to_vec()),
        )
    );
}

#[test]
fn status_reports_the_paper_path_and_the_registered_host() {
    let status = |events| {
        invoke(
            events,
            Invocation::Status {
                target: Ipv4Addr::BROADCAST,
            },
        )
    };
    assert_eq!(
        (
            status(events(THREE_SHEETS)),
            status(events(EMPTY_CHUTE)),
            status(changed(EMPTY_CHUTE, STATUS_REPLY, 2, &[0x80])),
            status(changed(EMPTY_CHUTE, STATUS_REPLY, HOST_ID, &[0xFF; 8])),
        ),
        (
            Some(success(&format!(
                "{SCANNER}paper: top chute\nregistered host: present\n"
            ))),
            Some(success(&format!(
                "{SCANNER}paper: none\nregistered host: present\n"
            ))),
            Some(success(&format!(
                "{SCANNER}paper: front slot\nregistered host: present\n"
            ))),
            Some(success(&format!(
                "{SCANNER}paper: none\nregistered host: absent\n"
            ))),
        )
    );
}

#[test]
fn status_opens_the_command_connection_alone() {
    assert_eq!(
        contacts(
            events(EMPTY_CHUTE),
            Invocation::Status {
                target: Ipv4Addr::BROADCAST
            }
        )
        .map(|(_, contacts)| contacts),
        Some(
            [
                Contact::Datagram(SocketAddrV4::new(Ipv4Addr::BROADCAST, 52217)),
                Contact::Connect(scanner(53218), Connection::Command),
            ]
            .to_vec()
        )
    );
}

#[test]
fn scan_writes_one_image_for_each_side_in_feed_order_into_a_new_subfolder() {
    let folder = Folder::new("three-sheets");
    let output = invoke(events(THREE_SHEETS), folder.scan());
    assert_eq!(
        (output, Folder::names(&folder.subfolder()).len()),
        (
            Some(success(&format!(
                "{}sheets: 3\nkeepalive replies: 3\n",
                images(&folder.subfolder(), 3)
            ))),
            6
        )
    );
}

#[test]
fn scan_searches_connects_and_keeps_the_reserve_alive_at_the_recorded_endpoints() {
    let folder = Folder::new("contacts");
    assert_eq!(
        contacts(events(THREE_SHEETS), folder.scan()).map(|(_, contacts)| contacts),
        Some(
            [
                Contact::Datagram(SocketAddrV4::new(Ipv4Addr::BROADCAST, 52217)),
                Contact::Connect(scanner(53218), Connection::Command),
                Contact::Connect(scanner(53219), Connection::Control),
                Contact::Datagram(scanner(52217)),
            ]
            .to_vec()
        )
    );
}

#[test]
fn a_second_scan_in_the_same_second_never_touches_the_first_one() {
    let folder = Folder::new("twice");
    let first = invoke(events(THREE_SHEETS), folder.scan()).map(|output| output.exit);
    let before = Folder::names(&folder.subfolder());
    let second = invoke(events(THREE_SHEETS), folder.scan());
    let expected_prefix = format!(
        "vens: the folder {} couldn't be created: ",
        folder.subfolder().display()
    );
    assert_eq!(
        (
            first,
            second.as_ref().map(|output| (
                output.stdout.clone(),
                output.stderr.starts_with(&expected_prefix),
                output.exit
            )),
            Folder::names(&folder.subfolder()) == before,
        ),
        (
            Some(Exit::Success),
            Some((String::new(), true, Exit::Failure)),
            true
        )
    );
}

#[test]
fn a_scan_folder_collision_does_not_leave_an_empty_trace() {
    let folder = Folder::new("trace-collision");
    let path = folder.0.join("unused.trace");
    assert!(fs::create_dir(folder.subfolder()).is_ok());
    let result = contacts(
        events(ONE_SHEET),
        Invocation::Scan {
            directory: folder.0.clone(),
            target: Ipv4Addr::BROADCAST,
            trace: Some(path),
        },
    );
    assert!(result.is_some_and(|(out, log)| {
        out.exit == Exit::Failure
            && log.is_empty()
            && out
                .stderr
                .contains("Wait one second and retry, or choose a different folder.")
    }));
    assert_eq!(Folder::names(&folder.0), [SUBFOLDER]);
}

#[test]
fn a_trace_keeps_every_frame_of_each_channel_in_order() {
    let folder = Folder::new("traced");
    let path = folder.0.join("raw.trace");
    let output = invoke(
        events(THREE_SHEETS),
        Invocation::Scan {
            directory: folder.0.clone(),
            target: Ipv4Addr::BROADCAST,
            trace: Some(path.clone()),
        },
    );
    let recorded = fs::read_to_string(&path)
        .ok()
        .and_then(|text| trace::parse(&text).ok())
        .unwrap_or_default();
    let channel = |events: &[Event], channel: Channel| -> Vec<(Direction, Vec<u8>)> {
        events
            .iter()
            .filter(|event| event.channel == channel)
            .map(|event| (event.direction, event.bytes.clone()))
            .collect()
    };
    let fixture = events(THREE_SHEETS);
    assert_eq!(
        (
            output.map(|output| output.exit),
            channel(&recorded, Channel::Discovery) == channel(&fixture, Channel::Discovery),
            channel(&recorded, Channel::Command) == channel(&fixture, Channel::Command),
            channel(&recorded, Channel::Control) == channel(&fixture, Channel::Control),
        ),
        (Some(Exit::Success), true, true, true)
    );
}

#[cfg(unix)]
#[test]
fn only_the_invoking_user_can_read_the_raw_trace() {
    use std::os::unix::fs::PermissionsExt;

    let folder = Folder::new("private-trace");
    let path = folder.0.join("raw.trace");
    let output = invoke(
        events(ONE_SHEET),
        Invocation::Scan {
            directory: folder.0.clone(),
            target: Ipv4Addr::BROADCAST,
            trace: Some(path.clone()),
        },
    );
    assert_eq!(output.map(|out| out.exit), Some(Exit::Success));
    let mode = fs::metadata(path).map(|info| info.permissions().mode() & 0o777);
    assert_eq!(mode.ok(), Some(0o600));
}

#[test]
fn an_existing_trace_stays_intact_without_contacting_the_scanner() {
    let folder = Folder::new("existing-trace");
    let path = folder.0.join("previous.trace");
    assert!(fs::write(&path, b"previous scan").is_ok());
    let result = contacts(
        events(ONE_SHEET),
        Invocation::Scan {
            directory: folder.0.clone(),
            target: Ipv4Addr::BROADCAST,
            trace: Some(path.clone()),
        },
    );
    let expected = failure(&format!(
        "vens: {} already exists.\nChoose a new file for --trace.\n",
        path.display()
    ));
    assert_eq!(result, Some((expected, Vec::new())));
    assert_eq!(
        fs::read(&path).ok().as_deref(),
        Some(b"previous scan".as_slice())
    );
    assert_eq!(Folder::names(&folder.0), ["previous.trace"]);
}

#[test]
fn a_trace_that_cannot_be_created_stops_the_scan_before_it_starts() {
    let folder = Folder::new("trace-missing");
    let path = folder.0.join("missing").join("raw.trace");
    let output = invoke(
        events(THREE_SHEETS),
        Invocation::Scan {
            directory: folder.0.clone(),
            target: Ipv4Addr::BROADCAST,
            trace: Some(path.clone()),
        },
    );
    let expected_prefix = format!("vens: the trace {} couldn't be created: ", path.display());
    assert_eq!(
        (
            output.map(|output| (output.stderr.starts_with(&expected_prefix), output.exit)),
            Folder::names(&folder.0),
        ),
        (Some((true, Exit::Failure)), Vec::new())
    );
}

#[test]
fn scan_of_an_empty_chute_says_so_and_leaves_no_folder() {
    let folder = Folder::new("empty-chute");
    assert_eq!(
        (
            invoke(events(EMPTY_CHUTE), folder.scan()),
            Folder::names(&folder.0)
        ),
        (
            Some(failure(
                "vens: no paper in the top chute; load the stack and scan again\n"
            )),
            Vec::new()
        )
    );
}

#[test]
fn a_trace_in_the_scan_folder_survives_cleanup_and_the_error_names_the_folder() {
    let folder = Folder::new("trace-in-scan-folder");
    let path = folder.subfolder().join("empty-chute.trace");
    let output = invoke(
        events(EMPTY_CHUTE),
        Invocation::Scan {
            directory: folder.0.clone(),
            target: Ipv4Addr::BROADCAST,
            trace: Some(path.clone()),
        },
    );
    let expected = format!(
        "vens: no paper in the top chute; load the stack and scan again\nvens: couldn't remove the scan folder {}: ",
        folder.subfolder().display()
    );
    assert!(fs::metadata(path).is_ok_and(|info| info.len() > 0));
    assert!(output.is_some_and(|out| {
        out.exit == Exit::Failure
            && out.stdout.is_empty()
            && out
                .stderr
                .strip_prefix(&expected)
                .is_some_and(|reason| !reason.trim().is_empty())
    }));
}

#[test]
fn a_scanner_held_by_another_computer_is_explained() {
    let folder = Folder::new("occupied");
    let occupied = changed(EMPTY_CHUTE, RESERVE_REPLY, RESULT, &(-4_i32).to_be_bytes());
    assert_eq!(
        invoke(occupied, folder.scan()),
        Some(failure(
            "vens: another computer holds the scanner; quit ScanSnap Home there, or close and open the scanner cover\n"
        ))
    );
}

#[test]
fn a_scanner_without_a_registered_host_is_explained() {
    let folder = Folder::new("unregistered");
    let unregistered = changed(EMPTY_CHUTE, STATUS_REPLY, HOST_ID, &[0xFF; 8]);
    assert_eq!(
        invoke(unregistered, folder.scan()),
        Some(failure(
            "vens: the scanner has no registered host; pair it once with ScanSnap Home\n"
        ))
    );
}

#[test]
fn a_repeated_front_identifier_preserves_only_the_first_three_sides() {
    let folder = Folder::new("repeated-front");
    let path = folder.subfolder();
    let result = vens_emulator::repeated_front().and_then(|frames| invoke(frames, folder.scan()));
    let names = [
        "sheet-001-front.jpg",
        "sheet-001-back.jpg",
        "sheet-002-front.jpg",
    ];
    let paths = names.map(|name| path.join(name));
    let expected = format!(
        "{}{}\n",
        images(&path, 1),
        path.join("sheet-002-front.jpg").display()
    );
    assert_eq!(
        result,
        Some(Output {
            stdout: expected,
            stderr: format!(
                "vens: expected image page ID 3, received 2.\nvens: saved images are in {}.\nOnly the front of sheet 2 was saved.\nReload sheet 2 and any sheets that follow it.\n",
                path.display()
            ),
            exit: Exit::Failure,
        })
    );
    assert_eq!(Folder::names(&path).len(), 3);
    for (file, tag) in paths.iter().zip(b"ABC") {
        assert_eq!(
            fs::read(file).ok().and_then(|image| image.get(6).copied()),
            Some(*tag)
        );
    }
}

#[test]
fn a_height_larger_than_the_received_back_leaves_the_front_intact() {
    let folder = Folder::new("excess-height");
    let fourth_size = 127;
    let events = changed(THREE_SHEETS, fourth_size, 12, &10577_u32.to_be_bytes());
    let path = folder.subfolder();
    assert_eq!(
        invoke(events, folder.scan()),
        Some(Output {
            stdout: format!(
                "{}{}\n",
                images(&path, 1),
                path.join("sheet-002-front.jpg").display()
            ),
            stderr: format!(
                "vens: an image couldn't be saved: the scanner reported 10577 lines for a JPEG with 3656 lines.\nvens: saved images are in {}.\nOnly the front of sheet 2 was saved.\nReload sheet 2 and any sheets that follow it.\n",
                path.display()
            ),
            exit: Exit::Failure,
        })
    );
    assert_eq!(Folder::names(&path).len(), 3);
}

#[test]
fn a_missing_end_marker_names_the_incomplete_image_and_the_sheet_to_reload() {
    let folder = Folder::new("incomplete-back");
    let result = vens_emulator::incomplete_back().and_then(|frames| invoke(frames, folder.scan()));
    let path = folder.subfolder();
    let last = path.join("sheet-002-front.jpg");
    assert_eq!(
        result,
        Some(Output {
            stdout: format!("{}{}\n", images(&path, 1), last.display()),
            stderr: format!(
                "vens: an image couldn't be saved: the scanner sent an incomplete JPEG.\nvens: saved images are in {}.\nOnly the front of sheet 2 was saved.\nReload sheet 2 and any sheets that follow it.\n",
                path.display()
            ),
            exit: Exit::Failure,
        })
    );
    assert_eq!(Folder::names(&path).len(), 3);
}

#[test]
fn a_jam_after_saved_images_lists_them_and_says_where_they_stay() {
    let folder = Folder::new("jam");
    let jammed = changed(THREE_SHEETS, LAST_SENSE, QUALIFIER, &[0x01]);
    assert_eq!(
        invoke(jammed, folder.scan()),
        Some(Output {
            stdout: images(&folder.subfolder(), 3),
            stderr: format!(
                "vens: paper jam.\nOpen the scanner and remove the jammed paper.\nvens: saved images are in {}.\nIf sheets remain, resume with sheet 4.\n",
                folder.subfolder().display()
            ),
            exit: Exit::Failure,
        })
    );
}

#[test]
fn a_possible_open_feeder_prompts_a_check_and_preserves_the_reported_code() {
    let folder = Folder::new("cover");
    let events = changed(THREE_SHEETS, LAST_SENSE, QUALIFIER, &[0x02]);
    assert_eq!(
        invoke(events, folder.scan()),
        Some(Output {
            stdout: images(&folder.subfolder(), 3),
            stderr: format!(
                "vens: the scanner reported condition 3/80/02.\nCheck that the top of the document feeder is closed.\nvens: saved images are in {}.\nIf sheets remain, resume with sheet 4.\n",
                folder.subfolder().display()
            ),
            exit: Exit::Failure,
        })
    );
}

#[test]
fn an_uncertain_feed_reports_the_code_instead_of_guessing_a_physical_sheet_number() {
    let folder = Folder::new("overlap");
    let events = changed(THREE_SHEETS, LAST_SENSE, QUALIFIER, &[0x07]);
    assert_eq!(
        invoke(events, folder.scan()),
        Some(Output {
            stdout: images(&folder.subfolder(), 3),
            stderr: format!(
                "vens: the scanner reported condition 3/80/07.\nCheck for overlapping sheets.\nFan the sheets before reloading them.\nvens: saved images are in {}.\nCompare the saved images with the originals.\nResume with the first missing or incomplete sheet.\n",
                folder.subfolder().display()
            ),
            exit: Exit::Failure,
        })
    );
}

#[test]
fn a_failed_release_after_a_complete_scan_needs_no_rescan() {
    let folder = Folder::new("release");
    let refused = changed(THREE_SHEETS, RELEASE_REPLY, RESULT, &(-1_i32).to_be_bytes());
    assert_eq!(
        invoke(refused, folder.scan()),
        Some(Output {
            stdout: images(&folder.subfolder(), 3),
            stderr: format!(
                "vens: 3 sheets scanned, but the scanner refused the release with result -1\nvens: all 6 images are in {}.\nNo rescan is needed.\n",
                folder.subfolder().display()
            ),
            exit: Exit::Failure,
        })
    );
    assert_eq!(Folder::names(&folder.subfolder()).len(), 6);
}

#[test]
fn a_release_error_cannot_hide_a_missing_pair_of_images() {
    use vens_net::{
        control::ControlError,
        operation::Failure,
        session::{JobFailure, SessionError},
    };

    let run: ScanRun<&str, _> = ScanRun {
        outcome: Err(Failure::Session(SessionError::Job(JobFailure::Release {
            summary: vens_core::job::Summary { sheets: 3 },
            failure: ControlError::Release(-1),
        }))),
        keepalive_failure: None,
    };
    let images = ["front1", "back1", "front2", "back2"].map(PathBuf::from);
    let output = scan_output(&run, &images, Path::new("scans"), None);
    assert_eq!(output.exit, Exit::Failure);
    assert!(output.stderr.contains("resume with sheet 3"));
    assert!(!output.stderr.contains("No rescan is needed"));
}

#[test]
fn a_trace_write_failure_needs_no_rescan_when_all_images_were_saved() {
    let run: ScanRun<&str, _> = ScanRun {
        outcome: Ok(Scanned {
            sheets: 1,
            keepalive_replies: 2,
        }),
        keepalive_failure: None,
    };
    let files = ["front.jpg", "back.jpg"].map(PathBuf::from);
    let report = |written: &[PathBuf]| {
        scan_output(
            &run,
            written,
            Path::new("scans"),
            Some((Path::new("scan.trace"), std::io::Error::other("disk full"))),
        )
    };
    assert_eq!(
        report(&files),
        Output {
            stdout: "front.jpg\nback.jpg\nsheets: 1\nkeepalive replies: 2\n".to_owned(),
            stderr: "vens: all 2 images are in scans.\nNo rescan is needed.\nvens: the trace scan.trace stopped early: disk full\n".to_owned(),
            exit: Exit::Failure,
        }
    );
    let partial = report(&[PathBuf::from("front.jpg")]);
    assert!(partial.stderr.contains("Reload sheet 1"));
    assert!(!partial.stderr.contains("No rescan is needed"));
}

#[test]
fn a_keepalive_failure_is_shown_and_never_stops_the_scan() {
    let folder = Folder::new("keepalive");
    assert_eq!(
        invoke(events(ONE_SHEET), folder.scan()),
        Some(Output {
            stdout: format!(
                "{}sheets: 1\nkeepalive replies: 0\n",
                images(&folder.subfolder(), 1)
            ),
            stderr: "vens: the keepalive failed: the recording has ended\n".to_owned(),
            exit: Exit::Success,
        })
    );
}

fn silent() -> Vec<Event> {
    let recorded = events(THREE_SHEETS);
    let mut discovery = recorded
        .iter()
        .filter(|event| event.channel == Channel::Discovery)
        .take(2);
    let probe = discovery.next().cloned();
    let reply = discovery.next().cloned();
    std::iter::repeat_n(probe, 21)
        .chain([reply])
        .flatten()
        .collect()
}

#[test]
fn no_reply_names_the_next_step_for_a_broadcast_and_for_an_address() {
    let discover = |target| invoke(silent(), Invocation::Discover { target });
    assert_eq!(
        (
            discover(Ipv4Addr::BROADCAST),
            discover(Ipv4Addr::new(192, 0, 2, 7)),
        ),
        (
            Some(failure(
                "vens: no scanner answered 20 search probes; check that the scanner is on and on this network, give its address with --address, and let vens receive replies through the firewall\n"
            )),
            Some(failure(
                "vens: no scanner answered 20 search probes at 192.0.2.7; check that the scanner is on and still has that address\n"
            )),
        )
    );
}

#[test]
fn a_scan_that_feeds_no_sheet_fails() {
    let run: ScanRun<String, _> = ScanRun {
        outcome: Ok(Scanned {
            sheets: 0,
            keepalive_replies: 1,
        }),
        keepalive_failure: None,
    };
    assert_eq!(
        scan_output(&run, &[], Path::new("scans"), None),
        failure("vens: the scanner fed no sheet; check that the stack sits in the top chute\n")
    );
}

fn job_message(error: vens_core::job::JobError) -> String {
    use vens_net::{
        operation::Failure,
        scan::ScanError,
        session::{JobFailure, SessionError},
    };

    vens_cli::report::failure(&Failure::<&str, &str>::Session(SessionError::Job(
        JobFailure::Scan {
            failure: ScanError::Job(error),
            release: Ok(()),
        },
    )))
}

#[test]
fn an_unusable_image_prefix_reports_what_the_scanner_sent() {
    use vens_core::{image::ChunkError, job::JobError};

    let errors = [
        ChunkError::SequenceMismatch {
            expected: 7,
            actual: 5,
        },
        ChunkError::Truncated {
            expected: 2,
            actual: 1,
        },
    ];
    assert_eq!(
        errors.map(|error| job_message(JobError::Chunk(error))),
        [
            "expected image sequence number 7, received 5.",
            "the image reply contained 1 of 2 prefix bytes.",
        ]
    );
}

#[test]
fn an_invalid_page_height_reports_the_full_supported_range() {
    use vens_core::job::JobError;

    assert_eq!(
        [0, 65_536].map(|lines| job_message(JobError::HeightOutOfRange { lines })),
        [
            "the scanner reported a page height of 0 lines.\nSupported heights range from 1 to 65535 lines.",
            "the scanner reported a page height of 65536 lines.\nSupported heights range from 1 to 65535 lines.",
        ]
    );
}
