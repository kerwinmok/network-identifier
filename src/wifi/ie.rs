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
    for (id, b) in walk(ies) {
        match id {
            0 if e.ssid.is_none() && b.len() <= 32 => e.ssid = Some(b.to_vec()),
            1 | 50 => e.legacy_rate = max_rate(e.legacy_rate, b),
            3 => e.ds_channel = b.first().copied(),
            7 => e.country = country(b),
            11 => e.load = bss_load(b),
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
    code.iter()
        .all(u8::is_ascii_alphabetic)
        .then(|| String::from_utf8_lossy(code).to_uppercase())
}

fn bss_load(b: &[u8]) -> Option<BssLoad> {
    Some(BssLoad {
        stations: le16(b, 0)?,
        utilization: f32::from(*b.get(2)?) / 255.0 * 100.0,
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
}
