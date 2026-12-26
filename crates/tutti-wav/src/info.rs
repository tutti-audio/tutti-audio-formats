//! Parsing and encoding of the `LIST` chunks with the type `INFO` of a WAV file.

use alloc::vec::Vec;

use crate::MetadataError;
use crate::chunk::{ChunkError, ChunkRange, ChunkReader, is_wav, read_u32, until_null};
use crate::metadata::{check_text, encode_chunk};

/// The texts that describe a WAV file, such as its title and artist.
///
/// This is the content of the `LIST` chunks with the type `INFO`.
///
/// # Examples
///
/// ```
/// use tutti_buffers::{ChannelMap, Interleaved, SignalSpec};
/// use tutti_units::SampleRate;
/// use tutti_wav::{Encoder, Info, InfoId, InfoText};
///
/// let mut encoder = Encoder::new(SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000))?;
/// encoder.set_info(&[
///     InfoText::new(InfoId::NAME, "Morning"),
///     InfoText::new(InfoId::ARTIST, "Ada"),
/// ])?;
/// let mut file = encoder.header().as_bytes().to_vec();
/// encoder.encode(Interleaved::mono(&[0i16; 100]), &mut file)?;
/// let header = encoder.finish(&mut file);
/// file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
///
/// let info = Info::parse(&file)?.ok_or("the file has no texts")?;
/// assert_eq!(info.get(InfoId::NAME), Some(&b"Morning"[..]));
/// assert_eq!(info.get(InfoId::GENRE), None);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Info {
    /// The texts, in the order of the file.
    ///
    /// Those whose identifier is not printable ASCII are left out. They are usually padding.
    pub texts: Vec<InfoText>,
    /// The problems that were found.
    ///
    /// A wrong size of the file is also a fault.
    pub faults: Vec<InfoFault>,
}

/// A text that describes a WAV file.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the format defines no other fields"
)]
pub struct InfoText {
    /// What the text describes.
    pub id: InfoId,
    /// The bytes in the file, without the null character at the end.
    ///
    /// Most texts are ASCII. The specification says that others are in ISO 8859-1, or in the code
    /// page that a `CSET` chunk states, but many programs write UTF-8.
    /// [`String::from_utf8_lossy`](alloc::string::String::from_utf8_lossy) converts ASCII and
    /// UTF-8.
    pub text: Vec<u8>,
}

/// The identifier of what an [`InfoText`] describes.
///
/// The constants are the identifiers that the specification defines. Programs can define others,
/// such as `InfoId(*b"ITRK")` for the number of a track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(clippy::exhaustive_structs, reason = "every identifier has four bytes")]
pub struct InfoId(pub [u8; 4]);

impl InfoId {
    /// Where the subject is archived.
    pub const ARCHIVAL_LOCATION: Self = Self(*b"IARL");
    /// The artist.
    pub const ARTIST: Self = Self(*b"IART");
    /// Who commissioned the subject.
    pub const COMMISSIONED: Self = Self(*b"ICMS");
    /// General comments.
    pub const COMMENTS: Self = Self(*b"ICMT");
    /// The copyright information.
    pub const COPYRIGHT: Self = Self(*b"ICOP");
    /// The date when the subject was created, such as `1553-05-03`.
    pub const CREATION_DATE: Self = Self(*b"ICRD");
    /// How an image was cropped.
    pub const CROPPED: Self = Self(*b"ICRP");
    /// The size of the original subject.
    pub const DIMENSIONS: Self = Self(*b"IDIM");
    /// The resolution of the digitizer for an image.
    pub const DOTS_PER_INCH: Self = Self(*b"IDPI");
    /// The engineers, separated by `; `.
    pub const ENGINEER: Self = Self(*b"IENG");
    /// The genre.
    pub const GENRE: Self = Self(*b"IGNR");
    /// Keywords, separated by `; `.
    pub const KEYWORDS: Self = Self(*b"IKEY");
    /// The change of lightness when digitizing an image.
    pub const LIGHTNESS: Self = Self(*b"ILGT");
    /// The medium of the original subject.
    pub const MEDIUM: Self = Self(*b"IMED");
    /// The title.
    pub const NAME: Self = Self(*b"INAM");
    /// The number of colors that was requested for an image.
    pub const PALETTE_SETTING: Self = Self(*b"IPLT");
    /// The title that the file was intended for. Many programs store the album here.
    pub const PRODUCT: Self = Self(*b"IPRD");
    /// A description of the contents.
    pub const SUBJECT: Self = Self(*b"ISBJ");
    /// The program that created the file.
    pub const SOFTWARE: Self = Self(*b"ISFT");
    /// The change of sharpness when digitizing an image.
    pub const SHARPNESS: Self = Self(*b"ISHP");
    /// Who supplied the original subject.
    pub const SOURCE: Self = Self(*b"ISRC");
    /// The original form of the material that was digitized.
    pub const SOURCE_FORM: Self = Self(*b"ISRF");
    /// The technician who digitized the subject.
    pub const TECHNICIAN: Self = Self(*b"ITCH");
}

