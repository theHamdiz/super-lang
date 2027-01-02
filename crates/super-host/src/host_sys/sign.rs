//! `std.sec.sign`: signatures with ECDSA, RSA and Ed25519, from aws-lc.
//!
//! Private keys are PKCS#8, public ones `SubjectPublicKeyInfo`, both DER, which is what PEM files
//! hold. `std.sec.sign` names the algorithms.

use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::KeySize;
use aws_lc_rs::signature::{
    self as sig, EcdsaKeyPair, EcdsaSigningAlgorithm, Ed25519KeyPair, KeyPair, RsaEncoding,
    RsaKeyPair, UnparsedPublicKey, VerificationAlgorithm,
};
use super_runtime::{HostEnv, Value};

use super::mem::answer;
use super::{arg_int, arg_str, cb, payload_ref};

/// How a signature is made.
enum Signer {
    Ecdsa(&'static EcdsaSigningAlgorithm),
    Rsa(&'static dyn RsaEncoding),
    Ed25519,
}

/// An algorithm by its name in JSON Web Tokens. With `/der` at the end, an ECDSA signature is the
/// ASN.1 of certificates and passkeys instead of two numbers.
fn algorithm(name: &str) -> Result<(Signer, &'static dyn VerificationAlgorithm), String> {
    Ok(match name {
        "ES256" => (
            Signer::Ecdsa(&sig::ECDSA_P256_SHA256_FIXED_SIGNING),
            &sig::ECDSA_P256_SHA256_FIXED,
        ),
        "ES384" => (
            Signer::Ecdsa(&sig::ECDSA_P384_SHA384_FIXED_SIGNING),
            &sig::ECDSA_P384_SHA384_FIXED,
        ),
        "ES256/der" => (
            Signer::Ecdsa(&sig::ECDSA_P256_SHA256_ASN1_SIGNING),
            &sig::ECDSA_P256_SHA256_ASN1,
        ),
        "ES384/der" => (
            Signer::Ecdsa(&sig::ECDSA_P384_SHA384_ASN1_SIGNING),
            &sig::ECDSA_P384_SHA384_ASN1,
        ),
        "RS256" => (
            Signer::Rsa(&sig::RSA_PKCS1_SHA256),
            &sig::RSA_PKCS1_2048_8192_SHA256,
        ),
        "RS384" => (
            Signer::Rsa(&sig::RSA_PKCS1_SHA384),
            &sig::RSA_PKCS1_2048_8192_SHA384,
        ),
        "RS512" => (
            Signer::Rsa(&sig::RSA_PKCS1_SHA512),
            &sig::RSA_PKCS1_2048_8192_SHA512,
        ),
        "PS256" => (
            Signer::Rsa(&sig::RSA_PSS_SHA256),
            &sig::RSA_PSS_2048_8192_SHA256,
        ),
        "EdDSA" => (Signer::Ed25519, &sig::ED25519),
        other => return Err(format!("sign: there is no algorithm `{other}`")),
    })
}

const BAD_KEY: &str = "sign: this is no private key for the algorithm";

/// A new private key.
fn generate(name: &str) -> Result<Vec<u8>, String> {
    let failed = |_| "sign: the system gave no random numbers".to_owned();
    let rng = SystemRandom::new();
    Ok(match algorithm(name)?.0 {
        Signer::Ecdsa(alg) => EcdsaKeyPair::generate_pkcs8(alg, &rng)
            .map_err(failed)?
            .as_ref()
            .to_vec(),
        Signer::Ed25519 => Ed25519KeyPair::generate_pkcs8v1(&rng)
            .map_err(failed)?
            .as_ref()
            .to_vec(),
        Signer::Rsa(_) => {
            use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
            let key = RsaKeyPair::generate(KeySize::Rsa3072).map_err(failed)?;
            let der: Pkcs8V1Der<'_> = key.as_der().map_err(failed)?;
            der.as_ref().to_vec()
        }
    })
}

/// The public key of the private key `der`.
fn public(name: &str, der: &[u8]) -> Result<Vec<u8>, String> {
    use aws_lc_rs::encoding::PublicKeyX509Der;
    fn of<K: AsDer<PublicKeyX509Der<'static>>>(key: &K) -> Result<Vec<u8>, String> {
        let der = key.as_der().map_err(|_| BAD_KEY.to_owned())?;
        Ok(der.as_ref().to_vec())
    }
    match algorithm(name)?.0 {
        Signer::Ecdsa(alg) => of(EcdsaKeyPair::from_pkcs8(alg, der)
            .map_err(|_| BAD_KEY)?
            .public_key()),
        Signer::Rsa(_) => of(RsaKeyPair::from_pkcs8(der)
            .map_err(|_| BAD_KEY)?
            .public_key()),
        Signer::Ed25519 => of(Ed25519KeyPair::from_pkcs8(der)
            .map_err(|_| BAD_KEY)?
            .public_key()),
    }
}

fn sign(name: &str, der: &[u8], message: &[u8]) -> Result<Vec<u8>, String> {
    let rng = SystemRandom::new();
    let failed = |_| "sign: the key cannot sign".to_owned();
    Ok(match algorithm(name)?.0 {
        Signer::Ecdsa(alg) => EcdsaKeyPair::from_pkcs8(alg, der)
            .map_err(|_| BAD_KEY)?
            .sign(&rng, message)
            .map_err(failed)?
            .as_ref()
            .to_vec(),
        Signer::Rsa(encoding) => {
            let key = RsaKeyPair::from_pkcs8(der).map_err(|_| BAD_KEY)?;
            let mut out = vec![0; key.public_modulus_len()];
            key.sign(encoding, &rng, message, &mut out)
                .map_err(failed)?;
            out
        }
        Signer::Ed25519 => Ed25519KeyPair::from_pkcs8(der)
            .map_err(|_| BAD_KEY)?
            .sign(message)
            .as_ref()
            .to_vec(),
    })
}

/// Argon2id (RFC 9106) of any password and salt. `argon2` checks the parameters.
fn argon2id(args: &[Value]) -> Result<Vec<u8>, String> {
    use argon2::{Algorithm, Argon2, Params, Version};
    let cost = |i| u32::try_from(arg_int(args, i)).map_err(|_| "argon2: a cost is out of range");
    let len = usize::try_from(arg_int(args, 5)).map_err(|_| "argon2: a length is out of range")?;
    if len > 1 << 20 {
        return Err("argon2: a hash of more than 1 MiB".into());
    }
    let why = |why| format!("argon2: {why}");
    let params = Params::new(cost(2)?, cost(3)?, cost(4)?, Some(len)).map_err(why)?;
    let mut out = vec![0; len];
    let (password, salt) = (payload_ref(args.first()), payload_ref(args.get(1)));
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(&password, &salt, &mut out)
        .map_err(why)?;
    Ok(out)
}

pub(super) fn register(env: &mut HostEnv) {
    // sys_sign_new(algorithm) -> private key
    env.register_fn(
        "sys_sign_new",
        cb(|a| answer(generate(&arg_str(a, 0)).map(Value::from))),
    );
    // sys_sign_public(algorithm, private key) -> public key
    env.register_fn(
        "sys_sign_public",
        cb(|a| answer(public(&arg_str(a, 0), &payload_ref(a.get(1))).map(Value::from))),
    );
    // sys_sign(algorithm, private key, message) -> signature
    env.register_fn(
        "sys_sign",
        cb(|a| {
            let (key, message) = (payload_ref(a.get(1)), payload_ref(a.get(2)));
            answer(sign(&arg_str(a, 0), &key, &message).map(Value::from))
        }),
    );
    // sys_sign_ok(algorithm, public key, message, signature) -> bool
    env.register_fn(
        "sys_sign_ok",
        cb(|a| {
            let [key, message, signature] = [1, 2, 3].map(|i| payload_ref(a.get(i)));
            answer(algorithm(&arg_str(a, 0)).map(|(_, verifier)| {
                let key = UnparsedPublicKey::new(verifier, key);
                Value::Bool(key.verify(&message, &signature).is_ok())
            }))
        }),
    );
    // sys_argon2id(password, salt, memory in KiB, passes, lanes, length) -> hash
    env.register_fn("sys_argon2id", cb(|a| answer(argon2id(a).map(Value::from))));
}
