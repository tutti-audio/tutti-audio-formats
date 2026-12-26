//! Pictures that belong to an audio file, such as cover art (RFC 9639, section 8.8).

use alloc::string::String;
use alloc::vec::Vec;

/// A picture that belongs to the audio in a file, such as the cover of an album.
///
/// It is the picture block of a FLAC file, which Ogg Vorbis files contain too.
///
/// In `tutti-flac`, `Decoder::pictures` returns those of a file, and `EncoderOptions::picture`
/// stores them in a new one. In `tutti-vorbis` it is `CommentHeader::pictures`, and
/// `CommentField::from_picture`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the format defines no other fields"
)]
pub struct Picture {
    /// What the picture shows.
    pub kind: PictureKind,
    /// A description, which can be empty.
    pub description: String,
    /// The width in pixels, or zero if it is unknown.
    ///
    /// This and the other properties are only informative. Use those of the image to display it.
    pub width: u32,
    /// The height in pixels, or zero if it is unknown.
    pub height: u32,
    /// The number of bits per pixel, or zero if it is unknown.
    pub color_depth: u32,
    /// The number of colors in the palette, or zero if the image has none or it is unknown.
    pub color_count: u32,
    /// The image, or where it is.
    pub source: PictureSource,
}

/// The image of a [`Picture`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the format defines no other sources"
)]
pub enum PictureSource {
    /// The image is in the file.
    Image {
        /// The media type, such as `image/png`.
        ///
        /// It is empty or `image/` if the program that wrote the file did not know it. In an
        /// ID3v2.2 tag it can also be a name with three characters. Not every format can store
        /// every type.
        media_type: String,
        /// The image file.
        data: Vec<u8>,
    },
    /// The image is at this URI, which can be relative to that of the audio file.
    ///
    /// Applications must get the approval of the user before they retrieve an image from the
    /// network, or from another directory than that of the audio file (RFC 9639, section 8.8).
    Uri(String),
}

impl PictureSource {
    /// The media type that formats store for a [`Uri`](Self::Uri).
    pub const URI_MEDIA_TYPE: &str = "-->";

    /// Returns the media type that formats store, which is [`URI_MEDIA_TYPE`](Self::URI_MEDIA_TYPE)
    /// for a URI.
    #[must_use]
    pub fn media_type(&self) -> &str {
        match self {
            Self::Image { media_type, .. } => media_type,
            Self::Uri(_) => Self::URI_MEDIA_TYPE,
        }
    }
}

/// What a [`Picture`] shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PictureKind {
    /// Something else.
    Other,
    /// A PNG icon of 32 × 32 pixels for the file. There can be only one.
    PngFileIcon,
    /// An icon for the file. There can be only one.
    FileIcon,
    /// The front cover.
    FrontCover,
    /// The back cover.
    BackCover,
    /// A page of the liner notes.
    LinerNotes,
    /// The label of the medium, such as a CD.
    MediaLabel,
    /// The lead artist, lead performer or soloist.
    LeadArtist,
    /// An artist or performer.
    Artist,
    /// The conductor.
    Conductor,
    /// The band or orchestra.
    Band,
    /// The composer.
    Composer,
    /// The lyricist.
    Lyricist,
    /// The location of the recording.
    RecordingLocation,
    /// A scene during the recording.
    DuringRecording,
    /// A scene during the performance.
    DuringPerformance,
    /// An image from a video.
    VideoCapture,
    /// A bright colored fish.
    ///
    /// The specification discourages applications from offering this kind to users.
    BrightColoredFish,
    /// An illustration.
    Illustration,
    /// The logo of the band or artist.
    ArtistLogo,
    /// The logo of the publisher or studio.
    PublisherLogo,
    /// A number that the specification does not define.
    ///
    /// Decoders return it, but it cannot be encoded.
    Reserved(u32),
}

/// The defined kinds, in the order of their numbers.
const KINDS: [PictureKind; 21] = [
    PictureKind::Other,
    PictureKind::PngFileIcon,
    PictureKind::FileIcon,
    PictureKind::FrontCover,
    PictureKind::BackCover,
    PictureKind::LinerNotes,
    PictureKind::MediaLabel,
    PictureKind::LeadArtist,
    PictureKind::Artist,
    PictureKind::Conductor,
    PictureKind::Band,
    PictureKind::Composer,
    PictureKind::Lyricist,
    PictureKind::RecordingLocation,
    PictureKind::DuringRecording,
    PictureKind::DuringPerformance,
    PictureKind::VideoCapture,
    PictureKind::BrightColoredFish,
    PictureKind::Illustration,
    PictureKind::ArtistLogo,
    PictureKind::PublisherLogo,
];

