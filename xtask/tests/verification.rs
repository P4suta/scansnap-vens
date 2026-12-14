#![cfg(unix)]

use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    process::{Command, Output},
};

use tempfile::TempDir;

const REPORT: &str = r#"Checking harness scan::proofs::page_cycle...
 - Status: SUCCESS
 - Description: "page identifier"
 - Status: SATISFIED
 - Description: "last page"
 - Status: SATISFIED
 - Description: "page wrap"
 - Status: SATISFIED
 - Description: "sheet wrap"
 - Status: SATISFIED
 - Description: "saturated count and last sequence"
 ** 0 of 1 failed
 ** 4 of 4 cover properties satisfied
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
printf '%s\n' "$*" >> commands
case "$1" in
  buildx) printf 'sha256:%064d\n' "$DIGEST" ;;
  image)
    case "$2" in
      tag|rm) : ;;
      *) exit 1 ;;
    esac ;;
  run)
    case "$*" in
      *"cargo test "*) printf '%s\n' "$BASELINE" ;;
      *" --list") printf '%s\n' "$INVENTORY" ;;
      *) printf '%s\n' "$REPORT" ;;
    esac ;;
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
        self.run(&["prove", "page_cycle"], report, digest, "")
    }

    fn run(
        &self,
        args: &[&str],
        report: &str,
        digest: &str,
        inventory: &str,
    ) -> io::Result<Output> {
        self.run_with_baseline(args, report, digest, inventory, BASELINE)
    }

    fn run_with_baseline(
        &self,
        args: &[&str],
        report: &str,
        digest: &str,
        inventory: &str,
        baseline: &str,
    ) -> io::Result<Output> {
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .current_dir(self.0.path())
            .env("PATH", self.0.path())
            .env("REPORT", report)
            .env("DIGEST", digest)
            .env("INVENTORY", inventory)
            .env("BASELINE", baseline)
            .args(args)
            .output()
    }
}

#[test]
fn verification_uses_four_gibibytes_for_builds_and_runs() {
    let result = Fixture::new().and_then(|fixture| {
        let run = fixture.proof(REPORT)?;
        let commands = fs::read_to_string(fixture.0.path().join("commands"))?;
        let build = commands.lines().find(|line| line.starts_with("buildx "));
        let container = commands.lines().find(|line| line.starts_with("run "));
        Ok(run.status.success()
            && build.is_some_and(|line| {
                line.contains("--resource memory=4g") && line.contains("--resource memory-swap=4g")
            })
            && container.is_some_and(|line| {
                line.contains("--memory=4g") && line.contains("--memory-swap=4g")
            }))
    });
    assert_eq!(result.ok(), Some(true));
}

#[test]
fn the_verification_image_stays_tagged_until_commands_finish() {
    let result = Fixture::new().and_then(|fixture| {
        let run = fixture.proof(REPORT)?;
        let commands = fs::read_to_string(fixture.0.path().join("commands"))?;
        let lines: Vec<_> = commands.lines().collect();
        let id = format!("sha256:{:064}", 1);
        let prefix = format!("image tag {id} scansnap-vens-verification:{:064}-", 1);
        let Some(tag_index) = lines.iter().position(|line| line.starts_with(&prefix)) else {
            return Ok(false);
        };
        let Some(reference) = lines
            .get(tag_index)
            .and_then(|line| line.split_whitespace().nth(3))
        else {
            return Ok(false);
        };
        let Some(run_index) = lines
            .iter()
            .position(|line| line.starts_with("run ") && line.contains(reference))
        else {
            return Ok(false);
        };
        let removal = format!("image rm {reference}");
        let Some(remove_index) = lines.iter().position(|line| *line == removal) else {
            return Ok(false);
        };
        Ok(run.status.success() && tag_index < run_index && run_index < remove_index)
    });
    assert_eq!(result.ok(), Some(true));
}

