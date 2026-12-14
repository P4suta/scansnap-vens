use super::{CaptureError, image_total};

#[kani::proof]
fn page_references() {
    use super::{CATALOG, PAGE_TREE, page_objects};

    let index: usize = kani::any();
    let objects = page_objects(index);
    if index >= 256 {
        assert_eq!(objects, Err(CaptureError::Limit));
        kani::cover!(index == 256, "first page beyond capacity");
        kani::cover!(index == usize::MAX, "unrepresentable page index");
        return;
    }
    let Ok([page, image, stream]) = objects else {
        panic!("missing PDF objects");
    };
    assert!(CATALOG < PAGE_TREE && PAGE_TREE < page);
    assert_eq!(page.get() as usize, 3 * (index + 1));
    assert_eq!(image.get(), page.get() + 1);
    assert_eq!(stream.get(), image.get() + 1);
    kani::cover!(
        index == 0 && page.get() == 3,
        "first page after document objects"
    );
    kani::cover!(index == 255 && stream.get() == 770, "last content stream");
    let earlier: usize = kani::any();
    if earlier < index {
        let Ok([_, _, prior_stream]) = page_objects(earlier) else {
            panic!("missing earlier page");
        };
        assert!(prior_stream < page);
        kani::cover!(
            earlier == 254 && index == 255,
            "separate final front and back"
        );
    }
}

#[kani::proof]
fn capture_limits() {
    let pages: usize = kani::any();
    let stored: usize = kani::any();
    let incoming: usize = kani::any();
    let total = stored as u128 + incoming as u128;
    let limit = 268_435_456_u128;
    let result = image_total(pages, stored, incoming);
    if pages < 256 && total <= limit {
        let Ok(accepted) = result else {
            panic!("image within the limits")
        };
        assert_eq!(accepted as u128, total);
        kani::cover!(
            pages == 255 && total == limit && incoming == 1,
            "last byte of final side"
        );
    } else {
        assert_eq!(result, Err(CaptureError::Limit));
        kani::cover!(pages == 256 && total == 1, "first byte beyond side limit");
        kani::cover!(
            pages == 0 && total == limit + 1,
            "first byte beyond image limit"
        );
        kani::cover!(
            pages == 1 && stored == 1 && incoming == usize::MAX,
            "image byte count overflow"
        );
    }
}
