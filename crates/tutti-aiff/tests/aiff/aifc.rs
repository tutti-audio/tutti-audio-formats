//! Compatibility tests with the `aifc` crate, in both directions.

use std::io::Cursor;

use ::aifc::{
    AifcReadInfo, AifcReader, AifcWriteInfo, AifcWriter, FileFormat, Sample, SampleFormat,
};
use tutti_aiff::{AiffSample, decode, encode};
use tutti_buffers::{AnyAudioBuf, AudioBuf, ChannelCount, ChannelMap, I24};

use crate::{discrete, spec, test_audio, test_samples};

/// Conversion to the samples of `aifc`.
trait AifcSample: AiffSample {
    const AIFC_FORMAT: SampleFormat;
    fn from_aifc(sample: Sample) -> Self;
    fn write(writer: &mut AifcWriter<&mut Cursor<Vec<u8>>>, samples: &[Self]);
}

macro_rules! impl_aifc_sample {
    ($($sample:ty, $format:ident, $write:ident;)*) => {
        $(impl AifcSample for $sample {
            const AIFC_FORMAT: SampleFormat = SampleFormat::$format;
            fn from_aifc(sample: Sample) -> Self {
                match sample {
                    Sample::$format(sample) => sample,
                    other => panic!("{other:?}"),
                }
            }
            fn write(writer: &mut AifcWriter<&mut Cursor<Vec<u8>>>, samples: &[Self]) {
                writer.$write(samples).unwrap();
            }
        })*
    };
}

impl_aifc_sample! {
    i8, I8, write_samples_i8;
    i16, I16, write_samples_i16;
    i32, I32, write_samples_i32;
    f32, F32, write_samples_f32;
    f64, F64, write_samples_f64;
}

impl AifcSample for I24 {
    const AIFC_FORMAT: SampleFormat = SampleFormat::I24;
    fn from_aifc(sample: Sample) -> Self {
        match sample {
            Sample::I24(sample) => I24::new(sample).unwrap(),
            other => panic!("{other:?}"),
        }
    }
    fn write(writer: &mut AifcWriter<&mut Cursor<Vec<u8>>>, samples: &[Self]) {
        let samples: Vec<i32> = samples.iter().map(|sample| sample.get()).collect();
        writer.write_samples_i24(&samples).unwrap();
    }
}

fn check_compatibility<S: AifcSample>()
where
    AnyAudioBuf: From<AudioBuf<S>>,
{
    for (channel_count, channel_map) in [
        (1, ChannelMap::MONO),
        (2, ChannelMap::STEREO),
        (5, discrete(5)),
    ] {
        let samples = test_samples::<S>(ChannelCount::from(channel_count), 11);
        let audio = test_audio::<S>(spec(channel_map), 11);

        let mut reader = AifcReader::new(Cursor::new(encode(&audio).unwrap())).unwrap();
        let info: AifcReadInfo = reader.info();
        assert_eq!(info.channels, channel_count as i16);
        assert_eq!(info.sample_rate, 48_000.0);
        assert_eq!(info.sample_format, S::AIFC_FORMAT);
        assert_eq!(info.comm_num_sample_frames, 11);
        let decoded: Vec<S> = reader
            .samples()
            .unwrap()
            .map(|sample| S::from_aifc(sample.unwrap()))
            .collect();
        assert_eq!(decoded, samples);

        let mut file = Cursor::new(Vec::new());
        let info = AifcWriteInfo {
            file_format: FileFormat::Aifc,
            channels: channel_count as i16,
            sample_rate: 48_000.0,
            sample_format: S::AIFC_FORMAT,
        };
        let mut writer = AifcWriter::new(&mut file, &info).unwrap();
        S::write(&mut writer, &samples);
        writer.finalize().unwrap();
        assert_eq!(decode(file.get_ref()).unwrap(), AnyAudioBuf::from(audio));
    }
}

#[test]
fn aifc_compatibility() {
    check_compatibility::<i8>();
    check_compatibility::<i16>();
    check_compatibility::<I24>();
    check_compatibility::<i32>();
    check_compatibility::<f32>();
    check_compatibility::<f64>();
}
