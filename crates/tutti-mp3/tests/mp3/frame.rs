//! Writing of MP3 frames with random contents.

/// The size of a header in bytes.
const HEADER_LEN: usize = 4;

/// Writes numbers with any number of bits, starting at the most significant bit.
#[derive(Default)]
pub(crate) struct BitWriter {
    pub(crate) bytes: Vec<u8>,
    pub(crate) len: usize,
}

impl BitWriter {
    pub(crate) fn write(&mut self, value: u32, bits: u32) {
        for bit in (0..bits).rev() {
            if self.len.is_multiple_of(8) {
                self.bytes.push(0);
            }
            let bit = (value >> bit & 1) as u8;
            *self.bytes.last_mut().unwrap() |= bit << (7 - self.len % 8);
            self.len += 1;
        }
    }
}

/// A random number generator.
#[derive(Clone)]
pub(crate) struct Random(pub(crate) u32);

impl Random {
    pub(crate) fn below(&mut self, end: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) % end
    }
}

/// The numbers of the block types.
pub(crate) const LONG: u32 = 0;
pub(crate) const START: u32 = 1;
pub(crate) const SHORT: u32 = 2;
pub(crate) const STOP: u32 = 3;

/// The properties of the frames that a test creates.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Format {
    /// 1 for MPEG-1, 2 for MPEG-2, or 3 for its extension to low sample rates.
    pub(crate) version: u8,
    /// The index of the sample rate: 44.1 kHz, 48 kHz or 32 kHz for MPEG-1.
    pub(crate) rate: u8,
    pub(crate) bit_rate: u8,
    pub(crate) mode: Mode,
    /// The block types to choose from, and whether blocks can be mixed.
    pub(crate) block_types: &'static [u32],
    pub(crate) has_mixed_blocks: bool,
    pub(crate) has_checksum: bool,
    pub(crate) second_channel: SecondChannel,
}

/// The contents of the second channel if the frames have intensity stereo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SecondChannel {
    /// Only low frequencies.
    Short,
    /// Everything up to about the last band.
    Long,
    /// No values, and no valid positions.
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Mono,
    Stereo,
    MidSide,
    Intensity,
    MidSideAndIntensity,
}

impl Format {
    pub(crate) const DEFAULT: Self = Self {
        version: 1,
        rate: 0,
        bit_rate: 13,
        mode: Mode::Stereo,
        block_types: &[LONG],
        has_mixed_blocks: false,
        has_checksum: false,
        second_channel: SecondChannel::Short,
    };

    pub(crate) fn header(&self) -> [u8; HEADER_LEN] {
        let version = match self.version {
            1 => 3,
            2 => 2,
            _ => 0,
        };
        let mode = match self.mode {
            Mode::Stereo => 0x00,
            Mode::Intensity => 0x50,
            Mode::MidSide => 0x60,
            Mode::MidSideAndIntensity => 0x70,
            Mode::Mono => 0xC0,
        };
        let checksum = u8::from(!self.has_checksum);
        [
            0xFF,
            0xE0 | version << 3 | 1 << 1 | checksum,
            self.bit_rate << 4 | self.rate << 2,
            mode,
        ]
    }

    /// Returns the size of a frame in bytes.
    pub(crate) fn frame_len(&self) -> usize {
        let bit_rates = if self.version == 1 {
            [
                32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
            ]
        } else {
            [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160]
        };
        let sample_rate = [44_100, 48_000, 32_000][usize::from(self.rate)];
        let sample_rate = sample_rate >> (self.version - 1);
        let samples = if self.version == 1 { 1152 } else { 576 };
        samples / 8 * bit_rates[usize::from(self.bit_rate) - 1] * 1000 / sample_rate
    }

    pub(crate) fn channel_count(&self) -> usize {
        if self.mode == Mode::Mono { 1 } else { 2 }
    }

    fn has_intensity(&self) -> bool {
        matches!(self.mode, Mode::Intensity | Mode::MidSideAndIntensity)
    }

    pub(crate) fn side_info_len(&self) -> usize {
        match (self.version, self.mode) {
            (1, Mode::Mono) => 17,
            (1, _) => 32,
            (_, Mode::Mono) => 9,
            _ => 17,
        }
    }

