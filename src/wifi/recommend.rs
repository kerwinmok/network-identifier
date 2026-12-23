//! Quietest standard channel per band, judged from what was heard nearby.

use super::channel::{Band, Span, freq_of, is_dfs};
use super::rf::{Radio, overlap};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pick {
    pub band: Band,
    /// Primary channel to configure on a router.
    pub channel: u32,
    pub width: u32,
    pub dfs: bool,
    /// Radios heard on any part of the block.
    pub neighbours: u32,
}

/// Standard blocks as (primary, centre) channel numbers.
fn candidates(band: Band) -> (u32, Vec<(u32, u32)>) {
    match band {
        // the only three that do not overlap each other everywhere
        Band::Ghz2 => (20, vec![(1, 1), (6, 6), (11, 11)]),
        Band::Ghz5 => (80, vec![(36, 42), (149, 155), (52, 58), (100, 106), (116, 122), (132, 138)]),
        // preferred scanning channels, one per 80 MHz block
        Band::Ghz6 => (80, (0..14).map(|i| (5 + i * 16, 7 + i * 16)).collect()),
    }
}

/// Returns nothing for a band where no AP was heard: the adapter may simply not
/// support it, so silence is not evidence of a clear channel.
pub fn recommend(radios: &[Radio]) -> Vec<Pick> {
    [Band::Ghz2, Band::Ghz5, Band::Ghz6]
        .into_iter()
        .filter(|band| radios.iter().any(|r| r.band == *band))
        .filter_map(|band| best(band, radios))
        .collect()
}

fn best(band: Band, radios: &[Radio]) -> Option<Pick> {
    let (width, blocks) = candidates(band);
    let rate = |&(primary, center): &(u32, u32)| {
        let block = [Span::new(freq_of(band, center)?, width)];
        let heard: Vec<f64> = radios
            .iter()
            .filter(|r| r.band == band)
            .map(|r| overlap(&block, &r.spans) * r.weight)
            .filter(|&noise| noise > 0.0)
            .collect();
        let dfs = is_dfs(band, primary);
        // radar channels force a wait and can kick clients off, so they must be clearly better
        let cost = heard.iter().sum::<f64>() + if dfs { 0.5 } else { 0.0 };
        Some((cost, Pick { band, channel: primary, width, dfs, neighbours: heard.len() as u32 }))
    };
    blocks.iter().filter_map(rate).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, pick)| pick)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wifi::rf::radios;
    use crate::wifi::testing::ap;

    fn picks(nets: &[crate::wifi::Network]) -> Vec<(Band, u32, u32)> {
        recommend(&radios(nets)).iter().map(|p| (p.band, p.channel, p.neighbours)).collect()
    }

    #[test]
    fn avoids_the_loudest_neighbours() {
        let nets = [ap(1, -40, 2412, 20), ap(2, -45, 2462, 20), ap(3, -85, 2437, 20)];
        assert_eq!(picks(&nets), [(Band::Ghz2, 6, 1)]);
    }

    #[test]
    fn prefers_non_dfs_until_it_is_clearly_worse() {
        assert_eq!(picks(&[ap(1, -50, 5180, 80)]), [(Band::Ghz5, 149, 0)]);
        let busy = [ap(1, -50, 5180, 80), ap(2, -50, 5745, 80)];
        let pick = &recommend(&radios(&busy))[0];
        assert_eq!((pick.channel, pick.dfs), (52, true));
    }

    #[test]
    fn stays_silent_about_unheard_bands() {
        assert_eq!(picks(&[]), []);
        assert_eq!(picks(&[ap(1, -50, 5975, 80)]), [(Band::Ghz6, 21, 0)]);
    }
}
