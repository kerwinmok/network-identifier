//! 802.11 Information Element parser.
//!
//! Every field is optional and read with bounds checks: a short or malformed
//! element leaves its field empty instead of producing a made-up value.

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct BssLoad {
    pub stations: u16,
    /// Share of time the AP sensed the medium busy, 0-100.
    pub utilization: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Elements {
    pub ssid: Option<Vec<u8>>,
    pub ds_channel: Option<u8>,
    pub country: Option<String>,
    pub load: Option<BssLoad>,
    /// Highest pre-802.11n rate advertised, in Mbps.
    pub legacy_rate: Option<f64>,
    pub rsn: Option<Rsn>,
    /// Pre-standard WPA1, carried in a Microsoft vendor element.
    pub wpa: Option<Rsn>,
    /// Fast roaming support: 802.11k reports, 802.11v transitions, 802.11r fast BSS.
    pub roaming: Roaming,
    pub ht: Option<PhyCaps>,
    pub ht_op: Option<HtOp>,
    pub vht: Option<PhyCaps>,
    pub vht_op: Option<WideOp>,
    pub he: Option<PhyCaps>,
    pub he_op: Option<HeOp>,
    pub eht: Option<PhyCaps>,
    pub eht_op: Option<WideOp>,
    /// Wi-Fi Direct device (printer, TV, camera) rather than a network to join.
    pub p2p: bool,
    /// Advertises Wi-Fi 7 multi-link operation.
    pub mlo: bool,
}

/// Best modulation an AP advertises for one 802.11 generation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PhyCaps {
    pub streams: Option<u8>,
    pub mcs: Option<u8>,
    /// Streams and MCS at 160 MHz, when listed separately from narrower widths.
    pub at160: Option<(u8, u8)>,
    pub at320: Option<(u8, u8)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HtOp {
    pub primary: u8,
    /// Secondary 20 MHz channel: +1 above, -1 below, 0 none.
    pub secondary: i8,
    /// 802.11-2016 "extended NSS" centre segment, used when VHT leaves its own at 0.
    pub segment2: u8,
}

/// Operating width as sent by VHT, HE (6 GHz) and EHT operation elements.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WideOp {
    pub code: u8,
    pub segment0: u8,
    pub segment1: u8,
}

/// The parts of an RSN or WPA element that decide the security label.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rsn {
    pub akms: Vec<u8>,
    pub ciphers: Vec<u8>,
    /// Management frame protection is mandatory.
    pub mfp_required: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Roaming {
    pub k: bool,
    pub v: bool,
    pub r: bool,
}

const OUI_IEEE: [u8; 3] = [0x00, 0x0f, 0xac];
const OUI_MICROSOFT: [u8; 3] = [0x00, 0x50, 0xf2];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HeOp {
    /// 1-63, or `None` when the AP has colouring disabled.
    pub bss_color: Option<u8>,
    pub primary6: Option<u8>,
    pub wide6: Option<WideOp>,
    /// Some 5 GHz APs repeat the VHT operation triplet here.
    pub vht: Option<WideOp>,
}

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

/// Walks `id, length, body` triplets, stopping at the first one that overruns.
fn walk(mut ies: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    std::iter::from_fn(move || {
        let (&id, &len) = (ies.first()?, ies.get(1)?);
        let body = ies.get(2..2 + len as usize)?;
        ies = &ies[2 + len as usize..];
        Some((id, body))
    })
}

