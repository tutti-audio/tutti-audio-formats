//! Encoding and decoding in memory.

use std::cell::RefCell;
use std::io::Cursor;
use std::ops::Range;

use tutti_buffers::{
    AnyAudioBuf, AudioBuf, ChannelCount, ChannelMap, I24, Interleaved, InterleavedMut, Origin,
    PlanesBuf, Sample, SignalSpec,
};
use tutti_units::{Frame, SampleRate};

use crate::random::Random;

/// Returns samples with the bits of `bytes`.
fn samples_from_bytes<S: Sample>(bytes: &[u8]) -> Vec<S> {
    let len = S::SILENCE.to_le_bytes().as_ref().len();
    let chunks = bytes.chunks_exact(len);
    chunks
        .map(|chunk| S::from_le_bytes(chunk.try_into().expect("the size is correct")))
        .collect()
}

/// Returns the bits of `samples`, which differ between NaN values.
fn bytes_from_samples<S: Sample>(samples: &[S]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(size_of_val(samples));
    for sample in samples {
        bytes.extend_from_slice(sample.to_le_bytes().as_ref());
    }
    bytes
}

/// The properties of a signal, which are at the start of an input.
struct Input<'a> {
    /// The index of the sample format.
    format: u8,
    spec: SignalSpec,
    /// The size of the blocks in frames.
    block_len: usize,
    samples: &'a [u8],
}

impl<'a> Input<'a> {
    fn parse(input: &'a [u8]) -> Option<Self> {
        let (&[format, channels, layout, rate_0, rate_1, rate_2, block_len], samples) =
            input.split_first_chunk()?;
        let count = ChannelCount::from(u16::from(channels % 20));
        let channels = if layout % 2 == 0 {
            ChannelMap::default_for(count)
        } else {
            ChannelMap::Discrete(count)
        };
        let rate = SampleRate::from_hz(u32::from_le_bytes([rate_0, rate_1, rate_2, 0]))?;
        Some(Self {
            format,
            spec: SignalSpec::new(channels, rate),
            block_len: 1 + usize::from(block_len) * 40,
            samples,
        })
    }
}

/// Creates a module with the checks of a format that is encoded.
macro_rules! format_checks {
    ($module:ident, $crate_name:ident, $sample:ident, [$($format:ty),*]) => {
        pub mod $module {
            use $crate_name::{$sample, Encoder, Writer, decode, encode};
            use super::*;

            /// Checks that encoding the signal in `input` returns an error or keeps it.
            pub fn check_round_trip(input: &[u8]) {
                let Some(input) = Input::parse(input) else {
                    return;
                };
                let checks = [$(check_samples::<$format>),*];
                checks[usize::from(input.format) % checks.len()](&input);
            }

            fn check_samples<S: $sample>(input: &Input<'_>)
            where
                AudioBuf<S>: TryFrom<AnyAudioBuf>,
            {
                let channel_count = input.spec.channels.channels();
                let Ok(mut encoder) = Encoder::<S>::new(input.spec) else {
                    return;
                };
                let samples = samples_from_bytes::<S>(input.samples);
                let len = samples.len() - samples.len() % channel_count.count();
                let samples = &samples[..len];

                let mut file = encoder.header().as_bytes().to_vec();
                for block in samples.chunks(input.block_len * channel_count.count()) {
                    let block = Interleaved::new(block, channel_count).unwrap();
                    encoder.encode(block, &mut file).unwrap();
                }
                let header = encoder.finish(&mut file);
                file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());

                let mut writer = Writer::<_, S>::new(Cursor::new(Vec::new()), input.spec).unwrap();
                for block in samples.chunks(input.block_len * channel_count.count()) {
                    let block = Interleaved::new(block, channel_count).unwrap();
                    writer.encode(block).unwrap();
                }
                let written = writer.finish().unwrap().into_inner();
                assert!(written == file, "the writer changes the file");

                let decoded = decode(&file).expect("the file is valid");
                assert_eq!(decoded.format(), S::FORMAT);
                assert_eq!(decoded.spec(), input.spec);
                let Ok(decoded) = AudioBuf::<S>::try_from(decoded) else {
                    unreachable!("the format is the same");
                };
                let mut interleaved = vec![S::SILENCE; samples.len()];
                assert_eq!(decoded.frames().get(), len / channel_count.count());
                decoded.as_planes().interleave_into(&mut interleaved).unwrap();
                assert!(bytes_from_samples(&interleaved) == bytes_from_samples(samples));
                assert!(encode(&decoded).unwrap() == file, "the blocks change the file");
            }
        }
    };
}

