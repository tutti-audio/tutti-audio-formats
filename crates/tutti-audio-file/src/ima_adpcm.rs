//! Decoding of IMA ADPCM, which stores a sample in 3 or 4 bits.
//!
//! ADPCM (adaptive differential PCM) stores how each sample differs from the one before it, in
//! steps that grow when the sound changes quickly. The variant is that of the Interactive
//! Multimedia Association.

/// The step sizes of IMA ADPCM.
const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

/// The decoder of one channel.
///
/// # Examples
///
/// ```
/// use tutti_audio_file::ima_adpcm::ImaAdpcm;
///
/// // The sample before the first code is 100, and the step is the smallest one.
/// let mut decoder = ImaAdpcm::new(100, 0, 4).unwrap();
/// assert_eq!(decoder.decode(0x7), 111);
///
/// assert!(ImaAdpcm::new(0, 89, 4).is_none()); // the last step is 88
/// ```
#[derive(Clone, Debug)]
pub struct ImaAdpcm {
    previous: i32,
    step_index: u8,
    bits_per_code: u32,
}

impl ImaAdpcm {
    /// Creates a decoder for the codes after the sample `previous`.
    ///
    /// Returns `None` if there is no step size with `step_index`.
    ///
    /// # Panics
    ///
    /// Panics if `bits_per_code` is not 3 or 4.
    ///
    /// # Examples
    ///
    /// See [`ImaAdpcm`](Self#examples) for an example.
    #[must_use]
    pub fn new(previous: i16, step_index: u8, bits_per_code: u32) -> Option<Self> {
        assert!(matches!(bits_per_code, 3 | 4), "a code has 3 or 4 bits");
        (usize::from(step_index) < STEPS.len()).then_some(Self {
            previous: previous.into(),
            step_index,
            bits_per_code,
        })
    }

    /// Decodes the next sample. The bits of `code` after those of a code are ignored.
    ///
    /// See [`ImaAdpcm`](Self#examples) for an example.
    #[must_use = "this is the sample"]
    pub fn decode(&mut self, code: u32) -> i16 {
        let step = STEPS[usize::from(self.step_index)];
        let sign_bit = 1 << (self.bits_per_code - 1);
        // Each bit after the sign adds half as much as the one before it.
        let mut difference = step >> (self.bits_per_code - 1);
        for index in 0..self.bits_per_code - 1 {
            if code & (sign_bit >> (index + 1)) != 0 {
                difference += step >> index;
            }
        }
        if code & sign_bit != 0 {
            difference = -difference;
        }
        self.previous = (self.previous + difference).clamp(i16::MIN.into(), i16::MAX.into());
        let magnitude = (code & (sign_bit - 1)) as usize;
        let change = if self.bits_per_code == 3 {
            [-1, -1, 1, 2][magnitude]
        } else {
            [-1, -1, -1, -1, 2, 4, 6, 8][magnitude]
        };
        self.step_index = self
            .step_index
            .saturating_add_signed(change)
            .min(STEPS.len() as u8 - 1);
        self.previous as i16
    }
}
