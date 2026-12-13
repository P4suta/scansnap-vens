#[cfg(kani)]
mod proofs;

use crate::wire::field;

const START_OF_IMAGE: [u8; 2] = [0xFF, 0xD8];
const MARKER_PREFIX: u8 = 0xFF;
const FIRST_FRAME_MARKER: u8 = 0xC0;
const LAST_FRAME_MARKER: u8 = 0xC2;
const START_OF_SCAN: u8 = 0xDA;
const END_OF_IMAGE: u8 = 0xD9;
const DEFINE_RESTART_INTERVAL: u8 = 0xDD;
const FIRST_RESTART: u8 = 0xD0;
const LAST_RESTART: u8 = 0xD7;
const MARKER_LENGTH: usize = 2;
const LENGTH_FIELD: usize = 2;
// Table B.2 of `ITU-T T.81` requires eight bytes plus at least one three-byte component.
const FRAME_FIELDS_LENGTH: usize = 8;
const COMPONENT_LENGTH: usize = 3;
const MIN_FRAME_LENGTH: usize = FRAME_FIELDS_LENGTH + COMPONENT_LENGTH;
// Annex B requires both headers, four markers, and at least one coded byte.
const MIN_SCAN_LENGTH: usize = 8;
const MIN_PAGE_LENGTH: usize = 4 * MARKER_LENGTH + MIN_FRAME_LENGTH + MIN_SCAN_LENGTH + 1;
const HEIGHT_IN_FRAME: usize = 5;
const COMPONENTS_AFTER_HEIGHT: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JpegError {
    NotJpeg,
    Truncated,
    InvalidSegment { offset: usize },
    HeightExceedsFrame { reported: u16, available: u16 },
    NoFrameHeader,
}

