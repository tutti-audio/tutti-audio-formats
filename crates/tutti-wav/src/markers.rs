//! Parsing and encoding of the `cue `, `LIST` and `r64m` chunks of a WAV file.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use tutti_units::{Frame, Samples};

use crate::chunk::{ChunkError, ChunkRange, ChunkReader, is_wav, read_u32, read_u64, until_null};
use crate::metadata::{check_text, encode_chunk};
use crate::{Header, HeaderError, MetadataError};

/// The size of a cue point, in bytes.
const CUE_POINT_LEN: usize = 24;
/// The size of an entry of an `r64m` chunk, in bytes.
const RF64_MARKER_LEN: usize = 320;
/// The flag of an entry of an `r64m` chunk that is in use.
const FLAG_VALID: u32 = 1;
/// The flag of an entry of an `r64m` chunk whose name is in a `labl` chunk.
const FLAG_NAME_IN_LABEL_CHUNK: u32 = 1 << 3;

/// An error returned when the markers in a WAV file cannot be parsed.
///
/// The samples of the file may still be valid, because they do not depend on the markers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MarkerError {
    /// The data does not start with `RIFF`, `RF64` or `BW64`, followed by `WAVE`.
    #[error("not a WAV file")]
    NotWav,
    /// The file ends too early.
    #[error("at least {needed} bytes of the file are needed")]
    Truncated {
        /// The minimum number of bytes needed, counted from the start of the file.
        needed: u64,
    },
    /// The file has 64-bit sizes, but does not start with the `ds64` chunk that contains them.
    #[error("there is no `ds64` chunk at the start of the file")]
    MissingSizeChunk,
    /// The `ds64` chunk is too short for its fields and table.
    #[error("the `ds64` chunk has {found} bytes, but needs {expected}")]
    SizeChunkTooShort {
        /// The size needed, in bytes.
        expected: u64,
        /// The size of the chunk, in bytes.
        found: u32,
    },
}

impl From<ChunkError> for MarkerError {
    fn from(error: ChunkError) -> Self {
        match error {
            ChunkError::NotWav => Self::NotWav,
            ChunkError::Truncated { needed } => Self::Truncated { needed },
            ChunkError::MissingSizeChunk => Self::MissingSizeChunk,
            ChunkError::SizeChunkTooShort { expected, found } => {
                Self::SizeChunkTooShort { expected, found }
            }
        }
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
    /// The complete markers or texts before that are used.
    #[error("the `{}` chunk is too short for its contents", .0.escape_ascii())]
    ChunkTooShort([u8; 4]),
    /// A marker is in a chunk other than `data`, so it has no position in the samples.
    #[error("marker {id} is in the `{}` chunk, not in the samples", .chunk.escape_ascii())]
    NotInSamples {
        /// The identifier of the marker in the file.
        id: u32,
        /// The identifier of the chunk.
        chunk: [u8; 4],
    },
    /// The file has a wave list, in which the positions of markers cannot be found.
    #[error("the position of marker {0} in the wave list is not supported")]
    InWaveList(u32),
    /// Several markers have this identifier.
    ///
    /// All of them are used, but only the first one can have a name, comment and length.
    #[error("several markers have the identifier {0}")]
    RepeatedMarker(u32),
    /// The marker with this identifier has several names, comments or lengths.
    ///
    /// The first one of each is used.
    #[error("marker {0} has several names, comments or lengths")]
    RepeatedText(u32),
    /// There is a name, comment or length for a marker that does not exist.
    #[error("there is a name, comment or length for marker {0}, which does not exist")]
    MissingMarker(u32),
    /// The name of a marker in an `r64m` chunk does not exist.
    #[error("there is no name with the identifier {0}")]
    MissingName(u32),
}

/// The named positions in a WAV file.
///
/// A *marker* names one moment of the sound, such as the start of a verse, or a *region* that
/// starts there.
///
/// These are the cue points of the `cue ` chunk, with the texts of the `LIST` chunks of the type
/// `adtl`. RF64 files can have an `r64m` chunk instead, which can be used after 4 GiB. If a file
/// has both, the specification says to use only `r64m`.
///
/// # Examples
///
/// ```
/// use tutti_buffers::AudioBuf;
/// use tutti_units::{Frame, SampleRate};
/// use tutti_wav::Markers;
///
/// let mut file = tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &[0i16; 100]))?;
/// // Add a marker with the identifier 1 at frame 20, and its name.
/// file.extend_from_slice(b"cue \x1C\0\0\0\x01\0\0\0");
/// file.extend_from_slice(b"\x01\0\0\0\x14\0\0\0data\0\0\0\0\0\0\0\0\x14\0\0\0");
/// file.extend_from_slice(b"LIST\x16\0\0\0adtllabl\x0A\0\0\0\x01\0\0\0Verse\0");
/// let riff_len = file.len() as u32 - 8;
/// file[4..8].copy_from_slice(&riff_len.to_le_bytes());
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
/// The texts are the bytes in the file. Most are ASCII. Others are usually UTF-8, or in a code page
/// of Windows. Only `r64m` chunks state which of the two it is, and this is not returned.
/// [`String::from_utf8_lossy`](alloc::string::String::from_utf8_lossy) converts the first two.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Marker {
    /// The frame that the marker is at.
    ///
    /// It can exceed the frames of the file, which are [`Header::frames`](crate::Header::frames).
    pub position: Frame,
    /// The length of the region that starts at the marker, or zero if it marks only a position.
    pub len: Samples,
    /// The name, without the null character at its end. It is empty if there is none.
    pub name: Vec<u8>,
    /// The comment, without the null character at its end. It is empty if there is none.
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
            len: Samples::ZERO,
            name: name.into(),
            comment: Vec::new(),
        }
    }
}

