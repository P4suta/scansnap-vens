use std::io;

use super::Image;

pub(super) struct Proof {
    package: &'static str,
    harness: &'static str,
    covers: &'static [&'static str],
}

const PROOFS: &[Proof] = &[
    Proof::core(
        "jpeg::proofs::scan_termination",
        &[
            "end without padding",
            "eight padding bytes",
            "comment after final scan",
            "nonzero final padding byte",
        ],
    ),
    Proof::core(
        "jpeg::proofs::restart_cycle",
        &["counter wraps to zero", "repeated last number"],
    ),
    Proof::core(
        "jpeg::proofs::restart_order",
        &[
            "largest restart interval",
            "disabled restart interval",
            "repeated restart number",
            "last restart number used first",
        ],
    ),
    Proof::core(
        "jpeg::proofs::frame_fill",
        &["truncated fill run", "dimensions after marker fill"],
    ),
    Proof::core(
        "jpeg::proofs::leading_segment",
        &[
            "end marker inside a comment",
            "second start marker",
            "restart outside a scan",
            "last application segment",
        ],
    ),
    Proof::daemon(
        "http::proofs::next_document",
        &[
            "all image fragments",
            "jam after delivery",
            "cover warning after delivery",
            "possible overlap after delivery",
            "scan failure after delivery",
            "gap after delivery",
        ],
    ),
    Proof::network(
        "session::registration::registration_refusal",
        &[
            "no sense before reservation",
            "busy status before reserve",
            "unknown status with check condition low bits",
        ],
    ),
    Proof::network(
        "session::registration::registration_status",
        &[
            "truncated status before reserve",
            "extra bytes cannot register a host",
            "nonempty registration starting with FF",
            "zero identifier with extended status",
        ],
    ),
    Proof::network(
        "session::registration::registered_reservation",
        &[
            "accepted registration ending with FF",
            "registration refused by scanner",
        ],
    ),
    Proof::core(
        "job::proofs::reservation_profile",
        &[
            "search type",
            "keepalive interface version",
            "normal release flag",
            "normal scan mode",
            "default trigger port",
            "leap day",
            "last registered byte",
            "reservation padding",
        ],
    ),
    Proof::core(
        "wire::proofs::wire_fields",
        &[
            "last image request byte",
            "last host identifier byte",
            "short destination",
            "offset beyond the frame",
        ],
    ),
    Proof::core(
        "wire::proofs::keyed_word",
        &[
            "command status field",
            "last word of short reply",
            "length before key",
            "unrepresentable end offset",
        ],
    ),
    Proof::specification(
        "rules::proofs::rule_selection",
        &[
            "no matching predicates",
            "only the last predicate matches",
            "nonadjacent predicates with equal outcomes",
        ],
    ),
    Proof::specification(
        "rules::frames::command_encoding",
        &[
            "cancel read",
            "pre-read",
            "scan settings",
            "long status",
            "start job",
            "next sheet",
            "last back and last sequence",
            "first front measurement",
            "request sense",
            "end job",
        ],
    ),
    Proof::specification(
        "rules::frames::unique_command",
        &[
            "different senders without data",
            "identical start requests",
            "different pre-read senders",
            "identical parameter requests",
        ],
    ),
    Proof::specification(
        "rules::frames::station_fields",
        &[
            "full trigger port",
            "all-zero registration",
            "truncated sender",
            "matching sender",
        ],
    ),
    Proof::specification(
        "rules::proofs::unique_top_chute_settings",
        &[
            "one top chute pre-read",
            "one automatic color window",
            "different pre-read length",
            "front slot parameters",
        ],
    ),
    Proof::specification(
        "rules::proofs::preflight_partition",
        &[
            "short status with apparent paper",
            "extra status byte",
            "top chute before feed sensor",
            "front slot and exit",
            "exit alone is empty",
        ],
    ),
    Proof::specification(
        "rules::proofs::registration_partition",
        &[
            "registration requires complete status",
            "all registration bits set",
            "one clear registration bit",
            "zero registration is present",
        ],
    ),
    Proof::specification(
        "rules::proofs::height_partition",
        &[
            "no lines",
            "one line beyond JPEG",
            "bare receipt length",
            "opaque size prefix",
            "no partial size prefix",
        ],
    ),
    Proof::specification(
        "rules::proofs::read_partition",
        &[
            "one byte on check",
            "repeated front on fourth side",
            "out of order fragment",
            "diagnosis after rejected sequence",
            "last fragment with final sequence",
            "page zero after wrap",
            "refuse sequence reuse",
            "ignore busy bytes",
            "bounded busy streak",
            "unknown wire status",
        ],
    ),
    Proof::specification(
        "rules::proofs::handoff_partition",
        &[
            "expired before a diagnosis",
            "first busy status leaves 201 attempts",
            "checked status on the last attempt",
            "busy diagnosis reaches its limit",
            "successful diagnosis still refuses the job",
            "unknown status with busy low bits",
        ],
    ),
    Proof::network(
        "session::handoff::recheck_retries",
        &[
            "status stopped before the first send",
            "expired during a busy wait",
            "status check on attempt 101",
            "diagnosis succeeded on attempt 101",
            "status exhausted its retries",
            "diagnosis exhausted its retries",
        ],
    ),
    Proof::network(
        "session::handoff::reserved_status",
        &[
            "expired before a reserved status",
            "expired after a checked status",
            "first status retry needs a live reservation",
            "paper available on a held reservation",
            "unknown status on a held reservation",
        ],
    ),
    Proof::network(
        "session::handoff::reserved_good_diagnosis_status",
        &[
            "checked status followed by a jam",
            "complete diagnosis on handoff",
        ],
    ),
    Proof::network(
        "session::handoff::reserved_checked_diagnosis_status",
        &["failed diagnosis without recursion"],
    ),
    Proof::network(
        "session::handoff::reserved_busy_diagnosis_status",
        &["first diagnosis retry needs a live reservation"],
    ),
    Proof::network(
        "session::handoff::reserved_unknown_diagnosis_status",
        &["unknown diagnosis status preserves upper bits"],
    ),
    Proof::network(
        "session::handoff::reserved_empty_diagnosis_length",
        &["empty diagnosis on handoff"],
    ),
    Proof::network(
        "session::handoff::reserved_last_truncated_diagnosis_length",
        &["truncated diagnosis on handoff"],
    ),
    Proof::network(
        "session::handoff::reserved_shortest_invalid_diagnosis_length",
        &["shortest invalid diagnosis on handoff"],
    ),
    Proof::network(
        "session::handoff::reserved_last_incomplete_diagnosis_length",
        &["last incomplete diagnosis on handoff"],
    ),
    Proof::network(
        "session::handoff::reserved_first_extra_diagnosis_length",
        &["first extra diagnosis byte"],
    ),
    Proof::network(
        "session::handoff::reserved_full_diagnosis_length",
        &["extra bytes after a diagnosis"],
    ),
    Proof::network(
        "session::handoff::diagnosis_result",
        &[
            "end diagnosis is preserved",
            "jam diagnosis is preserved",
            "cover diagnosis is preserved",
            "empty diagnosis is preserved",
            "overlap diagnosis is preserved",
            "pending diagnosis is preserved",
            "invalid field diagnosis is preserved",
            "unrecognized diagnosis fields are preserved",
            "truncated diagnosis fields are preserved",
            "unsupported response is preserved",
            "invalid length fields are preserved",
        ],
    ),
    Proof::daemon(
        "job::proofs::command_refusal",
        &[
            "checked status is unreachable before reservation",
            "busy status gives service unavailable",
            "busy low bits do not hide an unknown status",
            "missing registration gives conflict",
        ],
    ),
    Proof::daemon(
        "job::proofs::feeder_diagnosis",
        &[
            "jam blocks creation",
            "short cover report blocks creation",
            "overlap with end flag blocks creation",
            "empty feeder blocks creation",
            "overlong diagnosis gives no hint",
            "foreign code gives no overlap hint",
        ],
    ),
    Proof::specification(
        "rules::proofs::diagnosis_partition",
        &[
            "checked status without a reservation",
            "checked diagnosis cannot recurse",
            "invalid checked image",
            "checked end after busy replies",
            "checked status with a reservation",
            "high status bits are significant",
        ],
    ),
    Proof::specification(
        "rules::proofs::sense_partition",
        &[
            "foreign format with empty bytes",
            "current exhaustion",
            "end with residual",
            "pending with residual",
            "error overrides end flag",
        ],
    ),
    Proof::specification(
        "rules::proofs::feeder_partition",
        &[
            "jam with residual",
            "cover suggestion at minimum length",
            "empty feeder at allocation limit",
            "overlap suggestion with end flag",
            "deferred jam ignored",
            "truncated overlap ignored",
            "unknown paper qualifier ignored",
        ],
    ),
    Proof::specification(
        "rules::proofs::recovery_partition",
        &[
            "empty first front",
            "empty back is incomplete",
            "no retry after data",
            "end permits dimensions",
            "empty feed",
            "last data retry",
            "exhausted data retries",
            "refusal stays a failure",
        ],
    ),
    Proof::specification(
        "rules::proofs::cleanup_partition",
        &[
            "longest cleanup after first busy",
            "end after busy diagnosis",
            "last end attempt needs sense",
            "no recursive diagnosis",
            "cleanup budget exhausted",
        ],
    ),
    Proof::specification(
        "rules::proofs::end_partition",
        &[
            "refused end after exhaustion",
            "busy after failure",
            "cleanup cannot erase an error",
            "end retry limit",
            "successful end",
        ],
    ),
    Proof::core(
        "scan::proofs::page_cycle",
        &[
            "last page",
            "page wrap",
            "sheet wrap",
            "saturated count and last sequence",
        ],
    ),
    Proof::core(
        "job::proofs::sequence_exhaustion",
        &["first chunk", "last increment", "sequence exhausted"],
    ),
    Proof::core(
        "job::refinement::rejected_read_cleanup",
        &[
            "last rejected read diagnosis retry",
            "diagnosis refused after invalid prefix",
            "end after storage failure and successful diagnosis",
            "new end budget after failed diagnosis",
        ],
    ),
    Proof::core(
        "job::refinement::end_rejected_read",
        &[
            "rejected end keeps prefix error",
            "successful end keeps prefix error",
            "last end retry after invalid prefix",
            "rejected end keeps storage error",
            "empty image error after a successful end",
            "invalid height before end diagnosis",
            "sequence error after end retries run out",
        ],
    ),
    Proof::core(
        "job::refinement::diagnose_rejected_end",
        &[
            "prefix error after two refused diagnoses",
            "storage error after a refused diagnosis",
            "jam after successful end diagnosis",
            "data retry limit after refused end diagnosis",
            "malformed sense during end diagnosis retry",
            "last diagnosis exhausted",
            "diagnosis retry after rejected end",
        ],
    ),
    Proof::core(
        "job::refinement::image_identifiers",
        &[
            "busy payload skipped",
            "busy limit before storage",
            "unknown status before storage",
            "empty check condition",
            "wrong final page",
            "wrong sequence",
            "final chunk",
            "ordinary chunk",
        ],
    ),
    Proof::core(
        "job::refinement::fragment_storage_failure",
        &[
            "storage refused the last sequence",
            "storage refused a back fragment",
            "first front after count saturation",
            "full image buffer",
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
        &[
            "first sheet",
            "front after page 255",
            "second page wrap",
            "saturated sheet count",
            "next front while count stays saturated",
        ],
    ),
    Proof::core(
        "job::proofs::page_dimensions",
        &[
            "incomplete dimension prefix",
            "oversized dimension reply",
            "zero height",
            "bare minimum height",
            "prefixed maximum height",
            "storage refused a measured back",
            "height overflow",
        ],
    ),
    Proof::core(
        "job::refinement::sense_interpretation",
        &[
            "end classification",
            "exhaustion classification",
            "temporary classification",
            "multi-feed indication",
            "malformed sense framing",
            "low word aliases a complete diagnosis",
        ],
    ),
    Proof::core(
        "job::refinement::sense_refusal",
        &[
            "last busy retry after final data",
            "recursive sense refused",
            "busy sense exhausted",
            "refusal despite diagnostic bytes",
            "refusal with a full scan buffer",
        ],
    ),
    Proof::core(
        "job::refinement::read_sense",
        &[
            "alternating retry limits",
            "last bytes before dimensions",
            "paper exhausted after waiting",
            "data contradicts wait",
            "data contradicts empty feeder",
            "missing back",
            "short sense after read",
            "oversized end of side after read",
        ],
    ),
    Proof::core(
        "keepalive::proofs::keepalive_retries",
        &[
            "clock ceiling",
            "third keepalive",
            "no immediate second send",
            "three attempts used",
            "answer stops retries",
            "fresh budget at clock ceiling",
            "answer before missed rounds",
        ],
    ),
    Proof::core(
        "job::proofs::setup_sequence",
        &[
            "cancel before pre-read",
            "pre-read before parameters",
            "parameters before status",
            "ready after busy status",
            "start enters running stage",
        ],
    ),
    Proof::core(
        "job::proofs::command_profile",
        &[
            "cancel before settings",
            "pre-read settings",
            "automatic color parameters",
            "status before start",
            "start with matching transfer lengths",
            "first feed after start",
        ],
    ),
    Proof::core("job::proofs::end_requests", &["end without another feed"]),
    Proof::core(
        "job::proofs::image_requests",
        &[
            "last sequence on back",
            "measure after wrap",
            "measure first back after count saturation",
        ],
    ),
    Proof::core(
        "job::proofs::setup_boundary",
        &[
            "cancel sense unavailable",
            "status sense refused",
            "start failed without cleanup",
            "first feed needs cleanup",
            "refusal survives cleanup",
        ],
    ),
    Proof::core(
        "job::proofs::job_cleanup",
        &[
            "fresh end retry budget",
            "retry cleanup without losing failure",
            "end command requires diagnosis",
            "first error survives end diagnosis",
            "first error survives refusal",
            "first error survives busy limit",
            "cleanup failure",
            "completed count",
        ],
    ),
    Proof::core(
        "jpeg::proofs::frame_fields",
        &[
            "one byte short of a component",
            "half a height field",
            "complete height field",
            "width before component count",
            "extended frame count",
        ],
    ),
    Proof::core(
        "jpeg::proofs::grayscale_scan",
        &[
            "noninterleaved maximum factors",
            "largest baseline table numbers",
            "undeclared selector",
            "unavailable baseline table",
        ],
    ),
    Proof::core(
        "jpeg::proofs::color_scan",
        &[
            "ten units in frame order",
            "eleven interleaved units",
            "permuted color selectors",
            "duplicate frame label",
        ],
    ),
    Proof::core(
        "jpeg::proofs::frame_limits",
        &[
            "largest component table",
            "progressive scanner output",
            "unsupported sample precision",
            "short component table",
            "zero width",
            "one line beyond the frame",
        ],
    ),
    Proof::core(
        "jpeg::proofs::grayscale_height",
        &["minimum grayscale page"],
    ),
    Proof::core("jpeg::proofs::paired_height", &["paired components"]),
    Proof::core(
        "jpeg::proofs::jpeg_height",
        &[
            "maximum color height",
            "padding preserved",
            "no filler lines",
        ],
    ),
    Proof::core(
        "jpeg::proofs::jpeg_truncation",
        &[
            "comment end marker",
            "split end marker",
            "wrong marker prefix",
            "complete page after comment",
        ],
    ),
    Proof::core(
        "keepalive::proofs::keepalive_rounds",
        &[
            "before round boundary",
            "last possible round",
            "skipped round",
            "one minute after start",
            "round after one minute",
            "maximum polling gap",
        ],
    ),
    Proof::core(
        "sense::proofs::sense_conditions",
        &[
            "missing qualifier",
            "deferred fixed sense",
            "descriptor sense",
            "qualifier outside declaration",
            "missing allocated byte",
            "declared beyond allocation",
            "low byte aliases a complete diagnosis",
            "sense exceeds standard limit",
            "allocation limits returned bytes",
            "jam with end flag",
            "minimum end of side",
            "unknown sense details",
        ],
    ),
    Proof::core(
        "job::proofs::feed_and_registration",
        &[
            "short hardware status",
            "extended hardware status",
            "chute takes precedence",
            "front slot refused",
            "empty feeder",
            "no registered host",
            "registered host",
        ],
    ),
    Proof::core(
        "command::proofs::request_header",
        &[
            "six byte parameter command",
            "ten byte status command",
            "last read sequence on wire",
            "maximum request lengths",
        ],
    ),
    Proof::core(
        "command::proofs::reply_header",
        &[
            "incomplete response header",
            "foreign response header",
            "refused frame with good status",
            "declared length too small",
            "empty check response",
            "maximum declared length",
        ],
    ),
    Proof::core(
        "trigger::proofs::button_packets",
        &[
            "last button sequence",
            "power off",
            "zero button sequence",
            "oversized notification",
        ],
    ),
    Proof::core(
        "trigger::proofs::press_history",
        &[
            "oldest press repeated",
            "oldest press evicted",
            "button sequence wrap",
        ],
    ),
    Proof::network(
        "operation::proofs::reservation_expiry",
        &[
            "last valid millisecond",
            "late poll cannot renew",
            "late confirmation cannot renew",
            "frequent poll cannot consume an answer at the deadline",
            "unanswered deadline",
            "expiry survives immediate recheck",
            "expiry survives delayed recheck",
        ],
    ),
    Proof::bridge(
        "bridge::proofs::job_identifiers",
        &[
            "job number extremes",
            "job number carry",
            "version and variant changed",
        ],
    ),
    Proof::bridge(
        "bridge::proofs::page_queue",
        &[
            "empty queue",
            "last free slot",
            "full queue refuses page",
            "head wraps at capacity",
        ],
    ),
    Proof::bridge(
        "bridge::transfer::lifecycle::page_retention",
        &[
            "unread last millisecond",
            "slow page write",
            "completed hint expires",
            "retry expires",
            "late unread page",
            "retry blocks another job",
            "new job after last write",
        ],
    ),
    Proof::bridge(
        "bridge::transfer::lifecycle::fault_retention",
        &[
            "late fault acknowledgement",
            "acknowledged fault expires",
            "unread fault retained",
            "unread fault expires",
        ],
    ),
    Proof::bridge(
        "bridge::transfer::lifecycle::waiting_readers",
        &[
            "front reaches latest reader",
            "deletion answers latest reader",
            "abandoned request answered",
            "end reaches latest reader",
        ],
    ),
    Proof::bridge(
        "bridge::transfer::lifecycle::waiting_fault",
        &[
            "fault reaches latest reader",
            "cover warning reaches latest reader",
            "overlap reaches latest reader",
            "scan failure reaches latest reader",
            "gap reaches latest reader",
        ],
    ),
    Proof::bridge(
        "bridge::transfer::lifecycle::delete_during_transfer",
        &["late success after deletion", "late failure after deletion"],
    ),
    Proof::bridge(
        "bridge::transfer::lifecycle::drain_before_end",
        &[
            "completed after drain",
            "jam after both pages",
            "cover warning after both pages",
            "overlap after both pages",
            "scanner failure after both pages",
            "reported loss after both pages",
        ],
    ),
    Proof::bridge(
        "bridge::transfer::lifecycle::drain_after_overflow",
        &[
            "cover warning after a gap",
            "overlap after a gap",
            "scanner failure after a gap",
            "scanner fault takes precedence",
            "reported loss after a gap",
            "lost page aborts after drain",
        ],
    ),
    Proof::bridge(
        "bridge::transfer::proofs::transfer_invariant",
        &[
            "retry ahead of two successors",
            "second lost page",
            "saturated loss count",
            "gap with room in queue",
            "gap with waiting reader",
            "saturated delivery count",
            "simplex skips full queue",
        ],
    ),
    Proof::bridge(
        "settings::proofs::offered_settings",
        &[
            "default simplex",
            "accepted duplex",
            "input source before color mode",
            "color mode before format",
            "conflicting document formats",
            "unequal resolution",
            "unsupported X with omitted Y",
            "unsupported Y with omitted X",
            "invalid duplex alone",
        ],
    ),
    Proof::core(
        "control::proofs::control_replies",
        &[
            "release refused",
            "short reservation",
            "complete greeting",
            "nonzero greeting trailer",
            "reservation prefix cannot release",
            "short control declaration",
            "extra reservation byte",
            "foreign acceptance",
            "reservation accepted",
            "reservation occupied",
            "unknown signed refusal",
        ],
    ),
    Proof::core(
        "discovery::proofs::discovery_replies",
        &[
            "keepalive reply",
            "extended keepalive",
            "discovery with keepalive marker",
            "full datagram buffer",
            "short discovery reply",
            "invalid reply marker",
            "oversized control port",
            "busy scanner with distinct ports",
        ],
    ),
    Proof::network(
        "channel::proofs::reply_capacity",
        &[
            "length below header",
            "oversized reply without body read",
            "interrupted final byte",
            "empty reply",
            "full scan buffer",
        ],
    ),
    Proof::bridge(
        "bridge::transfer::proofs::foreign_job",
        &[
            "foreign read with a queued page",
            "foreign deletion with a waiting reader",
            "stale page completion",
        ],
    ),
    Proof::bridge(
        "bridge::proofs::feeder_refusal_hint",
        &[
            "stale empty feeder response",
            "unwritten empty feeder response",
            "visible empty feeder near clock ceiling",
            "empty feeder hint expires",
            "jam starts at delayed write",
            "last millisecond of cover warning",
            "overlap warning at clock ceiling",
            "stale feeder fault response",
            "unwritten feeder fault response",
            "feeder fault hint expires",
        ],
    ),
    Proof::network(
        "session::proofs::release_outcome",
        &[
            "full sheet count retained",
            "missing release after a full sheet",
            "foreign release reply",
            "command and release disconnected",
            "sink failure with refused release",
            "job refusal with release",
        ],
    ),
    Proof::core(
        "job::proofs::exhaustion_after_prefix",
        &[
            "paper exhausted after prefix",
            "empty feed after last data retry",
        ],
    ),
    Proof::core(
        "job::proofs::sheet_end",
        &[
            "no sheets fed",
            "full count at end of stack",
            "jam after one sheet",
            "double feed after completed sheets",
        ],
    ),
    Proof::core(
        "job::proofs::side_completion",
        &[
            "last front chunk before back",
            "first sheet fully delivered",
            "saturated count after back",
        ],
    ),
    Proof::core(
        "jpeg::proofs::short_jpeg_inputs",
        &[
            "empty image stays unchanged",
            "damaged image stays unchanged",
            "minimal frame and end marker",
            "empty segment before short frame",
            "missing scan data",
        ],
    ),
    Proof::cli(
        "report::proofs::recovery_sheet",
        &[
            "check originals after paired images",
            "check originals after an unpaired image",
            "complete maximum sheet count",
            "trace failed after both sides",
            "first front saved",
            "last possible unpaired front",
            "missing pair after release",
            "continue after both sides",
            "trace failed with missing pair",
        ],
    ),
    Proof::daemon(
        "capture::proofs::page_references",
        &[
            "first page beyond capacity",
            "unrepresentable page index",
            "first page after document objects",
            "last content stream",
            "separate final front and back",
        ],
    ),
    Proof::daemon(
        "capture::proofs::capture_limits",
        &[
            "last byte of final side",
            "first byte beyond side limit",
            "first byte beyond image limit",
            "image byte count overflow",
        ],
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

pub(super) fn select(name: &str) -> io::Result<&'static Proof> {
    PROOFS
        .iter()
        .find(|proof| proof.harness == name || proof.harness.rsplit("::").next() == Some(name))
        .ok_or_else(|| io::Error::other(format!("unknown proof {name}")))
}

fn inventory_matches(package: &str, log: &str) -> bool {
    let crate_name = package.replace('-', "_");
    let mut expected: Vec<_> = PROOFS
        .iter()
        .filter(|proof| proof.package == package)
        .map(|proof| proof.harness)
        .collect();
    let mut names = Vec::new();
    let mut heading = false;
    let mut complete = false;
    for line in log.lines().filter_map(|line| line.strip_prefix('|')) {
        if line.starts_with('-') {
            continue;
        }
        let Some(row) = line.strip_suffix('|') else {
            return false;
        };
        let fields: Vec<_> = row.split('|').map(str::trim).collect();
        match (heading, complete, fields.as_slice()) {
            (false, false, ["", "Crate", "Harness"]) => heading = true,
            (true, false, ["", name, harness]) if *name == crate_name => names.push(*harness),
            (true, false, ["Total", "", count]) if count.parse() == Ok(names.len()) => {
                complete = true;
            }
            _ => return false,
        }
    }
    expected.sort_unstable();
    names.sort_unstable();
    complete && !expected.is_empty() && names == expected
}

pub(super) const PACKAGES: &[&str] = &[
    "vens-core",
    "vens-net",
    "vens-escl",
    "vens-cli",
    "vens-daemon",
    "scan-specification",
];

pub(super) fn verify(image: &Image, packages: &[&str]) -> io::Result<()> {
    // Kani lists a whole package from its working directory.
    // The workspace also includes lint fixtures that must fail to compile.
    for &package in packages {
        let directory = if package == "scan-specification" {
            image.verify_recordings()?;
            String::from("/work/verification/scan")
        } else {
            format!("/work/crates/{package}")
        };
        let mut command = image.run_in(&directory);
        command.args(["cargo", "kani", "list"]);
        image.checked_log(&format!("proof inventory {package}"), &mut command, |log| {
            inventory_matches(package, log)
        })?;
    }
    PROOFS
        .iter()
        .filter(|proof| packages.contains(&proof.package))
        .try_for_each(|proof| proof.check(image))
}

impl Proof {
    const fn specification(harness: &'static str, covers: &'static [&'static str]) -> Self {
        Self {
            package: "scan-specification",
            harness,
            covers,
        }
    }

    const fn core(harness: &'static str, covers: &'static [&'static str]) -> Self {
        Self {
            package: "vens-core",
            harness,
            covers,
        }
    }

    const fn network(harness: &'static str, covers: &'static [&'static str]) -> Self {
        Self {
            package: "vens-net",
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

    const fn cli(harness: &'static str, covers: &'static [&'static str]) -> Self {
        Self {
            package: "vens-cli",
            harness,
            covers,
        }
    }

    const fn daemon(harness: &'static str, covers: &'static [&'static str]) -> Self {
        Self {
            package: "vens-daemon",
            harness,
            covers,
        }
    }

    fn complete(&self, log: &str) -> bool {
        let mut lines = log.lines().map(str::trim);
        let mut checks = 0_usize;
        let mut unreachable = 0_usize;
        let mut satisfied = Vec::new();
        let mut summaries = Vec::new();
        while let Some(line) = lines.next() {
            if let Some(status) = line.strip_prefix("- Status:") {
                match status.trim() {
                    "SUCCESS" => checks = checks.saturating_add(1),
                    "UNREACHABLE" => unreachable = unreachable.saturating_add(1),
                    "SATISFIED" => satisfied.push(lines.next().unwrap_or_default()),
                    _ => return false,
                }
            } else if line.starts_with("Checking harness ")
                || line.starts_with("** ")
                || line.starts_with("VERIFICATION:-")
                || line.starts_with("Complete - ")
            {
                summaries.push(line);
            }
        }
        let total = checks.saturating_add(unreachable);
        let assertions = if unreachable == 0 {
            format!("** 0 of {total} failed")
        } else {
            format!("** 0 of {total} failed ({unreachable} unreachable)")
        };
        let count = self.covers.len();
        let completed = "Complete - 1 successfully verified harnesses, 0 failures, 1 total.";
        let mut expected: Vec<_> = self
            .covers
            .iter()
            .map(|label| format!("- Description: \"{label}\""))
            .collect();
        expected.sort_unstable();
        expected.dedup();
        satisfied.sort_unstable();
        checks != 0
            && expected.len() == count
            && satisfied == expected
            && summaries
                == [
                    format!("Checking harness {}...", self.harness),
                    assertions,
                    format!("** {count} of {count} cover properties satisfied"),
                    String::from("VERIFICATION:- SUCCESSFUL"),
                    String::from(completed),
                ]
            && log.lines().last() == Some(completed)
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
        if self.harness == "keepalive::proofs::keepalive_rounds" {
            command.args(["-Z", "unstable-options", "--cbmc-args", "--z3"]);
        } else if self.package == "vens-escl" {
            command.args([
                "-Z",
                "unstable-options",
                "--cbmc-args",
                "--no-array-field-sensitivity",
                "--symex-cache-dereferences",
            ]);
        }
        image
            .checked_log(&format!("proof {}", self.harness), &mut command, |log| {
                self.complete(log)
            })
            .map(drop)
    }
}
