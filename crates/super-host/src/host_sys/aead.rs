//! ChaCha20-Poly1305 (RFC 8439) and Ed25519 (RFC 8032) for `std.sec.crypto`, from aws-lc.
//!
//! Keys, nonces, signatures and ciphertexts cross into Super as hex text. A wrong length or a
//! character that is not a hex digit is an error, never padded or hashed into shape.

use aws_lc_rs::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use super_runtime::{HostEnv, Value};

use super::{arg_str, cb, err_val, hex_decode, hex_encode, ok_str};

/// The `N` bytes written as hex in `text`; `what` names the value in the error.
fn exact<const N: usize>(text: &str, what: &str) -> Result<[u8; N], String> {
    hex_decode(text)
        .and_then(|b| <[u8; N]>::try_from(b).ok())
        .ok_or_else(|| format!("{what} must be {} hex digits", 2 * N))
}

fn cipher(key: &str, nonce: &str) -> Result<(LessSafeKey, Nonce), String> {
    let key = exact::<32>(key, "aead: key")?;
    let nonce = exact::<12>(nonce, "aead: nonce")?;
    let key = UnboundKey::new(&CHACHA20_POLY1305, &key).map_err(|_| "aead: bad key")?;
    Ok((LessSafeKey::new(key), Nonce::assume_unique_for_key(nonce)))
}

/// Ciphertext followed by the 16-byte tag, as hex.
fn encrypt(key: &str, nonce: &str, plain: &str) -> Result<String, String> {
    let (key, nonce) = cipher(key, nonce)?;
    let mut data = plain.as_bytes().to_vec();
    key.seal_in_place_append_tag(nonce, Aad::empty(), &mut data)
        .map_err(|_| "aead: text too long")?;
    Ok(hex_encode(&data))
}

fn decrypt(key: &str, nonce: &str, blob: &str) -> Result<String, String> {
    let (key, nonce) = cipher(key, nonce)?;
    let mut data = hex_decode(blob).ok_or("aead: ciphertext is not hex")?;
    let plain = key
        .open_in_place(nonce, Aad::empty(), &mut data)
        .map_err(|_| "aead: wrong key or nonce, or changed ciphertext")?;
    String::from_utf8(plain.to_vec()).map_err(|_| "aead: not text".into())
}

fn key_pair(seed: &str) -> Result<Ed25519KeyPair, String> {
    let seed = exact::<32>(seed, "ed25519: seed")?;
    Ed25519KeyPair::from_seed_unchecked(&seed).map_err(|_| "ed25519: bad seed".into())
}

fn verify(public: &str, msg: &str, sig: &str) -> Result<bool, String> {
    let public = exact::<32>(public, "ed25519: public key")?;
    let sig = exact::<64>(sig, "ed25519: signature")?;
    Ok(UnparsedPublicKey::new(&ED25519, public)
        .verify(msg.as_bytes(), &sig)
        .is_ok())
}

fn answer(r: Result<String, String>) -> Value {
    r.map_or_else(err_val, ok_str)
}

pub(super) fn register(env: &mut HostEnv) {
    // sys_aead_encrypt(key_hex, nonce_hex, text) -> hex
    env.register_fn(
        "sys_aead_encrypt",
        cb(|a| answer(encrypt(&arg_str(a, 0), &arg_str(a, 1), &arg_str(a, 2)))),
    );
    // sys_aead_decrypt(key_hex, nonce_hex, hex) -> text
    env.register_fn(
        "sys_aead_decrypt",
        cb(|a| answer(decrypt(&arg_str(a, 0), &arg_str(a, 1), &arg_str(a, 2)))),
    );
    // sys_ed25519_public(seed_hex) -> hex
    env.register_fn(
        "sys_ed25519_public",
        cb(|a| answer(key_pair(&arg_str(a, 0)).map(|k| hex_encode(k.public_key().as_ref())))),
    );
    // sys_ed25519_sign(seed_hex, text) -> hex
    env.register_fn(
        "sys_ed25519_sign",
        cb(|a| {
            let msg = arg_str(a, 1);
            answer(key_pair(&arg_str(a, 0)).map(|k| hex_encode(k.sign(msg.as_bytes()).as_ref())))
        }),
    );
    // sys_ed25519_verify(public_hex, text, signature_hex) -> bool
    env.register_fn(
        "sys_ed25519_verify",
        cb(|a| {
            Value::Bool(verify(&arg_str(a, 0), &arg_str(a, 1), &arg_str(a, 2)).unwrap_or(false))
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 8439 section 2.8.2 without its additional data, which this interface does not take:
    /// the ciphertext is the one printed there.
    #[test]
    fn chacha20_poly1305_matches_the_rfc() {
        let key: String = (0x80..0xa0).map(|b: u8| format!("{b:02x}")).collect();
        let nonce = "070000004041424344454647";
        let plain = "Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let blob = encrypt(&key, nonce, plain).unwrap();
        assert!(blob.starts_with("d31a8d34648e60db7b86afbc53ef7ec2"));
        assert_eq!(blob.len(), 2 * (plain.len() + 16));
        assert_eq!(decrypt(&key, nonce, &blob).unwrap(), plain);
        assert!(decrypt(&key, "070000004041424344454648", &blob).is_err());
        assert!(decrypt(&key, nonce, &blob[2..]).is_err());
        assert!(encrypt("k", nonce, plain).is_err());
        assert!(encrypt(&key, "n", plain).is_err());
    }

    /// RFC 8032 section 7.1, test 1.
    #[test]
    fn ed25519_matches_the_rfc() {
        let seed = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
        let public = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
        let sig = "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b";
        let pair = key_pair(seed).unwrap();
        assert_eq!(hex_encode(pair.public_key().as_ref()), public);
        assert_eq!(hex_encode(pair.sign(b"").as_ref()), sig);
        assert_eq!(verify(public, "", sig), Ok(true));
        assert_eq!(verify(public, "x", sig), Ok(false));
        assert_eq!(verify(seed, "", sig), Ok(false));
        assert!(verify(public, "", &sig[2..]).is_err());
    }
}
