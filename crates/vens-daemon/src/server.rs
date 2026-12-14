use std::{
    collections::VecDeque,
    convert::Infallible,
    fmt::Debug,
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    thread::{self, Scope},
    time::{Duration, Instant},
};

use vens_core::jpeg::{components, frame_size};
use vens_escl::{
    bridge::{
        Bridge, Effect, Input, Moment, Observation, Refusal, Request, Response, Side, Unavailable,
    },
    uuid::Uuid,
};
use vens_net::{host::SystemNetwork, network::Network};

use crate::{
    button,
    http::{Limits, read_request, refusal, refusal_status, status, write_refusal, write_response},
    job::{JobEvent, Report, run_job},
    request::escl_request,
};

const CONNECTIONS_PER_LISTENER: usize = 32;
const PEER_CHECK: Duration = Duration::from_millis(10);
const PEER_POLL: Duration = Duration::from_millis(100);
/// The pages that a job keeps for its client, both sides of 128 sheets.
const QUEUE: usize = 256;
/// The pause after a failed accept, so a lasting failure doesn't spin.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);
/// The characters of a job request body that the log keeps.
const BODY_EXCERPT: usize = 2048;

#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub uuid: Uuid,
    pub seed: [u8; 16],
    /// The scanner's address, or the broadcast address to search for it.
    pub target: Ipv4Addr,
    pub limits: Limits,
    /// The time that a whole request may take to arrive.
    pub request_timeout: Duration,
    pub write_timeout: Duration,
}

pub struct Capture {
    pub folder: PathBuf,
    pub network: SystemNetwork,
}

/// Supplies the network that each job uses.
pub trait Networks {
    type Network: Network<Error: Debug> + Send + 'static;

    fn network(&mut self) -> Option<Self::Network>;
}

/// Keeps the daemon's log lines.
pub trait Log {
    fn record(&mut self, line: &str);
}

/// The client, media type, and body of a job request, which the log keeps beside the answer.
struct JobRequest {
    client: String,
    body: String,
}

type ConnectionSlot = Sender<Infallible>;

struct Responder {
    line: String,
    job: Option<JobRequest>,
    reply: Sender<Reply>,
    starter: Option<Receiver<()>>,
}

enum Acknowledge {
    None,
    Page {
        id: Uuid,
        events: Sender<Event>,
    },
    Observation {
        id: Uuid,
        observation: Observation,
        events: Sender<Event>,
    },
}

struct Reply {
    response: Response<Vec<u8>>,
    acknowledge: Acknowledge,
}

impl Reply {
    fn write_to(&mut self, writer: &mut impl Write) -> io::Result<()> {
        write_response(writer, &self.response)?;
        self.written(true);
        Ok(())
    }

    fn completion(&mut self, success: bool) -> Option<(Sender<Event>, Event)> {
        match std::mem::replace(&mut self.acknowledge, Acknowledge::None) {
            Acknowledge::Page { id, events } => {
                let returned = if success {
                    None
                } else if let Response::Page(page) =
                    std::mem::replace(&mut self.response, Response::NotFound)
                {
                    Some(page)
                } else {
                    None
                };
                Some((events, Event::Transfer { id, returned }))
            }
            Acknowledge::Observation {
                id,
                observation,
                events,
            } => Some((
                events,
                Event::ObservationWritten {
                    id,
                    observation,
                    success,
                },
            )),
            Acknowledge::None => None,
        }
    }

