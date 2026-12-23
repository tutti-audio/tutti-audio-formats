//! `hound` reads what the crate writes, and the crate reads what `hound` writes.

use std::io::Cursor;

use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use tutti_buffers::{ChannelCount, ChannelMap, I24};
use tutti_wav::{WavSample, decode, encode};

use crate::{audio, discrete, ramp, spec};

/// `samples` as `hound` has them: integers sign-extended to an `i32`.
trait AsHound: WavSample {
    type Value: hound::Sample + PartialEq + std::fmt::Debug;
    fn as_hound(self) -> Self::Value;
}

macro_rules! as_hound {
    ($($t:ty => $value:ty, $f:expr;)*) => {
        $(impl AsHound for $t {
            type Value = $value;
            fn as_hound(self) -> $value {
                $f(self)
            }
        })*
    };
}

as_hound! {
    u8 => i32, |s| i32::from(s) - 128;
    i16 => i32, i32::from;
    I24 => i32, I24::get;
    i32 => i32, |s| s;
    f32 => f32, |s| s;
}

fn agree<S: AsHound>() {
    for channels in [1, 2, 3, 6] {
        let map = match channels {
            1 => ChannelMap::MONO,
            2 => ChannelMap::STEREO,
            n => discrete(n),
        };
        let samples = ramp::<S>(ChannelCount::from(channels), 11);
        let want: Vec<S::Value> = samples.iter().map(|s| s.as_hound()).collect();

        let file = encode(&audio::<S>(spec(map), 11)).unwrap();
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
        assert_eq!(read.spec().rate, spec(map).rate);
        let mut got = samples.clone();
        got.fill(S::SILENCE);
        let read = read.into_audio_buf::<S>();
        read.as_planes().interleave_into(&mut got).unwrap();
        assert_eq!(got, samples);
    }
}

#[test]
fn an_independent_implementation_agrees_in_both_directions() {
    agree::<u8>();
    agree::<i16>();
    agree::<I24>();
    agree::<i32>();
    agree::<f32>();
}