pub fn parse(ies: &[u8]) -> Elements {
    let mut e = Elements::default();
    let mut eht = None;
    for (id, b) in walk(ies) {
        match id {
            0 if e.ssid.is_none() && b.len() <= 32 => e.ssid = Some(b.to_vec()),
            1 | 50 => e.legacy_rate = max_rate(e.legacy_rate, b),
            3 => e.ds_channel = b.first().copied(),
            7 => e.country = country(b),
            11 => e.load = bss_load(b),
            45 => e.ht = ht_caps(b),
            48 => e.rsn = rsn(b, OUI_IEEE),
            54 => e.roaming.r = true,
            61 => e.ht_op = ht_op(b),
            70 => e.roaming.k = b.first().is_some_and(|v| v & 0x02 != 0),
            127 => e.roaming.v = b.get(2).is_some_and(|v| v & 0x08 != 0),
            191 => e.vht = vht_caps(b),
            192 => e.vht_op = wide_op(b, 0),
            221 if b.starts_with(&[0x00, 0x50, 0xf2, 0x01]) => e.wpa = rsn(&b[4..], OUI_MICROSOFT),
            221 if b.starts_with(&[0x50, 0x6f, 0x9a, 0x09]) => e.p2p = true,
            255 if b.first() == Some(&108) => eht = Some(&b[1..]),
            255 => extension(&mut e, b),
            _ => {}
        }
    }
    // The EHT map layout depends on the HE widths, so it is decoded last.
    e.eht = eht.and_then(|b| eht_caps(b, e.he.is_some_and(|he| he.at160.is_some())));
    e
}

/// Element 255 carries a second ID in its first body byte.
fn extension(e: &mut Elements, b: &[u8]) {
    let Some((id, b)) = b.split_first() else { return };
    match id {
        35 => e.he = he_caps(b),
        36 => e.he_op = he_op(b),
        106 => e.eht_op = eht_op(b),
        107 => e.mlo = b.first().is_some_and(|control| control & 0x07 == 0),
        _ => {}
    }
}

fn max_rate(so_far: Option<f64>, b: &[u8]) -> Option<f64> {
    b.iter()
        .map(|r| r & 0x7f)
        // 121 and up are "membership selectors" (HT-only, SAE H2E...), not rates
        .filter(|r| (1..=120).contains(r))
        .map(|r| f64::from(r) * 0.5)
        .chain(so_far)
        .reduce(f64::max)
}

fn country(b: &[u8]) -> Option<String> {
    let code = b.get(..2)?;
    code.iter().all(u8::is_ascii_alphabetic).then(|| String::from_utf8_lossy(code).to_uppercase())
}

fn bss_load(b: &[u8]) -> Option<BssLoad> {
    Some(BssLoad { stations: le16(b, 0)?, utilization: f32::from(*b.get(2)?) / 255.0 * 100.0 })
}

/// Layout: version(2) group(4) n(2) pairwise(4n) m(2) akm(4m) capabilities(2).
/// Trailing fields may legally be left out.
fn rsn(b: &[u8], oui: [u8; 3]) -> Option<Rsn> {
    le16(b, 0).filter(|&version| version == 1)?;
    let (ciphers, at) = suites(b, 6, oui);
    let (akms, at) = suites(b, at, oui);
    Some(Rsn {
        akms,
        ciphers,
        mfp_required: oui == OUI_IEEE && le16(b, at).is_some_and(|caps| caps & 0x40 != 0),
    })
}

/// Reads a counted suite list; returns the suite types and the offset after it.
fn suites(b: &[u8], at: usize, oui: [u8; 3]) -> (Vec<u8>, usize) {
    let count = le16(b, at).unwrap_or(0) as usize;
    let list = b.get(at + 2..).unwrap_or_default();
    let types = list.as_chunks::<4>().0.iter().take(count).filter(|s| s[..3] == oui).map(|s| s[3]).collect();
    (types, at + 2 + count * 4)
}

fn ht_caps(b: &[u8]) -> Option<PhyCaps> {
    // info(2) a-mpdu(1) then one byte of receive MCS bits per stream
    let streams = b.get(3..7)?.iter().take_while(|&&mcs| mcs != 0).count() as u8;
    Some(PhyCaps { streams: (streams > 0).then_some(streams), mcs: Some(7), ..Default::default() })
}

fn ht_op(b: &[u8]) -> Option<HtOp> {
    Some(HtOp {
        primary: *b.first()?,
        secondary: match b.get(1)? & 0x03 {
            1 => 1,
            3 => -1,
            _ => 0,
        },
        segment2: (le16(b, 2).unwrap_or(0) >> 5) as u8,
    })
}

