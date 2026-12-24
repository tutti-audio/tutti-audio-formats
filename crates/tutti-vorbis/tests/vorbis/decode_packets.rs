//! Tests of the parts of the format that the reference encoder does not use.

use tutti_vorbis::{Decoder, SliceReader};

use crate::ogg::{Options, Stream};
use crate::{assert_similar, decode, decode_with};

/// Writes numbers with any number of bits, starting at the least significant bit.
#[derive(Clone, Default)]
struct BitWriter(Vec<bool>);

impl BitWriter {
    fn write(&mut self, value: u32, bits: u32) -> &mut Self {
        self.0.extend((0..bits).map(|bit| value >> bit & 1 == 1));
        self
    }

    fn to_bytes(&self) -> Vec<u8> {
        let to_byte = |bits: &[bool]| {
            bits.iter()
                .rev()
                .fold(0, |byte, &bit| byte << 1 | u8::from(bit))
        };
        self.0.chunks(8).map(to_byte).collect()
    }
}

/// Returns the representation of `mantissa * 2^exponent` in the setup header.
fn float(mantissa: i32, exponent: i32) -> u32 {
    let sign = if mantissa < 0 { 1 << 31 } else { 0 };
    sign | ((exponent + 788) as u32) << 21 | mantissa.unsigned_abs()
}

/// The vectors of a codebook.
#[derive(Clone, Copy)]
enum Vectors<'a> {
    None,
    /// All combinations of the values, which are multiplied by 1/4 after subtracting 1.
    Lattice(&'a [u32]),
    /// The elements of each vector, which are multiplied by 1/4 and added to the previous one.
    Listed(&'a [u32]),
}

#[derive(Clone, Copy)]
struct Codebook<'a> {
    dimensions: u32,
    /// The code length of each number, or 0 if it is not used.
    lens: &'a [u32],
    vectors: Vectors<'a>,
}

impl Codebook<'_> {
    fn write(self, bits: &mut BitWriter) {
        bits.write(0x56_4342, 24).write(self.dimensions, 16);
        bits.write(self.lens.len() as u32, 24);
        if self.lens[0] == 1 && self.lens.is_sorted() {
            // Ordered, with the count of each length.
            bits.write(1, 1).write(0, 5);
            let mut rest = self.lens;
            for len in 1.. {
                let count = rest.partition_point(|&other| other <= len);
                bits.write(
                    count as u32,
                    u32::BITS - (rest.len() as u32).leading_zeros(),
                );
                rest = &rest[count..];
                if rest.is_empty() {
                    break;
                }
            }
        } else {
            // Not ordered, but with unused numbers.
            bits.write(0, 1).write(1, 1);
            for &len in self.lens {
                bits.write(u32::from(len > 0), 1);
                if len > 0 {
                    bits.write(len - 1, 5);
                }
            }
        }
        let (lookup_type, minimum, is_cumulative, values) = match self.vectors {
            Vectors::None => {
                bits.write(0, 4);
                return;
            }
            Vectors::Lattice(values) => (1, float(-1, 0), 0, values),
            Vectors::Listed(values) => (2, 0, 1, values),
        };
        bits.write(lookup_type, 4).write(minimum, 32);
        bits.write(float(1, -2), 32)
            .write(5 - 1, 4)
            .write(is_cumulative, 1);
        for &value in values {
            bits.write(value, 5);
        }
    }
}

/// The configuration of a file that a test creates.
#[derive(Clone, Copy)]
struct Fields<'a> {
    codebooks: &'a [Codebook<'a>],
    /// The number of coefficients of the filter, or `None` for a line.
    filter_order: Option<u32>,
    /// The precision of the heights of a line.
    multiplier: u32,
    residue_type: u32,
    residue_range: [u32; 2],
    partition_len: u32,
    /// The groups of the channels, or an empty list if there is only one.
    groups: &'a [u32],
    couplings: &'a [[u32; 2]],
    channel_count: u8,
}