#[test]
fn an_unregistered_harness_stops_the_full_proof_run() {
    let inventory =
        "| | Crate | Harness |\n| | vens_core | job::proofs::unregistered |\n| Total | | 1 |";
    let outcome = Fixture::new().and_then(|fixture| {
        let run = fixture.run(&["prove"], inventory, "1", "")?;
        let commands = fs::read_to_string(fixture.0.path().join("commands"))?;
        Ok((
            run.status.success(),
            String::from_utf8_lossy(&run.stderr).into_owned(),
            commands.contains("cargo kani list"),
            commands.contains("--harness"),
        ))
    });
    assert_eq!(
        outcome.ok(),
        Some((
            false,
            "incomplete proof inventory vens-core\n".to_owned(),
            true,
            false
        ))
    );
}

#[test]
fn a_package_needs_one_complete_inventory_before_its_first_proof() {
    const HEADING: &str = "|       | Crate    | Harness |";
    const ENTRY: &str = "|       | vens_cli | report::proofs::recovery_sheet |";
    const TOTAL: &str = "| Total |          | 1 |";
    let valid = format!("{HEADING}\n{ENTRY}\n{TOTAL}");
    for (report, complete) in [
        (valid.clone(), true),
        (format!("{valid}\n{TOTAL}"), false),
        (format!("| Total | | 0 |\n{valid}"), false),
        (
            format!("{HEADING}\n{ENTRY}\n| | other | unknown |\n{TOTAL}"),
            false,
        ),
        (format!("{HEADING}\n{ENTRY}"), false),
        (format!("{ENTRY}\n{TOTAL}"), false),
        (format!("{HEADING}\n{TOTAL}\n{ENTRY}"), false),
    ] {
        let result = Fixture::new().and_then(|fixture| {
            fixture.run(&["prove", "vens-cli"], &report, "1", "")?;
            let commands = fs::read_to_string(fixture.0.path().join("commands"))?;
            Ok(commands.contains("--harness report::proofs::recovery_sheet"))
        });
        assert_eq!(result.ok(), Some(complete), "{report}");
    }
}

const RECORDINGS: &str = "running 2 tests
test rules::specification::recordings::the_empty_chute_never_starts_a_scan ... ok
test rules::specification::recordings::recorded_requests_status_words_and_image_ids_reject_substitutions ... ok
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.02s";

#[test]
fn an_incomplete_replay_cannot_reach_the_specification_proofs() {
    let required = "recorded_requests_status_words_and_image_ids_reject_substitutions";
    for log in [
        String::from(BASELINE),
        RECORDINGS.replace(required, "another_test"),
        RECORDINGS.replace("the_empty_chute_never_starts_a_scan", required),
        RECORDINGS.replace(" ... ok", " ... ignored"),
        RECORDINGS.replace("0 filtered out", "3 filtered out"),
        format!("{RECORDINGS}\n{BASELINE}"),
        RECORDINGS.lines().take(3).collect::<Vec<_>>().join("\n"),
    ] {
        let result = Fixture::new().and_then(|fixture| {
            let run = fixture.run_with_baseline(&["prove", "scan-specification"], "", "1", "", &log)?;
            let calls = fs::read_to_string(fixture.0.path().join("commands"))?;
            Ok(!run.status.success()
                && String::from_utf8_lossy(&run.stderr).contains("incomplete recording substitutions")
                && calls.contains("cargo test --locked --release -p scan-specification --lib -- --include-ignored")
                && !calls.contains("cargo kani"))
        });
        assert_eq!(result.ok(), Some(true), "{log}");
    }
}

#[test]
fn the_rules_can_be_proved_without_building_a_driver_harness() {
    let result = Fixture::new().and_then(|fixture| {
        let run =
            fixture.run_with_baseline(&["prove", "scan-specification"], "", "1", "", RECORDINGS)?;
        let calls = fs::read_to_string(fixture.0.path().join("commands"))?;
        Ok(!run.status.success()
            && String::from_utf8_lossy(&run.stderr)
                .contains("incomplete proof inventory scan-specification")
            && calls.lines().any(|line| {
                line.contains("--workdir /work/verification/scan ")
                    && line.ends_with("cargo kani list")
            })
            && !calls.contains("/work/crates/")
            && !calls.contains("--harness"))
    });
    assert_eq!(result.ok(), Some(true));
}

