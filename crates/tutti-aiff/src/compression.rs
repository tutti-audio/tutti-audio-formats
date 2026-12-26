//! Decoding of compressed samples.

use tutti_audio_file::ima_adpcm::ImaAdpcm;

/// A compression format, whose samples are decoded as `i16`.
///
/// All of them are *lossy*: the decoded samples are only close to the ones that were recorded.
/// A-law and µ-law keep more detail for quiet samples. ADPCM stores the differences between
/// samples, in *packets* that can each be decoded on their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Compression {
    /// The A-law of Recommendation ITU-T G.711, with 8 bits per sample. The compression type is
    /// `alaw` or `ALAW`.
    ALaw,
    /// The µ-law of Recommendation ITU-T G.711, with 8 bits per sample. The compression type is
    /// `ulaw` or `ULAW`.
    MuLaw,
    /// The adaptive differential PCM (ADPCM) of the Interactive Multimedia Association, with 4 bits
    /// per sample. The compression type is `ima4`.
    ImaAdpcm,
}

/// The number of frames in a packet of IMA ADPCM.
pub(crate) const FRAMES_PER_PACKET: usize = 64;
/// The size of a packet of IMA ADPCM for each channel, in bytes.
pub(crate) const PACKET_LEN: usize = 34;

/// Decodes a packet of IMA ADPCM, which has the samples of one channel.
///
/// Returns `None` if the state at its start is not valid.
pub(crate) fn decode_packet(packet: &[u8; PACKET_LEN]) -> Option<[i16; FRAMES_PER_PACKET]> {
    let mut decoder = packet_decoder(packet)?;
    Some(core::array::from_fn(|index| {
        // The low half of each byte is first.
        decoder.decode((packet[2 + index / 2] >> (index % 2 * 4)).into())
    }))
}

/// Returns whether the state at the start of a packet of IMA ADPCM is valid.
pub(crate) fn is_valid_packet(packet: &[u8; PACKET_LEN]) -> bool {
    packet_decoder(packet).is_some()
}

/// Returns the decoder with the state at the start of a packet.
///
/// The first 9 bits are the most significant ones of the sample before the first one of the packet.
/// The others are the index of its step size.
fn packet_decoder(packet: &[u8; PACKET_LEN]) -> Option<ImaAdpcm> {
    let state = u16::from_be_bytes([packet[0], packet[1]]);
    ImaAdpcm::new((state & 0xFF80).cast_signed(), (state & 0x7F) as u8, 4)
}
