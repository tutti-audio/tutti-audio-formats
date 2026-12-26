//! Parsing of the `MARK` and `COMT` chunks of an AIFF file.

use alloc::collections::btree_map::Entry;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use tutti_units::Frame;

use crate::chunk::{ChunkRange, Truncated, find_chunk, is_aiff, read_slice};
use crate::header::{read_u16, read_u32, stated_file_len};

/// An error returned when the markers in an AIFF file cannot be parsed.
///
/// The samples of the file may still be valid, because they do not depend on the markers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MarkerError {
    /// The data does not start with the `FORM` identifier and the type `AIFF` or `AIFC`.
    #[error("not an AIFF file")]
    NotAiff,
    /// The file ends too early.
    #[error("at least {needed} bytes of the file are needed")]
    Truncated {
        /// The minimum number of bytes needed, counted from the start of the file.
        needed: u64,
    },
}

impl From<Truncated> for MarkerError {
    fn from(Truncated { needed }: Truncated) -> Self {
        Self::Truncated { needed }
    }
}

/// A problem of the markers that does not prevent using the valid ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MarkerFault {
    /// The file does not have the size that its header states.
    ///
    /// The markers were found, but the file may be incomplete or not updated correctly.
    #[error("the file has {found} bytes, but its header states {stated}")]
    FileLenMismatch {
        /// The size that the header states, in bytes.
        stated: u64,
        /// The size of the file, in bytes.
        found: u64,
    },
    /// The chunk with this identifier ends before its contents do.
    ///
    /// The complete markers or comments before that are used.
    #[error("the `{}` chunk is too short for its contents", .0.escape_ascii())]
    ChunkTooShort([u8; 4]),
    /// A marker has this identifier, which is not between 1 and 32767.
    ///
    /// The marker is used.
    #[error("the marker identifier {0} is not between 1 and 32767")]
    InvalidMarkerId(u16),
    /// Several markers have this identifier.
    ///
    /// All of them are used, but only the first one can have a comment.
    #[error("several markers have the identifier {0}")]
    RepeatedMarker(u16),
    /// The marker with this identifier has several comments.
    ///
    /// The first one is used.
    #[error("marker {0} has several comments")]
    RepeatedComment(u16),
    /// There is a comment for a marker that does not exist.
    #[error("there is a comment for marker {0}, which does not exist")]
    MissingMarker(u16),
}

/// The named positions in an AIFF file.
///
/// A *marker* names one moment of the sound, such as the start of a verse.
///
/// This is the content of the `MARK` chunk, with the comments of the `COMT` chunk. The markers
/// include the ones at the start and end of the loops of an [`Instrument`](crate::Instrument).
///
/// # Examples
///
/// ```
/// use tutti_aiff::Markers;
/// use tutti_buffers::AudioBuf;
/// use tutti_units::{Frame, SampleRate};
///
/// let mut file = tutti_aiff::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[0i16; 100]))?;
/// // Add a marker with the identifier 1 at frame 20.
/// file.extend_from_slice(b"MARK\0\0\0\x0E\0\x01\0\x01\0\0\0\x14\x05Verse");
/// let form_len = file.len() as u32 - 8;
/// file[4..8].copy_from_slice(&form_len.to_be_bytes());
///
/// let markers = Markers::parse(&file)?.expect("the file has markers");
/// assert_eq!(markers.markers[0].position, Frame::new(20));
/// assert_eq!(markers.markers[0].name, b"Verse");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Markers {
    /// The valid markers, in the order of the file, which can differ from the order of positions.
    pub markers: Vec<Marker>,
    /// The problems that were found.
    ///
    /// A wrong size of the file is also a fault.
    pub faults: Vec<MarkerFault>,
}

/// A named position in the samples.
///
/// The format does not state the encoding of the texts. Most are ASCII. Others are usually UTF-8,
/// or Mac OS Roman in old files.
/// [`String::from_utf8_lossy`](alloc::string::String::from_utf8_lossy) converts the first two.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Marker {
    /// The position between two frames, which is the number of frames before the marker.
    ///
    /// It can exceed the frames of the file, which are [`Header::frames`](crate::Header::frames).
    pub position: Frame,
    /// The name, which is empty if there is none.
    ///
    /// Some programs store a null character at the end, which is not removed.
    pub name: Vec<u8>,
    /// The comment, which is empty if there is none.
    pub comment: Vec<u8>,
}

impl Marker {
    /// Creates a marker for a position, with a name that can be empty.
    ///
    /// See [`Encoder::set_instrument`](crate::Encoder::set_instrument) for an example.
    #[must_use]
    pub fn new(position: Frame, name: impl Into<Vec<u8>>) -> Self {
        Self {
            position,
            name: name.into(),
            comment: Vec::new(),
        }
    }
}

