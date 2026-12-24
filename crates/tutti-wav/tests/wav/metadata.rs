//! Tests of encoding instruments, markers and broadcast extensions.

use std::num::NonZeroU32;

use tutti_buffers::{ChannelMap, Interleaved, SignalSpec};
use tutti_units::{Cents, Frame, SampleRate, Samples};
use tutti_wav::{
    BroadcastExtension, Date, EncodeError, Encoder, Header, Instrument, Loop, LoopKind,
    LoudnessKind, Marker, Markers, MetadataError, Time, decode,
};

use crate::{read_u32, spec};

/// Encodes a mono file with an odd number of bytes in its samples.
fn encode_with(set: impl FnOnce(&mut Encoder<u8>)) -> Vec<u8> {
    finish(Encoder::new(spec(ChannelMap::MONO)).unwrap(), set)
}

fn finish(mut encoder: Encoder<u8>, set: impl FnOnce(&mut Encoder<u8>)) -> Vec<u8> {
    let mut file = encoder.header().as_bytes().to_vec();
    encoder
        .encode(Interleaved::mono(&[1, 2, 3]), &mut file)
        .unwrap();
    set(&mut encoder);
    let header = encoder.finish(&mut file);
    file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    let parsed = Header::parse(&file).unwrap();
    assert_eq!(parsed.stated_file_len(), file.len() as u64);
    let audio = decode(&file).unwrap().into_audio_buf::<u8>();
    assert_eq!(audio.as_planes().plane(0), [1, 2, 3]);
    file
}

fn full_instrument() -> Instrument {
    let mut instrument = Instrument::new(127);
    instrument.base_note_offset = Cents::new(25.0);
    let mut first = Loop::new(Frame::ZERO..Frame::new(1));
    first.kind = LoopKind::Alternating;
    first.fraction = 0.5;
    first.play_count = NonZeroU32::new(3);
    let mut last = Loop::new(Frame::new(7)..Frame::new(1 << 32));
    last.kind = LoopKind::Backward;
    let mut other = Loop::new(Frame::new(1)..Frame::new(3));
    other.kind = LoopKind::Other(33);
    instrument.loops = vec![first, last, other];
    instrument
}

fn full_markers() -> Vec<Marker> {
    let mut region = Marker::new(Frame::new(9), "Chorus");
    region.len = Samples::new(100);
    region.comment = b"louder".to_vec();
    let mut comment = Marker::new(Frame::ZERO, "");
    comment.comment = b"only a comment".to_vec();
    let last = Marker::new(Frame::new(u64::from(u32::MAX)), "End");
    vec![region, comment, Marker::new(Frame::new(5), ""), last]
}

fn full_extension() -> BroadcastExtension {
    let mut extension = BroadcastExtension::new();
    extension.description = vec![b'd'; 256];
    extension.originator = vec![b'o'; 32];
    extension.originator_reference = b"reference".to_vec();
    extension.date = Some(Date {
        year: 2024,
        month: 2,
        day: 29,
    });
    extension.time = Some(Time {
        hour: 23,
        minute: 5,
        second: 59,
    });
    extension.time_reference = Frame::new(u64::MAX);
    let mut unique_id = [0; 64];
    unique_id[63] = 1;
    extension.unique_id = Some(unique_id);
    extension.loudness.integrated = Some(-99.99);
    extension.loudness.range = Some(0.0);
    extension.loudness.max_true_peak = Some(99.99);
    extension.loudness.max_short_term = Some(-22.64);
    extension.coding_history = b"A=PCM\r\n".to_vec();
    extension
}

#[test]
fn everything_is_parsed_again() {
    let file = encode_with(|encoder| {
        encoder.set_instrument(&full_instrument()).unwrap();
        encoder.set_markers(&full_markers()).unwrap();
        encoder.set_broadcast_extension(&full_extension()).unwrap();
    });
    assert_eq!(Instrument::parse(&file), Ok(Some(full_instrument())));
    let markers = Markers::parse(&file).unwrap().unwrap();
    assert_eq!(markers.markers, full_markers());
    assert_eq!(markers.faults, []);
    assert_eq!(BroadcastExtension::parse(&file), Ok(Some(full_extension())));
}