/// Checks that parts of a file have the same samples as the whole.
fn check_parts<S: Sample>(
    audio: &AudioBuf<S>,
    mut random: Random,
    decode: impl Fn(Range<Frame>, InterleavedMut<'_, S>),
) {
    let channel_count = audio.channels();
    let mut whole = vec![S::SILENCE; audio.frames().get() * channel_count.count()];
    audio.as_planes().interleave_into(&mut whole).unwrap();
    for _ in 0..4 {
        let start = random.below(audio.frames().get() as u64 + 1);
        let end = start + random.below(audio.frames().get() as u64 - start + 1);
        let range = start as usize * channel_count.count()..end as usize * channel_count.count();
        let mut part = vec![S::SILENCE; range.len()];
        let block = InterleavedMut::new(&mut part, channel_count).unwrap();
        decode(Frame::new(start)..Frame::new(end), block);
        assert!(bytes_from_samples(&part) == bytes_from_samples(&whole[range]));
    }
}

/// Creates a function that encodes the metadata of a file, and checks that parsing it again returns
/// the same.
macro_rules! metadata_check {
    ($name:ident, $crate_name:ident, $format:ty, [$($kind:ident, $set:ident, |$value:ident| $argument:expr);*]) => {
        fn $name(file: &[u8]) {
            use $crate_name::*;
            let spec = SignalSpec::new(ChannelMap::MONO, SampleRate::HZ_48000);
            let encode = |set: &dyn Fn(&mut Encoder<$format>) -> bool| {
                let mut encoder = Encoder::new(spec).unwrap();
                let mut encoded = encoder.header().as_bytes().to_vec();
                encoder.encode(Interleaved::mono(&[1]), &mut encoded).unwrap();
                let is_valid = set(&mut encoder);
                let header = encoder.finish(&mut encoded);
                encoded[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
                is_valid.then_some(encoded)
            };
            $(if let Ok(Some(mut $value)) = $kind::parse(file) {
                if let Some(encoded) = encode(&|encoder| encoder.$set($argument).is_ok()) {
                    $value.faults.clear();
                    let again = $kind::parse(&encoded).unwrap().unwrap_or_else(|| {
                        // A file without markers or texts has no chunk for them.
                        let mut empty = $value.clone();
                        empty.faults.clear();
                        let empty_text = format!("{empty:?}");
                        assert!(["markers: []", "texts: []"].iter().any(|list| empty_text.contains(list)));
                        empty
                    });
                    assert_eq!(again, $value);
                }
            })*
        }
    };
}

metadata_check!(check_wav_metadata, tutti_wav, u8, [
    Instrument, set_instrument, |instrument| &instrument;
    Markers, set_markers, |markers| &markers.markers;
    BroadcastExtension, set_broadcast_extension, |extension| &extension;
    Info, set_info, |info| &info.texts
]);
metadata_check!(check_aiff_metadata, tutti_aiff, i8, [
    Instrument, set_instrument, |instrument| &instrument;
    Markers, set_markers, |markers| &markers.markers;
    TextChunks, set_text_chunks, |texts| &texts
]);

/// Checks the metadata and the samples of a file.
pub fn check_aiff_file(file: &[u8]) {
    check_aiff_chunks(file);
    check_aiff_metadata(file);
    check_aiff_samples(file);
}

/// Creates a function that checks a file whose frames can be decoded in any order.
macro_rules! file_check {
    ($name:ident, $crate_name:ident, $loops:expr, [$($variant:ident),*]) => {
        /// Checks the parts of `file` and encodes its samples again, if it can be decoded.
        pub fn $name(file: &[u8]) {
            if let Ok(Some(instrument)) = $crate_name::Instrument::parse(file) {
                assert!(instrument.base_note.is_none_or(|note| note <= 127));
                for each in $loops(instrument) {
                    assert!(each.frames.start < each.frames.end);
                }
            }
            if let Ok(Some(markers)) = $crate_name::Markers::parse(file) {
                let texts = markers.markers.iter().map(|each| each.name.len() + each.comment.len());
                assert!(texts.sum::<usize>() <= file.len(), "a text is copied several times");
            }
            let reader = $crate_name::Reader::new(Cursor::new(file));
            match (&reader, $crate_name::Header::parse(file)) {
                (Ok(reader), Ok(header)) => assert_eq!(*reader.header(), header),
                (
                    Err($crate_name::ReadError::Decode($crate_name::DecodeError::Header(error))),
                    Err(expected),
                ) => assert_eq!(*error, expected),
                (reader, header) => panic!("{reader:?} is not {header:?}"),
            }
            let Ok(audio) = $crate_name::decode(file) else {
                return;
            };
            let reader = RefCell::new(reader.unwrap());
            let header = *reader.borrow().header();
            assert_eq!(reader.borrow().frames(), Some(header.frames()));
            assert_eq!(audio.spec(), header.spec());
            match &audio {
                $(AnyAudioBuf::$variant(audio) => {
                    let decoder = header.decoder().unwrap();
                    check_parts(audio, Random::new(file), |frames, block| {
                        let range = decoder.byte_range(frames.clone());
                        let bytes = &file[range.start as usize..range.end as usize];
                        decoder.decode(frames.start, bytes, block).unwrap();
                    });
                    check_parts(audio, Random::new(file), |frames, block| {
                        let mut reader = reader.borrow_mut();
                        reader.seek(frames.start).unwrap();
                        let len = block.frames();
                        assert_eq!(reader.decode(block).unwrap(), len);
                        assert_eq!(reader.position(), frames.end);
                    });
                    // Some files have properties that the encoder does not write.
                    if let Ok(encoded) = $crate_name::encode(audio) {
                        let again = $crate_name::decode(&encoded).unwrap();
                        assert_eq!(again.spec(), audio.spec());
                        let AnyAudioBuf::$variant(again) = again else {
                            panic!("the sample format is different");
                        };
                        assert!($crate_name::encode(&again).unwrap() == encoded);
                    }
                })*
                _ => unreachable!("the format does not have these samples"),
            }
        }
    };
}

/// Checks the parts of `file` and encodes its samples again, if it can be decoded.
pub fn check_wav_file(file: &[u8]) {
    check_wav_chunks(file);
    if let Ok(Some(extension)) = tutti_wav::BroadcastExtension::parse(file) {
        assert!(
            extension
                .date
                .is_none_or(|date| date.year <= 9999 && date.day <= 31)
        );
    }
    check_wav_metadata(file);
    check_wav_samples(file);
    check_wav_segments(file);
}

/// Checks that all parts of `file` are in it and can be decoded.
fn check_wav_segments(file: &[u8]) {
    let header = tutti_wav::Header::parse(file);
    let Ok(segments) = tutti_wav::segments(file) else {
        assert!(header.is_err());
        return;
    };
    if let Ok(header) = header {
        let mut segments = segments.clone();
        if let Some(Ok(segment)) = segments.next() {
            assert_eq!(segment, tutti_wav::Segment::Samples(header));
        }
        assert_eq!(segments.next(), None);
    } else {
        assert_eq!(header, Err(tutti_wav::HeaderError::WaveList));
    }
    let mut end = 0;
    let mut has_error = false;
    for segment in segments {
        // Only the last item can be an error. It can come after an empty part at the end of a file
        // that was cut off.
        assert!(!has_error);
        let Ok(segment) = segment else {
            has_error = true;
            continue;
        };
        if let tutti_wav::Segment::Samples(header) = segment {
            let last = Frame::new(header.frames().get().saturating_sub(1));
            macro_rules! decode_last {
                ($($sample:ty),*) => {$(
                    if let Ok(decoder) = header.decoder::<$sample>() {
                        let range = decoder.byte_range(Frame::ZERO..header.frames());
                        assert!(end < range.start && range.end <= file.len() as u64);
                        end = range.end;
                        let range = decoder.byte_range(last..header.frames());
                        let bytes = &file[range.start as usize..range.end as usize];
                        let channels = header.spec().channels.channels();
                        let len = if bytes.is_empty() { 0 } else { channels.count() };
                        let mut samples = vec![<$sample>::default(); len];
                        let block = InterleavedMut::new(&mut samples, channels).unwrap();
                        let result = decoder.decode(last, bytes, block);
                        let is_damaged =
                            matches!(result, Err(tutti_wav::DecodeError::InvalidBlock { .. }));
                        assert!(result.is_ok() || is_damaged, "{result:?}");
                    }
                )*};
            }
            decode_last!(u8, i16, I24, i32, f32, f64);
        }
    }
}

file_check!(
    check_wav_samples,
    tutti_wav,
    |instrument: tutti_wav::Instrument| instrument.loops,
    [U8, I16, I24, I32, F32, F64]
);
file_check!(
    check_aiff_samples,
    tutti_aiff,
    |instrument: tutti_aiff::Instrument| {
        let loops = [instrument.sustain_loop, instrument.release_loop];
        loops.into_iter().flatten()
    },
    [I8, I16, I24, I32, F32, F64]
);

format_checks!(wav, tutti_wav, WavSample, [u8, i16, I24, i32, f32, f64]);
format_checks!(aiff, tutti_aiff, AiffSample, [i8, i16, I24, i32, f32, f64]);
format_checks!(flac, tutti_flac, FlacSample, [i8, i16, I24, i32]);

/// Creates audio with attacks and opposite channels from the bytes of an input.
fn float_audio(input: &Input<'_>, spec: SignalSpec) -> Option<AudioBuf<f32>> {
    let &Input {
        format,
        block_len,
        samples,
        ..
    } = input;
    let channel_count = spec.channels.channels();
    // Few inputs of random bits are valid samples, so most are created from integers.
    let part: Vec<f32> = if format.is_multiple_of(4) {
        samples_from_bytes(samples)
    } else {
        samples_from_bytes::<i16>(samples)
            .into_iter()
            .map(|sample| f32::from(sample) / 32.0 * f32::from(format / 4) / 63.0)
            .collect()
    };
    // The parts have different levels, so that there are attacks.
    let mut samples: Vec<f32> = Vec::new();
    for index in 0..1 + block_len / 40 % 8 {
        let level = [1.0, 0.001, 0.0, 0.3][(index + usize::from(format)) % 4];
        samples.extend(part.iter().map(|sample| sample * level));
    }
    let frames = samples
        .len()
        .checked_div(channel_count.count())
        .unwrap_or(0);
    samples.truncate(frames * channel_count.count());
    // Opposite channels have the largest differences.
    if channel_count == ChannelCount::STEREO && format.is_multiple_of(3) {
        for frame in samples.as_chunks_mut::<2>().0 {
            frame[1] = -frame[0];
        }
    }
    let planes = PlanesBuf::from_interleaved(Interleaved::new(&samples, channel_count).ok()?);
    AudioBuf::from_parts(planes, spec, Origin::Stated).ok()
}

/// Checks that the errors of each channel are at most `factor` times as loud as the signal.
fn check_errors(audio: &AudioBuf<f32>, decoded: &AudioBuf<f32>, factor: f64) {
    assert_eq!(decoded.spec(), audio.spec());
    assert_eq!(decoded.frames(), audio.frames());
    for channel in 0..audio.channels().count() {
        let (audio, decoded) = (audio.as_planes(), decoded.as_planes());
        let (mut signal, mut noise) = (0.0, 0.0);
        for (sample, decoded) in audio.plane(channel).iter().zip(decoded.plane(channel)) {
            signal += f64::from(*sample).powi(2);
            noise += (f64::from(*sample) - f64::from(*decoded)).powi(2);
        }
        assert!(noise <= factor * signal + 1e-6, "{noise} for {signal}");
    }
}

/// Encodes any signal as a Vorbis file, and checks the decoded one.
pub fn check_vorbis_round_trip(input: &[u8]) {
    let Some(input) = Input::parse(input) else {
        return;
    };
    let (spec, block_len) = (input.spec, input.block_len);
    let channel_count = spec.channels.channels();
    let Some(audio) = float_audio(&input, spec) else {
        return;
    };
    let mut samples = vec![0.0_f32; audio.frames().get() * channel_count.count()];
    audio.as_planes().interleave_into(&mut samples).unwrap();
    let quality = tutti_vorbis::Quality::new((block_len / 40) as f32 / 255.0).unwrap();
    let is_valid = samples.iter().all(|sample| sample.abs() <= 1024.0);
    let file = match tutti_vorbis::encode(&audio, quality) {
        Ok(file) => file,
        Err(tutti_vorbis::EncodeError::InvalidSample) => {
            assert!(!is_valid);
            return;
        }
        Err(tutti_vorbis::EncodeError::Spec(tutti_vorbis::SpecError::UnsupportedChannelMap)) => {
            return;
        }
        Err(error) => panic!("{error}"),
    };
    assert!(is_valid);
    // The size of the blocks does not change the file.
    let mut encoder = tutti_vorbis::Encoder::new(spec, quality).unwrap();
    let mut other_file = Vec::new();
    for block in samples.chunks((block_len + 1) * channel_count.count()) {
        let block = Interleaved::new(block, channel_count).unwrap();
        encoder.encode(block, &mut other_file).unwrap();
    }
    encoder.finish(&mut other_file);
    assert!(other_file == file);
    // The file with only silence has as much noise as the signal. The samples outside of the buffer
    // mirror the ones in it, so that a block has up to four times their energy.
    check_errors(&audio, &tutti_vorbis::decode(&file).unwrap(), 4.0);
}

/// Encodes any signal as an MP3 file, and checks the decoded one.
pub fn check_mp3_round_trip(input: &[u8]) {
    use tutti_mp3::{BitRate, EncodeError, EncoderOptions, Quality};
    let Some(input) = Input::parse(input) else {
        return;
    };
    const RATES: [u32; 9] = [
        8000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000,
    ];
    const BIT_RATES: [u32; 18] = [
        8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 192, 224, 256, 320,
    ];
    // Few inputs have a valid sample rate, so it is chosen with the number.
    let number = input.spec.sample_rate.get() as usize;
    let spec = SignalSpec::new(
        if number.is_multiple_of(2) {
            ChannelMap::MONO
        } else {
            ChannelMap::STEREO
        },
        SampleRate::from_hz(RATES[number / 2 % 9]).unwrap(),
    );
    let mut options = EncoderOptions::new();
    let choice = number / 18 % 32;
    let quality = Quality::new((choice.max(18) - 18) as f32 / 13.0).unwrap();
    options.bit_rate(match BIT_RATES.get(choice) {
        Some(bit_rate) => BitRate::Constant(bit_rate * 1000),
        None => BitRate::Variable(quality),
    });
    let Ok(mut encoder) = options.encoder(spec) else {
        return;
    };
    let Some(audio) = float_audio(&input, spec) else {
        return;
    };
    let mut samples = vec![0.0_f32; audio.frames().get() * audio.channels().count()];
    audio.as_planes().interleave_into(&mut samples).unwrap();
    let is_valid = samples.iter().all(|sample| sample.abs() <= 1024.0);
    let file = options.encode(&audio);
    if !is_valid {
        assert_eq!(file, Err(EncodeError::InvalidSample));
        return;
    }
    let file = file.unwrap();
    // The size of the blocks does not change the file.
    let mut other_file = encoder.header().as_bytes().to_vec();
    for block in samples.chunks((input.block_len + 1) * audio.channels().count()) {
        let block = Interleaved::new(block, audio.channels()).unwrap();
        encoder.encode(block, &mut other_file).unwrap();
    }
    let header = encoder.finish(&mut other_file);
    other_file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    assert!(other_file == file);
    // Blocks at the start and the end contain samples outside of the buffer, and the ones of an
    // attack are in several blocks.
    check_errors(&audio, &tutti_mp3::decode(&file).unwrap(), 4.0);
}

/// Encodes the ID3v2 tag of a file again, and checks that it has the same frames.
pub fn check_mp3_tag(file: &[u8]) {
    use tutti_mp3::{Decoder, EncoderOptions};
    let Ok(mut decoder) = Decoder::new(Cursor::new(file)) else {
        return;
    };
    let Ok(Some(tag)) = decoder.id3v2_tag() else {
        return;
    };
    let mut options = EncoderOptions::new();
    if options.id3v2_frames(&tag.frames).is_err() || tag.frames.is_empty() {
        return;
    }
    let audio = AudioBuf::from_mono(SampleRate::HZ_44100, &[0.0; 10]);
    let encoded = options.encode(&audio).unwrap();
    let mut decoder = Decoder::new(Cursor::new(encoded)).unwrap();
    let encoded = decoder.id3v2_tag().unwrap().unwrap();
    assert_eq!((encoded.frames, encoded.faults), (tag.frames, vec![]));
}

/// Creates a function that checks that the chunks follow each other in the file, and that nothing
/// follows an error.
macro_rules! chunk_check {
    ($name:ident, $crate_name:ident) => {
        fn $name(file: &[u8]) {
            let Ok(mut chunks) = $crate_name::chunks(file) else {
                return;
            };
            let mut position = 12;
            while let Some(Ok(chunk)) = chunks.next() {
                assert_eq!(file[position..position + 4], chunk.id);
                let start = position + 8;
                let end = start + chunk.contents.len();
                assert_eq!(&file[start..end], chunk.contents);
                position = end + end % 2;
            }
            assert!(chunks.next().is_none());
        }
    };
}

chunk_check!(check_wav_chunks, tutti_wav);
chunk_check!(check_aiff_chunks, tutti_aiff);
