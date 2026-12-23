//! kind's local CA (docs/plans/2026-12-22-kind-local-ca.md): one CA in the
//! main checkout's `target/kind`, limited to localhost by name constraints,
//! that signs the session hosts' certificate on every cluster. `kind-deploy`
//! puts it in; `cargo xtask kind-ca` prints how to trust it. Nothing here
//! touches a trust store.

use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use pedagog_e2e::{Result, kubectl, ok, root};

const NS: &str = "pedagog-sessions";
/// The Secret the overlay's `ws-ca` Issuer signs with.
const SECRET: &str = "ws-ca";
/// The session hosts' certificate, which that Issuer signs.
const TLS: &str = "ws-tls";
const NAME: &str = "Pedagog kind local CA (.localhost only)";
const DAYS: &str = "3650";

/// `openssl req`'s config: a CA that may sign for localhost and its
/// subdomains only, and for no IP address.
const CONFIG: &str = "\
[req]
distinguished_name = dn
prompt = no
x509_extensions = ca
[dn]
CN = Pedagog kind local CA (.localhost only)
[ca]
basicConstraints = critical, CA:true, pathlen:0
keyUsage = critical, keyCertSign, cRLSign
subjectKeyIdentifier = hash
nameConstraints = critical, permitted;DNS:localhost, excluded;IP:0.0.0.0/0.0.0.0, excluded;IP:0:0:0:0:0:0:0:0/0:0:0:0:0:0:0:0
";

/// A P-256 key; LibreSSL (macOS's openssl) writes explicit curve parameters
/// unless told otherwise, which browsers refuse.
const KEY_ARGS: [&str; 6] = [
    "genpkey",
    "-algorithm",
    "EC",
    "-pkeyopt",
    "ec_paramgen_curve:P-256",
    "-pkeyopt",
];
const NAMED_CURVE: &str = "ec_param_enc:named_curve";

pub(crate) struct Ca {
    dir: PathBuf,
}

impl Ca {
    /// The CA of this checkout: in the main checkout's `target/kind`, which
    /// its worktrees share, so deploying from one keeps the trusted CA.
    pub(crate) fn here() -> Self {
        let main = crate::seed::main_checkout_of(&root()).unwrap_or_else(|_| root());
        Self::at(main.join("target/kind"))
    }

    fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub(crate) fn cert(&self) -> PathBuf {
        self.dir.join("ws-ca.crt")
    }

    fn key(&self) -> PathBuf {
        self.dir.join("ws-ca.key")
    }

    /// The certificate's PEM, once made.
    pub(crate) fn pem(&self) -> Option<String> {
        fs::read_to_string(self.cert()).ok()
    }

    /// Make the CA unless it's there; whether it made it.
    pub(crate) fn ensure(&self) -> Result<bool> {
        let (cert, key) = (self.cert(), self.key());
        match (cert.exists(), key.exists()) {
            (true, true) => Ok(false),
            (false, false) => self.make().map(|()| true),
            (has_cert, _) => {
                let (there, missing) = if has_cert { (cert, key) } else { (key, cert) };
                Err(format!(
                    "kind's local CA is incomplete: {} is there but {} isn't\n\
                     help: delete {} and run this again to make a new CA; then trust the \
                     new one as `cargo xtask kind-ca` says, and remove the old one",
                    there.display(),
                    missing.display(),
                    there.display(),
                ))
            }
        }
    }

    fn make(&self) -> Result<()> {
        fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        let config = self.dir.join("ws-ca.cnf");
        let made = self.make_with(&config);
        let _ = fs::remove_file(&config);
        if made.is_err() {
            let _ = fs::remove_file(self.cert());
            let _ = fs::remove_file(self.key());
        }
        made
    }

