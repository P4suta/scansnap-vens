use std::{borrow::Cow, fmt, fs, io};

const CONFIG_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../release-plz.toml");
const CHANGELOG_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../CHANGELOG.md");
const BODY_ASSIGNMENT: &str = "body = '''";
const RELEASE_HEADING: &str = "## [";
const TEMPLATE_HEADING: &str = "## [{{ version }}]";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PolicyError {
    Read {
        path: &'static str,
        kind: io::ErrorKind,
    },
    MissingTemplate,
    DuplicateTemplate,
    TemplateBoundary,
    ChangelogBoundary {
        line: usize,
    },
    MissingReleaseHeading,
}

pub(crate) fn check() -> Result<(), PolicyError> {
    let config = read(CONFIG_PATH)?;
    validate_config(&config)?;
    let changelog = read(CHANGELOG_PATH)?;
    validate_changelog(&changelog)
}

fn read(path: &'static str) -> Result<String, PolicyError> {
    fs::read_to_string(path).map_err(|error| PolicyError::Read {
        path,
        kind: error.kind(),
    })
}

fn configured_body(config: &str) -> Result<&str, PolicyError> {
    let mut sections = config.split(BODY_ASSIGNMENT);
    let _prefix = sections.next();
    let raw_body = sections.next().ok_or(PolicyError::MissingTemplate)?;
    if sections.next().is_some() {
        return Err(PolicyError::DuplicateTemplate);
    }
    let body = raw_body
        .strip_prefix('\n')
        .ok_or(PolicyError::TemplateBoundary)?;
    body.split_once("\n'''")
        .map(|(body, _suffix)| body)
        .ok_or(PolicyError::TemplateBoundary)
}

fn normalized(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

fn validate_config(config: &str) -> Result<(), PolicyError> {
    let config = normalized(config);
    let body = configured_body(config.as_ref())?;
    if body
        .strip_prefix('\n')
        .is_some_and(|body| body.starts_with(TEMPLATE_HEADING))
    {
        Ok(())
    } else {
        Err(PolicyError::TemplateBoundary)
    }
}

fn validate_changelog(changelog: &str) -> Result<(), PolicyError> {
    let changelog = normalized(changelog);
    let mut previous = None;
    let mut releases = 0_usize;
    for (index, line) in changelog.lines().enumerate() {
        let line_number = index.saturating_add(1);
        if index == 0 && line != "# Changelog" {
            return Err(PolicyError::ChangelogBoundary { line: line_number });
        }
        if line.contains(RELEASE_HEADING) {
            if !line.starts_with(RELEASE_HEADING) || previous != Some("") {
                return Err(PolicyError::ChangelogBoundary { line: line_number });
            }
            releases = releases.saturating_add(1);
        }
        previous = Some(line);
    }
    if releases == 0 {
        Err(PolicyError::MissingReleaseHeading)
    } else {
        Ok(())
    }
}

impl fmt::Display for PolicyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, kind } => write!(formatter, "failed to read {path}: {kind}"),
            Self::MissingTemplate => formatter.write_str("release-plz.toml has no changelog body"),
            Self::DuplicateTemplate => {
                formatter.write_str("release-plz.toml has more than one changelog body")
            }
            Self::TemplateBoundary => formatter.write_str(
                "the configured changelog body must render a blank line before its release heading",
            ),
            Self::ChangelogBoundary { line } => {
                write!(
                    formatter,
                    "CHANGELOG.md has an invalid heading boundary on line {line}"
                )
            }
            Self::MissingReleaseHeading => {
                formatter.write_str("CHANGELOG.md has no release heading")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PolicyError, check, validate_changelog, validate_config};

    #[test]
    fn repository_documents_follow_the_release_policy() {
        assert_eq!(check(), Ok(()));
    }

    #[test]
    fn template_with_a_rendered_leading_blank_line_is_accepted() {
        let config = "[changelog]\nbody = '''\n\n## [{{ version }}]\n'''\n";
        assert_eq!(validate_config(config), Ok(()));
    }

    #[test]
    fn template_without_a_rendered_leading_blank_line_is_rejected() {
        let config = "[changelog]\nbody = '''\n## [{{ version }}]\n'''\n";
        assert_eq!(validate_config(config), Err(PolicyError::TemplateBoundary));
    }

    #[test]
    fn crlf_documents_have_the_same_boundaries_as_lf_documents() {
        let config = "[changelog]\r\nbody = '''\r\n\r\n## [{{ version }}]\r\n'''\r\n";
        let changelog = "# Changelog\r\n\r\n## [0.1.2] - 2026-12-15\r\n";
        assert_eq!(validate_config(config), Ok(()));
        assert_eq!(validate_changelog(changelog), Ok(()));
    }

    #[test]
    fn absent_and_duplicate_templates_are_rejected() {
        assert_eq!(
            validate_config("[changelog]\n"),
            Err(PolicyError::MissingTemplate)
        );
        let config =
            "body = '''\n\n## [{{ version }}]\n'''\nbody = '''\n\n## [{{ version }}]\n'''\n";
        assert_eq!(validate_config(config), Err(PolicyError::DuplicateTemplate));
    }

    #[test]
    fn standalone_release_headings_are_accepted() {
        let changelog = "# Changelog\n\n## [0.1.2] - 2026-12-14\n\nFixed.\n";
        assert_eq!(validate_changelog(changelog), Ok(()));
    }

    #[test]
    fn joined_root_and_release_headings_are_rejected() {
        let changelog = "# Changelog## [0.1.2] - 2026-12-14\n";
        assert_eq!(
            validate_changelog(changelog),
            Err(PolicyError::ChangelogBoundary { line: 1 })
        );
    }

    #[test]
    fn adjacent_root_and_release_headings_are_rejected() {
        let changelog = "# Changelog\n## [0.1.2] - 2026-12-14\n";
        assert_eq!(
            validate_changelog(changelog),
            Err(PolicyError::ChangelogBoundary { line: 2 })
        );
    }

    #[test]
    fn every_release_heading_requires_a_blank_boundary() {
        let changelog = "# Changelog\n\n## [0.1.2] - 2026-12-14\nFixed.\n## [0.1.1] - 2026-11-19\n";
        assert_eq!(
            validate_changelog(changelog),
            Err(PolicyError::ChangelogBoundary { line: 5 })
        );
    }

    #[test]
    fn a_release_heading_joined_to_later_content_is_rejected() {
        let changelog = "# Changelog\n\n## [0.1.2] - 2026-12-15\nFixed.## [0.1.1] - 2026-11-19\n";
        assert_eq!(
            validate_changelog(changelog),
            Err(PolicyError::ChangelogBoundary { line: 4 })
        );
    }

    #[test]
    fn a_changelog_requires_a_release_heading() {
        assert_eq!(
            validate_changelog("# Changelog\n"),
            Err(PolicyError::MissingReleaseHeading)
        );
    }
}
