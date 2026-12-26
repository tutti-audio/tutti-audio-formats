//! The size of a file.

/// How close to the original a file with a variable bit rate should sound, from 0 to 1.
///
/// A higher quality makes the file larger. The [default](Self::default) is 0.5.
///
/// # Examples
///
/// ```
/// use tutti_mp3::Quality;
///
/// let quality = Quality::new(0.8).unwrap();
/// assert!(quality > Quality::default());
/// assert_eq!(Quality::new(1.1), None);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct Quality(f32);

impl Quality {
    /// The quality of the smallest files, 0.
    pub const MIN: Self = Self(0.0);
    /// The highest quality, 1.
    pub const MAX: Self = Self(1.0);

    /// Creates a quality, or returns `None` if `value` is not from 0 to 1.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_mp3::Quality;
    ///
    /// assert_eq!(Quality::new(1.0), Some(Quality::MAX));
    /// assert_eq!(Quality::new(f32::NAN), None);
    /// ```
    #[must_use]
    pub fn new(value: f32) -> Option<Self> {
        (0.0..=1.0).contains(&value).then_some(Self(value))
    }

    /// Returns the value from 0 to 1.
    ///
    /// # Examples
    ///
    /// ```
    /// assert_eq!(tutti_mp3::Quality::default().get(), 0.5);
    /// ```
    #[must_use]
    pub fn get(self) -> f32 {
        self.0
    }
}

impl Default for Quality {
    fn default() -> Self {
        Self(0.5)
    }
}

#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
impl serde::Serialize for Quality {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f32(self.0)
    }
}

#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
impl<'de> serde::Deserialize<'de> for Quality {
    /// Reads the value through [`Quality::new`].
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = <f32 as serde::Deserialize>::deserialize(deserializer)?;
        Self::new(value).ok_or_else(|| {
            serde::de::Error::custom(format_args!("a quality of {value} is not from 0 to 1"))
        })
    }
}

/// How many bits of file there are for each second of audio.
///
/// More bits sound closer to the original and make a larger file. A constant rate gives a file
/// whose size you know beforehand. A variable one spends the bits where the audio needs them.
///
/// # Examples
///
/// ```
/// use tutti_mp3::{BitRate, EncoderOptions, Quality};
///
/// EncoderOptions::new().bit_rate(BitRate::Constant(192_000));
/// EncoderOptions::new().bit_rate(BitRate::Variable(Quality::default()));
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum BitRate {
    /// Every second has this number of bits, such as 256000.
    ///
    /// Files with a sample rate of 32 kHz or more can have 32000, 40000, 48000, 56000, 64000,
    /// 80000, 96000, 112000, 128000, 160000, 192000, 224000, 256000 or 320000 bits. Those with a
    /// lower one can have 8000, 16000, 24000, 32000, 40000, 48000, 56000, 64000, 80000, 96000,
    /// 112000, 128000, 144000 or 160000 bits.
    Constant(u32),
    /// Every part of the audio has the number of bits that it needs for a quality.
    Variable(Quality),
}
