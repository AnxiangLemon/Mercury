use mercury_core::Context;
use mercury_crypto::{dispatch, list_ops, run_bytes, run_op};
use serde_json::{Value, json};
use std::collections::HashSet;

fn transform(id: &str, p: &Value, data: &[u8]) -> Vec<u8> {
    run_bytes(id, p, data)
        .unwrap_or_else(|e| panic!("{id}: {e}"))
        .0
}

fn form(method: &str, p: &Value) -> Result<Value, String> {
    let ctx = Context::new(Default::default());
    dispatch(method, &[Value::String(p.to_string())], &ctx)
}

#[test]
fn catalog_has_unique_ids_and_form_defaults() {
    let catalog = list_ops();
    let mut ids = HashSet::new();
    for op in &catalog {
        assert!(ids.insert(op["id"].as_str().unwrap()));
        assert!(matches!(op["output"].as_str(), Some("bytes" | "text")));
        let mut params = HashSet::new();
        for p in op["params"].as_array().unwrap() {
            assert!(params.insert(p["key"].as_str().unwrap()));
            if p["type"] == "select" {
                assert!(p["options"].as_array().unwrap().contains(&p["default"]));
            }
        }
    }
    assert_eq!(ids.len(), 21);
    for (id, p) in [
        ("unknown", json!({})),
        ("hash", json!({"hash":"crc"})),
        ("hash", json!({"key":"unused"})),
        ("hkdf", json!({"length":"0"})),
        ("pbkdf2", json!({"salt":"00","iterations":"10000001"})),
        ("hmac", json!({})),
        ("rc4", json!({"key":"zz"})),
        ("chacha20", json!({"key":"11","nonce":"00"})),
    ] {
        assert!(run_bytes(id, &p, b"x").is_err(), "{id}");
    }
}

#[test]
fn integer_options_accept_radix_prefixes_and_validate_separators() {
    let length = |value: &str| {
        run_bytes("hkdf", &json!({"length":value}), b"sample").map(|(bytes, _)| bytes.len())
    };
    for raw in [
        "8", "010", "0_10", "0o10", "0O10", "+0B1_000", "0b1000", " 0x_8 ",
    ] {
        assert_eq!(length(raw), Ok(8), "{raw}");
    }
    for raw in [
        "08",
        "0b_",
        "_8",
        "8_",
        "1__0",
        "0x+8",
        "-8",
        "0o8",
        "4294967296",
    ] {
        assert!(length(raw).unwrap_err().contains("length"), "{raw}");
    }
    assert_eq!(length("0xFF0"), Ok(4080));
    for raw in ["0", "0xff1"] {
        assert!(length(raw).unwrap_err().contains("1–4080"), "{raw}");
    }
}

#[test]
fn operator_base64_accepts_legacy_trailing_bits_in_data_and_parameters() {
    let expected = run_op("hash", &json!({}), "ff", "hex").unwrap();
    let salt = json!({"salt":"ff", "saltKind":"hex"});
    let salted = transform("hkdf", &salt, b"sample");
    for raw in ["/w==", "_w", "_x==", " /x\n"] {
        assert_eq!(run_op("hash", &json!({}), raw, "base64").unwrap(), expected);
        let salt = json!({"salt":raw, "saltKind":"base64"});
        assert_eq!(transform("hkdf", &salt, b"sample"), salted);
    }
    for bad in ["AB=CD", "A", "??"] {
        assert!(run_op("hash", &json!({}), bad, "base64").is_err());
    }
}