impl Markers {
    /// Parses the markers in a WAV file.
    ///
    /// `file` is the whole file, because the markers usually follow the samples. Returns `None` if
    /// the file has no markers chunk, and no texts for markers. Only the first `cue ` or `r64m`
    /// chunk is used, but all `LIST` chunks.
    ///
    /// The chunks are read up to the end of `file`, even if the header states another size: some
    /// programs append the markers without updating it. A different size is a
    /// [fault](MarkerFault::FileLenMismatch). If there are no markers, compare the size with
    /// [`Header::stated_file_len`](crate::Header::stated_file_len).
    ///
    /// Incomplete chunks after the stated end are ignored, except those of the markers.
    ///
    /// The position of a cue point is its sample offset, which counts from the first sample. In a
    /// compressed file, it counts from the start of a block, whose position is also in the cue
    /// point.
    ///
    /// The text and purpose of a region (`ltxt`), files embedded for a marker (`file`), and the
    /// order in which to play the regions (`plst`) are not returned.
    ///
    /// # Errors
    ///
    /// Returns an error if `file` is not a WAV file, or if it is incomplete. An invalid marker is
    /// not an error, but one of the [`faults`](Self::faults).
    ///
    /// # Examples
    ///
    /// See [`Markers`](Self#examples) for an example.
    pub fn parse(file: &[u8]) -> Result<Option<Self>, MarkerError> {
        if !is_wav(file) {
            return Err(MarkerError::NotWav);
        }
        let chunks = ChunkReader::new(file)?;
        let is_wanted = |chunk: &ChunkRange| match &chunk.id {
            b"cue " | b"r64m" => true,
            b"LIST" => chunks
                .slice(chunk.start, 4)
                .is_ok_and(|list_type| list_type == b"adtl"),
            _ => false,
        };
        let mut faults = Vec::new();
        let mut cue_points = None;
        let mut rf64_markers = None;
        let mut texts = BTreeMap::new();
        let mut offset = ChunkReader::FIRST;
        while let Some(chunk) = chunks.find(offset, is_wanted)? {
            let contents = chunks.contents(&chunk)?;
            match &chunk.id {
                b"cue " => _ = cue_points.get_or_insert(contents),
                b"r64m" => _ = rf64_markers.get_or_insert(contents),
                // A list that is shorter than its type has no texts.
                _ => parse_texts(
                    contents.get(4..).unwrap_or_default(),
                    &mut texts,
                    &mut faults,
                ),
            }
            offset = chunk.next();
        }
        if cue_points.is_none() && rf64_markers.is_none() && texts.is_empty() && faults.is_empty() {
            return Ok(None);
        }

        let markers = if let Some(contents) = rf64_markers {
            parse_rf64_markers(contents, &mut texts, &mut faults)
        } else {
            // The markers of a file with an invalid header are parsed as if it was not compressed.
            let header = Header::parse(file);
            let contents = cue_points.unwrap_or(&[0; 4]);
            let markers = parse_cue_points(contents, header, &mut texts, &mut faults);
            faults.extend(texts.into_keys().map(MarkerFault::MissingMarker));
            markers
        };
        let stated = chunks.stated_file_len();
        let found = file.len() as u64;
        if stated != found {
            faults.insert(0, MarkerFault::FileLenMismatch { stated, found });
        }
        Ok(Some(Self { markers, faults }))
    }
}

/// The information about a marker in the `LIST` chunks.
#[derive(Default)]
struct Texts<'a> {
    name: Option<&'a [u8]>,
    comment: Option<&'a [u8]>,
    len: Option<u32>,
}

