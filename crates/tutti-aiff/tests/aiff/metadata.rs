//! Tests of encoding instruments and markers.

use tutti_aiff::{
    EncodeError, Encoder, Header, Instrument, Loop, LoopKind, Marker, Markers, MetadataError,
    decode,
};
use tutti_buffers::{ChannelMap, Interleaved};
use tutti_units::{Cents, Db, Frame};

use crate::spec;

/// Encodes a mono file with an odd number of bytes in its samples.
fn encode_with(set: impl FnOnce(&mut Encoder<i8>)) -> Vec<u8> {
    let mut encoder = Encoder::<i8>::new(spec(ChannelMap::MONO)).unwrap();
    let mut file = encoder.header().as_bytes().to_vec();
    encoder
        .encode(Interleaved::mono(&[1, 2, 3]), &mut file)
        .unwrap();
    set(&mut encoder);
    let header = encoder.finish(&mut file);
    file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    let parsed = Header::parse(&file).unwrap();
    assert_eq!(parsed.stated_file_len(), file.len() as u64);
    let audio = decode(&file).unwrap().into_audio_buf::<i8>();
    assert_eq!(audio.as_planes().plane(0), [1, 2, 3]);
    file
}

fn full_instrument() -> Instrument {
    let mut instrument = Instrument::new(127);
    instrument.detune = Cents::new(-50.0);
    instrument.note_range = 1..=126;
    instrument.velocity_range = 2..=125;
    instrument.gain = Db::new(-300.0);
    instrument.sustain_loop = Some(Loop::new(Frame::ZERO..Frame::new(9)));
    let mut release_loop = Loop::new(Frame::new(9)..Frame::new(u64::from(u32::MAX)));
    release_loop.kind = LoopKind::Alternating;
    instrument.release_loop = Some(release_loop);
    instrument
}

fn full_markers() -> Vec<Marker> {
    let mut commented = Marker::new(Frame::new(9), vec![b'n'; 255]);
    commented.comment = b"odd".to_vec();
    let mut comment = Marker::new(Frame::new(5), "");
    comment.comment = vec![b'c'; 0xFFFF];
    // Two markers can have the same position.
    vec![commented, Marker::new(Frame::new(9), "same"), comment]
}

#[test]
fn everything_is_parsed_again() {
    let set_instrument = |encoder: &mut Encoder<i8>| {
        encoder.set_instrument(&full_instrument()).unwrap();
    };
    let set_markers = |encoder: &mut Encoder<i8>| encoder.set_markers(&full_markers()).unwrap();
    let file = encode_with(|encoder| {
        set_instrument(encoder);
        set_markers(encoder);
    });
    assert_eq!(Instrument::parse(&file), Ok(Some(full_instrument())));
    let parsed = Markers::parse(&file).unwrap().unwrap();
    assert_eq!(parsed.faults, []);
    // The loops share a marker that exists, and add the ones at their other positions.
    let mut expected = full_markers();
    expected.push(Marker::new(Frame::ZERO, ""));
    expected.push(Marker::new(Frame::new(u64::from(u32::MAX)), ""));
    assert_eq!(parsed.markers, expected);

    let other_order = encode_with(|encoder| {
        set_markers(encoder);
        set_instrument(encoder);
    });
    assert!(other_order == file);
    // Encoding what was parsed does not add more markers.
    let again = encode_with(|encoder| {
        encoder.set_markers(&parsed.markers).unwrap();
        set_instrument(encoder);
    });
    assert!(again == file);
}

/// The fields are the ones in the specification of the `MARK`, `COMT` and `INST` chunks.
#[test]
fn fields() {
    let mut instrument = Instrument::new(60);
    instrument.detune = Cents::new(-3.0);
    instrument.gain = Db::new(6.0);
    instrument.sustain_loop = Some(Loop::new(Frame::new(2)..Frame::new(3)));
    let mut marker = Marker::new(Frame::new(2), "ab");
    marker.comment = b"c".to_vec();
    let file = encode_with(|encoder| {
        encoder.set_instrument(&instrument).unwrap();
        encoder.set_markers(&[marker]).unwrap();
    });
    // The header, three samples, and a padding byte.
    let expected = b"MARK\0\0\0\x14\0\x02\
        \0\x01\0\0\0\x02\x02ab\0\
        \0\x02\0\0\0\x03\0\0\
        COMT\0\0\0\x0C\0\x01\0\0\0\0\0\x01\0\x01c\0\
        INST\0\0\0\x14\x3C\xFD\0\x7F\x01\x7F\0\x06\0\x01\0\x01\0\x02\0\0\0\0\0\0";
    assert_eq!(file[58..], expected[..]);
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
        let invalid = Marker::new(Frame::ZERO, vec![b'x'; 256]);
        assert!(encoder.set_markers(&[invalid]).is_err());
    });
    assert_eq!(Instrument::parse(&file), Ok(Some(Instrument::new(60))));
    assert_eq!(Markers::parse(&file), Ok(None));
}

