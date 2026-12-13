use super::{ButtonEvent, NonZeroU8, RecentPresses};

#[kani::proof]
#[kani::unwind(5)]
fn button_packets() {
    let bytes: [u8; 49] = kani::any();
    let length: usize = kani::any();
    kani::assume(length <= bytes.len());
    let decoded = ButtonEvent::decode(&bytes[..length]);
    let code = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let key = &bytes[4..8] == b"VENS";
    let expected = match (length, key, code, NonZeroU8::new(bytes[16])) {
        (48, true, 1, Some(sequence)) => Some(ButtonEvent::Press(sequence)),
        (48, true, 16, Some(_)) => Some(ButtonEvent::PowerOff),
        _ => None,
    };
    assert_eq!(decoded, expected);
    kani::cover!(
        matches!(decoded, Some(ButtonEvent::Press(_))) && bytes[16] == 255,
        "last button sequence"
    );
    kani::cover!(decoded == Some(ButtonEvent::PowerOff), "power off");
    kani::cover!(
        length == 48 && key && code == 1 && bytes[16] == 0,
        "zero button sequence"
    );
    kani::cover!(
        length == 49 && key && code == 1 && bytes[16] == 1,
        "oversized notification"
    );
}

#[kani::proof]
#[kani::unwind(18)]
fn press_history() {
    let before: [u8; 16] = kani::any();
    let Some(sequence) = NonZeroU8::new(kani::any()) else {
        return;
    };
    let mut history = RecentPresses(before);
    let fresh = history.accept(sequence);
    let duplicate = before.iter().any(|old| *old == sequence.get());
    assert_ne!(fresh, duplicate);

    let probe: usize = kani::any();
    kani::assume(probe < 16);
    let expected = match (duplicate, probe) {
        (true, _) => before[probe],
        (false, 15) => sequence.get(),
        (false, _) => before[probe + 1],
    };
    assert_eq!(history.0[probe], expected);
    assert!(!history.accept(sequence));
    assert_eq!(history.0[probe], expected);
    kani::cover!(
        duplicate && before[0] == sequence.get(),
        "oldest press repeated"
    );
    kani::cover!(
        fresh && before[0] != 0 && before[0] != before[1],
        "oldest press evicted"
    );
    kani::cover!(
        fresh && before[15] == 255 && sequence.get() == 1,
        "button sequence wrap"
    );
}
