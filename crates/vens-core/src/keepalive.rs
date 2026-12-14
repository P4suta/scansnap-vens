#[cfg(kani)]
mod proofs;

const INTERVAL: u64 = 15_000;
const RETRY: u64 = 500;
const ATTEMPTS: u8 = 3;

/// Milliseconds since an arbitrary start, taken from a monotonic clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Elapsed(u64);

impl Elapsed {
    #[must_use]
    pub const fn from_millis(millis: u64) -> Self {
        Self(millis)
    }

    #[must_use]
    pub const fn millis(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    Send,
    Wait,
}

/// Decides when a host that holds the reserve sends keepalive packets.
///
/// A round starts every 15 s from the start, and each round sends up to 3 packets half a second apart until the scanner answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule {
    start: u64,
    round: u64,
    sent: u8,
    answered: bool,
    last: u64,
}

impl Schedule {
    #[must_use]
    pub const fn starting(now: Elapsed) -> Self {
        Self {
            start: now.0,
            round: 0,
            sent: 0,
            answered: false,
            last: now.0,
        }
    }

    /// Records the scanner's answer, which ends the current round.
    #[must_use]
    pub const fn answered(self) -> Self {
        Self {
            answered: true,
            ..self
        }
    }

    /// Returns the keepalive decision at `now` and the updated schedule.
    #[must_use]
    pub fn poll(self, now: Elapsed) -> (Self, Due) {
        self.poll_in_round(now, self.round_number(now.0))
    }

    fn poll_in_round(self, now: Elapsed, round: u64) -> (Self, Due) {
        let schedule = if round > self.round {
            Self {
                round,
                sent: 0,
                answered: false,
                ..self
            }
        } else {
            self
        };
        let spaced = schedule.sent == 0 || now.0.saturating_sub(schedule.last) >= RETRY;
        if schedule.answered || schedule.sent >= ATTEMPTS || !spaced {
            return (schedule, Due::Wait);
        }
        (
            Self {
                sent: schedule.sent.saturating_add(1),
                last: now.0,
                ..schedule
            },
            Due::Send,
        )
    }

    fn round_number(self, now: u64) -> u64 {
        now.saturating_sub(self.start)
            .checked_div(INTERVAL)
            .unwrap_or(0)
    }
}
