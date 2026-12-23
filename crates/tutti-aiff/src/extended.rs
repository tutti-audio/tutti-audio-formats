//! Conversion of 80-bit extended precision floats, the format of an AIFF sample rate.
//!
//! An extended float has a sign bit, a 15-bit exponent with a bias of 16383, and a 64-bit
//! significand whose integer bit is explicit.

const EXTENDED_BIAS: u16 = 16383;
const F64_BIAS: u16 = 1023;
/// The number of fraction bits in an `f64`.
const F64_FRACTION_BITS: u32 = 52;

/// Encodes a value as an extended float, which represents every `f64` exactly.
///
/// Returns `None` unless `value` is positive and normal.
pub(crate) fn encode(value: f64) -> Option<[u8; 10]> {
    if !value.is_normal() || value.is_sign_negative() {
        return None;
    }
    let bits = value.to_bits();
    let exponent = (bits >> F64_FRACTION_BITS) as u16 + (EXTENDED_BIAS - F64_BIAS);
    let significand = 1 << 63 | bits << (63 - F64_FRACTION_BITS);
    let mut bytes = [0; 10];
    bytes[..2].copy_from_slice(&exponent.to_be_bytes());
    bytes[2..].copy_from_slice(&u64::to_be_bytes(significand));
    Some(bytes)
}

/// Decodes an extended float, rounding it to the nearest `f64`.
///
/// Returns `None` unless the value is positive and in the range of a normal `f64`.
pub(crate) fn decode(bytes: [u8; 10]) -> Option<f64> {
    let [exponent_high, exponent_low, significand @ ..] = bytes;
    let exponent = i32::from(u16::from_be_bytes([exponent_high, exponent_low]));
    let significand = u64::from_be_bytes(significand);
    // The sign bit is the most significant bit of `exponent`, so a negative value is out of range.
    // The value is `significand * 2^-63 * 2^(exponent - bias)`.
    let scale_exponent = exponent - i32::from(EXTENDED_BIAS) + i32::from(F64_BIAS);
    if !(1..=2046).contains(&scale_exponent) {
        return None;
    }
    let scale = f64::from_bits((scale_exponent as u64) << F64_FRACTION_BITS);
    let fraction = significand as f64 / (1u64 << 63) as f64;
    Some(fraction * scale).filter(|value| value.is_normal())
}
