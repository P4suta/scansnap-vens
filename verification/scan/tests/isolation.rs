use std::{io, process::Command};

fn isolated(tree: &str) -> bool {
    let mut rows = tree.lines();
    matches!((rows.next(), rows.next()), (Some(root), None) if root.starts_with("scan-specification v"))
}

#[test]
fn the_rules_compile_and_run_without_driver_dependencies() -> io::Result<()> {
    let result = Command::new(env!("CARGO"))
        .args([
            "tree",
            "--locked",
            "--offline",
            "-p",
            "scan-specification",
            "--edges",
            "all",
            "--all-features",
            "--target",
            "all",
            "--prefix",
            "none",
        ])
        .output()?;
    if !result.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&result.stderr).into_owned(),
        ));
    }
    let tree = String::from_utf8_lossy(&result.stdout);
    if !isolated(&tree) {
        return Err(io::Error::other(format!(
            "The scan rules must have no dependencies.\n{tree}"
        )));
    }
    Ok(())
}

#[test]
fn a_driver_import_even_in_a_test_breaks_isolation() {
    let root = "scan-specification v0.0.0";
    assert!(!isolated(""));
    assert!(!isolated("vens-core v0.1.1"));
    for section in ["", "[dev-dependencies]\n", "[build-dependencies]\n"] {
        assert!(!isolated(&format!("{root}\n{section}vens-core v0.1.1\n")));
    }
}
