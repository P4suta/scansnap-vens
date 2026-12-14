#[cfg(kani)]
mod handoff;
#[cfg(kani)]
mod proofs;
#[cfg(kani)]
mod registration;

use vens_core::{
    HostId, Ipv4Address, MacAddress, Port,
    command::ScsiStatus,
    control::{LocalTime, Release, Reserve, ReserveMode, UtcOffset},
    job::{BUSY_RETRIES, Pause, Summary},
    scan::Command,
    sense::{self, Condition, SenseError},
    status::{HardwareStatus, PaperPath, StatusError},
};

use crate::{
    channel::{ChannelError, CommandChannel, Stream},
    control::{ControlChannel, ControlError},
    keepalive::Keepalive,
    scan::{Clock, PageSink, ScanError, run},
};

const STATUS_CAPACITY: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Host {
    pub mac: MacAddress,
    pub address: Ipv4Address,
    pub trigger_port: Port,
    pub time: LocalTime,
}

/// The registered host identifier and paper position from a successful status read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prepared {
    host_id: HostId,
    paper: PaperPath,
}

impl Prepared {
    #[must_use]
    pub const fn host_id(&self) -> HostId {
        self.host_id
    }

    #[must_use]
    pub const fn paper(&self) -> PaperPath {
        self.paper
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum PrepareError<P> {
    Command(ChannelError<P>),
    StatusRefused(ScsiStatus),
    Status(StatusError),
    NotRegistered,
}

/// A failed status check on a held reservation, including any diagnosis.
#[derive(Debug, PartialEq, Eq)]
pub enum RecheckError<P> {
    Expired,
    Status(PrepareError<P>),
    CheckCondition(Condition),
    SenseCommand(ChannelError<P>),
    SenseRefused(ScsiStatus),
    InvalidSense(SenseError),
}

impl<P> RecheckError<P> {
    #[must_use]
    pub const fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Status(PrepareError::StatusRefused(ScsiStatus::Busy))
                | Self::SenseRefused(ScsiStatus::Busy)
        )
    }
}

/// The scanner held for this host until `scan` releases it.
#[derive(Debug, PartialEq, Eq)]
#[must_use = "the scanner stays reserved until `scan` releases it"]
pub struct Reserved {
    mac: MacAddress,
}

