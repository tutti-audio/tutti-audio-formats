//! A signal that resembles music.

use std::f64::consts::TAU;

const SAMPLE_RATE: f64 = 44_100.0;
/// The length of a beat in seconds.
const BEAT: f64 = 0.5;

/// Returns `frames` interleaved stereo frames at 44.1 kHz, which are the same on every computer.
///
/// Chords whose harmonics fade, a bass and noise on every half beat contain what an encoder treats
/// differently: tones, sudden starts, and a different signal in each channel.
#[must_use]
pub fn music(frames: usize) -> Vec<i16> {
    /// The frequencies of a chord for each bar, in Hz.
    const CHORDS: [[f64; 3]; 4] = [
        [220.0, 261.626, 329.628],
        [174.614, 220.0, 261.626],
        [130.813, 164.814, 195.998],
        [195.998, 246.942, 293.665],
    ];
    let mut noise = 1_u32;
    let mut samples = Vec::with_capacity(frames * 2);
    for frame in 0..frames {
        let time = frame as f64 / SAMPLE_RATE;
        let beat = time / BEAT;
        let chord = CHORDS[(beat / 4.0) as usize % CHORDS.len()];
        let since_beat = beat.fract() * BEAT;
        let since_half_beat = (beat * 2.0).fract() * BEAT / 2.0;

        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let noise = f64::from(noise.cast_signed()) / f64::from(i32::MAX);
        let noise = 0.12 * noise * (-since_half_beat * 60.0).exp();
        let bass = 0.25 * (TAU * chord[0] / 2.0 * time).sin() * (-since_beat * 3.0).exp();
        let mut channels = [bass + noise, bass - 0.5 * noise];
        for (index, frequency) in chord.into_iter().enumerate() {
            let position = (index as f64 + 1.0) / 4.0;
            let tone: f64 = (1..=12)
                .map(|harmonic| {
                    let harmonic = f64::from(harmonic);
                    let fade = (-since_beat * (1.0 + harmonic)).exp();
                    (TAU * frequency * harmonic * time).sin() * fade / harmonic
                })
                .sum();
            channels[0] += 0.15 * tone * (1.0 - position);
            channels[1] += 0.15 * tone * position;
        }
        samples.extend(channels.map(|sample| (sample.clamp(-1.0, 1.0) * 32_767.0).round() as i16));
    }
    samples
}
