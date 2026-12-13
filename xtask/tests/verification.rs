#![cfg(unix)]

use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    process::{Command, Output},
};

use tempfile::TempDir;

const REPORT: &str = r#"Checking harness scan::proofs::page_cycle...
 - Status: SATISFIED
 - Description: "last page"
 - Status: SATISFIED
 - Description: "page wrap"
 - Status: SATISFIED
 - Description: "sheet wrap"
 ** 3 of 3 cover properties satisfied
VERIFICATION:- SUCCESSFUL
Complete - 1 successfully verified harnesses, 0 failures, 1 total."#;

struct Fixture(TempDir);

impl Fixture {
    fn new() -> io::Result<Self> {
        let directory = tempfile::tempdir()?;
        let docker = directory.path().join("docker");
        fs::write(
            &docker,
            r#"#!/bin/sh
set -eu
case "$1" in
  buildx) printf 'sha256:%064d\n' "$DIGEST" ;;
  run) printf '%s\n' "$REPORT" ;;
  *) exit 1 ;;
esac
"#,
        )?;
        fs::set_permissions(docker, fs::Permissions::from_mode(0o700))?;
        Ok(Self(directory))
    }

    fn proof(&self, report: &str) -> io::Result<Output> {
        self.proof_for(report, "1")
    }

    fn proof_for(&self, report: &str, digest: &str) -> io::Result<Output> {
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .current_dir(self.0.path())
            .env("PATH", self.0.path())
            .env("REPORT", report)
            .env("DIGEST", digest)
            .args(["prove", "page_cycle"])
            .output()
    }
}

#[test]
fn a_successful_exit_cannot_hide_an_unreachable_cover() {
    let log = REPORT
        .replace("3 of 3", "2 of 3")
        .replacen("SATISFIED", "UNSATISFIABLE", 1);
    let result = Fixture::new().and_then(|fixture| fixture.proof(&log));
    assert_eq!(
        result.ok().map(|out| (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned()
        )),
        Some((
            false,
            "incomplete proof scan::proofs::page_cycle\n".to_owned()
        ))
    );
}

#[test]
fn only_matching_completed_proofs_survive_a_restart() {
    let result = Fixture::new().and_then(|fixture| {
        let first = fixture.proof(REPORT)?;
        let repeated = fixture.proof("")?;
        let changed = fixture.proof_for("", "2")?;
        let retried = fixture.proof_for(REPORT, "2")?;
        Ok([first, repeated, changed, retried].map(|out| out.status.success()))
    });
    assert_eq!(result.ok(), Some([true, true, false, true]));
}
