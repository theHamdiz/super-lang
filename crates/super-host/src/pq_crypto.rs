//! Post-quantum + extended hash host primitives (FIPS 203/204, BLAKE2/3, SHA-3).

use std::sync::{Arc, Mutex, OnceLock};

use blake2::{Blake2b512, Blake2s256, Digest as BlakeDigest};
use ml_dsa::{
    EncodedVerifyingKey, Generate as MlDsaGenerate, KeyExport as MlDsaKeyExport, KeyInit, Keypair,
    MlDsa65, Signature, SignatureEncoding, Signer, Verifier, VerifyingKey,
};
use ml_kem::kem::Key;
use ml_kem::ml_kem_768::{self as kem768, MlKem768};
use ml_kem::{Decapsulate, Encapsulate, Kem};
use sha3::{
    Keccak256, Sha3_256, Sha3_512, Shake128, Shake256,
    digest::{Digest as Sha3Digest, ExtendableOutput, Update as Sha3Update, XofReader},
};
use super_runtime::{HostCallback, HostEnv, Value};
use x25519_dalek::{PublicKey, StaticSecret};

fn cb(f: impl Fn(&[Value]) -> Value + Send + Sync + 'static) -> HostCallback {
    Arc::new(f)
}

fn arg_str(args: &[Value], i: usize) -> String {
    args.get(i).map(Value::as_str).unwrap_or_default()
}

fn arg_int(args: &[Value], i: usize) -> i64 {
    args.get(i).map(Value::as_int).unwrap_or(0)
}

fn ok_str(s: impl Into<String>) -> Value {
    Value::Str(s.into().into())
}

fn err_val(msg: impl Into<String>) -> Value {
    Value::Error(msg.into())
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xf) as usize] as char);
    }
    out
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let hi = from_hex(bytes[i])?;
        let lo = from_hex(bytes[i + 1])?;
        out.push((hi << 4) | lo);
        i += 2;
    }
    Some(out)
}

fn from_hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn input_bytes(args: &[Value]) -> Vec<u8> {
    match args.first() {
        Some(Value::Bytes(b)) => b.clone(),
        Some(v) => v.as_str().into_bytes(),
        None => Vec::new(),
    }
}

fn shake_hex(xof: impl ExtendableOutput, out_len: usize) -> String {
    let n = out_len.clamp(1, 1 << 16);
    let mut buf = vec![0u8; n];
    xof.finalize_xof().read(&mut buf);
    hex_encode(&buf)
}

struct PqStore {
    next: i64,
    mldsa: std::collections::HashMap<i64, ml_dsa::SigningKey<MlDsa65>>,
}

fn store() -> &'static Mutex<PqStore> {
    static S: OnceLock<Mutex<PqStore>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(PqStore {
            next: 1,
            mldsa: std::collections::HashMap::new(),
        })
    })
}

/// Stops the program without entropy: the alternative is a key anyone can guess.
fn random_x25519() -> StaticSecret {
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).expect("the operating system gives no random bytes");
    StaticSecret::from(key)
}

/// Secret of the hybrid exchange. The hash covers everything that was sent, because X25519 gives
/// one result for several encodings of a public key: a changed message must change the secret.
fn hybrid_secret(x_ss: &[u8], pq_ss: &[u8], eph_pk: &[u8], x_pk: &[u8], ct: &[u8]) -> String {
    let mut h = Sha3_256::new();
    for part in [b"super-hybrid-v2", x_ss, pq_ss, eph_pk, x_pk, ct] {
        Sha3Digest::update(&mut h, part);
    }
    hex_encode(&Sha3Digest::finalize(h))
}

/// Chains of the one-time signature: one per hex digit of the digest, and three for the checksum.
const HBS_CHAINS: usize = 64 + 3;

