//! Floors, the coarse shape of a spectrum (Vorbis I specification, sections 6 and 7).

use alloc::vec;
use alloc::vec::Vec;
use core::f64::consts::PI;

use crate::bit_reader::{BitReader, EndOfPacket, bit_width};
use crate::bit_writer::BitWriter;
use crate::codebook::Codebook;
use crate::decibel_table::DECIBELS;
#[cfg(not(any(feature = "std", test)))]
use crate::float::{Float, SingleFloat};
use crate::setup::{SetupError, codebook_index};

/// The configuration of a floor.
#[derive(Debug)]
pub(crate) enum Floor {
    Filter(FilterFloor),
    Line(LineFloor),
}

/// The floor of one channel in a packet.
#[derive(Debug, Default)]
pub(crate) struct FloorValues {
    /// The coefficients of a [`FilterFloor`].
    coefficients: Vec<f32>,
    amplitude: u64,
    /// The heights of a [`LineFloor`].
    heights: Vec<i32>,
}

impl Floor {
    /// Reads a floor from the setup header, for the two sizes of a spectrum.
    pub(crate) fn read(
        bits: &mut BitReader<'_>,
        codebooks: &[Codebook],
        spectrum_lens: [usize; 2],
    ) -> Result<Self, SetupError> {
        match bits.read(16)? {
            0 => FilterFloor::read(bits, codebooks, spectrum_lens).map(Self::Filter),
            1 => LineFloor::read(bits, codebooks).map(Self::Line),
            _ => Err(SetupError::Invalid("a floor has an unknown type")),
        }
    }

    /// Reads the floor of one channel, and returns whether the channel is used.
    ///
    /// The end of the packet means that the channel is not used.
    pub(crate) fn read_values(
        &self,
        bits: &mut BitReader<'_>,
        codebooks: &[Codebook],
        values: &mut FloorValues,
    ) -> Result<bool, &'static str> {
        match self {
            Self::Filter(floor) => floor.read_values(bits, codebooks, values),
            Self::Line(floor) => Ok(floor
                .read_values(bits, codebooks, values)
                .unwrap_or_default()),
        }
    }

    /// Multiplies `spectrum`, which has the size with index `size`, by the floor.
    pub(crate) fn apply(&self, values: &mut FloorValues, size: usize, spectrum: &mut [f32]) {
        match self {
            Self::Filter(floor) => floor.apply(values, size, spectrum),
            Self::Line(floor) => floor.apply(&mut values.heights, spectrum),
        }
    }
}

/// Floor type 0: the frequency response of a filter.
#[derive(Debug)]
pub(crate) struct FilterFloor {
    order: usize,
    amplitude_bits: u32,
    amplitude_offset: f64,
    codebooks: Vec<usize>,
    /// The number of points at which the frequency response is calculated.
    point_count: usize,
    /// The point of each element of a spectrum, for both sizes.
    points: [Vec<u16>; 2],
}

impl FilterFloor {
    fn read(
        bits: &mut BitReader<'_>,
        codebooks: &[Codebook],
        spectrum_lens: [usize; 2],
    ) -> Result<Self, SetupError> {
        let order = bits.read_index(8)?;
        let rate = f64::from(bits.read(16)?);
        let point_count = bits.read_index(16)?;
        let amplitude_bits = bits.read(6)?;
        let amplitude_offset = f64::from(bits.read(8)?);
        let codebook_count = bits.read_index(4)? + 1;
        let floor_codebooks = (0..codebook_count)
            .map(|_| codebook_index(bits, codebooks))
            .collect::<Result<Vec<_>, _>>()?;
        if order == 0 || rate == 0.0 || point_count == 0 {
            return Err(SetupError::Invalid("a floor has no size"));
        }
        if !floor_codebooks
            .iter()
            .all(|&index| codebooks[index].has_vectors())
        {
            return Err(SetupError::Invalid(
                "a floor has a codebook without vectors",
            ));
        }
        let points = spectrum_lens.map(|len| {
            let scale = point_count as f64 / bark(0.5 * rate);
            (0..len)
                .map(|index| {
                    let frequency = rate * index as f64 / (2 * len) as f64;
                    let point = (bark(frequency) * scale) as usize;
                    point.min(point_count - 1) as u16
                })
                .collect()
        });
        Ok(Self {
            order,
            amplitude_bits,
            amplitude_offset,
            codebooks: floor_codebooks,
            point_count,
            points,
        })
    }

