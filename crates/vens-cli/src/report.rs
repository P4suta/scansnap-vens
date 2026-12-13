#[cfg(kani)]
mod proofs;

use std::{
    fmt::Display,
    net::Ipv4Addr,
    path::{Path, PathBuf},
};

use vens_core::{
    command::{ReplyHeaderError, ScsiStatus},
    control::{GreetingError, ReserveRefusal},
    discovery::{Availability, Password, SearchReply},
    image::ChunkError,
    job::{JobError, Pause},
    sense::Condition,
    status::PaperPath,
};
use vens_net::{
    channel::ChannelError,
    control::ControlError,
    network::Connection,
    operation::{Failure, OpenFailure, Scanned, State},
    scan::ScanError,
    session::{JobFailure, PrepareError, SessionError},
};

use crate::invocation::UsageError;

const USAGE: &str = "usage: vens <subcommand> [options]

  vens discover [--address <ipv4>]
      find the scanner and show its identity
  vens status [--address <ipv4>]
      show the identity, the paper path, and the registered host
  vens scan <folder> [--address <ipv4>] [--trace <file>]
      save both sides of each sheet in the top chute as separate JPEG files
  vens help, -h, --help
      show the command summary
  vens --version
      show the installed version

Run vens discover to find the scanner's IPv4 address.
Without --address, vens searches by broadcast.

Each scan creates a YYYYMMDD-HHMMSS subfolder and lists the saved files.
The first sheet produces sheet-001-front.jpg and sheet-001-back.jpg.
Use vens scan -- -scans for a folder named -scans.

--trace requires a new file and records image data and device identifiers.
Keep the trace private.
";

#[must_use]
pub const fn usage() -> &'static str {
    USAGE
}

#[must_use]
pub fn usage_error(error: &UsageError) -> String {
    match error {
        UsageError::MissingSubcommand => "a subcommand is missing".to_owned(),
        UsageError::UnknownSubcommand(name) => format!("unknown subcommand `{name}`"),
        UsageError::MissingDirectory => "scan needs a folder".to_owned(),
        UsageError::MissingValue(option) => format!("{option} needs a value"),
        UsageError::InvalidAddress(text) => format!("`{text}` is not an IPv4 address"),
        UsageError::UnknownOption(option) => format!("unknown option `{option}`"),
        UsageError::ForeignOption { option, subcommand } => {
            format!("{subcommand} doesn't take `{option}`")
        }
        UsageError::Unexpected(argument) => format!("unexpected argument `{argument}`"),
    }
}

fn text(field: Option<&str>) -> &str {
    field.unwrap_or("(not text)")
}

/// Shows the identity and the endpoints of a scanner from its search reply.
#[must_use]
pub fn found(reply: &SearchReply) -> String {
    let device_status = match reply.availability() {
        Availability::Ready => "0".to_owned(),
        Availability::Busy => "2 (busy)".to_owned(),
        Availability::Unrecognized(code) => code.to_string(),
    };
    let password = match reply.password() {
        Password::NotSet => "not set",
        Password::Required => "required, which vens doesn't support yet",
    };
    format!(
        "scanner: {} ({})\naddress: {}\nports: command {}, control {}\ndevice status: {device_status}\npassword: {password}\n",
        text(reply.product_name().as_str()),
        text(reply.device_name().as_str()),
        Ipv4Addr::from(reply.address().octets()),
        reply.command_port().number(),
        reply.control_port().number(),
    )
}

/// Adds the paper path and the registered host to the identity.
#[must_use]
pub fn state(state: &State) -> String {
    let paper = match state.status.paper() {
        PaperPath::TopChute => "top chute",
        PaperPath::FrontSlot => "front slot",
        PaperPath::Absent => "none",
    };
    let registered = if state.status.registered_host().is_some() {
        "present"
    } else {
        "absent"
    };
    format!(
        "{}paper: {paper}\nregistered host: {registered}\n",
        found(&state.reply)
    )
}

fn sheets(count: u32) -> String {
    if count == 1 {
        "1 sheet".to_owned()
    } else {
        format!("{count} sheets")
    }
}