    /// Returns a frame whose configuration and data are random.
    pub(crate) fn random_frame(&self, random: &mut Random) -> Vec<u8> {
        let granule_count = if self.version == 1 { 2 } else { 1 };
        let channel_count = self.channel_count();
        let checksum_len = if self.has_checksum { 2 } else { 0 };
        let start = HEADER_LEN + checksum_len + self.side_info_len();
        let data_len = self.frame_len() - start;
        let bit_count = (data_len * 8 / (granule_count * channel_count)).min(4000) as u32;
        let bits = &mut BitWriter::default();
        let is_empty = self.second_channel == SecondChannel::Empty;
        // The data does not start in a previous frame. The private bits have any value.
        let block_types = [0; 2].map(|_| {
            // Joint stereo requires that both channels have the same block type.
            let index = random.below(self.block_types.len() as u32) as usize;
            let is_mixed = self.has_mixed_blocks && random.below(2) == 1;
            (self.block_types[index], is_mixed)
        });
        if self.version == 1 {
            bits.write(0, 9);
            let private = random.below(8);
            bits.write(private, if channel_count == 1 { 5 } else { 3 });
            for _ in 0..channel_count {
                bits.write(if is_empty { 0 } else { random.below(16) }, 4);
            }
        } else {
            bits.write(0, 8);
            bits.write(random.below(2), channel_count as u32);
        }
        let mut data_bits = 0;
        // The data of the second channel, which starts with the positions.
        let mut position_ranges = Vec::new();
        for (block_type, is_mixed) in &block_types[..granule_count] {
            for channel in 0..channel_count {
                let has_positions = self.has_intensity() && channel == 1;
                // Intensity stereo is used where the second channel has no values.
                let (bit_count, pair_count) = if has_positions {
                    match self.second_channel {
                        SecondChannel::Short if random.below(2) == 0 => {
                            (230 + random.below(60), random.below(3))
                        }
                        // Few values end in narrow bands, where the windows of a block differ.
                        SecondChannel::Short | SecondChannel::Empty => (130 + random.below(60), 0),
                        SecondChannel::Long => (800 + random.below(200), 0),
                    }
                } else {
                    (bit_count, random.below(bit_count / 18))
                };
                if has_positions {
                    position_ranges.push(data_bits..data_bits + bit_count as usize);
                }
                data_bits += bit_count as usize;
                bits.write(bit_count, 12);
                bits.write(pair_count, 9);
                // The gains are similar, so that an error in any granule is larger than the tolerance.
                bits.write(140 + random.below(8), 8);
                if self.version == 1 {
                    let sizes = random.below(16);
                    bits.write(if is_empty { 15 } else { sizes }, 4);
                } else if has_positions {
                    // The positions have 3 bits, 3 bits and then 2 or 0 bits, or 2 bits.
                    let sizes = match self.second_channel {
                        SecondChannel::Short => [258, 259, 510, 511][random.below(4) as usize],
                        SecondChannel::Long => 258 + random.below(2),
                        SecondChannel::Empty => 172 + random.below(2),
                    };
                    bits.write(sizes, 9);
                } else {
                    bits.write(random.below(512), 9);
                }
                let mut table = || loop {
                    let table = random.below(32);
                    if table != 4 && table != 14 {
                        return table;
                    }
                };
                if *block_type == LONG {
                    bits.write(0, 1);
                    for _ in 0..3 {
                        bits.write(table(), 5);
                    }
                    bits.write(random.below(16), 4);
                    bits.write(random.below(8), 3);
                } else {
                    bits.write(1, 1);
                    bits.write(*block_type, 2);
                    bits.write((*is_mixed).into(), 1);
                    for _ in 0..2 {
                        bits.write(table(), 5);
                    }
                    for _ in 0..3 {
                        bits.write(random.below(3), 3);
                    }
                }
                let flag_count = if self.version == 1 { 3 } else { 2 };
                let flags = random.below(1 << flag_count);
                // Groups of four values have a code of a fixed size if the last bit is set. It keeps the
                // second channel out of the last band.
                let flags = match self.second_channel {
                    _ if !has_positions => flags,
                    SecondChannel::Short | SecondChannel::Long => flags | 1,
                    SecondChannel::Empty => 0,
                };
                bits.write(flags, flag_count);
            }
        }
        assert_eq!(bits.len, self.side_info_len() * 8);
        let mut frame = self.header().to_vec();
        frame.resize(HEADER_LEN + checksum_len, 0);
        frame.extend_from_slice(&bits.bytes);
        let data_start = frame.len();
        frame.extend((0..data_len).map(|_| random.below(256) as u8));
        for range in position_ranges {
            for bit in range.start + data_start * 8..range.end + data_start * 8 {
                let is_set = |bit: usize| frame[bit / 8] & 0x80 >> (bit % 8) != 0;
                if is_empty {
                    // The positions are the largest ones. They are followed by empty groups, whose
                    // code is a one.
                    frame[bit / 8] |= 0x80 >> (bit % 8);
                } else if self.version == 1 {
                    // More ones result in more empty groups, so that the windows of a short block
                    // have a different number of bands.
                    if random.below(4) != 0 {
                        frame[bit / 8] |= 0x80 >> (bit % 8);
                    }
                } else if is_set(bit - 1) {
                    // Decoders treat the largest position differently. Without two ones in a row,
                    // no position has this value.
                    frame[bit / 8] &= !(0x80 >> (bit % 8));
                }
            }
        }
        if self.has_checksum {
            update_checksum(&mut frame, self.side_info_len() * 8);
        }
        frame
    }

    pub(crate) fn random_file(&self, frame_count: usize) -> Vec<u8> {
        let mut random = Random(4);
        (0..frame_count)
            .flat_map(|_| self.random_frame(&mut random))
            .collect()
    }
}

/// Calculates the checksum of the header of a frame and the next `bit_count` bits, one bit at a time.
pub(crate) fn update_checksum(frame: &mut [u8], bit_count: usize) {
    let mut checksum = 0xFFFF_u16;
    for position in (16..32).chain(48..48 + bit_count) {
        let bit = u16::from(frame[position / 8] >> (7 - position % 8) & 1);
        let is_divided = checksum >> 15 != bit;
        checksum <<= 1;
        if is_divided {
            checksum ^= 0x8005;
        }
    }
    frame[4..6].copy_from_slice(&checksum.to_be_bytes());
}
