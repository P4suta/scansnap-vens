//! Contract tests for the directory sink on a real temporary directory.

use std::{
    env, fs, io,
    path::PathBuf,
    process,
    time::{SystemTime, UNIX_EPOCH},
};

use vens_core::{jpeg::JpegError, scan::Side};
use vens_net::{
    host::{DirectorySink, SinkError},
    scan::PageSink,
};

const IMAGE: [u8; 28] = [
    0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x29, 0x50, 0x0A, 0x20, 0x01, 0x01, 0x11, 0x00, 0xFF,
    0xDA, 0, 8, 1, 1, 0, 0, 63, 0, 0, 0xFF, 0xD9,
];
const HEIGHT_OFFSET: usize = 7;

struct Scratch(PathBuf);

impl Scratch {
    fn create(name: &str) -> io::Result<Self> {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let path = env::temp_dir().join(format!("vens-net-{name}-{}-{unique}", process::id()));
        fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn corrected() -> Vec<u8> {
    let mut image = IMAGE.to_vec();
    image
        .iter_mut()
        .skip(HEIGHT_OFFSET)
        .zip([0x26, 0x80])
        .for_each(|(slot, byte)| *slot = byte);
    image
}

fn written(name: &str) -> io::Result<(Vec<String>, Vec<u8>, Vec<u8>)> {
    let scratch = Scratch::create(name)?;
    let mut sink = DirectorySink::new(scratch.0.clone());
    let (head, tail) = IMAGE.split_at(9);
    let outcome = sink
        .append(0, Side::Front, head)
        .and_then(|()| sink.append(0, Side::Front, tail))
        .and_then(|()| sink.finish(0, Side::Front, 9856))
        .and_then(|()| sink.append(0, Side::Back, &IMAGE))
        .and_then(|()| sink.finish(0, Side::Back, 9856));
    if outcome.is_err() {
        return Err(io::Error::other("the sink refused a valid image"));
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(&scratch.0)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    let front = fs::read(scratch.0.join("sheet-001-front.jpg"))?;
    let back = fs::read(scratch.0.join("sheet-001-back.jpg"))?;
    Ok((names, front, back))
}

fn refused(name: &str) -> io::Result<(Option<JpegError>, usize)> {
    let scratch = Scratch::create(name)?;
    let mut sink = DirectorySink::new(scratch.0.clone());
    let outcome = sink
        .append(0, Side::Front, b"not an image")
        .and_then(|()| sink.finish(0, Side::Front, 9856));
    let reason = match outcome {
        Err(SinkError::Image(error)) => Some(error),
        Ok(()) | Err(SinkError::Io { .. }) => None,
    };
    Ok((reason, fs::read_dir(&scratch.0)?.count()))
}

struct Kept {
    failure: Option<(PathBuf, io::ErrorKind)>,
    content: Vec<u8>,
    message: String,
}

fn kept(name: &str) -> io::Result<Kept> {
    let scratch = Scratch::create(name)?;
    let existing = scratch.0.join("sheet-001-front.jpg");
    fs::write(&existing, b"an earlier scan")?;
    let mut sink = DirectorySink::new(scratch.0.clone());
    let outcome = sink
        .append(0, Side::Front, &IMAGE)
        .and_then(|()| sink.finish(0, Side::Front, 9856));
    let message = outcome
        .as_ref()
        .err()
        .map_or_else(String::new, ToString::to_string);
    let failure = match outcome {
        Err(SinkError::Io { path, error }) => Some((path, error.kind())),
        Ok(()) | Err(SinkError::Image(_)) => None,
    };
    Ok(Kept {
        failure,
        content: fs::read(&existing)?,
        message,
    })
}

#[test]
fn an_existing_image_is_never_overwritten_and_the_failure_names_its_path() {
    let outcome = kept("existing");
    assert!(outcome.is_ok_and(|kept| {
        kept.failure.as_ref().is_some_and(|(path, kind)| {
            path.ends_with("sheet-001-front.jpg")
                && *kind == io::ErrorKind::AlreadyExists
                && kept.message.contains(&path.display().to_string())
        }) && kept.content == b"an earlier scan"
    }));
}

#[test]
fn each_finished_side_becomes_one_file_with_the_corrected_height() {
    assert_eq!(
        written("sides").ok(),
        Some((
            [
                "sheet-001-back.jpg".to_owned(),
                "sheet-001-front.jpg".to_owned()
            ]
            .to_vec(),
            corrected(),
            corrected(),
        ))
    );
}

#[cfg(unix)]
#[test]
fn published_images_inherit_the_normal_creation_mode() {
    use std::os::unix::fs::PermissionsExt;
    let modes = (|| {
        let scratch = Scratch::create("permissions").ok()?;
        let reference = fs::File::create_new(scratch.0.join("reference")).ok()?;
        let mut sink = DirectorySink::new(scratch.0.clone());
        sink.append(0, Side::Front, &IMAGE).ok()?;
        sink.finish(0, Side::Front, 9856).ok()?;
        let file = fs::metadata(sink.written().first()?).ok()?;
        Some((
            file.permissions().mode(),
            reference.metadata().ok()?.permissions().mode(),
        ))
    })();
    assert!(
        modes.is_some_and(|(image, reference)| image == reference),
        "{modes:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_short_write_leaves_only_the_completed_side() {
    const CHILD: &str = "VENS_TEST_LIMITED_WRITER";
    if env::var_os(CHILD).is_none() {
        let run = env::current_exe().and_then(|binary| {
            process::Command::new("sh")
                .args(["-c", r#"trap '' XFSZ && ulimit -f 1 && exec "$@""#, "limit"])
                .arg(binary)
                .args(["--exact", "a_short_write_leaves_only_the_completed_side"])
                .env(CHILD, "1")
                .output()
        });
        assert!(
            run.as_ref().is_ok_and(|out| out.status.success()
                && String::from_utf8_lossy(&out.stdout).contains("1 passed")),
            "{run:?}"
        );
        return;
    }
    let result = (|| {
        let scratch = Scratch::create("short-write").ok()?;
        let mut sink = DirectorySink::new(scratch.0.clone());
        assert!(sink.append(0, Side::Front, &IMAGE).is_ok());
        assert!(sink.finish(0, Side::Front, 9856).is_ok());
        let mut large = IMAGE.to_vec();
        large.resize(8192, 0);
        assert!(sink.append(0, Side::Back, &large).is_ok());
        assert!(
            matches!(sink.finish(0, Side::Back, 9856), Err(SinkError::Io {path, ..}) if path == scratch.0.join("sheet-001-back.jpg"))
        );
        let front = scratch.0.join("sheet-001-front.jpg");
        assert_eq!(fs::read(&front).ok()?, corrected());
        assert_eq!(sink.written(), [front]);
        Some(fs::read_dir(&scratch.0).ok()?.count())
    })();
    assert_eq!(result, Some(1));
}

#[test]
fn image_failures_identify_the_broken_field_without_rust_type_names() {
    let messages = [
        JpegError::NotJpeg,
        JpegError::NoFrameHeader,
        JpegError::InvalidSegment { offset: 13 },
    ]
    .map(|error| SinkError::Image(error).to_string());
    assert_eq!(
        messages,
        [
            "the scanner sent data without a JPEG start marker.",
            "the JPEG is missing its frame header.",
            "the JPEG contains an invalid segment at byte offset 13.",
        ]
    );
}

#[test]
fn bytes_that_are_not_an_image_leave_no_file() {
    assert_eq!(refused("refusal").ok(), Some((Some(JpegError::NotJpeg), 0)));
}

#[test]
fn a_missing_end_marker_leaves_the_completed_front_intact() {
    let outcome = (|| {
        let scratch = Scratch::create("truncated").ok()?;
        let mut sink = DirectorySink::new(scratch.0.clone());
        sink.append(0, Side::Front, &IMAGE).ok()?;
        sink.finish(0, Side::Front, 9856).ok()?;
        let partial = IMAGE.strip_suffix(&[0xD9])?;
        sink.append(0, Side::Back, partial).ok()?;
        assert!(matches!(
            sink.finish(0, Side::Back, 9856),
            Err(SinkError::Image(JpegError::Truncated))
        ));
        let front = scratch.0.join("sheet-001-front.jpg");
        assert_eq!(fs::read(&front).ok()?, corrected());
        assert_eq!(sink.written(), [front]);
        Some(fs::read_dir(&scratch.0).ok()?.count())
    })();
    assert_eq!(outcome, Some(1));
}
