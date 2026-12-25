//! Encoding of residues of type 1 (Vorbis I specification, section 8).

use alloc::vec;
use alloc::vec::Vec;

use crate::bit_writer::BitWriter;
use crate::codebook_builder::{CodebookBuilder, Lattice};

/// The largest magnitude of an element that the classes can store.
pub(crate) const MAX_MAGNITUDE: i32 = 4 * (1 + 9 + 81 + 729 + 6561);
/// The maximum number of classes in one code.
const MAX_CLASS_DIMENSIONS: usize = 4;

/// How the elements of a partition are stored.
#[derive(Debug)]
struct Class {
    /// The maximum magnitude of an element.
    max: i32,
    /// The maximum sum of all magnitudes, for each 16 elements.
    max_sum: i32,
    /// The vectors that are added, starting with the largest steps.
    passes: &'static [Lattice],
}

const fn lattice(radius: i32, step: i32, dimensions: usize) -> Lattice {
    Lattice {
        radius,
        step,
        dimensions,
    }
}

/// The classes in ascending order. Each partition has the first one that can store it.
const CLASSES: [Class; 10] = {
    const fn class(max: i32, max_sum: i32, passes: &'static [Lattice]) -> Class {
        Class {
            max,
            max_sum,
            passes,
        }
    }
    const LAST: Lattice = lattice(4, 1, 2);
    [
        class(0, 0, &[]),
        class(1, 2, &[lattice(1, 1, 4)]),
        class(1, i32::MAX, &[lattice(1, 1, 4)]),
        class(2, i32::MAX, &[lattice(2, 1, 2)]),
        class(4, i32::MAX, &[LAST]),
        class(13, i32::MAX, &[lattice(1, 9, 4), LAST]),
        class(40, i32::MAX, &[lattice(4, 9, 2), LAST]),
        class(364, i32::MAX, &[lattice(4, 81, 2), lattice(4, 9, 2), LAST]),
        class(
            3280,
            i32::MAX,
            &[
                lattice(4, 729, 2),
                lattice(4, 81, 2),
                lattice(4, 9, 2),
                LAST,
            ],
        ),
        class(
            MAX_MAGNITUDE,
            i32::MAX,
            &[
                lattice(4, 6561, 2),
                lattice(4, 729, 2),
                lattice(4, 81, 2),
                lattice(4, 9, 2),
                LAST,
            ],
        ),
    ]
};

/// The multiple of its step that a vector of `lattice` has for `element`.
///
/// The vectors with larger steps store the rest.
fn digit(element: i32, lattice: Lattice) -> i32 {
    // Steps are powers of 9, and each step stores the digits from -4 to 4.
    let half = lattice.step / 2;
    let rounded = (element + element.signum() * half) / lattice.step;
    let digit = rounded % 9;
    match digit {
        5.. => digit - 9,
        ..=-5 => digit + 9,
        _ => digit,
    }
}

/// How numbers are counted.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Weights {
    /// The count of a number that does not occur.
    pub(crate) initial: u64,
    /// The increase of the count for each time that a number occurs.
    pub(crate) weight: u64,
}

impl Weights {
    /// Returns the weights for codebooks that do or do not need codes for numbers that have not
    /// occurred.
    pub(crate) fn new(allows_others: bool) -> Self {
        if allows_others {
            // A number that has not occurred is less likely than one that has occurred once.
            Self {
                initial: 1,
                weight: 8,
            }
        } else {
            Self {
                initial: 0,
                weight: 1,
            }
        }
    }
}

/// The residues of all blocks of one size.
#[derive(Debug)]
pub(crate) struct ResidueBuilder {
    partition_len: usize,
    /// The number of partitions that are stored. The others are zero in all blocks.
    partition_count: usize,
    /// The classes that occur.
    classes: Vec<usize>,
    class_codebook: CodebookBuilder,
    class_dimensions: usize,
    /// The codebook of each pass, for each class in `classes`.
    codebooks: Vec<Vec<CodebookBuilder>>,
}