#[test]
fn form_format_errors_identify_the_field_and_reject_broken_padding() {
    let mut p = json!({
        "algorithm":"AES-128", "mode":"GCM", "key":"0123456789abcdef",
        "iv":"0123456789ab", "dataKind":"base64", "data":"/w=="
    });
    let expected = form("SymmetricEncrypt", &p).unwrap();
    p["data"] = json!("_w");
    assert_eq!(form("SymmetricEncrypt", &p).unwrap(), expected);
    for raw in ["/w=", "/w===", "/=w=", "%%%%"] {
        p["data"] = json!(raw);
        let err = form("SymmetricEncrypt", &p).unwrap_err();
        assert!(err.contains("输入") && err.contains("Base64"), "{err}");
    }
    p["data"] = expected["output"].clone();
    p["dataKind"] = json!("hex");
    p["tag"] = json!("!!");
    p["tagKind"] = json!("base64");
    let err = form("SymmetricDecrypt", &p).unwrap_err();
    assert!(err.contains("Tag") && err.contains("Base64"), "{err}");
    for (field, label) in [("key", "密钥"), ("iv", "Nonce"), ("aad", "AAD")] {
        let mut invalid = p.clone();
        invalid[field] = json!("??");
        invalid[format!("{field}Kind")] = json!("hex");
        let err = form("SymmetricEncrypt", &invalid).unwrap_err();
        assert!(err.contains(label) && err.contains("Hex"), "{err}");
    }
}

#[test]
fn form_defaults_preserve_utf8_whitespace_and_use_byte_lengths() {
    let msg = " \t普通文本 🌐\n ";
    let mut p = json!({
        "algorithm":" aes-128 ", "mode":" cbc ", "key":"  你好1234567890  ",
        "iv":"  示例  ", "data":msg
    });
    let sealed = form("SymmetricEncrypt", &p).unwrap();
    let explicit = json!({
        "algorithm":"AES-128", "mode":"CBC", "padding":"pkcs7",
        "keyKind":"hex", "key":hex::encode("你好1234567890"),
        "ivKind":"hex", "iv":hex::encode("示例") + &"00".repeat(10),
        "dataKind":"hex", "data":hex::encode(msg), "output":"hex"
    });
    assert_eq!(form("SymmetricEncrypt", &explicit).unwrap(), sealed);
    p["data"] = sealed["output"].clone();
    p["dataKind"] = json!("hex");
    p["output"] = json!("utf8");
    assert_eq!(form("SymmetricDecrypt", &p).unwrap()["output"], msg);
}

#[test]
fn block_cipher_vectors() {
    const KEY: &str = "2b7e151628aed2a6abf7158809cf4f3c";
    const IV: &str = "000102030405060708090a0b0c0d0e0f";
    const BLOCK: &str = "6bc1bee22e409f96e93d7e117393172a";
    for (algorithm, mode, key, iv, data, expected) in [
        (
            "AES-128",
            "ECB",
            KEY,
            "",
            BLOCK,
            "3ad77bb40d7a3660a89ecaf32466ef97",
        ),
        (
            "AES-128",
            "CBC",
            KEY,
            IV,
            BLOCK,
            "7649abac8119b246cee98e9b12e9197d",
        ),
        (
            "AES-128",
            "CFB",
            KEY,
            IV,
            BLOCK,
            "3b3fd92eb72dad20333449f8e83cfb4a",
        ),
        (
            "AES-128",
            "OFB",
            KEY,
            IV,
            BLOCK,
            "3b3fd92eb72dad20333449f8e83cfb4a",
        ),
        (
            "AES-128",
            "CTR",
            KEY,
            "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff",
            BLOCK,
            "874d6191b620e3261bef6864990db6ce",
        ),
        (
            "DES",
            "ECB",
            "133457799bbcdff1",
            "",
            "0123456789abcdef",
            "85e813540f0ab405",
        ),
        (
            "SM4",
            "ECB",
            "0123456789abcdeffedcba9876543210",
            "",
            "0123456789abcdeffedcba9876543210",
            "681edf34d206965e86b3e94f536e4246",
        ),
    ] {
        let mut p = json!({"algorithm":algorithm,"mode":mode,"padding":"none","key":key,"keyKind":"hex","iv":iv,"ivKind":"hex","data":data,"dataKind":"hex","output":"hex"});
        assert_eq!(
            form("SymmetricEncrypt", &p).unwrap(),
            json!({"output":expected})
        );
        p["data"] = json!(expected);
        assert_eq!(form("SymmetricDecrypt", &p).unwrap()["output"], data);
    }
}

