//! The traits that decoders read a file with.
//!
//! With the feature `std` they are those of `std::io`. Without it, only a
//! [`SliceReader`](crate::SliceReader) implements them, and reading cannot fail.

#[cfg(not(feature = "std"))]
pub(crate) use crate::memory::Cursor;
#[cfg(not(feature = "std"))]
pub use crate::memory::{Error, Read, Result, Seek, SeekFrom, Take};
#[cfg(feature = "std")]
pub(crate) use std::io::Cursor;
#[cfg(feature = "std")]
pub use std::io::{Error, Read, Result, Seek, SeekFrom, Take};
