//! Decoding of a file in blocks.

use std::fmt;
use std::io::{ErrorKind, Read, Seek};
use std::ops::Range;

use symphonia::core::audio::{Audio, AudioBuffer, GenericAudioBufferRef};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::audio::well_known::{CODEC_ID_FLAC, CODEC_ID_MP3, CODEC_ID_VORBIS};
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, Track, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::packet::Packet;
use symphonia::core::units::Timestamp;
use tutti_buffers::{ChannelMap, InterleavedMut, Sample, SampleFormat, SignalSpec};
use tutti_units::{Frame, SampleRate, Samples};

use crate::DecodeError;
use crate::channel_layout::{find_speaker_mask, from_speaker_mask, to_channel_map};
use crate::source::Source;

/// The position of a signal in the timestamps of its track.
#[derive(Clone, Copy, Debug)]
struct Timeline {
    /// The timestamp of the first frame of the signal.
    origin: i64,
    /// The first timestamp of the track, which is before `origin` if the encoder added a delay.
    start: i64,
    /// The last timestamp to which the reader can seek, if it has a limit.
    seek_limit: Option<i64>,
    /// The number of frames in the signal, if the file stores it.
    frames: Option<u64>,
    /// The number of frames to decode before a seek position, so that the decoder has the same
    /// state as when decoding from the start.
    preroll: i64,
}

impl Timeline {
    fn new(track: &Track, parameters: &AudioCodecParameters) -> Self {
        let track_frames = track.num_frames;
        let seek_limit = track_frames.and_then(|frames| i64::try_from(frames).ok());
        match parameters.codec {
            CODEC_ID_MP3 => Self {
                origin: 0,
                start: -i64::from(track.delay.unwrap_or(0)),
                seek_limit,
                // Without a delay, the file has no LAME tag, and the reader estimates the length.
                frames: track_frames.filter(|_| track.delay.is_some()),
                // A packet uses data from up to 511 bytes before it, which is 11 packets at the
                // lowest bit rate, and overlaps with the packet before that. A packet has at most
                // 1152 frames.
                preroll: 16 * 1152,
            },
            CODEC_ID_VORBIS => {
                let start = track.start_ts.get();
                // The delay is the first packet, which does not contain valid frames. Frames with a
                // negative timestamp are not part of the signal.
                let delay = i64::from(track.delay.unwrap_or(0));
                let origin = start.saturating_add(delay).max(0);
                Self {
                    origin,
                    start,
                    seek_limit,
                    // The reader returns the timestamp of the end instead of the length.
                    frames: track_frames.map(|end| end.saturating_sub(origin.unsigned_abs())),
                    // A packet overlaps with the previous one, which has at most 8192 frames.
                    preroll: 8192,
                }
            }
            _ => Self {
                origin: 0,
                start: 0,
                seek_limit,
                frames: track_frames,
                preroll: 0,
            },
        }
    }

    /// Returns the timestamp of a frame.
    fn timestamp(&self, frame: u64) -> i64 {
        i64::try_from(frame)
            .unwrap_or(i64::MAX)
            .saturating_add(self.origin)
    }
}

/// Decodes a FLAC, MP3 or Ogg Vorbis file in blocks.
///
/// The decoder reads from any seekable reader, such as a [`File`](std::fs::File) or a
/// [`Cursor`](std::io::Cursor). Buffering is not necessary. The decoder starts at the first
/// frame, and each call to [`decode`](Self::decode) continues after the previous one.
///
/// # Examples
///
/// ```no_run
/// use std::fs::File;
/// use tutti_buffers::InterleavedMut;
/// use tutti_decode::Decoder;
/// use tutti_units::Frame;
///
/// let mut decoder = Decoder::new(File::open("music.mp3")?)?;
/// let channel_count = decoder.spec().channels.channels();
/// decoder.seek(Frame::new(48_000))?;
///
/// // MP3 files are decoded to `f32`.
/// let mut samples = vec![0.0f32; 1024 * channel_count.count()];
/// let frames = decoder.decode(InterleavedMut::new(&mut samples, channel_count)?)?;
/// println!("decoded {} frames", frames.get());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct Decoder<'a> {
    reader: Box<dyn FormatReader + 'a>,
    packet_decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    spec: SignalSpec,
    sample_format: SampleFormat,
    timeline: Timeline,
    /// The position of the next frame.
    position: u64,
    /// The frames of the last decoded packet that are not yet returned.
    pending: Range<usize>,
    /// The timestamp of the last packet that was read.
    last_timestamp: i64,
}

