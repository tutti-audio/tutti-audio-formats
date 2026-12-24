//! Tests of writing files in blocks.

use std::cell::Cell;
use std::io::{self, BufWriter, Cursor, Seek, SeekFrom, Write};

use tutti_buffers::{ChannelCount, ChannelMap, I24, Interleaved};
use tutti_units::Frame;
use tutti_wav::{
    BroadcastExtension, EncodeError, Info, InfoId, InfoText, Instrument, Marker, Markers,
    SpecError, WavSample, WriteError, Writer, decode, encode,
};

use crate::{discrete, spec, test_audio, test_samples};

const HEADER_LEN: usize = 44;

/// A file with a maximum size, which writes a part of what does not fit.
#[derive(Debug)]
struct FullDisk<'a> {
    file: Cursor<Vec<u8>>,
    max_len: &'a Cell<u64>,
}

impl Write for FullDisk<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let available = self.max_len.get().saturating_sub(self.file.position());
        if available == 0 {
            return Err(io::ErrorKind::StorageFull.into());
        }
        self.file
            .write(&bytes[..bytes.len().min(available as usize)])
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

fn write_blocks<W: Write + Seek, S: WavSample>(
    writer: &mut Writer<W, S>,
    samples: &[S],
    channel_count: ChannelCount,
    block_len: usize,
) {
    for block in samples.chunks(block_len * channel_count.count()) {
        let block = Interleaved::new(block, channel_count).unwrap();
        writer.encode(block).unwrap();
    }
}

/// The file has the same bytes as when encoding it in memory.
fn check_file<S: WavSample>(channels: ChannelMap, frames: usize) {
    let channel_count = channels.channels();
    let samples = test_samples::<S>(channel_count, frames);
    let expected = encode(&test_audio::<S>(spec(channels), frames)).unwrap();
    for block_len in [1, 100, 10_000] {
        let file = BufWriter::new(Cursor::new(Vec::new()));
        let mut writer = Writer::<_, S>::new(file, spec(channels)).unwrap();
        write_blocks(&mut writer, &samples, channel_count, block_len);
        assert_eq!(writer.position(), Frame::new(frames as u64));
        // The buffer of the file is empty, because `finish` flushes it.
        let file = writer.finish().unwrap();
        assert!(*file.get_ref().get_ref() == expected);
    }
}

#[test]
fn same_bytes_as_in_memory() {
    check_file::<u8>(ChannelMap::MONO, 4_999);
    check_file::<i16>(ChannelMap::STEREO, 5_000);
    check_file::<I24>(discrete(3), 5_001);
    check_file::<i32>(ChannelMap::MONO, 5_000);
    check_file::<f32>(ChannelMap::STEREO, 5_000);
    check_file::<f64>(ChannelMap::MONO, 5_000);
    check_file::<i16>(ChannelMap::MONO, 0);
}

/// Encoding continues after an error, and no samples are lost.
#[test]
fn full_disk() {
    let samples = test_samples::<i16>(ChannelCount::MONO, 60_000);
    let expected = encode(&test_audio::<i16>(spec(ChannelMap::MONO), 60_000)).unwrap();
    for max_len in [44, 20_001, 30_000] {
        let max_len = Cell::new(max_len);
        let disk = FullDisk {
            file: Cursor::new(Vec::new()),
            max_len: &max_len,
        };
        let mut writer = Writer::<_, i16>::new(disk, spec(ChannelMap::MONO)).unwrap();
        let mut errors = 0;
        for (index, block) in samples.chunks(5_000).enumerate() {
            match writer.encode(Interleaved::mono(block)) {
                Ok(()) => {}
                Err(WriteError::Io(error)) => {
                    assert_eq!(error.kind(), io::ErrorKind::StorageFull);
                    errors += 1;
                }
                Err(error) => panic!("{error}"),
            }
            assert_eq!(writer.position(), Frame::new((index as u64 + 1) * 5_000));
            if errors == 2 {
                max_len.set(u64::MAX);
            }
        }
        assert_eq!(errors, 2);
        assert!(writer.finish().unwrap().file.into_inner() == expected);
    }
}

