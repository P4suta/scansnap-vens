use std::{
    net::Ipv4Addr,
    path::Path,
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::Duration,
};

use vens_core::{control::ReserveRefusal, job::JobError, sense::Condition, trigger::RecentPresses};
use vens_escl::bridge::Refusal;
use vens_net::{
    control::ControlError,
    host::SystemNetwork,
    network::Network,
    operation::{self, ReservedScanner, Trigger},
    scan::ScanError,
    session::{JobFailure, PrepareError},
};

use crate::{
    capture::{CaptureError, Pdf},
    job::{CREATION_HEADROOM_MILLIS, JobEvent, Report, run_reserved},
};

const POLL_INTERVAL: Duration = Duration::from_millis(100);
const RETRY_INTERVAL: Duration = Duration::from_secs(2);

type Scanner = ReservedScanner<SystemNetwork>;

fn acquire(network: &mut SystemNetwork, target: Ipv4Addr) -> Result<Scanner, (Refusal, String)> {
    let unavailable = |detail: String| (Refusal::Unreachable, detail);
    let mut connected =
        operation::open(network, target).map_err(|error| unavailable(format!("{error:?}")))?;
    let prepared = connected.prepare().map_err(|error| {
        let refusal = match error {
            PrepareError::NotRegistered => Refusal::Unregistered,
            PrepareError::Command(_) | PrepareError::StatusRefused(_) | PrepareError::Status(_) => {
                Refusal::Unreachable
            }
        };
        (refusal, format!("{error:?}"))
    })?;
    connected.reserve(prepared).map_err(|error| {
        let refusal = match error {
            ControlError::Reserve(ReserveRefusal::Occupied) => Refusal::Busy,
            ControlError::Port(_)
            | ControlError::Greeting(_)
            | ControlError::Frame(_)
            | ControlError::Reserve(_)
            | ControlError::Release(_) => Refusal::Unreachable,
        };
        (refusal, format!("{error:?}"))
    })
}

enum Work<T> {
    Pressed,
    Escl(T),
    Reconnect(Option<T>),
    Stop,
}