const COMMAND_PROOF_ROUTES: &[(&str, &str, &str)] = &[
    (
        "command_encoding",
        "scan-specification",
        "rules::frames::command_encoding",
    ),
    (
        "unique_command",
        "scan-specification",
        "rules::frames::unique_command",
    ),
    (
        "station_fields",
        "scan-specification",
        "rules::frames::station_fields",
    ),
    (
        "rule_selection",
        "scan-specification",
        "rules::proofs::rule_selection",
    ),
    (
        "registration_partition",
        "scan-specification",
        "rules::proofs::registration_partition",
    ),
    (
        "read_partition",
        "scan-specification",
        "rules::proofs::read_partition",
    ),
    (
        "unique_top_chute_settings",
        "scan-specification",
        "rules::proofs::unique_top_chute_settings",
    ),
    (
        "handoff_partition",
        "scan-specification",
        "rules::proofs::handoff_partition",
    ),
    (
        "recheck_retries",
        "vens-net",
        "session::handoff::recheck_retries",
    ),
    (
        "reserved_status",
        "vens-net",
        "session::handoff::reserved_status",
    ),
    (
        "reserved_good_diagnosis_status",
        "vens-net",
        "session::handoff::reserved_good_diagnosis_status",
    ),
    (
        "reserved_checked_diagnosis_status",
        "vens-net",
        "session::handoff::reserved_checked_diagnosis_status",
    ),
    (
        "reserved_busy_diagnosis_status",
        "vens-net",
        "session::handoff::reserved_busy_diagnosis_status",
    ),
    (
        "reserved_unknown_diagnosis_status",
        "vens-net",
        "session::handoff::reserved_unknown_diagnosis_status",
    ),
    (
        "reserved_empty_diagnosis_length",
        "vens-net",
        "session::handoff::reserved_empty_diagnosis_length",
    ),
    (
        "reserved_last_truncated_diagnosis_length",
        "vens-net",
        "session::handoff::reserved_last_truncated_diagnosis_length",
    ),
    (
        "reserved_shortest_invalid_diagnosis_length",
        "vens-net",
        "session::handoff::reserved_shortest_invalid_diagnosis_length",
    ),
    (
        "reserved_last_incomplete_diagnosis_length",
        "vens-net",
        "session::handoff::reserved_last_incomplete_diagnosis_length",
    ),
    (
        "reserved_first_extra_diagnosis_length",
        "vens-net",
        "session::handoff::reserved_first_extra_diagnosis_length",
    ),
    (
        "reserved_full_diagnosis_length",
        "vens-net",
        "session::handoff::reserved_full_diagnosis_length",
    ),
    (
        "diagnosis_result",
        "vens-net",
        "session::handoff::diagnosis_result",
    ),
    (
        "command_refusal",
        "vens-daemon",
        "job::proofs::command_refusal",
    ),
    (
        "drain_after_overflow",
        "vens-escl",
        "bridge::transfer::lifecycle::drain_after_overflow",
    ),
    (
        "feeder_partition",
        "scan-specification",
        "rules::proofs::feeder_partition",
    ),
    (
        "feeder_diagnosis",
        "vens-daemon",
        "job::proofs::feeder_diagnosis",
    ),
    (
        "feeder_refusal_hint",
        "vens-escl",
        "bridge::proofs::feeder_refusal_hint",
    ),
    (
        "recovery_sheet",
        "vens-cli",
        "report::proofs::recovery_sheet",
    ),
    (
        "capture_limits",
        "vens-daemon",
        "capture::proofs::capture_limits",
    ),
];

#[test]
fn the_command_proofs_run_in_the_packages_that_make_the_decisions() {
    for &(selector, package, harness) in COMMAND_PROOF_ROUTES {
        let outcome = Fixture::new().and_then(|fixture| {
            let run = fixture.run(&["prove", selector], REPORT, "1", "")?;
            let commands = fs::read_to_string(fixture.0.path().join("commands"))?;
            let expected = format!("cargo kani -p {package} --lib --exact --harness {harness}");
            Ok(!run.status.success() && commands.contains(&expected))
        });
        assert_eq!(outcome.ok(), Some(true), "{selector}");
    }
}

