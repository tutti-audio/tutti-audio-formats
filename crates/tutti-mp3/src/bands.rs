//! The bands of a spectrum, each of which has a scale factor.

use crate::header::{GRANULE_LEN, Header, Version};

/// The sizes of the bands with a long window, by sample rate.
const LONG_BANDS: [[u8; 22]; 9] = [
    [
        4, 4, 4, 4, 4, 4, 6, 6, 8, 8, 10, 12, 16, 20, 24, 28, 34, 42, 50, 54, 76, 158,
    ],
    [
        4, 4, 4, 4, 4, 4, 6, 6, 6, 8, 10, 12, 16, 18, 22, 28, 34, 40, 46, 54, 54, 192,
    ],
    [
        4, 4, 4, 4, 4, 4, 6, 6, 8, 10, 12, 16, 20, 24, 30, 38, 46, 56, 68, 84, 102, 26,
    ],
    [
        6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 38, 46, 52, 60, 68, 58, 54,
    ],
    [
        6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 18, 22, 26, 32, 38, 46, 54, 62, 70, 76, 36,
    ],
    [
        6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 38, 46, 52, 60, 68, 58, 54,
    ],
    [
        6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 38, 46, 52, 60, 68, 58, 54,
    ],
    [
        6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 38, 46, 52, 60, 68, 58, 54,
    ],
    [
        12, 12, 12, 12, 12, 12, 16, 20, 24, 28, 32, 40, 48, 56, 64, 76, 90, 2, 2, 2, 2, 2,
    ],
];
/// The sizes of the bands with short windows for each window, by sample rate.
const SHORT_BANDS: [[u8; 13]; 9] = [
    [4, 4, 4, 4, 6, 8, 10, 12, 14, 18, 22, 30, 56],
    [4, 4, 4, 4, 6, 6, 10, 12, 14, 16, 20, 26, 66],
    [4, 4, 4, 4, 6, 8, 12, 16, 20, 26, 34, 42, 12],
    [4, 4, 4, 6, 6, 8, 10, 14, 18, 26, 32, 42, 18],
    [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 32, 44, 12],
    [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 30, 40, 18],
    [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 30, 40, 18],
    [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 30, 40, 18],
    [8, 8, 8, 12, 16, 20, 24, 28, 36, 2, 2, 2, 26],
];

/// A range of the spectrum with a common scale factor.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Band {
    pub(crate) start: usize,
    pub(crate) end: usize,
    /// The short window, or `None` if the window is long.
    pub(crate) window: Option<usize>,
}

/// The bands of a granule, in the order in which they are stored.
///
/// The three windows of a short band follow each other.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bands {
    bands: [Band; 39],
    len: usize,
    /// The number of bands with a long window.
    pub(crate) long_count: usize,
}

impl Bands {
    pub(crate) fn new(header: &Header, is_short: bool, is_mixed: bool) -> Self {
        let index = header.band_index();
        let long_count = match (is_short, is_mixed) {
            (false, _) => 22,
            (true, false) => 0,
            (true, true) if header.version == Version::Mpeg1 => 8,
            (true, true) => 6,
        };
        let short_bands = match (is_short, is_mixed) {
            (false, _) => &[],
            (true, false) => &SHORT_BANDS[index][..],
            // The first three bands have the size of the long ones.
            (true, true) => &SHORT_BANDS[index][3..],
        };
        let long_bands = LONG_BANDS[index][..long_count]
            .iter()
            .map(|&len| (len, None));
        let short_bands = short_bands
            .iter()
            .flat_map(|&len| (0..3).map(move |window| (len, Some(window))));
        let mut bands = Self {
            bands: [Band::default(); 39],
            len: 0,
            long_count,
        };
        let mut start = 0;
        for (len, window) in long_bands.chain(short_bands) {
            let end = start + usize::from(len);
            bands.bands[bands.len] = Band { start, end, window };
            bands.len += 1;
            start = end;
        }
        debug_assert_eq!(start, GRANULE_LEN);
        bands
    }

    pub(crate) fn as_slice(&self) -> &[Band] {
        &self.bands[..self.len]
    }
}

/// The number of frequencies in a mixed block that have a normal long window.
pub(crate) const MIXED_LEN: usize = 36;

/// Returns the position of the long band `band`, or the end of the spectrum if there is none.
pub(crate) fn long_band_start(header: &Header, band: usize) -> usize {
    let bands = &LONG_BANDS[header.band_index()];
    bands[..band.min(bands.len())]
        .iter()
        .map(|&len| usize::from(len))
        .sum()
}

/// Returns the position of the first window of the short band `band`.
pub(crate) fn short_band_start(header: &Header, band: usize) -> usize {
    SHORT_BANDS[header.band_index()][..band]
        .iter()
        .map(|&len| usize::from(len) * 3)
        .sum()
}