    fn make_with(&self, config: &Path) -> Result<()> {
        let (cert, key) = (self.cert(), self.key());
        // Made private before openssl writes into it.
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&key)
            .map_err(|e| format!("{}: {e}", key.display()))?;
        fs::write(config, CONFIG).map_err(|e| format!("{}: {e}", config.display()))?;
        let key = key.display().to_string();
        openssl(&[&KEY_ARGS[..], &[NAMED_CURVE, "-out", &key]].concat())?;
        openssl(&[
            "req",
            "-x509",
            "-new",
            "-sha256",
            "-days",
            DAYS,
            "-key",
            &key,
            "-config",
            &config.display().to_string(),
            "-out",
            &cert.display().to_string(),
        ])
        .map(drop)
    }

    /// The certificate's SHA-256 fingerprint, `AB:CD:…`.
    fn fingerprint(&self) -> Result<String> {
        let out = openssl(&[
            "x509",
            "-noout",
            "-fingerprint",
            "-sha256",
            "-in",
            &self.cert().display().to_string(),
        ])?;
        fingerprint_of(&out).ok_or_else(|| {
            format!(
                "{} isn't a certificate openssl can read\n\
                 help: delete {} and {} and run this again to make a new CA",
                self.cert().display(),
                self.cert().display(),
                self.key().display(),
            )
        })
    }

    /// Put the CA into the cluster unless it's there: the overlay's `ws-ca`
    /// Issuer signs `ws-tls` with it.
    pub(crate) fn install(&self) -> Result<()> {
        let ours = self.pem().ok_or_else(|| {
            format!(
                "{} is missing\nhelp: run `cargo xtask kind-ca` to make it",
                self.cert().display()
            )
        })?;
        let change = install_for(&live_pem(), &ours);
        if change == Install::Nothing {
            return Ok(());
        }
        // The CA cert-manager used to make would overwrite the Secret, and
        // `ws-tls` (signed by the old CA) wouldn't be reissued by itself.
        ok(&mut kubectl(&[
            "-n",
            NS,
            "delete",
            "certificates.cert-manager.io/ws-ca",
            "issuers.cert-manager.io/self-signed",
            &format!("secret/{SECRET}"),
            &format!("secret/{TLS}"),
            "--ignore-not-found",
        ]))?;
        if ok(&mut kubectl(&["get", "namespace", NS])).is_err() {
            // --save-config, so the overlay's apply updates it without a warning.
            ok(&mut kubectl(&["create", "namespace", NS, "--save-config"]))?;
        }
        // Created, not applied: an apply would copy the key into an annotation.
        ok(&mut kubectl(&[
            "-n",
            NS,
            "create",
            "secret",
            "tls",
            SECRET,
            &format!("--cert={}", self.cert().display()),
            &format!("--key={}", self.key().display()),
        ]))?;
        println!(
            "kind's local CA: {} the cluster's session CA with {} (`cargo xtask kind-ca` says how to trust it)",
            if change == Install::Replace {
                "replaced"
            } else {
                "set"
            },
            self.cert().display()
        );
        Ok(())
    }
}

