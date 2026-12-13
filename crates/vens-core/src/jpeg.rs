#[cfg(kani)]
mod proofs;

use crate::wire::field;

const START_OF_IMAGE: [u8; 2] = [0xFF, 0xD8];
const MARKER_PREFIX: u8 = 0xFF;
const FIRST_FRAME_MARKER: u8 = 0xC0;
const LAST_FRAME_MARKER: u8 = 0xC2;
const START_OF_SCAN: u8 = 0xDA;
const END_OF_IMAGE: u8 = 0xD9;
const MARKER_LENGTH: usize = 2;
const LENGTH_FIELD: usize = 2;
// Table B.2 of `ITU-T T.81` requires eight bytes plus at least one three-byte component.
const FRAME_FIELDS_LENGTH: usize = 8;
const COMPONENT_LENGTH: usize = 3;
const MIN_FRAME_LENGTH: usize = FRAME_FIELDS_LENGTH + COMPONENT_LENGTH;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSize {
    pub width: u16,
    pub height: u16,
}

struct FrameHeader {
    marker: usize,
    height: usize,
    length: usize,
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

fn frame_header(image: &[u8]) -> Result<FrameHeader, JpegError> {
    if field(image, 0) != Some(START_OF_IMAGE) {
        return Err(JpegError::NotJpeg);
    }
    let mut offset = START_OF_IMAGE.len();
    loop {
        let [prefix, marker] = field(image, offset).ok_or(JpegError::Truncated)?;
        if prefix != MARKER_PREFIX {
            return Err(JpegError::InvalidSegment { offset });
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
            });
        }
        offset = body.checked_add(length).ok_or(JpegError::Truncated)?;
    }
}

/// Reads the width and height from the image frame header.
///
/// # Errors
///
/// Refuses bytes that don't start an image, end before the width, break the marker segment structure, or reach the scan without a frame header.
pub fn frame_size(image: &[u8]) -> Result<FrameSize, JpegError> {
    frame_header(image)?.size(image)
}

/// Reads the component count from the frame header.
/// Gray images have one component and color images have three.
///
/// # Errors
///
/// Refuses bytes that don't start an image, end before the count, break the marker segment structure, or reach the scan without a frame header.
pub fn components(image: &[u8]) -> Result<u8, JpegError> {
    frame_header(image)?.components(image)
}

/// Writes `height` into the image frame header.
///
/// # Errors
///
/// Refuses bytes that don't start an image, end before the height, break the marker segment structure, or reach the scan without a frame header.
pub fn set_height(image: &mut [u8], height: u16) -> Result<(), JpegError> {
    let header = frame_header(image)?;
    write_height(image, header.height, height)
}

/// Checks the frame and end marker before correcting a scanned page for delivery.
/// Leaves any zero padding after the marker intact.
///
/// # Errors
///
/// Refuses malformed headers, zero dimensions, and missing end markers without changing the page.
/// The correction in section 8.4 can remove filler lines but can't add lines to the frame.
pub fn finish_page(image: &mut [u8], height: u16) -> Result<(), JpegError> {
    let header = frame_header(image)?;
    let count = usize::from(header.components(image)?);
    let size = header.size(image)?;
    if size.width == 0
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
    let tail = image
        .get(header.marker..)
        .and_then(|frame| frame.get(MARKER_LENGTH..))
        .and_then(|body| body.get(header.length..))
        .ok_or(JpegError::Truncated)?;
    let mut ending = tail.iter().rev().copied().skip_while(|byte| *byte == 0);
    if ending.next() != Some(END_OF_IMAGE) || ending.next() != Some(MARKER_PREFIX) {
        return Err(JpegError::Truncated);
    }
    write_height(image, header.height, height)
}

fn write_height(image: &mut [u8], offset: usize, height: u16) -> Result<(), JpegError> {
    let target = image
        .get_mut(offset..)
        .and_then(|rest| rest.first_chunk_mut::<2>())
        .ok_or(JpegError::Truncated)?;
    *target = height.to_be_bytes();
    Ok(())
}