/// A problem of the texts that does not prevent using the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InfoFault {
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
    /// A `LIST` chunk ends before its contents do.
    ///
    /// The complete texts before that are used.
    #[error("a `LIST` chunk is too short for its contents")]
    ListTooShort,
}

impl InfoText {
    /// Creates a text.
    ///
    /// See [`Info`](Info#examples) for an example.
    #[must_use]
    pub fn new(id: InfoId, text: impl Into<Vec<u8>>) -> Self {
        Self {
            id,
            text: text.into(),
        }
    }
}

impl Info {
    /// Parses the texts that describe a WAV file.
    ///
    /// `file` is the whole file, because the texts can follow the samples. Returns `None` if the
    /// file has no `LIST` chunk with the type `INFO`.
    ///
    /// The chunks are read up to the end of `file`, even if the header states another size: some
    /// programs append chunks without updating it. A different size is a
    /// [fault](InfoFault::FileLenMismatch). If there are no texts, compare the size with
    /// [`Header::stated_file_len`](crate::Header::stated_file_len).
    ///
    /// Incomplete chunks after the stated end are ignored, except those of the texts.
    ///
    /// # Errors
    ///
    /// Returns an error if `file` is not a WAV file, or if it ends inside another chunk or a chunk
    /// of the texts.
    ///
    /// # Examples
    ///
    /// See [`Info`](Self#examples) for an example.
    pub fn parse(file: &[u8]) -> Result<Option<Self>, ChunkError> {
        if !is_wav(file) {
            return Err(ChunkError::NotWav);
        }
        let chunks = ChunkReader::new(file)?;
        let is_info = |chunk: &ChunkRange| {
            &chunk.id == b"LIST"
                && chunk.len >= 4
                && chunks
                    .slice(chunk.start, 4)
                    .is_ok_and(|list_type| list_type == b"INFO")
        };
        let mut info = None;
        let mut offset = ChunkReader::FIRST;
        while let Some(chunk) = chunks.find(offset, is_info)? {
            let info = info.get_or_insert_with(|| Self {
                texts: Vec::new(),
                faults: Vec::new(),
            });
            if info.parse_list(&chunks.contents(&chunk)?[4..]).is_none() {
                info.faults.push(InfoFault::ListTooShort);
            }
            offset = chunk.next();
        }
        let stated = chunks.stated_file_len();
        let found = file.len() as u64;
        if let Some(info) = &mut info
            && stated != found
        {
            info.faults
                .insert(0, InfoFault::FileLenMismatch { stated, found });
        }
        Ok(info)
    }

    /// Returns the first text with this identifier.
    ///
    /// See [`Info`](Self#examples) for an example.
    #[must_use]
    pub fn get(&self, id: InfoId) -> Option<&[u8]> {
        self.texts
            .iter()
            .find(|text| text.id == id)
            .map(|text| text.text.as_slice())
    }

    /// Adds the texts of a list, or returns `None` if it ends too early.
    fn parse_list(&mut self, mut list: &[u8]) -> Option<()> {
        while !list.is_empty() {
            let Some((header, rest)) = list.split_first_chunk::<8>() else {
                // Some programs count padding as a part of the list.
                return list.iter().all(|byte| *byte == 0).then_some(());
            };
            let [id @ .., _, _, _, _] = *header;
            let len = usize::try_from(read_u32(header, 4)).ok()?;
            let text = until_null(rest.get(..len)?);
            if is_printable(id) {
                self.texts.push(InfoText::new(InfoId(id), text));
            }
            // Some programs leave out the last padding byte.
            list = rest.get(len.next_multiple_of(2)..).unwrap_or_default();
        }
        Some(())
    }
}

/// Returns whether an identifier has only printable characters. The specification allows no others.
fn is_printable(id: [u8; 4]) -> bool {
    id.iter().all(|byte| matches!(byte, b' '..=b'~'))
}

/// Encodes texts as a `LIST` chunk, or as nothing if there are none.
pub(crate) fn encode_info(texts: &[InfoText]) -> Result<Vec<u8>, MetadataError> {
    if texts.is_empty() {
        return Ok(Vec::new());
    }
    let mut list = b"INFO".to_vec();
    for InfoText { id, text } in texts {
        if !is_printable(id.0) {
            return Err(MetadataError::InvalidInfoId(id.0));
        }
        let mut contents = check_text(text)?.to_vec();
        contents.push(0);
        list.extend(encode_chunk(&id.0, &contents)?);
    }
    encode_chunk(b"LIST", &list)
}