/// How far each chain goes for `msg`. The checksum falls when a digit rises, so nobody can walk a
/// signature's chains on to those of another message.
fn hbs_steps(msg: &str) -> [u8; HBS_CHAINS] {
    let mut steps = [0u8; HBS_CHAINS];
    let digest = Sha3_256::digest(msg.as_bytes());
    for (i, byte) in digest.iter().enumerate() {
        steps[2 * i] = byte >> 4;
        steps[2 * i + 1] = byte & 15;
    }
    let sum: u16 = steps[..64].iter().map(|&s| u16::from(15 - s)).sum();
    for (i, step) in steps[64..].iter_mut().enumerate() {
        *step = (sum >> (8 - 4 * i) & 15) as u8;
    }
    steps
}

/// `node` after `n` more steps of its chain.
fn hbs_walk(mut node: [u8; 32], n: u8) -> [u8; 32] {
    for _ in 0..n {
        node = Sha3_256::digest(node).into();
    }
    node
}

/// Start of chain `i`.
fn hbs_start(sk: &[u8; 32], i: usize) -> [u8; 32] {
    Sha3_256::digest([&sk[..], &[i as u8]].concat()).into()
}

/// Public key: the hash of all chain ends.
fn hbs_public(ends: impl Iterator<Item = [u8; 32]>) -> [u8; 32] {
    let mut h = Sha3_256::new();
    for end in ends {
        Sha3Digest::update(&mut h, end);
    }
    Sha3Digest::finalize(h).into()
}

fn hbs_sign(sk: &[u8; 32], msg: &str) -> Vec<u8> {
    let nodes = hbs_steps(msg).into_iter().enumerate();
    nodes
        .flat_map(|(i, n)| hbs_walk(hbs_start(sk, i), n))
        .collect()
}

fn hbs_verify(pk: &[u8], msg: &str, sig: &[u8]) -> bool {
    let (nodes, rest) = sig.as_chunks::<32>();
    nodes.len() == HBS_CHAINS
        && rest.is_empty()
        && hbs_public(
            nodes
                .iter()
                .zip(hbs_steps(msg))
                .map(|(&node, n)| hbs_walk(node, 15 - n)),
        ) == pk
}

/// `n` bytes derived from `ikm` for the purpose `info`. Each block of 64 is hashed from the input,
/// so knowing one part of the output says nothing about another.
fn kdf_sha3(ikm: &[u8], info: &[u8], n: usize) -> Vec<u8> {
    let mut head = Sha3_512::new();
    Sha3Digest::update(&mut head, b"super-kdf-v1");
    for part in [ikm, info] {
        Sha3Digest::update(&mut head, (part.len() as u32).to_be_bytes());
        Sha3Digest::update(&mut head, part);
    }
    let mut out = Vec::with_capacity(n + 64);
    let mut block = 0u32;
    while out.len() < n {
        let mut h = head.clone();
        if block > 0 {
            Sha3Digest::update(&mut h, block.to_be_bytes());
        }
        out.extend_from_slice(&Sha3Digest::finalize(h));
        block += 1;
    }
    out.truncate(n);
    out
}

