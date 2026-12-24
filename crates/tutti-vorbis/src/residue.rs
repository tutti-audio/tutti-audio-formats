//! Residues, the fine detail of a spectrum (Vorbis I specification, section 8).

use crate::bit_reader::{BitReader, EndOfPacket};
use crate::codebook::Codebook;
use crate::setup::{SetupError, codebook_index};
use alloc::vec::Vec;

/// The number of times that a residue is refined.
const PASS_COUNT: usize = 8;

/// The order of the elements in a residue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Order {
    /// Type 0: the elements of the vectors in a partition alternate.
    Interleaved,
    /// Type 1: the vectors in a partition follow each other.
    Consecutive,
    /// Type 2: as type 1, but the elements of all channels alternate.
    InterleavedChannels,
}

/// The configuration of a residue.
#[derive(Debug)]
pub(crate) struct Residue {
    order: Order,
    /// The range of the elements that are stored.
    start: usize,
    end: usize,
    partition_len: usize,
    /// The codebook of the classes. Each code contains the classes of several partitions.
    class_codebook: usize,
    /// The codebook for each class and pass.
    codebooks: Vec<[Option<usize>; PASS_COUNT]>,
}

/// Memory that is reused for each packet.
#[derive(Debug, Default)]
pub(crate) struct ResidueBuffers {
    /// The classes of the partitions of each channel.
    classes: Vec<Vec<u8>>,
    /// The elements of all channels.
    interleaved: Vec<f32>,
}

impl Residue {
    /// Reads the configuration from the setup header (section 8.6.1).
    pub(crate) fn read(
        bits: &mut BitReader<'_>,
        codebooks: &[Codebook],
    ) -> Result<Self, SetupError> {
        let order = match bits.read(16)? {
            0 => Order::Interleaved,
            1 => Order::Consecutive,
            2 => Order::InterleavedChannels,
            _ => return Err(SetupError::Invalid("a residue has an unknown type")),
        };
        let start = bits.read_index(24)?;
        let end = bits.read_index(24)?;
        let partition_len = bits.read_index(24)? + 1;
        let class_count = bits.read_index(6)? + 1;
        let class_codebook = codebook_index(bits, codebooks)?;
        let is_used = (0..class_count)
            .map(|_| {
                let low = bits.read(3)?;
                let high = if bits.read_flag()? { bits.read(5)? } else { 0 };
                Ok(high << 3 | low)
            })
            .collect::<Result<Vec<_>, EndOfPacket>>()?;
        let mut residue_codebooks = Vec::with_capacity(class_count);
        for is_used in is_used {
            let mut passes = [None; PASS_COUNT];
            for (pass, codebook) in passes.iter_mut().enumerate() {
                if is_used >> pass & 1 != 0 {
                    let index = codebook_index(bits, codebooks)?;
                    if !codebooks[index].has_vectors() {
                        return Err(SetupError::Invalid(
                            "a residue has a codebook without vectors",
                        ));
                    }
                    if !partition_len.is_multiple_of(codebooks[index].dimensions()) {
                        return Err(SetupError::Invalid("a residue has an invalid vector size"));
                    }
                    *codebook = Some(index);
                }
            }
            residue_codebooks.push(passes);
        }
        let classes = &codebooks[class_codebook];
        let has_all_classes = u32::try_from(classes.dimensions())
            .ok()
            .and_then(|dimensions| class_count.checked_pow(dimensions))
            .is_some_and(|count| count <= classes.entry_count());
        if !has_all_classes {
            return Err(SetupError::Invalid("a residue has too many classes"));
        }
        Ok(Self {
            order,
            start,
            end,
            partition_len,
            class_codebook,
            codebooks: residue_codebooks,
        })
    }