    fn written(&mut self, success: bool) {
        if let Some((events, event)) = self.completion(success) {
            let _ = events.send(event);
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        self.written(false);
    }
}

enum Event {
    Request {
        request: Request,
        responder: Responder,
        slot: ConnectionSlot,
    },
    Job(JobEvent),
    Transfer {
        id: Uuid,
        returned: Option<Vec<u8>>,
    },
    ObservationWritten {
        id: Uuid,
        observation: Observation,
        success: bool,
    },
    Line(String, Option<ConnectionSlot>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingWrite {
    Page(Uuid),
    Feeder(Uuid),
}

#[derive(Default)]
struct PendingReplies {
    writes: Vec<PendingWrite>,
    requests: VecDeque<Event>,
}

impl PendingReplies {
    fn track(&mut self, ack: &Acknowledge) {
        let write = match *ack {
            Acknowledge::Page { id, .. } => PendingWrite::Page(id),
            Acknowledge::Observation {
                id,
                observation: Observation::NoPaper | Observation::Feeder(_),
                ..
            } => PendingWrite::Feeder(id),
            Acknowledge::None
            | Acknowledge::Observation {
                observation: Observation::Fault(_),
                ..
            } => return,
        };
        self.writes.push(write);
    }

    fn finish(&mut self, event: &Event) {
        let write = match *event {
            Event::Transfer { id, .. }
            | Event::Request {
                request: Request::DeleteJob(id),
                ..
            } => PendingWrite::Page(id),
            Event::ObservationWritten {
                id,
                observation: Observation::NoPaper | Observation::Feeder(_),
                ..
            } => PendingWrite::Feeder(id),
            Event::Request { .. }
            | Event::Job(_)
            | Event::ObservationWritten {
                observation: Observation::Fault(_),
                ..
            }
            | Event::Line(..) => return,
        };
        self.writes.retain(|&pending| pending != write);
    }

    fn waits(&self, event: &Event) -> bool {
        let Event::Request { request, .. } = event else {
            return false;
        };
        match request {
            Request::Status => self
                .writes
                .iter()
                .any(|write| matches!(write, PendingWrite::Feeder(_))),
            Request::NextDocument(id) => self.writes.contains(&PendingWrite::Page(*id)),
            Request::Capabilities
            | Request::CreateJob(_)
            | Request::DeleteJob(_)
            | Request::Unrouted(_)
            | Request::Malformed => false,
        }
    }

    fn next(&mut self, inbox: &Receiver<Event>) -> Option<Event> {
        if let Some(ready) = self.requests.iter().position(|event| !self.waits(event)) {
            return self.requests.remove(ready);
        }
        while let Ok(event) = inbox.recv() {
            if !self.waits(&event) {
                return Some(event);
            }
            self.requests.push_back(event);
        }
        None
    }
}

struct ToOwner {
    events: Sender<Event>,
    created: Receiver<()>,
}

impl Report for ToOwner {
    fn report(&mut self, event: JobEvent) {
        let _ = self.events.send(Event::Job(event));
    }

    fn client_waiting(&mut self) -> bool {
        self.created.try_recv() == Err(TryRecvError::Empty)
    }

    fn created(&mut self, mut while_waiting: impl FnMut()) -> bool {
        if self.events.send(Event::Job(JobEvent::Reserved)).is_err() {
            return false;
        }
        loop {
            match self.created.recv_timeout(PEER_POLL) {
                Ok(()) => return true,
                Err(RecvTimeoutError::Timeout) => while_waiting(),
                Err(RecvTimeoutError::Disconnected) => return false,
            }
        }
    }
}

fn line(events: &Sender<Event>, text: String) {
    let _ = events.send(Event::Line(text, None));
}

fn connection_line(events: &Sender<Event>, text: String, slot: ConnectionSlot) {
    let _ = events.send(Event::Line(text, Some(slot)));
}

/// A connection whose reads share one deadline, so a client can't stretch a request by trickling its bytes.
struct Deadline<'a> {
    stream: &'a mut TcpStream,
    started: Instant,
    limit: Duration,
}

impl<'a> Deadline<'a> {
    fn new(stream: &'a mut TcpStream, limit: Duration) -> Self {
        Self {
            stream,
            started: Instant::now(),
            limit,
        }
    }

    fn remaining(&self) -> io::Result<Duration> {
        let remaining = self.limit.saturating_sub(self.started.elapsed());
        if remaining.is_zero() {
            return Err(io::Error::from(io::ErrorKind::TimedOut));
        }
        Ok(remaining)
    }
}

impl Read for Deadline<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(Some(self.remaining()?))?;
        self.stream.read(buffer)
    }
}

