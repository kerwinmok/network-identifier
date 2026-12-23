//! Radio estimates: distance, congestion and realistic throughput.
//!
//! Everything here is a model, not a measurement, and is labelled "est." in the UI.

use super::Network;
use super::channel::{Band, Span};
use super::phy::{Standard, rate};
use std::collections::HashMap;

/// Transmit power minus the losses free space does not have. Consumer APs send at
/// roughly 20 dBm and lose about as much to walls, bodies and small client antennas.
const NET_EIRP_DBM: f64 = 0.0;

/// Free-space path loss solved for distance: FSPL(dB) = 20log10(m) + 20log10(MHz) - 27.55.
pub fn distance_m(rssi: i32, freq: u32) -> f64 {
    let loss = NET_EIRP_DBM - f64::from(rssi);
    10f64.powf((loss + 27.55 - 20.0 * f64::from(freq).log10()) / 20.0)
}

/// One physical transmitter. APs broadcast several SSIDs from one radio using
/// neighbouring MACs, and counting each would exaggerate congestion.
#[derive(Clone, Debug)]
pub struct Radio {
    key: RadioKey,
    pub band: Band,
    pub freq: u32,
    pub spans: Vec<Span>,
    /// 0 for barely audible up to 1 for strong.
    pub weight: f64,
    /// Channel utilization from whichever SSID on this radio reports it.
    pub utilization: Option<f32>,
}

type RadioKey = ([u8; 5], u32);

fn radio_key(n: &Network) -> RadioKey {
    let m = n.mac;
    ([m[1], m[2], m[3], m[4], m[5] >> 4], n.freq)
}

/// Text form of the key, so the dashboard can draw one curve per transmitter.
pub fn radio_id(n: &Network) -> String {
    let ([a, b, c, d, e], freq) = radio_key(n);
    format!("{a:02x}{b:02x}{c:02x}{d:02x}{e:x}-{freq}")
}

/// Spectrum a network occupies; an unknown width counts as its 20 MHz primary only.
pub fn spans(n: &Network) -> Vec<Span> {
    n.layout.map_or_else(|| vec![Span::new(n.freq, 20)], |l| l.spans().collect())
}