#[test]
fn the_round_number_proof_runs_with_z3() {
    for (selector, required) in [("keepalive_rounds", true), ("keepalive_retries", false)] {
        let result = Fixture::new().and_then(|fixture| {
            let run = fixture.run(&["prove", selector], REPORT, "1", "")?;
            let calls = fs::read_to_string(fixture.0.path().join("commands"))?;
            let harness = format!("--harness keepalive::proofs::{selector}");
            Ok(!run.status.success()
                && calls.contains(&harness)
                && calls.contains("--cbmc-args --z3") == required)
        });
        assert_eq!(result.ok(), Some(true), "{selector}");
    }
}

#[test]
fn a_successful_exit_cannot_hide_an_unreachable_cover() {
    let log = REPORT
        .replace("4 of 4", "3 of 4")
        .replacen("SATISFIED", "UNSATISFIABLE", 1);
    let result = Fixture::new().and_then(|fixture| fixture.proof(&log));
    assert_eq!(
        result.ok().map(|out| (
            out.status.success(),
            String::from_utf8_lossy(&out.stderr).into_owned()
        )),
        Some((
            false,
            "incomplete proof scan::proofs::page_cycle\nKani couldn't reach \"last page\".\n"
                .to_owned()
        ))
    );
}

#[test]
fn a_success_summary_cannot_hide_a_conflicting_or_incomplete_proof() {
    for log in [
        REPORT.replace("- Status: SUCCESS", "- Status: FAILURE"),
        REPORT.replace("- Status: SUCCESS", "- Status: UNDETERMINED"),
        REPORT.replace("- Status: SUCCESS", "- Status: UNREACHABLE"),
        REPORT.replace("- Status: SUCCESS", "- Status: SUCCESS\n- Status:FAILURE"),
        REPORT.replace("last page", "page wrap"),
        REPORT
            .replace(
                " - Status: SATISFIED\n - Description: \"saturated count and last sequence\"\n",
                "",
            )
            .replace("4 of 4", "3 of 3"),
        REPORT.replace("0 of 1 failed", "0 of 2 failed"),
        REPORT.replace(" ** 0 of 1 failed\n", ""),
        REPORT.replace("page identifier", "page identifier\n ** 1 of 1 failed"),
        format!("VERIFICATION:- FAILED\n{REPORT}"),
        format!("Checking harness another...\n{REPORT}"),
        format!("{REPORT}\n{REPORT}"),
    ] {
        let result = Fixture::new().and_then(|fixture| fixture.proof(&log));
        assert_eq!(
            result.ok().map(|output| output.status.success()),
            Some(false),
            "{log}"
        );
    }
}

#[test]
fn only_a_clean_candidate_reaches_the_workspace_check() {
    for status in ["M  Cargo.lock\n", " M justfile\n", "?? unexpected.rs\n"] {
        assert_eq!(
            candidate(SOURCE, status).ok().as_deref(),
            Some("candidate requires a clean checkout\n")
        );
    }
    assert_eq!(
        candidate(SOURCE, "").ok().as_deref(),
        Some("cargo fmt --all -- --check failed with exit code 19\n")
    );
}

const SOURCE: &str = "0123456789abcdef0123456789abcdef01234567";

fn candidate(source: &str, status: &str) -> io::Result<String> {
    let fixture = Fixture::new()?;
    let cargo = fixture.0.path().join("cargo");
    fs::write(&cargo, "#!/bin/sh\nexit 19\n")?;
    fs::set_permissions(cargo, fs::Permissions::from_mode(0o700))?;
    let git = fixture.0.path().join("git");
    fs::write(
        &git,
        format!(
            r#"#!/bin/sh
set -eu
case "$*" in
    "rev-parse --verify HEAD") printf '%s\n' '{SOURCE}' ;;
    "status --porcelain=v1 --untracked-files=all --ignore-submodules=none") printf '%s' '{status}' ;;
    *) exit 2 ;;