impl Write for Deadline<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(Some(self.remaining()?))?;
        self.stream.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn peer_waiting(stream: &TcpStream) -> bool {
    match stream.peek(&mut [0_u8; 1]) {
        Ok(_) => true,
        Err(error) => matches!(
            error.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
        ),
    }
}

fn await_reply(
    answers: &Receiver<Reply>,
    stream: &TcpStream,
    timeout: Duration,
) -> Result<Reply, RecvTimeoutError> {
    let started = Instant::now();
    loop {
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(RecvTimeoutError::Timeout);
        }
        match answers.recv_timeout(remaining.min(PEER_POLL)) {
            Ok(reply) => return Ok(reply),
            Err(RecvTimeoutError::Timeout) if peer_waiting(stream) => {}
            Err(RecvTimeoutError::Disconnected | RecvTimeoutError::Timeout) => {
                return Err(RecvTimeoutError::Disconnected);
            }
        }
    }
}

fn reject_wait(
    stream: &mut TcpStream,
    peer: SocketAddr,
    timeout: Duration,
    events: &Sender<Event>,
    slot: ConnectionSlot,
) {
    let response = Response::<Vec<u8>>::Unavailable(Unavailable::ScannerBusy);
    let written = write_response(&mut Deadline::new(stream, timeout), &response);
    let text = match written {
        Ok(()) => format!("{peer} job request wait expired 503 ScannerBusy"),
        Err(error) => format!("{peer} job request wait expired, write failed: {error}"),
    };
    connection_line(events, text, slot);
}

fn answer(
    mut stream: TcpStream,
    peer: SocketAddr,
    config: Config,
    events: &Sender<Event>,
    slot: ConnectionSlot,
) {
    let request = match read_request(
        &mut Deadline::new(&mut stream, config.request_timeout),
        config.limits,
    ) {
        Ok(request) => request,
        Err(error) => {
            let text = match refusal(error) {
                Some(refusal) => {
                    let (code, _) = refusal_status(refusal);
                    let written = write_refusal(
                        &mut Deadline::new(&mut stream, config.write_timeout),
                        refusal,
                    )
                    .err()
                    .map_or_else(String::new, |failure| format!(", write failed: {failure}"));
                    format!("{peer} unreadable request {error:?} {code}{written}")
                }
                None => format!("{peer} request ended: {error:?}"),
            };
            return connection_line(events, text, slot);
        }
    };
    if let Err(error) = stream.set_read_timeout(Some(PEER_CHECK)) {
        return connection_line(events, format!("{peer} timeouts failed: {error}"), slot);
    }
    let (reply, answers) = mpsc::channel();
    let escl = escl_request(&request);
    let (created, starter) = if matches!(escl, Request::CreateJob(Ok(_))) {
        let (created, starter) = mpsc::channel();
        (Some(created), Some(starter))
    } else {
        (None, None)
    };
    let job = matches!(escl, Request::CreateJob(_) | Request::Malformed).then(|| JobRequest {
        client: format!(
            "client {:?}, type {:?}",
            request.user_agent.as_deref().unwrap_or("unnamed"),
            request.content_type.as_deref().unwrap_or("none")
        ),
        body: String::from_utf8_lossy(&request.body)
            .chars()
            .take(BODY_EXCERPT)
            .collect(),
    });
    let responder = Responder {
        line: format!(
            "{peer} {} {}",
            request.method.escape_debug(),
            request.target.escape_debug()
        ),
        job,
        reply,
        starter,
    };
    if events
        .send(Event::Request {
            request: escl,
            responder,
            slot: slot.clone(),
        })
        .is_err()
    {
        return;
    }
    let mut reply = match await_reply(&answers, &stream, config.write_timeout) {
        Ok(reply) => reply,
        Err(error) => {
            let job_timed_out = error == RecvTimeoutError::Timeout && created.is_some();
            drop(answers);
            drop(created);
            if job_timed_out {
                reject_wait(&mut stream, peer, config.write_timeout, events, slot);
            }
            return;
        }
    };
    let written = reply.write_to(&mut Deadline::new(&mut stream, config.write_timeout));
    if let Err(error) = written {
        return connection_line(events, format!("{peer} write failed: {error}"), slot);
    }
    if matches!(reply.response, Response::Created(_))
        && let Some(created) = created
    {
        let _ = created.send(());
    }
}

