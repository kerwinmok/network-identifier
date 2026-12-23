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
