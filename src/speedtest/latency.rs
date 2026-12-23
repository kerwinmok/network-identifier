//! Rolling latency statistics over the last 30 probes.

use serde::Serialize;
use std::collections::VecDeque;

/// Samples kept by every history in the app, so memory never grows.
pub const HISTORY: usize = 30;

/// Fixed-size history; the oldest sample falls out first.
#[derive(Clone, Debug)]
pub struct Window<T>(VecDeque<T>);

impl<T: Copy> Window<T> {
    pub fn new() -> Self {
        Window(VecDeque::with_capacity(HISTORY))
    }

    pub fn push(&mut self, sample: T) {
        if self.0.len() == HISTORY {
            self.0.pop_front();
        }
        self.0.push_back(sample);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn to_vec(&self) -> Vec<T> {
        self.0.iter().copied().collect()
    }
}

/// Everything is `None` until there is something to base it on.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Latency {
    pub target: String,
    pub sent: usize,
    pub last_ms: Option<f64>,
    pub avg_ms: Option<f64>,
    pub min_ms: Option<f64>,
    /// Mean difference between consecutive replies.
    pub jitter_ms: Option<f64>,
    pub loss_pct: Option<f64>,
}

/// Summarises probes, where `None` is a lost one.
pub fn summarize(target: &str, probes: &[Option<f64>]) -> Latency {
    let replies: Vec<f64> = probes.iter().flatten().copied().collect();
    let mean = |v: &[f64]| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64);
    let steps: Vec<f64> = replies.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    let lost = probes.len() - replies.len();
    Latency {
        target: target.to_string(),
        sent: probes.len(),
        last_ms: probes.last().copied().flatten(),
        avg_ms: mean(&replies),
        min_ms: replies.iter().copied().reduce(f64::min),
        jitter_ms: mean(&steps),
        loss_pct: (!probes.is_empty()).then(|| lost as f64 / probes.len() as f64 * 100.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_bounded() {
        let mut w = Window::new();
        (0..100).for_each(|i| w.push(i));
        assert_eq!(w.to_vec(), (70..100).collect::<Vec<_>>());
        w.clear();
        assert!(w.to_vec().is_empty());
    }

    #[test]
    fn summarizes_replies_and_losses() {
        let l = summarize("gw", &[Some(10.0), None, Some(14.0), Some(12.0)]);
        assert_eq!((l.sent, l.last_ms, l.avg_ms, l.min_ms), (4, Some(12.0), Some(12.0), Some(10.0)));
        assert_eq!((l.jitter_ms, l.loss_pct), (Some(3.0), Some(25.0)));
    }

    #[test]
    fn has_no_opinion_without_data() {
        let l = summarize("gw", &[]);
        assert_eq!((l.avg_ms, l.jitter_ms, l.loss_pct), (None, None, None));
        let l = summarize("gw", &[None, None]);
        assert_eq!((l.avg_ms, l.last_ms, l.loss_pct), (None, None, Some(100.0)));
    }
}
