//! Which short runs of bytes a command has, so that a guard whose words
//! can't be in it is passed over without looking. A step meets every guard
//! of every memory, and nearly all of them name something else.

use super::line::Word;

/// The bits a run is spread over, and the most kept for a command: enough
/// that the runs of a long text fill a small part of them.
const MAX_BITS: usize = 1 << 16;

/// The fewest bits kept for a command: an ordinary one has some tens of
/// runs, and a long chain clears this many for each of its commands.
const MIN_BITS: usize = 1 << 11;

/// The bits kept for each byte of a command's words, between those two.
const BITS_PER_BYTE: usize = 16;

/// The runs of two and of three bytes in a command's folded words. Two runs
/// may share a bit, so a hit says "maybe" and a miss says "no".
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Seen(Vec<u64>);

impl Seen {
    pub(super) fn of<'a>(words: impl Iterator<Item = Word<'a>> + Clone) -> Self {
        let bytes: usize = words.clone().map(|word| word.text.len()).sum();
        let bits = (bytes * BITS_PER_BYTE).clamp(MIN_BITS, MAX_BITS);
        let bits = bits.next_power_of_two();
        let mut seen = Self(vec![0; bits / u64::BITS as usize]);
        for word in words {
            for run in runs(&fold(word.text)) {
                let (at, bit) = seen.place(run);
                seen.0[at] |= bit;
            }
        }
        seen
    }

    /// Whether the command may have all of `runs`.
    pub(super) fn may_have(&self, runs: &[usize]) -> bool {
        runs.iter().all(|&run| {
            let (at, bit) = self.place(run);
            self.0[at] & bit != 0
        })
    }

    /// The bit of a run, whose number is below [`MAX_BITS`].
    fn place(&self, run: usize) -> (usize, u64) {
        let bits = u64::BITS as usize;
        let run = run % (self.0.len() * bits);
        (run / bits, 1 << (run % bits))
    }
}

/// `text` as words are compared, one letter at a time ([`folded`]).
pub(super) fn fold(text: &str) -> String {
    text.chars().flat_map(folded).collect()
}

/// `c` as it is compared: in lower case, with the form Greek gives its sigma
/// at a word's end as any other, and what parts the folders of a path the
/// same on every system.
pub(super) fn folded(c: char) -> impl Iterator<Item = char> {
    c.to_lowercase().map(|c| match c {
        'ς' => 'σ',
        '\\' => '/',
        c => c,
    })
}

/// The runs in a folded text, each as a number below [`MAX_BITS`], spread
/// so that few share one.
pub(super) fn runs(folded: &str) -> impl Iterator<Item = usize> {
    let spread = |run: u32| {
        let shift = u32::BITS - MAX_BITS.trailing_zeros();
        (run.wrapping_mul(0x9E37_79B1) >> shift) as usize
    };
    let bytes = folded.as_bytes();
    // A run of three never starts with 0, so it is no run of two.
    let pairs = bytes.windows(2).map(|run| [0, 0, run[0], run[1]]);
    let threes = bytes.windows(3).map(|run| [0, run[0], run[1], run[2]]);
    pairs
        .chain(threes)
        .map(move |run| spread(u32::from_be_bytes(run)))
}
