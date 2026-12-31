use russh::keys::ssh_key::private::RsaKeypair;
use russh::keys::ssh_key::public::KeyData;
use russh::keys::ssh_key::{Algorithm, EcdsaCurve, LineEnding};
use russh::keys::{HashAlg, PrivateKey, PublicKey};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct KeyInfo {
    pub public_key: String,
    pub fingerprint: String,
    pub kind: String,
    pub weak: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyState {
    pub id: String,
    #[serde(default)]
    pub sent: bool,
    #[serde(default)]
    pub accepted: Vec<String>,
    #[serde(default)]
    pub old_removed: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceKey {
    pub public_key: String,
    pub fingerprint: String,
    pub install_command: String,
    pub kind: String,
    pub weak: bool,
    pub keys: Vec<KeyInfo>,
    pub previous: Vec<KeyInfo>,
    /// Why the previous key is missing, when there is one that cannot be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_error: Option<String>,
    pub hosts: Vec<HostKeyState>,
}

pub const COMPAT_KIND: &str = "rsa-3072";
pub const MAX_KEYS: usize = 4;

pub fn is_mldsa(kind: &str) -> bool {
    kind.starts_with("mldsa")
}

pub fn kinds_for(kind: &str) -> Vec<&str> {
    if is_mldsa(kind) {
        vec![kind, COMPAT_KIND]
    } else {
        vec![kind]
    }
}

pub fn generate_set(kind: &str, comment: &str) -> Result<Vec<PrivateKey>, String> {
    kinds_for(kind)
        .into_iter()
        .map(|k| generate(k, comment))
        .collect()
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
        "mldsa44-ed25519" => PrivateKey::random(&mut rng, Algorithm::MlDsa44Ed25519)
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
        KeyData::Rsa(r) => format!("rsa-{}", r.key_size()),
        KeyData::Ecdsa(e) => match e.curve() {
            EcdsaCurve::NistP256 => "ecdsa-p256",
            EcdsaCurve::NistP384 => "ecdsa-p384",
            EcdsaCurve::NistP521 => "ecdsa-p521",
        }
        .to_string(),
        KeyData::Ed25519(_) => "ed25519".to_string(),
        _ => match key.algorithm() {
            Algorithm::MlDsa44Ed25519 => "mldsa44-ed25519".to_string(),
            Algorithm::MlDsa87P384 => "mldsa87-p384".to_string(),
            other => other.to_string(),
        },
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

const BEGIN: &str = "-----BEGIN OPENSSH PRIVATE KEY-----";

fn each_pem(pems: &str) -> impl Iterator<Item = Result<PrivateKey, String>> + '_ {
    pems.split(BEGIN)
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| from_pem(&format!("{BEGIN}\n{p}\n")))
}

pub fn readable(pems: &str) -> Vec<PrivateKey> {
    each_pem(pems).flatten().collect()
}

/// Every key of `pems`, the concatenation of what `to_pem` gives.
pub fn from_pems(pems: &str) -> Result<Vec<PrivateKey>, String> {
    let keys: Vec<_> = each_pem(pems).collect::<Result<_, _>>()?;
    if keys.is_empty() {
        return Err("cannot read the device key: it is empty".into());
    }
    Ok(keys)
}

pub fn public_line(key: &PublicKey) -> String {
    key.to_openssh().unwrap_or_default()
}

pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

pub fn install_command(public_lines: &[String]) -> String {
    let mut cmd = String::from(
        "mkdir -p ~/.ssh && chmod 700 ~/.ssh && touch ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys",
    );
    for line in public_lines {
        let quoted = line.replace('\'', "");
        cmd.push_str(&format!(
            " && (grep -qxF '{quoted}' ~/.ssh/authorized_keys || echo '{quoted}' >> ~/.ssh/authorized_keys)"
        ));
    }
    cmd
}

pub fn info(key: &PrivateKey) -> KeyInfo {
    let kind = kind_of(key.public_key());
    KeyInfo {
        public_key: public_line(key.public_key()),
        fingerprint: fingerprint(key.public_key()),
        weak: is_weak(&kind),
        kind,
    }
}

pub fn describe(
    current: &[PrivateKey],
    previous: &[PrivateKey],
    hosts: Vec<HostKeyState>,
) -> Result<DeviceKey, String> {
    let keys: Vec<KeyInfo> = current.iter().map(info).collect();
    let first = keys.first().ok_or("no device key")?.clone();
    let lines: Vec<String> = keys.iter().map(|k| k.public_key.clone()).collect();
    Ok(DeviceKey {
        install_command: install_command(&lines),
        public_key: first.public_key,
        fingerprint: first.fingerprint,
        kind: first.kind,
        weak: first.weak,
        keys,
        previous: previous.iter().map(info).collect(),
        previous_error: None,
        hosts,
    })
}

pub fn blob(line: &str) -> Option<&str> {
    line.split_whitespace().nth(1)
}

fn plain(line: &str) -> Result<&str, String> {
    if line
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || " +/=-_@.:".contains(c))
    {
        Ok(line)
    } else {
        Err("the public key has unexpected characters".into())
    }
}