pub fn radios(networks: &[Network]) -> Vec<Radio> {
    let mut found: HashMap<RadioKey, Radio> = HashMap::new();
    for n in networks {
        let weight = (f64::from(n.rssi + 95) / 45.0).clamp(0.02, 1.0);
        let key = radio_key(n);
        let radio = found.entry(key).or_insert_with(|| Radio {
            key,
            band: n.band,
            freq: n.freq,
            spans: spans(n),
            weight,
            utilization: None,
        });
        radio.weight = radio.weight.max(weight);
        radio.utilization = radio.utilization.or(n.load.map(|l| l.utilization));
    }
    found.into_values().collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Congestion {
    /// Other radios on the same primary channel.
    pub co_channel: u32,
    /// Other radios whose spectrum overlaps from a different primary channel.
    pub overlapping: u32,
    /// Overlap weighted by how loud each neighbour is.
    pub pressure: f64,
}

/// Largest share of `own` covered by any part of `other`.
pub fn overlap(own: &[Span], other: &[Span]) -> f64 {
    own.iter().flat_map(|a| other.iter().map(|b| a.overlap(*b))).fold(0.0, f64::max)
}

pub fn congestion(n: &Network, radios: &[Radio]) -> Congestion {
    let (own, key) = (spans(n), radio_key(n));
    let mut c = Congestion::default();
    for r in radios.iter().filter(|r| r.key != key) {
        let shared = overlap(&own, &r.spans);
        if shared <= 0.0 {
            continue;
        }
        match r.freq == n.freq {
            true => c.co_channel += 1,
            false => c.overlapping += 1,
        }
        c.pressure += shared * r.weight;
    }
    c
}

/// Share of airtime likely to be free: the radio's own BSS Load report when it sends
/// one, otherwise a guess from neighbours.
pub fn free_airtime(n: &Network, radios: &[Radio], c: Congestion) -> f64 {
    let key = radio_key(n);
    match radios.iter().find(|r| r.key == key).and_then(|r| r.utilization) {
        Some(utilization) => 1.0 - f64::from(utilization) / 100.0,
        None => 1.0 / (1.0 + 0.15 * c.pressure),
    }
}

/// Minimum receiver sensitivity in dBm for each MCS at 20 MHz, from the 802.11 standard.
const SENSITIVITY: [i32; 14] = [-82, -79, -77, -74, -70, -66, -65, -64, -59, -57, -54, -52, -49, -46];
/// Real receivers beat the required minimum by several dB.
const RECEIVER_MARGIN_DB: f64 = 6.0;
/// Payload share left after preambles, acknowledgements and contention.
const MAC_EFFICIENCY: f64 = 0.65;
/// Phones and laptops almost always have two antennas.
const CLIENT_STREAMS: u8 = 2;

/// Plausible one-client throughput in Mbps at this signal level and channel load.
pub fn expected_rate(n: &Network, free: f64) -> Option<f64> {
    let standard = n.standard?;
    if standard == Standard::Legacy {
        return Some(n.max_rate? * 0.5 * free);
    }
    let width = n.layout?.width;
    // doubling the width spreads the same power thinner, costing 3 dB each time
    let level = f64::from(n.rssi) - 10.0 * (f64::from(width) / 20.0).log10() + RECEIVER_MARGIN_DB;
    let usable = SENSITIVITY.iter().rposition(|&s| level >= f64::from(s)).unwrap_or(0) as u8;
    let phy = rate(standard, width, n.streams?.min(CLIENT_STREAMS), usable.min(n.mcs?))?;
    Some(phy * MAC_EFFICIENCY * free)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wifi::ie::BssLoad;
    use crate::wifi::testing::ap;

    #[test]
    fn distance_follows_free_space_path_loss() {
        // 20 dB more loss is ten times the distance
        let near = distance_m(-40, 2437);
        assert!((near - 0.98).abs() < 0.01, "{near}");
        assert!((distance_m(-60, 2437) / near - 10.0).abs() < 1e-9);
        // the same loss at a higher frequency means a shorter path
        assert!(distance_m(-60, 5180) < distance_m(-60, 2437));
    }

    #[test]
    fn counts_co_channel_and_overlapping_radios() {
        let nets = [
            ap(1, -50, 5180, 80), // ch 36 across 36-48
            ap(2, -60, 5180, 20), // same primary
            ap(3, -60, 5220, 40), // ch 44, inside the 80 MHz block
            ap(4, -60, 5745, 80), // far away
        ];
        let c = congestion(&nets[0], &radios(&nets));
        assert_eq!((c.co_channel, c.overlapping), (1, 1));
        let alone = congestion(&nets[3], &radios(&nets));
        assert_eq!(alone, Congestion::default());
    }

    #[test]
    fn ssids_on_one_radio_count_once() {
        let mut sibling = ap(1, -52, 5180, 80);
        sibling.mac[5] += 1;
        let mut other = ap(2, -60, 5180, 80);
        let mut other_sibling = other.clone();
        other.mac[5] = 0x10;
        other_sibling.mac[5] = 0x11;
        let nets = [ap(1, -50, 5180, 80), sibling, other, other_sibling];
        assert_eq!(congestion(&nets[0], &radios(&nets)).co_channel, 1);
    }

    #[test]
    fn advertised_load_beats_the_neighbour_guess() {
        // two SSIDs on one radio, only the second of which reports load
        let mut nets = [ap(1, -50, 5180, 80), ap(1, -50, 5180, 80)];
        nets[1].mac[5] = 1;
        let busy = Congestion { co_channel: 4, overlapping: 0, pressure: 4.0 };
        assert!((free_airtime(&nets[0], &radios(&nets), busy) - 0.625).abs() < 1e-9);
        nets[1].load = Some(BssLoad { stations: 3, utilization: 25.0 });
        assert!((free_airtime(&nets[0], &radios(&nets), busy) - 0.75).abs() < 1e-6);
    }

    #[test]
    fn expected_rate_drops_with_signal_and_load() {
        let (strong, weak) = (ap(1, -40, 5180, 80), ap(1, -80, 5180, 80));
        let best = expected_rate(&strong, 1.0).unwrap();
        assert!((best - 1201.0 * MAC_EFFICIENCY).abs() < 1.0, "{best}");
        assert!(expected_rate(&weak, 1.0).unwrap() < best / 5.0);
        assert!((expected_rate(&strong, 0.5).unwrap() - best / 2.0).abs() < 1e-6);
        let unknown = Network { layout: None, ..strong };
        assert_eq!(expected_rate(&unknown, 1.0), None);
    }
}