    /// Reads the residues of a group of channels (section 8.6.2).
    ///
    /// `spectra` has the spectrum of every channel, which is zero, and `channels` are those of the
    /// group with whether they are used. If the packet ends, the rest of the residues is zero.
    pub(crate) fn decode(
        &self,
        bits: &mut BitReader<'_>,
        codebooks: &[Codebook],
        spectra: &mut [Vec<f32>],
        channels: &[(usize, bool)],
        buffers: &mut ResidueBuffers,
    ) {
        if !channels.iter().any(|&(_, is_used)| is_used) {
            return;
        }
        let ResidueBuffers {
            classes,
            interleaved,
        } = buffers;
        if self.order != Order::InterleavedChannels {
            let mut spectra: Vec<_> = spectra
                .iter_mut()
                .enumerate()
                .filter(|&(channel, _)| channels.contains(&(channel, true)))
                .map(|(_, spectrum)| &mut spectrum[..])
                .collect();
            // The packet can end anywhere.
            let _ = self.decode_vectors(bits, codebooks, &mut spectra, classes);
            return;
        }
        let len = channels
            .first()
            .map_or(0, |&(channel, _)| spectra[channel].len());
        interleaved.clear();
        interleaved.resize(len * channels.len(), 0.0);
        let _ = self.decode_vectors(bits, codebooks, &mut [&mut interleaved[..]], classes);
        if let [(first, _), (second, _)] = *channels
            && let Ok([first, second]) = spectra.get_disjoint_mut([first, second])
        {
            let elements = interleaved.as_chunks::<2>().0;
            for ((first, second), element) in first.iter_mut().zip(second).zip(elements) {
                [*first, *second] = *element;
            }
            return;
        }
        for (index, &(channel, _)) in channels.iter().enumerate() {
            let elements = interleaved.iter().skip(index).step_by(channels.len());
            for (output, element) in spectra[channel].iter_mut().zip(elements) {
                *output = *element;
            }
        }
    }

    fn decode_vectors(
        &self,
        bits: &mut BitReader<'_>,
        codebooks: &[Codebook],
        vectors: &mut [&mut [f32]],
        classes: &mut Vec<Vec<u8>>,
    ) -> Result<(), EndOfPacket> {
        let len = vectors.first().map_or(0, |vector| vector.len());
        let start = self.start.min(len);
        let partition_count = self.end.min(len).saturating_sub(start) / self.partition_len;
        let class_codebook = &codebooks[self.class_codebook];
        let class_count = self.codebooks.len();
        classes.resize_with(classes.len().max(vectors.len()), Vec::new);
        for classes in classes.iter_mut() {
            classes.clear();
            classes.resize(partition_count, 0);
        }
        for pass in 0..PASS_COUNT {
            for first in (0..partition_count).step_by(class_codebook.dimensions()) {
                let partitions = first..partition_count.min(first + class_codebook.dimensions());
                if pass == 0 {
                    for classes in &mut classes[..vectors.len()] {
                        let mut code = class_codebook.read_number(bits)?;
                        for dimension in (0..class_codebook.dimensions()).rev() {
                            if let Some(class) = classes.get_mut(first + dimension) {
                                *class = (code % class_count) as u8;
                            }
                            code /= class_count;
                        }
                    }
                }
                for partition in partitions {
                    let start = start + partition * self.partition_len;
                    for (vector, classes) in vectors.iter_mut().zip(&*classes) {
                        let class = usize::from(classes[partition]);
                        if let Some(index) = self.codebooks[class][pass] {
                            let partition = &mut vector[start..start + self.partition_len];
                            self.decode_partition(bits, &codebooks[index], partition)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Adds the vectors of one partition to its elements.
    #[inline]
    fn decode_partition(
        &self,
        bits: &mut BitReader<'_>,
        codebook: &Codebook,
        partition: &mut [f32],
    ) -> Result<(), EndOfPacket> {
        if self.order == Order::Interleaved {
            let vector_count = partition.len() / codebook.dimensions();
            for index in 0..vector_count {
                let vector = codebook.read_vector(bits)?;
                let elements = partition[index..].iter_mut().step_by(vector_count);
                for (element, addend) in elements.zip(vector) {
                    *element += addend;
                }
            }
        } else {
            // The compiler creates faster code for a fixed size.
            match codebook.dimensions() {
                1 => codebook.add_vectors(bits, partition.as_chunks_mut::<1>().0)?,
                2 => codebook.add_vectors(bits, partition.as_chunks_mut::<2>().0)?,
                4 => codebook.add_vectors(bits, partition.as_chunks_mut::<4>().0)?,
                8 => codebook.add_vectors(bits, partition.as_chunks_mut::<8>().0)?,
                dimensions => {
                    for elements in partition.chunks_exact_mut(dimensions) {
                        let vector = codebook.read_vector(bits)?;
                        for (element, addend) in elements.iter_mut().zip(vector) {
                            *element += addend;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
