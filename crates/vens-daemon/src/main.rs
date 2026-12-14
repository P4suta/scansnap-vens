use std::{
    env,
    hash::{BuildHasher, RandomState},
    io::{self, Write},
    net::{Ipv4Addr, Ipv6Addr, TcpListener},
    path::PathBuf,
    process::ExitCode,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use vens_core::control::LocalTime;
use vens_daemon::{
    advertise::avahi_service,
    http::Limits,
    invocation::{self, Invocation, USAGE},
    server::{self, Capture, Config, Log, Networks},
};
use vens_escl::uuid::Uuid;
use vens_net::host::SystemNetwork;

const PROBE_INTERVAL: Duration = Duration::from_millis(500);
const DEADLINE: Duration = Duration::from_secs(30);
const LIMITS: Limits = Limits {
    head: 16_384,
    body: 8_192,
};
/// Limits how long the server waits for the full request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// Limits the time to write a page over a slow wireless link.
const WRITE_TIMEOUT: Duration = Duration::from_secs(60);
const USAGE_FAILURE: u8 = 2;

struct System;

impl Networks for System {
    type Network = SystemNetwork;

    fn network(&mut self) -> Option<SystemNetwork> {
        Some(SystemNetwork::new(PROBE_INTERVAL, DEADLINE))
    }
}

/// Derives the job identifier seed from the standard library's `RandomState`.
fn seed() -> [u8; 16] {
    let keys = RandomState::new();
    let [high, low] = [0_u8, 1].map(|input| keys.hash_one(input).to_be_bytes());
    let mut seed = [0; 16];
    for (slot, byte) in seed.iter_mut().zip(high.into_iter().chain(low)) {
        *slot = byte;
    }
    seed
}

fn since_epoch() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

fn timestamp() -> String {
    LocalTime::from_unix_seconds(since_epoch().as_secs()).map_or_else(String::new, |time| {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            time.year(),
            time.month(),
            time.day(),
            time.hour(),
            time.minute(),
            time.second()
        )
    })
}

#[derive(Default)]
struct Stderr {
    failed: bool,
}

impl Log for Stderr {
    fn record(&mut self, line: &str) {
        if !self.failed {
            self.failed = writeln!(io::stderr().lock(), "{} vensd: {line}", timestamp()).is_err();
        }
    }
}

#[cfg(windows)]
fn register_dns_sd(port: u16, uuid: Uuid, log: &mut Stderr) {
    let worker = std::thread::Builder::new().name("dns-sd".to_owned());
    if let Err(error) = worker.spawn(move || {
        let mut output = Stderr::default();
        match vens_daemon::advertise::register_with_windows(port, uuid) {
            Ok(()) => output.record("registered eSCL with the Windows responder"),
            Err(error) => output.record(&format!("can't register eSCL discovery: {error}")),
        }
    }) {
        log.record(&format!("can't start eSCL discovery: {error}"));
    }
}

/// Listens on IPv6 and IPv4 wherever the host permits.
///
/// A dual-stack IPv6 socket can occupy the IPv4 port and prevent a separate bind.
/// Hosts with IPv6-only sockets can keep both listeners.
fn bind(port: u16) -> io::Result<Vec<TcpListener>> {
    match (
        TcpListener::bind((Ipv6Addr::UNSPECIFIED, port)),
        TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)),
    ) {
        (Ok(six), Ok(four)) => Ok(Vec::from([six, four])),
        (Ok(only), Err(_)) | (Err(_), Ok(only)) => Ok(Vec::from([only])),
        (Err(error), Err(_)) => Err(error),
    }
}

fn serve(port: u16, target: Ipv4Addr, uuid: Uuid, folder: Option<PathBuf>) -> ExitCode {
    let mut log = Stderr::default();
    let capture = if let Some(folder) = folder {
        if let Err(error) = tempfile::tempfile_in(&folder) {
            log.record(&format!("can't write to {}: {error}", folder.display()));
            return ExitCode::FAILURE;
        }
        Some(Capture {
            folder,
            network: SystemNetwork::new(PROBE_INTERVAL, DEADLINE),
        })
    } else {
        None
    };
    let listeners = match bind(port) {
        Ok(listeners) => listeners,
        Err(error) => {
            log.record(&format!("can't listen on port {port}: {error}"));
            return ExitCode::FAILURE;
        }
    };
    let local = listeners
        .iter()
        .map(|listener| {
            listener
                .local_addr()
                .map_or_else(|_| format!("port {port}"), |address| address.to_string())
        })
        .collect::<Vec<_>>()
        .join(" and ");
    log.record(&format!(
        "listening on {local} as {uuid}, scanner at {target}"
    ));
    #[cfg(windows)]
    register_dns_sd(port, uuid, &mut log);
    let config = Config {
        uuid,
        seed: seed(),
        target,
        limits: LIMITS,
        request_timeout: REQUEST_TIMEOUT,
        write_timeout: WRITE_TIMEOUT,
    };
    server::serve_configured(&listeners, System, config, log, capture);
    ExitCode::FAILURE
}

fn print(text: &str) -> ExitCode {
    let mut stdout = io::stdout().lock();
    match stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn main() -> ExitCode {
    match invocation::parse(env::args_os().skip(1)) {
        Ok(Invocation::Serve { port, target, uuid }) => serve(port, target, uuid, None),
        Ok(Invocation::Capture {
            folder,
            port,
            target,
            uuid,
        }) => serve(port, target, uuid, Some(folder)),
        Ok(Invocation::AvahiService { port, uuid }) => print(&avahi_service(port, uuid)),
        Ok(Invocation::Help) => print(USAGE),
        Ok(Invocation::Version) => print(concat!("vensd ", env!("CARGO_PKG_VERSION"), "\n")),
        Err(error) => match write!(io::stderr().lock(), "vensd: {error}\n{USAGE}") {
            Ok(()) => ExitCode::from(USAGE_FAILURE),
            Err(_) => ExitCode::FAILURE,
        },
    }
}