#[test]
fn error_when_finishing() {
    let max_len = Cell::new(10_000);
    let disk = || FullDisk {
        file: Cursor::new(Vec::new()),
        max_len: &max_len,
    };
    let mut writer = Writer::<_, i16>::new(disk(), spec(ChannelMap::MONO)).unwrap();
    let samples = test_samples::<i16>(ChannelCount::MONO, 10_000);
    assert!(writer.encode(Interleaved::mono(&samples)).is_err());
    assert!(matches!(writer.finish(), Err(WriteError::Io(_))));
    max_len.set(10);
    let error = Writer::<_, i16>::new(disk(), spec(ChannelMap::MONO)).unwrap_err();
    assert!(matches!(error, WriteError::Io(_)));
}

#[test]
fn invalid_signal() {
    let mut file = Cursor::new(Vec::new());
    let error = Writer::<_, i16>::new(&mut file, spec(discrete(0))).unwrap_err();
    let no_channels = EncodeError::Spec(SpecError::NoChannels);
    assert!(matches!(error, WriteError::Encode(error) if error == no_channels));
    assert_eq!(file.get_ref().len(), 0);

    let mut writer = Writer::<_, i16>::new(file, spec(ChannelMap::MONO)).unwrap();
    writer.encode(Interleaved::mono(&[1])).unwrap();
    let block = Interleaved::new(&[2, 3], ChannelCount::STEREO).unwrap();
    let error = writer.encode(block).unwrap_err();
    let expected = EncodeError::ChannelCountMismatch {
        expected: ChannelCount::MONO,
        found: ChannelCount::STEREO,
    };
    assert!(matches!(error, WriteError::Encode(error) if error == expected));
    writer.encode(Interleaved::mono(&[4])).unwrap();
    let file = writer.finish().unwrap().into_inner();
    let audio = decode(&file).unwrap().into_audio_buf::<i16>();
    assert_eq!(audio.as_planes().plane(0), [1, 4]);
}

/// An unfinished file has the frames up to the last update of the header.
#[test]
fn unfinished_file() {
    let samples = test_samples::<i16>(ChannelCount::MONO, 3_000);
    let mut file = BufWriter::new(Cursor::new(Vec::new()));
    let mut writer = Writer::<_, i16>::new(&mut file, spec(ChannelMap::MONO)).unwrap();
    writer.encode(Interleaved::mono(&samples[..1_000])).unwrap();
    writer.update_header().unwrap();
    writer
        .encode(Interleaved::mono(&samples[1_000..2_000]))
        .unwrap();
    writer.update_header().unwrap();
    drop(writer);
    // The writer has flushed the buffer of the file.
    let contents = file.get_ref().get_ref();
    let expected = encode(&test_audio::<i16>(spec(ChannelMap::MONO), 2_000)).unwrap();
    assert!(*contents == expected);
}

#[test]
fn resume() {
    let samples = test_samples::<u8>(ChannelCount::MONO, 3_001);
    let expected = encode(&test_audio::<u8>(spec(ChannelMap::MONO), 3_001)).unwrap();
    // The old file has a padding byte, and other samples after the position.
    let mut file = Cursor::new(encode(&test_audio::<u8>(spec(ChannelMap::MONO), 2_001)).unwrap());
    file.get_mut()[HEADER_LEN + 1_500..].fill(9);
    let position = Frame::new(1_500);
    let mut writer = Writer::<_, u8>::resume(&mut file, spec(ChannelMap::MONO), position).unwrap();
    assert_eq!(writer.position(), position);
    write_blocks(&mut writer, &samples[1_500..], ChannelCount::MONO, 1_000);
    writer.finish().unwrap();
    assert!(file.into_inner() == expected);

    let too_long = Frame::new(u64::from(u32::MAX));
    let file = Cursor::new(Vec::new());
    let error = Writer::<_, i16>::resume(file, spec(ChannelMap::MONO), too_long).unwrap_err();
    assert!(matches!(
        error,
        WriteError::Encode(EncodeError::TooLong { .. })
    ));
}