#[test]
fn block_mode_round_trips_and_zero_padding() {
    for (algo, bytes, block) in [
        ("AES-128", 16, 16),
        ("AES-192", 24, 16),
        ("AES-256", 32, 16),
        ("SM4", 16, 16),
        ("DES", 8, 8),
        ("3DES", 24, 8),
        ("3DES", 16, 8),
    ] {
        for mode in ["ECB", "CBC", "CFB", "OFB", "CTR", "GCM"] {
            let iv = if mode == "GCM" { 12 } else { block };
            let mut p = json!({"algorithm":algo,"mode":mode,"key":"11".repeat(bytes),"iv":"02".repeat(iv),"aad":"0102"});
            let input = "Hello Mercury 对称加密 123".as_bytes();
            if mode == "GCM" && block == 8 {
                assert!(run_bytes("symmetric_encrypt", &p, input).is_err());
                continue;
            }
            let ct = transform("symmetric_encrypt", &p, input);
            assert_eq!(transform("symmetric_decrypt", &p, &ct), input);
            if matches!(mode, "ECB" | "CBC") {
                p["padding"] = json!("zero");
                let input = vec![0x13; block];
                let ct = transform("symmetric_encrypt", &p, &input);
                assert_eq!(ct.len(), block * 2);
                assert_eq!(transform("symmetric_decrypt", &p, &ct), input);
            }
        }
    }
}

#[test]
fn aes_gcm_combined_and_separate_tags() {
    let mut p = json!({
        "algorithm":"AES-128","mode":"GCM","key":"00".repeat(16),"keyKind":"hex",
        "iv":"00".repeat(12),"ivKind":"hex","data":"00".repeat(16),"dataKind":"hex","output":"hex"
    });
    let sealed = form("SymmetricEncrypt", &p).unwrap();
    assert_eq!(
        sealed,
        json!({"output":"0388dace60b6a392f328c2b971b2fe78","tag":"ab6e47d42cec13bdf53a67b21257bddf"})
    );
    p["data"] = json!(format!(
        "{}{}",
        sealed["output"].as_str().unwrap(),
        sealed["tag"].as_str().unwrap()
    ));
    assert_eq!(
        form("SymmetricDecrypt", &p).unwrap()["output"],
        "00".repeat(16)
    );
    p["data"] = sealed["output"].clone();
    p["tag"] = sealed["tag"].clone();
    assert_eq!(
        form("SymmetricDecrypt", &p).unwrap()["output"],
        "00".repeat(16)
    );
    p["aad"] = json!("wrong");
    assert!(form("SymmetricDecrypt", &p).is_err());
    p["aad"] = json!("");
    p["tag"] = json!("00".repeat(16));
    assert!(form("SymmetricDecrypt", &p).is_err());
}

#[test]
fn form_text_key_and_base64_output() {
    let mut p = json!({"algorithm":"AES-256","mode":"GCM","key":"short","keyKind":"text",
      "iv":"example","ivKind":"text","aad":"示例","aadKind":"text","data":"消息","dataKind":"text","output":"base64"});
    let sealed = form("SymmetricEncrypt", &p).unwrap();
    p["tag"] = sealed["tag"].clone();
    p["tagKind"] = json!("base64");
    p["data"] = sealed["output"].clone();
    p["dataKind"] = json!("base64");
    p["output"] = json!("utf8");
    assert_eq!(form("SymmetricDecrypt", &p).unwrap()["output"], "消息");
    for (key, bad) in [
        ("data", ""),
        ("mode", "bad"),
        ("algorithm", "RC4"),
        ("key", ""),
        ("padding", "bad"),
        ("iv", ""),
    ] {
        let mut copy = p.clone();
        copy[key] = json!(bad);
        assert!(form("SymmetricEncrypt", &copy).is_err(), "{key}");
    }
}

