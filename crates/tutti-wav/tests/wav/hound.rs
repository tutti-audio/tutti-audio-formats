//! Compatibility tests with the `hound` crate, in both directions.

use std::io::Cursor;

use ::hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use tutti_buffers::{ChannelCount, ChannelMap, I24};
use tutti_wav::{WavSample, decode, encode};

use crate::{discrete, spec, test_audio, test_samples};

/// Conversion to the sample types of `hound`, which reads every integer format as `i32`.
trait HoundSample: WavSample {
    type Value: ::hound::Sample + PartialEq + std::fmt::Debug;
    fn to_hound(self) -> Self::Value;
}

macro_rules! to_hound {
    ($($t:ty => $value:ty, $f:expr;)*) => {
        $(impl HoundSample for $t {
            type Value = $value;
            fn to_hound(self) -> $value {
                $f(self)
            }
        })*
    };
}

to_hound! {
    u8 => i32, |s| i32::from(s) - 128;
    i16 => i32, i32::from;
    I24 => i32, I24::get;
    i32 => i32, |s| s;
    f32 => f32, |s| s;
}

fn check_compatibility<S: HoundSample>() {
    for channels in [1, 2, 3, 6] {
        let map = match channels {
            1 => ChannelMap::MONO,
            2 => ChannelMap::STEREO,
            n => discrete(n),
        };
        let samples = test_samples::<S>(ChannelCount::from(channels), 11);
        let want: Vec<S::Value> = samples.iter().map(|s| s.to_hound()).collect();

        let file = encode(&test_audio::<S>(spec(map), 11)).unwrap();
        let mut reader = WavReader::new(Cursor::new(file)).unwrap();
        let hound_spec = WavSpec {
            channels,
            sample_rate: 48_000,
            bits_per_sample: S::BITS as u16,
            sample_format: if S::IS_FLOAT {
                SampleFormat::Float
            } else {
                SampleFormat::Int
            },
        };
        assert_eq!(reader.spec(), hound_spec);
        let got: Vec<S::Value> = reader.samples().map(Result::unwrap).collect();
        assert_eq!(got, want);

        let mut file = Cursor::new(Vec::new());
        let mut writer = WavWriter::new(&mut file, hound_spec).unwrap();
        for sample in want {
            writer.write_sample(sample).unwrap();
        }
        writer.finalize().unwrap();
        let read = decode(file.get_ref()).unwrap();
        assert_eq!(read.format(), S::FORMAT);
        assert_eq!(read.spec().sample_rate, spec(map).sample_rate);
        let mut got = samples.clone();
        got.fill(S::SILENCE);
        let read = read.into_audio_buf::<S>();
        read.as_planes().interleave_into(&mut got).unwrap();
        assert_eq!(got, samples);
    }
}

#[test]
fn hound_compatibility() {
    check_compatibility::<u8>();
    check_compatibility::<i16>();
    check_compatibility::<I24>();
    check_compatibility::<i32>();
    check_compatibility::<f32>();
}