const CODEBOOKS: &[Codebook<'_>] = &[
    // The classes of two partitions.
    Codebook {
        dimensions: 2,
        lens: &[2, 2, 3, 3, 4, 4, 4, 5, 5],
        vectors: Vectors::None,
    },
    Codebook {
        dimensions: 2,
        lens: &[2, 4, 4, 4, 4, 2, 3, 3, 0],
        vectors: Vectors::Lattice(&[0, 4, 9]),
    },
    Codebook {
        dimensions: 4,
        lens: &[1, 3, 3, 2],
        vectors: Vectors::Listed(&[1, 1, 2, 5, 2, 1, 3, 1, 3, 1, 4, 1, 1, 2, 3, 2]),
    },
    Codebook {
        dimensions: 1,
        lens: &[0, 1, 1],
        vectors: Vectors::None,
    },
    // Codes that are longer than the table of the decoder.
    Codebook {
        dimensions: 1,
        lens: &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 13],
        vectors: Vectors::None,
    },
    // The angles of a stable filter: they increase, and 8 of them are less than pi.
    Codebook {
        dimensions: 3,
        lens: &[1, 1],
        vectors: Vectors::Listed(&[1, 1, 2, 1, 2, 1]),
    },
    Codebook {
        dimensions: 4,
        lens: &[2, 2, 2, 2],
        vectors: Vectors::Listed(&[1, 1, 2, 1, 2, 1, 1, 2, 1, 2, 1, 1, 1, 1, 1, 3]),
    },
];

const FIELDS: Fields<'_> = Fields {
    codebooks: CODEBOOKS,
    filter_order: None,
    multiplier: 2,
    residue_type: 1,
    residue_range: [0, 1 << 20],
    partition_len: 16,
    groups: &[],
    couplings: &[],
    channel_count: 2,
};

/// The exponents of the block sizes.
const BLOCK_SIZES: [u32; 2] = [6, 8];

impl Fields<'_> {
    fn setup_header(&self) -> BitWriter {
        let bits = &mut BitWriter::default();
        bits.write(5, 8);
        for byte in b"vorbis" {
            bits.write((*byte).into(), 8);
        }
        bits.write(self.codebooks.len() as u32 - 1, 8);
        for codebook in self.codebooks {
            codebook.write(bits);
        }
        bits.write(0, 6).write(0, 16); // The time transform.

        bits.write(0, 6);
        if let Some(order) = self.filter_order {
            bits.write(0, 16).write(order, 8).write(44_100, 16);
            // 60 points, an amplitude of 7 bits, an offset of 3 decibels, and two codebooks.
            bits.write(60, 16).write(7, 6).write(3, 8);
            bits.write(2 - 1, 4).write(6, 8).write(5, 8);
        } else {
            bits.write(1, 16);
            // Three groups of points, with the classes 0, 1 and 0.
            bits.write(3, 5).write(0, 4).write(1, 4).write(0, 4);
            // Class 0: two points, whose codebooks are selected with one bit.
            bits.write(2 - 1, 3).write(1, 2).write(4, 8);
            bits.write(0, 8).write(4 + 1, 8);
            // Class 1: one point.
            bits.write(0, 3).write(0, 2).write(3 + 1, 8);
            // The positions have 7 bits.
            bits.write(self.multiplier - 1, 2).write(7, 4);
            for position in [64, 20, 100, 10, 40] {
                bits.write(position, 7);
            }
        }

        bits.write(0, 6).write(self.residue_type, 16);
        bits.write(self.residue_range[0], 24)
            .write(self.residue_range[1], 24);
        // Three classes, whose codebook is the first one.
        bits.write(self.partition_len - 1, 24)
            .write(3 - 1, 6)
            .write(0, 8);
        // The passes of the classes: none, the first, and the second and last.
        bits.write(0, 4).write(1, 4);
        bits.write(0b010, 3).write(1, 1).write(0b10000, 5);
        bits.write(1, 8).write(2, 8).write(1, 8);

        bits.write(0, 6).write(0, 16);
        let group_count = self.groups.iter().max().map_or(1, |group| group + 1);
        if group_count > 1 {
            bits.write(1, 1).write(group_count - 1, 4);
        } else {
            bits.write(0, 1);
        }
        bits.write(u32::from(!self.couplings.is_empty()), 1);
        if !self.couplings.is_empty() {
            bits.write(self.couplings.len() as u32 - 1, 8);
            let channel_bits = u8::BITS - (self.channel_count - 1).leading_zeros();
            for channel in self.couplings.as_flattened() {
                bits.write(*channel, channel_bits);
            }
        }
        bits.write(0, 2);
        if group_count > 1 {
            for &group in self.groups {
                bits.write(group, 4);
            }
        }
        for _ in 0..group_count {
            bits.write(0, 8).write(0, 8).write(0, 8);
        }

        // Two modes, for short and long blocks.
        bits.write(2 - 1, 6);
        bits.write(0, 1).write(0, 32).write(0, 8);
        bits.write(1, 1).write(0, 32).write(0, 8);
        bits.write(1, 1);
        bits.clone()
    }

    fn stream(&self, packets: Vec<Vec<u8>>) -> Stream {
        let mut identification = b"\x01vorbis\0\0\0\0".to_vec();
        identification.push(self.channel_count);
        identification.extend(44_100u32.to_le_bytes());
        identification.extend([0; 12]);
        identification.push((BLOCK_SIZES[1] << 4 | BLOCK_SIZES[0]) as u8);
        identification.push(1);
        Stream {
            headers: [
                identification,
                b"\x03vorbis\0\0\0\0\0\0\0\0\x01".to_vec(),
                self.setup_header().to_bytes(),
            ],
            packets,
        }
    }
}