fn accept<'scope>(
    scope: &'scope Scope<'scope, '_>,
    listener: &TcpListener,
    config: Config,
    events: &Sender<Event>,
) {
    let mut slots: Vec<Receiver<Infallible>> = Vec::with_capacity(CONNECTIONS_PER_LISTENER);
    loop {
        match listener.accept() {
            Ok((stream, peer)) => {
                slots.retain(|slot| slot.try_recv() == Err(TryRecvError::Empty));
                if slots.len() >= CONNECTIONS_PER_LISTENER {
                    continue;
                }
                let (slot, held) = mpsc::channel();
                slots.push(held);
                let messages = events.clone();
                let handler_slot = slot.clone();
                let spawned = thread::Builder::new()
                    .name("vensd request".to_owned())
                    .spawn_scoped(scope, move || {
                        answer(stream, peer, config, &messages, handler_slot);
                    });
                if let Err(error) = spawned {
                    connection_line(
                        events,
                        format!("a request thread couldn't start: {error}"),
                        slot,
                    );
                }
            }
            Err(error) => {
                line(events, format!("accept failed: {error}"));
                thread::sleep(ACCEPT_BACKOFF);
            }
        }
    }
}

fn now(started: Instant) -> Moment {
    Moment::from_millis(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX))
}

fn start_job<'scope, S: Networks>(
    scope: &'scope Scope<'scope, '_>,
    networks: &mut S,
    target: Ipv4Addr,
    mut report: ToOwner,
) {
    let Some(mut network) = networks.network() else {
        return report.report(JobEvent::Refused {
            refusal: Refusal::Unreachable,
            detail: "no network for the job".to_owned(),
        });
    };
    let events = report.events.clone();
    let spawned = thread::Builder::new()
        .name("vensd job".to_owned())
        .spawn_scoped(scope, move || run_job(&mut network, target, &mut report));
    if let Err(error) = spawned {
        let _ = events.send(Event::Job(JobEvent::Refused {
            refusal: Refusal::Unreachable,
            detail: format!("the job thread couldn't start: {error}"),
        }));
    }
}

fn page_line(side: Side, page: &[u8]) -> String {
    match (frame_size(page), components(page)) {
        (Ok(frame), Ok(count)) => format!(
            "page {side:?}: {}x{}, components {count}",
            frame.width, frame.height
        ),
        (Err(error), _) | (Ok(_), Err(error)) => {
            format!("page {side:?}: unreadable frame header {error:?}")
        }
    }
}

fn reason<P>(response: &Response<P>) -> String {
    match response {
        Response::Conflict(conflict) => format!(" {conflict:?}"),
        Response::Unavailable(unavailable) => format!(" {unavailable:?}"),
        Response::Capabilities(_)
        | Response::Status(_)
        | Response::Created(_)
        | Response::Page(_)
        | Response::Deleted
        | Response::NotFound
        | Response::MethodNotAllowed(_)
        | Response::BadRequest => String::new(),
    }
}

type OwnerInput = Input<Responder, Vec<u8>>;

