mod mutations;
mod proof;

use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const ROOT: &str = "target/scan-verification";
const SHA256_HEX_LENGTH: usize = 64;
const COMMIT_HEX_LENGTH: usize = 40;
const TRANSFER_TEST: &str = "bridge::transfer::explore_transfers";

struct Image {
    id: String,
    reference: String,
    cache: PathBuf,
    _lock: File,
}

fn output(command: &mut Command) -> io::Result<String> {
    let result = command.output()?;
    if !result.status.success() {
        let mut log = io::stderr().lock();
        log.write_all(&result.stdout)?;
        log.write_all(&result.stderr)?;
        return Err(io::Error::other(format!(
            "{command:?} failed with {}",
            result.status
        )));
    }
    String::from_utf8(result.stdout).map_err(io::Error::other)
}

impl Image {
    fn build() -> io::Result<Self> {
        fs::create_dir_all(ROOT)?;
        let lock = File::create(format!("{ROOT}/run.lock"))?;
        lock.try_lock().map_err(io::Error::other)?;
        let digest = output(Command::new("docker").args([
            "buildx",
            "build",
            "--load",
            "--quiet",
            "--provenance=false",
            "--resource",
            "memory=4g",
            "--resource",
            "memory-swap=4g",
            "--resource",
            "cpu-quota=200000",
            "--resource",
            "cpu-period=100000",
            "--file",
            "verification/scan/Dockerfile",
            ".",
        ]))?;
        let id = digest.trim();
        let Some(hash) = id.strip_prefix("sha256:").filter(|hash| {
            hash.len() == SHA256_HEX_LENGTH && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
        }) else {
            return Err(io::Error::other("missing verification image digest"));
        };
        let cache = Path::new(ROOT).join(hash);
        fs::create_dir_all(&cache)?;
        let reference = format!("scansnap-vens-verification:{hash}-{}", std::process::id());
        output(Command::new("docker").args(["image", "tag", id, &reference]))?;
        Ok(Self {
            id: id.to_owned(),
            reference,
            cache,
            _lock: lock,
        })
    }

    fn run(&self) -> Command {
        self.run_in("/work")
    }

    fn run_in(&self, directory: &str) -> Command {
        let mut command = Command::new("docker");
        command
            .args([
                "run",
                "--pull=never",
                "--rm",
                "--init",
                "--network=none",
                "--cpus=2",
                "--memory=4g",
                "--memory-swap=4g",
                "--pids-limit=256",
                "--workdir",
                directory,
            ])
            .arg(&self.reference);
        command
    }

    fn verify_recordings(&self) -> io::Result<()> {
        let mut command = self.run();
        command.args([
            "cargo",
            "test",
            "--locked",
            "--release",
            "-p",
            "scan-specification",
            "--lib",
            "--",
            "--include-ignored",
        ]);
        self.checked_log("recording substitutions", &mut command, |log| {
            const CHECK: &str = "test rules::specification::recordings::recorded_requests_status_words_and_image_ids_reject_substitutions ... ok";
            completed_tests(log)
                && log.lines().filter(|line| line.starts_with("running ")).count() == 1
                && log.lines().filter(|line| *line == CHECK).count() == 1
                && !log.contains(" ... ignored")
        })?;
        Ok(())
    }

