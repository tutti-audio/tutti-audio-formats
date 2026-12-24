//! Base64, which represents bytes as text (RFC 4648, section 4).

use alloc::string::String;
use alloc::vec::Vec;

/// The character for each 6-bit number.
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encodes `bytes`, with padding and without line feeds.
pub(crate) fn encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let byte = |index| u32::from(group.get(index).copied().unwrap_or(0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        for index in 0..4 {
            text.push(if index <= group.len() {
                char::from(ALPHABET[(bits >> (18 - 6 * index) & 0x3F) as usize])
            } else {
                '='
            });
        }
    }
    text
}

/// Decodes `text`, or returns `None` if it is not valid.
pub(crate) fn decode(text: &str) -> Option<Vec<u8>> {
    let (groups, []) = text.as_bytes().as_chunks::<4>() else {
        return None;
    };
    let mut bytes = Vec::with_capacity(groups.len() * 3);
    for (index, group) in groups.iter().enumerate() {
        // Only the last group can have padding.
        let characters = match group {
            [first, second, b'=', b'='] if index + 1 == groups.len() => &[*first, *second][..],
            [first, second, third, b'='] if index + 1 == groups.len() => {
                &[*first, *second, *third][..]
            }
            _ => &group[..],
        };
        let mut bits = 0;
        for (index, &character) in characters.iter().enumerate() {
            bits |= number(character)? << (18 - 6 * index);
        }
        bytes.extend_from_slice(&bits.to_be_bytes()[1..characters.len()]);
    }
    Some(bytes)
}

/// Returns the 6-bit number of a character.
fn number(character: u8) -> Option<u32> {
    let number = match character {
        b'A'..=b'Z' => character - b'A',
        b'a'..=b'z' => character - b'a' + 26,
        b'0'..=b'9' => character - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    };
    Some(u32::from(number))
}
