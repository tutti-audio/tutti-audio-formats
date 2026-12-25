//! Decoders that read a file in blocks.

use std::cell::Cell;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::rc::Rc;

use tutti_buffers::{I24, InterleavedMut, Sample, SampleFormat, SignalSpec};
use tutti_units::Frame;

use crate::random::Random;

/// The number of frames after which decoding stops. A few bytes can describe hours of silence.
const MAX_FRAMES: usize = 1 << 19;

/// The part of the decoders of the formats that is the same.
pub trait FileDecoder<R>: Sized {
    type Error: std::error::Error + 'static;

    fn open(reader: R) -> Result<Self, Self::Error>;
    fn with_reader(&self, reader: R) -> Result<Self, Self::Error>;
    fn spec(&self) -> SignalSpec;
    fn frames(&self) -> Option<Frame>;
    fn position(&self) -> Frame;
    fn seek(&mut self, position: Frame) -> Result<(), Self::Error>;
    /// Moves the decoder to the next part of the file, and returns `false` if there is none.
    fn next_part(&mut self) -> Result<bool, Self::Error>;
    /// Whether the number of frames includes those of the next parts.
    const COUNTS_NEXT_PARTS: bool;
    /// Returns whether the error means that another part follows.
    fn is_part_end(error: &Self::Error) -> bool;
    /// Decodes up to `frames` frames, and returns the bytes of the samples before the end or the
    /// error.
    fn decode(&mut self, frames: usize) -> (Vec<u8>, Result<(), Self::Error>);
}

/// Decodes samples of type `S`, and checks that the result agrees with the position.
macro_rules! decode_samples {
    ($decoder:ident, $sample:ty, $frames:ident) => {{
        let channel_count = $decoder.spec().channels.channels();
        let start = $decoder.position().get();
        // A value that shows whether samples after the returned ones are changed.
        let mut samples = vec![<$sample>::from_f64(0.375); $frames * channel_count.count()];
        let block = InterleavedMut::new(&mut samples, channel_count).unwrap();
        let result = $decoder.decode(block);
        let len = ($decoder.position().get() - start) as usize;
        if let Ok(frames) = &result {
            assert_eq!(frames.get(), len, "the returned number of frames");
            assert!(
                samples[len * channel_count.count()..]
                    .iter()
                    .all(|sample| *sample == <$sample>::from_f64(0.375)),
                "the rest of the block is unchanged"
            );
        }
        let samples = &samples[..len * channel_count.count()];
        let bytes = samples.iter().flat_map(|sample| sample.to_le_bytes());
        (bytes.collect(), result.map(drop))
    }};
}

/// Implements the methods for the parts of a file, if the decoder has them.
macro_rules! impl_parts {
    (@counts_next_parts true) => {
        false
    };
    (@counts_next_parts counts_all) => {
        true
    };
    ($name:ident, false) => {
        const COUNTS_NEXT_PARTS: bool = false;
        fn next_part(&mut self) -> Result<bool, Self::Error> {
            Ok(false)
        }
        fn is_part_end(_: &Self::Error) -> bool {
            false
        }
    };
    ($name:ident, $has_parts:tt) => {
const COUNTS_NEXT_PARTS: bool = impl_parts!(@counts_next_parts $has_parts);
        fn next_part(&mut self) -> Result<bool, Self::Error> {
            self.next_part()
        }
        fn is_part_end(error: &Self::Error) -> bool {
            matches!(error, $name::DecodeError::PartEnd)
        }
    };
}