esac
"#
        ),
    )?;
    fs::set_permissions(git, fs::Permissions::from_mode(0o700))?;
    let result = fixture.run(&["verify-candidate", source], "", "1", "")?;
    if result.status.success() {
        return Err(io::Error::other("candidate bypassed the workspace check"));
    }
    Ok(String::from_utf8_lossy(&result.stderr).into_owned())
}

#[test]
fn a_candidate_must_name_the_full_checked_out_commit() {
    for other in [
        "HEAD",
        "0123456",
        "1123456789abcdef0123456789abcdef01234567",
    ] {
        assert_eq!(
            candidate(other, "").ok().as_deref(),
            Some("candidate must match the full HEAD commit\n")
        );
    }
}

#[test]
fn only_matching_completed_proofs_survive_a_restart() {
    let result = Fixture::new().and_then(|fixture| {
        let first = fixture.proof(REPORT)?;
        let repeated = fixture.proof("")?;
        let changed = fixture.proof_for("", "2")?;
        let with_skipped_checks = REPORT
            .replace(
                "- Status: SUCCESS",
                "- Status: UNREACHABLE\n - Status: SUCCESS",
            )
            .replace("0 of 1 failed", "0 of 2 failed (1 unreachable)");
        let retried = fixture.proof_for(&with_skipped_checks, "2")?;
        Ok([first, repeated, changed, retried].map(|out| out.status.success()))
    });
    assert_eq!(result.ok(), Some([true, true, false, true]));
}

const MUTANT: &str = "crates/vens-net/src/scan.rs:54:5: replace run with an error";
const BASELINE: &str = "running 1 test
test baseline ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s";

#[test]
fn an_incomplete_baseline_cannot_start_mutation_testing() {
    for baseline in [
        String::from("running 1 test\ntest baseline ... ok"),
        BASELINE.replace("1 test", "2 tests"),
        BASELINE.replace("1 passed", "2 passed"),
        BASELINE.replace("0 failed", "1 failed"),
        BASELINE.replace("0.01s", "0.01s and test result: FAILED in 0.02s"),
        BASELINE.replace("0.01s", "s"),
        BASELINE.replace("... ok", "... FAILED"),
        format!("{BASELINE}\nrunning 1 test"),
        format!("{BASELINE}\ntest result: FAILED"),
    ] {
        let result = Fixture::new().and_then(|fixture| {
            let run = fixture.run_with_baseline(&["mutants"], "", "1", "", &baseline)?;
            let commands = fs::read_to_string(fixture.0.path().join("commands"))?;
            Ok((run.status.success(), commands.contains("cargo mutants")))
        });
        assert_eq!(result.ok(), Some((false, false)), "{baseline}");
    }
}

fn mutations(list: &str, report: &str) -> Option<bool> {
    Fixture::new()
        .and_then(|fixture| {
            fixture.run(
                &["mutants", "crates/vens-net/src/scan.rs"],
                report,
                "1",
                list,
            )
        })
        .ok()
        .map(|output| output.status.success())
}

#[test]
fn an_interrupted_shard_cannot_pass_with_only_the_last_mutant_line() {
    let partial = format!("Found 1 mutant to test\nok       Unmutated baseline\ncaught   {MUTANT}");
    assert_eq!(mutations(MUTANT, &partial), Some(false));
    let finished = format!("{partial}\n1 mutant tested: 1 caught");
    assert_eq!(mutations(MUTANT, &finished), Some(true));
}