/// The fields are the ones in the specification of the `smpl` chunk.
#[test]
fn instrument_fields() {
    let file = encode_with(|encoder| encoder.set_instrument(&full_instrument()).unwrap());
    // The header, three samples, and a padding byte.
    let chunk = &file[48..];
    assert_eq!(&chunk[..4], b"smpl");
    assert_eq!(read_u32(chunk, 4), 36 + 3 * 24);
    let fields: Vec<u32> = (8..chunk.len())
        .step_by(4)
        .map(|at| read_u32(chunk, at))
        .collect();
    // The period of a frame is 1/48000 s in nanoseconds.
    assert_eq!(fields[..9], [0, 0, 20_833, 127, 1 << 30, 0, 0, 3, 0]);
    assert_eq!(fields[9..15], [1 << 31, 1, 0, 0, 1 << 31, 3]);
    assert_eq!(fields[15..21], [(1 << 31) + 1, 2, 7, u32::MAX, 0, 0]);
    assert_eq!(fields[21..], [(1 << 31) + 2, 33, 1, 2, 0, 0]);
}

/// The fields are the ones in the specification of the `cue ` and `LIST` chunks.
#[test]
fn marker_fields() {
    let mut marker = Marker::new(Frame::new(2), "ab");
    marker.len = Samples::new(4);
    marker.comment = b"c".to_vec();
    let file = encode_with(|encoder| encoder.set_markers(&[marker]).unwrap());
    let expected = b"cue \x1C\0\0\0\x01\0\0\0\
        \x01\0\0\0\x02\0\0\0data\0\0\0\0\0\0\0\0\x02\0\0\0\
        LIST\x3E\0\0\0adtl\
        labl\x07\0\0\0\x01\0\0\0ab\0\0\
        note\x06\0\0\0\x01\0\0\0c\0\
        ltxt\x14\0\0\0\x01\0\0\0\x04\0\0\0rgn \0\0\0\0\0\0\0\0";
    assert_eq!(file[48..], expected[..]);
}

/// A marker without texts and length only has an entry in the `cue ` chunk.
#[test]
fn marker_without_texts() {
    let marker = Marker::new(Frame::new(2), "");
    let file = encode_with(|encoder| encoder.set_markers(&[marker]).unwrap());
    assert_eq!(&file[48..52], b"cue ");
    assert_eq!(file.len(), 48 + 8 + 28);
}

/// A period of 1/44100 s is 22675.7 ns.
#[test]
fn rounded_frame_period() {
    let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_44100);
    let file = finish(Encoder::new(spec).unwrap(), |encoder| {
        encoder.set_instrument(&Instrument::new(60)).unwrap();
    });
    assert_eq!(read_u32(&file, 48 + 8 + 8), 22_676);
}

/// Positions that need 64 bits are stored in an `r64m` chunk, whose entries have 320 bytes.
#[test]
fn markers_after_4_gib() {
    let mut markers = full_markers();
    markers.push(Marker::new(Frame::new(1 << 32), "Far"));
    let encoder = Encoder::new_rf64(spec(ChannelMap::MONO)).unwrap();
    let file = finish(encoder, |encoder| encoder.set_markers(&markers).unwrap());
    let parsed = Markers::parse(&file).unwrap().unwrap();
    assert_eq!(parsed.markers, markers);
    assert_eq!(parsed.faults, []);
    let chunk = &file[84..];
    assert_eq!(&chunk[..4], b"r64m");
    assert_eq!(read_u32(chunk, 4), 5 * 320);
    // The entry is valid, and its name is in a `labl` chunk.
    let last = &chunk[8 + 4 * 320..];
    assert_eq!([0, 4, 8].map(|at| read_u32(last, at)), [0b1001, 0, 1]);
    assert_eq!(read_u32(last, 284), 5);

    // They fit in a normal `cue ` chunk without the last one.
    let encoder = Encoder::new_rf64(spec(ChannelMap::MONO)).unwrap();
    let file = finish(encoder, |encoder| {
        encoder.set_markers(&full_markers()).unwrap();
    });
    assert_eq!(&file[84..88], b"cue ");

    let mut encoder = Encoder::<u8>::new(spec(ChannelMap::MONO)).unwrap();
    let error = MetadataError::MarkerTooFar(Frame::new(1 << 32));
    assert_eq!(encoder.set_markers(&markers), Err(error));
}

#[test]
fn replaced_and_removed() {
    let without = encode_with(|_| {});
    let file = encode_with(|encoder| {
        encoder.set_markers(&full_markers()).unwrap();
        encoder.set_markers(&[]).unwrap();
    });
    assert_eq!(file, without);
    let file = encode_with(|encoder| {
        encoder.set_instrument(&full_instrument()).unwrap();
        encoder.set_instrument(&Instrument::new(60)).unwrap();
        let mut invalid = Instrument::new(61);
        invalid.base_note = None;
        assert!(encoder.set_instrument(&invalid).is_err());
    });
    assert_eq!(Instrument::parse(&file), Ok(Some(Instrument::new(60))));
}