/// Register BLAKE2/3, SHA-3/SHAKE/Keccak, ML-KEM-768, ML-DSA-65, hybrid X25519+ML-KEM, HBS-OTS.
pub fn register_pq_crypto(env: &mut HostEnv) {
    env.register_fn(
        "sys_blake3",
        cb(|args| ok_str(hex_encode(blake3::hash(&input_bytes(args)).as_bytes()))),
    );
    env.register_fn(
        "sys_blake2s",
        cb(|args| ok_str(hex_encode(&Blake2s256::digest(input_bytes(args))))),
    );
    env.register_fn(
        "sys_blake2b",
        cb(|args| ok_str(hex_encode(&Blake2b512::digest(input_bytes(args))))),
    );
    env.register_fn(
        "sys_sha3_256",
        cb(|args| ok_str(hex_encode(&Sha3_256::digest(input_bytes(args))))),
    );
    env.register_fn(
        "sys_sha3_512",
        cb(|args| ok_str(hex_encode(&Sha3_512::digest(input_bytes(args))))),
    );
    env.register_fn(
        "sys_keccak256",
        cb(|args| ok_str(hex_encode(&Keccak256::digest(input_bytes(args))))),
    );
    env.register_fn(
        "sys_shake128",
        cb(|args| {
            let data = input_bytes(args);
            let out_len = arg_int(args, 1).clamp(1, 65_536) as usize;
            let mut h = Shake128::default();
            Sha3Update::update(&mut h, &data);
            ok_str(shake_hex(h, out_len))
        }),
    );
    env.register_fn(
        "sys_shake256",
        cb(|args| {
            let data = input_bytes(args);
            let out_len = arg_int(args, 1).clamp(1, 65_536) as usize;
            let mut h = Shake256::default();
            Sha3Update::update(&mut h, &data);
            ok_str(shake_hex(h, out_len))
        }),
    );

    env.register_fn(
        "sys_mlkem768_keygen",
        cb(|_| {
            let (dk, ek) = MlKem768::generate_keypair();
            ok_str(format!(
                "{}:{}",
                hex_encode(dk.to_bytes().as_slice()),
                hex_encode(ek.to_bytes().as_slice())
            ))
        }),
    );
    env.register_fn(
        "sys_mlkem768_encaps",
        cb(|args| {
            let Some(ek_bytes) = hex_decode(&arg_str(args, 0)) else {
                return err_val("bad ek hex");
            };
            let Ok(key) = Key::<kem768::EncapsulationKey>::try_from(ek_bytes.as_slice()) else {
                return err_val("bad ek length");
            };
            let Ok(ek) = kem768::EncapsulationKey::new(&key) else {
                return err_val("invalid ek");
            };
            let (ct, ss) = ek.encapsulate();
            ok_str(format!(
                "{}:{}",
                hex_encode(ct.as_slice()),
                hex_encode(ss.as_slice())
            ))
        }),
    );
    env.register_fn(
        "sys_mlkem768_decaps",
        cb(|args| {
            let Some(seed_bytes) = hex_decode(&arg_str(args, 0)) else {
                return err_val("bad seed hex");
            };
            if seed_bytes.len() != 64 {
                return err_val("seed must be 64 bytes");
            }
            let Some(ct_bytes) = hex_decode(&arg_str(args, 1)) else {
                return err_val("bad ct hex");
            };
            let mut seed = [0u8; 64];
            seed.copy_from_slice(&seed_bytes);
            let dk = kem768::DecapsulationKey::from_seed(seed.into());
            let Ok(ct) = kem768::Ciphertext::try_from(ct_bytes.as_slice()) else {
                return err_val("bad ct length");
            };
            ok_str(hex_encode(dk.decapsulate(&ct).as_slice()))
        }),
    );

    env.register_fn(
        "sys_hybrid_kem_keygen",
        cb(|_| {
            let x_sk = random_x25519();
            let x_pk = PublicKey::from(&x_sk);
            let (dk, ek) = MlKem768::generate_keypair();
            ok_str(format!(
                "{}:{}:{}:{}",
                hex_encode(x_sk.as_bytes()),
                hex_encode(x_pk.as_bytes()),
                hex_encode(dk.to_bytes().as_slice()),
                hex_encode(ek.to_bytes().as_slice())
            ))
        }),
    );
    env.register_fn(
        "sys_hybrid_kem_encaps",
        cb(|args| {
            let Some(x_pk_b) = hex_decode(&arg_str(args, 0)) else {
                return err_val("bad x25519 pk");
            };
            if x_pk_b.len() != 32 {
                return err_val("x25519 pk must be 32 bytes");
            }
            let Some(ek_bytes) = hex_decode(&arg_str(args, 1)) else {
                return err_val("bad pq ek");
            };
            let Ok(key) = Key::<kem768::EncapsulationKey>::try_from(ek_bytes.as_slice()) else {
                return err_val("bad pq ek length");
            };
            let Ok(ek) = kem768::EncapsulationKey::new(&key) else {
                return err_val("invalid pq ek");
            };
            let eph = random_x25519();
            let eph_pk = PublicKey::from(&eph);
            let mut pk_arr = [0u8; 32];
            pk_arr.copy_from_slice(&x_pk_b);
            let x_ss = eph.diffie_hellman(&PublicKey::from(pk_arr));
            let (ct, pq_ss) = ek.encapsulate();
            ok_str(format!(
                "{}:{}:{}",
                hex_encode(eph_pk.as_bytes()),
                hex_encode(ct.as_slice()),
                hybrid_secret(x_ss.as_bytes(), &pq_ss, eph_pk.as_bytes(), &pk_arr, &ct)
            ))
        }),
    );
    env.register_fn(
        "sys_hybrid_kem_decaps",
        cb(|args| {
            let Some(x_sk_b) = hex_decode(&arg_str(args, 0)) else {
                return err_val("bad x sk");
            };
            let Some(seed_b) = hex_decode(&arg_str(args, 1)) else {
                return err_val("bad pq seed");
            };
            let Some(eph_b) = hex_decode(&arg_str(args, 2)) else {
                return err_val("bad eph pk");
            };
            let Some(ct_b) = hex_decode(&arg_str(args, 3)) else {
                return err_val("bad pq ct");
            };
            if x_sk_b.len() != 32 || seed_b.len() != 64 || eph_b.len() != 32 {
                return err_val("bad hybrid key sizes");
            }
            let mut sk = [0u8; 32];
            sk.copy_from_slice(&x_sk_b);
            let mut eph = [0u8; 32];
            eph.copy_from_slice(&eph_b);
            let mut seed = [0u8; 64];
            seed.copy_from_slice(&seed_b);
            let sk = StaticSecret::from(sk);
            let x_ss = sk.diffie_hellman(&PublicKey::from(eph));
            let x_pk = PublicKey::from(&sk);
            let dk = kem768::DecapsulationKey::from_seed(seed.into());
            let Ok(ct) = kem768::Ciphertext::try_from(ct_b.as_slice()) else {
                return err_val("bad ct");
            };
            let pq_ss = dk.decapsulate(&ct);
            ok_str(hybrid_secret(
                x_ss.as_bytes(),
                &pq_ss,
                &eph,
                x_pk.as_bytes(),
                &ct,
            ))
        }),
    );

    env.register_fn(
        "sys_mldsa65_keygen",
        cb(|_| {
            let sk = ml_dsa::SigningKey::<MlDsa65>::generate();
            let vk_hex = hex_encode(sk.verifying_key().to_bytes().as_slice());
            let mut g = store().lock().unwrap();
            let id = g.next;
            g.next += 1;
            g.mldsa.insert(id, sk);
            ok_str(format!("{id}:{vk_hex}"))
        }),
    );
    env.register_fn(
        "sys_mldsa65_sign",
        cb(|args| {
            let id = arg_int(args, 0);
            let msg = arg_str(args, 1).into_bytes();
            let g = store().lock().unwrap();
            let Some(sk) = g.mldsa.get(&id) else {
                return err_val("unknown mldsa key id");
            };
            ok_str(hex_encode(sk.sign(&msg).to_bytes().as_slice()))
        }),
    );
    env.register_fn(
        "sys_mldsa65_verify",
        cb(|args| {
            let Some(vk_b) = hex_decode(&arg_str(args, 0)) else {
                return Value::Bool(false);
            };
            let msg = arg_str(args, 1).into_bytes();
            let Some(sig_b) = hex_decode(&arg_str(args, 2)) else {
                return Value::Bool(false);
            };
            let Ok(vk_enc) = EncodedVerifyingKey::<MlDsa65>::try_from(vk_b.as_slice()) else {
                return Value::Bool(false);
            };
            let vk = VerifyingKey::<MlDsa65>::new(&vk_enc);
            let Ok(sig) = Signature::<MlDsa65>::try_from(sig_b.as_slice()) else {
                return Value::Bool(false);
            };
            Value::Bool(vk.verify(&msg, &sig).is_ok())
        }),
    );

    // Winternitz W=16 hash-based one-time signature (SPHINCS+-family primitive).
    env.register_fn(
        "sys_hbs_keygen",
        cb(|_| {
            let mut sk = [0u8; 32];
            if getrandom::fill(&mut sk).is_err() {
                return err_val("csprng: OS entropy unavailable");
            }
            let pk = hbs_public((0..HBS_CHAINS).map(|i| hbs_walk(hbs_start(&sk, i), 15)));
            ok_str(format!("{}:{}", hex_encode(&sk), hex_encode(&pk)))
        }),
    );
    env.register_fn(
        "sys_hbs_sign",
        cb(|args| {
            let sk = hex_decode(&arg_str(args, 0)).and_then(|b| <[u8; 32]>::try_from(b).ok());
            match sk {
                Some(sk) => ok_str(hex_encode(&hbs_sign(&sk, &arg_str(args, 1)))),
                None => err_val("hbs: secret key must be 64 hex digits"),
            }
        }),
    );
    env.register_fn(
        "sys_hbs_verify",
        cb(|args| {
            let (pk, sig) = (hex_decode(&arg_str(args, 0)), hex_decode(&arg_str(args, 2)));
            Value::Bool(match (pk, sig) {
                (Some(pk), Some(sig)) => hbs_verify(&pk, &arg_str(args, 1), &sig),
                _ => false,
            })
        }),
    );

    env.register_fn(
        "sys_kdf_sha3",
        cb(|args| {
            let ikm = arg_str(args, 0).into_bytes();
            let info = arg_str(args, 1).into_bytes();
            let n = arg_int(args, 2).clamp(1, 1024) as usize;
            ok_str(hex_encode(&kdf_sha3(&ikm, &info, n)))
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without the checksum, a signature could be walked on to any message with larger digits.
    #[test]
    fn one_time_signature_cannot_be_walked_on() {
        let sk = [7u8; 32];
        let pk = hbs_public((0..HBS_CHAINS).map(|i| hbs_walk(hbs_start(&sk, i), 15)));
        let sig = hbs_sign(&sk, "once");
        assert!(hbs_verify(&pk, "once", &sig));
        assert!(!hbs_verify(&pk, "twice", &sig));
        assert!(!hbs_verify(&pk, "once", &sig[..64 * 32]));
        let a = hbs_steps("once");
        for i in 0..200 {
            let b = hbs_steps(&format!("message {i}"));
            assert!(a.iter().zip(&b).any(|(a, b)| b < a), "message {i}");
        }
    }

    /// The start of a long output must not determine the rest of it.
    #[test]
    fn kdf_blocks_are_independent() {
        let out = kdf_sha3(b"ikm", b"info", 200);
        assert_eq!(out.len(), 200);
        assert_eq!(out[..64], kdf_sha3(b"ikm", b"info", 64)[..]);
        assert_ne!(out[64..128], Sha3_512::digest(&out[..64])[..]);
        assert_ne!(out[64..128], out[128..192]);
    }

    /// X25519 ignores the top bit of a public key; the hybrid secret must not.
    #[test]
    fn hybrid_secret_covers_the_message() {
        let base = hybrid_secret(b"x", b"q", &[1; 32], &[2; 32], b"ct");
        let mut eph = [1; 32];
        eph[31] ^= 0x80;
        assert_ne!(base, hybrid_secret(b"x", b"q", &eph, &[2; 32], b"ct"));
        assert_ne!(base, hybrid_secret(b"x", b"q", &[1; 32], &[3; 32], b"ct"));
        assert_ne!(base, hybrid_secret(b"x", b"q", &[1; 32], &[2; 32], b"cu"));
    }
}
