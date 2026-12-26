//! Listing of the parts of a WAV file with samples and silence.

use tutti_units::Samples;

use crate::chunk::{ChunkReader, HEADER_LEN, is_wav};
use crate::header::read_array;
use crate::{Header, HeaderError};

/// A part of a WAV file, which [`segments`] returns.
#[derive(Clone, Copy, Debug, PartialEq)]
#[expect(clippy::exhaustive_enums, reason = "the format defines no other parts")]
#[expect(
    clippy::large_enum_variant,
    reason = "a file has few parts, and they are not stored"
)]
pub enum Segment {
    /// Samples, which a [`Decoder`](crate::Decoder) for this header decodes. The position of their
    /// first frame is zero.
    ///
    /// In a wave list, the last block of ADPCM can have more frames than the encoder wrote, because
    /// the file only states the number of frames of the whole list.
    Samples(Header),
    /// Silence with this number of frames.
    ///
    /// The value of the silent samples is that of the last sample before them, because a jump to
    /// zero can be heard. If there is none, the silence is that of the sample format.
    Silence(Samples),
}

/// An iterator over the parts of a WAV file with samples and silence, which [`segments`] creates.
///
/// After an error, it returns no more parts.
#[derive(Clone, Debug)]
#[must_use = "iterators are lazy and do nothing unless consumed"]
pub struct Segments<'a> {
    chunks: ChunkReader<'a>,
    header: Header,
    /// The position of the next chunk.
    position: u64,
    /// The position of the end of the chunks.
    end: u64,
}

/// Returns an iterator over the parts of a WAV file with samples and silence.
///
/// `file` is the whole file. Most files have one part with all samples, for which [`Header::parse`]
/// is enough. A file can have a wave list instead (`wavl`), which has any number of `data` chunks
/// with samples, and `slnt` chunks with the length of silence.
///
/// The sum of all lengths can be much greater than the file, because silence takes no space. Limit
/// it before allocating memory for a file that is not trusted.
///
/// # Errors
///
/// Returns an error if the header is invalid or not supported. The iterator returns
/// [`HeaderError::Truncated`] if `file` ends before a part does,
/// [`HeaderError::ChunkExceedsWaveList`] if a chunk does not fit in the wave list, or
/// [`HeaderError::SilenceChunkTooShort`] if the length of silence is missing.
///
/// # Examples
///
/// ```
/// use tutti_buffers::AudioBuf;
/// use tutti_units::{Frame, SampleRate};
/// use tutti_wav::Segment;
///
/// let file = tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[1i16, 2, 3]))?;
/// for segment in tutti_wav::segments(&file)? {
///     match segment? {
///         Segment::Samples(header) => assert_eq!(header.frames(), Frame::new(3)),
///         Segment::Silence(frames) => println!("{} silent frames", frames.get()),
///     }
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn segments(file: &[u8]) -> Result<Segments<'_>, HeaderError> {
    if !is_wav(file) {
        return Err(HeaderError::NotWav);
    }
    let chunks = ChunkReader::new(file)?;
    let (header, is_wave_list) = Header::find(&chunks)?;
    let position = if is_wave_list {
        // The chunks follow the type of the list.
        header.data_start() + 4
    } else {
        header.data_start() - HEADER_LEN
    };
    Ok(Segments {
        chunks,
        header,
        position,
        end: header.data_end(),
    })
}

impl Segments<'_> {
    /// Returns the next part, or `None` for a chunk that is not one.
    fn parse_chunk(&mut self) -> Result<Option<Segment>, HeaderError> {
        let position = core::mem::replace(&mut self.position, self.end);
        let contents = position.saturating_add(HEADER_LEN);
        if contents > self.end {
            return Err(HeaderError::ChunkExceedsWaveList { position });
        }
        let chunk = self
            .chunks
            .chunk(position)
            .ok_or(HeaderError::Truncated { needed: contents })?;
        if chunk.end() > self.end {
            return Err(HeaderError::ChunkExceedsWaveList { position });
        }
        if chunk.end() > self.chunks.bytes.len() as u64 {
            return Err(HeaderError::Truncated {
                needed: chunk.end(),
            });
        }
        let segment = match &chunk.id {
            // The header of a file without a wave list is complete.
            b"data" if chunk.start == self.header.data_start() => {
                Some(Segment::Samples(self.header))
            }
            b"data" => Some(Segment::Samples(self.header.with_chunk(&chunk))),
            b"slnt" => {
                if chunk.len < 4 {
                    return Err(HeaderError::SilenceChunkTooShort(chunk.len));
                }
                let frames = u32::from_le_bytes(read_array(self.chunks.bytes, chunk.start)?);
                Some(Segment::Silence(Samples::saturating_from(frames.into())))
            }
            _ => None,
        };
        self.position = chunk.next();
        Ok(segment)
    }
}

impl Iterator for Segments<'_> {
    type Item = Result<Segment, HeaderError>;

    fn next(&mut self) -> Option<Self::Item> {
        while self.position < self.end {
            if let Some(segment) = self.parse_chunk().transpose() {
                return Some(segment);
            }
        }
        None
    }
}

impl core::iter::FusedIterator for Segments<'_> {}