#[test]
fn digest_kdf_and_stream_vectors() {
    for (id, p, input, kind, expected) in [
        (
            "hash",
            json!({}),
            "YWJj",
            "base64",
            "66c7f0f462eeedd9d1f2d46bdc10e4e24167c4875cf2f7a2297da02b8f4ba8e0",
        ),
        (
            "hmac",
            json!({"key":"0b".repeat(20),"keyKind":"hex"}),
            "Hi There",
            "text",
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
        ),
        (
            "hkdf",
            json!({"salt":"000102030405060708090a0b0c","info":"f0f1f2f3f4f5f6f7f8f9","infoKind":"hex","length":"42"}),
            &"0b".repeat(22),
            "hex",
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865",
        ),
        (
            "pbkdf2",
            json!({"hash":"sha1","salt":"salt","saltKind":"text","iterations":"2","length":"20"}),
            "password",
            "text",
            "ea6c014dc72d6f8ccd1ed92ace1d41f0d8de8957",
        ),
        (
            "rc4",
            json!({"key":"Key","keyKind":"text"}),
            "Plaintext",
            "text",
            "bbf316e8d940af0ad3",
        ),
        (
            "chacha20",
            json!({"key":"00".repeat(32),"nonce":"00".repeat(12)}),
            &"00".repeat(16),
            "hex",
            "76b8e0ada0f13d90405d6ae55386bd28",
        ),
    ] {
        let result = run_op(id, &p, input, kind).unwrap();
        assert_eq!(result["hex"], expected, "{id}");
        assert_eq!(result["kind"], "bytes");
        assert_eq!(result["size"], expected.len() / 2);
    }
}

#[test]
fn chacha_round_trips_and_checks_aad() {
    for len in [12, 24] {
        let mut p = json!({"key":"11".repeat(32),"nonce":"22".repeat(len),"counter":"1"});
        let data = b"mercury xchacha";
        let ct = transform("chacha20", &p, data);
        assert_eq!(transform("chacha20", &p, &ct), data);
        p.as_object_mut().unwrap().remove("counter");
        let ct = transform("chacha20poly1305_encrypt", &p, data);
        assert_eq!(transform("chacha20poly1305_decrypt", &p, &ct), data);
        p["aad"] = json!("00");
        assert!(run_bytes("chacha20poly1305_decrypt", &p, &ct).is_err());
    }
}

fn pair(name: &str) -> (String, String, String) {
    let result = run_op("keypair", &json!({"type":name}), "", "text").unwrap();
    assert_eq!(result["kind"], "text");
    let pair = result["text"].as_str().unwrap().to_owned();
    let blocks = pem::parse_many(pair.as_bytes()).unwrap();
    assert_eq!(blocks.len(), 2);
    (pem::encode(&blocks[0]), pem::encode(&blocks[1]), pair)
}

#[test]
fn sign_verify_and_reject_different_messages() {
    for name in ["ECDSA-P256", "ECDSA-P384", "Ed25519"] {
        let (private, public, both) = pair(name);
        let description = run_op("x509_parse", &json!({}), &both, "text").unwrap();
        assert!(description["text"].as_str().unwrap().starts_with("私钥"));
        let sig = transform("sign", &json!({"key":private}), b"hello");
        let verify = json!({"key":public,"signature":hex::encode(sig)});
        assert_eq!(
            transform("verify", &verify, b"hello"),
            "验签通过".as_bytes()
        );
        assert!(run_bytes("verify", &verify, b"changed").is_err());
    }
}