fn to_input<L: Log>(event: Event, log: &mut L) -> Option<OwnerInput> {
    let input = match event {
        Event::Request {
            request,
            responder,
            slot,
        } => {
            drop(slot);
            Input::Request { request, responder }
        }
        Event::Job(JobEvent::Reserved) => {
            log.record("job reserved the scanner");
            Input::Reserved
        }
        Event::Job(JobEvent::Abandoned { detail }) => {
            let detail = detail.map_or_else(String::new, |detail| format!(" ({detail})"));
            log.record(&format!("job client left before the scan{detail}"));
            Input::Abandoned
        }
        Event::Job(JobEvent::Refused { refusal, detail }) => {
            log.record(&format!("job refused: {refusal:?} ({detail})"));
            Input::Refused(refusal)
        }
        Event::Job(JobEvent::Page { side, page }) => {
            log.record(&page_line(side, &page));
            Input::Page { side, page }
        }
        Event::Transfer { id, returned } => Input::PageWritten { id, returned },
        Event::ObservationWritten {
            id,
            observation,
            success,
        } => Input::ObservationWritten {
            id,
            observation,
            success,
        },
        Event::Job(JobEvent::Finished { ending, detail }) => {
            let detail = detail.map_or_else(String::new, |detail| format!(" ({detail})"));
            log.record(&format!("job finished: {ending:?}{detail}"));
            Input::Finished(ending)
        }
        Event::Line(text, slot) => {
            log.record(&text);
            drop(slot);
            return None;
        }
    };
    Some(input)
}

fn respond<L: Log>(
    responder: &Responder,
    reply: Reply,
    pending: &mut PendingReplies,
    log: &mut L,
) -> Option<Event> {
    let (code, _) = status(&reply.response);
    let reason = reason(&reply.response);
    pending.track(&reply.acknowledge);
    if let Err(mut undelivered) = responder.reply.send(reply) {
        log.record(&format!("{} response receiver closed", responder.line));
        return undelivered.0.completion(false).map(|(_, event)| event);
    }
    let client = responder
        .job
        .as_ref()
        .map_or_else(String::new, |job| format!(" {}", job.client));
    log.record(&format!("{} {code}{reason}{client}", responder.line));
    if let (400..=599, Some(job)) = (code, &responder.job) {
        log.record(&format!("{} body {:?}", responder.line, job.body));
    }
    None
}

fn own<'scope, S: Networks, L: Log>(
    scope: &'scope Scope<'scope, '_>,
    inbox: &Receiver<Event>,
    events: &Sender<Event>,
    networks: &mut S,
    worker: Option<&Sender<ToOwner>>,
    config: Config,
    log: &mut L,
) {
    let epoch = Instant::now();
    let mut bridge = Bridge::<Responder, Vec<u8>, QUEUE>::new(config.uuid, config.seed);
    let mut pending = PendingReplies::default();
    while let Some(event) = pending.next(inbox) {
        pending.finish(&event);
        let Some(mut input) = to_input(event, log) else {
            continue;
        };
        let mut starter = if let Input::Request { responder, .. } = &mut input {
            responder.starter.take()
        } else {
            None
        };
        let (next, effects) = bridge.handle(input, now(epoch));
        bridge = next;
        for effect in effects {
            let follow_up = match effect {
                Effect::Reply {
                    responder,
                    response,
                } => respond(
                    &responder,
                    Reply {
                        response,
                        acknowledge: Acknowledge::None,
                    },
                    &mut pending,
                    log,
                ),
                Effect::Transfer {
                    responder,
                    id,
                    page,
                } => respond(
                    &responder,
                    Reply {
                        response: Response::Page(page),
                        acknowledge: Acknowledge::Page {
                            id,
                            events: events.clone(),
                        },
                    },
                    &mut pending,
                    log,
                ),
                Effect::Observation {
                    responder,
                    id,
                    observation,
                } => respond(
                    &responder,
                    Reply {
                        response: Response::Conflict(observation.conflict()),
                        acknowledge: Acknowledge::Observation {
                            id,
                            observation,
                            events: events.clone(),
                        },
                    },
                    &mut pending,
                    log,
                ),
                Effect::Start(_) => {
                    let Some(created) = starter.take() else {
                        let _ = events.send(Event::Job(JobEvent::Abandoned { detail: None }));
                        continue;
                    };
                    let report = ToOwner {
                        events: events.clone(),
                        created,
                    };
                    if let Some(worker) = worker {
                        if let Err(mut dropped) = worker.send(report) {
                            dropped.0.report(JobEvent::Refused {
                                refusal: Refusal::Unreachable,
                                detail: "the button worker stopped".to_owned(),
                            });
                        }
                    } else {
                        start_job(scope, networks, config.target, report);
                    }
                    None
                }
            };
            if let Some(event) = follow_up {
                pending.finish(&event);
                if let Some(input) = to_input(event, log) {
                    (bridge, _) = bridge.handle(input, now(epoch));
                }
            }
        }
    }
}