fn await_work<T: Report>(
    scanner: &mut Scanner,
    recent: &mut RecentPresses,
    jobs: &Receiver<T>,
    log: &impl Fn(&str),
) -> Work<T> {
    loop {
        match scanner.poll_trigger(recent) {
            Ok(Trigger::Waiting) => {}
            Ok(Trigger::Pressed) => return Work::Pressed,
            Ok(Trigger::PoweredOff) => {
                log("the scanner is turning off");
                return Work::Reconnect(None);
            }
            Ok(Trigger::ReserveExpired) => {
                log("the scanner stopped answering keepalive probes");
                return Work::Reconnect(None);
            }
            Err(error) => {
                log(&format!("the button socket failed: {error}"));
                return Work::Reconnect(None);
            }
        }
        match jobs.recv_timeout(POLL_INTERVAL) {
            Ok(mut report) => {
                if report.client_waiting() {
                    return if scanner.renew_for(CREATION_HEADROOM_MILLIS) {
                        Work::Escl(report)
                    } else {
                        Work::Reconnect(Some(report))
                    };
                }
                report.report(JobEvent::Abandoned { detail: None });
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Work::Stop,
        }
    }
}

fn acquire_for_job<T: Report>(network: &mut SystemNetwork, target: Ipv4Addr, mut report: T) {
    if !report.client_waiting() {
        return report.report(JobEvent::Abandoned { detail: None });
    }
    match acquire(network, target) {
        Ok(scanner) => run_reserved(scanner, &mut report),
        Err((refusal, detail)) => report.report(JobEvent::Refused { refusal, detail }),
    }
}

fn release(scanner: Scanner, log: &impl Fn(&str)) {
    if let Err(error) = scanner.release() {
        log(&format!("release after listening failed: {error:?}"));
    }
}

/// Scans a reserved stack after a button press and logs the result of saving it.
pub fn save<N: Network>(scanner: ReservedScanner<N>, folder: &Path, log: &impl Fn(&str))
where
    N::Error: std::fmt::Debug + std::fmt::Display,
{
    log("Scan button pressed");
    let mut pdf = Pdf::default();
    let run = scanner.scan(&mut pdf);
    if let Some(error) = run.keepalive_failure {
        log(&format!("keepalive failed: {error}"));
    }
    let release_failed = |error: &ControlError<N::Error>| match error {
        ControlError::Release(code) => {
            log(&format!(
                "release after the button scan failed with result {code}."
            ));
        }
        ControlError::Port(error) => log(&format!("release after the button scan failed: {error}")),
        ControlError::Frame(_) | ControlError::Greeting(_) | ControlError::Reserve(_) => {
            log("release after the button scan failed because the reply was malformed.");
        }
    };
    let sheets = match &run.outcome {
        Ok(summary) => summary.sheets,
        Err(JobFailure::Release { failure, summary }) => {
            release_failed(failure);
            summary.sheets
        }
        Err(JobFailure::Scan { failure, release }) => {
            match failure {
                ScanError::Job(JobError::Chunk(error)) => {
                    log(&format!("the button scan failed: {error}"));
                }
                ScanError::Sink(CaptureError::Image(error)) => {
                    log(&format!("the button scan failed: {error}"));
                }
                ScanError::Sink(CaptureError::Limit) => {
                    log(&format!("the button scan failed: {failure:?}"));
                    log("Split the stack into smaller batches.");
                }
                ScanError::Job(JobError::Condition(Condition::PaperJam)) => {
                    log("The scanner reported a paper jam (3/80/01).");
                    log("Open the top of the feeder and gently remove the jammed paper.");
                }
                ScanError::Job(JobError::Condition(Condition::CoverOpen)) => {
                    log(
                        "The scanner reported condition 3/80/02.\nCheck that the top of the document feeder is closed.",
                    );
                }
                ScanError::Job(JobError::Condition(Condition::DoubleFeed)) => {
                    log(
                        "The scanner reported condition 3/80/07.\nCheck for overlapping sheets.\nFan the sheets before reloading them.",
                    );
                }
                ScanError::Channel(_) | ScanError::Sink(_) | ScanError::Job(_) => {
                    log(&format!("the button scan failed: {failure:?}"));
                }
            }
            if let Err(error) = release {
                release_failed(error);
            }
            return log("No PDF was saved.\nRescan from the first sheet.");
        }
    };
    if sheets == 0 {
        return log("the scanner fed no sheet");
    }
    match pdf.publish(folder) {
        Ok(path) => log(&format!("saved {}", path.display())),
        Err(error) => log(&format!(
            "the PDF couldn't be saved in {}: {error}\nCheck the destination folder and available disk space.\nRescan from the first sheet.",
            folder.display()
        )),
    }
}

pub(crate) fn run<T: Report>(
    mut network: SystemNetwork,
    target: Ipv4Addr,
    folder: &Path,
    jobs: &Receiver<T>,
    log: impl Fn(&str),
) {
    let mut recent = RecentPresses::default();
    let mut selected = None;
    loop {
        let mut scanner = match acquire(&mut network, target) {
            Ok(scanner) => scanner,
            Err((_, detail)) => {
                log(&format!("can't wait for the Scan button: {detail}"));
                match jobs.recv_timeout(RETRY_INTERVAL) {
                    Ok(report) => acquire_for_job(&mut network, target, report),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                continue;
            }
        };
        let device = Some(scanner.scanner_mac());
        if selected != device {
            recent = RecentPresses::default();
            selected = device;
        }
        log("waiting for the Scan button");
        match await_work(&mut scanner, &mut recent, jobs, &log) {
            Work::Pressed => save(scanner, folder, &log),
            Work::Escl(mut report) => run_reserved(scanner, &mut report),
            Work::Reconnect(job) => {
                release(scanner, &log);
                recent = RecentPresses::default();
                if let Some(report) = job {
                    acquire_for_job(&mut network, target, report);
                }
            }
            Work::Stop => return release(scanner, &log),
        }
    }
}
