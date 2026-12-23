//! Security label from RSN/WPA elements and the capability "privacy" bit.

use super::ie::Elements;
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Strength {
    Open,
    Weak,
    Good,
    Strong,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Security {
    pub label: &'static str,
    pub strength: Strength,
}

impl Security {
    pub const fn new(label: &'static str, strength: Strength) -> Security {
        Security { label, strength }
    }
}

pub fn classify(e: &Elements, privacy: bool) -> Security {
    use Strength::*;
    let Some(rsn) = &e.rsn else {
        return match &e.wpa {
            Some(wpa) if wpa.akms.contains(&1) => Security::new("WPA-Enterprise", Weak),
            Some(_) => Security::new("WPA-PSK", Weak),
            None if privacy => Security::new("WEP", Weak),
            None => Security::new("Open", Open),
        };
    };
    let has = |types: &[u8]| rsn.akms.iter().any(|a| types.contains(a));
    let sae = has(&[8, 9, 24, 25]);
    let psk = has(&[2, 4, 6]);
    if has(&[11, 12, 13]) {
        Security::new("WPA3-Enterprise 192-bit", Strong)
    } else if has(&[1, 3, 5]) {
        // WPA3-Enterprise reuses the WPA2 key types but makes frame protection mandatory
        match rsn.mfp_required {
            true => Security::new("WPA3-Enterprise", Strong),
            false => Security::new("WPA2-Enterprise", Strong),
        }
    } else if sae && psk {
        Security::new("WPA2/WPA3", Strong)
    } else if sae {
        Security::new("WPA3-SAE", Strong)
    } else if psk && e.wpa.is_some() {
        Security::new("WPA/WPA2-PSK", Good)
    } else if psk {
        // TKIP-only WPA2 is as weak as WPA1
        match rsn.ciphers.iter().any(|c| *c != 2) {
            true => Security::new("WPA2-PSK", Good),
            false => Security::new("WPA2-PSK (TKIP)", Weak),
        }
    } else if has(&[18]) {
        Security::new("OWE", Good)
    } else {
        Security::new("RSN (other)", Good)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wifi::ie::Rsn;

    fn label(akms: &[u8], mfp_required: bool) -> &'static str {
        let rsn = Rsn { akms: akms.to_vec(), ciphers: vec![4], mfp_required };
        classify(&Elements { rsn: Some(rsn), ..Default::default() }, true).label
    }

    #[test]
    fn labels_rsn_networks() {
        assert_eq!(label(&[2], false), "WPA2-PSK");
        assert_eq!(label(&[2, 8], false), "WPA2/WPA3");
        assert_eq!(label(&[8, 24], true), "WPA3-SAE");
        assert_eq!(label(&[1, 3], false), "WPA2-Enterprise");
        assert_eq!(label(&[5], true), "WPA3-Enterprise");
        assert_eq!(label(&[12], true), "WPA3-Enterprise 192-bit");
        assert_eq!(label(&[18], true), "OWE");
        assert_eq!(label(&[200], false), "RSN (other)");
    }

    #[test]
    fn flags_weak_and_open_networks() {
        let e = Elements::default();
        assert_eq!(classify(&e, false), Security::new("Open", Strength::Open));
        assert_eq!(classify(&e, true), Security::new("WEP", Strength::Weak));
        let wpa = Some(Rsn { akms: vec![2], ciphers: vec![2], mfp_required: false });
        let mixed = Elements { rsn: wpa.clone(), wpa: wpa.clone(), ..Default::default() };
        assert_eq!(classify(&mixed, true).label, "WPA/WPA2-PSK");
        assert_eq!(classify(&Elements { wpa, ..Default::default() }, true).strength, Strength::Weak);
    }
}
