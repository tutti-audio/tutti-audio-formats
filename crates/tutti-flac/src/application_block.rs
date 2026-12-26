//! The application metadata blocks of a FLAC file (RFC 9639, section 8.4).

use alloc::vec::Vec;

/// Data of its own that a program stored in a FLAC file.
///
/// The format does not define the data. Each application has an [`id`](Self::id), which is usually
/// [registered] and tells how to read it.
///
/// [`Decoder::application_blocks`](crate::Decoder::application_blocks) returns the blocks of a
/// file.
///
/// [registered]: https://www.iana.org/assignments/flac/flac.xhtml
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the format defines no other fields"
)]
pub struct ApplicationBlock {
    /// The identifier of the application, such as `*b"riff"`.
    pub id: [u8; 4],
    /// The data of the application.
    pub data: Vec<u8>,
}