impl core::fmt::Display for JpegError {
    fn fmt(&self, output: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NotJpeg => output.write_str("the scanner sent data without a JPEG start marker."),
            Self::Truncated => output.write_str("the scanner sent an incomplete JPEG."),
            Self::InvalidSegment { offset } => write!(
                output,
                "the JPEG contains an invalid segment at byte offset {offset}."
            ),
            Self::HeightExceedsFrame {
                reported,
                available,
            } => write!(
                output,
                "the scanner reported {reported} lines for a JPEG with {available} lines."
            ),
            Self::NoFrameHeader => output.write_str("the JPEG is missing its frame header."),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSize {
    pub width: u16,
    pub height: u16,
}

struct FrameHeader {
    marker: usize,
    height: usize,
    length: usize,
    restart: bool,
}

impl FrameHeader {
    fn size(&self, image: &[u8]) -> Result<FrameSize, JpegError> {
        let [y1, y2, x1, x2] = field(image, self.height).ok_or(JpegError::Truncated)?;
        Ok(FrameSize {
            height: u16::from_be_bytes([y1, y2]),
            width: u16::from_be_bytes([x1, x2]),
        })
    }

    fn components(&self, image: &[u8]) -> Result<u8, JpegError> {
        let offset = self
            .height
            .checked_add(COMPONENTS_AFTER_HEIGHT)
            .ok_or(JpegError::Truncated)?;
        field(image, offset)
            .map(|[count]| count)
            .ok_or(JpegError::Truncated)
    }
}

// Section B.2.4 permits coding tables, restart intervals, `APPn` segments, and comments.
const fn tables_or_metadata(marker: u8) -> bool {
    matches!(
        marker,
        0xc4 | 0xcc | 0xdb | DEFINE_RESTART_INTERVAL | 0xe0..=0xef | 0xfe
    )
}

// Table B.7 fixes the length at four bytes, including the length field.
fn restart_interval(segment: &[u8]) -> Option<bool> {
    let [0, 4, high, low] = segment else {
        return None;
    };
    Some(*high != 0 || *low != 0)
}

fn frame_header(image: &[u8], minimum_length: usize) -> Result<FrameHeader, JpegError> {
    if field(image, 0) != Some(START_OF_IMAGE) {
        return Err(JpegError::NotJpeg);
    }
    if image.len() < minimum_length {
        return Err(JpegError::Truncated);
    }
    let mut offset = START_OF_IMAGE.len();
    let mut restart = false;
    loop {
        let [prefix, marker] = field(image, offset).ok_or(JpegError::Truncated)?;
        if prefix != MARKER_PREFIX {
            return Err(JpegError::InvalidSegment { offset });
        }
        if marker == MARKER_PREFIX {
            offset = offset.checked_add(1).ok_or(JpegError::Truncated)?;
            continue;
        }
        if matches!(marker, START_OF_SCAN | END_OF_IMAGE) {
            return Err(JpegError::NoFrameHeader);
        }
        let body = offset
            .checked_add(MARKER_LENGTH)
            .ok_or(JpegError::Truncated)?;
        let length = field(image, body)
            .map(u16::from_be_bytes)
            .map(usize::from)
            .ok_or(JpegError::Truncated)?;
        let frame = matches!(marker, FIRST_FRAME_MARKER..=LAST_FRAME_MARKER);
        if !frame && !tables_or_metadata(marker) {
            return Err(JpegError::InvalidSegment { offset });
        }
        let minimum = if frame {
            MIN_FRAME_LENGTH
        } else {
            LENGTH_FIELD
        };
        if length < minimum {
            return Err(JpegError::InvalidSegment { offset });
        }
        if frame {
            return Ok(FrameHeader {
                marker: offset,
                height: offset
                    .checked_add(HEIGHT_IN_FRAME)
                    .ok_or(JpegError::Truncated)?,
                length,
                restart,
            });
        }
        let end = body.checked_add(length).ok_or(JpegError::Truncated)?;
        if marker == DEFINE_RESTART_INTERVAL {
            restart = restart_interval(image.get(body..end).ok_or(JpegError::Truncated)?)
                .ok_or(JpegError::InvalidSegment { offset })?;
        }
        offset = end;
    }
}

/// Reads the width and height from the image frame header.
///
/// # Errors
///
/// Refuses bytes that don't start an image, end before the width, break the marker segment structure, or reach the scan without a frame header.
pub fn frame_size(image: &[u8]) -> Result<FrameSize, JpegError> {
    frame_header(image, 0)?.size(image)
}

/// Reads the component count from the frame header.
/// Gray images have one component and color images have three.
///
/// # Errors
///
/// Refuses bytes that don't start an image, end before the count, break the marker segment structure, or reach the scan without a frame header.
pub fn components(image: &[u8]) -> Result<u8, JpegError> {
    frame_header(image, 0)?.components(image)
}

/// Writes `height` into the image frame header.
///
/// # Errors
///
/// Refuses bytes that don't start an image, end before the height, break the marker segment structure, or reach the scan without a frame header.
pub fn set_height(image: &mut [u8], height: u16) -> Result<(), JpegError> {
    let header = frame_header(image, 0)?;
    write_height(image, header.height, height)
}

fn checked_frame(image: &[u8], height: u16) -> Result<FrameHeader, JpegError> {
    let header = frame_header(image, MIN_PAGE_LENGTH)?;
    let count = usize::from(header.components(image)?);
    let size = header.size(image)?;
    // Section 8.3 specifies baseline coding for the scanner's output.
    if !matches!(image.get(header.marker..), Some([_, 0xc0, _, _, 8, ..]))
        || size.width == 0
        || height == 0
        || header.length
            != FRAME_FIELDS_LENGTH.saturating_add(count.saturating_mul(COMPONENT_LENGTH))
    {
        return Err(JpegError::InvalidSegment {
            offset: header.marker,
        });
    }
    if height > size.height {
        return Err(JpegError::HeightExceedsFrame {
            reported: height,
            available: size.height,
        });
    }
    Ok(header)
}

/// Checks the frame, scan boundaries, and end marker before correcting a scanned page.
/// Leaves any zero padding after the marker intact.
///
/// # Errors
///
/// Refuses malformed headers, zero dimensions, and missing end markers without changing the page.
/// The correction in section 8.4 can remove filler lines but can't add lines to the frame.
pub fn finish_page(image: &mut [u8], height: u16) -> Result<(), JpegError> {
    let header = checked_frame(image, height)?;
    let (frame, tail) = image
        .get(header.marker..)
        .and_then(|frame| frame.get(MARKER_LENGTH..))
        .and_then(|body| body.split_at_checked(header.length))
        .ok_or(JpegError::Truncated)?;
    let fields = frame
        .get(FRAME_FIELDS_LENGTH..)
        .ok_or(JpegError::Truncated)?;
    let (components, _) = fields.as_chunks::<COMPONENT_LENGTH>();
    let mut pending = frame_components(components).ok_or(JpegError::InvalidSegment {
        offset: header.marker,
    })?;
    scans(tail, components.len(), &mut pending, header.restart).ok_or(JpegError::Truncated)?;
    write_height(image, header.height, height)
}

// A zero position denotes an undeclared component or one already consumed by another scan.
// The positions of the declared components start at one and fit in the frame count byte.
#[derive(Clone, Copy, Default)]
struct Component {
    position: u8,
    units: u8,
}

type Components = [Component; 256];

fn frame_components(fields: &[[u8; 3]]) -> Option<Components> {
    let mut pending = [Component::default(); 256];
    for (position, &[id, sampling, table]) in (1..=u8::MAX).zip(fields) {
        let slot = pending.get_mut(usize::from(id))?;
        let horizontal = sampling >> 4;
        let vertical = sampling & 15;
        if slot.position != 0
            || !(1..=4).contains(&horizontal)
            || !(1..=4).contains(&vertical)
            || table > 3
        {
            return None;
        }
        *slot = Component {
            position,
            units: horizontal.checked_mul(vertical)?,
        };
    }
    Some(pending)
}

// Sections A.2 and B.2.3 constrain the selector order and the number of interleaved units.
fn select_components(body: &[u8], pending: &mut Components) -> Option<usize> {
    let [count @ 1..=4, fields @ .., 0, 63, 0] = body else {
        return None;
    };
    let (pairs, rest) = fields.as_chunks::<2>();
    if pairs.len() != usize::from(*count) || !rest.is_empty() {
        return None;
    }
    let mut last = 0;
    let mut units = 0_u8;
    for &[id, tables] in pairs {
        let component = core::mem::take(pending.get_mut(usize::from(id))?);
        if component.position <= last || tables & !0x11 != 0 {
            return None;
        }
        last = component.position;
        units = units.checked_add(component.units)?;
    }
    (*count == 1 || units <= 10).then_some(pairs.len())
}

// Annex B of `ITU-T T.81` places at least one scan between the frame and the end marker.
// A table or comment can contain marker bytes, so skip it by its declared length.
fn scans(
    mut input: &[u8],
    mut remaining: usize,
    pending: &mut Components,
    mut restart: bool,
) -> Option<()> {
    while remaining != 0 {
        let [MARKER_PREFIX, marker, rest @ ..] = input else {
            return None;
        };
        match *marker {
            MARKER_PREFIX => {
                input = input.get(1..)?;
                continue;
            }
            kind if kind == START_OF_SCAN || tables_or_metadata(kind) => {}
            _ => return None,
        }
        let length = usize::from(u16::from_be_bytes(*rest.first_chunk()?));
        let (segment, next) = rest.split_at_checked(length)?;
        let body = segment.get(LENGTH_FIELD..)?;
        input = next;
        if *marker == DEFINE_RESTART_INTERVAL {
            restart = restart_interval(segment)?;
        } else if *marker == START_OF_SCAN {
            remaining = remaining.checked_sub(select_components(body, pending)?)?;
            input = after_scan(input, restart)?;
        }
    }
    // Figure B.2 permits tables and metadata before a scan, so only the end marker can follow the last scan.
    let [MARKER_PREFIX, END_OF_IMAGE, padding @ ..] = input else {
        return None;
    };
    padding.iter().all(|&byte| byte == 0).then_some(())
}

// FF 00 represents a data byte, and restart markers separate nonempty coded segments.
fn after_scan(mut bytes: &[u8], restart: bool) -> Option<&[u8]> {
    let mut data = false;
    let mut next = FIRST_RESTART;
    loop {
        match bytes {
            [] | [_] | [MARKER_PREFIX, MARKER_PREFIX, 0, ..] => return None,
            [MARKER_PREFIX, MARKER_PREFIX, ..] => bytes = bytes.get(1..)?,
            [MARKER_PREFIX, 0, rest @ ..] => {
                data = true;
                bytes = rest;
            }
            [
                MARKER_PREFIX,
                marker @ FIRST_RESTART..=LAST_RESTART,
                rest @ ..,
            ] => {
                if !restart || !data || *marker != next {
                    return None;
                }
                next = if next == LAST_RESTART {
                    FIRST_RESTART
                } else {
                    next.checked_add(1)?
                };
                data = false;
                bytes = rest;
            }
            [MARKER_PREFIX, ..] => return data.then_some(bytes),
            [_, rest @ ..] => {
                data = true;
                bytes = rest;
            }
        }
    }
}

fn write_height(image: &mut [u8], offset: usize, height: u16) -> Result<(), JpegError> {
    let target = image
        .get_mut(offset..)
        .and_then(|rest| rest.first_chunk_mut::<2>())
        .ok_or(JpegError::Truncated)?;
    *target = height.to_be_bytes();
    Ok(())
}
