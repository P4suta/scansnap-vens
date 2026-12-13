use std::{
    collections::BTreeSet,
    io::{self, Write},
    path::Path,
    process::Command,
};

use super::{Image, output};

const PACKAGES: &[&str] = &[
    "vens-core",
    "vens-net",
    "vens-escl",
    "vens-daemon",
    "vens-cli",
    "vens-emulator",
];

const SHARD_SIZE: usize = 20;

pub(super) struct Target {
    file: &'static str,
    functions: Option<&'static str>,
}

const TARGETS: &[Target] = &[
    Target::file("crates/vens-core/src/job.rs"),
    Target::file("crates/vens-core/src/image.rs"),
    Target::file("crates/vens-core/src/jpeg.rs"),
    Target::file("crates/vens-core/src/scan.rs"),
    Target::file("crates/vens-core/src/command.rs"),
    Target::within(
        "crates/vens-core/src/control.rs",
        r"\b(Greeting|Reserve|ReserveReply|Release|ReleaseReply|reply_status)\b",
    ),
    Target::file("crates/vens-core/src/discovery.rs"),
    Target::file("crates/vens-core/src/keepalive.rs"),
    Target::file("crates/vens-core/src/sense.rs"),
    Target::file("crates/vens-core/src/status.rs"),
    Target::file("crates/vens-core/src/trigger.rs"),
    Target::file("crates/vens-core/src/wire.rs"),
    Target::file("crates/vens-net/src/scan.rs"),
    Target::file("crates/vens-net/src/session.rs"),
    Target::within("crates/vens-net/src/host.rs", r"\bDirectorySink\b"),
    Target::file("crates/vens-net/src/channel.rs"),
    Target::within(
        "crates/vens-net/src/operation.rs",
        r"\bReservationLiveness\b",
    ),
    Target::file("crates/vens-cli/src/command.rs"),
    Target::file("crates/vens-cli/src/invocation.rs"),
    Target::file("crates/vens-cli/src/report.rs"),
    Target::file("crates/vens-daemon/src/invocation.rs"),
    Target::file("crates/vens-daemon/src/capture.rs"),
    Target::within("crates/vens-daemon/src/button.rs", r"\bsave\b"),
    Target::file("crates/vens-daemon/src/job.rs"),
    Target::within(
        "crates/vens-daemon/src/http.rs",
        r"\b(message|write_message|write_response|status)\b",
    ),
    Target::within(
        "crates/vens-daemon/src/server.rs",
        r"\b(Reply|PendingReplies)\b",
    ),
    Target::file("crates/vens-escl/src/bridge.rs"),
    Target::file("crates/vens-escl/src/settings.rs"),
];

pub(super) fn select(name: Option<&str>) -> io::Result<Vec<&'static Target>> {
    let targets: Vec<_> = TARGETS
        .iter()
        .filter(|target| {
            name.is_none_or(|name| {
                target.file == name
                    || Path::new(target.file)
                        .file_name()
                        .is_some_and(|file| file == name)
            })
        })
        .collect();
    if targets.is_empty() {
        return Err(io::Error::other(format!(
            "unknown mutation target {}",
            name.unwrap_or_default()
        )));
    }
    Ok(targets)
}

impl Target {
    const fn file(file: &'static str) -> Self {
        Self {
            file,
            functions: None,
        }
    }

    const fn within(file: &'static str, functions: &'static str) -> Self {
        Self {
            file,
            functions: Some(functions),
        }
    }

    fn command(&self, image: &Image) -> Command {
        let mut command = image.run();
        command.args([
            "cargo",
            "mutants",
            "--in-place",
            "--no-shuffle",
            "--no-times",
            "--colors",
            "never",
            "--cargo-arg=--locked",
            "--timeout",
            "75",
            "--file",
            self.file,
        ]);
        for package in PACKAGES {
            command.args(["--test-package", package]);
        }
        if let Some(pattern) = self.functions {
            command.args(["--re", pattern]);
        }
        if self.file == "crates/vens-net/src/scan.rs" {
            command.args(["--error", "ScanError::Job(JobError::NoPaper)"]);
        }
        command
    }