#[test]
fn rsa_signatures_and_segmented_decryption() {
    let (private, public, _) = pair("RSA-2048");
    for padding in ["pkcs1v15", "pss"] {
        let sig = transform("sign", &json!({"key":private,"padding":padding}), b"hello");
        let verify = json!({"key":public,"padding":padding,"signature":hex::encode(sig)});
        assert_eq!(
            transform("verify", &verify, b"hello"),
            "验签通过".as_bytes()
        );
        assert!(run_bytes("verify", &verify, b"changed").is_err());
    }
    for padding in ["pkcs1v15", "oaep"] {
        let ct = transform(
            "rsa_encrypt",
            &json!({"key":public,"padding":padding}),
            b"message",
        );
        let p = json!({"key":private,"padding":padding});
        assert_eq!(
            transform("rsa_decrypt", &p, &ct.repeat(2)),
            b"messagemessage"
        );
        assert!(run_bytes("rsa_decrypt", &p, &ct[1..]).is_err());
    }
}

#[test]
fn sm2_ciphertext_orders_and_signature_encodings() {
    let (private, public, all) = pair("SM2");
    let raw = |prefix: &str| {
        all.lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap()
    };
    let raw_private = raw("私钥 Hex: ");
    let raw_public = raw("公钥 Hex: ");
    assert!(raw_public.starts_with("04"));
    for order in ["C1C3C2", "C1C2C3", "ASN1"] {
        let ct = transform(
            "sm2_encrypt",
            &json!({"key":raw_public,"order":order}),
            b"message",
        );
        assert_eq!(
            transform("sm2_decrypt", &json!({"key":private,"order":order}), &ct),
            b"message"
        );
        if order != "ASN1" {
            assert_eq!(
                transform(
                    "sm2_decrypt",
                    &json!({"key":raw_private,"order":order}),
                    &ct[1..]
                ),
                b"message"
            );
        }
    }
    for format in ["asn1", "raw"] {
        let sig = transform(
            "sm2_sign",
            &json!({"key":raw_private,"format":format}),
            b"message",
        );
        let verify = json!({"key":public,"signature":hex::encode(sig),"format":format});
        assert_eq!(
            transform("sm2_verify", &verify, b"message"),
            "验签通过".as_bytes()
        );
        assert!(run_bytes("sm2_verify", &verify, b"changed").is_err());
    }
}

#[test]
fn asn1_bounds_and_offsets() {
    let result = run_op("asn1_decode", &json!({}), "300602010502012a", "text").unwrap();
    assert!(
        result["text"]
            .as_str()
            .unwrap()
            .contains("5:   INTEGER (1) 42")
    );
    let mut nested = vec![5, 0];
    for _ in 0..34 {
        nested = [vec![0x30, nested.len() as u8], nested].concat();
    }
    assert!(run_bytes("asn1_decode", &json!({}), &nested).is_err());
    assert!(run_op("asn1_decode", &json!({}), "3005020100", "hex").is_err());
    assert!(run_op("x509_parse", &json!({}), "bad input", "text").is_err());
}

#[test]
fn inspect_x509_and_csr_and_verify_external_signature() {
    // Disposable P-256 test fixtures and signature created with .NET CertificateRequest.
    let cert = include_str!("certificate.pem");
    let csr = include_str!("request.pem");
    let result = run_op("x509_parse", &json!({}), cert, "text").unwrap();
    let text = result["text"].as_str().unwrap();
    for expected in [
        "X.509",
        "mercury.test",
        "127.0.0.1",
        "EC P-256",
        "SPKI Pin: sha256/g7UAUgPm59eWKwhMSSrCOfs76zqH3qEi2spPxeOYgaY=",
        "SHA-256 指纹: ADF55FE038B4BD4D9C115759086CCE43A433DD7204635E4485F4D71052B15894",
    ] {
        assert!(text.contains(expected), "{expected}");
    }
    let result = run_op("x509_parse", &json!({}), csr, "text").unwrap();
    assert!(result["text"].as_str().unwrap().contains("证书签名请求"));
    let verify = json!({"key":cert,"signatureKind":"base64","signature":"MEYCIQDm9RKAmpH7gjUHUs7Y0NHGkTmS8RrXTVcBUHt5zhdrUgIhALI/ra2di80kRg8zKhZTT7PyHE3q+H4peoDBwr2JMwEJ"});
    assert_eq!(
        transform("verify", &verify, b"mercury"),
        "验签通过".as_bytes()
    );
}