    fn checked_log(
        &self,
        label: &str,
        command: &mut Command,
        complete: impl Fn(&str) -> bool,
    ) -> io::Result<String> {
        let path = self
            .cache
            .join(format!("{}.log", label.replace(['/', ':'], "-")));
        let footer = format!("\n# Completed {label} for {}\n", self.id);
        if let Ok(cached) = fs::read_to_string(&path)
            && let Some(log) = cached.strip_suffix(&footer)
            && complete(log)
        {
            writeln!(io::stderr().lock(), "Reused {label}")?;
            return Ok(log.to_owned());
        }
        let log = output(command)?;
        if !complete(&log) {
            return Err(incomplete(label, &log));
        }
        let temporary = path.with_extension("partial");
        write!(File::create(&temporary)?, "{log}{footer}")?;
        fs::rename(temporary, path)?;
        writeln!(io::stderr().lock(), "Verified {label}")?;
        Ok(log)
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["image", "rm", &self.reference])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn incomplete(label: &str, log: &str) -> io::Error {
    let mut message = format!("incomplete {label}");
    if label.starts_with("proof ") {
        let mut lines = log.lines().map(str::trim);
        while let Some(line) = lines.next() {
            if line == "- Status: UNSATISFIABLE"
                && let Some(case) = lines
                    .next()
                    .and_then(|line| line.strip_prefix("- Description: "))
            {
                message.push_str("\nKani couldn't reach ");
                message.push_str(case);
                message.push('.');
            }
        }
    }
    io::Error::other(message)
}

pub(crate) fn prove(name: Option<&str>) -> io::Result<()> {
    match name {
        None => proof::verify(&Image::build()?, proof::PACKAGES),
        Some(package) if proof::PACKAGES.contains(&package) => {
            proof::verify(&Image::build()?, &[package])
        }
        Some(name) => proof::select(name)?.check(&Image::build()?),
    }
}

pub(crate) fn mutants(file: Option<&str>) -> io::Result<()> {
    let targets = mutations::select(file)?;
    mutations::run(&Image::build()?, &targets)
}

pub(crate) fn check_source(candidate: Option<&str>) -> io::Result<()> {
    let Some(source) = candidate else {
        return Ok(());
    };
    let head = output(Command::new("git").args(["rev-parse", "--verify", "HEAD"]))?;
    if source.len() != COMMIT_HEX_LENGTH || source != head.trim() {
        return Err(io::Error::other(
            "candidate must match the full HEAD commit",
        ));
    }
    let status = output(Command::new("git").args([
        "status",
        "--porcelain=v1",
        "--untracked-files=all",
        "--ignore-submodules=none",
    ]))?;
    if !status.is_empty() {
        return Err(io::Error::other("candidate requires a clean checkout"));
    }
    Ok(())
}

fn successful_tests(line: &str, passed: usize, ignored: usize) -> bool {
    let summary = format!(
        "test result: ok. {passed} passed; 0 failed; {ignored} ignored; 0 measured; 0 filtered out; finished in "
    );
    let Some((seconds, fraction)) = line
        .strip_prefix(&summary)
        .and_then(|duration| duration.strip_suffix('s'))
        .and_then(|duration| duration.split_once('.'))
    else {
        return false;
    };
    !seconds.is_empty()
        && seconds.bytes().all(|digit| digit.is_ascii_digit())
        && fraction.len() == 2
        && fraction.bytes().all(|digit| digit.is_ascii_digit())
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
        if !lines
            .next()
            .is_some_and(|line| successful_tests(line, passed, ignored))
        {
            return false;
        }
    }
    tested
}

fn explored_transfers(log: &str) -> bool {
    let mut lines = log.lines().filter(|line| !line.is_empty());
    lines.next() == Some("running 1 test")
        && lines.next() == Some(format!("test {TRANSFER_TEST} ... ok").as_str())
        && lines
            .next()
            .is_some_and(|line| successful_tests(line, 1, 0))
        && lines.next().is_none()
}

#[test]
fn only_one_complete_exploration_can_satisfy_the_transfer_check() {
    let report = format!(
        "running 1 test\ntest {TRANSFER_TEST} ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.12s\n"
    );
    assert!(explored_transfers(&report));
    for partial in [
        format!("{report}test result: FAILED"),
        format!("{report}{report}"),
        report.replace("running 1 test", ""),
        report.replace(TRANSFER_TEST, "another_test"),
        report.replace("... ok", "... ignored"),
        report.replace("0 filtered out", "1 filtered out"),
        report.replace("finished in 0.12s", ""),
    ] {
        assert!(!explored_transfers(&partial), "{partial}");
    }
}

pub(crate) fn all() -> io::Result<()> {
    let image = Image::build()?;
    proof::verify(&image, proof::PACKAGES)?;
    let mut command = image.run();
    command.args([
        "cargo",
        "test",
        "--locked",
        "-p",
        "vens-escl",
        "--lib",
        "--",
        "--ignored",
        "--exact",
        TRANSFER_TEST,
    ]);
    image.checked_log("transfer exploration", &mut command, explored_transfers)?;
    mutations::run(&image, &mutations::select(None)?)
}
