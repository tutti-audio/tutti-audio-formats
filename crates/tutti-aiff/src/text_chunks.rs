//! Parsing and encoding of the text chunks of an AIFF file.

use alloc::vec::Vec;

use crate::chunk::{ChunkRange, Truncated, find_chunk, is_aiff, read_slice};
use crate::header::stated_file_len;
use crate::metadata::push_chunk;
use crate::{ChunkError, MetadataError};

/// The texts that describe an AIFF file, such as its name and author.
///
/// This is the content of the `NAME`, `AUTH`, `(c) ` and `ANNO` chunks.
///
/// The texts are the bytes in the file, without null characters at the end: some programs add them
/// as padding. The specification allows only ASCII, but some programs write other encodings.
/// [`String::from_utf8_lossy`](alloc::string::String::from_utf8_lossy) converts ASCII and UTF-8.
///
/// # Examples
///
/// ```
/// use tutti_aiff::{Encoder, TextChunks};
/// use tutti_buffers::{ChannelMap, Interleaved, SignalSpec};
/// use tutti_units::SampleRate;
///
/// let mut texts = TextChunks::new();
/// texts.name = Some(b"Morning".to_vec());
/// texts.author = Some(b"Ada".to_vec());
///
/// let mut encoder = Encoder::new(SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000))?;
/// encoder.set_text_chunks(&texts)?;
/// let mut file = encoder.header().as_bytes().to_vec();
/// encoder.encode(Interleaved::mono(&[0i16; 100]), &mut file)?;
/// let header = encoder.finish(&mut file);
/// file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
/// assert_eq!(TextChunks::parse(&file)?, Some(texts));
///
/// // A file without texts has none.
/// let plain = Encoder::<i16>::new(SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000))?;
/// assert_eq!(TextChunks::parse(plain.header().as_bytes())?, None);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextChunks {
    /// The name of the sound, from the `NAME` chunk.
    pub name: Option<Vec<u8>>,
    /// The names of one or more authors, from the `AUTH` chunk.
    pub author: Option<Vec<u8>>,
    /// The year or date of the copyright and its owner, from the `(c) ` chunk.
    ///
    /// The text does not include the copyright sign, so `1988 Apple Computer, Inc.` means
    /// `© 1988 Apple Computer, Inc.`
    pub copyright: Option<Vec<u8>>,
    /// Comments, from the `ANNO` chunks, in the order of the file.
    pub annotations: Vec<Vec<u8>>,
    /// The problems that were found.
    ///
    /// A wrong size of the file is also a fault.
    pub faults: Vec<TextChunkFault>,
}

/// A problem of the text chunks that does not prevent using them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TextChunkFault {
    /// The file does not have the size that its header states.
    ///
    /// The texts were found, but the file may be incomplete or not updated correctly.
    #[error("the file has {found} bytes, but its header states {stated}")]
    FileLenMismatch {
        /// The size that the header states, in bytes.
        stated: u64,
        /// The size of the file, in bytes.
        found: u64,
    },
    /// The file has more than one chunk with this identifier, which allows only one.
    ///
    /// The first one is used.
    #[error("the file has more than one `{}` chunk", .0.escape_ascii())]
    RepeatedChunk([u8; 4]),
}

impl TextChunks {
    /// Creates a value without texts.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses the texts that describe an AIFF or AIFF-C file.
    ///
    /// `file` is the whole file, because the texts can follow the samples. Returns `None` if the
    /// file has no text chunks.
    ///
    /// The chunks are read up to the end of `file`, even if the header states another size: some
    /// programs append chunks without updating it. A different size is a
    /// [fault](TextChunkFault::FileLenMismatch). Incomplete chunks after the stated end are
    /// ignored, except text chunks. If there are no texts, compare the size with
    /// [`Header::stated_file_len`](crate::Header::stated_file_len).
    ///
    /// Comments in a `COMT` chunk are not returned. [`Markers`](crate::Markers) has those of
    /// markers.
    ///
    /// # Errors
    ///
    /// Returns an error if `file` is not an AIFF file, or if it ends inside another chunk or a
    /// text chunk.
    ///
    /// # Examples
    ///
    /// See [`TextChunks`](Self#examples) for an example.
    pub fn parse(file: &[u8]) -> Result<Option<Self>, ChunkError> {
        if !is_aiff(file) {
            return Err(ChunkError::NotAiff);
        }
        let truncated = |Truncated { needed }| ChunkError::Truncated { needed };
        let is_text_chunk =
            |chunk: &ChunkRange| matches!(&chunk.id, b"NAME" | b"AUTH" | b"(c) " | b"ANNO");
        let mut texts = Self::new();
        let mut offset = ChunkRange::FIRST;
        while let Some(chunk) = find_chunk(file, offset, is_text_chunk).map_err(truncated)? {
            offset = chunk.next();
            let mut text = read_slice(file, chunk.start, chunk.len).map_err(truncated)?;
            while let Some(shorter) = text.strip_suffix(b"\0") {
                text = shorter;
            }
            let text = text.to_vec();
            let field = match &chunk.id {
                b"NAME" => &mut texts.name,
                b"AUTH" => &mut texts.author,
                b"(c) " => &mut texts.copyright,
                _ => {
                    texts.annotations.push(text);
                    continue;
                }
            };
            if field.is_some() {
                texts.faults.push(TextChunkFault::RepeatedChunk(chunk.id));
            } else {
                *field = Some(text);
            }
        }
        if texts == Self::new() {
            return Ok(None);
        }
        let stated = stated_file_len(file);
        let found = file.len() as u64;
        if stated != found {
            let fault = TextChunkFault::FileLenMismatch { stated, found };
            texts.faults.insert(0, fault);
        }
        Ok(Some(texts))
    }

    /// Encodes the texts as chunks.
    pub(crate) fn encode(&self) -> Result<Vec<u8>, MetadataError> {
        let name = self.name.iter().map(|text| (b"NAME", text));
        let author = self.author.iter().map(|text| (b"AUTH", text));
        let copyright = self.copyright.iter().map(|text| (b"(c) ", text));
        let annotations = self.annotations.iter().map(|text| (b"ANNO", text));
        let mut chunks = Vec::new();
        for (id, text) in name.chain(author).chain(copyright).chain(annotations) {
            if text.ends_with(b"\0") {
                return Err(MetadataError::NullAtEnd);
            }
            push_chunk(&mut chunks, id, &[text])?;
        }
        Ok(chunks)
    }
}