#[derive(Debug, PartialEq, Eq)]
pub enum JobFailure<P, K> {
    Scan {
        failure: ScanError<P, K>,
        release: Result<(), ControlError<P>>,
    },
    Release {
        summary: Summary,
        failure: ControlError<P>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum SessionError<P, K> {
    Prepare(PrepareError<P>),
    Reserve(ControlError<P>),
    Job(JobFailure<P, K>),
}

/// Reads the registered host identifier and the paper position without a reserve.
///
/// # Errors
///
/// Fails on a communication error, a refusal, a malformed status reply, or a missing host registration.
pub fn prepare<S: Stream>(
    command: &mut CommandChannel<S>,
) -> Result<Prepared, PrepareError<S::Error>> {
    let mut buffer = [0; STATUS_CAPACITY];
    let reply = command
        .execute(&Command::hardware_status(), &mut buffer)
        .map_err(PrepareError::Command)?;
    if reply.status != ScsiStatus::Good {
        return Err(PrepareError::StatusRefused(reply.status));
    }
    let status = HardwareStatus::decode(reply.data).map_err(PrepareError::Status)?;
    let host_id = status
        .registered_host()
        .ok_or(PrepareError::NotRegistered)?;
    Ok(Prepared {
        host_id,
        paper: status.paper(),
    })
}

/// Reserves the scanner with the identifier that `prepare` read.
///
/// # Errors
///
/// Fails when the control channel fails or the scanner refuses the reserve.
pub fn reserve<T: Stream>(
    control: &mut ControlChannel<T>,
    host: Host,
    prepared: Prepared,
) -> Result<Reserved, ControlError<T::Error>> {
    control.reserve(Reserve {
        mode: ReserveMode::Scan,
        mac: host.mac,
        host: host.address,
        trigger_port: host.trigger_port,
        time: host.time,
        host_id: prepared.host_id,
        offset: UtcOffset::from_seconds(0),
    })?;
    Ok(Reserved { mac: host.mac })
}

fn run_attempts<T>(
    ready: &mut impl FnMut(Option<Pause>) -> bool,
    mut send: impl FnMut() -> T,
    busy: impl Fn(&T) -> bool,
) -> Option<T> {
    let mut retries = 0_u8;
    loop {
        if !ready((retries != 0).then_some(Pause::Busy)) {
            return None;
        }
        let response = send();
        if retries == BUSY_RETRIES || !busy(&response) {
            return Some(response);
        }
        retries = retries.saturating_add(1);
    }
}

fn retry_busy<P>(
    ready: &mut impl FnMut(Option<Pause>) -> bool,
    send: impl FnMut() -> Result<Prepared, RecheckError<P>>,
) -> Result<Prepared, RecheckError<P>> {
    run_attempts(ready, send, |reply| {
        reply.as_ref().is_err_and(RecheckError::is_busy)
    })
    .unwrap_or(Err(RecheckError::Expired))
}

#[cfg_attr(kani, inline(always))]
fn diagnosis_error<P>(decoded: Result<Condition, SenseError>) -> RecheckError<P> {
    match decoded {
        Ok(condition) => RecheckError::CheckCondition(condition),
        Err(error) => RecheckError::InvalidSense(error),
    }
}

// Section 7.3 permits diagnosis only while the host holds the reservation.
pub(crate) fn recheck<S: Stream>(
    _reservation: &Reserved,
    command: &mut CommandChannel<S>,
    mut ready: impl FnMut(Option<Pause>) -> bool,
) -> Result<Prepared, RecheckError<S::Error>> {
    match retry_busy(&mut ready, || {
        prepare(command).map_err(RecheckError::Status)
    }) {
        Err(RecheckError::Status(PrepareError::StatusRefused(ScsiStatus::CheckCondition))) => {}
        status => return status,
    }
    retry_busy(&mut ready, || {
        let mut buffer = [0; STATUS_CAPACITY];
        let reply = command
            .execute(&Command::request_sense(), &mut buffer)
            .map_err(RecheckError::SenseCommand)?;
        if reply.status != ScsiStatus::Good {
            return Err(RecheckError::SenseRefused(reply.status));
        }
        Err(diagnosis_error(sense::decode(reply.data)))
    })
}

impl Reserved {
    /// Releases the scanner without starting a job.
    ///
    /// # Errors
    ///
    /// Fails when the control channel fails or the scanner refuses the release.
    pub fn release<T: Stream>(
        self,
        control: &mut ControlChannel<T>,
    ) -> Result<(), ControlError<T::Error>> {
        control.release(Release::new(self.mac))
    }

    /// Runs one job and releases the scanner after it, whatever the job's outcome.
    ///
    /// # Errors
    ///
    /// A job failure carries the release outcome, and a release failure after a good job carries the job summary.
    pub fn scan<S, T, A, C, K>(
        self,
        command: &mut CommandChannel<S>,
        control: &mut ControlChannel<T>,
        keepalive: &mut A,
        clock: &mut C,
        sink: &mut K,
        buffer: &mut [u8],
    ) -> Result<Summary, JobFailure<S::Error, K::Error>>
    where
        S: Stream,
        T: Stream<Error = S::Error>,
        A: Keepalive,
        C: Clock,
        K: PageSink,
    {
        let scanned = run(command, clock, keepalive, sink, buffer);
        self.release_after(control, scanned)
    }

    fn release_after<T: Stream, K>(
        self,
        control: &mut ControlChannel<T>,
        scanned: Result<Summary, ScanError<T::Error, K>>,
    ) -> Result<Summary, JobFailure<T::Error, K>> {
        let released = self.release(control);
        match (scanned, released) {
            (Ok(summary), Ok(())) => Ok(summary),
            (Ok(summary), Err(failure)) => Err(JobFailure::Release { summary, failure }),
            (Err(failure), release) => Err(JobFailure::Scan { failure, release }),
        }
    }
}

/// Reserves the scanner with its registered host identifier, runs one job, and releases the scanner.
///
/// # Errors
///
/// Fails if the host lookup, reservation, scan, or release fails.
pub fn scan_once<S, T, A, C, K>(
    command: &mut CommandChannel<S>,
    control: &mut ControlChannel<T>,
    keepalive: &mut A,
    host: Host,
    clock: &mut C,
    sink: &mut K,
    buffer: &mut [u8],
) -> Result<Summary, SessionError<S::Error, K::Error>>
where
    S: Stream,
    T: Stream<Error = S::Error>,
    A: Keepalive,
    C: Clock,
    K: PageSink,
{
    let prepared = prepare(command).map_err(SessionError::Prepare)?;
    let reserved = reserve(control, host, prepared).map_err(SessionError::Reserve)?;
    reserved
        .scan(command, control, keepalive, clock, sink, buffer)
        .map_err(SessionError::Job)
}
