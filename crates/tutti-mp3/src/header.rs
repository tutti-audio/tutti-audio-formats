//! The header of a frame.

/// The size of a header.
pub(crate) const HEADER_LEN: usize = 4;
/// The number of samples in a granule for each channel.
pub(crate) const GRANULE_LEN: usize = 576;

/// The version of the format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Version {
    Mpeg1,
    Mpeg2,
    /// The extension of MPEG-2 to low sample rates.
    Mpeg25,
}

/// A way to store the samples. Each layer compresses better than the one before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layer {
    First,
    Second,
    Third,
}

/// The header of a frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Header {
    pub(crate) version: Version,
    pub(crate) layer: Layer,
    /// The index of the sample rate among those of the version.
    rate_index: usize,
    pub(crate) sample_rate: u32,
    pub(crate) has_checksum: bool,
    /// The number of bits per second, or `None` if it is not one of the standard ones.
    pub(crate) bit_rate: Option<u32>,
    has_padding: bool,
    pub(crate) channel_count: usize,
    /// The number of subbands in Layers I and II whose samples are stored for each channel.
    pub(crate) separate_subbands: usize,
    /// Whether the channels are stored as their sum and difference in Layer III.
    pub(crate) has_mid_side: bool,
    /// Whether the upper part of the spectrum is only stored for one channel in Layer III.
    pub(crate) has_intensity: bool,
}

/// Returns the standard bit rates in kilobits per second, by the index in the header minus 1.
fn bit_rates(version: Version, layer: Layer) -> &'static [u32; 14] {
    match (version, layer) {
        (Version::Mpeg1, Layer::First) => &[
            32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
        ],
        (Version::Mpeg1, Layer::Second) => &[
            32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
        ],
        (Version::Mpeg1, Layer::Third) => &[
            32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
        ],
        (Version::Mpeg2 | Version::Mpeg25, Layer::First) => &[
            32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
        ],
        (Version::Mpeg2 | Version::Mpeg25, _) => {
            &[8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160]
        }
    }
}

/// Returns the sample rate in hertz with an index from 0 to 2.
fn sample_rate(version: Version, index: usize) -> u32 {
    let divisor = match version {
        Version::Mpeg1 => 1,
        Version::Mpeg2 => 2,
        Version::Mpeg25 => 4,
    };
    [44_100, 48_000, 32_000][index] / divisor
}

/// The properties of the frames of Layer III that an encoder writes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FrameFormat {
    version: Version,
    rate_index: usize,
    is_mono: bool,
}

impl FrameFormat {
    /// Returns the parsed header of a frame, with the arguments of [`encode`](Self::encode).
    pub(crate) fn header(&self, bit_rate: usize, has_padding: bool, has_mid_side: bool) -> Header {
        Header::parse(&self.encode(bit_rate, has_padding, has_mid_side))
            .expect("the encoded header is valid")
    }

    /// Returns the format for a sample rate in hertz, or `None` if there is none.
    pub(crate) fn new(rate: f64, is_mono: bool) -> Option<Self> {
        [Version::Mpeg1, Version::Mpeg2, Version::Mpeg25]
            .into_iter()
            .flat_map(|version| (0..3).map(move |rate_index| (version, rate_index)))
            .find(|&(version, rate_index)| f64::from(sample_rate(version, rate_index)) == rate)
            .map(|(version, rate_index)| Self {
                version,
                rate_index,
                is_mono,
            })
    }

    /// Returns the bit rates in kilobits per second, in ascending order.
    pub(crate) fn bit_rates(&self) -> &'static [u32; 14] {
        bit_rates(self.version, Layer::Third)
    }

    /// Encodes the header of a frame, whose bit rate has the index `bit_rate` in
    /// [`bit_rates`](Self::bit_rates).
    pub(crate) fn encode(
        &self,
        bit_rate: usize,
        has_padding: bool,
        has_mid_side: bool,
    ) -> [u8; HEADER_LEN] {
        let version = match self.version {
            Version::Mpeg1 => 3,
            Version::Mpeg2 => 2,
            Version::Mpeg25 => 0,
        };
        let mode = if self.is_mono { 3 } else { 1 };
        [
            0xFF,
            // Layer III, without a checksum.
            0xE0 | version << 3 | 1 << 1 | 1,
            (bit_rate as u8 + 1) << 4 | (self.rate_index as u8) << 2 | u8::from(has_padding) << 1,
            // The file is marked as an original, because it is not known to be a copy.
            mode << 6 | u8::from(has_mid_side) << 5 | 1 << 2,
        ]
    }
}