/// Lists the written images and the counts of a finished scan.
#[must_use]
pub fn scanned(scanned: &Scanned, written: &[PathBuf]) -> String {
    format!(
        "{}sheets: {}\nkeepalive replies: {}\n",
        paths(written),
        scanned.sheets,
        scanned.keepalive_replies
    )
}

/// Lists one path on each line.
#[must_use]
pub fn paths(written: &[PathBuf]) -> String {
    let mut lines = String::new();
    for path in written {
        lines.push_str(&path.display().to_string());
        lines.push('\n');
    }
    lines
}

enum Recovery {
    AllSaved,
    CompareOriginals,
    Reload(usize),
    Resume(usize),
}

fn recovery<E, K>(outcome: &Result<Scanned, Failure<E, K>>, count: usize) -> Recovery {
    if matches!(
        outcome,
        Err(Failure::Session(SessionError::Job(JobFailure::Scan {
            failure: ScanError::Job(JobError::Condition(Condition::DoubleFeed)),
            ..
        })))
    ) {
        return Recovery::CompareOriginals;
    }
    let complete = count / 2;
    let next = complete.saturating_add(1);
    if !count.is_multiple_of(2) {
        return Recovery::Reload(next);
    }
    let sheets = match outcome {
        Ok(scanned) => scanned.sheets,
        Err(Failure::Session(SessionError::Job(JobFailure::Release { summary, .. }))) => {
            summary.sheets
        }
        Err(_) => return Recovery::Resume(next),
    };
    if usize::try_from(sheets) == Ok(complete) {
        return Recovery::AllSaved;
    }
    Recovery::Resume(next)
}

pub(crate) fn saved_images<E, K>(
    outcome: &Result<Scanned, Failure<E, K>>,
    folder: &Path,
    count: usize,
) -> String {
    let folder = folder.display();
    match recovery(outcome, count) {
        Recovery::CompareOriginals => format!(
            "saved images are in {folder}.\nCompare the saved images with the originals.\nResume with the first missing or incomplete sheet."
        ),
        Recovery::AllSaved => format!("all {count} images are in {folder}.\nNo rescan is needed."),
        Recovery::Reload(sheet) => format!(
            "saved images are in {folder}.\nOnly the front of sheet {sheet} was saved.\nReload sheet {sheet} and any sheets that follow it."
        ),
        Recovery::Resume(sheet) => {
            format!("saved images are in {folder}.\nIf sheets remain, resume with sheet {sheet}.")
        }
    }
}

#[must_use]
pub const fn no_sheet() -> &'static str {
    "the scanner fed no sheet; check that the stack sits in the top chute"
}

fn greeting(error: &GreetingError) -> String {
    match error {
        GreetingError::Frame(_) => "the greeting is malformed".to_owned(),
        GreetingError::UnexpectedTrailer => "the scanner sent an unsupported greeting".to_owned(),
        GreetingError::Refused { status } => {
            format!("the scanner refused the connection with status {status}")
        }
    }
}

fn header(error: &ReplyHeaderError) -> String {
    match error {
        ReplyHeaderError::Refused { status } => {
            format!("the scanner refused the command with frame status {status}")
        }
        ReplyHeaderError::Frame(_) | ReplyHeaderError::LengthBelowHeader { .. } => {
            "a reply header is malformed".to_owned()
        }
    }
}

fn channel<E: Display>(error: &ChannelError<E>) -> String {
    match error {
        ChannelError::Port(error) => error.to_string(),
        ChannelError::Greeting(error) => greeting(error),
        ChannelError::Header(error) => header(error),
        ChannelError::ReplyTooLarge { declared, capacity } => {
            format!("a reply of {declared} bytes exceeds the buffer of {capacity} bytes")
        }
    }
}

fn command<E: Display>(error: &ChannelError<E>) -> String {
    format!("the command connection failed: {}", channel(error))
}