impl Markers {
    /// Parses the markers in an AIFF file.
    ///
    /// `file` is the whole file, because the markers can follow the samples. Returns `None` if the
    /// file has no `MARK` chunk, and no comments for markers. Only the first `MARK` and `COMT`
    /// chunks are used.
    ///
    /// The chunks are read up to the end of `file`, even if the header states another size: some
    /// programs append the markers without updating it. A different size is a
    /// [fault](MarkerFault::FileLenMismatch). If there are no markers, compare the size with
    /// [`Header::stated_file_len`](crate::Header::stated_file_len).
    ///
    /// Incomplete chunks after the stated end are ignored, except those of the markers.
    ///
    /// Comments about the whole file, and the times of comments, are not returned.
    ///
    /// # Errors
    ///
    /// Returns an error if `file` is not an AIFF file, or if it is incomplete. An invalid marker is
    /// not an error, but one of the [`faults`](Self::faults).
    ///
    /// # Examples
    ///
    /// See [`Markers`](Self#examples) for an example.
    pub fn parse(file: &[u8]) -> Result<Option<Self>, MarkerError> {
        if !is_aiff(file) {
            return Err(MarkerError::NotAiff);
        }
        let mut marker_chunk = None;
        let mut comment_chunk = None;
        let mut offset = ChunkRange::FIRST;
        while let Some(chunk) =
            find_chunk(file, offset, |chunk| matches!(&chunk.id, b"MARK" | b"COMT"))?
        {
            let contents = read_slice(file, chunk.start, chunk.len)?;
            let first = if &chunk.id == b"MARK" {
                &mut marker_chunk
            } else {
                &mut comment_chunk
            };
            first.get_or_insert(contents);
            offset = chunk.next();
        }

        let mut faults = Vec::new();
        let mut comments = comment_chunk
            .map(|contents| parse_comments(contents, &mut faults))
            .unwrap_or_default();
        if marker_chunk.is_none() && comments.is_empty() && faults.is_empty() {
            return Ok(None);
        }
        let mut markers = Vec::new();
        let mut ids = BTreeSet::new();
        for entry in marker_chunk.into_iter().flat_map(MarkerEntries::new) {
            let Ok(MarkerEntry {
                id,
                position,
                name: Some(name),
            }) = entry
            else {
                faults.push(MarkerFault::ChunkTooShort(*b"MARK"));
                break;
            };
            if !(1..=0x7FFF).contains(&id) {
                faults.push(MarkerFault::InvalidMarkerId(id));
            }
            if !ids.insert(id) {
                faults.push(MarkerFault::RepeatedMarker(id));
            }
            markers.push(Marker {
                position,
                name: name.to_vec(),
                // Only the first marker with an identifier gets the comment.
                comment: comments.remove(&id).unwrap_or_default().to_vec(),
            });
        }
        faults.extend(comments.into_keys().map(MarkerFault::MissingMarker));
        let stated = stated_file_len(file);
        let found = file.len() as u64;
        if stated != found {
            faults.insert(0, MarkerFault::FileLenMismatch { stated, found });
        }
        Ok(Some(Self { markers, faults }))
    }
}

/// Parses the contents of a `COMT` chunk, and returns the comments by the identifier of their
/// marker.
fn parse_comments<'a>(
    contents: &'a [u8],
    faults: &mut Vec<MarkerFault>,
) -> BTreeMap<u16, &'a [u8]> {
    let mut comments = BTreeMap::new();
    let too_short = MarkerFault::ChunkTooShort(*b"COMT");
    let Some((count, mut rest)) = contents.split_first_chunk() else {
        faults.push(too_short);
        return comments;
    };
    for _ in 0..u16::from_be_bytes(*count) {
        // A comment has a time, the identifier of its marker, a length, and the text.
        let comment = rest.split_first_chunk::<8>().and_then(|(fields, texts)| {
            let len = usize::from(read_u16(fields, 6));
            let next = texts.get(len.next_multiple_of(2)..).unwrap_or_default();
            Some((read_u16(fields, 4), texts.get(..len)?, next))
        });
        let Some((id, text, next)) = comment else {
            faults.push(too_short);
            break;
        };
        rest = next;
        // The identifier 0 is for a comment about the whole file.
        if id == 0 {
            continue;
        }
        match comments.entry(id) {
            Entry::Vacant(entry) => _ = entry.insert(text),
            Entry::Occupied(_) => faults.push(MarkerFault::RepeatedComment(id)),
        }
    }
    comments
}

/// A marker in a `MARK` chunk.
pub(crate) struct MarkerEntry<'a> {
    pub(crate) id: u16,
    pub(crate) position: Frame,
    /// The name, or `None` if the chunk ends before it does.
    pub(crate) name: Option<&'a [u8]>,
}

/// An error returned when a `MARK` chunk ends before a marker does.
pub(crate) struct EntryError;

/// An iterator over the markers in a `MARK` chunk.
pub(crate) struct MarkerEntries<'a> {
    /// The number of remaining markers, or `None` if the chunk ends before it.
    remaining: Option<u16>,
    rest: &'a [u8],
}

impl<'a> MarkerEntries<'a> {
    /// Creates an iterator over the markers in the chunk with these contents.
    pub(crate) fn new(contents: &'a [u8]) -> Self {
        let (count, rest) = contents.split_first_chunk().unzip();
        Self {
            remaining: count.copied().map(u16::from_be_bytes),
            rest: rest.unwrap_or_default(),
        }
    }
}

impl<'a> Iterator for MarkerEntries<'a> {
    type Item = Result<MarkerEntry<'a>, EntryError>;

    fn next(&mut self) -> Option<Self::Item> {
        let Some(remaining) = self.remaining else {
            self.remaining = Some(0);
            return Some(Err(EntryError));
        };
        self.remaining = Some(remaining.checked_sub(1)?);
        // A marker has an identifier, a position, and a name that starts with its length.
        let Some((fields, names)) = self.rest.split_first_chunk::<7>() else {
            self.remaining = Some(0);
            return Some(Err(EntryError));
        };
        // The name is padded, so that the marker has an even length.
        let name_len = usize::from(fields[6]);
        let marker_len = (fields.len() + name_len).next_multiple_of(2);
        self.rest = self.rest.get(marker_len..).unwrap_or_default();
        Some(Ok(MarkerEntry {
            id: read_u16(fields, 0),
            position: Frame::new(u64::from(read_u32(fields, 2))),
            name: names.get(..name_len),
        }))
    }
}