impl Texts<'_> {
    fn into_marker(self, position: Frame) -> Marker {
        Marker {
            position,
            len: Samples::saturating_from(u64::from(self.len.unwrap_or(0))),
            name: self.name.unwrap_or_default().to_vec(),
            comment: self.comment.unwrap_or_default().to_vec(),
        }
    }
}

/// Parses the chunks in a `LIST` chunk, and adds their texts by the identifier of their marker.
fn parse_texts<'a>(
    mut list: &'a [u8],
    texts: &mut BTreeMap<u32, Texts<'a>>,
    faults: &mut Vec<MarkerFault>,
) {
    while !list.is_empty() {
        let Some((header, rest)) = list.split_first_chunk::<8>() else {
            faults.push(MarkerFault::ChunkTooShort(*b"LIST"));
            return;
        };
        let [chunk_id @ .., _, _, _, _] = *header;
        let contents = usize::try_from(read_u32(header, 4))
            .ok()
            .and_then(|len| rest.get(..len));
        let Some(contents) = contents else {
            faults.push(MarkerFault::ChunkTooShort(*b"LIST"));
            return;
        };
        list = rest
            .get(contents.len().next_multiple_of(2)..)
            .unwrap_or_default();
        if !matches!(&chunk_id, b"labl" | b"note" | b"ltxt") {
            continue;
        }

        let needed = if &chunk_id == b"ltxt" { 8 } else { 4 };
        if contents.len() < needed {
            faults.push(MarkerFault::ChunkTooShort(chunk_id));
            continue;
        }
        let id = read_u32(contents, 0);
        let marker = texts.entry(id).or_default();
        // The first text of each kind is used.
        let is_repeated = match &chunk_id {
            b"labl" => set_first(&mut marker.name, until_null(&contents[4..])),
            b"note" => set_first(&mut marker.comment, until_null(&contents[4..])),
            _ => set_first(&mut marker.len, read_u32(contents, 4)),
        };
        if is_repeated {
            faults.push(MarkerFault::RepeatedText(id));
        }
    }
}

/// Sets `field` if it is `None`, and returns whether it was not.
fn set_first<T>(field: &mut Option<T>, value: T) -> bool {
    let is_repeated = field.is_some();
    field.get_or_insert(value);
    is_repeated
}

/// Parses the contents of a `cue ` chunk, and removes the texts of its markers.
///
/// `header` is that of the file.
fn parse_cue_points(
    contents: &[u8],
    header: Result<Header, HeaderError>,
    texts: &mut BTreeMap<u32, Texts<'_>>,
    faults: &mut Vec<MarkerFault>,
) -> Vec<Marker> {
    let Some((count, rest)) = contents.split_first_chunk() else {
        faults.push(MarkerFault::ChunkTooShort(*b"cue "));
        return Vec::new();
    };
    let count = usize::try_from(u32::from_le_bytes(*count)).unwrap_or(usize::MAX);
    let (points, _) = rest.as_chunks::<CUE_POINT_LEN>();
    if points.len() < count {
        faults.push(MarkerFault::ChunkTooShort(*b"cue "));
    }
    let mut markers = Vec::new();
    let mut ids = BTreeSet::new();
    for point in points.iter().take(count) {
        let id = read_u32(point, 0);
        if !ids.insert(id) {
            faults.push(MarkerFault::RepeatedMarker(id));
        }
        // Only the first marker with an identifier gets the texts.
        let texts = texts.remove(&id).unwrap_or_default();
        let chunk = [point[8], point[9], point[10], point[11]];
        if &chunk != b"data" && header != Err(HeaderError::WaveList) {
            faults.push(MarkerFault::NotInSamples { id, chunk });
            continue;
        }
        let block_start = match header {
            Ok(header) if header.compression().is_some() => {
                let block = u64::from(read_u32(point, 16)) / header.bytes_per_block();
                block * header.frames_per_block().get() as u64
            }
            Err(HeaderError::WaveList) => {
                faults.push(MarkerFault::InWaveList(id));
                continue;
            }
            _ => 0,
        };
        // The other fields are for wave lists and playlists.
        let position = block_start + u64::from(read_u32(point, 20));
        markers.push(texts.into_marker(Frame::new(position)));
    }
    markers
}

