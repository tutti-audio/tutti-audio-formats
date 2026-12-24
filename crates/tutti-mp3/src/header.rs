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

/// The header of a Layer III frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Header {
    pub(crate) version: Version,
    /// The index of the sample rate among those of the version.
    rate_index: usize,
    pub(crate) sample_rate: u32,
    pub(crate) has_checksum: bool,
    /// The number of bits per second, or `None` if it is not one of the standard ones.
    bit_rate: Option<u32>,
    has_padding: bool,
    pub(crate) channel_count: usize,
    /// Whether the channels are stored as their sum and difference.
    pub(crate) has_mid_side: bool,
    /// Whether the upper part of the spectrum is only stored for one channel.
    pub(crate) has_intensity: bool,
}

/// An error returned when the bytes do not start with the header of a Layer III frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HeaderError {
    /// There is no header.
    None,
    /// The header of a different layer.
    OtherLayer,
}

impl Header {
    pub(crate) fn parse(bytes: &[u8]) -> Result<Self, HeaderError> {
        let Some(&[first, second, third, fourth]) = bytes.first_chunk() else {
            return Err(HeaderError::None);
        };
        if first != 0xFF || second & 0xE0 != 0xE0 {
            return Err(HeaderError::None);
        }
        let version = match second >> 3 & 3 {
            0 => Version::Mpeg25,
            2 => Version::Mpeg2,
            3 => Version::Mpeg1,
            _ => return Err(HeaderError::None),
        };
        let layer = second >> 1 & 3;
        let bit_rate_index = usize::from(third >> 4);
        let rate_index = usize::from(third >> 2 & 3);
        if layer == 0 || bit_rate_index == 15 || rate_index == 3 {
            return Err(HeaderError::None);
        }
        if layer != 1 {
            return Err(HeaderError::OtherLayer);
        }
        let bit_rates: [u32; 14] = match version {
            Version::Mpeg1 => [
                32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
            ],
            Version::Mpeg2 | Version::Mpeg25 => {
                [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160]
            }
        };
        let divisor = match version {
            Version::Mpeg1 => 1,
            Version::Mpeg2 => 2,
            Version::Mpeg25 => 4,
        };
        let mode = fourth >> 6;
        let is_joint = mode == 1;
        Ok(Self {
            version,
            rate_index,
            sample_rate: [44_100, 48_000, 32_000][rate_index] / divisor,
            has_checksum: second & 1 == 0,
            bit_rate: bit_rate_index
                .checked_sub(1)
                .map(|index| bit_rates[index] * 1000),
            has_padding: third & 2 != 0,
            channel_count: if mode == 3 { 1 } else { 2 },
            has_mid_side: is_joint && fourth & 0x20 != 0,
            has_intensity: is_joint && fourth & 0x10 != 0,
        })
    }

    /// Returns the number of granules.
    pub(crate) fn granule_count(&self) -> usize {
        match self.version {
            Version::Mpeg1 => 2,
            Version::Mpeg2 | Version::Mpeg25 => 1,
        }
    }

    /// Returns the size of the frame in bytes, or `None` if the header does not state it.
    pub(crate) fn frame_len(&self) -> Option<usize> {
        let samples = (self.granule_count() * GRANULE_LEN) as u32;
        let len = samples / 8 * self.bit_rate? / self.sample_rate;
        Some(len as usize + self.padding())
    }

    /// Returns the number of bytes that are added to some frames.
    pub(crate) fn padding(&self) -> usize {
        usize::from(self.has_padding)
    }

    /// Returns the size of the checksum in bytes.
    pub(crate) fn checksum_len(&self) -> usize {
        if self.has_checksum { 2 } else { 0 }
    }

    /// Returns the size in bytes of the configuration, which follows the checksum.
    pub(crate) fn side_info_len(&self) -> usize {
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
        self.band_index() == other.band_index()
            && self.channel_count == other.channel_count
            && self.bit_rate.is_some() == other.bit_rate.is_some()
    }
}
