//! Offline MAC prefix to vendor lookup from an embedded slice of the IEEE registry.

use std::sync::OnceLock;

static DATA: &str = include_str!("oui.txt");

/// Sorted (prefix, vendor) pairs, about 11000 entries.
fn table() -> &'static [(u32, &'static str)] {
    static TABLE: OnceLock<Vec<(u32, &str)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table: Vec<_> = DATA
            .lines()
            .filter_map(|line| line.split_once('|'))
            .flat_map(|(vendor, hex)| {
                (0..hex.len() / 6)
                    .filter_map(move |i| u32::from_str_radix(hex.get(i * 6..i * 6 + 6)?, 16).ok())
                    .map(move |prefix| (prefix, vendor))
            })
            .collect();
        table.sort_unstable();
        table
    })
}

/// Vendor name, plus whether it was inferred.
///
/// Extra SSIDs on one radio usually reuse its MAC with the "locally administered"
/// bit set. Clearing that bit finds the maker, but it is a deduction, so say so.
pub fn vendor(mac: [u8; 6]) -> Option<(&'static str, bool)> {
    let find = |first: u8| {
        let prefix = u32::from_be_bytes([0, first, mac[1], mac[2]]);
        let at = table().binary_search_by_key(&prefix, |entry| entry.0).ok()?;
        Some(table()[at].1)
    };
    let local = mac[0] & 0x02 != 0;
    find(mac[0]).map(|v| (v, false)).or_else(|| find(mac[0] & !0x02).filter(|_| local).map(|v| (v, true)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_common_router_vendors() {
        for (mac, name) in [
            ([0x04, 0x18, 0xd6, 0, 0, 1], "Ubiquiti"),
            ([0x00, 0x0c, 0xe7, 0, 0, 1], "MediaTek"),
            ([0x00, 0x00, 0x0c, 0, 0, 1], "Cisco"),
            ([0x34, 0x3a, 0x20, 0, 0, 1], "Aruba"),
        ] {
            assert_eq!(vendor(mac), Some((name, false)));
        }
    }

    #[test]
    fn marks_locally_administered_matches_as_inferred() {
        assert_eq!(vendor([0x06, 0x18, 0xd6, 0, 0, 1]), Some(("Ubiquiti", true)));
        assert_eq!(vendor([0xff, 0xff, 0xff, 0, 0, 1]), None);
    }

    #[test]
    fn table_is_complete_and_unique() {
        assert!(table().len() > 10_000);
        assert!(table().windows(2).all(|w| w[0].0 < w[1].0));
    }
}