/// Parses the contents of an `r64m` chunk, and removes the texts of its markers.
fn parse_rf64_markers(
    contents: &[u8],
    texts: &mut BTreeMap<u32, Texts<'_>>,
    faults: &mut Vec<MarkerFault>,
) -> Vec<Marker> {
    let (entries, rest) = contents.as_chunks::<RF64_MARKER_LEN>();
    if !rest.is_empty() {
        faults.push(MarkerFault::ChunkTooShort(*b"r64m"));
    }
    let mut markers = Vec::new();
    let mut ids = BTreeSet::new();
    for entry in entries {
        let flags = read_u32(entry, 0);
        if flags & FLAG_VALID == 0 {
            continue;
        }
        let texts = if flags & FLAG_NAME_IN_LABEL_CHUNK == 0 {
            Texts {
                name: Some(until_null(&entry[28..284])),
                ..Texts::default()
            }
        } else {
            let id = read_u32(entry, 284);
            // Only the first marker with an identifier gets the texts.
            let texts = texts.remove(&id).unwrap_or_default();
            if !ids.insert(id) {
                faults.push(MarkerFault::RepeatedMarker(id));
            } else if texts.name.is_none() {
                faults.push(MarkerFault::MissingName(id));
            }
            texts
        };
        markers.push(texts.into_marker(Frame::new(read_u64(entry, 4))));
    }
    markers
}

/// Encodes the chunks of `markers`, which are empty if there are none.
///
/// Positions that do not fit in 32 bits need an `r64m` chunk.
pub(crate) fn encode_markers(
    markers: &[Marker],
    allows_rf64: bool,
) -> Result<Vec<u8>, MetadataError> {
    if markers.is_empty() {
        return Ok(Vec::new());
    }
    let count = u32::try_from(markers.len()).map_err(|_| MetadataError::TooLong)?;
    let last = markers.iter().map(|marker| marker.position).max();
    let far_position = last.filter(|last| last.get() > u64::from(u32::MAX));
    if let Some(position) = far_position.filter(|_| !allows_rf64) {
        return Err(MetadataError::MarkerTooFar(position));
    }

    let mut positions = Vec::new();
    if far_position.is_none() {
        positions.extend_from_slice(&count.to_le_bytes());
    }
    let mut texts = b"adtl".to_vec();
    for (id, marker) in (1u32..).zip(markers) {
        let position = marker.position.get();
        if far_position.is_some() {
            positions.extend_from_slice(&(FLAG_VALID | FLAG_NAME_IN_LABEL_CHUNK).to_le_bytes());
            positions.extend_from_slice(&position.to_le_bytes());
            // The offsets in bytes and in a sample are not used, and the name is in the other chunk.
            positions.extend_from_slice(&[0; 8 + 8 + 256]);
            positions.extend_from_slice(&id.to_le_bytes());
            positions.extend_from_slice(&[0; 16 + 16]);
        } else {
            // The position in the order of playing is the same, because there is no `plst` chunk.
            let position = (position as u32).to_le_bytes();
            positions.extend_from_slice(&id.to_le_bytes());
            positions.extend_from_slice(&position);
            positions.extend_from_slice(b"data");
            positions.extend_from_slice(&[0; 8]);
            positions.extend_from_slice(&position);
        }

        // An entry of an `r64m` chunk refers to its name, even if it is empty.
        if !marker.name.is_empty() || far_position.is_some() {
            push_text(&mut texts, b"labl", id, &marker.name)?;
        }
        if !marker.comment.is_empty() {
            push_text(&mut texts, b"note", id, &marker.comment)?;
        }
        if marker.len != Samples::ZERO {
            let len = u32::try_from(marker.len.get())
                .map_err(|_| MetadataError::RegionTooLong(marker.position))?;
            let mut contents = id.to_le_bytes().to_vec();
            contents.extend_from_slice(&len.to_le_bytes());
            // The purpose is a region. The language and code page are not known.
            contents.extend_from_slice(b"rgn \0\0\0\0\0\0\0\0");
            texts.extend_from_slice(&encode_chunk(b"ltxt", &contents)?);
        }
    }
    let id = if far_position.is_some() {
        b"r64m"
    } else {
        b"cue "
    };
    let mut chunks = encode_chunk(id, &positions)?;
    if texts.len() > 4 {
        chunks.extend_from_slice(&encode_chunk(b"LIST", &texts)?);
    }
    Ok(chunks)
}

/// Appends a chunk with a text for the marker with the identifier `id`.
fn push_text(
    texts: &mut Vec<u8>,
    chunk_id: &[u8; 4],
    id: u32,
    text: &[u8],
) -> Result<(), MetadataError> {
    let mut contents = id.to_le_bytes().to_vec();
    contents.extend_from_slice(check_text(text)?);
    contents.push(0);
    texts.extend_from_slice(&encode_chunk(chunk_id, &contents)?);
    Ok(())
}