    /// Reads the values of one channel (section 6.2.2).
    fn read_values(
        &self,
        bits: &mut BitReader<'_>,
        codebooks: &[Codebook],
        values: &mut FloorValues,
    ) -> Result<bool, &'static str> {
        let Ok(Some(index)) = self.read_amplitude(bits, values) else {
            return Ok(false);
        };
        let codebook = self.codebooks.get(index);
        let codebook = codebook.ok_or("a floor has an invalid codebook")?;
        let coefficients = self.read_coefficients(bits, &codebooks[*codebook], values);
        Ok(coefficients.is_ok())
    }

    /// Reads the amplitude, and returns the index of the codebook if the amplitude is not zero.
    fn read_amplitude(
        &self,
        bits: &mut BitReader<'_>,
        values: &mut FloorValues,
    ) -> Result<Option<usize>, EndOfPacket> {
        let low_bits = self.amplitude_bits.min(32);
        let low = u64::from(bits.read(low_bits)?);
        let high = u64::from(bits.read(self.amplitude_bits - low_bits)?);
        values.amplitude = high << 32 | low;
        if values.amplitude == 0 {
            return Ok(None);
        }
        bits.read_index(bit_width(self.codebooks.len())).map(Some)
    }

    fn read_coefficients(
        &self,
        bits: &mut BitReader<'_>,
        codebook: &Codebook,
        values: &mut FloorValues,
    ) -> Result<(), EndOfPacket> {
        values.coefficients.clear();
        let mut last = 0.0;
        while values.coefficients.len() < self.order {
            let vector = codebook.read_vector(bits)?;
            values
                .coefficients
                .extend(vector.iter().map(|element| element + last));
            last = values.coefficients.last().copied().unwrap_or_default();
        }
        values.coefficients.truncate(self.order);
        Ok(())
    }

    /// Multiplies `spectrum` by the frequency response (section 6.2.3).
    fn apply(&self, values: &mut FloorValues, size: usize, spectrum: &mut [f32]) {
        for coefficient in &mut values.coefficients {
            *coefficient = 2.0 * coefficient.cos();
        }
        let max_amplitude = ((1u64 << self.amplitude_bits) - 1) as f64;
        let amplitude = values.amplitude as f64 * self.amplitude_offset / max_amplitude;
        let is_odd = !self.order.is_multiple_of(2);
        let response = |point: u16| {
            let cosine = (PI * f64::from(point) / self.point_count as f64).cos();
            // The products of 4 (cos coefficient - cos ω)², for even and odd coefficients.
            let mut products = [1.0, 1.0];
            for pair in values.coefficients.chunks(2) {
                for (product, coefficient) in products.iter_mut().zip(pair) {
                    let difference = f64::from(*coefficient) - 2.0 * cosine;
                    *product *= difference * difference;
                }
            }
            let [even, odd] = products;
            let sum = if is_odd {
                (1.0 - cosine * cosine) * odd + 0.25 * even
            } else {
                (1.0 - cosine) / 2.0 * odd + (1.0 + cosine) / 2.0 * even
            };
            (0.115_129_25 * (amplitude / sum.sqrt() - self.amplitude_offset)).exp() as f32
        };
        let points = &self.points[size];
        let mut start = 0;
        for run in points.chunk_by(|a, b| a == b) {
            let factor = response(run[0]);
            for element in &mut spectrum[start..start + run.len()] {
                *element *= factor;
            }
            start += run.len();
        }
    }
}

/// Returns the position of a frequency in hertz on the Bark scale.
fn bark(frequency: f64) -> f64 {
    13.1 * (0.000_74 * frequency).atan()
        + 2.24 * (0.000_000_018_5 * frequency * frequency).atan()
        + 0.000_1 * frequency
}

/// Floor type 1: a line through a number of points.
#[derive(Debug)]
pub(crate) struct LineFloor {
    /// The class of each group of points.
    groups: Vec<usize>,
    classes: Vec<PointClass>,
    multiplier: i32,
    /// The points, starting with the first and the last one.
    points: Vec<Point>,
    /// The indices of the points in ascending order of their position.
    sorted: Vec<usize>,
}

