//! Read the request as a peer would, using only sections 7.1 and 8.1 through 8.4.
//! The supported host profile fixes unlisted bytes and unknown settings to the recordings.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(kani, derive(kani::Arbitrary))]
pub(crate) enum Operation {
    Cancel,
    PreRead,
    Parameters,
    Status,
    Start,
    Feed,
    Image { page: u8, sequence: u8 },
    Measure { page: u8 },
    Sense,
    End,
}

fn word(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*data.get(offset..)?.first_chunk()?))
}

// The supported profile uses 300 dpi on both axes and a window width of `0x2880`.
pub(crate) fn pre_read(data: &[u8]) -> bool {
    data.len() == 32
        && word(data, 0) == Some(0x012c_012c)
        && word(data, 4) == Some(0x2880)
        && word(data, 8) == Some(0x4350)
        && data.get(12) == Some(&5)
        && data.get(13..) == Some(&[0; 19])
}

pub(crate) fn parameters(data: &[u8]) -> bool {
    let Some((settings, window)) = data.split_at_checked(32) else {
        return false;
    };
    settings.starts_with(&[
        0, 3, 1, 1, 0x88, 0, 0xc1, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80,
    ]) && matches!(settings.get(13..), Some([zeros @ .., 0x30]) if zeros == [0; 18])
        && matches!(window, [0, 0x10, ..])
        && word(window, 2) == Some(0x012c_012c)
        && word(window, 6) == Some(0x0582_0d00)
        && word(window, 10) == Some(0x2880)
        && word(window, 14) == Some(0xa543)
        && matches!(window.get(18..30), Some([4, zeros @ ..]) if zeros == [0; 11])
        && matches!(window.get(30..), Some([1, zeros @ ..]) if zeros == [0; 17])
}

pub(crate) fn decode(header: &[u8], payload: &[u8]) -> Option<Operation> {
    let sent = u32::try_from(payload.len()).ok()?;
    if header.len() != 64
        || word(header, 0)? != 64_u32.checked_add(sent)?
        || header.get(4..8)? != b"VENS"
        || word(header, 8)? != 1
        || word(header, 12)? != 0
        || header.get(22..24)? != [0, 0]
        || word(header, 28)? != 0
        || word(header, 40)? != sent
        || word(header, 44)? != 0
    {
        return None;
    }
    let size = usize::try_from(word(header, 32)?).ok()?;
    let (block, padding) = header.get(48..)?.split_at_checked(size)?;
    if padding.iter().any(|&byte| byte != 0) {
        return None;
    }
    match (block, word(header, 36)?, payload) {
        ([0xd8, 0, 0, 0, 0, 0], 0, []) => Some(Operation::Cancel),
        ([0xe9, 0, 0, 0, 0, 0, 0, 32, 0, 0], 0, data) if pre_read(data) => Some(Operation::PreRead),
        ([0xd4, 0, 0, 0, 80, 0], 0, data) if parameters(data) => Some(Operation::Parameters),
        ([0xc2, 0, 0, 0, 0, 0, 0, 0, 48, 0], 48, []) => Some(Operation::Status),
        ([0xd5, 0, 0, 0, 8, 8], 8, [0, 0, 0, 0, 0, 0, 0, 0]) => Some(Operation::Start),
        ([0xe0, 0, 0, 0, 0, 0], 0, []) => Some(Operation::Feed),
        ([0x28, 0, 0, 0, 0, window, 0x30, 0, 0, 0, page, sequence], 0x30_0000, [])
            if *window == (page & 1) << 7 =>
        {
            Some(Operation::Image {
                page: *page,
                sequence: *sequence,
            })
        }
        ([0x28, 0, 0x80, 0, 0, window, 0, 0, 32, 0, page, 0], 32, [])
            if *window == (page & 1) << 7 =>
        {
            Some(Operation::Measure { page: *page })
        }
        ([3, 0, 0, 0, 18, 0], 18, []) => Some(Operation::Sense),
        ([0xd6, 0, 0, 0, 0, 0], 0, []) => Some(Operation::End),
        _ => None,
    }
}
