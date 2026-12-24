//! What the benchmarks and the comparison with FFmpeg share.

#[cfg(feature = "ffmpeg")]
pub mod ffmpeg;
mod signal;

use std::error::Error;
use std::io::Cursor;

use tutti_buffers::{AnyAudioBuf, I24, InterleavedMut, Sample, SampleFormat, SignalSpec};
use tutti_units::Frame;

pub use signal::music;

/// The first three seconds of [`music`] in stereo, as a file of `flac`. `data/README.md` has the
/// commands that created the files.
pub const MUSIC_FLAC: &[u8] = include_bytes!("../data/music.flac");
/// Ten seconds of [`music`] in stereo, as files of LAME and libvorbis.
pub const MUSIC_MP3: &[u8] = include_bytes!("../data/music.mp3");
pub const MUSIC_OGG: &[u8] = include_bytes!("../data/music.ogg");

/// The number of frames that the benchmarks decode at a time.
const BLOCK_LEN: usize = 4096;

/// A decoder for a compressed file in memory.
#[expect(clippy::large_enum_variant, reason = "there is only one at a time")]
#[derive(Debug)]
pub enum Decoder<'a> {
    Flac(tutti_flac::Decoder<Cursor<&'a [u8]>>),
    Mp3(tutti_mp3::Decoder<Cursor<&'a [u8]>>),
    Vorbis(tutti_vorbis::Decoder<Cursor<&'a [u8]>>),
}

/// Runs `$body` with the decoder and the type of its samples.
macro_rules! with_decoder {
    ($self:expr, |$decoder:ident, $sample:ident| $body:expr) => {
        match $self {
            Decoder::Flac($decoder) => match $decoder.sample_format() {
                SampleFormat::I8 => {
                    type $sample = i8;
                    $body
                }
                SampleFormat::I16 => {
                    type $sample = i16;
                    $body
                }
                SampleFormat::I24 => {
                    type $sample = I24;
                    $body
                }
                _ => {
                    type $sample = i32;
                    $body
                }
            },
            Decoder::Mp3($decoder) => {
                type $sample = f32;
                $body
            }
            Decoder::Vorbis($decoder) => {
                type $sample = f32;
                $body
            }
        }
    };
}

impl<'a> Decoder<'a> {
    /// Opens a FLAC, MP3 or Ogg Vorbis file.
    ///
    /// # Errors
    ///
    /// Returns the error of the format, or the one of MP3 if the file has none of them.
    pub fn new(file: &'a [u8]) -> Result<Self, Box<dyn Error>> {
        match tutti_flac::Decoder::new(Cursor::new(file)) {
            Err(tutti_flac::DecodeError::NotFlac) => {}
            result => return Ok(Self::Flac(result?)),
        }
        match tutti_vorbis::Decoder::new(Cursor::new(file)) {
            Err(tutti_vorbis::DecodeError::NotVorbis) => {}
            result => return Ok(Self::Vorbis(result?)),
        }
        Ok(Self::Mp3(tutti_mp3::Decoder::new(Cursor::new(file))?))
    }

    /// Returns the channel map and the sample rate.
    #[must_use]
    pub fn spec(&self) -> SignalSpec {
        match self {
            Self::Flac(decoder) => decoder.spec(),
            Self::Mp3(decoder) => decoder.spec(),
            Self::Vorbis(decoder) => decoder.spec(),
        }
    }

    /// Moves to `position`.
    ///
    /// # Errors
    ///
    /// Returns the error of the format.
    pub fn seek(&mut self, position: Frame) -> Result<(), Box<dyn Error>> {
        match self {
            Self::Flac(decoder) => decoder.seek(position)?,
            Self::Mp3(decoder) => decoder.seek(position)?,
            Self::Vorbis(decoder) => decoder.seek(position)?,
        }
        Ok(())
    }

    /// Decodes up to `len` frames, and returns their number.
    ///
    /// # Errors
    ///
    /// Returns the error of the format.
    pub fn decode(&mut self, len: usize) -> Result<usize, Box<dyn Error>> {
        let channel_count = self.spec().channels.channels();
        with_decoder!(self, |decoder, S| {
            let mut samples = vec![S::SILENCE; len * channel_count.count()];
            let frames = decoder.decode(InterleavedMut::new(&mut samples, channel_count)?)?;
            Ok(std::hint::black_box(&samples).len().min(frames.get()))
        })
    }

    /// Decodes the rest of the file in blocks, and returns the number of frames.
    ///
    /// # Errors
    ///
    /// Returns the error of the format.
    pub fn count_frames(&mut self) -> Result<usize, Box<dyn Error>> {
        let channel_count = self.spec().channels.channels();
        with_decoder!(self, |decoder, S| {
            let mut samples = vec![S::SILENCE; BLOCK_LEN * channel_count.count()];
            let mut count = 0;
            loop {
                let frames = decoder.decode(InterleavedMut::new(&mut samples, channel_count)?)?;
                std::hint::black_box(&samples);
                if frames.get() == 0 {
                    return Ok(count);
                }
                count += frames.get();
            }
        })
    }

    /// Decodes the rest of the file, and returns the interleaved samples and the error at the end.
    #[must_use]
    pub fn samples(&mut self) -> (Vec<f64>, Option<String>) {
        let channel_count = self.spec().channels.channels();
        with_decoder!(self, |decoder, S| {
            let mut all = Vec::new();
            let mut samples = vec![S::SILENCE; BLOCK_LEN * channel_count.count()];
            loop {
                let start = decoder.position().get();
                let block = InterleavedMut::new(&mut samples, channel_count);
                let result = decoder.decode(block.expect("the block has complete frames"));
                let len = (decoder.position().get() - start) as usize * channel_count.count();
                all.extend(samples[..len].iter().map(|sample| sample.to_f64()));
                match result {
                    Ok(frames) if frames.get() == 0 => return (all, None),
                    Ok(_) => {}
                    Err(error) => return (all, Some(error.to_string())),
                }
            }
        })
    }
}

/// The contents of a file.
#[derive(Debug)]
pub struct DecodedFile {
    pub spec: SignalSpec,
    /// The interleaved samples before the end or the error.
    pub samples: Vec<f64>,
    pub error: Option<String>,
}

/// Decodes a file of any format.
///
/// # Errors
///
/// Returns an error if the file cannot be opened.
pub fn decode_file(file: &[u8]) -> Result<DecodedFile, Box<dyn Error>> {
    let audio = if file.starts_with(b"RIFF") {
        tutti_wav::decode(file)?
    } else if file.starts_with(b"FORM") {
        tutti_aiff::decode(file)?
    } else {
        let mut decoder = Decoder::new(file)?;
        let (samples, error) = decoder.samples();
        return Ok(DecodedFile {
            spec: decoder.spec(),
            samples,
            error,
        });
    };
    macro_rules! interleave {
        ($($variant:ident($sample:ty)),*) => {
            match &audio {
                $(AnyAudioBuf::$variant(audio) => {
                    let len = audio.frames().get() * audio.channels().count();
                    let mut samples = vec![<$sample>::SILENCE; len];
                    audio.as_planes().interleave_into(&mut samples)?;
                    samples.into_iter().map(Sample::to_f64).collect()
                })*
                _ => return Err("the sample format is not known".into()),
            }
        };
    }
    let samples = interleave!(
        I8(i8),
        I16(i16),
        I24(I24),
        I32(i32),
        U8(u8),
        U16(u16),
        U32(u32),
        F32(f32),
        F64(f64)
    );
    Ok(DecodedFile {
        spec: audio.spec(),
        samples,
        error: None,
    })
}
