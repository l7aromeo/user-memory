//! Which short runs of bytes a command has, so that a guard whose words
//! can't be in it is passed over without looking. A step meets every guard
//! of every memory, and nearly all of them name something else.

use super::line::Word;

/// The bits kept for a command: enough that the runs of a long text fill a
/// small part of them, and few enough to clear for each command of a long
/// chain.
const BITS: usize = 1 << 16;

/// The runs of two and of three bytes in a command's words, whatever their
/// letter case. Two runs may share a bit, so a hit says "maybe" and a miss
/// says "no".
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Seen(Vec<u64>);

impl Seen {
    pub(super) fn of<'a>(words: impl Iterator<Item = Word<'a>>) -> Self {
        let mut seen = vec![0; BITS / u64::BITS as usize];
        for word in words {
            for bit in runs(&fold(word.text)) {
                seen[bit / u64::BITS as usize] |= 1 << (bit % u64::BITS as usize);
            }
        }
        Self(seen)
    }

    /// Whether the command may have all of `runs`.
    pub(super) fn may_have(&self, runs: &[usize]) -> bool {
        let mut runs = runs.iter();
        runs.all(|bit| self.0[bit / u64::BITS as usize] & 1 << (bit % u64::BITS as usize) != 0)
    }
}

/// `text` as words are compared, one letter at a time: in lower case, with
/// the form Greek gives its sigma at a word's end as any other.
pub(super) fn fold(text: &str) -> String {
    let lower = text.chars().flat_map(char::to_lowercase);
    lower.map(|c| if c == 'ς' { 'σ' } else { c }).collect()
}

/// The bits of the runs in a folded text.
pub(super) fn runs(folded: &str) -> impl Iterator<Item = usize> {
    let bytes = folded.as_bytes();
    let pairs = bytes
        .windows(2)
        .map(|run| usize::from(run[0]) << 8 | usize::from(run[1]));
    // Spread, so that runs of three share bits with few others.
    let threes = bytes.windows(3).map(|run| {
        let run = u32::from_be_bytes([0, run[0], run[1], run[2]]);
        (run.wrapping_mul(0x9E37_79B1) >> (u32::BITS - BITS.trailing_zeros())) as usize
    });
    pairs.chain(threes)
}
