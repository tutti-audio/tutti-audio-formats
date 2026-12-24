//! Tests of the longest Huffman codes.

use crate::decode;
use crate::frame::{Format, Mode, Random};

const FRAME_COUNT: usize = 50;
const PAIR_COUNT: u32 = 100;

/// The lengths and the codes of the pairs (0, 0), (15, 14) and (15, 12) in two tables of the standard.
/// Table 13 has the longest codes of all tables.
const TABLE_13: (u32, [(u32, u32); 3]) = (13, [(1, 1), (19, 0), (19, 1)]);
const TABLE_15: (u32, [(u32, u32); 3]) = (15, [(3, 7), (13, 2), (13, 8)]);

/// Appends the lowest `len` bits of `value`.
fn push(bits: &mut Vec<bool>, value: u32, len: u32) {
    bits.extend((0..len).rev().map(|bit| value >> bit & 1 != 0));
}

fn to_bytes(bits: &[bool]) -> impl Iterator<Item = u8> {
    bits.chunks(8).map(|bits| {
        let byte = |byte, &bit| byte << 1 | u8::from(bit);
        bits.iter().fold(0, byte) << (8 - bits.len())
    })
}

/// Creates a file with the same random values for each table.
fn file((table, codes): (u32, [(u32, u32); 3])) -> Vec<u8> {
    let format = Format {
        mode: Mode::Mono,
        bit_rate: 9,
        ..Format::DEFAULT
    };
    let mut random = Random(7);
    let mut file = Vec::new();
    for _ in 0..FRAME_COUNT {
        let (mut side_info, mut data) = (Vec::new(), Vec::new());
        // No data of previous frames, and no shared scale factors.
        push(&mut side_info, 0, 9 + 5 + 4);
        for _ in 0..2 {
            let start = data.len();
            for _ in 0..PAIR_COUNT {
                // Half of the codes are short, so that the long ones start at any bit.
                let pair = [0, 0, 1, 2][random.below(4) as usize];
                let (len, code) = codes[pair];
                push(&mut data, code, len);
                if pair != 0 {
                    // The signs.
                    push(&mut data, random.below(4), 2);
                }
            }
            push(&mut side_info, (data.len() - start) as u32, 12);
            push(&mut side_info, PAIR_COUNT, 9);
            // The gain.
            push(&mut side_info, 150, 8);
            push(&mut side_info, 0, 4 + 1);
            push(&mut side_info, table << 10 | table << 5 | table, 15);
            push(&mut side_info, 0, 4 + 3 + 3);
        }
        let mut frame = format.header().to_vec();
        frame.extend(to_bytes(&side_info).chain(to_bytes(&data)));
        assert!(frame.len() <= format.frame_len());
        frame.resize(format.frame_len(), 0);
        file.extend(frame);
    }
    file
}

/// The samples do not depend on the table that the values are stored with.
#[test]
fn longest_codes() {
    let samples = decode(&file(TABLE_13));
    assert!(samples.iter().any(|&sample| sample != 0.0));
    assert!(samples == decode(&file(TABLE_15)));
}
