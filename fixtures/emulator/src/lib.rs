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

/// Repeats the front identifier on the second back and keeps the recorded sense exchange before cleanup.
#[must_use]
pub fn repeated_front() -> Option<Vec<Event>> {
    let mut events = marked_stack()?;
    let back = events
        .iter()
        .position(|event| event.bytes.starts_with(&[3, 0, 0xff, 0xd8]))?;
    *events.get_mut(back)?.bytes.first_mut()? = 2;
    let end = events.iter().position(|event| {
        event.channel == Channel::Command
            && event.direction == Direction::Sent
            && event.bytes.get(48) == Some(&0xd6)
    })?;
    let (measurement, _) = events.iter().enumerate().skip(back).find(|(_, event)| {
        event.channel == Channel::Command
            && event.direction == Direction::Sent
            && event.bytes.get(48..51) == Some(&[0x28, 0, 0x80])
    })?;
    events.drain(measurement..end);
    Some(events)
}

/// Keeps the recorded payload length but removes the end marker from the second back.
#[must_use]
pub fn incomplete_back() -> Option<Vec<Event>> {
    let mut events = marked_stack()?;
    let (back, image) = events
        .iter_mut()
        .enumerate()
        .find(|(_, event)| event.bytes.starts_with(&[3, 0, 0xff, 0xd8]))?;
    let [.., 0xff, last @ 0xd9] = image.bytes.as_mut_slice() else {
        return None;
    };
    *last = 0;
    let mut commands = events.iter().enumerate().skip(back).filter(|(_, event)| {
        event.channel == Channel::Command && event.direction == Direction::Sent
    });
    let (feed, _) = commands.find(|(_, event)| event.bytes.get(48) == Some(&0xe0))?;
    let (end, _) = commands.find(|(_, event)| event.bytes.get(48) == Some(&0xd6))?;
    events.drain(feed..end);
    Some(events)
}
