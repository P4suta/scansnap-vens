//! Plays a recorded scanner exchange back through the host's port traits.

pub mod network;
pub mod redact;
pub mod replay;
pub mod session;

use vens_net::trace::{self, Channel, Direction, Event};

/// Marks the comment segment of each synthetic image with its position in feed order.
#[must_use]
pub fn marked_stack() -> Option<Vec<Event>> {
    let mut events = trace::parse(include_str!("../traces/three-duplex-sheets.trace")).ok()?;
    let mut tags = b"ABCDEF".iter();
    for event in &mut events {
        if let [_, 0, 0xff, 0xd8, 0xff, 0xfe, 0, 0x11, tag, ..] = event.bytes.as_mut_slice() {
            *tag = *tags.next()?;
        }
    }
    tags.next().is_none().then_some(events)
}

fn end_before(mut events: Vec<Event>, command: &[u8], prior: usize) -> Option<Vec<Event>> {
    let mut requests = events.iter().enumerate().filter_map(|(index, event)| {
        if event.channel != Channel::Command
            || event.direction != Direction::Sent
            || event.bytes.len() != 64
        {
            return None;
        }
        Some((index, event.bytes.get(48..)?))
    });
    let (stop, _) = requests
        .by_ref()
        .filter(|(_, block)| block.starts_with(command))
        .nth(prior)?;
    let (end, _) = requests.find(|(_, block)| block.starts_with(&[0xd6]))?;
    events.drain(stop..end);
    Some(events)
}

/// Keeps the diagnosis of a rejected fragment and skips its measurement and all later reads.
#[must_use]
pub fn reject_fragment(events: Vec<Event>, completed_sides: usize) -> Option<Vec<Event>> {
    end_before(events, &[0x28, 0, 0x80], completed_sides)
}

/// Repeats the front identifier on the second back and keeps the recorded sense exchange before cleanup.
#[must_use]
pub fn repeated_front() -> Option<Vec<Event>> {
    let mut events = marked_stack()?;
    let back = events
        .iter_mut()
        .find(|event| event.bytes.starts_with(&[3, 0, 0xff, 0xd8]))?;
    *back.bytes.first_mut()? = 2;
    reject_fragment(events, 3)
}

/// Keeps the recorded payload length but removes the end marker from the second back.
#[must_use]
pub fn incomplete_back() -> Option<Vec<Event>> {
    let mut events = marked_stack()?;
    let image = events
        .iter_mut()
        .find(|event| event.bytes.starts_with(&[3, 0, 0xff, 0xd8]))?;
    let [.., 0xff, last @ 0xd9] = image.bytes.as_mut_slice() else {
        return None;
    };
    *last = 0;
    end_before(events, &[0xe0], 2)
}
