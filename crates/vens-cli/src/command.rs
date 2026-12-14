use std::{
    fmt::Display,
    fs::{self, File},
    io::{self, BufWriter, Write},
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};

use vens_core::control::LocalTime;
use vens_net::{
    host::{DirectorySink, SinkError},
    network::{Network, RecordingNetwork},
    operation::{self, ScanRun},
    trace::Event,
};

use crate::{
    invocation::{Invocation, UsageError},
    report,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Success,
    Failure,
    Usage,
}

/// The text for standard output, the text for standard error, and the exit status of one invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub exit: Exit,
}

impl Output {
    fn success(stdout: String) -> Self {
        Self {
            stdout,
            stderr: String::new(),
            exit: Exit::Success,
        }
    }

    fn failure(message: &str) -> Self {
        Self {
            stdout: String::new(),
            stderr: problem(message),
            exit: Exit::Failure,
        }
    }

    fn remove_empty_folder(&mut self, folder: &Path) {
        if let Err(error) = fs::remove_dir(folder) {
            self.stderr.push_str(&problem(&format!(
                "couldn't remove the scan folder {}: {error}",
                folder.display()
            )));
        }
    }
}

fn problem(message: &str) -> String {
    format!("vens: {message}\n")
}

/// Shows a usage problem followed by the usage.
#[must_use]
pub fn usage_failure(error: &UsageError) -> Output {
    Output {
        stdout: String::new(),
        stderr: format!(
            "{}{}",
            problem(&report::usage_error(error)),
            report::usage()
        ),
        exit: Exit::Usage,
    }
}

/// Runs one command and collects its output and exit status.
pub fn run<N>(mut network: N, invocation: Invocation) -> Output
where
    N: Network,
    N::Error: Display,
{
    match invocation {
        Invocation::Help => Output::success(report::usage().to_owned()),
        Invocation::Version => Output::success(format!("vens {}\n", env!("CARGO_PKG_VERSION"))),
        Invocation::Discover { target } => match operation::discover(&mut network, target) {
            Ok(reply) => Output::success(report::found(&reply)),
            Err(failure) => Output::failure(&report::failure(&failure)),
        },
        Invocation::Status { target } => match operation::status(&mut network, target) {
            Ok(state) => Output::success(report::state(&state)),
            Err(failure) => Output::failure(&report::failure(&failure)),
        },
        Invocation::Scan {
            directory,
            target,
            trace,
        } => scan(network, &directory, target, trace.as_deref()),
    }
}

/// Names the subfolder of one scan after its time, so a later scan never meets its files.
fn subfolder(directory: &Path, time: LocalTime) -> PathBuf {
    directory.join(format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        time.year(),
        time.month(),
        time.day(),
        time.hour(),
        time.minute(),
        time.second()
    ))
}

fn create_trace(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const PRIVATE_TRACE_MODE: u32 = 0o600;
        options.mode(PRIVATE_TRACE_MODE);
    }
    options.open(path)
}

fn scan<N>(mut network: N, directory: &Path, target: Ipv4Addr, trace: Option<&Path>) -> Output
where
    N: Network,
    N::Error: Display,
{
    let time = match network.local_time() {
        Ok(time) => time,
        Err(error) => {
            return Output::failure(&format!(
                "the system clock can't name the scan ({error}); set the date and time"
            ));
        }
    };
    let folder = subfolder(directory, time);
    if let Err(error) = fs::create_dir_all(directory) {
        return Output::failure(&format!(
            "the folder {} couldn't be created: {error}",
            directory.display()
        ));
    }
    if let Err(error) = fs::create_dir(&folder) {
        let advice = if error.kind() == io::ErrorKind::AlreadyExists {
            "\nWait one second and retry, or choose a different folder."
        } else {
            ""
        };
        return Output::failure(&format!(
            "the folder {} couldn't be created: {error}{advice}",
            folder.display()
        ));
    }
    let mut sink = DirectorySink::new(folder.clone());
    let (run, trace_failure) = match trace.map(|path| (path, create_trace(path))) {
        None => (operation::scan(&mut network, target, &mut sink), None),
        Some((path, Err(error))) => {
            let path = path.display();
            let message = if error.kind() == io::ErrorKind::AlreadyExists {
                format!("{path} already exists.\nChoose a new file for --trace.")
            } else {
                format!("the trace {path} couldn't be created: {error}")
            };
            let mut output = Output::failure(&message);
            output.remove_empty_folder(&folder);
            return output;
        }
        Some((path, Ok(file))) => {
            let (run, failure) = traced(network, file, |recording| {
                operation::scan(recording, target, &mut sink)
            });
            (run, failure.map(|error| (path, error)))
        }
    };
    let mut output = scan_output(&run, sink.written(), &folder, trace_failure);
    if sink.written().is_empty() {
        output.remove_empty_folder(&folder);
    }
    output
}

