//! The parser turns the arguments into one typed invocation or a usage error that names the problem.

use std::{ffi::OsString, net::Ipv4Addr, path::PathBuf};

use vens_cli::invocation::{Invocation, UsageError, parse};

fn arguments(values: &[&str]) -> impl Iterator<Item = OsString> {
    values.iter().map(OsString::from)
}

#[test]
fn discovery_and_status_search_by_broadcast_unless_an_address_is_given() {
    assert_eq!(
        (
            parse(arguments(&["discover"])),
            parse(arguments(&["status", "--address", "192.0.2.7"])),
        ),
        (
            Ok(Invocation::Discover {
                target: Ipv4Addr::BROADCAST
            }),
            Ok(Invocation::Status {
                target: Ipv4Addr::new(192, 0, 2, 7)
            }),
        )
    );
}

#[test]
fn scan_takes_a_directory_and_optional_address_and_trace() {
    assert_eq!(
        (
            parse(arguments(&["scan", "out"])),
            parse(arguments(&[
                "scan",
                "--trace",
                "raw.trace",
                "out",
                "--address",
                "192.0.2.7"
            ])),
        ),
        (
            Ok(Invocation::Scan {
                directory: PathBuf::from("out"),
                target: Ipv4Addr::BROADCAST,
                trace: None,
            }),
            Ok(Invocation::Scan {
                directory: PathBuf::from("out"),
                target: Ipv4Addr::new(192, 0, 2, 7),
                trace: Some(PathBuf::from("raw.trace")),
            }),
        )
    );
}

#[test]
fn help_is_an_invocation_of_its_own() {
    for help in ["help", "--help", "-h"] {
        assert_eq!(parse(arguments(&[help])), Ok(Invocation::Help), "{help}");
    }
}

#[test]
fn a_missing_or_unknown_subcommand_is_refused() {
    assert_eq!(
        (parse(arguments(&[])), parse(arguments(&["print"]))),
        (
            Err(UsageError::MissingSubcommand),
            Err(UsageError::UnknownSubcommand("print".to_owned()))
        )
    );
}

#[test]
fn scan_without_a_directory_is_refused() {
    assert_eq!(
        parse(arguments(&["scan", "--address", "192.0.2.7"])),
        Err(UsageError::MissingDirectory)
    );
}

#[test]
fn an_option_without_its_value_is_refused_by_name() {
    assert_eq!(
        (
            parse(arguments(&["discover", "--address"])),
            parse(arguments(&["scan", "out", "--trace"])),
        ),
        (
            Err(UsageError::MissingValue("--address")),
            Err(UsageError::MissingValue("--trace"))
        )
    );
}

#[test]
fn an_address_that_is_not_ipv4_is_refused_with_its_text() {
    assert_eq!(
        parse(arguments(&["status", "--address", "scanner.local"])),
        Err(UsageError::InvalidAddress("scanner.local".to_owned()))
    );
}

#[test]
fn an_unknown_option_or_an_extra_argument_is_refused() {
    assert_eq!(
        (
            parse(arguments(&["discover", "--verbose"])),
            parse(arguments(&["discover", "extra"])),
            parse(arguments(&["scan", "out", "more"])),
            parse(arguments(&["status", "--trace", "raw.trace"])),
        ),
        (
            Err(UsageError::UnknownOption("--verbose".to_owned())),
            Err(UsageError::Unexpected("extra".to_owned())),
            Err(UsageError::Unexpected("more".to_owned())),
            Err(UsageError::ForeignOption {
                option: "--trace",
                subcommand: "status"
            }),
        )
    );
}

#[test]
fn help_after_a_subcommand_shows_the_usage() {
    assert_eq!(
        (
            parse(arguments(&["scan", "--help"])),
            parse(arguments(&["status", "-h"])),
        ),
        (Ok(Invocation::Help), Ok(Invocation::Help))
    );
}

#[cfg(unix)]
#[test]
fn a_folder_or_trace_name_that_is_not_text_is_kept_as_it_is() {
    use std::os::unix::ffi::OsStringExt;
    let folder = OsString::from_vec(b"scans-\xFF".to_vec());
    let trace = OsString::from_vec(b"raw-\xFE.trace".to_vec());
    let invocation = parse(
        [
            OsString::from("scan"),
            folder.clone(),
            OsString::from("--trace"),
            trace.clone(),
        ]
        .into_iter(),
    );
    assert_eq!(
        invocation,
        Ok(Invocation::Scan {
            directory: PathBuf::from(folder),
            target: Ipv4Addr::BROADCAST,
            trace: Some(PathBuf::from(trace)),
        })
    );
}

#[cfg(unix)]
#[test]
fn a_subcommand_or_address_that_is_not_text_is_refused() {
    use std::os::unix::ffi::OsStringExt;
    let garbled = || OsString::from_vec(b"\xFF".to_vec());
    assert_eq!(
        (
            parse([garbled()].into_iter()),
            parse(
                [
                    OsString::from("discover"),
                    OsString::from("--address"),
                    garbled()
                ]
                .into_iter()
            ),
        ),
        (
            Err(UsageError::UnknownSubcommand("\u{FFFD}".to_owned())),
            Err(UsageError::InvalidAddress("\u{FFFD}".to_owned())),
        )
    );
}

#[test]
fn missing_values_cannot_turn_flags_into_paths_or_addresses() {
    assert_eq!(
        [
            parse(arguments(&[
                "scan",
                "out",
                "--trace",
                "--address",
                "192.0.2.7"
            ])),
            parse(arguments(&["scan", "out", "--trace", "-h"])),
            parse(arguments(&["scan", "out", "--trace", ""])),
            parse(arguments(&["scan", "out", "--address", "--trace", "file"])),
            parse(arguments(&["status", "--address", ""])),
        ],
        [
            Err(UsageError::MissingValue("--trace")),
            Err(UsageError::MissingValue("--trace")),
            Err(UsageError::MissingValue("--trace")),
            Err(UsageError::MissingValue("--address")),
            Err(UsageError::MissingValue("--address")),
        ]
    );
}

#[test]
fn an_empty_scan_folder_cannot_select_the_current_directory() {
    assert_eq!(
        parse(arguments(&["scan", ""])),
        Err(UsageError::MissingDirectory)
    );
}

#[test]
fn the_option_terminator_accepts_folder_names_that_look_like_flags() {
    assert_eq!(
        parse(arguments(&[
            "scan",
            "--address",
            "192.0.2.7",
            "--",
            "--help"
        ])),
        Ok(Invocation::Scan {
            directory: PathBuf::from("--help"),
            target: Ipv4Addr::new(192, 0, 2, 7),
            trace: None,
        })
    );
    assert_eq!(
        parse(arguments(&["scan", "--", "out", "--trace"])),
        Err(UsageError::Unexpected("--trace".to_owned()))
    );
}
