mod capture;
mod command;
mod dependencies;
mod fixture;
mod process;
mod release;
mod task;
mod verification;

use std::{
    env, fmt,
    io::{self, Write},
    process::ExitCode,
};

use capture::CaptureError;
use command::Command;
use task::{TaskError, UsageError};

enum Failure {
    Usage(UsageError),
    Task(TaskError),
    Capture(CaptureError),
    Verification(io::Error),
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(error) => error.fmt(formatter),
            Self::Task(error) => error.fmt(formatter),
            Self::Capture(error) => error.fmt(formatter),
            Self::Verification(error) => error.fmt(formatter),
        }
    }
}

fn run() -> Result<(), Failure> {
    match Command::parse(env::args().skip(1)).map_err(Failure::Usage)? {
        Command::Gate(task) => task::execute(task, &mut process::Host).map_err(Failure::Task),
        Command::Verify { candidate } => {
            let check_source =
                || verification::check_source(candidate.as_deref()).map_err(Failure::Verification);
            check_source()?;
            task::execute(task::Task::Check, &mut process::Host).map_err(Failure::Task)?;
            check_source()?;
            verification::all().map_err(Failure::Verification)?;
            check_source()
        }
        Command::Prove(name) => verification::prove(name.as_deref()).map_err(Failure::Verification),
        Command::Mutants(file) => {
            verification::mutants(file.as_deref()).map_err(Failure::Verification)
        }
        Command::RedactCapture { raw, fixture } => {
            capture::redact_capture(&raw, &fixture).map_err(Failure::Capture)
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => {
            let _ = writeln!(io::stderr().lock(), "{failure}");
            ExitCode::FAILURE
        }
    }
}