/// Runs the work on a recording network and streams every event to the file as it happens.
fn traced<N: Network, R>(
    network: N,
    file: impl Write + Send,
    work: impl FnOnce(&mut RecordingNetwork<N>) -> R,
) -> (R, Option<io::Error>) {
    let (events, log) = mpsc::channel::<Event>();
    let mut written = Ok(());
    let result = thread::scope(|scope| {
        let outcome = &mut written;
        scope.spawn(move || {
            let mut writer = BufWriter::new(file);
            *outcome = log
                .iter()
                .try_for_each(|event| writeln!(writer, "{event}").and_then(|()| writer.flush()));
        });
        let mut recording = RecordingNetwork::new(network, events);
        let result = work(&mut recording);
        drop(recording);
        result
    });
    (result, written.err())
}

/// Reports the scan outcome, saved files, and any trace failure.
#[must_use]
pub fn scan_output<E: Display>(
    run: &ScanRun<E, SinkError>,
    written: &[PathBuf],
    folder: &Path,
    trace_failure: Option<(&Path, io::Error)>,
) -> Output {
    let mut stdout = report::paths(written);
    let mut stderr = String::new();
    let mut exit = Exit::Success;
    match &run.outcome {
        Ok(scanned) if scanned.sheets > 0 => {
            stdout = report::scanned(scanned, written);
        }
        Ok(_) => {
            stderr.push_str(&problem(report::no_sheet()));
            exit = Exit::Failure;
        }
        Err(failure) => {
            stderr.push_str(&problem(&report::failure(failure)));
            exit = Exit::Failure;
        }
    }
    if !written.is_empty() && (run.outcome.is_err() || trace_failure.is_some()) {
        stderr.push_str(&problem(&report::saved_images(
            &run.outcome,
            folder,
            written.len(),
        )));
    }
    if let Some(error) = &run.keepalive_failure {
        stderr.push_str(&problem(&format!("the keepalive failed: {error}")));
    }
    if let Some((path, error)) = trace_failure {
        stderr.push_str(&problem(&format!(
            "the trace {} stopped early: {error}",
            path.display()
        )));
        exit = Exit::Failure;
    }
    Output {
        stdout,
        stderr,
        exit,
    }
}

#[cfg(test)]
mod tests {
    use super::{Ipv4Addr, io, operation, traced};
    use vens_emulator::network::FixtureNetwork;
    use vens_net::trace;

    #[test]
    fn a_short_trace_writer_returns_its_error_without_interrupting_discovery() {
        let fixture = include_str!("../../../fixtures/emulator/traces/empty-chute.trace");
        let result = trace::parse(fixture)
            .ok()
            .and_then(FixtureNetwork::new)
            .map(|network| {
                let mut storage = [0; 1];
                let (reply, failure) = traced(network, storage.as_mut_slice(), |recording| {
                    operation::discover(recording, Ipv4Addr::BROADCAST)
                });
                (reply.is_ok(), failure.map(|error| error.kind()))
            });
        assert_eq!(result, Some((true, Some(io::ErrorKind::WriteZero))));
    }
}
