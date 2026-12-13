use std::io::{self, Write};

use super::{Image, output};

pub(super) struct Proof {
    package: &'static str,
    harness: &'static str,
    covers: &'static [&'static str],
}

const PROOFS: &[Proof] = &[
    Proof::core(
        "scan::proofs::page_cycle",
        &["last page", "page wrap", "sheet wrap"],
    ),
    Proof::core(
        "job::proofs::sequence_exhaustion",
        &["first chunk", "last increment", "sequence exhausted"],
    ),
    Proof::core(
        "job::proofs::image_identifiers",
        &[
            "empty check condition",
            "wrong final page",
            "wrong sequence",
            "final chunk",
            "ordinary chunk",
        ],
    ),
    Proof::core(
        "job::proofs::busy_limit",
        &["first busy retry", "last busy retry", "busy limit"],
    ),
    Proof::core(
        "job::proofs::no_data_limit",
        &["first data retry", "last data retry", "data limit"],
    ),
    Proof::core(
        "job::proofs::sheet_order",
        &["first sheet", "saturated sheet count"],
    ),
    Proof::bridge(
        "bridge::transfer::proofs::transfer_order",
        &["successful write", "failed write", "simplex feed"],
    ),
    Proof::bridge(
        "bridge::transfer::proofs::transfer_continuation",
        &[
            "retry with queued successor",
            "two successful writes",
            "in flight with full queue",
        ],
    ),
];

pub(super) fn select(name: Option<&str>) -> io::Result<&'static [Proof]> {
    let Some(name) = name else { return Ok(PROOFS) };
    PROOFS
        .iter()
        .find(|proof| proof.harness == name || proof.harness.rsplit("::").next() == Some(name))
        .map(std::slice::from_ref)
        .ok_or_else(|| io::Error::other(format!("unknown proof {name}")))
}

impl Proof {
    const fn core(harness: &'static str, covers: &'static [&'static str]) -> Self {
        Self {
            package: "vens-core",
            harness,
            covers,
        }
    }

    const fn bridge(harness: &'static str, covers: &'static [&'static str]) -> Self {
        Self {
            package: "vens-escl",
            harness,
            covers,
        }
    }

    fn complete(&self, log: &str) -> bool {
        let checking = format!("Checking harness {}...", self.harness);
        let count = self.covers.len();
        let covered = format!("** {count} of {count} cover properties satisfied");
        let mut lines = log.lines().map(str::trim);
        let mut satisfied = Vec::new();
        while let Some(line) = lines.next() {
            if line == "- Status: SATISFIED" {
                satisfied.push(lines.next().unwrap_or_default());
            }
        }
        satisfied.len() == count
            && self
                .covers
                .iter()
                .all(|label| satisfied.contains(&format!("- Description: \"{label}\"").as_str()))
            && log.lines().any(|line| line == checking)
            && log.lines().any(|line| line.trim() == covered)
            && log.lines().any(|line| line == "VERIFICATION:- SUCCESSFUL")
            && log.lines().last()
                == Some("Complete - 1 successfully verified harnesses, 0 failures, 1 total.")
    }

    pub(super) fn check(&self, image: &Image) -> io::Result<()> {
        let mut command = image.run();
        command.args([
            "cargo",
            "kani",
            "-p",
            self.package,
            "--lib",
            "--exact",
            "--harness",
            self.harness,
        ]);
        if self.package == "vens-escl" {
            command.args([
                "-Z",
                "unstable-options",
                "--cbmc-args",
                "--no-array-field-sensitivity",
                "--symex-cache-dereferences",
            ]);
        }
        let log = output(&mut command)?;
        if !self.complete(&log) {
            return Err(io::Error::other(format!(
                "incomplete proof {}",
                self.harness
            )));
        }
        writeln!(io::stderr().lock(), "Verified {}", self.harness)
    }
}