/// Returns packets with random contents, because any sequence of bits can be decoded.
fn random_packets(has_short_packets: bool) -> Vec<Vec<u8>> {
    let mut state = 1u32;
    let mut random = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state
    };
    [0, 1, 1, 0, 0, 1, 1, 1, 0, 1]
        .windows(3)
        .enumerate()
        .map(|(index, is_long)| {
            let bits = &mut BitWriter::default();
            bits.write(0, 1).write(is_long[1], 1);
            if is_long[1] == 1 {
                bits.write(is_long[0], 1).write(is_long[2], 1);
            }
            let is_short = has_short_packets && index % 3 == 2;
            for _ in 0..if is_short { 40 } else { 2000 } {
                bits.write(random() >> 8, 8);
            }
            bits.to_bytes()
        })
        .collect()
}

/// Checks that the samples are those in `expected`, which were decoded by `libvorbis` 1.3.7 and are
/// stored as little-endian numbers with 32 bits.
#[track_caller]
fn check(fields: Fields<'_>, expected: &[u8]) {
    // Some packets end before the last residue. If this is within a partition of type 0, `libvorbis`
    // omits the partition, but the specification does not.
    let mut packets = random_packets(fields.residue_type != 0);
    if fields.filter_order.is_some() {
        // Two codebooks are selected with two bits, but the numbers 2 and 3 are invalid.
        for packet in &mut packets {
            let is_long = packet[0] & 2 != 0;
            packet[1] &= if is_long { !(1 << 4) } else { !(1 << 2) };
        }
    }
    let file = fields.stream(packets).to_file(Options::default());
    let expected = expected.as_chunks().0;
    let expected: Vec<_> = expected.iter().copied().map(f32::from_le_bytes).collect();
    let samples = decode(&file);
    assert_eq!(samples.len(), expected.len());
    assert_similar(&samples, &expected);
}

macro_rules! expected {
    ($name:literal) => {
        include_bytes!(concat!("../data/", $name, ".f32"))
    };
}

