use std::io::{self, Write};

use super::{Image, output};

pub(super) struct Proof {
    package: &'static str,
    harness: &'static str,
}

const PROOFS: &[Proof] = &[
    Proof::core("scan::proofs::page_cycle"),
    Proof::core("job::proofs::sequence_exhaustion"),
    Proof::core("job::proofs::image_identifiers"),
    Proof::core("job::proofs::busy_limit"),
    Proof::core("job::proofs::no_data_limit"),
    Proof::core("job::proofs::sheet_order"),
    Proof::bridge("bridge::transfer::proofs::transfer_order"),
    Proof::bridge("bridge::transfer::proofs::transfer_continuation"),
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
    const fn core(harness: &'static str) -> Self {
        Self {
            package: "vens-core",
            harness,
        }
    }

    const fn bridge(harness: &'static str) -> Self {
        Self {
            package: "vens-escl",
            harness,
        }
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
        if !log
            .lines()
            .any(|line| line == format!("Checking harness {}...", self.harness))
            || !log.contains("VERIFICATION:- SUCCESSFUL")
            || !log.contains("Complete - 1 successfully verified harnesses, 0 failures, 1 total.")
        {
            return Err(io::Error::other(format!(
                "incomplete proof {}",
                self.harness
            )));
        }
        writeln!(io::stderr().lock(), "Verified {}", self.harness)
    }
}
