//! Authenticated YouTube Music cookie parsing and `SAPISIDHASH` header generation.

use std::collections::HashMap;
use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

/// Authenticated cookie header and SAPISID secret used for InnerTube requests.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthCookies {
    cookies: HashMap<String, String>,
    cookie_header: String,
    sapisid: Option<String>,
    sapisid_1p: Option<String>,
    sapisid_3p: Option<String>,
}

impl fmt::Debug for AuthCookies {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthCookies")
            .field("cookie_header", &"<redacted>")
            .field(
                "has_sapisid",
                &(self.sapisid.is_some() || self.sapisid_1p.is_some() || self.sapisid_3p.is_some()),
            )
            .finish()
    }
}

impl AuthCookies {
    fn from_map(cookies: HashMap<String, String>) -> Option<Self> {
        if cookies.is_empty() {
            return None;
        }
        let sapisid = cookies.get("SAPISID").cloned();
        let sapisid_1p = cookies.get("__Secure-1PAPISID").cloned();
        let sapisid_3p = cookies.get("__Secure-3PAPISID").cloned();

        let mut pairs: Vec<String> = cookies.iter().map(|(k, v)| format!("{k}={v}")).collect();
        pairs.sort();

        Some(Self {
            cookies,
            cookie_header: pairs.join("; "),
            sapisid,
            sapisid_1p,
            sapisid_3p,
        })
    }

    /// Extracts YouTube/Google cookies from a Netscape `cookies.txt` payload.
    ///
    /// Prefers `youtube.com` / `music.youtube.com` cookies exclusively so `.google.com`
    /// cookies never leak into YouTube Music requests. Falls back to `google.com` only
    /// when no `youtube.com` cookies exist in the input.
    pub fn from_netscape_text(netscape: &str) -> Option<Self> {
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut yt_ranked: HashMap<String, (u8, String)> = HashMap::new();
        let mut google_fallback: HashMap<String, String> = HashMap::new();

        for line in netscape.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() != 7 {
                continue;
            }
            let expires = parts[4].trim().parse::<i64>().unwrap_or(0);
            if expires > 0 && (expires as u64) <= now_unix {
                continue;
            }
            let domain = parts[0].trim().trim_start_matches('.').to_ascii_lowercase();
            let name = parts[5].trim();
            let value = parts[6].trim();
            if name.is_empty() || value.is_empty() {
                continue;
            }

            let yt_rank = if domain == "music.youtube.com" {
                3
            } else if domain == "youtube.com" {
                2
            } else if domain.ends_with(".youtube.com") {
                1
            } else {
                0
            };

            if yt_rank > 0 {
                let replace = yt_ranked
                    .get(name)
                    .is_none_or(|(prev_rank, _)| yt_rank >= *prev_rank);
                if replace {
                    yt_ranked.insert(name.to_string(), (yt_rank, value.to_string()));
                }
            } else if domain == "google.com" || domain.ends_with(".google.com") {
                google_fallback
                    .entry(name.to_string())
                    .or_insert_with(|| value.to_string());
            }
        }

