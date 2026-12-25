//! Compares the decoders with FFmpeg: `compare speed <files>` or `compare samples <files>`.
//!
//! The exit code is 1 if a file differs or cannot be decoded, or if nothing was compared.

use std::error::Error;
use std::process::ExitCode;

use tutti_audio_formats_benchmarks::ffmpeg::{self, thread_time};
use tutti_audio_formats_benchmarks::{DecodedFile, Decoder, decode_file};

/// The number of measurements of each decoder.
const ROUNDS: usize = 41;
/// The minimum time of a measurement in seconds, for which short files are decoded repeatedly.
const MIN_TIME: f64 = 0.02;
/// The maximum difference between floating-point samples, half a step of 16 bits.
const TOLERANCE: f64 = 1.0 / 65_536.0;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (command, paths) = match arguments.split_first() {
        Some((command, paths)) if !paths.is_empty() => (command.as_str(), paths),
        _ => ("", &[][..]),
    };
    let compare: fn(&[u8]) -> CompareResult = match command {
        "speed" => {
            println!("FFmpeg {}, {ROUNDS} measurements each", ffmpeg::version());
            println!("milliseconds of processor time: opening + decoding");
            compare_speed
        }
        "samples" => {
            println!("FFmpeg {}", ffmpeg::version());
            compare_samples
        }
        _ => {
            eprintln!("usage: compare speed|samples <files>");
            return ExitCode::FAILURE;
        }
    };
    let (mut same, mut different, mut skipped) = (0, 0, 0);
    for path in paths {
        let result = std::fs::read(path)
            .map_err(Into::into)
            .and_then(|file| compare(&file));
        match result {
            Ok(Outcome::Same(text)) => {
                same += 1;
                println!("ok        {path}: {text}");
            }
            Ok(Outcome::Different(text)) => {
                different += 1;
                println!("DIFFERENT {path}: {text}");
            }
            Ok(Outcome::Skipped(reason)) => {
                skipped += 1;
                println!("skipped   {path}: {reason}");
            }
            Err(error) => {
                different += 1;
                println!("DIFFERENT {path}: {error}");
            }
        }
    }
    println!("{same} ok, {different} different, {skipped} skipped");
    ExitCode::from(u8::from(different > 0 || same == 0))
}

type CompareResult = Result<Outcome, Box<dyn Error>>;

enum Outcome {
    Same(String),
    Different(String),
    /// FFmpeg cannot decode the file, so there is nothing to compare with.
    Skipped(&'static str),
}

const NOT_OPENED: Outcome = Outcome::Skipped("FFmpeg cannot open the file");

/// Compares the time to decode `file`, without opening it.
///
/// Both decoders take turns, so that a change of the processor's speed affects both. The ratio of
/// each pair is less affected by other programs than the times are. This decoder is also compared
/// with itself: that ratio shows how far a result can be from the truth.
fn compare_speed(file: &[u8]) -> CompareResult {
    let Some(reference) = ffmpeg::Decoder::new(file) else {
        return Ok(NOT_OPENED);
    };
    let frames = Decoder::new(file)?.count_frames()?;
    let codec_name = reference.codec_name();
    let reference_frames = reference.count_frames();
    // The numbers of short Vorbis files differ slightly.
    if frames.abs_diff(reference_frames) > frames / 1000 {
        let text = format!("{frames} frames, but {reference_frames} with FFmpeg");
        return Ok(Outcome::Different(text));
    }

    let own_time = |repetitions| {
        measure(repetitions, || {
            let mut decoder = Decoder::new(file).expect("the file was opened before");
            move || {
                decoder.count_frames().expect("the file is valid");
            }
        })
    };
    let reference_time = |repetitions| {
        measure(repetitions, || {
            let decoder = ffmpeg::Decoder::new(file).expect("the file was opened before");
            move || {
                decoder.count_frames();
            }
        })
    };
    let (_, first) = own_time(1);
    let repetitions = (MIN_TIME / first).ceil().max(1.0) as usize;

    let mut own = Vec::new();
    let mut reference = Vec::new();
    let mut ratios = Vec::new();
    let mut control = Vec::new();
    for round in 0..ROUNDS {
        // The one that runs first changes, because it finds different data in the caches.
        let (a, b, c) = if round % 2 == 0 {
            let a = own_time(repetitions);
            let b = reference_time(repetitions);
            (a, b, own_time(repetitions))
        } else {
            let c = own_time(repetitions);
            let b = reference_time(repetitions);
            (own_time(repetitions), b, c)
        };
        ratios.push(a.1 / b.1);
        control.push(a.1 / c.1);
        own.push(a);
        reference.push(b);
    }
    let [own, reference] = [own, reference].map(|times| {
        let (opening, decoding): (Vec<_>, Vec<_>) = times.into_iter().unzip();
        let [opening, decoding] = [opening, decoding].map(|times| Median::new(times).value * 1e3);
        format!("{opening:.2} + {decoding:.2}")
    });
    let (ratio, control) = (Median::new(ratios), Median::new(control));
    let is_reliable = control.low >= 0.98 && control.high <= 1.02 && ratio.high - ratio.low < 0.05;
    Ok(Outcome::Same(format!(
        "{own}, {codec_name} {reference}; decoding takes {ratio} of its time (control {control}){}",
        if is_reliable {
            ""
        } else {
            " NOT RELIABLE, the computer is busy"
        }
    )))
}

/// Returns the average times in seconds to create a function with `open` and to run it.
fn measure<F: FnOnce()>(repetitions: usize, open: impl Fn() -> F) -> (f64, f64) {
    let (mut opening, mut decoding) = (0.0, 0.0);
    for _ in 0..repetitions {
        let start = thread_time();
        let decode = open();
        let opened = thread_time();
        decode();
        opening += opened - start;
        decoding += thread_time() - opened;
    }
    (opening / repetitions as f64, decoding / repetitions as f64)
}

/// A median and its confidence interval of 95%, which needs no assumption about the distribution.
struct Median {
    low: f64,
    value: f64,
    high: f64,
}

impl Median {
    fn new(mut values: Vec<f64>) -> Self {
        values.sort_by(f64::total_cmp);
        let half = values.len() as f64 / 2.0;
        let distance = 0.98 * (values.len() as f64).sqrt();
        let last = values.len() - 1;
        Self {
            low: values[(half - distance).floor().max(0.0) as usize],
            value: values[values.len() / 2],
            high: values[((half + distance).ceil() as usize).min(last)],
        }
    }
}

impl std::fmt::Display for Median {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { low, value, high } = self;
        write!(formatter, "{value:.3} [{low:.3}, {high:.3}]")
    }
}

