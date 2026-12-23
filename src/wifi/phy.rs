//! Turns parsed elements into channel layout, Wi-Fi generation and PHY rates.

use super::channel::{Band, Span, block_center, freq_of};
use super::ie::{Elements, WideOp};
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
}
