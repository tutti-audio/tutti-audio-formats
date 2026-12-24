//! Tests of writing files in blocks.

use std::cell::Cell;
use std::io::{self, BufWriter, Cursor, Seek, SeekFrom, Write};

use tutti_buffers::{ChannelCount, ChannelMap, I24, Interleaved};
use tutti_flac::{
    CompressionLevel, Decoder, EncodeError, Encoder, FlacSample, SpecError, WriteError, Writer,
    encode,
};
use tutti_units::Frame;

use crate::decode_blocks::decode_block;
use crate::{discrete, interleave, spec, test_audio};

/// A file that has no space for some of the calls.
struct FullDisk<'a> {
    file: Cursor<Vec<u8>>,
    is_full: &'a Cell<bool>,
}

impl Write for FullDisk<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.is_full.get() && bytes.len() < 100 {
            return Err(io::ErrorKind::StorageFull.into());
        }
        // Write only a part, so that the error follows it.
        let len = if self.is_full.get() {
            50 + bytes.len() % 50
        } else {
            bytes.len()
        };
        self.file.write(&bytes[..len])?;
        if self.is_full.get() {
            return Err(io::ErrorKind::StorageFull.into());
        }
        Ok(len)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Seek for FullDisk<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.file.seek(position)
    }
}

/// The file has the same bytes as when encoding it in memory.
fn check_file<S: FlacSample>(channels: ChannelMap, frames: usize) {
    let audio = test_audio::<S>(spec(channels), frames);
    let expected = encode(&audio).unwrap();
    let samples = interleave(&audio);
    let channel_count = channels.channels();
    for block_len in [100, 4096, 10_000] {
        let file = BufWriter::new(Cursor::new(Vec::new()));
        let mut writer = Writer::<_, S>::new(file, spec(channels)).unwrap();
        for block in samples.chunks(block_len * channel_count.count()) {
            let block = Interleaved::new(block, channel_count).unwrap();
            writer.encode(block).unwrap();
        }
        assert_eq!(writer.position(), Frame::new(frames as u64));
        // The buffer of the file is empty, because `finish` flushes it.
        let file = writer.finish().unwrap();
        assert!(*file.get_ref().get_ref() == expected);
    }
}

#[test]
fn same_bytes_as_in_memory() {
    check_file::<i8>(ChannelMap::MONO, 9_999);
    check_file::<i16>(ChannelMap::STEREO, 8_192);
    check_file::<I24>(discrete(3), 5_001);
    check_file::<i16>(ChannelMap::MONO, 0);
}

#[test]
fn compression_level() {
    let audio = test_audio::<i16>(spec(ChannelMap::STEREO), 10_000);
    let samples = interleave(&audio);
    let block = Interleaved::new(&samples, ChannelCount::STEREO).unwrap();
    for level in [CompressionLevel::Fast, CompressionLevel::Best] {
        let spec = spec(ChannelMap::STEREO);
        let mut encoder = Encoder::<i16>::with_compression_level(spec, level).unwrap();
        let mut expected = encoder.header().as_bytes().to_vec();
        encoder.encode(block, &mut expected).unwrap();
        let header = encoder.finish(&mut expected);
        expected[..header.as_bytes().len()].copy_from_slice(header.as_bytes());

        let file = Cursor::new(Vec::new());
        let mut writer = Writer::with_compression_level(file, spec, level).unwrap();
        writer.encode(block).unwrap();
        assert!(writer.finish().unwrap().into_inner() == expected);
    }
}

/// Encoding continues after an error, and no samples are lost.
#[test]
fn full_disk() {
    let audio = test_audio::<i16>(spec(ChannelMap::MONO), 60_000);
    let samples = interleave(&audio);
    let is_full = Cell::new(false);
    let disk = FullDisk {
        file: Cursor::new(Vec::new()),
        is_full: &is_full,
    };
    let mut writer = Writer::<_, i16>::new(disk, spec(ChannelMap::MONO)).unwrap();
    for (index, block) in samples.chunks(5_000).enumerate() {
        is_full.set((3..6).contains(&index) || index == 11);
        let result = writer.encode(Interleaved::mono(block));
        assert_eq!(result.is_err(), is_full.get());
        assert_eq!(writer.position(), Frame::new((index as u64 + 1) * 5_000));
    }
    is_full.set(false);
    let file = writer.finish().unwrap().file.into_inner();
    assert!(file == encode(&audio).unwrap());
}

/// A file without its last header has all complete blocks of 4096 frames.
#[test]
fn unfinished_file() {
    let audio = test_audio::<i16>(spec(ChannelMap::MONO), 10_000);
    let samples = interleave(&audio);
    let mut file = Cursor::new(Vec::new());
    let mut writer = Writer::<_, i16>::new(&mut file, spec(ChannelMap::MONO)).unwrap();
    writer.encode(Interleaved::mono(&samples)).unwrap();
    drop(writer);
    let mut decoder = Decoder::new(file).unwrap();
    assert_eq!(decoder.frames(), None);
    let decoded = decode_block::<i16>(&mut decoder, 10_000).unwrap();
    assert!(decoded == samples[..8_192]);
}

#[test]
fn invalid_signal() {
    let mut file = Cursor::new(Vec::new());
    let error = Writer::<_, i16>::new(&mut file, spec(discrete(0))).unwrap_err();
    let no_channels = EncodeError::Spec(SpecError::NoChannels);
    assert!(matches!(error, WriteError::Encode(error) if error == no_channels));
    assert_eq!(file.get_ref().len(), 0);

    let mut writer = Writer::<_, i16>::new(file, spec(ChannelMap::MONO)).unwrap();
    let block = Interleaved::new(&[2, 3], ChannelCount::STEREO).unwrap();
    assert!(matches!(
        writer.encode(block),
        Err(WriteError::Encode(EncodeError::ChannelCountMismatch { .. }))
    ));
    assert_eq!(writer.position(), Frame::ZERO);
}
