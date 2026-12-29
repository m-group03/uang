//! Vektor resmi NIST ACVP dan uji banding antar implementasi.

use libcrux_ml_dsa::ml_dsa_65 as cry;
use proptest::prelude::*;
use serde_json::Value;
use uang_crypto::{hex, mldsa, slhdsa, MasterSeed, SigAlg, TX_CONTEXT};

fn load(json: &str) -> Vec<Value> {
    serde_json::from_str(json).unwrap()
}
fn bytes(v: &Value, k: &str) -> Vec<u8> {
    hex::decode(v[k].as_str().unwrap()).unwrap()
}
fn arr<const N: usize>(v: &Value, k: &str) -> [u8; N] {
    bytes(v, k).try_into().unwrap()
}

fn verify_rustcrypto(pk: &[u8], m: &[u8], sig: &[u8], ctx: &[u8]) -> bool {
    let vk = ml_dsa::VerifyingKey::<ml_dsa::MlDsa65>::decode(pk.try_into().unwrap());
    ml_dsa::Signature::<ml_dsa::MlDsa65>::decode(sig.try_into().unwrap())
        .is_some_and(|s| vk.verify_with_context(m, ctx, &s))
}
fn verify_libcrux(pk: &[u8], m: &[u8], sig: &[u8], ctx: &[u8]) -> bool {
    let pk = cry::MLDSA65VerificationKey::new(pk.try_into().unwrap());
    let sig = cry::MLDSA65Signature::new(sig.try_into().unwrap());
    cry::verify(&pk, m, ctx, &sig).is_ok()
}
/// Hasil UANG, setelah memastikan ketiga implementasi sepakat.
fn verify_all(pk: &[u8], m: &[u8], sig: &[u8], ctx: &[u8]) -> bool {
    let a = mldsa::verify(pk, m, sig, ctx);
    assert_eq!(a, verify_rustcrypto(pk, m, sig, ctx), "beda dengan RustCrypto");
    assert_eq!(a, verify_libcrux(pk, m, sig, ctx), "beda dengan libcrux");
    a
}

#[test]
fn nist_mldsa65_keygen() {
    let v = load(include_str!("vectors/mldsa65_keygen.json"));
    assert_eq!(v.len(), 25);
    for t in v {
        assert_eq!(mldsa::public_key(&arr(&t, "seed")), bytes(&t, "pk"), "tcId {}", t["tcId"]);
    }
}

#[test]
fn nist_mldsa65_siggen() {
    use fips204::traits::{KeyGen, Signer};
    let v = load(include_str!("vectors/mldsa65_siggen.json"));
    assert_eq!(v.len(), 15);
    for t in v {
        let (_, sk) = fips204::ml_dsa_65::KG::keygen_from_seed(&arr(&t, "seed"));
        let sig = sk.try_sign_with_seed(&[0; 32], &bytes(&t, "message"), &bytes(&t, "context")).unwrap();
        assert_eq!(sig.to_vec(), bytes(&t, "signature"), "tcId {}", t["tcId"]);
    }
}

#[test]
fn nist_mldsa65_sigver_tiga_implementasi() {
    let v = load(include_str!("vectors/mldsa65_sigver.json"));
    assert_eq!(v.len(), 15);
    for t in v {
        let got = verify_all(&bytes(&t, "pk"), &bytes(&t, "message"), &bytes(&t, "signature"), &bytes(&t, "context"));
        assert_eq!(got, t["testPassed"].as_bool().unwrap(), "tcId {} {}", t["tcId"], t["reason"]);
    }
}

#[test]
fn nist_slhdsa_shake128s_keygen() {
    use fips205::traits::{KeyGen, SerDes};
    let v = load(include_str!("vectors/slhdsa_shake128s_keygen.json"));
    assert_eq!(v.len(), 10);
    for t in v {
        let (pk, _) = fips205::slh_dsa_shake_128s::KG::keygen_from_seed::<16>(
            &arr(&t, "skSeed"), &arr(&t, "skPrf"), &arr(&t, "pkSeed"),
        );
        assert_eq!(pk.into_bytes().to_vec(), bytes(&t, "pk"), "tcId {}", t["tcId"]);
    }
}

