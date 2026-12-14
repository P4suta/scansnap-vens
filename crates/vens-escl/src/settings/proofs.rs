use super::{Requested, Sides, Unsupported, accept};

fn choice(valid: &'static str, invalid: &'static str) -> (Option<&'static str>, bool) {
    match kani::any::<u8>() {
        0 => (None, true),
        1 => (Some(valid), true),
        _ => (Some(invalid), false),
    }
}

#[kani::proof]
#[kani::unwind(12)]
fn offered_settings() {
    let (input_source, source) = choice("Feeder", "Platen");
    let (color_mode, color) = choice("RGB24", "Gray8");
    let (document_format, format) = choice("image/jpeg", "image/png");
    let (document_format_ext, extended) = choice("image/jpeg", "image/tiff");
    let (x_resolution, x) = choice("300", "600");
    let (y_resolution, y) = choice("300", "200");
    let (duplex, sides) = match kani::any::<u8>() {
        0 => (None, Ok(Sides::Front)),
        1 => (Some("0"), Ok(Sides::Front)),
        2 => (Some("false"), Ok(Sides::Front)),
        3 => (Some("1"), Ok(Sides::Both)),
        4 => (Some("true"), Ok(Sides::Both)),
        _ => (Some("both"), Err(Unsupported::Duplex)),
    };
    let result = accept(&Requested {
        input_source,
        color_mode,
        document_format,
        document_format_ext,
        x_resolution,
        y_resolution,
        duplex,
    });
    let expected = match (source, color, format && extended, x && y) {
        (false, ..) => Err(Unsupported::InputSource),
        (true, false, ..) => Err(Unsupported::ColorMode),
        (true, true, false, _) => Err(Unsupported::DocumentFormat),
        (true, true, true, false) => Err(Unsupported::Resolution),
        (true, true, true, true) => sides,
    };
    kani::assert(
        result.map(|settings| settings.sides()) == expected,
        "Return the requested sides or the first unsupported setting.",
    );
    kani::cover!(result.is_ok() && duplex.is_none(), "default simplex");
    kani::cover!(
        result.is_ok() && sides == Ok(Sides::Both),
        "accepted duplex"
    );
    kani::cover!(
        result == Err(Unsupported::InputSource) && !source && !color,
        "input source before color mode"
    );
    kani::cover!(
        result == Err(Unsupported::ColorMode) && !color && !format,
        "color mode before format"
    );
    kani::cover!(
        result == Err(Unsupported::DocumentFormat)
            && document_format.is_some()
            && format
            && !extended
            && !x,
        "conflicting document formats"
    );
    kani::cover!(
        result == Err(Unsupported::Resolution)
            && x_resolution.is_some()
            && y_resolution.is_some()
            && x != y
            && sides.is_err(),
        "unequal resolution"
    );
    kani::cover!(
        result == Err(Unsupported::Resolution) && !x && y_resolution.is_none(),
        "unsupported X with omitted Y"
    );
    kani::cover!(
        result == Err(Unsupported::Resolution) && !y && x_resolution.is_none(),
        "unsupported Y with omitted X"
    );
    kani::cover!(result == Err(Unsupported::Duplex), "invalid duplex alone");
}