impl From<u32> for PictureKind {
    /// Returns the kind with this number.
    fn from(number: u32) -> Self {
        usize::try_from(number)
            .ok()
            .and_then(|index| KINDS.get(index).copied())
            .unwrap_or(Self::Reserved(number))
    }
}

impl From<PictureKind> for u32 {
    /// Returns the number of the kind.
    fn from(kind: PictureKind) -> Self {
        match kind {
            PictureKind::Reserved(number) => number,
            _ => KINDS.iter().take_while(|&&other| other != kind).count() as Self,
        }
    }
}

impl Picture {
    /// Creates a picture from an image file, without a description and properties.
    ///
    /// `media_type` is the type of the image, such as `image/png`.
    ///
    /// See [`to_block`](Self::to_block) for an example.
    #[must_use]
    pub fn new(kind: PictureKind, media_type: impl Into<String>, data: impl Into<Vec<u8>>) -> Self {
        Self {
            kind,
            description: String::new(),
            width: 0,
            height: 0,
            color_depth: 0,
            color_count: 0,
            source: PictureSource::Image {
                media_type: media_type.into(),
                data: data.into(),
            },
        }
    }

    /// Parses the contents of a picture block of a FLAC file.
    ///
    /// `decode_uri` converts the bytes of a [`Uri`](PictureSource::Uri), whose encoding depends on
    /// the format.
    ///
    /// Returns `None` if the block is incomplete.
    ///
    /// See [`to_block`](Self::to_block) for an example.
    #[must_use]
    pub fn parse(mut block: &[u8], decode_uri: fn(&[u8]) -> String) -> Option<Self> {
        let block = &mut block;
        let kind = PictureKind::from(read_u32(block)?);
        let media_type = read_text(block)?;
        let description = read_text(block)?;
        let [width, height, color_depth, color_count] = [
            read_u32(block)?,
            read_u32(block)?,
            read_u32(block)?,
            read_u32(block)?,
        ];
        let data = read_bytes(block)?;
        let source = if media_type == PictureSource::URI_MEDIA_TYPE {
            PictureSource::Uri(decode_uri(data))
        } else {
            PictureSource::Image {
                media_type,
                data: data.to_vec(),
            }
        };
        Some(Self {
            kind,
            description,
            width,
            height,
            color_depth,
            color_count,
            source,
        })
    }

    /// Returns the contents of a picture block of a FLAC file, with the `data` of the source.
    ///
    /// `data` is the image, or the encoded URI. The format can restrict the kind and the media
    /// type, which are not checked.
    ///
    /// Returns `None` if a part has 4 GiB or more.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_audio_file::{Picture, PictureKind};
    ///
    /// let image = b"\x89PNG\r\n\x1A\n";
    /// let picture = Picture::new(PictureKind::FrontCover, "image/png", image);
    /// let block = picture.to_block(image).unwrap();
    /// let parsed = Picture::parse(&block, |uri| String::from_utf8_lossy(uri).into_owned());
    /// assert_eq!(parsed, Some(picture));
    /// ```
    #[must_use]
    pub fn to_block(&self, data: &[u8]) -> Option<Vec<u8>> {
        let media_type = self.source.media_type();
        let mut parts = [media_type.as_bytes(), self.description.as_bytes(), data].into_iter();
        if parts.any(|part| u32::try_from(part.len()).is_err()) {
            return None;
        }
        // The kind, the properties, and three lengths.
        let len = 8 * 4 + media_type.len() + self.description.len() + data.len();
        let mut block = Vec::with_capacity(len);
        block.extend_from_slice(&u32::from(self.kind).to_be_bytes());
        push_with_len(&mut block, media_type.as_bytes());
        push_with_len(&mut block, self.description.as_bytes());
        for property in [self.width, self.height, self.color_depth, self.color_count] {
            block.extend_from_slice(&property.to_be_bytes());
        }
        push_with_len(&mut block, data);
        Some(block)
    }
}

fn push_with_len(block: &mut Vec<u8>, contents: &[u8]) {
    block.extend_from_slice(&(contents.len() as u32).to_be_bytes());
    block.extend_from_slice(contents);
}

fn read_text(bytes: &mut &[u8]) -> Option<String> {
    read_bytes(bytes).map(|text| String::from_utf8_lossy(text).into_owned())
}

/// Reads a length, and as many bytes.
fn read_bytes<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = read_u32(bytes)?;
    bytes.split_off(..usize::try_from(len).ok()?)
}

fn read_u32(bytes: &mut &[u8]) -> Option<u32> {
    let (value, rest) = bytes.split_first_chunk()?;
    *bytes = rest;
    Some(u32::from_be_bytes(*value))
}