/// Records the position and size of what is written.
#[derive(Default)]
struct Positions {
    position: u64,
    written: Vec<(u64, usize)>,
}

impl Write for Positions {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.written.push((self.position, bytes.len()));
        self.position += bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for Positions {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let SeekFrom::Start(position) = position else {
            panic!("the size of the file is not needed");
        };
        self.position = position;
        Ok(position)
    }
}

#[test]
fn more_than_4_gib() {
    let position = Frame::new(3_000_000_000);
    let file = Positions::default();
    let mut writer = Writer::<_, i16>::resume_rf64(file, spec(ChannelMap::MONO), position).unwrap();
    writer.encode(Interleaved::mono(&[1, 2])).unwrap();
    writer.encode(Interleaved::mono(&[3])).unwrap();
    let written = writer.finish().unwrap().written;
    let samples = 80 + 6_000_000_000;
    assert_eq!(written, [(0, 80), (samples, 4), (samples + 4, 2), (0, 80)]);
}

#[test]
fn new_rf64() {
    let file = Cursor::new(Vec::new());
    let mut writer = Writer::<_, i16>::new_rf64(file, spec(ChannelMap::MONO)).unwrap();
    writer.encode(Interleaved::mono(&[1, 2])).unwrap();
    let file = writer.finish().unwrap().into_inner();
    assert_eq!(&file[8..16], b"WAVEJUNK");
    let audio = decode(&file).unwrap().into_audio_buf::<i16>();
    assert_eq!(audio.as_planes().plane(0), [1, 2]);
}

/// A file whose first bytes cannot be written a second time.
struct NoSecondHeader(Cursor<Vec<u8>>);

impl Write for NoSecondHeader {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.position() == 0 && !self.0.get_ref().is_empty() {
            return Err(io::ErrorKind::StorageFull.into());
        }
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for NoSecondHeader {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.0.seek(position)
    }
}

/// Setting one kind of metadata keeps the others.
#[test]
fn all_metadata() {
    let instrument = Instrument::new(60);
    let markers = [Marker::new(Frame::new(1), "Start")];
    let texts = [InfoText::new(InfoId::NAME, "Morning")];
    let mut extension = BroadcastExtension::new();
    extension.description = b"Birds".to_vec();

    let mut writer =
        Writer::<_, i16>::new(Cursor::new(Vec::new()), spec(ChannelMap::MONO)).unwrap();
    writer.encode(Interleaved::mono(&[1, 2, 3])).unwrap();
    writer.set_markers(&markers).unwrap();
    writer.set_broadcast_extension(&extension).unwrap();
    writer.set_instrument(&instrument).unwrap();
    writer.set_info(&texts).unwrap();
    let file = writer.finish().unwrap().into_inner();

    assert_eq!(Instrument::parse(&file), Ok(Some(instrument)));
    assert_eq!(Markers::parse(&file).unwrap().unwrap().markers, markers);
    assert_eq!(Info::parse(&file).unwrap().unwrap().texts, texts);
    assert_eq!(BroadcastExtension::parse(&file), Ok(Some(extension)));
}

/// The metadata after the samples is not a part of the recovered samples.
#[test]
fn recover_after_finish_fails() {
    let samples = test_samples::<i16>(ChannelCount::MONO, 100);
    let mut file = NoSecondHeader(Cursor::new(Vec::new()));
    let mut writer = Writer::<_, i16>::new(&mut file, spec(ChannelMap::MONO)).unwrap();
    writer.encode(Interleaved::mono(&samples)).unwrap();
    writer.set_instrument(&Instrument::new(60)).unwrap();
    let position = writer.position();
    assert!(writer.finish().is_err());

    let file = file.0;
    let frames_in_file = (file.get_ref().len() - HEADER_LEN) as u64 / 2;
    assert!(frames_in_file > 100);
    let position = position.min(Frame::new(frames_in_file));
    let writer = Writer::<_, i16>::resume(file, spec(ChannelMap::MONO), position).unwrap();
    let file = writer.finish().unwrap().into_inner();
    let audio = decode(&file).unwrap().into_audio_buf::<i16>();
    assert_eq!(audio.as_planes().plane(0), samples);
}