pub fn sh_c(script: &str) -> Result<String, String> {
    if script.contains(['\'', '\\']) {
        return Err("the script cannot be quoted for every login shell".into());
    }
    Ok(format!("sh -c '{script}'"))
}

pub fn install_exec(public_lines: &[String]) -> Result<String, String> {
    let mut s = String::from(
        "f=~/.ssh/authorized_keys\nmkdir -p ~/.ssh && chmod 700 ~/.ssh && touch \"$f\" && chmod 600 \"$f\" || exit 1\nif [ -s \"$f\" ] && [ \"$(tail -c1 \"$f\" | wc -l)\" -eq 0 ]; then echo >> \"$f\"; fi\n",
    );
    for line in public_lines {
        let l = plain(line)?;
        s.push_str(&format!(
            "l=\"{l}\"\ngrep -qxF \"$l\" \"$f\" || echo \"$l\" >> \"$f\"\ngrep -qxF \"$l\" \"$f\" || {{ echo \"cannot write to $f\"; exit 1; }}\n"
        ));
    }
    sh_c(&s)
}

pub fn remove_exec(old: &[String], current: &[String]) -> Result<String, String> {
    let pat = |lines: &[String]| -> Result<String, String> {
        let mut p = String::new();
        for l in lines {
            let b = blob(plain(l)?).ok_or("the public key has no key data")?;
            p.push_str(&format!(" -e \"{b}\""));
        }
        Ok(p)
    };
    let (o, c) = (pat(old)?, pat(current)?);
    sh_c(&format!(
        "f=$(readlink -f ~/.ssh/authorized_keys 2>/dev/null)\n[ -n \"$f\" ] && [ -f \"$f\" ] || {{ echo \"no authorized_keys file\"; exit 1; }}\nt=$(mktemp \"$f.XXXXXX\") || {{ echo \"cannot create a temporary file\"; exit 1; }}\ngrep -vF{o} \"$f\" > \"$t\"\nif [ $? -gt 1 ]; then rm -f \"$t\"; echo \"cannot filter authorized_keys\"; exit 1; fi\nif ! grep -qF{c} \"$t\"; then rm -f \"$t\"; echo \"no current key would remain\"; exit 1; fi\nchmod 600 \"$t\" && mv \"$t\" \"$f\" || {{ rm -f \"$t\"; echo \"cannot replace authorized_keys\"; exit 1; }}\nif grep -qF{o} \"$f\"; then echo \"the old key is still present\"; exit 1; fi\nif ! grep -qF{c} \"$f\"; then echo \"the new key vanished\"; exit 1; fi\n"
    ))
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

    const KINDS: [&str; 5] = [
        "mldsa44-ed25519",
        "rsa-3072",
        "rsa-4096",
        "ecdsa-p384",
        "ed25519",
    ];

    fn one(k: &PrivateKey) -> DeviceKey {
        describe(std::slice::from_ref(k), &[], vec![]).unwrap()
    }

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
        let d = one(&k);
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
        assert!(!d.public_key.contains("PRIVATE") && !d.install_command.contains("PRIVATE"));
        assert_eq!(d.keys.len(), 1);
        assert!(d.previous.is_empty() && d.hosts.is_empty());
    }

    #[test]
    fn install_command_cannot_be_broken_by_quotes() {
        let c = install_command(&["ssh-ed25519 AAAA x'; rm -rf ~; echo '".to_string()]);
        assert_eq!(c.matches('\'').count(), 4, "{c}");
    }

    #[test]
    fn install_command_installs_every_line_once_in_one_chain() {
        let c = install_command(&["ssh-a AAA x".to_string(), "ssh-b BBB y".to_string()]);
        assert_eq!(c.matches("mkdir -p").count(), 1);
        assert_eq!(c.matches("grep -qxF 'ssh-a AAA x'").count(), 1);
        assert_eq!(c.matches("grep -qxF 'ssh-b BBB y'").count(), 1);
        assert!(c.find("ssh-a").unwrap() < c.find("ssh-b").unwrap());
    }

    #[test]
    fn every_kind_round_trips_through_pem_with_its_kind_and_weakness() {
        let cases = [
            ("mldsa44-ed25519", "ssh-mldsa44-ed25519", false),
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
            let d = one(&back);
            assert_eq!(d.kind, kind);
            assert_eq!(d.weak, weak, "{kind}");
            assert!(d.public_key.starts_with(prefix), "{}", d.public_key);
            assert!(d.previous.is_empty());
        }
        assert!(KINDS.iter().all(|k| generate(k, "x").is_ok()));
        assert_eq!(
            generate("mldsa87-p384", "x").unwrap_err(),
            "unknown key type: mldsa87-p384"
        );
    }

    #[test]
    fn mldsa_kinds_come_with_an_rsa_compat_key_and_others_alone() {
        let set = generate_set("mldsa44-ed25519", "c").unwrap();
        let kinds: Vec<_> = set.iter().map(|k| kind_of(k.public_key())).collect();
        assert_eq!(kinds, ["mldsa44-ed25519", "rsa-3072"]);
        for k in ["rsa-3072", "rsa-4096", "ecdsa-p384", "ed25519"] {
            assert_eq!(generate_set(k, "c").unwrap().len(), 1, "{k}");
        }
        assert_eq!(
            generate_set("dsa", "c").unwrap_err(),
            "unknown key type: dsa"
        );
    }

    #[test]
    fn kind_names_cover_every_curve_and_size() {
        let p256 = PrivateKey::random(
            &mut rand::rng(),
            Algorithm::Ecdsa {
                curve: EcdsaCurve::NistP256,
            },
        )
        .unwrap();
        let p521 = PrivateKey::random(
            &mut rand::rng(),
            Algorithm::Ecdsa {
                curve: EcdsaCurve::NistP521,
            },
        )
        .unwrap();
        assert_eq!(kind_of(p256.public_key()), "ecdsa-p256");
        assert_eq!(kind_of(p521.public_key()), "ecdsa-p521");
        assert!(is_weak("ecdsa-p256") && !is_weak("ecdsa-p521"));
        assert!(!is_weak("mldsa44-ed25519") && !is_weak("mldsa87-p384"));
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
    fn describes_every_key_and_serializes_camel_case() {
        let set = generate_set("mldsa44-ed25519", "c").unwrap();
        let old = generate("ed25519", "o").unwrap();
        let hosts = vec![HostKeyState {
            id: "h1".into(),
            sent: true,
            accepted: vec!["rsa-3072".into()],
            old_removed: false,
        }];
        let d = describe(&set, std::slice::from_ref(&old), hosts).unwrap();
        assert_eq!(d.kind, "mldsa44-ed25519");
        assert_eq!(d.public_key, d.keys[0].public_key);
        assert_eq!(d.fingerprint, d.keys[0].fingerprint);
        assert_eq!(d.keys.len(), 2);
        assert_eq!(d.previous[0].fingerprint, fingerprint(old.public_key()));
        assert!(d.install_command.contains(&d.keys[1].public_key));
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(v["kind"], "mldsa44-ed25519");
        assert_eq!(v["weak"], false);
        assert_eq!(v["keys"][1]["kind"], "rsa-3072");
        assert_eq!(v["keys"][0]["weak"], false);
        assert_eq!(v["previous"][0]["publicKey"], d.previous[0].public_key);
        assert_eq!(v["previous"][0]["weak"], true);
        assert_eq!(v["hosts"][0]["id"], "h1");
        assert_eq!(v["hosts"][0]["sent"], true);
        assert_eq!(v["hosts"][0]["accepted"][0], "rsa-3072");
        assert_eq!(v["hosts"][0]["oldRemoved"], false);
        assert!(v["installCommand"].is_string());
        let none = describe(&set, &[], vec![]).unwrap();
        assert_eq!(
            serde_json::to_value(none).unwrap()["previous"],
            serde_json::json!([])
        );
        assert_eq!(describe(&[], &[], vec![]).unwrap_err(), "no device key");
    }

    #[test]
    fn exec_scripts_survive_a_fish_login_shell_quoting() {
        let lines = vec!["ssh-ed25519 AAAAC3Nz overseer-android".to_string()];
        let install = install_exec(&lines).unwrap();
        let remove = remove_exec(&["ssh-rsa OLDBLOB c".to_string()], &lines).unwrap();
        for c in [&install, &remove] {
            assert!(c.starts_with("sh -c '") && c.ends_with("'"), "{c}");
            let body = &c[7..c.len() - 1];
            assert!(!body.contains(['\'', '\\']), "{c}");
        }
        assert!(install.contains("l=\"ssh-ed25519 AAAAC3Nz overseer-android\""));
        assert!(remove.contains("-e \"OLDBLOB\"") && remove.contains("-e \"AAAAC3Nz\""));
        assert!(remove.contains("chmod 600"));
        assert!(install_exec(&["ssh-a A'; x".to_string()]).is_err());
        assert!(install_exec(&["ssh-a A$(x)".to_string()]).is_err());
        assert!(remove_exec(&["nokeydata".to_string()], &lines).is_err());
    }
}
