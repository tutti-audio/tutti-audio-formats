//! Compression of blocks of samples as FLAC frames, using `flacenc`.

use alloc::vec::Vec;
use flacenc::bitsink::ByteSink;
use flacenc::component::{BitRepr, Frame, FrameHeader, FrameOffset, StreamInfo};
use flacenc::config;
use flacenc::encode_fixed_size_frame;
use flacenc::error::{Verified, Verify};
use flacenc::source::{Fill, FrameBuf};

use crate::header::Format;

/// The number of samples per channel in every block except for the last.
pub(crate) const BLOCK_SIZE: usize = 4096;

/// The highest sample rate that `flacenc` accepts for a stream.
const MAX_STREAM_SAMPLE_RATE: u32 = 96_000;

/// A sample rate for which `flacenc` creates frames without a sample rate, because it cannot be
/// represented in the header of a frame.
const UNREPRESENTABLE_SAMPLE_RATE: u32 = 65_537;

/// The trade-off between encoding speed and file size.
///
/// Compression is lossless at every level. A higher level usually creates a smaller file, but this
/// is not guaranteed for every signal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CompressionLevel {
    /// The fastest encoding, with the largest files.
    Fast,
    /// A balance between speed and size.
    #[default]
    Standard,
    /// The smallest files on average, with the slowest encoding.
    Best,
}

impl CompressionLevel {
    fn to_config(self) -> Verified<config::Encoder> {
        let mut config = config::Encoder::default();
        config.subframe_coding.use_lpc = self != Self::Fast;
        config.subframe_coding.qlpc.lpc_order = match self {
            Self::Fast | Self::Standard => 8,
            Self::Best => 12,
        };
        config
            .into_verified()
            .expect("the configuration is in the supported range")
    }
}

fn fallback_config() -> Verified<config::Encoder> {
    let mut config = config::Encoder::default();
    config.subframe_coding.use_fixed = false;
    config
        .into_verified()
        .expect("the configuration is in the supported range")
}

/// Encodes blocks of samples as consecutive frames.
#[derive(Clone, Debug)]
pub(crate) struct FrameEncoder {
    config: Verified<config::Encoder>,
    /// The configuration for blocks that `config` makes larger than uncompressed samples.
    fallback_config: Verified<config::Encoder>,
    stream_info: StreamInfo,
    /// The sample rate to store in each frame, if `stream_info` cannot represent it.
    high_sample_rate: Option<usize>,
    block: FrameBuf,
    /// The number of frames encoded so far.
    frame_count: u32,
}

impl FrameEncoder {
    pub(crate) fn new(format: Format, level: CompressionLevel) -> Self {
        let channel_count = usize::from(format.channel_count);
        let (stream_sample_rate, high_sample_rate) = if format.sample_rate <= MAX_STREAM_SAMPLE_RATE
        {
            (format.sample_rate, None)
        } else {
            // A frame stores a high sample rate as a 16-bit multiple of 10 Hz. Other rates are
            // only stored in the header of the file.
            let is_representable = format.sample_rate.is_multiple_of(10)
                && format.sample_rate <= 10 * u32::from(u16::MAX);
            let high_sample_rate = is_representable.then_some(format.sample_rate as usize);
            (UNREPRESENTABLE_SAMPLE_RATE, high_sample_rate)
        };
        let stream_info = StreamInfo::new(
            stream_sample_rate as usize,
            channel_count,
            usize::from(format.bits_per_sample),
        )
        .expect("the format is in the supported range");
        Self {
            config: level.to_config(),
            fallback_config: fallback_config(),
            stream_info,
            high_sample_rate,
            block: FrameBuf::with_size(channel_count, BLOCK_SIZE)
                .expect("the block size is in the supported range"),
            frame_count: 0,
        }
    }

    /// Encodes interleaved samples as one frame, appends it to `buf`, and returns its size in
    /// bytes.
    ///
    /// `samples` must contain [`BLOCK_SIZE`] samples per channel, or from 1 to `BLOCK_SIZE` for the
    /// last frame.
    pub(crate) fn encode(&mut self, samples: &[i32], buf: &mut Vec<u8>) -> u32 {
        let block_size = samples.len() / self.stream_info.channels();
        self.block.resize(block_size);
        self.block
            .fill_interleaved(samples)
            .expect("the block has the length of `samples`");
        let mut frame = self.encode_block(&self.config);
        // `flacenc` 0.5.1 estimates the size of the fixed predictors with an integer that can
        // overflow, and may then choose a frame that is thousands of times too large. It compares
        // the other methods by their actual size.
        if frame.count_bits() > samples.len() * (self.stream_info.bits_per_sample() + 1) {
            frame = self.encode_block(&self.fallback_config);
        }
        let frame = match self.high_sample_rate {
            Some(sample_rate) => self.replace_sample_rate(frame, sample_rate),
            None => frame,
        };
        self.frame_count += 1;

        let mut sink = ByteSink::new();
        frame.write(&mut sink).expect("writing to memory succeeds");
        buf.extend_from_slice(sink.as_slice());
        sink.as_slice().len() as u32
    }

    fn encode_block(&self, config: &Verified<config::Encoder>) -> Frame {
        encode_fixed_size_frame(
            config,
            &self.block,
            self.frame_count as usize,
            &self.stream_info,
        )
        .expect("the samples are in the range of their format")
    }

    fn replace_sample_rate(&self, frame: Frame, sample_rate: usize) -> Frame {
        let (header, subframes) = frame.into_parts();
        let header = FrameHeader::new(
            header.block_size(),
            header.channel_assignment().clone(),
            self.stream_info.bits_per_sample(),
            sample_rate,
            FrameOffset::Frame(self.frame_count),
        )
        .expect("a frame can represent the sample rate");
        Frame::new(header, subframes.into_iter()).expect("the number of channels is unchanged")
    }
}
