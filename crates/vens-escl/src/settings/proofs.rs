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
    let supported = source && color && format && extended && x && y;
    assert_eq!(result.is_ok(), supported && sides.is_ok());
    if supported {
        assert_eq!(result.map(|settings| settings.sides()), sides);
    }
    kani::cover!(result.is_ok() && duplex.is_none(), "default simplex");
    kani::cover!(
        result.is_ok() && sides == Ok(Sides::Both),
        "accepted duplex"
    );
    kani::cover!(
        result == Err(Unsupported::DocumentFormat) && format && !extended,
        "conflicting document formats"
    );
    kani::cover!(
        result == Err(Unsupported::Resolution) && x != y,
        "unequal resolution"
    );
}