        if !yt_ranked.is_empty() {
            let map = yt_ranked.into_iter().map(|(k, (_, v))| (k, v)).collect();
            Self::from_map(map)
        } else {
            Self::from_map(google_fallback)
        }
    }

    /// Merges HTTP `Set-Cookie` headers targeting `youtube.com` into a fresh `AuthCookies`.
    ///
    /// Returns `Some(updated)` only when at least one cookie value changed or was deleted.
    pub fn apply_set_cookies(&self, set_cookies: &[String]) -> Option<Self> {
        let mut next = self.cookies.clone();
        let mut changed = false;

        for raw in set_cookies {
            let mut segments = raw.split(';');
            let Some(first) = segments.next() else {
                continue;
            };
            let Some((raw_name, raw_value)) = first.split_once('=') else {
                continue;
            };
            let name = raw_name.trim();
            let value = raw_value.trim();
            if name.is_empty() {
                continue;
            }

            let mut domain: Option<&str> = None;
            let mut delete_by_max_age = false;
            for attr in segments {
                let attr = attr.trim();
                if let Some((k, v)) = attr.split_once('=') {
                    let key = k.trim();
                    let val = v.trim();
                    if key.eq_ignore_ascii_case("domain") {
                        domain = Some(val);
                    } else if key.eq_ignore_ascii_case("max-age")
                        && val.parse::<i64>().is_ok_and(|secs| secs <= 0)
                    {
                        delete_by_max_age = true;
                    }
                }
            }

            if let Some(d) = domain {
                let clean = d.trim().trim_start_matches('.').to_ascii_lowercase();
                if clean != "youtube.com" && !clean.ends_with(".youtube.com") {
                    continue;
                }
            }

            if delete_by_max_age || value.is_empty() || value.eq_ignore_ascii_case("deleted") {
                if next.remove(name).is_some() {
                    changed = true;
                }
            } else if next.get(name).map(String::as_str) != Some(value) {
                next.insert(name.to_string(), value.to_string());
                changed = true;
            }
        }

        if !changed {
            return None;
        }
        Self::from_map(next)
    }

    /// Returns the HTTP `Cookie` header value.
    pub fn cookie_header(&self) -> &str {
        &self.cookie_header
    }

    /// Returns a non-reversible 12-hex-character account fingerprint derived from SAPISID cookies.
    pub fn account_fingerprint(&self) -> Option<String> {
        let seed = self
            .sapisid
            .as_deref()
            .or(self.sapisid_3p.as_deref())
            .or(self.sapisid_1p.as_deref())?;
        let digest = sha1_hex(seed.as_bytes());
        digest.get(..12).map(str::to_owned)
    }

    /// Computes `SAPISIDHASH` / `SAPISID1PHASH` / `SAPISID3PHASH` authorization header for `origin`.
    pub fn sapisidhash_header(&self, origin: &str, unix_secs: u64) -> Option<String> {
        let mut parts = Vec::with_capacity(3);
        for (scheme, val) in [
            ("SAPISIDHASH", self.sapisid.as_deref()),
            ("SAPISID1PHASH", self.sapisid_1p.as_deref()),
            ("SAPISID3PHASH", self.sapisid_3p.as_deref()),
        ] {
            if let Some(sid) = val {
                let input = format!("{unix_secs} {sid} {origin}");
                let digest = sha1_hex(input.as_bytes());
                parts.push(format!("{scheme} {unix_secs}_{digest}"));
            }
        }
        (!parts.is_empty()).then(|| parts.join(" "))
    }

    /// Computes `SAPISIDHASH` using the current system timestamp.
    pub fn current_sapisidhash(&self, origin: &str) -> Option<String> {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.sapisidhash_header(origin, ts)
    }
}