#[test]
fn nist_slhdsa_shake128s_sigver() {
    let v = load(include_str!("vectors/slhdsa_shake128s_sigver.json"));
    assert_eq!(v.len(), 28);
    for t in v {
        let got = slhdsa::verify(&bytes(&t, "pk"), &bytes(&t, "message"), &bytes(&t, "signature"), &bytes(&t, "context"));
        assert_eq!(got, t["testPassed"].as_bool().unwrap(), "tcId {} {}", t["tcId"], t["reason"]);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// Perbedaan putusan antar implementasi berarti potensi pecahnya konsensus.
    #[test]
    fn mldsa_putusan_sama_pada_tanda_tangan_yang_diubah(
        seed: [u8; 32], msg: [u8; 32], at in 0usize..3309, bit in 0u8..8, tail in any::<bool>(),
    ) {
        let k = MasterSeed::from_bytes(seed).derive(SigAlg::MlDsa65, 0, 0);
        let good = k.sign(&msg).unwrap();
        prop_assert!(verify_all(k.public_key(), &msg, &good, TX_CONTEXT));
        let mut bad = good.clone();
        // 61 byte terakhir adalah "hint", bagian yang paling rawan salah dibaca.
        let at = if tail { 3309 - 61 + at % 61 } else { at };
        bad[at] ^= 1 << bit;
        prop_assert!(!verify_all(k.public_key(), &msg, &bad, TX_CONTEXT));
    }

    #[test]
    fn mldsa_putusan_sama_pada_masukan_acak(
        pk in prop::collection::vec(any::<u8>(), 1952), sig in prop::collection::vec(any::<u8>(), 3309),
    ) {
        prop_assert!(!verify_all(&pk, b"m", &sig, TX_CONTEXT));
    }

    #[test]
    fn panjang_sembarang_tidak_panik(a in prop::collection::vec(any::<u8>(), 0..4000), b in prop::collection::vec(any::<u8>(), 0..8000)) {
        for alg in SigAlg::ALL {
            prop_assert!(!alg.verify(&a, b"m", &b, TX_CONTEXT));
        }
    }
}

#[test]
fn nist_mlkem768() {
    use fips203::ml_kem_768::{CipherText, DecapsKey, EncapsKey, KG};
    use fips203::traits::{Decaps, Encaps, KeyGen, SerDes};
    let v: Value = serde_json::from_str(include_str!("vectors/mlkem768.json")).unwrap();
    let group = |k: &str| v[k].as_array().unwrap().clone();
    assert_eq!(["keygen", "encaps", "decaps", "dk_check", "ek_check"].map(|k| group(k).len()), [25, 25, 10, 10, 10]);
    for t in group("keygen") {
        let (ek, dk) = KG::keygen_from_seed(arr(&t, "d"), arr(&t, "z"));
        assert_eq!((ek.into_bytes().to_vec(), dk.into_bytes().to_vec()), (bytes(&t, "ek"), bytes(&t, "dk")));
    }
    for t in group("encaps") {
        let (k, c) = EncapsKey::try_from_bytes(arr(&t, "ek")).unwrap().encaps_from_seed(&arr(&t, "m"));
        assert_eq!((k.into_bytes().to_vec(), c.into_bytes().to_vec()), (bytes(&t, "k"), bytes(&t, "c")));
    }
    // Termasuk ciphertext yang diubah: hasilnya harus rahasia semu yang ditentukan standar.
    for t in group("decaps") {
        let c = CipherText::try_from_bytes(arr(&t, "c")).unwrap();
        let k = DecapsKey::try_from_bytes(arr(&t, "dk")).unwrap().try_decaps(&c).unwrap();
        assert_eq!(k.into_bytes().to_vec(), bytes(&t, "k"), "tcId {}", t["tcId"]);
    }
    for t in group("ek_check") {
        let ok = <[u8; 1184]>::try_from(bytes(&t, "ek")).is_ok_and(|b| EncapsKey::try_from_bytes(b).is_ok());
        assert_eq!(ok, t["testPassed"].as_bool().unwrap(), "tcId {}", t["tcId"]);
    }
    for t in group("dk_check") {
        let ok = <[u8; 2400]>::try_from(bytes(&t, "dk")).is_ok_and(|b| DecapsKey::try_from_bytes(b).is_ok());
        assert_eq!(ok, t["testPassed"].as_bool().unwrap(), "tcId {}", t["tcId"]);
    }
}
