// Every supported request fits in 128 bytes and puts at most 16 bytes in any one field.
#[kani::proof]
#[kani::unwind(17)]
fn wire_fields() {
    let mut frame: [u8; 128] = kani::any();
    let bytes: [u8; 16] = kani::any();
    let offset: usize = kani::any();
    let length: usize = kani::any();
    let width: usize = kani::any();
    let index: usize = kani::any();
    kani::assume(length <= frame.len() && width <= bytes.len() && index < frame.len());
    let before = frame[index];
    super::put(&mut frame[..length], offset, &bytes[..width]);
    if offset <= index && index < length && index - offset < width {
        assert_eq!(frame[index], bytes[index - offset]);
    } else {
        assert_eq!(frame[index], before);
    }
    kani::cover!(
        offset == 48 && width == 12 && index == 59 && length == 64,
        "last image request byte"
    );
    kani::cover!(
        offset == 108 && width == 8 && index == 115 && length == 128,
        "last host identifier byte"
    );
    kani::cover!(
        offset == 31 && width == 2 && length == 32 && index == 31,
        "short destination"
    );
    kani::cover!(
        offset == usize::MAX && length == 128 && width == 16,
        "offset beyond the frame"
    );
}

// A short frame takes precedence over the key, which takes precedence over field extraction.
#[kani::proof]
#[kani::unwind(6)]
fn keyed_word() {
    use super::FrameError;

    let frame: [u8; 40] = kani::any();
    let size: usize = kani::any();
    kani::assume(size <= frame.len());
    let minimum: usize = kani::any();
    let key: usize = kani::any();
    let offset: usize = kani::any();
    let bytes = &frame[..size];
    let short = FrameError::Truncated {
        expected: minimum,
        actual: size,
    };
    let fits = |start: usize| start <= size && size - start >= 4;
    let keyed = fits(key) && frame[key..key + 4] == *b"VENS";
    let expected = if size < minimum {
        Err(short)
    } else if !keyed {
        Err(FrameError::ForeignKey)
    } else if !fits(offset) {
        Err(short)
    } else {
        Ok([
            frame[offset],
            frame[offset + 1],
            frame[offset + 2],
            frame[offset + 3],
        ])
    };
    assert_eq!(
        super::keyed_field::<4>(bytes, minimum, key, offset),
        expected
    );
    kani::cover!(
        size == 40 && minimum == 40 && key == 4 && offset == 12 && expected.is_ok(),
        "command status field"
    );
    kani::cover!(
        size == 12 && minimum == 12 && key == 0 && offset == 8 && expected.is_ok(),
        "last word of short reply"
    );
    kani::cover!(size == 15 && minimum == 16 && !keyed, "length before key");
    kani::cover!(
        size >= minimum && keyed && offset == usize::MAX,
        "unrepresentable end offset"
    );
}
