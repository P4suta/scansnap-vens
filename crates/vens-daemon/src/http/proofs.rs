use super::{Body, Field, Response, message};
use vens_escl::bridge::{Conflict, Fault, Observation, Unavailable};

fn empty(response: &Response<Vec<u8>>, expected: (u16, &str)) {
    let reply = message(response);
    assert_eq!(reply.status, expected);
    assert!(reply.field.is_none());
    assert!(matches!(reply.body, Body::Empty));
}

// The bridge proofs cover both orders of the final request and the end of the job.
#[kani::proof]
#[kani::unwind(21)]
fn next_document() {
    // At most 256 image replies fit on one side, each with a two-byte prefix.
    const MAXIMUM: usize = 256 * (0x0030_0040 - 2);
    let length: usize = kani::any();
    kani::assume(length <= MAXIMUM);
    let mut page = vec![0; length];
    if let Some(last) = page.last_mut() {
        *last = kani::any();
    }
    let start = page.as_ptr();
    let response = Response::Page(page);
    let reply = message(&response);
    assert_eq!(reply.status, (200, "OK"));
    assert!(matches!(
        reply.field,
        Some(Field::ContentType("image/jpeg"))
    ));
    assert!(
        matches!(reply.body, Body::Bytes(bytes) if bytes.as_ptr() == start && bytes.len() == length)
    );
    kani::cover!(length == MAXIMUM, "all image fragments");
    empty(&Response::NotFound, (404, "Not Found"));
    empty(
        &Response::Unavailable(Unavailable::Superseded),
        (503, "Service Unavailable"),
    );
    let fault = match kani::any::<u8>() {
        0 => Fault::Jam,
        1 => Fault::DoubleFeed,
        2 => Fault::Scanner,
        3 => Fault::CoverOpen,
        _ => Fault::Lost,
    };
    let conflict = Observation::Fault(fault).conflict();
    assert_eq!(conflict, Conflict::Failed(fault));
    empty(&Response::Conflict(conflict), (409, "Conflict"));
    kani::cover!(fault == Fault::Jam, "jam after delivery");
    kani::cover!(fault == Fault::CoverOpen, "cover warning after delivery");
    kani::cover!(
        fault == Fault::DoubleFeed,
        "possible overlap after delivery"
    );
    kani::cover!(fault == Fault::Scanner, "scan failure after delivery");
    kani::cover!(fault == Fault::Lost, "gap after delivery");
}
