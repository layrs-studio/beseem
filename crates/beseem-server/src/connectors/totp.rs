//! One-time codes (RFC 6238, the codes of authenticator apps), made from the key kept in
//! the vault, so a connector can log in on sites with two-step verification.

use hmac::{Hmac, Mac};
use zeroize::Zeroizing;

/// Decodes a base32 key (RFC 4648, without padding, as `parse_totp` stores it).
fn base32_decode(key: &str) -> Option<Zeroizing<Vec<u8>>> {
    let mut out = Zeroizing::new(Vec::with_capacity(key.len() * 5 / 8));
    let (mut buffer, mut bits) = (0u64, 0u32);
    for c in key.trim_end_matches('=').chars() {
        let value = match c {
            'A'..='Z' => c as u64 - 'A' as u64,
            'a'..='z' => c as u64 - 'a' as u64,
            '2'..='7' => c as u64 - '2' as u64 + 26,
            _ => return None,
        };
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The 6-digit code for a given Unix time (30-second steps, HMAC-SHA1).
pub fn code_at(key_base32: &str, unix_seconds: u64) -> Option<String> {
    let key = base32_decode(key_base32)?;
    let mut mac = Hmac::<sha1::Sha1>::new_from_slice(&key).ok()?;
    mac.update(&(unix_seconds / 30).to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[19] & 0x0f) as usize;
    let number = u32::from_be_bytes([digest[offset] & 0x7f, digest[offset + 1], digest[offset + 2], digest[offset + 3]]);
    Some(format!("{:06}", number % 1_000_000))
}

/// The code to type now. Near the end of a 30-second step, the next code is given, so it
/// is still valid when the site checks it.
pub fn current_code(key_base32: &str) -> Option<String> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let now = if now % 30 >= 27 { now + 3 } else { now };
    code_at(key_base32, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_rfc_test_vectors() {
        // RFC 6238, SHA1 key "12345678901234567890" (base32 below), 8-digit codes cut to 6.
        let key = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        assert_eq!(code_at(key, 59).as_deref(), Some("287082"));
        assert_eq!(code_at(key, 1_111_111_109).as_deref(), Some("081804"));
        assert_eq!(code_at(key, 2_000_000_000).as_deref(), Some("279037"));
        assert_eq!(code_at("not base32!", 59), None);
    }
}