    fn test(&self, image: &Image) -> io::Result<()> {
        let list = output(self.command(image).arg("--list"))?;
        let mutants: Vec<_> = list.lines().collect();
        let prefix = format!("{}:", self.file);
        if mutants.is_empty()
            || mutants.iter().any(|name| !name.starts_with(&prefix))
            || mutants.iter().collect::<BTreeSet<_>>().len() != mutants.len()
        {
            return Err(io::Error::other(format!(
                "invalid mutation inventory for {}",
                self.file
            )));
        }
        let shards = mutants.len().div_ceil(SHARD_SIZE);
        let mut caught = 0_usize;
        let mut failed = false;
        for index in 0..shards {
            let expected: BTreeSet<_> = mutants
                .iter()
                .copied()
                .skip(index)
                .step_by(shards)
                .collect();
            let shard = format!("{index}/{shards}");
            let label = format!("mutants {} {shard}", self.file);
            let mut command = self.command(image);
            command.args([
                "--caught",
                "--unviable",
                "--sharding",
                "round-robin",
                "--shard",
                &shard,
            ]);
            match image.checked_log(&label, &mut command, |log| complete(log, &expected)) {
                Ok(log) => {
                    caught = caught.saturating_add(
                        log.lines()
                            .filter(|line| line.starts_with("caught "))
                            .count(),
                    );
                }
                Err(error) => {
                    failed = true;
                    writeln!(io::stderr().lock(), "{label} failed with {error}")?;
                }
            }
        }
        if failed {
            return Err(io::Error::other(format!(
                "incomplete mutation testing for {}",
                self.file
            )));
        }
        if caught == 0 {
            return Err(io::Error::other(format!(
                "no viable mutations in {}",
                self.file
            )));
        }
        writeln!(
            io::stderr().lock(),
            "{} reported {caught} caught and {} unviable",
            self.file,
            mutants.len().saturating_sub(caught)
        )
    }
}

fn complete(log: &str, expected: &BTreeSet<&str>) -> bool {
    let mut remaining = expected.clone();
    let count = expected.len();
    let noun = if count == 1 { "mutant" } else { "mutants" };
    let mut lines = log.lines();
    let found = format!("Found {count} {noun} to test");
    if lines.next() != Some(found.as_str()) || lines.next() != Some("ok       Unmutated baseline") {
        return false;
    }
    let summary = lines.next_back();
    let mut caught = 0_usize;
    for line in lines {
        let Some((status, name)) = line.split_once(' ') else {
            return false;
        };
        if !remaining.remove(name.trim()) {
            return false;
        }
        match status {
            "caught" => caught = caught.saturating_add(1),
            "unviable" => {}
            _ => return false,
        }
    }
    let unviable = count.saturating_sub(caught);
    let totals = match (caught, unviable) {
        (0, _) => format!("{unviable} unviable"),
        (_, 0) => format!("{caught} caught"),
        _ => format!("{caught} caught, {unviable} unviable"),
    };
    let expected_summary = format!("{count} {noun} tested: {totals}");
    remaining.is_empty() && summary == Some(expected_summary.as_str())
}

fn completed_tests(log: &str) -> bool {
    let mut lines = log.lines().filter(|line| !line.is_empty());
    let mut tested = false;
    while let Some(start) = lines.next() {
        let Some(count) = start
            .strip_prefix("running ")
            .and_then(|text| text.split_once(' '))
            .and_then(|(n, _)| n.parse::<usize>().ok())
        else {
            return false;
        };
        let noun = if count == 1 { "test" } else { "tests" };
        if start != format!("running {count} {noun}") {
            return false;
        }
        let mut passed = 0_usize;
        let mut ignored = 0_usize;
        for _ in 0..count {
            match lines.next() {
                Some(line) if line.starts_with("test ") && line.ends_with(" ... ok") => {
                    passed = passed.saturating_add(1);
                    tested = true;
                }
                // The full gate runs the exhaustive test before mutation testing.
                Some(line)
                    if line
                        .starts_with("test bridge::transfer::explore_transfers ... ignored, ") =>
                {
                    ignored = ignored.saturating_add(1);
                }
                _ => return false,
            }
        }
        let summary = format!(
            "test result: ok. {passed} passed; 0 failed; {ignored} ignored; 0 measured; 0 filtered out; finished in "
        );
        if !lines
            .next()
            .is_some_and(|line| line.starts_with(&summary) && line.ends_with('s'))
        {
            return false;
        }
    }
    tested
}

pub(super) fn run(image: &Image, targets: &[&Target]) -> io::Result<()> {
    let mut baseline = image.run();
    baseline.args(["cargo", "test", "--locked"]);
    for package in PACKAGES {
        baseline.args(["-p", package]);
    }
    image.checked_log("caller tests", &mut baseline, completed_tests)?;

    let mut failed = false;
    for target in targets {
        if let Err(error) = target.test(image) {
            failed = true;
            writeln!(io::stderr().lock(), "{error}")?;
        }
    }
    if failed {
        return Err(io::Error::other("mutation testing failed"));
    }
    Ok(())
}
