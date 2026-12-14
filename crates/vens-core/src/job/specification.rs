//! The iX1300 rules use wire values and the position of each side in the stack.
//! Keep driver types, constants, and parsing routines out of the specification.

#[cfg(test)]
mod examples;
#[cfg(test)]
mod recordings;
pub(super) mod requests;
pub(super) mod station;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Violation {
    Missing,
    Overlap,
}

pub(super) fn unique<T, const N: usize>(rules: [(bool, T); N]) -> Result<T, Violation> {
    let mut selected = None;
    for (applies, consequence) in rules {
        if applies && selected.replace(consequence).is_some() {
            return Err(Violation::Overlap);
        }
    }
    selected.ok_or(Violation::Missing)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Feed {
    Short,
    Chute,
    Slot,
    Empty,
}

// Section 2.1 places registration in the 48-byte C2 body before D5.
// Section 7.2 permits extra reply bytes.
pub(super) fn preflight(length: usize, feed: u8, chute: u8) -> [(bool, Feed); 4] {
    let valid = length >= 48;
    let top = chute & 0x80 == 0;
    let front = feed & 0x80 != 0;
    [
        (length < 48, Feed::Short),
        (valid && top, Feed::Chute),
        (valid && !top && front, Feed::Slot),
        (valid && !top && !front, Feed::Empty),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Registration {
    Short,
    Missing,
    Host([u8; 8]),
}

// Sections 2.1 and 3.6 place the registered identifier in a complete 48-byte C2 body.
pub(super) fn registration(length: usize, id: [u8; 8]) -> [(bool, Registration); 3] {
    let complete = length >= 48;
    let missing = id == [u8::MAX; 8];
    [
        (!complete, Registration::Short),
        (complete && missing, Registration::Missing),
        (complete && !missing, Registration::Host(id)),
    ]
}

#[derive(Clone, Copy, Debug)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub(super) struct Position {
    // The sheet ordinal wraps independently of the count in the job summary.
    pub ordinal: u32,
    pub back: bool,
    pub sequence: u8,
}

impl Position {
    // Section 8.3 numbers sides modulo 256, independently of the host's sheet count.
    pub fn page(self) -> u8 {
        let side = (u64::from(self.ordinal) << 1) | u64::from(self.back);
        side.to_le_bytes()[0]
    }
}

#[derive(Clone, Copy, Debug)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub(super) struct Reply {
    pub status: u32,
    pub length: usize,
    pub page: u8,
    pub sequence: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PrefixFault {
    Short,
    WrongPage,
    WrongSequence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Read {
    Wait,
    BusyLimit,
    Refused,
    Reject { fault: PrefixFault, diagnose: bool },
    Advance,
    SequenceLimit,
    Ask,
}

// Sections 7.2, 8.1, and 8.3.
// A busy reply can carry bytes that don't belong to the image.
// A rejected prefix doesn't cancel the sense request required by section 8.1.
// The retry limit, the empty check response, and refusal to reuse a sequence are host policy.
pub(super) fn read(at: Position, reply: Reply, busy: u8) -> [(bool, Read); 9] {
    let image = matches!(reply.status, 0 | 2);
    let check = reply.status == 2;
    let bare_check = check && reply.length == 0;
    let prefix = image && reply.length >= 2;
    let page = reply.page == at.page();
    let sequence = reply.sequence == at.sequence;
    let matches = prefix && page && sequence;
    let reject = |fault| Read::Reject {
        fault,
        diagnose: check,
    };
    [
        (reply.status == 8 && busy < 100, Read::Wait),
        (reply.status == 8 && busy >= 100, Read::BusyLimit),
        (!image && reply.status != 8, Read::Refused),
        (
            image && reply.length < 2 && !bare_check,
            reject(PrefixFault::Short),
        ),
        (prefix && !page, reject(PrefixFault::WrongPage)),
        (
            prefix && page && !sequence,
            reject(PrefixFault::WrongSequence),
        ),
        (matches && !check && at.sequence < 255, Read::Advance),
        (matches && !check && at.sequence == 255, Read::SequenceLimit),
        (bare_check || (matches && check), Read::Ask),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub(super) enum Exchange {
    UnreservedStatus,
    Reserved(requests::Operation),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Diagnosis {
    Unchecked,
    Withhold,
    Request,
}

// Section 7.3 excludes sense before reservation.
// Section 8.1 requires it on checked job commands.
// The host stops the chain if the diagnostic command itself fails.
pub(super) fn diagnosis(exchange: Exchange, status: u32) -> [(bool, Diagnosis); 3] {
    let withheld = matches!(
        exchange,
        Exchange::UnreservedStatus | Exchange::Reserved(requests::Operation::Sense)
    );
    [
        (status != 2, Diagnosis::Unchecked),
        (status == 2 && withheld, Diagnosis::Withhold),
        (status == 2 && !withheld, Diagnosis::Request),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub enum Inquiry {
    Status,
    Sense,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handoff {
    Expired,
    Wait,
    RequestSense,
    InspectStatus,
    Refuse,
}

impl Inquiry {
    #[cfg(kani)]
    pub fn sent(self, header: &[u8], mac: [u8; 6], address: [u8; 4]) -> bool {
        let host = station::Station { mac, address };
        let operation = match self {
            Self::Status => requests::Operation::Status,
            Self::Sense => requests::Operation::Sense,
        };
        host.sent_command(header) && requests::decode(header, &[]) == Some(operation)
    }

    // Sections 7.3 and 8.1 distinguish a reserved status check from a first contact.
    // Check the reservation before each send, including after each busy pause.
    // The two commands have separate retry limits under host policy.
    pub fn decide(self, live: bool, status: u32, retries: u8) -> Option<Handoff> {
        let check = self == Self::Status;
        let wait = status == 8 && retries < 100;
        let refused = !check || !matches!(status, 0 | 2);
        unique([
            (!live, Handoff::Expired),
            (live && wait, Handoff::Wait),
            (live && check && status == 2, Handoff::RequestSense),
            (live && check && status == 0, Handoff::InspectStatus),
            (live && refused && !wait, Handoff::Refuse),
        ])
        .ok()
    }
}

#[derive(Clone, Copy, Debug)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub struct Sense {
    pub length: usize,
    pub response: u8,
    pub additional: u8,
    pub flags: u8,
    pub code: u8,
    pub qualifier: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub(super) enum Finding {
    Invalid,
    Boundary,
    Empty,
    Pending,
    Fault,
}

// `SPC-3` sections 4.3.4.6 and 4.5.3, plus iX1300 section 8.7.
// Only current fixed-format data can justify progress on the outstanding command.
pub(super) fn diagnose(sense: Sense) -> [(bool, Finding); 5] {
    let current = matches!(sense.response, 0x70 | 0xf0);
    let valid = current
        && matches!(
            (sense.additional, sense.length),
            (6, 14) | (7, 15) | (8, 16) | (9, 17) | (10..=244, 18)
        );
    let boundary = sense.flags & 0x4f == 0x40;
    let medium = sense.flags & 15 == 3 && sense.code == 0x80;
    let empty = medium && sense.qualifier == 3;
    let pending = medium && sense.qualifier == 0x13;
    [
        (!valid, Finding::Invalid),
        (valid && boundary, Finding::Boundary),
        (valid && empty, Finding::Empty),
        (valid && pending, Finding::Pending),
        (valid && !boundary && !empty && !pending, Finding::Fault),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeederNotice {
    Jam,
    CheckCover,
    Empty,
    CheckOverlap,
    Unspecified,
}

impl Sense {
    // Section 8.7 confirms a jam and an empty feeder.
    // The two suggestions are host policy for unconfirmed iX1300 qualifiers.
    pub fn feeder(self) -> Option<FeederNotice> {
        let finding = unique(diagnose(self)).ok()?;
        let medium = finding == Finding::Fault && self.flags & 15 == 3 && self.code == 0x80;
        let jam = medium && self.qualifier == 1;
        let cover = medium && self.qualifier == 2;
        let empty = finding == Finding::Empty;
        let overlap = medium && self.qualifier == 7;
        unique([
            (jam, FeederNotice::Jam),
            (cover, FeederNotice::CheckCover),
            (empty, FeederNotice::Empty),
            (overlap, FeederNotice::CheckOverlap),
            (
                !(jam || cover || empty || overlap),
                FeederNotice::Unspecified,
            ),
        ])
        .ok()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub(super) enum Origin {
    Feed,
    Image {
        back: bool,
        sequence: u8,
        stored: bool,
    },
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Recovery {
    Dimensions,
    EndStack,
    Retry,
    DataLimit,
    Abort,
}

// Sections 8.3 and 8.5 place exhaustion at a sheet boundary.
// Data attached to a temporary or empty report contradicts either diagnosis.
pub(super) fn recover(origin: Origin, finding: Finding, attempts: u8) -> [(bool, Recovery); 5] {
    let image = matches!(origin, Origin::Image { .. });
    let idle = matches!(origin, Origin::Image { stored: false, .. });
    let between = matches!(
        origin,
        Origin::Feed
            | Origin::Image {
                back: false,
                sequence: 0,
                stored: false,
            }
    );
    let boundary = image && finding == Finding::Boundary;
    let exhausted = between && finding == Finding::Empty;
    let pending = idle && finding == Finding::Pending;
    [
        (boundary, Recovery::Dimensions),
        (exhausted, Recovery::EndStack),
        (pending && attempts < 100, Recovery::Retry),
        (pending && attempts >= 100, Recovery::DataLimit),
        (!boundary && !exhausted && !pending, Recovery::Abort),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Height {
    BadLength,
    OutOfRange(u32),
    Lines(u32),
}

// Section 8.4 defines the real length at +12 within the 32-byte body.
// The two extra bytes don't change the body, even when they resemble a page number.
pub(super) fn dimensions(length: usize, bytes: &[u8; 34]) -> [(bool, Height); 3] {
    let body = matches!(length, 32 | 34);
    let real = if length == 34 {
        [bytes[14], bytes[15], bytes[16], bytes[17]]
    } else {
        [bytes[12], bytes[13], bytes[14], bytes[15]]
    };
    let lines = u32::from_be_bytes(real);
    let fits = matches!(lines, 1..=65535);
    [
        (!body, Height::BadLength),
        (body && !fits, Height::OutOfRange(lines)),
        (body && fits, Height::Lines(lines)),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    Wait,
    Ask,
    Complete,
    Preserve,
    Fail,
}

// Sections 8.1 and 8.5 require D6 after exhaustion.
// The host preserves the first failure while collecting diagnostics.
pub(super) fn end(status: u32, busy: u8, failed: bool) -> [(bool, End); 5] {
    let retry = status == 8 && busy < 100;
    let terminal = status != 2 && !retry;
    [
        (retry, End::Wait),
        (status == 2, End::Ask),
        (status == 0 && !failed, End::Complete),
        (terminal && failed, End::Preserve),
        (terminal && status != 0 && !failed, End::Fail),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub(super) enum Cleanup {
    ReadSense,
    End,
    EndSense,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Wait,
    SendEnd,
    DiagnoseEnd,
    Report,
}

// Section 8.1 requires sense on a checked command.
// The host never requests sense recursively or resumes a rejected side.
pub(super) fn cleanup(pending: Cleanup, status: u32, busy: u8) -> [(bool, Action); 4] {
    let retry = status == 8 && busy < 100;
    let final_reply = pending == Cleanup::EndSense || (pending == Cleanup::End && status != 2);
    [
        (retry, Action::Wait),
        (pending == Cleanup::ReadSense && !retry, Action::SendEnd),
        (pending == Cleanup::End && status == 2, Action::DiagnoseEnd),
        (final_reply && !retry, Action::Report),
    ]
}