/// Serves eSCL clients on the listener and runs each job on a network from `networks`.
///
/// One thread owns the bridge state, and the others only send it events: each accepted request, and each step of the running job.
pub fn serve<S: Networks, L: Log>(listeners: &[TcpListener], networks: S, config: Config, log: L) {
    serve_configured(listeners, networks, config, log, None);
}

/// Serves eSCL and optionally starts a single worker for HTTP jobs and the Scan button.
pub fn serve_configured<S: Networks, L: Log>(
    listeners: &[TcpListener],
    mut networks: S,
    config: Config,
    mut log: L,
    capture: Option<Capture>,
) {
    let (events, inbox) = mpsc::channel();
    thread::scope(|scope| {
        let worker = if let Some(capture) = capture {
            let (jobs, work) = mpsc::channel();
            let messages = events.clone();
            let started = thread::Builder::new()
                .name("vensd scanner".to_owned())
                .spawn_scoped(scope, move || {
                    button::run(
                        capture.network,
                        config.target,
                        &capture.folder,
                        &work,
                        |text| {
                            line(&messages, text.to_owned());
                        },
                    );
                });
            if let Err(error) = started {
                log.record(&format!("the scanner worker couldn't start: {error}"));
                return;
            }
            Some(jobs)
        } else {
            None
        };
        for listener in listeners {
            let acceptor_events = events.clone();
            let spawned = thread::Builder::new()
                .name("vensd acceptor".to_owned())
                .spawn_scoped(scope, move || {
                    accept(scope, listener, config, &acceptor_events);
                });
            if let Err(error) = spawned {
                line(&events, format!("an acceptor couldn't start: {error}"));
            }
        }
        own(
            scope,
            &inbox,
            &events,
            &mut networks,
            worker.as_ref(),
            config,
            &mut log,
        );
    });
}

#[cfg(test)]
mod tests {
    use std::net::Shutdown;

    use super::{
        Acknowledge, Duration, Event, Ipv4Addr, Log, Observation, PendingReplies, Reply, Request,
        Responder, Response, TcpListener, TcpStream, TryRecvError, Uuid, mpsc, peer_waiting,
        respond,
    };

    struct Ignore;

    impl Log for Ignore {
        fn record(&mut self, _: &str) {}
    }

    #[test]
    fn a_partial_http_write_returns_the_entire_page_once() {
        let id = Uuid::from_bytes([7; 16]);
        let page = [0xff, 0xd8, 42, 0xff, 0xd9].to_vec();
        let mut full = Vec::new();
        assert!(super::write_response(&mut full, &Response::Page(page.clone())).is_ok());
        for length in 0..=full.len() {
            let (events, inbox) = mpsc::channel();
            let mut reply = Reply {
                response: Response::Page(page.clone()),
                acknowledge: Acknowledge::Page { id, events },
            };
            let mut sent = vec![0; length];
            let written = reply.write_to(&mut sent.as_mut_slice());
            assert_eq!(written.is_ok(), length == full.len());
            assert!(full.starts_with(&sent));
            drop(reply);
            let expected = (length < full.len()).then(|| page.clone());
            assert!(
                matches!(inbox.try_recv(),
                    Ok(Event::Transfer { id: job, returned }) if job == id && returned == expected
                ),
                "write stopped at byte {length}"
            );
            assert!(matches!(inbox.try_recv(), Err(TryRecvError::Disconnected)));
        }
    }