#[test]
fn the_full_mutation_run_includes_the_scan_path_and_its_callers() {
    let result = Fixture::new().and_then(|fixture| {
        let run = fixture.run(&["mutants"], "", "1", "")?;
        assert!(!run.status.success());
        fs::read_to_string(fixture.0.path().join("commands"))
    });
    let commands = result.unwrap_or_default();
    for (package, files) in [
        (
            "vens-core",
            &[
                "job",
                "image",
                "jpeg",
                "scan",
                "command",
                "control",
                "discovery",
                "keepalive",
                "sense",
                "status",
                "trigger",
                "wire",
            ][..],
        ),
        (
            "vens-net",
            &["scan", "session", "host", "channel", "operation"],
        ),
        ("vens-cli", &["command", "invocation", "report"]),
        (
            "vens-daemon",
            &["capture", "button", "job", "http", "server", "invocation"],
        ),
        ("vens-escl", &["bridge", "settings"]),
    ] {
        for file in files {
            let path = format!("--file crates/{package}/src/{file}.rs ");
            assert!(
                commands
                    .lines()
                    .any(|line| line.contains(&path) && line.ends_with("--list")),
                "{path}"
            );
        }
    }
    for package in [
        "vens-core",
        "vens-net",
        "vens-daemon",
        "vens-escl",
        "vens-cli",
        "vens-emulator",
    ] {
        let caller = format!("--test-package {package} ");
        assert!(
            commands
                .lines()
                .filter(|line| line.ends_with("--list"))
                .all(|line| line.contains(&caller)),
            "{caller}"
        );
    }
}

#[test]
fn the_shard_must_account_for_each_viable_mutation_as_caught() {
    let report = |line: &str, total: &str| {
        format!(
            "Found 1 mutant to test\nok       Unmutated baseline\n{line}\n1 mutant tested: 1 {total}"
        )
    };
    for status in ["MISSED", "TIMEOUT", "unviable"] {
        let log = report(&format!("{status} {MUTANT}"), &status.to_lowercase());
        assert_eq!(mutations(MUTANT, &log), Some(false), "{status}");
    }
    let caught = report(&format!("caught   {MUTANT}"), "caught");
    assert_eq!(mutations("", &caught), Some(false));
    assert_eq!(mutations(&format!("{MUTANT} twice"), &caught), Some(false));
    assert_eq!(mutations(MUTANT, &caught), Some(true));
}

#[test]
fn a_truncated_caller_log_repeats_only_the_baseline() {
    let result = Fixture::new().and_then(|fixture| {
        let args = ["mutants", "crates/vens-net/src/scan.rs"];
        let report = format!("Found 1 mutant to test\nok       Unmutated baseline\ncaught   {MUTANT}\n1 mutant tested: 1 caught");
        let first = fixture.run(&args, &report, "1", MUTANT)?;
        let cache = fixture.0.path().join("target/scan-verification").join(format!("{:064}", 1));
        fs::write(cache.join("caller tests.log"), "test baseline ... ok\n")?;
        let repeated = fixture.run(&args, "", "1", MUTANT)?;
        let commands = fs::read_to_string(fixture.0.path().join("commands"))?;
        Ok((
            first.status.success(),
            repeated.status.success(),
            commands.matches("cargo test --locked").count(),
            commands.matches("--shard ").count(),
        ))
    });
    assert_eq!(result.ok(), Some((true, true, 2, 1)));
}

#[test]
fn a_failed_shard_keeps_the_gate_closed_while_other_shards_finish() {
    let list = (1..=21)
        .map(|index| format!("{MUTANT} {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let result = Fixture::new().and_then(|fixture| {
        let run = fixture.run(
            &["mutants", "crates/vens-net/src/scan.rs"],
            "MISSED",
            "1",
            &list,
        )?;
        let commands = fs::read_to_string(fixture.0.path().join("commands"))?;
        Ok((
            run.status.success(),
            commands.contains("--shard 0/2"),
            commands.contains("--shard 1/2"),
        ))
    });
    assert_eq!(result.ok(), Some((false, true, true)));
}

#[test]
fn local_verification_stops_before_docker_when_the_workspace_check_fails() {
    let result = Fixture::new().and_then(|fixture| {
        let cargo = fixture.0.path().join("cargo");
        fs::write(&cargo, "#!/bin/sh\nexit 19\n")?;
        fs::set_permissions(cargo, fs::Permissions::from_mode(0o700))?;
        let output = fixture.run(&["verify-local"], "", "1", "")?;
        Ok((
            output.status.success(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
            fixture.0.path().join("commands").exists(),
        ))
    });
    assert_eq!(
        result.ok(),
        Some((
            false,
            "cargo fmt --all -- --check failed with exit code 19\n".to_owned(),
            false
        ))
    );
}
