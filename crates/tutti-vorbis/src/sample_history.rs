//! The samples that the encoder still needs.

use alloc::vec;
use alloc::vec::Vec;
use core::ops::Range;

use tutti_buffers::{Interleaved, Planes};

/// The last samples of a signal.
#[derive(Debug)]
pub(crate) struct SampleHistory {
    channels: Vec<Vec<f32>>,
    /// The position of the first sample in `channels`, in frames.
    start: u64,
    is_complete: bool,
}

impl SampleHistory {
    pub(crate) fn new(channel_count: usize) -> Self {
        Self {
            channels: vec![Vec::new(); channel_count],
            start: 0,
            is_complete: false,
        }
    }

    pub(crate) fn push_interleaved(&mut self, block: Interleaved<'_, f32>) {
        let samples = block.samples();
        let channel_count = self.channels.len();
        for (index, channel) in self.channels.iter_mut().enumerate() {
            channel.extend(samples.iter().skip(index).step_by(channel_count));
        }
    }

    pub(crate) fn push_planes(&mut self, block: &Planes<'_, f32>) {
        for (index, channel) in self.channels.iter_mut().enumerate() {
            channel.extend_from_slice(block.plane(index));
        }
    }

    /// States that no more samples follow.
    pub(crate) fn complete(&mut self) {
        self.is_complete = true;
    }

    pub(crate) fn is_complete(&self) -> bool {
        self.is_complete
    }

    /// Returns the number of frames of the whole signal so far.
    pub(crate) fn end(&self) -> u64 {
        self.start + self.channels[0].len() as u64
    }

    /// Returns the samples of a channel at the positions `range`, which must still exist.
    pub(crate) fn slice(&self, channel: usize, range: Range<u64>) -> &[f32] {
        let index = |position: u64| (position - self.start) as usize;
        &self.channels[channel][index(range.start)..index(range.end)]
    }

    /// Appends the `2 * half` samples around `center` to `block`.
    ///
    /// The samples before the start and after the end are a mirror image of the others. They are not
    /// decoded, and this adds fewer frequencies than silence would.
    pub(crate) fn read_block(
        &self,
        channel: usize,
        center: u64,
        half: usize,
        block: &mut Vec<f32>,
    ) {
        let half = half as u64;
        let end = self.end();
        if center >= half && center + half <= end {
            block.extend_from_slice(self.slice(channel, center - half..center + half));
            return;
        }
        let samples = &self.channels[channel];
        block.extend((0..2 * half).map(|index| {
            if end == 0 {
                return 0.0;
            }
            let period = 2 * end;
            let position = (center + index + period - half % period) % period;
            samples[(position.min(period - 1 - position) - self.start) as usize]
        }));
    }

    /// Removes samples before `position`, if there are enough of them to be worth it.
    pub(crate) fn discard_before(&mut self, position: u64) {
        let count = position.saturating_sub(self.start) as usize;
        if count >= self.channels[0].len() / 2 {
            for channel in &mut self.channels {
                channel.drain(..count);
            }
            self.start += count as u64;
        }
    }
}