/// How a group of points is stored.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PointClass {
    point_count: usize,
    /// The number of bits that select the codebook of one point.
    selector_bits: u32,
    /// The codebook of the selectors of all points, unless there is only one choice.
    selector_codebook: Option<usize>,
    /// The codebooks to choose from. The height is zero if there is none.
    codebooks: Vec<Option<usize>>,
}

#[derive(Clone, Copy, Debug)]
struct Point {
    position: usize,
    /// The indices of the nearest points before and after this one, among those earlier in the
    /// list.
    neighbors: (usize, usize),
}

impl LineFloor {
    /// The maximum number of points.
    const MAX_POINTS: usize = 65;

    /// Reads the configuration from the setup header (section 7.2.2).
    fn read(bits: &mut BitReader<'_>, codebooks: &[Codebook]) -> Result<Self, SetupError> {
        let group_count = bits.read(5)?;
        let groups = (0..group_count)
            .map(|_| bits.read_index(4))
            .collect::<Result<Vec<_>, _>>()?;
        let class_count = groups.iter().max().map_or(0, |class| class + 1);
        let classes = (0..class_count)
            .map(|_| PointClass::read(bits, codebooks))
            .collect::<Result<Vec<_>, _>>()?;
        let multiplier = bits.read(2)? as i32 + 1;
        let position_bits = bits.read(4)?;

        let mut positions = vec![0, 1 << position_bits];
        for &class in &groups {
            for _ in 0..classes[class].point_count {
                positions.push(bits.read_index(position_bits)?);
            }
        }
        if positions.len() > Self::MAX_POINTS {
            return Err(SetupError::Invalid("a floor has too many points"));
        }
        Self::new(groups, classes, multiplier, &positions)
    }

    /// Creates a floor with points at `positions`, which start with the first and the last one.
    pub(crate) fn new(
        groups: Vec<usize>,
        classes: Vec<PointClass>,
        multiplier: i32,
        positions: &[usize],
    ) -> Result<Self, SetupError> {
        let mut sorted: Vec<_> = (0..positions.len()).collect();
        sorted.sort_unstable_by_key(|&index| positions[index]);
        if sorted
            .windows(2)
            .any(|pair| positions[pair[0]] == positions[pair[1]])
        {
            return Err(SetupError::Invalid("a floor has the same point twice"));
        }
        let points = positions
            .iter()
            .enumerate()
            .map(|(index, &position)| {
                let earlier = || (0..index).map(|index| (positions[index], index));
                let before = earlier().filter(|&(other, _)| other < position).max();
                let after = earlier().filter(|&(other, _)| other > position).min();
                Point {
                    position,
                    neighbors: (before.unwrap_or_default().1, after.unwrap_or_default().1),
                }
            })
            .collect();
        Ok(Self {
            groups,
            classes,
            multiplier,
            points,
            sorted,
        })
    }

    /// Returns the number of different heights.
    fn height_range(&self) -> i32 {
        [256, 128, 86, 64][self.multiplier as usize - 1]
    }

    /// Reads the heights of one channel (section 7.2.3).
    fn read_values(
        &self,
        bits: &mut BitReader<'_>,
        codebooks: &[Codebook],
        values: &mut FloorValues,
    ) -> Result<bool, EndOfPacket> {
        if !bits.read_flag()? {
            return Ok(false);
        }
        let heights = &mut values.heights;
        heights.clear();
        let height_bits = bit_width(self.height_range() as usize - 1);
        for _ in 0..2 {
            heights.push(bits.read(height_bits)? as i32);
        }
        for &class in &self.groups {
            let class = &self.classes[class];
            let mut selectors = match class.selector_codebook {
                Some(index) => codebooks[index].read_number(bits)?,
                None => 0,
            };
            for _ in 0..class.point_count {
                let selector = selectors & ((1 << class.selector_bits) - 1);
                selectors >>= class.selector_bits;
                heights.push(match class.codebooks[selector] {
                    Some(index) => codebooks[index].read_number(bits)? as i32,
                    None => 0,
                });
            }
        }
        Ok(true)
    }