macro_rules! impl_file_decoder {
    ($name:ident, $has_parts:tt, |$decoder:ident, $frames:ident| $decode:expr) => {
        impl<R: Read + Seek> FileDecoder<R> for $name::Decoder<R> {
            type Error = $name::DecodeError;

            fn open(reader: R) -> Result<Self, Self::Error> {
                Self::new(reader)
            }
            fn with_reader(&self, reader: R) -> Result<Self, Self::Error> {
                self.with_reader(reader)
            }
            fn spec(&self) -> SignalSpec {
                self.spec()
            }
            fn frames(&self) -> Option<Frame> {
                self.frames()
            }
            fn position(&self) -> Frame {
                self.position()
            }
            fn seek(&mut self, position: Frame) -> Result<(), Self::Error> {
                self.seek(position)
            }
            impl_parts!($name, $has_parts);
            fn decode(&mut self, $frames: usize) -> (Vec<u8>, Result<(), Self::Error>) {
                let $decoder = self;
                $decode
            }
        }
    };
}

impl_file_decoder!(tutti_mp3, true, |decoder, frames| decode_samples!(
    decoder, f32, frames
));
impl_file_decoder!(tutti_vorbis, true, |decoder, frames| decode_samples!(
    decoder, f32, frames
));
impl_file_decoder!(
    tutti_flac,
    counts_all,
    |decoder, frames| match decoder.sample_format() {
        SampleFormat::I8 => decode_samples!(decoder, i8, frames),
        SampleFormat::I16 => decode_samples!(decoder, i16, frames),
        SampleFormat::I24 => decode_samples!(decoder, I24, frames),
        _ => decode_samples!(decoder, i32, frames),
    }
);

/// A reader that returns few bytes at a time, and fails sometimes until `failures` is zero.
#[derive(Debug)]
pub struct UnreliableReader<'a> {
    file: Cursor<&'a [u8]>,
    random: Random,
    failures: Rc<Cell<u32>>,
}

impl UnreliableReader<'_> {
    fn fail(&mut self) -> io::Result<()> {
        if self.failures.get() > 0 && self.random.below(8) == 0 {
            self.failures.set(self.failures.get() - 1);
            return Err(if self.random.below(2) == 0 {
                io::ErrorKind::Interrupted.into()
            } else {
                io::Error::other("a failure of the reader")
            });
        }
        Ok(())
    }
}

impl Read for UnreliableReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.fail()?;
        let len = bytes.len().min(1 + self.random.below(9000) as usize);
        self.file.read(&mut bytes[..len])
    }
}

impl Seek for UnreliableReader<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.fail()?;
        self.file.seek(position)
    }
}

/// The samples of a file before its end or an error.
struct Decoded {
    bytes: Vec<u8>,
    /// The error, or `None` at the end or if there are more than [`MAX_FRAMES`].
    error: Option<String>,
    has_end: bool,
    /// Whether another part of the file follows, which is also an error.
    has_next_part: bool,
}

/// The maximum number of parts of a file to check.
const MAX_PARTS: usize = 4;

/// Decodes until the end or an error of the file, in blocks whose size `block_len` returns.
fn decode_all<R, D: FileDecoder<R>>(
    decoder: &mut D,
    bytes_per_frame: usize,
    mut block_len: impl FnMut() -> usize,
) -> Decoded {
    let mut bytes = Vec::new();
    loop {
        let (block, result) = decoder.decode(block_len());
        bytes.extend_from_slice(&block);
        let mut has_next_part = false;
        let error = match result {
            // Decoding continues after a failure of the reader.
            Err(error) if is_reader_failure(&error) => continue,
            Err(error) => {
                has_next_part = D::is_part_end(&error);
                Some(error.to_string())
            }
            Ok(()) => None,
        };
        let has_end = error.is_some() || block.is_empty();
        if has_end || bytes.len() >= MAX_FRAMES * bytes_per_frame {
            return Decoded {
                bytes,
                error,
                has_end,
                has_next_part,
            };
        }
    }
}

