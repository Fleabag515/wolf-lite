//! One-time codes (TOTP, RFC 6238), from the secret that a site gave for them.

use ring::hmac;

/// The code for the time `now` (seconds since 1970), how many seconds it is still good for, and
/// for how long one is. `secret`: base32, or an otpauth:// address.
pub fn code(secret: &str, now: u64) -> Option<(String, u64, u64)> {
    let (mut key, mut digits, mut period, mut kind) = (secret.trim().to_owned(), 6u32, 30u64, hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY);
    if key.to_ascii_lowercase().starts_with("otpauth://") {
        let url = url::Url::parse(&key).ok()?;
        if url.host_str() != Some("totp") {
            return None; // (one that counts up with each use)
        }
        key = String::new();
        for (name, value) in url.query_pairs() {
            match &*name.to_ascii_lowercase() {
                "secret" => key = value.into_owned(),
                "digits" => digits = value.parse().ok()?,
                "period" => period = value.parse().ok()?,
                "algorithm" => {
                    kind = match &*value.to_ascii_uppercase().replace('-', "") {
                        "SHA1" => hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
                        "SHA256" => hmac::HMAC_SHA256,
                        "SHA512" => hmac::HMAC_SHA512,
                        _ => return None,
                    }
                }
                _ => {}
            }
        }
    }
    let key = zeroize::Zeroizing::new(base32(&key)?);
    if !(6..=8).contains(&digits) || !(5..=600).contains(&period) || key.is_empty() {
        return None;
    }
    let tag = hmac::sign(&hmac::Key::new(kind, &key), &(now / period).to_be_bytes());
    let tag = tag.as_ref();
    let at = (tag[tag.len() - 1] & 15) as usize;
    let number = u32::from_be_bytes(tag[at..at + 4].try_into().ok()?) & 0x7fff_ffff;
    Some((format!("{:0width$}", number % 10u32.pow(digits), width = digits as usize), period - now % period, period))
}

fn base32(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut bits, mut n) = (Vec::new(), 0u32, 0);
    for c in text.chars().filter(|c| !matches!(c, ' ' | '-' | '=')) {
        let v = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u32 - 'A' as u32,
            c @ '2'..='7' => c as u32 - '2' as u32 + 26,
            _ => return None,
        };
        (bits, n) = (bits << 5 | v, n + 5);
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    Some(out)
}

#[test]
fn the_codes_of_the_standard() {
    // (RFC 6238, appendix B)
    let long = |s: &str, kind: &str| format!("otpauth://totp/A:b?secret={s}&digits=8&algorithm={kind}&period=30");
    let sha1 = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    assert_eq!(code(&long(sha1, "SHA1"), 59), Some(("94287082".into(), 1, 30)));
    assert_eq!(code(&long(sha1, "SHA1"), 1111111109).unwrap().0, "07081804");
    assert_eq!(code(&long("GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA", "SHA256"), 59).unwrap().0, "46119246");
    assert_eq!(code("gezd gnbv gy3t qojq gezd gnbv gy3t qojq", 59).unwrap().0, "287082");
    for no in ["", "not base32!", "otpauth://hotp/x?secret=GEZDGNBV", "otpauth://totp/x?secret=GEZDGNBV&digits=40", "otpauth://totp/x?secret=GEZDGNBV&period=0", "otpauth://totp/x"] {
        assert_eq!(code(no, 59), None, "{no}");
    }
}
