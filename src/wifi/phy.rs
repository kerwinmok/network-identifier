//! Turns parsed elements into channel layout, Wi-Fi generation and PHY rates.

use super::channel::{Band, Span, block_center, freq_of};
use super::ie::{Elements, PhyCaps, WideOp};
use serde::Serialize;

/// Channel width and centre. `second` is set only for split 80+80 MHz channels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Layout {
    pub width: u32,
    pub center: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub second: Option<u32>,
}

impl Layout {
    pub fn new(width: u32, center: u32) -> Layout {
        Layout { width, center, second: None }
    }

    pub fn spans(&self) -> impl Iterator<Item = Span> {
        let each = if self.second.is_some() { self.width / 2 } else { self.width };
        [Some(self.center), self.second].into_iter().flatten().map(move |c| Span::new(c, each))
    }
}

/// Operating layout, trusting the newest generation's operation element first.
pub fn layout(e: &Elements, band: Band, primary: u32) -> Layout {
    if let Some(l) = e.eht_op.and_then(|op| eht_layout(op, band, primary)) {
        return l;
    }
    let he = e.he_op;
    let wide = match band {
        Band::Ghz2 => None,
        Band::Ghz5 => e.vht_op.or(he.and_then(|op| op.vht)).and_then(|op| vht_layout(op, e, primary)),
        Band::Ghz6 => he.and_then(|op| op.wide6).and_then(|op| he6_layout(op, primary)),
    };
    wide.unwrap_or_else(|| match e.ht_op.map_or(0, |op| op.secondary) {
        0 => Layout::new(20, primary),
        1 => Layout::new(40, primary + 10),
        _ => Layout::new(40, primary - 10),
    })
}

fn eht_layout(op: WideOp, band: Band, primary: u32) -> Option<Layout> {
    let width = [20, 40, 80, 160, 320].get(usize::from(op.code)).copied()?;
    // Segment 0 is the primary half for 160 and 320 MHz; segment 1 is the whole channel.
    let segment = if width >= 160 { op.segment1 } else { op.segment0 };
    place(band, primary, width, segment)
}

fn he6_layout(op: WideOp, primary: u32) -> Option<Layout> {
    match op.code {
        3 => pair(Band::Ghz6, primary, op.segment0, op.segment1),
        code => place(Band::Ghz6, primary, 20 << code, op.segment0),
    }
}

fn vht_layout(op: WideOp, e: &Elements, primary: u32) -> Option<Layout> {
    let second = match op.segment1 {
        0 => e.ht_op.map_or(0, |ht| ht.segment2),
        s => s,
    };
    match op.code {
        1 if second == 0 => place(Band::Ghz5, primary, 80, op.segment0),
        1 | 3 => pair(Band::Ghz5, primary, op.segment0, second),
        2 => place(Band::Ghz5, primary, 160, op.segment0),
        _ => None,
    }
}

/// A single block, falling back to the standard grid when the AP omits its centre.
fn place(band: Band, primary: u32, width: u32, segment: u8) -> Option<Layout> {
    let center = freq_of(band, segment.into())
        .filter(|c| c.abs_diff(primary) < width)
        .or_else(|| block_center(band, primary, width))?;
    Some(Layout::new(width, center))
}

/// Two 80 MHz segments: 8 channels apart means one 160 MHz block, further means 80+80.
fn pair(band: Band, primary: u32, first: u8, second: u8) -> Option<Layout> {
    if first.abs_diff(second) == 8 {
        return place(band, primary, 160, second);
    }
    let (center, second) = (freq_of(band, first.into())?, freq_of(band, second.into()));
    Some(Layout { width: if second.is_some() { 160 } else { 80 }, center, second })
}

/// Wi-Fi generation, oldest first so it can be compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(into = "&'static str")]
pub enum Standard {
    Legacy,
    Wifi4,
    Wifi5,
    Wifi6,
    Wifi6e,
    Wifi7,
}

impl From<Standard> for &'static str {
    fn from(s: Standard) -> &'static str {
        match s {
            Standard::Legacy => "Legacy (a/b/g)",
            Standard::Wifi4 => "Wi-Fi 4 (n)",
            Standard::Wifi5 => "Wi-Fi 5 (ac)",
            Standard::Wifi6 => "Wi-Fi 6 (ax)",
            Standard::Wifi6e => "Wi-Fi 6E (ax)",
            Standard::Wifi7 => "Wi-Fi 7 (be)",
        }
    }
}