/// Compares the samples of `file`. Integers have to be equal.
fn compare_samples(file: &[u8]) -> CompareResult {
    let Some(reference) = ffmpeg::Decoder::new(file) else {
        return Ok(NOT_OPENED);
    };
    let DecodedFile {
        spec,
        samples: own,
        error,
    } = decode_file(file)?;
    let channel_count = spec.channels.channels().count();
    if reference.channel_count() != channel_count {
        let text = format!(
            "{channel_count} channels, but {} with FFmpeg",
            reference.channel_count()
        );
        return Ok(Outcome::Different(text));
    }
    if f64::from(reference.sample_rate()) != spec.sample_rate.get() {
        let text = format!(
            "{:?}, but {} Hz with FFmpeg",
            spec.sample_rate,
            reference.sample_rate()
        );
        return Ok(Outcome::Different(text));
    }
    let codec_name = reference.codec_name();
    if codec_name == "vorbis" && channel_count > 2 {
        return Ok(Outcome::Skipped(
            "FFmpeg changes the order of more than two Vorbis channels",
        ));
    }
    if codec_name == "adpcm_ima_wav" && ffmpeg::version().starts_with("8.0") {
        return Ok(Outcome::Skipped(
            "FFmpeg 8.0 rounds IMA ADPCM differently than the specification",
        ));
    }
    let (reference, reference_errors) = reference.samples();
    let difference = own
        .iter()
        .zip(&reference)
        .map(|(own, reference)| (own - reference).abs())
        // Unlike `f64::max`, this keeps NaN.
        .fold(
            0.0,
            |max: f64, difference| {
                if difference <= max { max } else { difference }
            },
        );
    let is_lossy = matches!(
        codec_name.as_str(),
        "mp1float" | "mp2float" | "mp3float" | "mp3" | "vorbis"
    );
    let tolerance = if is_lossy { TOLERANCE } else { 0.0 };
    let frames = own.len() / channel_count;
    let reference_frames = reference.len() / channel_count;
    let mut text = format!("{frames} frames, maximum difference {difference:.1e}");
    if frames != reference_frames {
        text += &format!(", {reference_frames} frames with FFmpeg");
    }
    if let Some(error) = &error {
        text += &format!(", error: {error}");
    }
    if reference_errors > 0 {
        text += &format!(", {reference_errors} errors with FFmpeg");
    }
    let is_same = difference <= tolerance && frames == reference_frames && error.is_none();
    Ok(if is_same {
        Outcome::Same(text)
    } else {
        Outcome::Different(text)
    })
}
