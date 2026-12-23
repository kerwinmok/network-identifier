//! Composite 0-100 score with a visible breakdown, plus the "winner" picks.

use super::Network;
use super::channel::Band;
use super::rf::{self, Congestion, Radio};
use super::security::Strength;
use serde::Serialize;

/// One line of the score breakdown. `points` is `None` when the AP did not
/// advertise the input, in which case the part is left out of the total.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Part {
    pub name: &'static str,
    pub points: Option<f64>,
    pub max: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Score {
    pub total: u8,
    pub parts: Vec<Part>,
    /// Multiplier below 1 for signals too weak to use the AP's features.
    pub weak_signal: Option<f64>,
}

pub fn score(n: &Network, free_airtime: f64) -> Score {
    let part = |name, max: f64, share: Option<f64>| Part {
        name,
        points: share.map(|s| s.clamp(0.0, 1.0) * max),
        max,
    };
    let parts = vec![
        part("Signal", 35.0, Some(f64::from(n.rssi + 90) / 40.0)),
        part(
            "Band",
            10.0,
            Some(match n.band {
                Band::Ghz2 => 0.3,
                Band::Ghz5 => 0.8,
                Band::Ghz6 => 1.0,
            }),
        ),
        // each doubling of width is worth the same step
        part("Width", 15.0, n.layout.map(|l| 0.2 + 0.2 * (f64::from(l.width) / 20.0).log2())),
        // log scale from 54 Mbps (802.11g) to 5765 Mbps (two-stream Wi-Fi 7 at 320 MHz)
        part("PHY rate", 15.0, n.max_rate.map(|r| (r / 54.0).ln() / (5765.0f64 / 54.0).ln())),
        part("Clear channel", 15.0, Some(free_airtime)),
        part(
            "Security",
            10.0,
            Some(match n.security.strength {
                Strength::Strong => 1.0,
                Strength::Good => 0.8,
                Strength::Weak => 0.2,
                Strength::Open => 0.0,
            }),
        ),
    ];
    let known = parts.iter().filter_map(|p| p.points.map(|points| (points, p.max)));
    let (earned, available) = known.fold((0.0, 0.0), |sum, p| (sum.0 + p.0, sum.1 + p.1));
    let weak_signal = (n.rssi < -75).then(|| (f64::from(n.rssi + 95) / 20.0).clamp(0.1, 1.0));
    let total = earned / available * 100.0 * weak_signal.unwrap_or(1.0);
    Score { total: total.round() as u8, parts, weak_signal }
}

/// A network with everything derived from comparing it to its neighbours.
#[derive(Clone, Debug, Serialize)]
pub struct Ranked {
    /// Unique per entry; a few APs reuse one BSSID on both bands.
    pub id: String,
    /// Shared by all SSIDs sent from one physical radio.
    pub radio: String,
    #[serde(flatten)]
    pub net: Network,
    pub distance_m: f64,
    pub co_channel: u32,
    pub overlapping: u32,
    /// Congestion-adjusted throughput guess in Mbps for a two-antenna client.
    pub expected_rate: Option<f64>,
    pub score: Score,
}

pub fn rank(networks: Vec<Network>, radios: &[Radio]) -> Vec<Ranked> {
    let mut ranked: Vec<Ranked> = networks
        .into_iter()
        .map(|net| {
            let c: Congestion = rf::congestion(&net, radios);
            let free = rf::free_airtime(&net, radios, c);
            Ranked {
                id: format!("{}-{}", net.bssid, net.freq),
                radio: rf::radio_id(&net),
                distance_m: rf::distance_m(net.rssi, net.freq),
                co_channel: c.co_channel,
                overlapping: c.overlapping,
                expected_rate: rf::expected_rate(&net, free),
                score: score(&net, free),
                net,
            }
        })
        .collect();
    ranked.sort_by(|a, b| b.score.total.cmp(&a.score.total).then(b.net.rssi.cmp(&a.net.rssi)));
    ranked
}

/// Entry IDs of the headline picks.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Winners {
    pub closest: Option<String>,
    pub widest: Option<String>,
    pub best: Option<String>,
}

/// Wi-Fi Direct devices are skipped: a printer next to you is not a network to join.
pub fn winners(ranked: &[Ranked]) -> Winners {
    let id = |r: &Ranked| r.id.clone();
    let joinable = || ranked.iter().filter(|r| !r.net.wifi_direct);
    Winners {
        closest: joinable().rev().max_by_key(|r| r.net.rssi).map(id),
        widest: joinable()
            .filter(|r| r.net.layout.is_some())
            // reversed because ties go to the last entry, and the list starts with the best
            .rev()
            .max_by_key(|r| (r.net.layout.map(|l| l.width), r.net.standard, r.net.band, r.score.total))
            .map(id),
        best: joinable().next().map(id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wifi::testing::ap;

    fn ranked(nets: Vec<Network>) -> Vec<Ranked> {
        let radios = rf::radios(&nets);
        rank(nets, &radios)
    }

    #[test]
    fn breakdown_adds_up_to_the_total() {
        let s = score(&ap(1, -50, 5180, 80), 1.0);
        let sum: f64 = s.parts.iter().filter_map(|p| p.points).sum();
        assert_eq!(s.parts.iter().map(|p| p.max).sum::<f64>(), 100.0);
        assert_eq!((s.total, s.weak_signal), (sum.round() as u8, None));
        assert!(s.total > 80, "{}", s.total);
    }

    #[test]
    fn unknown_inputs_are_left_out_not_zeroed() {
        let known = score(&ap(1, -50, 5180, 20), 1.0);
        let mut n = ap(1, -50, 5180, 20);
        (n.layout, n.max_rate) = (None, None);
        let unknown = score(&n, 1.0);
        assert_eq!(unknown.parts[2].points, None);
        assert!(unknown.total > known.total);
    }

    #[test]
    fn weak_signals_cannot_win_on_paper_specs() {
        let list = ranked(vec![ap(1, -90, 6105, 320), ap(2, -55, 2437, 20)]);
        assert_eq!(list[0].net.ssid, "net2");
        assert_eq!(list[1].score.weak_signal, Some(0.25));
    }

    #[test]
    fn congestion_and_security_lower_the_score() {
        let clear = score(&ap(1, -60, 5180, 80), 1.0).total;
        assert!(score(&ap(1, -60, 5180, 80), 0.3).total < clear);
        let mut open = ap(1, -60, 5180, 80);
        open.security = crate::wifi::security::Security::new("Open", Strength::Open);
        assert_eq!(score(&open, 1.0).total, clear - 10);
    }

    #[test]
    fn picks_each_winner_on_its_own_terms() {
        let list = ranked(vec![ap(1, -40, 2437, 20), ap(2, -58, 5180, 80), ap(3, -80, 6105, 320)]);
        let id = |ssid: &str| list.iter().find(|r| r.net.ssid == ssid).map(|r| r.id.clone());
        let w = winners(&list);
        assert_eq!((w.closest, w.widest, w.best), (id("net1"), id("net3"), id("net2")));
        let mut printer = ap(4, -30, 5180, 80);
        printer.wifi_direct = true;
        let list = ranked(vec![printer, ap(1, -70, 2437, 20)]);
        assert_eq!(winners(&list).closest.as_ref(), Some(&list[1].id));
        assert_eq!(winners(&[]), Winners::default());
    }
}
