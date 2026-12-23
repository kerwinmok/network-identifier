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
    for (id, b) in walk(ies) {
        match id {
            0 if e.ssid.is_none() && b.len() <= 32 => e.ssid = Some(b.to_vec()),
            1 | 50 => e.legacy_rate = max_rate(e.legacy_rate, b),
            3 => e.ds_channel = b.first().copied(),
            7 => e.country = country(b),
            11 => e.load = bss_load(b),
            48 => e.rsn = rsn(b, OUI_IEEE),
            54 => e.roaming.r = true,
            70 => e.roaming.k = b.first().is_some_and(|v| v & 0x02 != 0),
            127 => e.roaming.v = b.get(2).is_some_and(|v| v & 0x08 != 0),
            221 if b.starts_with(&[0x00, 0x50, 0xf2, 0x01]) => e.wpa = rsn(&b[4..], OUI_MICROSOFT),
            _ => {}
        }
    }
    e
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
    let types = list.chunks_exact(4).take(count).filter(|s| s[..3] == oui).map(|s| s[3]).collect();
    (types, at + 2 + count * 4)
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
        assert_eq!(e.roaming, Roaming { k: true, v: true, r: true });
    }
}