fn vht_caps(b: &[u8]) -> Option<PhyCaps> {
    let best = nss_map(le16(b, 4)?, [7, 8, 9]);
    Some(PhyCaps { streams: best.map(|x| x.0), mcs: best.map(|x| x.1), ..Default::default() })
}

fn wide_op(b: &[u8], at: usize) -> Option<WideOp> {
    Some(WideOp { code: *b.get(at)?, segment0: *b.get(at + 1)?, segment1: *b.get(at + 2)? })
}

/// MAC caps(6) PHY caps(11), then receive/transmit MCS maps per width class.
fn he_caps(b: &[u8]) -> Option<PhyCaps> {
    const MCS: [u8; 3] = [7, 9, 11];
    let supports160 = b.get(6)? & 0x08 != 0;
    let best = nss_map(le16(b, 17)?, MCS);
    let at160 = supports160.then(|| le16(b, 21)).flatten();
    Some(PhyCaps {
        streams: best.map(|x| x.0),
        mcs: best.map(|x| x.1),
        at160: at160.and_then(|map| nss_map(map, MCS)),
        at320: None,
    })
}

/// Parameters(3) colour(1) basic MCS(2), then optional blocks flagged in the parameters.
fn he_op(b: &[u8]) -> Option<HeOp> {
    let (has_vht, has_cohosted, has_6ghz) = (b.get(1)? & 0x40, b.get(1)? & 0x80, b.get(2)? & 0x02);
    let color = *b.get(3)?;
    let mut op =
        HeOp { bss_color: Some(color & 0x3f).filter(|&c| c != 0 && color & 0x80 == 0), ..Default::default() };
    let mut at = 6;
    if has_vht != 0 {
        op.vht = wide_op(b, at);
        at += 3;
    }
    if has_cohosted != 0 {
        at += 1;
    }
    if has_6ghz != 0 {
        op.primary6 = b.get(at).copied();
        op.wide6 = wide_op(b, at + 1).map(|w| WideOp { code: w.code & 0x03, ..w });
    }
    Some(op)
}

/// MAC caps(2) PHY caps(9), then a three-byte MCS/stream map per width class.
fn eht_caps(b: &[u8], supports160: bool) -> Option<PhyCaps> {
    let supports320 = b.get(2)? & 0x02 != 0;
    // bytes hold receive streams (low nibble) for MCS 0-9, 10-11 and 12-13
    let map = |at: usize| {
        let m = b.get(at..at + 3)?;
        let streams = m[0] & 0x0f;
        let mcs = if m[2] & 0x0f == streams {
            13
        } else if m[1] & 0x0f == streams {
            11
        } else {
            9
        };
        (streams > 0).then_some((streams, mcs))
    };
    let base = map(11);
    Some(PhyCaps {
        streams: base.map(|x| x.0),
        mcs: base.map(|x| x.1),
        at160: supports160.then(|| map(14)).flatten(),
        at320: supports320.then(|| map(if supports160 { 17 } else { 14 })).flatten(),
    })
}

/// Parameters(1) basic MCS(4), then width control and centre segments when flagged.
fn eht_op(b: &[u8]) -> Option<WideOp> {
    let has_info = b.first()? & 0x01 != 0;
    has_info.then(|| wide_op(b, 5)).flatten().map(|w| WideOp { code: w.code & 0x07, ..w })
}