/// What the AP's radio can do at its current width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Phy {
    pub standard: Standard,
    pub streams: Option<u8>,
    pub mcs: Option<u8>,
    /// Theoretical ceiling in Mbps, never an internet speed.
    pub max_rate: Option<f64>,
}

pub fn describe(e: &Elements, band: Band, width: u32) -> Phy {
    let (standard, caps) = match (e.eht, e.he, e.vht, e.ht) {
        (Some(c), ..) => (Standard::Wifi7, c),
        (_, Some(c), ..) if band == Band::Ghz6 => (Standard::Wifi6e, c),
        (_, Some(c), ..) => (Standard::Wifi6, c),
        // 802.11ac is not defined for 2.4 GHz, though some APs advertise it there
        (_, _, Some(c), _) if band != Band::Ghz2 => (Standard::Wifi5, c),
        (.., Some(c)) => (Standard::Wifi4, c),
        _ => return Phy { standard: Standard::Legacy, streams: None, mcs: None, max_rate: e.legacy_rate },
    };
    let (streams, mcs) = best_at(&caps, width);
    let max_rate = streams.zip(mcs).and_then(|(n, m)| rate(standard, width, n, m));
    Phy { standard, streams, mcs, max_rate }
}

fn best_at(caps: &PhyCaps, width: u32) -> (Option<u8>, Option<u8>) {
    let wide = match width {
        320 => caps.at320,
        160 => caps.at160,
        _ => None,
    };
    wide.map_or((caps.streams, caps.mcs), |(n, m)| (Some(n), Some(m)))
}

/// Coded bits per subcarrier for each MCS index.
const MCS_BITS: [f64; 14] =
    [0.5, 1.0, 1.5, 2.0, 3.0, 4.0, 4.5, 5.0, 6.0, 20.0 / 3.0, 7.5, 25.0 / 3.0, 9.0, 10.0];

