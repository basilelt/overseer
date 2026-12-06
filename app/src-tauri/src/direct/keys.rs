use russh::keys::ssh_key::private::RsaKeypair;
use russh::keys::ssh_key::public::KeyData;
use russh::keys::ssh_key::{Algorithm, EcdsaCurve, LineEnding};
use russh::keys::{HashAlg, PrivateKey, PublicKey};
use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PreviousKey {
    pub public_key: String,
    pub fingerprint: String,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceKey {
    pub public_key: String,
    pub fingerprint: String,
    pub install_command: String,
    pub kind: String,
    pub weak: bool,
    pub previous: Option<PreviousKey>,
}

pub fn generate(kind: &str, comment: &str) -> Result<PrivateKey, String> {
    let mut rng = rand::rng();
    let mut key = match kind {
        "rsa-3072" | "rsa-4096" => {
            let bits = if kind == "rsa-3072" { 3072 } else { 4096 };
            let pair = RsaKeypair::random(&mut rng, bits)
                .map_err(|e| format!("cannot generate the device key: {e}"))?;
            PrivateKey::from(pair)
        }
        "ecdsa-p384" => PrivateKey::random(
            &mut rng,
            Algorithm::Ecdsa {
                curve: EcdsaCurve::NistP384,
            },
        )
        .map_err(|e| format!("cannot generate the device key: {e}"))?,
        "ed25519" => PrivateKey::random(&mut rng, Algorithm::Ed25519)
            .map_err(|e| format!("cannot generate the device key: {e}"))?,
        _ => return Err(format!("unknown key type: {kind}")),
    };
    key.set_comment(comment);
    Ok(key)
}

pub fn kind_of(key: &PublicKey) -> String {
    match key.key_data() {
        KeyData::Rsa(r) => format!(
            "rsa-{}",
            r.n().as_positive_bytes().map_or(0, |b| b.len() * 8)
        ),
        KeyData::Ecdsa(e) => match e.curve() {
            EcdsaCurve::NistP256 => "ecdsa-p256",
            EcdsaCurve::NistP384 => "ecdsa-p384",
            EcdsaCurve::NistP521 => "ecdsa-p521",
        }
        .to_string(),
        KeyData::Ed25519(_) => "ed25519".to_string(),
        _ => key.algorithm().to_string(),
    }
}

pub fn is_weak(kind: &str) -> bool {
    match kind.strip_prefix("rsa-").map(str::parse::<usize>) {
        Some(Ok(bits)) => bits < 3072,
        Some(Err(_)) => true,
        None => kind == "ed25519" || kind == "ecdsa-p256",
    }
}

pub fn to_pem(key: &PrivateKey) -> Result<String, String> {
    key.to_openssh(LineEnding::LF)
        .map(|s| s.to_string())
        .map_err(|e| format!("cannot encode the device key: {e}"))
}

pub fn from_pem(pem: &str) -> Result<PrivateKey, String> {
    PrivateKey::from_openssh(pem).map_err(|e| format!("cannot read the device key: {e}"))
}

pub fn public_line(key: &PublicKey) -> String {
    key.to_openssh().unwrap_or_default()
}

pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

pub fn install_command(public_line: &str) -> String {
    let quoted = public_line.replace('\'', "");
    format!(
        "mkdir -p ~/.ssh && chmod 700 ~/.ssh && touch ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys && (grep -qxF '{quoted}' ~/.ssh/authorized_keys || echo '{quoted}' >> ~/.ssh/authorized_keys)"
    )
}

pub fn describe(key: &PrivateKey, previous: Option<&PrivateKey>) -> DeviceKey {
    let line = public_line(key.public_key());
    let kind = kind_of(key.public_key());
    DeviceKey {
        install_command: install_command(&line),
        fingerprint: fingerprint(key.public_key()),
        public_key: line,
        weak: is_weak(&kind),
        kind,
        previous: previous.map(|p| PreviousKey {
            public_key: public_line(p.public_key()),
            fingerprint: fingerprint(p.public_key()),
            kind: kind_of(p.public_key()),
        }),
    }
}

pub fn comment() -> String {
    let os = if cfg!(target_os = "android") {
        "android"
    } else if cfg!(target_os = "ios") {
        "ios"
    } else {
        std::env::consts::OS
    };
    format!("overseer-{os}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [&str; 4] = ["rsa-3072", "rsa-4096", "ecdsa-p384", "ed25519"];

    #[test]
    fn generates_distinct_ed25519_keys_that_round_trip() {
        let a = generate("ed25519", "overseer-test").unwrap();
        let b = generate("ed25519", "overseer-test").unwrap();
        assert_ne!(a.public_key(), b.public_key());
        assert_eq!(a.algorithm(), russh::keys::Algorithm::Ed25519);
        let pem = to_pem(&a).unwrap();
        assert!(
            pem.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----"),
            "{pem}"
        );
        let back = from_pem(&pem).unwrap();
        assert_eq!(back.public_key(), a.public_key());
        assert_eq!(back.comment().as_bytes(), b"overseer-test");
        assert!(from_pem("not a key").is_err());
    }

    #[test]
    fn describes_the_public_half_for_authorized_keys() {
        let k = generate("ed25519", "overseer-android").unwrap();
        let d = describe(&k, None);
        assert!(
            d.public_key.starts_with("ssh-ed25519 AAAA")
                && d.public_key.ends_with(" overseer-android"),
            "{}",
            d.public_key
        );
        assert!(d.fingerprint.starts_with("SHA256:"), "{}", d.fingerprint);
        assert_eq!(
            PublicKey::from_openssh(&d.public_key).unwrap(),
            *k.public_key()
        );
        assert!(d.install_command.contains(&format!("'{}'", d.public_key)));
        assert!(d.install_command.contains(">> ~/.ssh/authorized_keys"));
        assert!(d.install_command.contains("grep -qxF"));
        assert!(!pem_leaks(&d));
    }

    fn pem_leaks(d: &DeviceKey) -> bool {
        d.public_key.contains("PRIVATE") || d.install_command.contains("PRIVATE")
    }

    #[test]
    fn install_command_cannot_be_broken_by_quotes() {
        let c = install_command("ssh-ed25519 AAAA x'; rm -rf ~; echo '");
        assert_eq!(c.matches('\'').count(), 4, "{c}");
    }

    #[test]
    fn every_kind_round_trips_through_pem_with_its_kind_and_weakness() {
        let cases = [
            ("rsa-3072", "ssh-rsa", false),
            ("rsa-4096", "ssh-rsa", false),
            ("ecdsa-p384", "ecdsa-sha2-nistp384", false),
            ("ed25519", "ssh-ed25519", true),
        ];
        for (kind, prefix, weak) in cases {
            let k = generate(kind, "overseer-test").unwrap();
            let back = from_pem(&to_pem(&k).unwrap()).unwrap();
            assert_eq!(back.public_key(), k.public_key(), "{kind}");
            assert_eq!(back.comment().as_bytes(), b"overseer-test");
            let d = describe(&back, None);
            assert_eq!(d.kind, kind);
            assert_eq!(d.weak, weak, "{kind}");
            assert!(d.public_key.starts_with(prefix), "{}", d.public_key);
            assert_eq!(d.previous, None);
        }
        assert!(KINDS.iter().all(|k| generate(k, "x").is_ok()));
    }

    #[test]
    fn weakness_follows_the_advisory() {
        for k in ["ed25519", "ecdsa-p256", "rsa-2048", "rsa-1024", "rsa-x"] {
            assert!(is_weak(k), "{k}");
        }
        for k in ["rsa-3072", "rsa-4096", "ecdsa-p384", "ecdsa-p521"] {
            assert!(!is_weak(k), "{k}");
        }
    }

    #[test]
    fn rejects_an_unknown_kind() {
        assert_eq!(generate("dsa", "x").unwrap_err(), "unknown key type: dsa");
        assert_eq!(generate("", "x").unwrap_err(), "unknown key type: ");
    }

    #[test]
    fn describes_the_previous_key_and_serializes_camel_case() {
        let cur = generate("ecdsa-p384", "c").unwrap();
        let old = generate("ed25519", "o").unwrap();
        let d = describe(&cur, Some(&old));
        let p = d.previous.clone().unwrap();
        assert_eq!(p.kind, "ed25519");
        assert_eq!(p.fingerprint, fingerprint(old.public_key()));
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(v["kind"], "ecdsa-p384");
        assert_eq!(v["weak"], false);
        assert_eq!(v["previous"]["publicKey"], p.public_key);
        assert!(v["installCommand"].is_string());
        let none = serde_json::to_value(describe(&cur, None)).unwrap();
        assert!(none["previous"].is_null());
    }
}