    /// Multiplies `spectrum` by the line (section 7.2.4).
    ///
    /// The heights are the differences from the line through the neighbors, and are replaced.
    pub(crate) fn apply(&self, heights: &mut [i32], spectrum: &mut [f32]) {
        let range = self.height_range();
        let mut is_corner = [false; Self::MAX_POINTS];
        is_corner[..2].fill(true);
        for height in &mut heights[..2] {
            *height = (*height).min(range - 1);
        }
        for index in 2..self.points.len() {
            let Point {
                position,
                neighbors: (before, after),
            } = self.points[index];
            let start = (self.points[before].position, heights[before]);
            let end = (self.points[after].position, heights[after]);
            let predicted = height_at(start, end, position);
            let difference = heights[index];
            if difference == 0 {
                heights[index] = predicted;
                continue;
            }
            for corner in [before, after, index] {
                is_corner[corner] = true;
            }
            let (room_above, room_below) = (range - predicted, predicted);
            let height = if difference >= 2 * room_above.min(room_below) {
                if room_above > room_below {
                    difference
                } else {
                    range - 1 - difference
                }
            } else if difference % 2 != 0 {
                predicted - (difference + 1) / 2
            } else {
                predicted + difference / 2
            };
            heights[index] = height.clamp(0, range - 1);
        }

        let mut start = (0, heights[0] * self.multiplier);
        for &index in &self.sorted[1..] {
            if is_corner[index] {
                let end = (
                    self.points[index].position,
                    heights[index] * self.multiplier,
                );
                multiply_line(start, end, spectrum);
                start = end;
            }
        }
        let factor = DECIBELS[start.1 as usize];
        for element in spectrum.iter_mut().skip(start.0) {
            *element *= factor;
        }
    }
}

impl LineFloor {
    /// Returns the values to store for the heights `targets`.
    ///
    /// A height that differs little from the line through its neighbors is replaced by the line.
    pub(crate) fn encode_heights(&self, targets: &[i32]) -> Vec<i32> {
        let range = self.height_range();
        let mut heights = targets.to_vec();
        let mut values = heights[..2].to_vec();
        for (index, point) in self.points.iter().enumerate().skip(2) {
            let (before, after) = point.neighbors;
            let start = (self.points[before].position, heights[before]);
            let end = (self.points[after].position, heights[after]);
            let predicted = height_at(start, end, point.position);
            let difference = heights[index] - predicted;
            if difference.abs() <= 1 {
                heights[index] = predicted;
                values.push(0);
                continue;
            }
            // The differences above and below alternate, as long as both are possible.
            let (room_above, room_below) = (range - predicted, predicted);
            let room = room_above.min(room_below);
            values.push(if difference > 0 {
                if difference < room {
                    2 * difference
                } else {
                    difference + room
                }
            } else if -difference <= room {
                -2 * difference - 1
            } else {
                -difference - 1 + room
            });
        }
        values
    }

    /// Writes the groups and their classes to the setup header.
    pub(crate) fn write_groups(&self, bits: &mut BitWriter, first_codebook: usize) {
        bits.write(self.groups.len() as u32, 5);
        for &class in &self.groups {
            bits.write(class as u32, 4);
        }
        for class in &self.classes {
            bits.write(class.point_count as u32 - 1, 3);
            bits.write(class.selector_bits, 2);
            for codebook in &class.codebooks {
                let number = codebook.map_or(0, |index| first_codebook + index + 1);
                bits.write(number as u32, 8);
            }
        }
    }
}

impl PointClass {
    /// Creates a class whose points have the same codebook.
    pub(crate) fn with_codebook(point_count: usize, codebook: usize) -> Self {
        Self {
            point_count,
            selector_bits: 0,
            selector_codebook: None,
            codebooks: vec![Some(codebook)],
        }
    }