/// `openssl ARGS`: its stdout.
fn openssl(args: &[&str]) -> Result<String> {
    let out = Command::new("openssl").args(args).output().map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            "couldn't find `openssl`, which makes kind's local CA\n\
             help: install OpenSSL (macOS has /usr/bin/openssl; Debian and Ubuntu: \
             `sudo apt install openssl`), then run this again"
                .to_owned()
        } else {
            format!("couldn't run `openssl` to make kind's local CA: {e}")
        }
    })?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!(
            "`openssl {}`, for kind's local CA, failed ({}): {}\n\
             help: `openssl version` should name OpenSSL or LibreSSL; another \
             `openssl` earlier on your PATH can stand in for it",
            args.first().unwrap_or(&""),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// The cluster's `ws-ca` Secret's certificate, or "" if it has none (or
/// there's no cluster).
fn live_pem() -> String {
    ok(&mut kubectl(&[
        "-n",
        NS,
        "get",
        "secret",
        SECRET,
        "--ignore-not-found",
        "-o",
        r#"go-template={{index .data "tls.crt" | base64decode}}"#,
    ]))
    .unwrap_or_default()
}

#[derive(Debug, PartialEq, Eq)]
enum Install {
    Nothing,
    /// The cluster has no CA yet.
    Set,
    /// The cluster has another CA: its own (before this one), or an older one.
    Replace,
}

fn install_for(live: &str, ours: &str) -> Install {
    if live.trim().is_empty() {
        Install::Set
    } else if live.split_whitespace().eq(ours.split_whitespace()) {
        Install::Nothing
    } else {
        Install::Replace
    }
}

/// `AB:CD:…` from `openssl x509 -fingerprint`'s `SHA256 Fingerprint=AB:CD:…`
/// (LibreSSL writes `sha256`).
fn fingerprint_of(out: &str) -> Option<String> {
    let (label, value) = out.trim().split_once('=')?;
    let value = value.trim();
    (label.to_ascii_lowercase().contains("fingerprint") && !value.is_empty())
        .then(|| value.to_owned())
}

/// `cargo xtask kind-ca`: make the CA if needed and print how to trust it.
pub(crate) fn kind_ca() -> Result<()> {
    let ca = Ca::here();
    if ca.ensure()? {
        println!("made kind's local CA\n");
    }
    let fingerprint = ca.fingerprint()?;
    print!("{}", trust_steps(&ca.cert(), &fingerprint));
    let live = live_pem();
    if !live.trim().is_empty()
        && install_for(&live, &ca.pem().unwrap_or_default()) != Install::Nothing
    {
        println!(
            "\nnote: the kind cluster runs another CA: run `cargo xtask kind-deploy` to put this one in"
        );
    }
    Ok(())
}

fn trust_steps(cert: &Path, fingerprint: &str) -> String {
    let cert = cert.display();
    format!(
        "kind's local CA: {cert}
  \"{NAME}\", SHA-256 {fingerprint}
  Its name constraints let it vouch only for localhost and *.localhost, never a real
  site or an IP address. kind-deploy keeps using it on every new cluster.

To open session hosts (https://<host>.ws.localhost:18443) without a warning, trust it once:

macOS keychain (Chrome, Safari, Edge):
  1. Run this (it asks for your password):
       security add-trusted-cert -r trustRoot -k ~/Library/Keychains/login.keychain-db '{cert}'
     Or in Keychain Access: File > Import Items... > {cert} into \"login\", then
     double-click \"{NAME}\" > Trust > When using this certificate: Always Trust.
  2. Quit and reopen Chrome.

Firefox and Zen (their own certificate store):
  1. Settings > Privacy & Security > Certificates > View Certificates...
  2. Authorities > Import... > {cert}
  3. Tick \"Trust this CA to identify websites\", then OK.

Remove any \"Pedagog kind sessions CA\" you trusted before (each cluster made its own).
If target/kind/ws-ca.* is deleted (cargo clean), the next kind-deploy makes a new CA:
remove the old one and trust the new one.
"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A fresh directory under the system's temp dir.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xtask-kind-ca-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Whether `openssl verify` accepts a leaf for `san` signed by `ca`.
    fn verifies(ca: &Ca, dir: &Path, name: &str, san: &str) -> bool {
        let p = |ext: &str| dir.join(format!("{name}.{ext}")).display().to_string();
        openssl(&[&KEY_ARGS[..], &[NAMED_CURVE, "-out", &p("key")]].concat()).unwrap();
        openssl(&[
            "req",
            "-new",
            "-key",
            &p("key"),
            "-subj",
            "/CN=leaf",
            "-out",
            &p("csr"),
        ])
        .unwrap();
        fs::write(
            p("ext"),
            format!("subjectAltName={san}\nextendedKeyUsage=serverAuth\n"),
        )
        .unwrap();
        let (cert, key) = (
            ca.cert().display().to_string(),
            ca.key().display().to_string(),
        );
        openssl(&[
            "x509",
            "-req",
            "-in",
            &p("csr"),
            "-CA",
            &cert,
            "-CAkey",
            &key,
            "-set_serial",
            "1",
            "-days",
            "1",
            "-extfile",
            &p("ext"),
            "-out",
            &p("crt"),
        ])
        .unwrap();
        openssl(&["verify", "-CAfile", &cert, &p("crt")]).is_ok()
    }

    #[test]
    fn the_ca_vouches_for_localhost_only() {
        let dir = scratch("made");
        let ca = Ca::at(dir.join("kind"));
        assert!(ca.ensure().unwrap());
        assert!(!ca.ensure().unwrap(), "made once");
        let mode = fs::metadata(ca.key()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!dir.join("kind/ws-ca.cnf").exists());
        assert!(ca.fingerprint().unwrap().contains(':'));
        assert!(verifies(&ca, &dir, "ws", "DNS:*.ws.localhost"));
        assert!(verifies(&ca, &dir, "localhost", "DNS:localhost"));
        assert!(!verifies(&ca, &dir, "real", "DNS:example.com"));
        assert!(!verifies(
            &ca,
            &dir,
            "lookalike",
            "DNS:localhost.example.com"
        ));
        assert!(!verifies(&ca, &dir, "ip", "IP:8.8.8.8"));
        assert!(!verifies(
            &ca,
            &dir,
            "loopback",
            "DNS:a.localhost,IP:127.0.0.1"
        ));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn half_a_ca_says_how_to_start_over() {
        let dir = scratch("half");
        let ca = Ca::at(dir.clone());
        fs::write(ca.cert(), "").unwrap();
        let why = ca.ensure().unwrap_err();
        assert!(why.contains("ws-ca.key isn't"), "{why}");
        assert!(why.contains("help: delete"), "{why}");
        assert!(
            ca.cert().exists(),
            "a half CA is left for the user to look at"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_cluster_gets_the_ca_unless_it_has_it() {
        let ours = "-----BEGIN CERTIFICATE-----\nAAAA\nBBBB\n-----END CERTIFICATE-----\n";
        assert_eq!(install_for("", ours), Install::Set);
        assert_eq!(install_for("\n", ours), Install::Set);
        assert_eq!(
            install_for(&ours.replace('\n', "\r\n"), ours),
            Install::Nothing
        );
        assert_eq!(
            install_for(&ours.replace("BBBB", "CCCC"), ours),
            Install::Replace
        );
    }

    #[test]
    fn fingerprints_from_openssl_and_libressl() {
        assert_eq!(
            fingerprint_of("SHA256 Fingerprint=AB:CD\n").as_deref(),
            Some("AB:CD")
        );
        assert_eq!(
            fingerprint_of("sha256 Fingerprint=AB:CD\n").as_deref(),
            Some("AB:CD")
        );
        assert_eq!(fingerprint_of("unable to load certificate"), None);
    }

    #[test]
    fn the_trust_steps_name_the_file_and_both_stores() {
        let steps = trust_steps(Path::new("/x/target/kind/ws-ca.crt"), "AB:CD");
        assert!(steps.contains("SHA-256 AB:CD"));
        assert!(steps.contains(
            "security add-trusted-cert -r trustRoot -k ~/Library/Keychains/login.keychain-db '/x/target/kind/ws-ca.crt'"
        ));
        assert!(steps.contains("Authorities > Import... > /x/target/kind/ws-ca.crt"));
        assert!(steps.contains("Trust this CA to identify websites"));
    }
}
