#[cfg(kani)]
mod proofs;

use std::{fmt::Debug, mem, net::Ipv4Addr};

use vens_core::{
    command::ScsiStatus,
    control::ReserveRefusal,
    job::JobError,
    jpeg::{self, JpegError},
    scan,
    sense::Condition,
    status::PaperPath,
};
use vens_escl::bridge::{Ending, Fault, FeederFault, Refusal, Side};
use vens_net::{
    control::ControlError,
    network::Network,
    operation::{self, InterruptibleRecheckError, JobRun, ReservedScanner},
    scan::{PageSink, ScanError},
    session::{JobFailure, PrepareError, RecheckError},
};

/// Gives the handoff enough time for a keepalive retry round.
pub(crate) const CREATION_HEADROOM_MILLIS: u64 = 2_000;

/// The job thread reports a refusal or sends the reservation, each page, and the outcome in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobEvent {
    Reserved,
    Abandoned {
        detail: Option<String>,
    },
    Refused {
        refusal: Refusal,
        detail: String,
    },
    Page {
        side: Side,
        page: Vec<u8>,
    },
    Finished {
        ending: Ending,
        detail: Option<String>,
    },
}

/// Delivers job events to the server.
pub trait Report {
    fn report(&mut self, event: JobEvent);

    fn client_waiting(&mut self) -> bool {
        true
    }

    fn created(&mut self, _: impl FnMut()) -> bool {
        self.report(JobEvent::Reserved);
        true
    }
}

struct Pages<'a, T> {
    report: &'a mut T,
    image: Vec<u8>,
}

impl<T: Report> PageSink for Pages<'_, T> {
    type Error = JpegError;

    fn append(&mut self, _: u32, _: scan::Side, data: &[u8]) -> Result<(), JpegError> {
        self.image.extend_from_slice(data);
        Ok(())
    }

    fn finish(&mut self, _: u32, side: scan::Side, height: u16) -> Result<(), JpegError> {
        let mut page = mem::take(&mut self.image);
        jpeg::finish_page(&mut page, height)?;
        let side = match side {
            scan::Side::Front => Side::Front,
            scan::Side::Back => Side::Back,
        };
        self.report.report(JobEvent::Page { side, page });
        Ok(())
    }
}

fn refuse<T: Report>(report: &mut T, refusal: Refusal, detail: &impl Debug) {
    report.report(JobEvent::Refused {
        refusal,
        detail: format!("{detail:?}"),
    });
}

const fn feeder_fault(condition: Condition) -> Option<FeederFault> {
    match condition {
        Condition::PaperJam => Some(FeederFault::Jam),
        Condition::CoverOpen => Some(FeederFault::CoverOpen),
        Condition::DoubleFeed => Some(FeederFault::DoubleFeed),
        Condition::EndOfSide
        | Condition::NoPaper
        | Condition::NoDataYet
        | Condition::InvalidField
        | Condition::Unrecognized { .. } => None,
    }
}

fn scan_fault<E, K>(failure: &ScanError<E, K>) -> Fault {
    match failure {
        ScanError::Job(JobError::Condition(condition)) => {
            feeder_fault(*condition).map_or(Fault::Scanner, FeederFault::fault)
        }
        ScanError::Channel(_) | ScanError::Sink(_) | ScanError::Job(_) => Fault::Scanner,
    }
}

fn ending<E: Debug>(run: JobRun<E, JpegError>) -> (Ending, Option<String>) {
    let (ending, failure) = match run.outcome {
        Ok(_) => (Ending::Completed, None),
        Err(JobFailure::Release { failure, .. }) => (
            Ending::Completed,
            Some(format!("release failed: {failure:?}")),
        ),
        Err(JobFailure::Scan { failure, release }) => {
            let fault = scan_fault(&failure);
            (
                Ending::Failed(fault),
                Some(format!("{failure:?}; release: {release:?}")),
            )
        }
    };
    let keepalive = run
        .keepalive_failure
        .map(|failure| format!("keepalive failed: {failure:?}"));
    let detail = match (failure, keepalive) {
        (Some(failure), Some(keepalive)) => Some(format!("{failure}; {keepalive}")),
        (failure, keepalive) => failure.or(keepalive),
    };
    (ending, detail)
}

pub(crate) const fn prepare_refusal<E>(failure: &PrepareError<E>) -> Refusal {
    match failure {
        PrepareError::NotRegistered => Refusal::Unregistered,
        PrepareError::StatusRefused(ScsiStatus::Busy) => Refusal::Busy,
        PrepareError::Command(_) | PrepareError::Status(_) | PrepareError::StatusRefused(_) => {
            Refusal::Unreachable
        }
    }
}