/// Pure-Rust SHA-1 digest (RFC 3174) encoded as lowercase hex for `SAPISIDHASH`.
pub fn sha1_hex(data: &[u8]) -> String {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let (chunks, _) = msg.as_chunks::<64>();
    for chunk in chunks {
        let mut w = [0u32; 80];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let j = i * 4;
            *word = u32::from_be_bytes([chunk[j], chunk[j + 1], chunk[j + 2], chunk[j + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let mut a = h0;
        let mut b = h1;
        let mut c = h2;
        let mut d = h3;
        let mut e = h4;

        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    format!("{h0:08x}{h1:08x}{h2:08x}{h3:08x}{h4:08x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_matches_rfc_test_vector() {
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    }

    #[test]
    fn parses_netscape_cookies_computes_sapisidhash_and_redacts_debug() {
        let netscape = "\
# Netscape HTTP Cookie File
.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tSECRET_SAPI_123
.youtube.com\tTRUE\t/\tTRUE\t0\tLOGIN_INFO\tSECRET_LOGIN_456
";
        let auth = AuthCookies::from_netscape_text(netscape).expect("parse auth cookies");
        assert!(auth.cookie_header().contains("SAPISID=SECRET_SAPI_123"));
        assert!(auth.cookie_header().contains("LOGIN_INFO=SECRET_LOGIN_456"));

        let hdr = auth
            .sapisidhash_header("https://music.youtube.com", 1_700_000_000)
            .expect("sapisidhash");
        assert!(hdr.starts_with("SAPISIDHASH 1700000000_"));
        assert_eq!(hdr.len(), "SAPISIDHASH 1700000000_".len() + 40);

        let dbg = format!("{auth:?}");
        assert!(!dbg.contains("SECRET_SAPI_123"));
        assert!(!dbg.contains("SECRET_LOGIN_456"));
        assert!(dbg.contains("<redacted>"));
    }

    #[test]
    fn emits_all_sapisid_hash_schemes_without_mislabeling() {
        let all = "\
.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tS0
.youtube.com\tTRUE\t/\tTRUE\t0\t__Secure-1PAPISID\tS1
.youtube.com\tTRUE\t/\tTRUE\t0\t__Secure-3PAPISID\tS3
";
        let auth = AuthCookies::from_netscape_text(all).expect("parse all");
        let hdr = auth
            .sapisidhash_header("https://music.youtube.com", 1_700_000_000)
            .expect("hdr");
        let parts: Vec<&str> = hdr.split(' ').collect();
        assert_eq!(parts.len(), 6);
        assert_eq!(parts[0], "SAPISIDHASH");
        assert_eq!(parts[2], "SAPISID1PHASH");
        assert_eq!(parts[4], "SAPISID3PHASH");

        let only_3p = ".youtube.com\tTRUE\t/\tTRUE\t0\t__Secure-3PAPISID\tONLY3P\n";
        let auth3 = AuthCookies::from_netscape_text(only_3p).expect("parse 3p");
        let hdr3 = auth3
            .sapisidhash_header("https://music.youtube.com", 1_700_000_000)
            .expect("hdr3");
        assert!(hdr3.starts_with("SAPISID3PHASH 1700000000_"));
        assert!(!hdr3.contains("SAPISIDHASH "));
    }

    #[test]
    fn filters_google_domain_and_expired_cookies_and_prefers_music_host() {
        let netscape = "\
.google.com\tTRUE\t/\tTRUE\t0\tGOOGLE_ONLY\tshould_not_leak
.google.com\tTRUE\t/\tTRUE\t0\tSAPISID\tgoogle_sapi
.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tyt_sapi
.youtube.com\tTRUE\t/\tTRUE\t0\tPREF\troot_pref
music.youtube.com\tFALSE\t/\tTRUE\t0\tPREF\tmusic_pref
.youtube.com\tTRUE\t/\tTRUE\t1\tEXPIRED_ONE\told_val
";
        let auth = AuthCookies::from_netscape_text(netscape).expect("parse");
        let hdr = auth.cookie_header();
        assert!(!hdr.contains("GOOGLE_ONLY"));
        assert!(!hdr.contains("google_sapi"));
        assert!(hdr.contains("SAPISID=yt_sapi"));
        assert!(hdr.contains("PREF=music_pref"));
        assert!(!hdr.contains("root_pref"));
        assert!(!hdr.contains("EXPIRED_ONE"));
    }

    #[test]
    fn apply_set_cookies_updates_rotations_ignores_foreign_and_deletes_expired() {
        let netscape = "\
.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tS0
.youtube.com\tTRUE\t/\tTRUE\t0\t__Secure-1PSIDTS\told_ts
.youtube.com\tTRUE\t/\tTRUE\t0\tSIDCC\told_sidcc
";
        let auth = AuthCookies::from_netscape_text(netscape).expect("parse");
        assert!(auth
            .apply_set_cookies(&["__Secure-1PSIDTS=old_ts; Domain=.youtube.com".to_string()])
            .is_none());

        let updated = auth
            .apply_set_cookies(&[
                "__Secure-1PSIDTS=new_ts; Domain=.youtube.com; Path=/; Secure; HttpOnly"
                    .to_string(),
                "FOREIGN=val; Domain=.google.com; Path=/".to_string(),
                "SIDCC=gone; Domain=.youtube.com; Max-Age=0".to_string(),
            ])
            .expect("should report change");
        let hdr = updated.cookie_header();
        assert!(hdr.contains("__Secure-1PSIDTS=new_ts"));
        assert!(!hdr.contains("old_ts"));
        assert!(!hdr.contains("FOREIGN"));
        assert!(!hdr.contains("SIDCC"));
        assert!(hdr.contains("SAPISID=S0"));
    }
}