impl fmt::Debug for Decoder<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decoder")
            .field("spec", &self.spec)
            .field("sample_format", &self.sample_format)
            .field("timeline", &self.timeline)
            .field("position", &self.position)
            .field("pending", &self.pending)
            .finish_non_exhaustive()
    }
}

impl<'a> Decoder<'a> {
    /// Creates a decoder for the file in `reader`.
    ///
    /// If the file has multiple audio tracks, the first one is used.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::UnsupportedFormat`] if the file has a different format, or another
    /// error if the start of the file is invalid or cannot be read.
    pub fn new(reader: impl Read + Seek + Send + 'a) -> Result<Self, DecodeError> {
        let source = MediaSourceStream::new(Box::new(Source::new(reader)?), Default::default());
        let mut reader = symphonia::default::get_probe()
            .probe(
                &Hint::new(),
                source,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(|error| match error {
                // The probe reads until it finds a known format.
                Error::IoError(error) if error.kind() == ErrorKind::UnexpectedEof => {
                    DecodeError::UnsupportedFormat
                }
                error => error.into(),
            })?;
        let speaker_mask = reader
            .metadata()
            .skip_to_latest()
            .and_then(find_speaker_mask);

        let track = reader
            .first_track_known_codec(TrackType::Audio)
            .ok_or(DecodeError::UnsupportedFormat)?;
        let Some(CodecParameters::Audio(parameters)) = &track.codec_params else {
            return Err(DecodeError::UnsupportedFormat);
        };
        let spec = signal_spec(parameters, speaker_mask)?;
        // symphonia 0.6.1 decodes the channels of these files incorrectly.
        if parameters.codec == CODEC_ID_VORBIS && spec.channels.channels().count() > 2 {
            return Err(DecodeError::UnsupportedFormat);
        }
        Ok(Self {
            // The decoder trims frames by the estimated length of an MP3 file, so trim them here.
            packet_decoder: symphonia::default::get_codecs()
                .make_audio_decoder(parameters, &AudioDecoderOptions::default().gapless(false))?,
            track_id: track.id,
            spec,
            sample_format: sample_format(parameters),
            timeline: Timeline::new(track, parameters),
            position: 0,
            pending: 0..0,
            last_timestamp: 0,
            reader,
        })
    }

    /// Returns the channel map and the sample rate of the file.
    #[must_use]
    pub fn spec(&self) -> SignalSpec {
        self.spec
    }

    /// Returns the sample format of the file.
    ///
    /// This is [`F32`](SampleFormat::F32) for MP3 and Vorbis, and the smallest integer that holds
    /// the samples for FLAC. A sample with fewer bits than the integer is stored in the most
    /// significant bits.
    #[must_use]
    pub fn sample_format(&self) -> SampleFormat {
        self.sample_format
    }

    /// Returns the number of frames in the file, or `None` if the file does not store it.
    ///
    /// The length is unknown for an MP3 file without a LAME tag, and for a FLAC file or an Ogg
    /// file that was not finished.
    #[must_use]
    pub fn frames(&self) -> Option<Frame> {
        self.timeline.frames.map(Frame::new)
    }

    /// Returns the position of the next frame to decode.
    #[must_use]
    pub fn position(&self) -> Frame {
        Frame::new(self.position)
    }

    /// Decodes the next frames into `block`, and returns the number of frames.
    ///
    /// The returned number is only less than the length of `block` at the end of the file. The
    /// remaining samples in `block` are then unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError::SampleFormatMismatch`] or [`DecodeError::ChannelCountMismatch`] if
    /// `block` does not match the file. Returns another error if the file is invalid, incomplete
    /// or cannot be read. The [`position`](Self::position) is then the first frame that was not
    /// decoded, and the frames before it are in `block`.
    pub fn decode<S: Sample>(
        &mut self,
        mut block: InterleavedMut<'_, S>,
    ) -> Result<Samples, DecodeError> {
        if S::FORMAT != self.sample_format {
            return Err(DecodeError::SampleFormatMismatch {
                expected: S::FORMAT,
                found: self.sample_format,
            });
        }
        let channel_count = self.spec.channels.channels();
        if block.channels() != channel_count {
            return Err(DecodeError::ChannelCountMismatch {
                expected: channel_count,
                found: block.channels(),
            });
        }
        let mut samples = block.samples_mut();
        let mut frames = 0;
        while !samples.is_empty() {
            if self.pending.is_empty() && !self.decode_next_packet()? {
                break;
            }
            let count = self
                .pending
                .len()
                .min(samples.len() / channel_count.count());
            let (first, rest) = samples.split_at_mut(count * channel_count.count());
            let start = self.pending.start;
            match self.packet_decoder.last_decoded() {
                GenericAudioBufferRef::S32(packet) => interleave(packet, start, first),
                GenericAudioBufferRef::F32(packet) => interleave(packet, start, first),
                _ => return Err(DecodeError::UnsupportedFormat),
            }
            self.pending.start += count;
            self.position += count as u64;
            frames += count;
            samples = rest;
        }
        Ok(Samples::new(frames))
    }

    /// Moves the decoder to `position`.
    ///
    /// The following frames are the same as when decoding from the start. Seeking past the end is
    /// allowed, and there are no frames to decode after it.
    ///
    /// # Errors
    ///
    /// Returns an error if the file is invalid or cannot be read.
    pub fn seek(&mut self, position: Frame) -> Result<(), DecodeError> {
        self.position = position.get();
        self.pending = 0..0;
        if self.is_at_end() {
            return Ok(());
        }
        let timeline = self.timeline;
        let mut timestamp = timeline
            .timestamp(self.position)
            .saturating_sub(timeline.preroll)
            .max(timeline.start);
        if let Some(limit) = timeline.seek_limit {
            timestamp = timestamp.min(limit);
        }
        // After seeking backwards to the first packet of a FLAC file, the reader ignores every packet
        // up to the last one that it read (symphonia 0.6.1). Seeking to that packet first avoids
        // this. An error is not relevant, because the position changes again.
        if timestamp < self.last_timestamp {
            let _ = self.seek_reader(self.last_timestamp);
        }
        // The reader can fail to find a packet near the end. All packets can be reached from the
        // start.
        if self.seek_reader(timestamp).is_err() {
            self.seek_reader(timeline.start)?;
        }
        Ok(())
    }

    fn seek_reader(&mut self, timestamp: i64) -> Result<(), Error> {
        self.packet_decoder.reset();
        self.reader.seek(
            SeekMode::Accurate,
            SeekTo::Timestamp {
                ts: Timestamp::new(timestamp),
                track_id: self.track_id,
            },
        )?;
        Ok(())
    }

    fn is_at_end(&self) -> bool {
        self.timeline
            .frames
            .is_some_and(|frames| self.position >= frames)
    }

    /// Decodes packets until one contains the frame at `position`, and sets `pending` to the
    /// frames from there.
    ///
    /// Returns `false` at the end of the file.
    fn decode_next_packet(&mut self) -> Result<bool, DecodeError> {
        let position = self.timeline.timestamp(self.position);
        while !self.is_at_end() {
            let Some(packet) = self.next_packet()? else {
                return match self.timeline.frames {
                    Some(frames) => Err(DecodeError::UnexpectedEnd {
                        expected: Frame::new(frames),
                        found: Frame::new(self.position),
                    }),
                    None => Ok(false),
                };
            };
            let start = packet.pts.get();
            let packet_end = start.saturating_add_unsigned(packet.block_dur().get());
            if packet_end.saturating_add(self.timeline.preroll) <= position {
                continue;
            }
            let len = match self.packet_decoder.decode(&packet) {
                Ok(decoded) => {
                    let spec = decoded.spec();
                    if spec.channels().count() != self.spec.channels.channels().count()
                        || f64::from(spec.rate()) != self.spec.rate.get()
                    {
                        return Err(DecodeError::InvalidData(
                            "the format changes within the file",
                        ));
                    }
                    decoded.frames()
                }
                // Packets before the position are only decoded for their effect on later ones.
                Err(_) if packet_end <= position => continue,
                Err(error) => return Err(error.into()),
            };
            let mut end = start.saturating_add_unsigned(len as u64);
            if let Some(frames) = self.timeline.frames {
                end = end.min(self.timeline.timestamp(frames));
            }
            if end <= position {
                continue;
            }
            if start > position {
                return Err(DecodeError::InvalidData("frames are missing"));
            }
            self.pending = (position - start) as usize..(end - start) as usize;
            return Ok(true);
        }
        Ok(false)
    }

    /// Returns the next packet of the track, or `None` at the end of the file.
    fn next_packet(&mut self) -> Result<Option<Packet>, DecodeError> {
        loop {
            match self.reader.next_packet() {
                Ok(Some(packet)) if packet.track_id == self.track_id => {
                    self.last_timestamp = packet.pts.get();
                    return Ok(Some(packet));
                }
                Ok(Some(_)) => {}
                Ok(None) => return Ok(None),
                Err(Error::IoError(error)) if error.kind() == ErrorKind::UnexpectedEof => {
                    return Ok(None);
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
}

/// Copies frames of `packet` from `start` to the interleaved `samples`.
///
/// The packet has integers with the bits of the file in the most significant bits, or `f32`, so
/// the conversion is exact.
fn interleave<P, S>(packet: &AudioBuffer<P>, start: usize, samples: &mut [S])
where
    P: Sample + symphonia::core::audio::sample::Sample,
    S: Sample,
{
    let channel_count = packet.num_planes();
    for (channel, plane) in packet.iter_planes().enumerate() {
        let samples = samples.iter_mut().skip(channel).step_by(channel_count);
        for (sample, value) in samples.zip(&plane[start..]) {
            *sample = value.convert_to();
        }
    }
}

fn signal_spec(
    parameters: &AudioCodecParameters,
    speaker_mask: Option<u32>,
) -> Result<SignalSpec, DecodeError> {
    let rate = parameters
        .sample_rate
        .and_then(|rate| SampleRate::new(f64::from(rate)))
        .ok_or(DecodeError::InvalidData("the file has no sample rate"))?;
    let channel_map: ChannelMap = parameters
        .channels
        .as_ref()
        .and_then(to_channel_map)
        .ok_or(DecodeError::InvalidData("the file has no channels"))?;
    let channel_map = match speaker_mask {
        Some(mask) if parameters.codec == CODEC_ID_FLAC => {
            from_speaker_mask(mask, channel_map.channels())
        }
        _ => channel_map,
    };
    Ok(SignalSpec::new(channel_map, rate))
}

fn sample_format(parameters: &AudioCodecParameters) -> SampleFormat {
    match (parameters.codec, parameters.bits_per_sample) {
        (CODEC_ID_FLAC, Some(..=8)) => SampleFormat::I8,
        (CODEC_ID_FLAC, Some(9..=16)) => SampleFormat::I16,
        (CODEC_ID_FLAC, Some(17..=24)) => SampleFormat::I24,
        (CODEC_ID_FLAC, _) => SampleFormat::I32,
        _ => SampleFormat::F32,
    }
}