#[test]
fn residue_types() {
    let check = |residue_type, expected| {
        check(
            Fields {
                residue_type,
                ..FIELDS
            },
            expected,
        )
    };
    check(0, expected!("residue_type_0"));
    check(1, expected!("residue_type_1"));
    check(2, expected!("residue_type_2"));
}

#[test]
fn residue_ranges() {
    let check = |residue_type, residue_range, expected| {
        let fields = Fields {
            residue_type,
            residue_range,
            partition_len: 4,
            ..FIELDS
        };
        check(fields, expected);
    };
    check(0, [8, 100], expected!("residue_range_8_100"));
    check(1, [37, 90], expected!("residue_range_37_90"));
    check(2, [30, 1 << 20], expected!("residue_range_30"));
}

#[test]
fn filter_floors() {
    let check = |order, expected| {
        check(
            Fields {
                filter_order: Some(order),
                channel_count: 1,
                ..FIELDS
            },
            expected,
        );
    };
    check(1, expected!("filter_order_1"));
    check(7, expected!("filter_order_7"));
    check(8, expected!("filter_order_8"));
}

#[test]
fn channel_groups_and_couplings() {
    let check = |residue_type, expected| {
        let fields = Fields {
            residue_type,
            // `libvorbis` only follows the specification for multiples of the channel count.
            partition_len: 24,
            channel_count: 5,
            groups: &[1, 0, 1, 1, 0],
            couplings: &[[0, 2], [4, 1], [2, 1]],
            ..FIELDS
        };
        check(fields, expected);
    };
    check(0, expected!("channel_groups_0"));
    check(1, expected!("channel_groups_1"));
    check(2, expected!("channel_groups_2"));
}

/// In some packets, all channels of one group are not used.
#[test]
fn unused_channel_groups() {
    let fields = Fields {
        residue_type: 2,
        groups: &[1, 0],
        ..FIELDS
    };
    check(fields, expected!("unused_groups"));
}

/// The heights of a line are limited to the valid range.
#[test]
fn large_heights() {
    let mut codebooks = CODEBOOKS.to_vec();
    codebooks[3] = Codebook {
        dimensions: 1,
        lens: &[8; 256],
        vectors: Vectors::None,
    };
    codebooks[4] = codebooks[3];
    for multiplier in 1..=4 {
        let fields = Fields {
            codebooks: &codebooks,
            multiplier,
            ..FIELDS
        };
        let file = fields
            .stream(random_packets(true))
            .to_file(Options::default());
        assert!(decode(&file).iter().all(|sample| sample.is_finite()));
    }
}

#[test]
fn reserved_floor_codebook() {
    let fields = Fields {
        filter_order: Some(7),
        channel_count: 1,
        ..FIELDS
    };
    let mut packets = random_packets(true);
    packets[3] = BitWriter::default()
        .write(0b00, 2)
        .write(100, 7)
        .write(3, 2)
        .to_bytes();
    let file = fields.stream(packets).to_file(Options::default());
    let mut decoder = Decoder::new(SliceReader::new(&file)).unwrap();
    let mut positions = Vec::new();
    for _ in 0..5 {
        let (_, error) = decode_with(&mut decoder, 100);
        assert_eq!(
            error.unwrap().to_string(),
            "the file is invalid: a floor has an invalid codebook"
        );
        positions.push(decoder.position());
    }
    assert!(positions[0].get() > 0);
    assert_eq!(positions, [positions[0]; 5], "the packet is not skipped");
}

/// Returns the error for a setup header that is changed.
fn setup_error(fields: Fields<'_>, change: impl Fn(&mut BitWriter)) -> Option<String> {
    let mut stream = fields.stream(random_packets(true));
    let mut bits = fields.setup_header();
    change(&mut bits);
    stream.headers[2] = bits.to_bytes();
    let file = stream.to_file(Options::default());
    Decoder::new(SliceReader::new(&file))
        .err()
        .map(|error| error.to_string())
}

