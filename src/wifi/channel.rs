//! Bands, channel numbers and spectrum overlap. All frequencies are in MHz.

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum Band {
    #[serde(rename = "2.4")]
    Ghz2,
    #[serde(rename = "5")]
    Ghz5,
    #[serde(rename = "6")]
    Ghz6,
}

impl Band {
    pub fn of(freq: u32) -> Option<Band> {
        match freq {
            2400..=2500 => Some(Band::Ghz2),
            5150..=5924 => Some(Band::Ghz5),
            5925..=7125 => Some(Band::Ghz6),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Band::Ghz2 => "2.4",
            Band::Ghz5 => "5",
            Band::Ghz6 => "6",
        }
    }
}

/// Channel number for a primary-channel frequency.
pub fn channel_of(freq: u32) -> Option<u32> {
    match (Band::of(freq)?, freq) {
        (_, 2484) => Some(14),
        (_, 5935) => Some(2), // the lone 6 GHz channel outside the regular grid
        (Band::Ghz2, 2412..=2472) => Some((freq - 2407) / 5),
        (Band::Ghz5, _) => Some((freq - 5000) / 5),
        (Band::Ghz6, 5955..) => Some((freq - 5950) / 5),
        _ => None,
    }
}

/// Frequency of a channel number, including the centre "channels" used by wide layouts.
pub fn freq_of(band: Band, channel: u32) -> Option<u32> {
    match (band, channel) {
        (Band::Ghz2, 14) => Some(2484),
        (Band::Ghz2, 1..=13) => Some(2407 + 5 * channel),
        (Band::Ghz5, 30..=181) => Some(5000 + 5 * channel),
        (Band::Ghz6, 1..=233) => Some(5950 + 5 * channel),
        _ => None,
    }
}

/// Centre frequency of the standard `width` MHz block containing `primary`.
pub fn block_center(band: Band, primary: u32, width: u32) -> Option<u32> {
    let channel = channel_of(primary)?;
    let base = match (band, channel) {
        (Band::Ghz2, _) => return Some(primary),
        (Band::Ghz5, 36..=64) => 36,
        (Band::Ghz5, 100..=144) => 100,
        (Band::Ghz5, 149..=177) => 149,
        (Band::Ghz6, 1..=233) => 1,
        _ => return None,
    };
    let slots = width / 20;
    let first = (channel - base) / 4 / slots * slots;
    freq_of(band, base + first * 4 + (slots - 1) * 2)
}

/// 5 GHz channels that share spectrum with radar and need a DFS wait.
pub fn is_dfs(band: Band, channel: u32) -> bool {
    band == Band::Ghz5 && (52..=144).contains(&channel)
}

/// Occupied spectrum, low edge to high edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Span {
    pub lo: u32,
    pub hi: u32,
}

impl Span {
    pub fn new(center: u32, width: u32) -> Span {
        Span {
            lo: center.saturating_sub(width / 2),
            hi: center + width / 2,
        }
    }

    /// Fraction (0..=1) of `self` that `other` sits on.
    pub fn overlap(self, other: Span) -> f64 {
        let shared = self.hi.min(other.hi).saturating_sub(self.lo.max(other.lo));
        f64::from(shared) / f64::from((self.hi - self.lo).max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_between_frequency_and_channel() {
        for (freq, band, channel) in [
            (2412, Band::Ghz2, 1),
            (2472, Band::Ghz2, 13),
            (2484, Band::Ghz2, 14),
            (5180, Band::Ghz5, 36),
            (5885, Band::Ghz5, 177),
            (5955, Band::Ghz6, 1),
            (7115, Band::Ghz6, 233),
        ] {
            assert_eq!(Band::of(freq), Some(band));
            assert_eq!(channel_of(freq), Some(channel));
            assert_eq!(freq_of(band, channel), Some(freq));
        }
        assert_eq!(channel_of(900), None);
    }

    #[test]
    fn finds_the_block_a_primary_belongs_to() {
        assert_eq!(block_center(Band::Ghz5, 5180, 80), Some(5210)); // ch 36 -> 42
        assert_eq!(block_center(Band::Ghz5, 5320, 160), Some(5250)); // ch 64 -> 50
        assert_eq!(block_center(Band::Ghz5, 5745, 80), Some(5775)); // ch 149 -> 155
        assert_eq!(block_center(Band::Ghz6, 5975, 320), Some(6105)); // ch 5 -> 31
    }

    #[test]
    fn measures_overlap_against_own_width() {
        let ch1 = Span::new(2412, 20);
        assert_eq!(ch1.overlap(Span::new(2412, 20)), 1.0);
        assert_eq!(ch1.overlap(Span::new(2417, 20)), 0.75); // ch 2
        assert_eq!(ch1.overlap(Span::new(2437, 20)), 0.0); // ch 6
        assert_eq!(Span::new(5210, 80).overlap(Span::new(5180, 20)), 0.25);
        assert_eq!(Span::new(5180, 20).overlap(Span::new(5210, 80)), 1.0);
    }
}