impl Header {
    /// Returns the number of bytes for scale factors and spectra in a frame of an encoder.
    pub(crate) fn payload_len(&self) -> usize {
        self.frame_len()
            .map_or(0, |len| len.saturating_sub(self.data_start()))
    }

    /// Parses the header at the start of `bytes`, or returns `None` if there is none.
    pub(crate) fn parse(bytes: &[u8]) -> Option<Self> {
        let &[first, second, third, fourth] = bytes.first_chunk()?;
        if first != 0xFF || second & 0xE0 != 0xE0 {
            return None;
        }
        let version = match second >> 3 & 3 {
            0 => Version::Mpeg25,
            2 => Version::Mpeg2,
            3 => Version::Mpeg1,
            _ => return None,
        };
        let layer = match second >> 1 & 3 {
            1 => Layer::Third,
            2 => Layer::Second,
            3 => Layer::First,
            _ => return None,
        };
        let bit_rate_index = usize::from(third >> 4);
        let rate_index = usize::from(third >> 2 & 3);
        if bit_rate_index == 15 || rate_index == 3 {
            return None;
        }
        // The extension only has Layer III.
        if version == Version::Mpeg25 && layer != Layer::Third {
            return None;
        }
        let bit_rates = bit_rates(version, layer);
        let mode = fourth >> 6;
        let is_joint = mode == 1;
        Some(Self {
            version,
            layer,
            rate_index,
            sample_rate: sample_rate(version, rate_index),
            has_checksum: second & 1 == 0,
            bit_rate: bit_rate_index
                .checked_sub(1)
                .map(|index| bit_rates[index] * 1000),
            has_padding: third & 2 != 0,
            channel_count: if mode == 3 { 1 } else { 2 },
            separate_subbands: if is_joint {
                4 * (usize::from(fourth >> 4 & 3) + 1)
            } else {
                32
            },
            has_mid_side: is_joint && fourth & 0x20 != 0,
            has_intensity: is_joint && fourth & 0x10 != 0,
        })
    }

    /// Returns the number of granules in a frame of Layer III.
    pub(crate) fn granule_count(&self) -> usize {
        match self.version {
            Version::Mpeg1 => 2,
            Version::Mpeg2 | Version::Mpeg25 => 1,
        }
    }

    /// Returns the size of the frame in bytes, or `None` if the header does not state it.
    pub(crate) fn frame_len(&self) -> Option<usize> {
        // Each frame consists of a whole number of slots.
        let slots = self.sample_count() / 8 / self.slot_len();
        let count = slots as u32 * self.bit_rate? / self.sample_rate;
        Some(count as usize * self.slot_len() + self.padding())
    }

    /// Returns the size in bytes by which the frames can differ.
    fn slot_len(&self) -> usize {
        match self.layer {
            Layer::First => 4,
            Layer::Second | Layer::Third => 1,
        }
    }

    /// Returns the number of samples of the frame for each channel.
    pub(crate) fn sample_count(&self) -> usize {
        match self.layer {
            Layer::First => 384,
            Layer::Second => 1152,
            Layer::Third => self.granule_count() * GRANULE_LEN,
        }
    }

    /// Returns the number of bytes that are added to some frames.
    pub(crate) fn padding(&self) -> usize {
        if self.has_padding { self.slot_len() } else { 0 }
    }

    /// Returns the size of the checksum in bytes.
    pub(crate) fn checksum_len(&self) -> usize {
        if self.has_checksum { 2 } else { 0 }
    }

    /// Returns the size in bytes of the configuration in Layer III, which follows the checksum.
    pub(crate) fn side_info_len(&self) -> usize {
        if self.layer != Layer::Third {
            return 0;
        }
        match (self.version, self.channel_count) {
            (Version::Mpeg1, 1) => 17,
            (Version::Mpeg1, _) => 32,
            (_, 1) => 9,
            _ => 17,
        }
    }

    /// Returns the position in the frame of the data that follows the configuration.
    pub(crate) fn data_start(&self) -> usize {
        HEADER_LEN + self.checksum_len() + self.side_info_len()
    }

    /// Returns the index of the sample rate among all of them.
    pub(crate) fn band_index(&self) -> usize {
        let version = match self.version {
            Version::Mpeg1 => 0,
            Version::Mpeg2 => 1,
            Version::Mpeg25 => 2,
        };
        version * 3 + self.rate_index
    }

    /// Returns whether both frames can be in the same file.
    pub(crate) fn is_compatible(&self, other: &Self) -> bool {
        self.layer == other.layer
            && self.band_index() == other.band_index()
            && self.channel_count == other.channel_count
            && self.bit_rate.is_some() == other.bit_rate.is_some()
    }
}