fn refusal(refusal: ReserveRefusal) -> String {
    match refusal {
        ReserveRefusal::Occupied => "another computer holds the scanner; quit ScanSnap Home there, or close and open the scanner cover".to_owned(),
        ReserveRefusal::PasswordNecessary | ReserveRefusal::WrongPassword => {
            "the scanner asks for a password, which vens doesn't support yet".to_owned()
        }
        ReserveRefusal::UsbMode => "the scanner is in USB mode; unplug its USB cable".to_owned(),
        ReserveRefusal::HostIdNotRegistered | ReserveRefusal::HostIdNotValid => {
            "the scanner refused the registered host; pair it again with ScanSnap Home".to_owned()
        }
        ReserveRefusal::UnsupportedVersion => {
            "the scanner refused the protocol version of vens".to_owned()
        }
        ReserveRefusal::General | ReserveRefusal::SequenceError => {
            "the scanner refused the reserve; close and open its cover and try again".to_owned()
        }
        ReserveRefusal::Unrecognized(result) => {
            format!("the scanner refused the reserve with result {result}")
        }
    }
}

fn control<E: Display>(error: &ControlError<E>) -> String {
    match error {
        ControlError::Port(error) => format!("the control connection failed: {error}"),
        ControlError::Greeting(error) => {
            format!("the control connection failed: {}", greeting(error))
        }
        ControlError::Frame(_) => "a control reply is malformed".to_owned(),
        ControlError::Reserve(reason) => refusal(*reason),
        ControlError::Release(result) => {
            format!("the scanner refused the release with result {result}")
        }
    }
}

fn scsi(status: ScsiStatus) -> String {
    match status {
        ScsiStatus::Good => "good".to_owned(),
        ScsiStatus::CheckCondition => "check condition".to_owned(),
        ScsiStatus::Busy => "busy".to_owned(),
        ScsiStatus::Unrecognized(code) => format!("status {code}"),
    }
}

fn condition(condition: Condition) -> String {
    match condition {
        Condition::EndOfSide => "the scanner ended a side early".to_owned(),
        Condition::PaperJam => {
            "paper jam.\nOpen the scanner and remove the jammed paper.".to_owned()
        }
        Condition::CoverOpen => {
            "the scanner reported condition 3/80/02.\nCheck that the top of the document feeder is closed.".to_owned()
        }
        Condition::NoPaper => no_paper(),
        Condition::DoubleFeed => {
            "the scanner reported condition 3/80/07.\nCheck for overlapping sheets.\nFan the sheets before reloading them."
                .to_owned()
        }
        Condition::NoDataYet => "the scanner had no image data ready".to_owned(),
        Condition::InvalidField => "the scanner refused a field of a command".to_owned(),
        Condition::Unrecognized {
            key,
            code,
            qualifier,
        } => format!("the scanner reported condition {key:X}/{code:02X}/{qualifier:02X}"),
    }
}

fn no_paper() -> String {
    "no paper in the top chute; load the stack and scan again".to_owned()
}

fn job(error: JobError) -> String {
    match error {
        JobError::NoPaper => no_paper(),
        JobError::UnsupportedPaperPath => {
            "paper in the front slot isn't supported yet; load it into the top chute".to_owned()
        }
        JobError::Refused { status } => format!(
            "the scanner refused a scan command ({})",
            scsi(ScsiStatus::Unrecognized(status))
        ),
        JobError::SenseUnavailable => "the scanner reported an error without details".to_owned(),
        JobError::Condition(reported) => condition(reported),
        JobError::Status(_) => "a status reply is malformed".to_owned(),
        JobError::Sense(_) => "an error report is malformed".to_owned(),
        JobError::Chunk(ChunkError::PageMismatch { expected, actual }) => {
            format!("expected image page ID {expected}, received {actual}.")
        }
        JobError::Chunk(ChunkError::SequenceMismatch { expected, actual }) => {
            format!("expected image sequence number {expected}, received {actual}.")
        }
        JobError::Chunk(ChunkError::Truncated { expected, actual }) => {
            format!("the image reply contained {actual} of {expected} prefix bytes.")
        }
        JobError::PixelSize(_) => "a page size reply is malformed".to_owned(),
        JobError::HeightOutOfRange { lines } => {
            format!(
                "the scanner reported a page height of {lines} lines.\nSupported heights range from 1 to 65535 lines."
            )
        }
        JobError::RetriesExhausted(Pause::Busy) => {
            "the scanner stayed busy; close and open its cover and scan again".to_owned()
        }
        JobError::RetriesExhausted(Pause::NoDataYet) => {
            "the scanner never delivered the image data".to_owned()
        }
        JobError::SequenceExhausted => {
            "a page needed more image chunks than the protocol can number".to_owned()
        }
    }
}

