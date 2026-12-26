//! Signatures with Ed25519, with the refusals of the Java machine.

use ed25519_dalek::{Signature, Verifier, VerifyingKey};

type Result<T> = std::result::Result<T, String>;

/// The field's prime and the order of the group, with the lowest byte first.
const PRIME: [u8; 32] = {
    let mut p = [0xff; 32];
    (p[0], p[31]) = (0xed, 0x7f);
    p
};
const ORDER: [u8; 32] = [
    0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0x10,
];

/// Checks a signature with the bytes that a key has for its point. Java takes no notice of more bytes than a key needs, and
/// halves the signature, whatever its length is.
pub fn verify(key: &[u8], data: &[u8], signature: &[u8]) -> Result<bool> {
    let key = key.get(..32).ok_or("java.security.InvalidKeyException: IOException: null")?;
    let key = point(key)?;
    let (r, s) = signature.split_at(signature.len() / 2);
    let s = number(s).filter(|s| is_less(s, &ORDER)).ok_or("s is too large")?;
    point(r)?;
    let signature = Signature::from_components(r.try_into().map_err(|_| "incorrect length")?, s);
    Ok(key.verify(data, &signature).is_ok())
}

fn point(bytes: &[u8]) -> Result<VerifyingKey> {
    let bytes: &[u8; 32] = bytes.try_into().map_err(|_| "incorrect length")?;
    let mut y = *bytes;
    y[31] &= 0x7f;
    if !is_less(&y, &PRIME) {
        return Err("y value is too large".into());
    }
    // Where x is 0 it has no sign: at 1 and at -1.
    let mut minus_one = PRIME;
    minus_one[0] -= 1;
    let is_zero = number(&[1]) == Some(y) || y == minus_one;
    let found = VerifyingKey::from_bytes(bytes).ok().filter(|_| !is_zero || y == *bytes);
    found.ok_or_else(|| "Invalid point".into())
}

/// A number of any length, if it fits.
fn number(bytes: &[u8]) -> Option<[u8; 32]> {
    let (low, high) = bytes.split_at(bytes.len().min(32));
    let mut out = [0; 32];
    out[..low.len()].copy_from_slice(low);
    high.iter().all(|b| *b == 0).then_some(out)
}

fn is_less(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().rev().lt(b.iter().rev())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    /// The answers of Java 17.
    #[test]
    fn refuses_as_java() {
        let signer = SigningKey::from_bytes(&[7; 32]);
        let key = signer.verifying_key().to_bytes();
        let good = signer.sign(b"abc").to_bytes();
        let check = |key: &[u8], signature: &[u8]| match verify(key, b"abc", signature) {
            Ok(is_good) => is_good.to_string(),
            Err(e) => e,
        };
        let short = "java.security.InvalidKeyException: IOException: null";
        assert_eq!([0, 1, 31].map(|n| check(&key[..n], &good)), [short; 3]);
        let longer = |bytes: &[u8], n: usize| [bytes, &vec![0; n]].concat();
        assert_eq!([0, 1, 200].map(|n| check(&longer(&key, n), &good)), ["true"; 3]);
        assert_eq!([0, 1].map(|n| check(&key, &longer(&good, n))), ["true"; 2]);
        assert_eq!([check(&key, &[]), check(&key, &good[..1]), check(&key, &longer(&good, 64))], ["incorrect length"; 3]);
        let with = |at: std::ops::Range<usize>, byte: u8| {
            let mut changed = good;
            changed[at].fill(byte);
            check(&key, &changed)
        };
        assert_eq!([with(32..64, 0xff), with(0..32, 0xff), with(63..64, 0)], ["s is too large", "y value is too large", "false"]);
        // By the lowest and the highest byte of the point, and what is between them.
        let of = |low: u8, between: u8, high: u8| {
            let mut key = [between; 32];
            (key[0], key[31]) = (low, high);
            check(&key, &good)
        };
        assert_eq!([of(0, 0, 0x80), of(1, 0, 0), of(3, 0, 0x80), of(0xec, 0xff, 0x7f)], ["false"; 4]);
        assert_eq!([of(1, 0, 0x80), of(2, 0, 0), of(7, 0, 0), of(0xec, 0xff, 0xff)], ["Invalid point"; 4]);
        assert_eq!([of(0xed, 0xff, 0x7f), of(0xff, 0xff, 0xff)], ["y value is too large"; 2]);
    }
}