impl ResidueBuilder {
    /// Creates the codebooks for the residues `vectors`. Their length is a multiple of
    /// `partition_len`, and the elements after it are zero.
    ///
    /// Without `other_len`, only these residues can be written. With it, the codebooks also have
    /// codes for all others that have `other_len` elements.
    ///
    /// Returns `None` if all elements are zero and no others can be written.
    pub(crate) fn new<'a>(
        partition_len: usize,
        vectors: impl Iterator<Item = &'a [i32]> + Clone,
        other_len: Option<usize>,
    ) -> Option<Self> {
        let last = || {
            let last = |vector: &[i32]| vector.iter().rposition(|&element| element != 0);
            vectors.clone().filter_map(last).max()
        };
        let end = match other_len {
            Some(len) => len,
            None => last()? + 1,
        };
        let Weights { initial, weight } = Weights::new(other_len.is_some());
        let partition_count = end.div_ceil(partition_len);
        let mut class_counts = [initial; CLASSES.len()];
        let mut counts = CLASSES.each_ref().map(|class| {
            let counts = |lattice: &Lattice| vec![initial; lattice.entry_count()];
            class.passes.iter().map(counts).collect::<Vec<_>>()
        });
        let mut all_classes = Vec::new();
        for vector in vectors {
            for index in 0..partition_count {
                let partition = partition(vector, index, partition_len);
                let class = class_of(partition);
                all_classes.push(class);
                class_counts[class] += weight;
                for (lattice, counts) in CLASSES[class].passes.iter().zip(&mut counts[class]) {
                    for number in numbers(partition, *lattice) {
                        counts[number] += weight;
                    }
                }
            }
        }
        let classes: Vec<_> = (0..CLASSES.len())
            .filter(|&class| class_counts[class] > 0)
            .collect();
        let codebooks = classes
            .iter()
            .map(|&class| {
                let passes = CLASSES[class].passes.iter().zip(&counts[class]);
                passes
                    .map(|(&lattice, counts)| CodebookBuilder::with_lattice(lattice, counts))
                    .collect()
            })
            .collect();

        let index_of = |class| classes.iter().position(|&other| other == class);
        let indices: Vec<_> = all_classes.into_iter().filter_map(index_of).collect();
        let (class_dimensions, class_codebook, _) = (1..=MAX_CLASS_DIMENSIONS)
            .map(|dimensions| {
                let mut counts = vec![initial; classes.len().pow(dimensions as u32)];
                for vector in indices.chunks_exact(partition_count) {
                    for group in vector.chunks(dimensions) {
                        counts[class_number(group, dimensions, classes.len())] += weight;
                    }
                }
                let codebook = CodebookBuilder::new(dimensions, &counts);
                let cost = codebook.cost(&counts);
                (dimensions, codebook, cost)
            })
            .min_by_key(|&(_, _, cost)| cost)?;
        Some(Self {
            partition_len,
            partition_count,
            classes,
            class_codebook,
            class_dimensions,
            codebooks,
        })
    }

    /// Writes a configuration without elements, with a codebook that exists.
    pub(crate) fn write_empty(bits: &mut BitWriter, codebook: usize) {
        bits.write(1, 16);
        bits.write(0, 24);
        bits.write(0, 24);
        bits.write(0, 24);
        bits.write(0, 6);
        bits.write(codebook as u32, 8);
        bits.write(0, 3 + 1);
    }

    /// Returns the codebooks in the order that [`write`](Self::write) refers to.
    pub(crate) fn codebooks(&self) -> impl Iterator<Item = &CodebookBuilder> {
        core::iter::once(&self.class_codebook).chain(self.codebooks.iter().flatten())
    }

    /// Writes the configuration to the setup header (section 8.6.1), with the index of the first
    /// codebook.
    pub(crate) fn write(&self, bits: &mut BitWriter, first_codebook: usize) {
        bits.write(1, 16); // The type.
        bits.write(0, 24);
        bits.write((self.partition_count * self.partition_len) as u32, 24);
        bits.write(self.partition_len as u32 - 1, 24);
        bits.write(self.classes.len() as u32 - 1, 6);
        bits.write(first_codebook as u32, 8);
        for codebooks in &self.codebooks {
            // One bit for each pass that has a codebook.
            let passes = (1u32 << codebooks.len()) - 1;
            bits.write(passes & 7, 3);
            bits.write_flag(passes > 7);
            if passes > 7 {
                bits.write(passes >> 3, 5);
            }
        }
        let count = self.codebooks.iter().flatten().count();
        for index in 0..count {
            bits.write((first_codebook + 1 + index) as u32, 8);
        }
    }

    /// Writes the residues of a block (section 8.6.2).
    pub(crate) fn write_vectors(&self, bits: &mut BitWriter, vectors: &[&[i32]]) {
        let classes: Vec<Vec<usize>> = vectors
            .iter()
            .map(|vector| {
                (0..self.partition_count)
                    .map(|index| class_of(partition(vector, index, self.partition_len)))
                    .filter_map(|class| self.classes.iter().position(|&other| other == class))
                    .collect()
            })
            .collect();
        let pass_count = self.codebooks.iter().map(Vec::len).max().unwrap_or(0);
        for pass in 0..pass_count {
            for first in (0..self.partition_count).step_by(self.class_dimensions) {
                let partitions = first..self.partition_count.min(first + self.class_dimensions);
                if pass == 0 {
                    for classes in &classes {
                        let group = &classes[partitions.clone()];
                        let number = class_number(group, self.class_dimensions, self.classes.len());
                        self.class_codebook.write_number(bits, number);
                    }
                }
                for index in partitions {
                    for (vector, classes) in vectors.iter().zip(&classes) {
                        let class = classes[index];
                        let lattices = CLASSES[self.classes[class]].passes;
                        let mut passes = self.codebooks[class].iter().zip(lattices);
                        if let Some((codebook, &lattice)) = passes.nth(pass) {
                            let partition = partition(vector, index, self.partition_len);
                            for number in numbers(partition, lattice) {
                                codebook.write_number(bits, number);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Returns a partition of `vector`, which is empty if it is after the end.
fn partition(vector: &[i32], index: usize, partition_len: usize) -> &[i32] {
    let start = (index * partition_len).min(vector.len());
    let end = (start + partition_len).min(vector.len());
    &vector[start..end]
}

/// Returns the index of the first class that can store a partition. An empty one is zero.
fn class_of(partition: &[i32]) -> usize {
    let max = partition.iter().map(|element| element.abs()).max();
    let sum: i32 = partition.iter().map(|element| element.abs()).sum();
    let sum = sum * 16 / partition.len().max(1) as i32;
    CLASSES
        .iter()
        .position(|class| max <= Some(class.max) && sum <= class.max_sum)
        .expect("the last class can store all elements")
}

/// Returns the numbers of the vectors of a partition.
fn numbers(partition: &[i32], lattice: Lattice) -> impl Iterator<Item = usize> {
    partition
        .chunks_exact(lattice.dimensions)
        .map(move |vector| lattice.number(vector.iter().map(|&element| digit(element, lattice))))
}

/// Returns the number that stores the classes of adjacent partitions. Missing ones are 0.
fn class_number(classes: &[usize], dimensions: usize, class_count: usize) -> usize {
    (0..dimensions).fold(0, |number, index| {
        number * class_count + classes.get(index).unwrap_or(&0)
    })
}