    #[test]
    fn a_closed_reply_receiver_returns_the_page_to_the_current_owner_turn() {
        let (replies, receiver) = mpsc::channel();
        drop(receiver);
        let (events, inbox) = mpsc::channel();
        let id = Uuid::from_bytes([3; 16]);
        let returned = respond(
            &Responder {
                line: String::new(),
                job: None,
                reply: replies,
                starter: None,
            },
            Reply {
                response: Response::Page([1, 2].to_vec()),
                acknowledge: Acknowledge::Page { id, events },
            },
            &mut PendingReplies::default(),
            &mut Ignore,
        );
        assert!(
            matches!(returned, Some(Event::Transfer { id: job, returned: Some(page) }) if job == id && page == [1, 2])
        );
        assert!(matches!(inbox.try_recv(), Err(TryRecvError::Disconnected)));
    }

    #[test]
    fn a_write_half_close_leaves_the_peer_available_for_a_reply() {
        let observed = (|| {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
            let client = TcpStream::connect(listener.local_addr().ok()?).ok()?;
            let (stream, _) = listener.accept().ok()?;
            stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
            client.shutdown(Shutdown::Write).ok()?;
            let eof = stream.peek(&mut [0_u8; 1]).ok()?;
            Some((eof, peer_waiting(&stream)))
        })();
        assert_eq!(observed, Some((0, true)));
    }

    #[test]
    fn dependent_requests_wait_for_writes_without_delaying_other_requests() {
        use vens_escl::bridge::FeederFault;

        for observation in [
            Observation::NoPaper,
            Observation::Feeder(FeederFault::Jam),
            Observation::Feeder(FeederFault::CoverOpen),
            Observation::Feeder(FeederFault::DoubleFeed),
        ] {
            for written in [false, true] {
                check_reply_order(observation, written);
            }
        }
    }

    fn check_reply_order(observation: Observation, written: bool) {
        let id = Uuid::from_bytes([3; 16]);
        let (traffic, inbox) = mpsc::channel();
        let request = |request| Event::Request {
            request,
            responder: Responder {
                line: String::new(),
                job: None,
                reply: mpsc::channel().0,
                starter: None,
            },
            slot: mpsc::channel().0,
        };
        let mut pending = PendingReplies::default();
        let (replies, receiver) = mpsc::channel();
        let responder = Responder {
            line: String::new(),
            job: None,
            reply: replies,
            starter: None,
        };
        for reply in [
            Reply {
                response: Response::Page([7].to_vec()),
                acknowledge: Acknowledge::Page {
                    id,
                    events: traffic.clone(),
                },
            },
            Reply {
                response: Response::Conflict(observation.conflict()),
                acknowledge: Acknowledge::Observation {
                    id,
                    observation,
                    events: traffic.clone(),
                },
            },
        ] {
            assert!(respond(&responder, reply, &mut pending, &mut Ignore).is_none());
        }
        for event in [
            request(Request::NextDocument(id)),
            request(Request::Status),
            request(Request::Capabilities),
        ] {
            assert!(traffic.send(event).is_ok());
        }
        assert!(
            receiver
                .try_recv()
                .is_ok_and(|mut page| page.write_to(&mut Vec::new()).is_ok())
        );
        if written {
            assert!(
                receiver
                    .try_recv()
                    .is_ok_and(|mut reply| reply.write_to(&mut Vec::new()).is_ok())
            );
        }
        drop(receiver);
        drop(traffic);
        assert!(matches!(
            pending.next(&inbox),
            Some(Event::Request {
                request: Request::Capabilities,
                ..
            })
        ));
        let page = pending.next(&inbox).inspect(|event| pending.finish(event));
        assert!(
            matches!(page, Some(Event::Transfer { id: delivered, returned: None }) if delivered == id)
        );
        assert!(
            matches!(pending.next(&inbox), Some(Event::Request {request: Request::NextDocument(next), ..}) if next == id)
        );
        let result = pending.next(&inbox).inspect(|event| pending.finish(event));
        assert!(matches!(
            result,
            Some(Event::ObservationWritten { id: answered, observation: sent, success })
                if answered == id && sent == observation && success == written
        ));
        assert!(matches!(
            pending.next(&inbox),
            Some(Event::Request {
                request: Request::Status,
                ..
            })
        ));
    }
}