/// Decodes the VHT/HE "two bits per stream" map into (streams, highest MCS).
fn nss_map(map: u16, mcs: [u8; 3]) -> Option<(u8, u8)> {
    (0..8u8).rev().find_map(|i| {
        let code = usize::from(map >> (2 * i) & 0x03);
        mcs.get(code).map(|&m| (i + 1, m))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ie(id: u8, body: &[u8]) -> Vec<u8> {
        [&[id, body.len() as u8], body].concat()
    }

    #[test]
    fn reads_basic_elements() {
        let e = parse(
            &[
                ie(0, b"lab"),
                ie(1, &[0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24]),
                ie(3, &[6]),
                ie(7, b"CA \x01\x0b\x1e"),
                ie(50, &[0x30, 0x48, 0x60, 0x6c, 0xff]),
            ]
            .concat(),
        );
        assert_eq!(e.ssid.as_deref(), Some(&b"lab"[..]));
        assert_eq!(e.ds_channel, Some(6));
        assert_eq!(e.country.as_deref(), Some("CA"));
        assert_eq!(e.legacy_rate, Some(54.0));
        assert_eq!(e.load, None);
    }

    #[test]
    fn reads_bss_load() {
        let load = parse(&ie(11, &[7, 0, 51, 0, 0])).load.unwrap();
        assert_eq!(load.stations, 7);
        assert!((load.utilization - 20.0).abs() < 0.01);
    }

    #[test]
    fn survives_truncated_input() {
        assert_eq!(parse(&[]), Elements::default());
        assert_eq!(parse(&[0]), Elements::default());
        let mut bytes = ie(3, &[11]);
        bytes.extend([11, 5, 1]); // claims five bytes, has one
        let e = parse(&bytes);
        assert_eq!(e.ds_channel, Some(11));
        assert_eq!(e.load, None);
        assert_eq!(parse(&ie(11, &[1, 0])).load, None);
    }

    /// RSN body with CCMP ciphers and the given AKM types.
    fn rsn_body(akms: &[u8], caps: u16) -> Vec<u8> {
        let mut b = vec![1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, akms.len() as u8, 0];
        akms.iter().for_each(|a| b.extend([0, 0x0f, 0xac, *a]));
        b.extend(caps.to_le_bytes());
        b
    }

    #[test]
    fn reads_rsn_suites_and_mfp() {
        let rsn = parse(&ie(48, &rsn_body(&[2, 8], 0x0080))).rsn.unwrap();
        assert_eq!((rsn.akms, rsn.ciphers, rsn.mfp_required), (vec![2, 8], vec![4], false));
        let rsn = parse(&ie(48, &rsn_body(&[8], 0x00c0))).rsn.unwrap();
        assert!(rsn.mfp_required);
        // an RSN element whose suite count overruns the body keeps what is really there
        let mut lying = rsn_body(&[2], 0);
        lying[12] = 200;
        assert_eq!(parse(&ie(48, &lying)).rsn.unwrap().akms, vec![2]);
    }

    #[test]
    fn reads_wpa1_and_roaming_flags() {
        let wpa1 = [0, 0x50, 0xf2, 1, 1, 0, 0, 0x50, 0xf2, 2, 1, 0, 0, 0x50, 0xf2, 2, 1, 0, 0, 0x50, 0xf2, 2];
        let e = parse(
            &[ie(221, &wpa1), ie(54, &[1, 2, 0]), ie(70, &[0x02, 0, 0, 0, 0]), ie(127, &[0, 0, 0x08])]
                .concat(),
        );
        assert_eq!(e.wpa.unwrap().akms, vec![2]);
        assert!(!e.p2p);
        assert!(parse(&ie(221, &[0x50, 0x6f, 0x9a, 0x09, 2, 2, 0, 0])).p2p);
        assert_eq!(e.roaming, Roaming { k: true, v: true, r: true });
    }

    #[test]
    fn reads_wifi4_elements() {
        let mut caps = [0u8; 26];
        caps[3..5].fill(0xff); // two streams
        let e = parse(&[ie(45, &caps), ie(61, &[36, 0x05, 0, 0, 0, 0])].concat());
        assert_eq!(e.ht, Some(PhyCaps { streams: Some(2), mcs: Some(7), ..Default::default() }));
        assert_eq!(e.ht_op, Some(HtOp { primary: 36, secondary: 1, segment2: 0 }));
        assert_eq!(parse(&ie(61, &[11, 0x07, 0, 0])).ht_op.unwrap().secondary, -1);
        assert_eq!(parse(&ie(45, &[0, 0])).ht, None);
    }

    #[test]
    fn reads_wifi5_elements() {
        // three streams at MCS 0-9, the rest unsupported
        let caps = [0, 0, 0, 0, 0b1110_1010, 0xff, 0, 0, 0b1110_1010, 0xff, 0, 0];
        let e = parse(&[ie(191, &caps), ie(192, &[1, 42, 50, 0, 0])].concat());
        assert_eq!(e.vht, Some(PhyCaps { streams: Some(3), mcs: Some(9), ..Default::default() }));
        assert_eq!(e.vht_op, Some(WideOp { code: 1, segment0: 42, segment1: 50 }));
    }

    fn he_caps_body(phy0: u8, map80: u16, map160: u16) -> Vec<u8> {
        let mut b = vec![35];
        b.extend([0; 6]);
        b.push(phy0);
        b.extend([0; 10]);
        [map80, map80, map160, map160].iter().for_each(|m| b.extend(m.to_le_bytes()));
        b
    }

    #[test]
    fn reads_wifi6_elements() {
        // four streams MCS 11 up to 80 MHz, two streams MCS 9 at 160 MHz
        let e = parse(&ie(255, &he_caps_body(0x0c, 0xffaa, 0xfff5)));
        assert_eq!(e.he, Some(PhyCaps { streams: Some(4), mcs: Some(11), at160: Some((2, 9)), at320: None }));
        let e = parse(&ie(255, &he_caps_body(0x04, 0xfffa, 0)));
        assert_eq!(e.he.unwrap().at160, None);
    }

    #[test]
    fn reads_wifi6e_operation() {
        // co-hosted and 6 GHz flags set, colour 12, channel 37 with a 160 MHz layout
        let e = parse(&ie(255, &[36, 0, 0x80, 0x02, 12, 0xfc, 0xff, 9, 37, 0x07, 39, 47, 6]));
        let op = e.he_op.unwrap();
        assert_eq!((op.bss_color, op.primary6, op.vht), (Some(12), Some(37), None));
        assert_eq!(op.wide6, Some(WideOp { code: 3, segment0: 39, segment1: 47 }));
        // colouring disabled, embedded VHT info
        let op = parse(&ie(255, &[36, 0, 0x40, 0, 0x8c, 0xfc, 0xff, 1, 155, 0])).he_op.unwrap();
        assert_eq!((op.bss_color, op.wide6), (None, None));
        assert_eq!(op.vht, Some(WideOp { code: 1, segment0: 155, segment1: 0 }));
    }

    fn eht_caps_body(phy0: u8, maps: &[[u8; 3]]) -> Vec<u8> {
        let mut b = vec![108, 0, 0, phy0];
        b.extend([0; 8]);
        maps.iter().for_each(|m| b.extend(m));
        b
    }

    #[test]
    fn reads_wifi7_elements() {
        let bytes = [
            // sent ahead of the HE element on purpose: order must not matter
            ie(255, &eht_caps_body(0x02, &[[0x44, 0x44, 0x44], [0x44, 0x44, 0x22], [0x22, 0x22, 0x22]])),
            ie(255, &he_caps_body(0x0c, 0xffaa, 0xffaa)),
            ie(255, &[106, 0x01, 0x44, 0x44, 0x44, 0x44, 0x04, 47, 31]),
            ie(255, &[107, 0xb0, 0x01]),
        ]
        .concat();
        let e = parse(&bytes);
        assert_eq!(
            e.eht,
            Some(PhyCaps { streams: Some(4), mcs: Some(13), at160: Some((4, 11)), at320: Some((2, 13)) })
        );
        assert_eq!(e.eht_op, Some(WideOp { code: 4, segment0: 47, segment1: 31 }));
        assert!(e.mlo);
        // operation element without the optional width block
        assert_eq!(parse(&ie(255, &[106, 0, 0x44, 0x44, 0x44, 0x44])).eht_op, None);
    }
}