fn scan<E: Display, K: Display>(error: &ScanError<E, K>) -> String {
    match error {
        ScanError::Channel(error) => command(error),
        ScanError::Sink(error) => format!("an image couldn't be saved: {error}"),
        ScanError::Job(error) => job(*error),
    }
}

fn prepare<E: Display>(error: &PrepareError<E>) -> String {
    match error {
        PrepareError::Command(error) => command(error),
        PrepareError::StatusRefused(status) => {
            format!("the scanner refused the status request ({})", scsi(*status))
        }
        PrepareError::Status(_) => "a status reply is malformed".to_owned(),
        PrepareError::NotRegistered => {
            "the scanner has no registered host; pair it once with ScanSnap Home".to_owned()
        }
    }
}

fn session<E: Display, K: Display>(error: &SessionError<E, K>) -> String {
    match error {
        SessionError::Prepare(error) => prepare(error),
        SessionError::Reserve(error) => control(error),
        SessionError::Job(JobFailure::Scan {
            failure,
            release: Ok(()),
        }) => scan(failure),
        SessionError::Job(JobFailure::Scan {
            failure,
            release: Err(error),
        }) => format!(
            "{}; the release failed too: {}",
            scan(failure),
            control(error)
        ),
        SessionError::Job(JobFailure::Release { summary, failure }) if summary.sheets == 0 => {
            format!(
                "{}.\nRelease also failed ({}).",
                no_sheet(),
                control(failure)
            )
        }
        SessionError::Job(JobFailure::Release { summary, failure }) => format!(
            "{} scanned, but {}",
            sheets(summary.sheets),
            control(failure)
        ),
    }
}

const fn connection(connection: Connection) -> &'static str {
    match connection {
        Connection::Command => "command",
        Connection::Control => "control",
    }
}

fn open<E: Display>(failure: &OpenFailure<E>) -> String {
    match failure {
        OpenFailure::Route { target, error } if target.is_broadcast() => format!(
            "this host has no route for a broadcast search ({error}); give the scanner's address with --address"
        ),
        OpenFailure::Route { target, error } => {
            format!("this host has no route to {target}: {error}")
        }
        OpenFailure::Discovery(error) => format!("the discovery port failed: {error}"),
        OpenFailure::NoReply { target, attempts } if target.is_broadcast() => format!(
            "no scanner answered {attempts} search probes; check that the scanner is on and on this network, give its address with --address, and let vens receive replies through the firewall"
        ),
        OpenFailure::NoReply { target, attempts } => format!(
            "no scanner answered {attempts} search probes at {target}; check that the scanner is on and still has that address"
        ),
        OpenFailure::Trigger(error) => {
            format!("the port for button events couldn't open: {error}")
        }
        OpenFailure::Clock(error) => {
            format!("the system clock can't give the reserve time ({error}); set the date and time")
        }
        OpenFailure::Connect {
            connection: kind,
            error,
        } => format!(
            "the {} connection to the scanner failed: {error}",
            connection(*kind)
        ),
        OpenFailure::Keepalive(error) => {
            format!("the keepalive port couldn't change its mode: {error}")
        }
        OpenFailure::Command(error) => command(error),
        OpenFailure::Control(error) => control(error),
    }
}

/// Explains a failure in the words that the user acts on.
#[must_use]
pub fn failure<E: Display, K: Display>(failure: &Failure<E, K>) -> String {
    match failure {
        Failure::Open(failure) => open(failure),
        Failure::StatusRefused(status) => {
            format!("the scanner refused the status request ({})", scsi(*status))
        }
        Failure::Status(_) => "a status reply is malformed".to_owned(),
        Failure::Session(error) => session(error),
    }
}