#[test]
fn invalid_codebooks() {
    let error = |codebook| {
        let mut codebooks = CODEBOOKS.to_vec();
        codebooks.push(codebook);
        setup_error(
            Fields {
                codebooks: &codebooks,
                ..FIELDS
            },
            |_| {},
        )
    };
    let valid = CODEBOOKS[1];
    assert_eq!(error(valid), None);
    let reason = |codebook| {
        let error = error(codebook).unwrap();
        error.split_once(": ").unwrap().1.to_owned()
    };
    let few = Codebook {
        lens: &[2, 2, 2],
        ..valid
    };
    assert_eq!(reason(few), "a codebook has too few codes");
    let many = Codebook {
        lens: &[2, 2, 2, 2, 2],
        ..valid
    };
    assert_eq!(reason(many), "a codebook has too many codes");
    let single = Codebook {
        lens: &[0, 2],
        ..valid
    };
    assert_eq!(reason(single), "a codebook has too few codes");
    let mut lens: Vec<_> = (1..=33).collect();
    lens.push(33);
    let long = Codebook {
        lens: &lens,
        ..valid
    };
    assert_eq!(reason(long), "a codebook has invalid code lengths");
    let empty = Codebook {
        dimensions: 0,
        ..valid
    };
    assert_eq!(reason(empty), "a codebook has no dimensions");
    // The vectors of this small codebook would need 100 MB.
    let large = Codebook {
        dimensions: 65_535,
        lens: &[9; 512],
        vectors: Vectors::Lattice(&[1]),
    };
    assert_eq!(reason(large), "the codebooks are too large");
}

#[test]
fn invalid_setup_headers() {
    let error = |fields| setup_error(fields, |_| {});
    assert_eq!(error(FIELDS), None);
    let invalid = |reason: &str| Some(format!("the file is invalid: {reason}"));

    let fields = Fields {
        residue_type: 3,
        ..FIELDS
    };
    assert_eq!(error(fields), invalid("a residue has an unknown type"));
    let fields = Fields {
        partition_len: 15,
        ..FIELDS
    };
    assert_eq!(
        error(fields),
        invalid("a residue has an invalid vector size")
    );
    let fields = Fields {
        filter_order: Some(0),
        ..FIELDS
    };
    assert_eq!(error(fields), invalid("a floor has no size"));
    let fields = Fields {
        codebooks: &CODEBOOKS[..4],
        ..FIELDS
    };
    assert_eq!(error(fields), invalid("a codebook does not exist"));
    for couplings in [&[[1, 1]], &[[0, 3]]] {
        let fields = Fields {
            couplings,
            channel_count: 3,
            ..FIELDS
        };
        assert_eq!(error(fields), invalid("a mapping has an invalid channel"));
    }
    let mut codebooks = CODEBOOKS.to_vec();
    codebooks[0].dimensions = 3;
    let fields = Fields {
        codebooks: &codebooks,
        ..FIELDS
    };
    assert_eq!(error(fields), invalid("a residue has too many classes"));
    let mut codebooks = CODEBOOKS.to_vec();
    codebooks[2].vectors = Vectors::None;
    let fields = Fields {
        codebooks: &codebooks,
        ..FIELDS
    };
    assert_eq!(
        error(fields),
        invalid("a residue has a codebook without vectors")
    );
    let mut codebooks = CODEBOOKS.to_vec();
    codebooks[5].vectors = Vectors::None;
    let fields = Fields {
        codebooks: &codebooks,
        filter_order: Some(2),
        ..FIELDS
    };
    assert_eq!(
        error(fields),
        invalid("a floor has a codebook without vectors")
    );

    let without_end = |bits: &mut BitWriter| *bits.0.last_mut().unwrap() = false;
    let incomplete = invalid("a header is incomplete");
    assert_eq!(setup_error(FIELDS, without_end), incomplete);
    let len = FIELDS.setup_header().0.len();
    for len in (56..len).step_by(8) {
        assert_eq!(setup_error(FIELDS, |bits| bits.0.truncate(len)), incomplete);
    }
}