    fn read(bits: &mut BitReader<'_>, codebooks: &[Codebook]) -> Result<Self, SetupError> {
        let point_count = bits.read_index(3)? + 1;
        let selector_bits = bits.read(2)?;
        let selector_codebook = if selector_bits > 0 {
            Some(codebook_index(bits, codebooks)?)
        } else {
            None
        };
        let class_codebooks = (0..1 << selector_bits)
            .map(|_| match bits.read_index(8)?.checked_sub(1) {
                Some(index) if index >= codebooks.len() => Err(SetupError::MISSING_CODEBOOK),
                index => Ok(index),
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            point_count,
            selector_bits,
            selector_codebook,
            codebooks: class_codebooks,
        })
    }
}

/// Returns the height of a line at `position` (section 9.2.6).
fn height_at(start: (usize, i32), end: (usize, i32), position: usize) -> i32 {
    let difference = end.1 - start.1;
    let offset = difference.abs() * (position - start.0) as i32 / (end.0 - start.0) as i32;
    start.1 + difference.signum() * offset
}

/// Multiplies the elements of `spectrum` from `start` to before `end` by a line in decibels
/// (section 9.2.7).
///
/// The specification adds the slope and an error in each step. The height is the same as the exact
/// one rounded towards the start, which does not depend on the previous element.
fn multiply_line(start: (usize, i32), end: (usize, i32), spectrum: &mut [f32]) {
    /// The number of fractional bits of a height. The error of `slope` stays below the smallest
    /// distance to the next integer for any width of less than 2^16.
    const FRACTION_BITS: u32 = 32;
    let width = (end.0 - start.0) as u64;
    let difference = end.1 - start.1;
    let slope = (u64::from(difference.unsigned_abs()) << FRACTION_BITS).div_ceil(width);
    let range = start.0.min(spectrum.len())..end.0.min(spectrum.len());
    let first = start.1 as usize;
    let mut offset = 0;
    for element in &mut spectrum[range] {
        let distance = (offset >> FRACTION_BITS) as usize;
        let height = if difference < 0 {
            first.wrapping_sub(distance)
        } else {
            first + distance
        };
        // The heights are between those of the two points.
        *element *= DECIBELS[height & 0xFF];
        offset += slope;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns the heights of a line as the specification calculates them (section 9.2.7).
    fn line(start: (usize, i32), end: (usize, i32)) -> Vec<i32> {
        let width = (end.0 - start.0) as i32;
        let difference = end.1 - start.1;
        let base = difference / width;
        let step = if difference < 0 { base - 1 } else { base + 1 };
        let remainder = difference.abs() - base.abs() * width;
        let (mut height, mut error) = (start.1, 0);
        let mut heights = vec![height];
        for _ in 1..width {
            error += remainder;
            if error >= width {
                error -= width;
                height += step;
            } else {
                height += base;
            }
            heights.push(height);
        }
        heights
    }

    #[test]
    fn lines() {
        let widths = (1..300).chain([511, 512, 1000, 4095, 4096, 8191, 32_767, 32_768]);
        for width in widths {
            for (first, last) in [(0, 255), (255, 0), (3, 3), (17, 18), (200, 77), (9, 250)] {
                let (start, end) = ((5, first), (5 + width, last));
                let mut spectrum = vec![1.0; 5 + width + 1];
                multiply_line(start, end, &mut spectrum);
                let expected = line(start, end);
                let expected = expected.iter().map(|&height| DECIBELS[height as usize]);
                assert!(
                    spectrum[5..5 + width].iter().copied().eq(expected),
                    "{start:?} {end:?}"
                );
                assert_eq!((spectrum[4], spectrum[5 + width]), (1.0, 1.0));
            }
        }
    }

    /// The decoded heights differ from the encoded ones by at most one, for all pairs of a height
    /// and the line through its neighbors.
    #[test]
    fn heights() {
        let classes = vec![PointClass::with_codebook(1, 0)];
        let floor = LineFloor::new(vec![0], classes, 2, &[0, 64, 32]).unwrap();
        for neighbors in 0..128 {
            for target in 0..128 {
                let targets = [neighbors, neighbors, target];
                let mut heights = floor.encode_heights(&targets);
                assert!(heights.iter().all(|height| (0..128).contains(height)));
                floor.apply(&mut heights, &mut [1.0; 64]);
                assert_eq!(heights[..2], targets[..2]);
                assert!((heights[2] - target).abs() <= 1, "{targets:?}: {heights:?}");
            }
        }
    }
}
