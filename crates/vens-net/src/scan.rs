use vens_core::{
    job::{JobError, Pause, Step, Summary, start},
    keepalive::Elapsed,
    scan::Side,
};

use crate::{
    channel::{ChannelError, CommandChannel, Stream},
    keepalive::Keepalive,
};

pub trait Clock {
    fn wait(&mut self, pause: Pause);

    /// Reads a monotonic clock.
    fn now(&mut self) -> Elapsed;
}

pub trait PageSink {
    type Error;

    /// # Errors
    ///
    /// Reports the sink's own failure to keep the bytes.
    fn append(&mut self, sheet: u32, side: Side, data: &[u8]) -> Result<(), Self::Error>;

    /// # Errors
    ///
    /// Reports the sink's own failure to complete the side.
    fn finish(&mut self, sheet: u32, side: Side, height: u16) -> Result<(), Self::Error>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum ScanError<P, K> {
    Channel(ChannelError<P>),
    Sink(K),
    Job(JobError),
}

/// Runs one scan job to its end and hands every image byte to the sink.
///
/// The keepalive ticks before every command with the time that the clock reads at that moment.
///
/// # Errors
///
/// Fails when the command channel fails, the sink fails, or the job ends with an error.
/// A disconnect during cleanup leaves the original job or storage error in place.
pub fn run<S: Stream, C: Clock, A: Keepalive, K: PageSink>(
    channel: &mut CommandChannel<S>,
    clock: &mut C,
    keepalive: &mut A,
    sink: &mut K,
    buffer: &mut [u8],
) -> Result<Summary, ScanError<S::Error, K::Error>> {
    let mut step = start();
    let mut storage_failure = None;
    let result = loop {
        step = match step {
            Step::Execute(awaiting) => {
                keepalive.tick(clock.now());
                let reply = match channel.execute(&awaiting.command(), buffer) {
                    Ok(reply) => reply,
                    Err(error) => {
                        break Err(awaiting
                            .prior_failure()
                            .map_or(ScanError::Channel(error), ScanError::Job));
                    }
                };
                awaiting.replied(reply.status, reply.data)
            }
            Step::Pause(paused) => {
                clock.wait(paused.pause());
                paused.resumed()
            }
            Step::Store(storing) => {
                match sink.append(storing.sheet_number(), storing.side(), storing.data()) {
                    Ok(()) => storing.stored(),
                    Err(error) => {
                        storage_failure = Some(error);
                        storing.rejected()
                    }
                }
            }
            Step::Finish(finishing) => {
                match sink.finish(
                    finishing.sheet_number(),
                    finishing.side(),
                    finishing.height(),
                ) {
                    Ok(()) => finishing.finished(),
                    Err(error) => {
                        storage_failure = Some(error);
                        finishing.rejected()
                    }
                }
            }
            Step::Done(summary) => break Ok(summary),
            Step::Failed(error) => break Err(ScanError::Job(error)),
        };
    };
    match storage_failure {
        Some(error) => Err(ScanError::Sink(error)),
        None => result,
    }
}
