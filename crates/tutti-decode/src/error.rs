//! The error type.

use std::io;

use symphonia::core::errors::Error;
use tutti_buffers::{ChannelCount, SampleFormat};
use tutti_units::Frame;

/// An error returned when a file cannot be decoded.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// Reading the file failed.
    #[error("reading the file failed")]
    Io(#[from] io::Error),
    /// The file is not a FLAC, MP3 or Ogg Vorbis file, or uses an unsupported feature.
    #[error("the file format is not supported")]
    UnsupportedFormat,
    /// The file contains invalid data.
    #[error("the file is invalid: {0}")]
    InvalidData(&'static str),
    /// The file ends before the last frame.
    #[error("the file ends at frame {} of {}", found.get(), expected.get())]
    UnexpectedEnd {
        /// The number of frames according to the file.
        expected: Frame,
        /// The number of frames that could be decoded.
        found: Frame,
    },
    /// The block and the file have different sample formats.
    #[error("the block has {expected:?} samples, but the file has {found:?} samples")]
    SampleFormatMismatch {
        /// The sample format of the block.
        expected: SampleFormat,
        /// The sample format of the file.
        found: SampleFormat,
    },
    /// The block and the file have different channel counts.
    #[error("the block has {found:?}, but the file has {expected:?}")]
    ChannelCountMismatch {
        /// The channel count of the file.
        expected: ChannelCount,
        /// The channel count of the block.
        found: ChannelCount,
    },
}

impl From<Error> for DecodeError {
    fn from(error: Error) -> Self {
        match error {
            Error::IoError(error) => Self::Io(error),
            Error::DecodeError(message) | Error::LimitError(message) => Self::InvalidData(message),
            Error::Unsupported(_) => Self::UnsupportedFormat,
            Error::SeekError(_) => Self::InvalidData("seeking failed"),
            Error::ResetRequired => Self::InvalidData("the format changes within the file"),
            // `Error` is non-exhaustive.
            #[allow(unreachable_patterns)]
            _ => Self::InvalidData("unknown error"),
        }
    }
}