#[test]
fn sha_family_and_sm3_kdfs_with_form_defaults() {
    for (name, size) in [
        ("md5", 16),
        ("sha1", 20),
        ("sha256", 32),
        ("sha384", 48),
        ("sha512", 64),
        ("sm3", 32),
    ] {
        let input = b"mercury";
        assert_eq!(transform("hash", &json!({"hash":name}), input).len(), size);
        assert_eq!(
            transform("hmac", &json!({"hash":name,"key":"example"}), input).len(),
            size
        );
        assert_eq!(transform("hkdf", &json!({"hash":name}), input).len(), 32);
        assert_eq!(
            transform(
                "pbkdf2",
                &json!({"hash":name,"iterations":"1","salt":"00"}),
                input
            )
            .len(),
            32
        );
    }
}

#[test]
fn alternate_der_and_raw_key_inputs() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let (private, public, _) = pair("ECDSA-P384");
    let private = hex::encode(pem::parse(&private).unwrap().contents());
    let public = STANDARD.encode(pem::parse(&public).unwrap().contents());
    for hash in ["md5", "sha1", "sha256", "sha384", "sha512"] {
        let sig = transform("sign", &json!({"key":private,"hash":hash}), b"example");
        let verify = json!({"key":public,"hash":hash,"signature":hex::encode(sig)});
        assert_eq!(
            transform("verify", &verify, b"example"),
            "验签通过".as_bytes()
        );
    }
    let (_, _, all) = pair("Ed25519");
    let raw = |prefix: &str| {
        all.lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap()
    };
    let sig = transform("sign", &json!({"key":raw("私钥种子 Hex: ")}), b"example");
    let verify = json!({"key":raw("公钥 Hex: "),"signature":hex::encode(sig)});
    assert_eq!(
        transform("verify", &verify, b"example"),
        "验签通过".as_bytes()
    );
}

#[test]
fn reject_incorrect_lengths_and_non_utf8() {
    let defaults = json!({"algorithm":"AES-128","mode":"CBC","padding":"none","key":"00".repeat(16),"iv":"01".repeat(16)});
    for (name, bad) in [
        ("key", "00"),
        ("iv", "11"),
        ("keyKind", "unknown"),
        ("padding", "bad"),
        ("key", "0x"),
    ] {
        let mut p = defaults.clone();
        p[name] = json!(bad);
        assert!(run_bytes("symmetric_encrypt", &p, &[0; 16]).is_err());
    }
    assert!(run_bytes("symmetric_encrypt", &defaults, b"short").is_err());
    let data = transform("symmetric_encrypt", &defaults, &[0xff; 16]);
    let mut p = defaults;
    p["data"] = json!(hex::encode(data));
    p["keyKind"] = json!("hex");
    p["ivKind"] = json!("hex");
    p["dataKind"] = json!("hex");
    p["output"] = json!("utf8");
    assert!(form("SymmetricDecrypt", &p).is_err());
}

#[test]
fn rsa_4096_pkcs1_der_interop() {
    use rsa::{
        pkcs1::{EncodeRsaPrivateKey, EncodeRsaPublicKey},
        pkcs8::{DecodePrivateKey, DecodePublicKey},
    };
    let (private, public, _) = pair("RSA-4096");
    let private = rsa::PrivateKey::from_pkcs8_pem(&private)
        .unwrap()
        .to_pkcs1_der()
        .unwrap();
    let public = rsa::PublicKey::from_public_key_pem(&public)
        .unwrap()
        .to_pkcs1_der()
        .unwrap();
    let params = json!({"padding":"oaep","hash":"sha512","key":hex::encode(public.as_bytes())});
    let ct = transform("rsa_encrypt", &params, b"mercury");
    assert_eq!(ct.len(), 512);
    let params = json!({"padding":"oaep","hash":"sha512","key":hex::encode(private.as_bytes())});
    assert_eq!(transform("rsa_decrypt", &params, &ct), b"mercury");
}