#[test]
fn invalid_instruments() {
    let check = |change: &dyn Fn(&mut Instrument), expected| {
        let mut instrument = full_instrument();
        change(&mut instrument);
        let mut encoder = Encoder::<i8>::new(spec(ChannelMap::MONO)).unwrap();
        assert_eq!(encoder.set_instrument(&instrument), Err(expected));
    };
    check(
        &|instrument| instrument.base_note = None,
        MetadataError::MissingBaseNote,
    );
    check(
        &|instrument| instrument.base_note = Some(128),
        MetadataError::InvalidNote(128),
    );
    check(
        &|instrument| instrument.note_range = 1..=200,
        MetadataError::InvalidNote(200),
    );
    check(
        &|instrument| instrument.velocity_range = 129..=130,
        MetadataError::InvalidVelocity(129),
    );
    check(
        &|instrument| instrument.velocity_range = 0..=127,
        MetadataError::InvalidVelocity(0),
    );
    for detune in [-51.0, 51.0, 0.5].map(Cents::new) {
        check(
            &|instrument| instrument.detune = detune,
            MetadataError::InvalidDetune(detune),
        );
    }
    for gain in [-32_769.0, 32_768.0, 0.5].map(Db::new) {
        check(
            &|instrument| instrument.gain = gain,
            MetadataError::InvalidGain(gain),
        );
    }
    let empty = Loop::new(Frame::new(4)..Frame::new(4));
    check(
        &|instrument| instrument.release_loop = Some(empty.clone()),
        MetadataError::EmptyLoop(Frame::new(4)),
    );
    let far = Frame::new(1 << 32);
    check(
        &|instrument| instrument.release_loop = Some(Loop::new(Frame::ZERO..far)),
        MetadataError::MarkerTooFar(far),
    );
}

#[test]
fn invalid_markers() {
    let mut encoder = Encoder::<i8>::new(spec(ChannelMap::MONO)).unwrap();
    let too_long = |max| {
        Err(MetadataError::TextTooLong {
            max,
            found: max + 1,
        })
    };
    let mut marker = Marker::new(Frame::ZERO, vec![b'n'; 256]);
    assert_eq!(encoder.set_markers(&[marker.clone()]), too_long(255));
    marker.name.clear();
    marker.comment = vec![b'c'; 0x1_0000];
    assert_eq!(encoder.set_markers(&[marker]), too_long(0xFFFF));

    let markers = vec![Marker::new(Frame::ZERO, ""); 0x7FFF];
    encoder.set_markers(&markers).unwrap();
    // The end of the loop would be marker 32768.
    let mut instrument = Instrument::new(60);
    instrument.sustain_loop = Some(Loop::new(Frame::ZERO..Frame::new(1)));
    let result = encoder.set_instrument(&instrument);
    assert_eq!(result, Err(MetadataError::TooManyMarkers));
}

/// The metadata counts towards the maximum file size of 2 GiB.
#[test]
fn space_for_metadata() {
    let mono = spec(ChannelMap::MONO);
    let mut encoder = Encoder::<i8>::new(mono).unwrap();
    let without = encoder.remaining_frames().get();
    encoder.set_instrument(&Instrument::new(60)).unwrap();
    assert_eq!(encoder.remaining_frames().get(), without - 28);

    let resume = |frames: usize| Encoder::<i8>::resume(mono, Frame::new(frames as u64)).unwrap();
    let mut encoder = resume(without - 27);
    let error = encoder.set_instrument(&Instrument::new(60));
    assert_eq!(error, Err(MetadataError::TooLong));
    assert_eq!(encoder.remaining_frames().get(), 27);
    let mut encoder = resume(without - 28);
    encoder.set_instrument(&Instrument::new(60)).unwrap();
    let result = encoder.encode(Interleaved::mono(&[0]), &mut Vec::new());
    assert!(matches!(result, Err(EncodeError::TooLong { .. })));
}

#[cfg(feature = "std")]
#[test]
fn writer() {
    let file = std::io::Cursor::new(Vec::new());
    let mut writer = tutti_aiff::Writer::<_, i8>::new(file, spec(ChannelMap::MONO)).unwrap();
    writer.set_instrument(&full_instrument()).unwrap();
    writer.set_markers(&full_markers()).unwrap();
    writer.encode(Interleaved::mono(&[1, 2, 3])).unwrap();
    let expected = encode_with(|encoder| {
        encoder.set_instrument(&full_instrument()).unwrap();
        encoder.set_markers(&full_markers()).unwrap();
    });
    assert!(writer.finish().unwrap().into_inner() == expected);
}