fn is_reader_failure(error: &(dyn std::error::Error + 'static)) -> bool {
    error
        .source()
        .is_some_and(|source| source.is::<io::Error>())
}

/// Checks the guarantees of a decoder, if it can open `file`:
///
/// - The size of the blocks and failures of the reader do not change the samples or the error.
/// - The number of frames is the one that the decoder states.
/// - An error is returned again when decoding again.
/// - After seeking, also with another decoder for the same file, the samples are the same as when
///   decoding from the start.
/// - All of this is also true for the other parts of the file, and there is one after an error that
///   says so.
pub fn check_decoder<'a, D: FileDecoder<UnreliableReader<'a>>>(file: &'a [u8]) {
    check_parts::<D>(file, true);
}

/// Checks the guarantees of a decoder like [`check_decoder`], except for those of seeking.
pub fn check_decoder_without_seeking<'a, D: FileDecoder<UnreliableReader<'a>>>(file: &'a [u8]) {
    check_parts::<D>(file, false);
}

fn check_parts<'a, D: FileDecoder<UnreliableReader<'a>>>(file: &'a [u8], has_seeking: bool) {
    for part in 0..MAX_PARTS {
        if !check_blocks_and_seeking::<D>(file, part, has_seeking) {
            break;
        }
    }
}

/// Checks a part of the file, and returns whether another one can be decoded.
fn check_blocks_and_seeking<'a, D: FileDecoder<UnreliableReader<'a>>>(
    file: &'a [u8],
    part: usize,
    has_seeking: bool,
) -> bool {
    let failures = Rc::new(Cell::new(0));
    let reader = |seed: u8| UnreliableReader {
        file: Cursor::new(file),
        random: Random::new(&[file, &[seed]].concat()),
        failures: Rc::clone(&failures),
    };
    let open = |seed: u8| {
        let mut decoder = D::open(reader(seed))?;
        for _ in 0..part {
            assert!(decoder.next_part()?, "the part was found before");
        }
        Ok::<D, D::Error>(decoder)
    };
    let Ok(mut decoder) = open(0) else {
        return false;
    };
    let channel_count = decoder.spec().channels.channels().count();
    let bytes_per_frame = match decoder.decode(1) {
        (bytes, _) if bytes.is_empty() => {
            let has_next_part = check_empty(&mut decoder);
            return check_next_part(&mut decoder, has_next_part);
        }
        (bytes, _) => bytes.len(),
    };
    let mut decoder = open(0).expect("the file was opened before");
    let whole = decode_all(&mut decoder, bytes_per_frame, || 4096);
    let frames = whole.bytes.len() / bytes_per_frame;
    let stated = decoder.frames().map(|frames| frames.get() as usize);
    if whole.has_end {
        match (&whole.error, stated) {
            (None, Some(stated)) => assert_eq!(stated, frames),
            (Some(_), Some(stated)) if whole.has_next_part => {
                // The next part can also have its own number.
                assert!(frames == stated || D::COUNTS_NEXT_PARTS && frames < stated);
            }
            // There can be more audio after the last sample, or an invalid page of an Ogg file.
            (Some(error), Some(stated))
                if [
                    "several streams",
                    "Ogg",
                    "more frames",
                    "follows the last frame",
                ]
                .iter()
                .any(|reason| error.contains(reason)) =>
            {
                assert!(frames <= stated);
            }
            (Some(_), Some(stated)) => assert!(frames < stated),
            // The number is unknown, or the file is not complete.
            (_, None) => {}
        }
        for _ in 0..2 {
            let again = decode_all(&mut decoder, bytes_per_frame, || 700);
            assert!(again.bytes.is_empty(), "samples after the end or an error");
            assert_eq!(again.error, whole.error, "the error is returned again");
        }
    }

    let mut random = Random::new(file);
    let mut other = open(1).expect("the file was opened before");
    failures.set(20);
    // Blocks with one frame are slow.
    let max_len = 1 + random.below(3000);
    let blocks = decode_all(&mut other, bytes_per_frame, || {
        1 + random.below(max_len) as usize
    });
    let len = whole.bytes.len().min(blocks.bytes.len());
    assert!(
        blocks.bytes[..len] == whole.bytes[..len],
        "the blocks change the samples"
    );
    if whole.has_end && blocks.has_end {
        assert_eq!(blocks.bytes.len(), whole.bytes.len());
        assert_eq!(blocks.error, whole.error, "the blocks change the error");
    }

    if !has_seeking {
        return check_next_part(&mut other, whole.has_next_part);
    }
    for seed in 0..24 {
        if seed % 4 == 3 {
            // A second decoder for the same file is as good as the first one.
            failures.set(0);
            let second = decoder.with_reader(reader(seed));
            decoder = second.expect("the reader contains the same file");
            // It starts at the first frame, also without seeking.
            let len = 100.min(frames);
            let (start, _) = decoder.decode(len);
            assert!(
                start == whole.bytes[..len * bytes_per_frame],
                "different samples from another decoder"
            );
        }
        let position = match random.below(4) {
            0 => random.below(frames as u64) as usize,
            1 => frames - 1 - random.below(3000.min(frames as u64)) as usize,
            // Most blocks and packets start at a multiple of 64 frames.
            _ => {
                let boundary = random.below(frames as u64 / 64 + 1) as usize * 64;
                (boundary + random.below(3) as usize).saturating_sub(1)
            }
        }
        .min(frames - 1);
        let max_len = if random.below(4) == 0 { 3000 } else { 100 };
        let block_len = (1 + random.below(max_len) as usize).min(frames - position);
        let mut bytes = Vec::new();
        failures.set(random.below(3) as u32);
        while let Err(error) = decoder.seek(Frame::new(position as u64)) {
            // Seeking can be tried again after a failure of the reader.
            assert!(is_reader_failure(&error), "seeking failed: {error}");
        }
        assert_eq!(decoder.position().get(), position as u64);
        while bytes.len() < block_len * bytes_per_frame {
            let missing = block_len - bytes.len() / bytes_per_frame;
            let (block, result) = decoder.decode(missing);
            bytes.extend(block);
            match result {
                Err(error) if !is_reader_failure(&error) => {
                    panic!("{error} after seeking to {position} of {frames}")
                }
                _ => {}
            }
        }
        let start = position * bytes_per_frame;
        assert!(
            bytes == whole.bytes[start..start + bytes.len()],
            "different samples after seeking to {position} of {frames}, {channel_count} channels"
        );
    }
    failures.set(3);
    check_next_part(&mut decoder, whole.has_next_part)
}

/// Checks that a decoder can move to the next part if `is_expected`, and returns whether it can.
///
/// Parts that cannot be opened are skipped.
fn check_next_part<R, D: FileDecoder<R>>(decoder: &mut D, is_expected: bool) -> bool {
    let position = decoder.position();
    let mut has_error = false;
    // The number of calls is limited because every one can read the whole file.
    for _ in 0..50 {
        match decoder.next_part() {
            Ok(has_next_part) => {
                assert!(
                    has_next_part || has_error || !is_expected,
                    "a part is missing"
                );
                let expected = if has_next_part { Frame::ZERO } else { position };
                assert_eq!(decoder.position(), expected);
                return has_next_part;
            }
            // The same part can be tried again after a failure of the reader.
            Err(error) => has_error |= !is_reader_failure(&error),
        }
        assert_eq!(
            decoder.position(),
            position,
            "the decoder is still in its part"
        );
    }
    false
}

/// Checks a decoder that returns no frames.
/// Returns whether another part follows.
fn check_empty<R, D: FileDecoder<R>>(decoder: &mut D) -> bool {
    let (_, first) = decoder.decode(1);
    let (bytes, second) = decoder.decode(100);
    assert!(bytes.is_empty());
    let has_next_part = matches!(&first, Err(error) if D::is_part_end(error));
    let [first, second] = [first, second].map(|result| result.map_err(|error| error.to_string()));
    assert_eq!(first, second);
    if first.is_ok() {
        assert!(decoder.frames().is_none_or(|frames| frames == Frame::ZERO));
    }
    has_next_part
}