#[test]
fn invalid_instruments() {
    let error = |change: fn(&mut Instrument)| {
        let mut instrument = full_instrument();
        change(&mut instrument);
        let mut encoder = Encoder::<u8>::new(spec(ChannelMap::MONO)).unwrap();
        encoder.set_instrument(&instrument).unwrap_err()
    };
    assert_eq!(
        error(|instrument| instrument.base_note = None),
        MetadataError::MissingBaseNote
    );
    assert_eq!(
        error(|instrument| instrument.base_note = Some(128)),
        MetadataError::InvalidBaseNote(128)
    );
    for change in [
        |instrument: &mut Instrument| instrument.base_note_offset = Cents::new(-0.1),
        |instrument: &mut Instrument| instrument.base_note_offset = Cents::new(100.0),
    ] {
        assert!(matches!(
            error(change),
            MetadataError::InvalidBaseNoteOffset(_)
        ));
    }
    for change in [
        |instrument: &mut Instrument| {
            instrument.loops[1].frames = Frame::new(1)..Frame::new(1);
        },
        |instrument: &mut Instrument| {
            instrument.loops[1].frames.end = Frame::new((1 << 32) + 1);
        },
        |instrument: &mut Instrument| instrument.loops[1].fraction = 1.0,
        |instrument: &mut Instrument| instrument.loops[1].kind = LoopKind::Other(0),
        |instrument: &mut Instrument| instrument.loops[1].kind = LoopKind::Other(2),
        |instrument: &mut Instrument| instrument.loops[1].fraction = f64::NAN,
    ] {
        assert_eq!(error(change), MetadataError::InvalidLoop { index: 1 });
    }
}

#[test]
fn invalid_markers() {
    let error = |change: fn(&mut Marker)| {
        let mut marker = Marker::new(Frame::new(7), "name");
        change(&mut marker);
        let mut encoder = Encoder::<u8>::new(spec(ChannelMap::MONO)).unwrap();
        encoder.set_markers(&[marker]).unwrap_err()
    };
    let null = MetadataError::NullInText;
    assert_eq!(error(|marker| marker.name.push(0)), null);
    assert_eq!(error(|marker| marker.comment.push(0)), null);
    assert_eq!(
        error(|marker| marker.len = Samples::new(1 << 32)),
        MetadataError::RegionTooLong(Frame::new(7))
    );
}

fn extension_error(change: impl FnOnce(&mut BroadcastExtension)) -> MetadataError {
    let mut extension = full_extension();
    change(&mut extension);
    let mut encoder = Encoder::<u8>::new(spec(ChannelMap::MONO)).unwrap();
    encoder.set_broadcast_extension(&extension).unwrap_err()
}

#[test]
fn invalid_extensions() {
    let too_long = |max| MetadataError::TextTooLong {
        max,
        found: max + 1,
    };
    let error = extension_error(|extension| extension.description.push(b'd'));
    assert_eq!(error, too_long(256));
    let error = extension_error(|extension| extension.originator.push(b'o'));
    assert_eq!(error, too_long(32));
    let error = extension_error(|extension| extension.originator_reference = vec![b'r'; 33]);
    assert_eq!(error, too_long(32));
    let error = extension_error(|extension| extension.unique_id = Some([0; 64]));
    assert_eq!(error, MetadataError::ZeroUniqueId);
    let null = MetadataError::NullInText;
    let error = extension_error(|extension| extension.description[3] = 0);
    assert_eq!(error, null);
    let error = extension_error(|extension| extension.coding_history.push(0));
    assert_eq!(error, null);

    for (year, month, day) in [(2023, 2, 29), (10_000, 1, 1), (2023, 101, 1), (2023, 1, 0)] {
        let date = Date { year, month, day };
        let error = extension_error(|extension| extension.date = Some(date));
        assert_eq!(error, MetadataError::InvalidDate(date));
    }
    for (hour, minute, second) in [(24, 0, 0), (0, 60, 0), (0, 0, 60), (100, 0, 0)] {
        let time = Time {
            hour,
            minute,
            second,
        };
        let error = extension_error(|extension| extension.time = Some(time));
        assert_eq!(error, MetadataError::InvalidTime(time));
    }
}

#[test]
fn versions_of_the_extension() {
    let error = extension_error(|extension| extension.version = 1);
    assert_eq!(error, MetadataError::NotInVersion(1));
    let error = extension_error(|extension| {
        extension.version = 0;
        extension.loudness = Default::default();
    });
    assert_eq!(error, MetadataError::NotInVersion(0));

    let mut extension = full_extension();
    extension.loudness = Default::default();
    for version in [1, 0] {
        extension.version = version;
        if version == 0 {
            extension.unique_id = None;
        }
        let file = encode_with(|encoder| encoder.set_broadcast_extension(&extension).unwrap());
        assert_eq!(
            BroadcastExtension::parse(&file).unwrap().as_ref(),
            Some(&extension)
        );
        // The place of the loudness is reserved.
        assert_eq!(file[48 + 8 + 412..][..10], [0; 10]);
    }
}