/// PHY rate in Mbps with the shortest guard interval: subcarriers x bits x streams / symbol time.
pub fn rate(standard: Standard, width: u32, streams: u8, mcs: u8) -> Option<f64> {
    let slot = [20, 40, 80, 160, 320].iter().position(|&w| w == width)?;
    let (subcarriers, symbol_us, top) = match standard {
        Standard::Legacy => return None,
        Standard::Wifi4 => ([52, 108, 0, 0, 0], 3.6, 7),
        Standard::Wifi5 => ([52, 108, 234, 468, 0], 3.6, 9),
        Standard::Wifi6 | Standard::Wifi6e => ([234, 468, 980, 1960, 0], 13.6, 11),
        Standard::Wifi7 => ([234, 468, 980, 1960, 3920], 13.6, 13),
    };
    let mut mcs = mcs.min(top);
    // 802.11ac leaves MCS 9 out where the coded bits do not divide evenly
    if standard == Standard::Wifi5 && mcs == 9 {
        let allowed = match width {
            20 => streams.is_multiple_of(3),
            80 => streams != 6,
            160 => streams != 3,
            _ => true,
        };
        mcs -= u8::from(!allowed);
    }
    let bits = f64::from(subcarriers[slot]) * MCS_BITS[usize::from(mcs)] * f64::from(streams);
    (bits > 0.0).then(|| bits / symbol_us)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wifi::ie::{HeOp, HtOp};

    fn op(code: u8, segment0: u8, segment1: u8) -> Option<WideOp> {
        Some(WideOp { code, segment0, segment1 })
    }

    fn ht(secondary: i8) -> Option<HtOp> {
        Some(HtOp { primary: 36, secondary, segment2: 0 })
    }

    #[test]
    fn narrow_layouts_come_from_ht_operation() {
        let e = Elements::default();
        assert_eq!(layout(&e, Band::Ghz2, 2437), Layout::new(20, 2437));
        let e = Elements { ht_op: ht(1), vht_op: op(0, 0, 0), ..Default::default() };
        assert_eq!(layout(&e, Band::Ghz5, 5180), Layout::new(40, 5190));
        let e = Elements { ht_op: ht(-1), ..Default::default() };
        assert_eq!(layout(&e, Band::Ghz2, 2462), Layout::new(40, 2452));
    }

    #[test]
    fn wide_layouts_come_from_vht_operation() {
        let at = |w| layout(&Elements { ht_op: ht(1), vht_op: w, ..Default::default() }, Band::Ghz5, 5180);
        assert_eq!(at(op(1, 42, 0)), Layout::new(80, 5210));
        assert_eq!(at(op(1, 42, 50)), Layout::new(160, 5250));
        assert_eq!(at(op(2, 50, 0)), Layout::new(160, 5250));
        assert_eq!(at(op(1, 0, 0)), Layout::new(80, 5210)); // centre omitted
        let split = at(op(3, 42, 155));
        assert_eq!(split, Layout { width: 160, center: 5210, second: Some(5775) });
        assert_eq!(split.spans().map(|s| s.hi - s.lo).collect::<Vec<_>>(), [80, 80]);
    }

    #[test]
    fn six_ghz_and_wifi7_layouts() {
        let he = |wide6| Some(HeOp { wide6, ..Default::default() });
        let e = Elements { he_op: he(op(3, 39, 47)), ..Default::default() };
        assert_eq!(layout(&e, Band::Ghz6, 6135), Layout::new(160, 6185));
        let e = Elements { he_op: he(op(2, 7, 0)), ..Default::default() };
        assert_eq!(layout(&e, Band::Ghz6, 5975), Layout::new(80, 5985));
        // EHT operation wins over the narrower HE view of the same channel
        let e = Elements { he_op: he(op(3, 7, 15)), eht_op: op(4, 15, 31), ..Default::default() };
        assert_eq!(layout(&e, Band::Ghz6, 5975), Layout::new(320, 6105));
        let e = Elements { eht_op: op(1, 3, 0), ..Default::default() };
        assert_eq!(layout(&e, Band::Ghz2, 2412), Layout::new(40, 2422));
    }

    #[test]
    fn rates_match_the_published_tables() {
        use Standard::*;
        for (standard, width, streams, mcs, expected) in [
            (Wifi4, 20, 1, 7, 72.2),
            (Wifi4, 40, 2, 7, 300.0),
            (Wifi5, 20, 2, 9, 173.3), // MCS 9 is not allowed here, so MCS 8
            (Wifi5, 80, 1, 9, 433.3),
            (Wifi5, 160, 4, 9, 3466.7),
            (Wifi6, 80, 2, 11, 1201.0),
            (Wifi6e, 160, 2, 11, 2402.0),
            (Wifi7, 160, 2, 13, 2882.4),
            (Wifi7, 320, 2, 13, 5764.7),
        ] {
            let got = rate(standard, width, streams, mcs).unwrap();
            assert!((got - expected).abs() < 0.1, "{standard:?} {width} MHz: {got} != {expected}");
        }
        assert_eq!(rate(Wifi4, 80, 1, 7), None);
    }

    #[test]
    fn picks_the_generation_from_capabilities() {
        let caps = |n, m| Some(PhyCaps { streams: Some(n), mcs: Some(m), ..Default::default() });
        let mut e = Elements { legacy_rate: Some(54.0), ..Default::default() };
        let phy = describe(&e, Band::Ghz2, 20);
        assert_eq!((phy.standard, phy.streams, phy.max_rate), (Standard::Legacy, None, Some(54.0)));
        e.ht = caps(2, 7);
        e.vht = caps(2, 9);
        assert_eq!(describe(&e, Band::Ghz2, 20).standard, Standard::Wifi4);
        assert_eq!(describe(&e, Band::Ghz5, 80).standard, Standard::Wifi5);
        e.he = Some(PhyCaps { at160: Some((2, 11)), ..caps(4, 11).unwrap() });
        assert_eq!(describe(&e, Band::Ghz5, 80).streams, Some(4));
        assert_eq!(describe(&e, Band::Ghz6, 160).standard, Standard::Wifi6e);
        assert_eq!(describe(&e, Band::Ghz6, 160).streams, Some(2));
        e.eht = caps(2, 13);
        assert_eq!(describe(&e, Band::Ghz6, 160).standard, Standard::Wifi7);
    }

    #[test]
    fn unknown_streams_give_no_rate() {
        let e = Elements { ht: Some(PhyCaps::default()), ..Default::default() };
        let phy = describe(&e, Band::Ghz5, 40);
        assert_eq!((phy.streams, phy.max_rate), (None, None));
    }
}