/// Runs one job on the scanner at `target`, which may be the broadcast address, and reports each step.
///
/// The job refuses an empty top chute before it reserves the scanner, and it reports a scanner held by another host as busy.
pub fn run_job<N, T>(network: &mut N, target: Ipv4Addr, report: &mut T)
where
    N: Network,
    N::Error: Debug,
    T: Report,
{
    if !report.client_waiting() {
        return report.report(JobEvent::Abandoned { detail: None });
    }
    let mut connected = match operation::open(network, target) {
        Ok(connected) => connected,
        Err(failure) => return refuse(report, Refusal::Unreachable, &failure),
    };
    let prepared = match connected.prepare() {
        Ok(prepared) => prepared,
        Err(failure) => return refuse(report, prepare_refusal(&failure), &failure),
    };
    match prepared.paper() {
        PaperPath::TopChute => {}
        paper @ (PaperPath::FrontSlot | PaperPath::Absent) => {
            return refuse(report, Refusal::NoPaper, &paper);
        }
    }
    if !report.client_waiting() {
        return report.report(JobEvent::Abandoned { detail: None });
    }
    let reserved = match connected.reserve(prepared) {
        Ok(reserved) => reserved,
        Err(ControlError::Reserve(ReserveRefusal::Occupied)) => {
            return refuse(report, Refusal::Busy, &ReserveRefusal::Occupied);
        }
        Err(failure) => return refuse(report, Refusal::Unreachable, &failure),
    };
    scan_reserved(reserved, report);
}

// An expired reservation has a separate release report.
fn recheck_refusal<E>(failure: &RecheckError<E>) -> Option<Refusal> {
    Some(match failure {
        RecheckError::Expired => return None,
        RecheckError::Status(error) => prepare_refusal(error),
        RecheckError::CheckCondition(Condition::NoPaper) => Refusal::NoPaper,
        RecheckError::CheckCondition(condition) => {
            feeder_fault(*condition).map_or(Refusal::Unreachable, Refusal::Feeder)
        }
        failure if failure.is_busy() => Refusal::Busy,
        RecheckError::SenseCommand(_)
        | RecheckError::SenseRefused(_)
        | RecheckError::InvalidSense(_) => Refusal::Unreachable,
    })
}

/// Runs an eSCL job on the scanner that the button worker holds.
pub fn run_reserved<N, T>(mut scanner: ReservedScanner<N>, report: &mut T)
where
    N: Network,
    N::Error: Debug,
    T: Report,
{
    if !report.client_waiting() {
        return abandon_reserved(scanner, report);
    }
    if !scanner.renew_for(CREATION_HEADROOM_MILLIS) {
        return refuse_expiring(scanner, report);
    }
    match scanner
        .prepare_while(|| report.client_waiting())
        .map(|prepared| prepared.paper())
    {
        Ok(PaperPath::TopChute) => scan_reserved(scanner, report),
        Ok(paper @ (PaperPath::FrontSlot | PaperPath::Absent)) => {
            let release = scanner.release();
            refuse(report, Refusal::NoPaper, &(paper, release));
        }
        Err(InterruptibleRecheckError::Cancelled) => abandon_reserved(scanner, report),
        Err(InterruptibleRecheckError::Recheck(failure)) => {
            let Some(reason) = recheck_refusal(&failure) else {
                return refuse_expiring(scanner, report);
            };
            let release = scanner.release();
            refuse(report, reason, &(failure, release));
        }
    }
}

fn refuse_expiring<N, T>(scanner: ReservedScanner<N>, report: &mut T)
where
    N: Network,
    N::Error: Debug,
    T: Report,
{
    let release = scanner.release();
    refuse(
        report,
        Refusal::Busy,
        &("reservation expires before job creation", release),
    );
}

fn abandon_reserved<N, T>(reserved: ReservedScanner<N>, report: &mut T)
where
    N: Network,
    N::Error: Debug,
    T: Report,
{
    let detail = reserved
        .release()
        .err()
        .map(|error| format!("release failed: {error:?}"));
    report.report(JobEvent::Abandoned { detail });
}

fn scan_reserved<N, T>(mut reserved: ReservedScanner<N>, report: &mut T)
where
    N: Network,
    N::Error: Debug,
    T: Report,
{
    if !report.client_waiting() {
        return abandon_reserved(reserved, report);
    }
    if !reserved.renew_for(CREATION_HEADROOM_MILLIS) {
        return refuse_expiring(reserved, report);
    }
    let mut live = true;
    if !report.created(|| live = reserved.renew_for(0)) {
        return abandon_reserved(reserved, report);
    }
    if !live || !reserved.renew_for(0) {
        let release = reserved.release();
        return report.report(JobEvent::Finished {
            ending: Ending::Failed(Fault::Scanner),
            detail: Some(format!(
                "the reservation expired during job creation.\nNo sheet was fed.\nStart a new scan.\nrelease: {release:?}"
            )),
        });
    }
    let run = reserved.scan(&mut Pages {
        report: &mut *report,
        image: Vec::new(),
    });
    let (ending, detail) = ending(run);
    report.report(JobEvent::Finished { ending, detail });
}