/// The values are rounded to the nearest, and away from zero in the middle, as in section 2.4 of the
/// specification.
#[test]
fn rounded_loudness() {
    let round = |value| {
        let mut extension = BroadcastExtension::new();
        extension.loudness.integrated = Some(value);
        let file = encode_with(|encoder| encoder.set_broadcast_extension(&extension).unwrap());
        let parsed = BroadcastExtension::parse(&file).unwrap().unwrap();
        parsed.loudness.integrated.unwrap()
    };
    assert_eq!(round(-22.644), -22.64);
    assert_eq!(round(-22.646), -22.65);
    assert_eq!(round(0.125), 0.13);
    assert_eq!(round(-0.125), -0.13);
    assert_eq!(round(99.994), 99.99);

    let kind = LoudnessKind::Integrated;
    for value in [99.996, -99.996, 1e9, f64::NEG_INFINITY] {
        let error = extension_error(|extension| extension.loudness.integrated = Some(value));
        assert_eq!(error, MetadataError::InvalidLoudness { kind, value });
    }
    let nan = extension_error(|extension| extension.loudness.integrated = Some(f64::NAN));
    assert!(matches!(nan, MetadataError::InvalidLoudness { .. }));
    let value = -0.01;
    let error = extension_error(|extension| extension.loudness.range = Some(value));
    let kind = LoudnessKind::Range;
    assert_eq!(error, MetadataError::InvalidLoudness { kind, value });
}

/// The metadata counts towards the maximum file size of 4 GiB.
#[test]
fn space_for_metadata() {
    let mono = spec(ChannelMap::MONO);
    let mut encoder = Encoder::<u8>::new(mono).unwrap();
    let without = encoder.remaining_frames().get();
    encoder.set_instrument(&Instrument::new(60)).unwrap();
    assert_eq!(encoder.remaining_frames().get(), without - 44);

    let resume = |frames: usize| Encoder::<u8>::resume(mono, Frame::new(frames as u64)).unwrap();
    let mut encoder = resume(without - 43);
    let error = encoder.set_instrument(&Instrument::new(60));
    assert_eq!(error, Err(MetadataError::TooLong));
    assert_eq!(encoder.remaining_frames().get(), 43);
    let mut encoder = resume(without - 44);
    encoder.set_instrument(&Instrument::new(60)).unwrap();
    let result = encoder.encode(Interleaved::mono(&[0]), &mut Vec::new());
    assert!(matches!(result, Err(EncodeError::TooLong { .. })));
    let mut end = Vec::new();
    let header = Header::parse(encoder.finish(&mut end).as_bytes()).unwrap();
    // The number of samples is even, so the reserved padding byte is not needed.
    assert_eq!(end.len(), 44);
    assert_eq!(header.stated_file_len(), u64::from(u32::MAX) + 8 - 1);

    // The metadata alone can make a file RF64.
    let resume = Encoder::<u8>::resume_rf64(mono, Frame::new(without as u64 - 36));
    let mut encoder = resume.unwrap();
    assert!(encoder.header().as_bytes().starts_with(b"RIFF"));
    encoder.set_instrument(&Instrument::new(60)).unwrap();
    assert!(encoder.header().as_bytes().starts_with(b"RF64"));
    let mut end = Vec::new();
    let header = encoder.finish(&mut end);
    let header = Header::parse(header.as_bytes()).unwrap();
    assert_eq!(header.stated_file_len(), u64::from(u32::MAX) + 8 + 43);
}

#[cfg(feature = "std")]
#[test]
fn writer() {
    let file = std::io::Cursor::new(Vec::new());
    let mut writer = tutti_wav::Writer::<_, u8>::new(file, spec(ChannelMap::MONO)).unwrap();
    writer.set_instrument(&full_instrument()).unwrap();
    writer.set_markers(&full_markers()).unwrap();
    writer.set_broadcast_extension(&full_extension()).unwrap();
    writer.encode(Interleaved::mono(&[1, 2, 3])).unwrap();
    let expected = encode_with(|encoder| {
        encoder.set_instrument(&full_instrument()).unwrap();
        encoder.set_markers(&full_markers()).unwrap();
        encoder.set_broadcast_extension(&full_extension()).unwrap();
    });
    assert_eq!(writer.finish().unwrap().into_inner(), expected);
}
