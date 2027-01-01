//! kind's local CA (docs/plans/2026-12-22-kind-local-ca.md): one CA per user,
//! in their data directory, limited to localhost by name constraints, that
//! signs the session hosts' certificate on every cluster. `kind-deploy` puts
//! it in; `cargo xtask kind-ca` prints how to trust it. Nothing here touches a
//! trust store.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions, Permissions};
use std::io::ErrorKind;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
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
/// Where the CA goes instead of the user's data directory (CI keeps a
/// throwaway one in its workspace).
const DIR_VAR: &str = "PEDAGOG_KIND_CA_DIR";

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

/// The CA's directory: `PEDAGOG_KIND_CA_DIR`, else `pedagog/kind-ca` in the
/// user's data directory (macOS: `~/Library/Application Support`; elsewhere
/// `$XDG_DATA_HOME`, by default `~/.local/share`).
fn ca_dir(
    over: Option<&OsStr>,
    macos: bool,
    home: Option<&OsStr>,
    xdg: Option<&OsStr>,
) -> Option<PathBuf> {
    let set = |v: Option<&OsStr>| v.filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = set(over) {
        return Some(dir);
    }
    let home = set(home).filter(|h| h.is_absolute());
    let data = if macos {
        home?.join("Library/Application Support")
    } else {
        // The XDG spec ignores a relative XDG_DATA_HOME.
        match set(xdg).filter(|x| x.is_absolute()) {
            Some(xdg) => xdg,
            None => home?.join(".local/share"),
        }
    };
    Some(data.join("pedagog/kind-ca"))
}

/// What [`Ca::ensure`] did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ensured {
    There,
    Made,
    /// Moved from where earlier versions kept it.
    Moved(PathBuf),
}

pub(crate) struct Ca {
    dir: PathBuf,
    /// Where earlier versions kept it: the main checkout's `target/kind`.
    old: Option<PathBuf>,
}

impl Ca {
    /// The user's CA, which every checkout and worktree shares, so deploying
    /// from one keeps the CA the browser trusts.
    pub(crate) fn here() -> Result<Self> {
        let var = |name| std::env::var_os(name);
        let dir = ca_dir(
            var(DIR_VAR).as_deref(),
            cfg!(target_os = "macos"),
            var("HOME").as_deref(),
            var("XDG_DATA_HOME").as_deref(),
        )
        .ok_or_else(|| {
            format!(
                "couldn't find where to keep kind's local CA: HOME isn't set to an absolute path\n\
                 help: set HOME, or {DIR_VAR} to the directory to keep the CA in"
            )
        })?;
        let main = crate::seed::main_checkout_of(&root()).unwrap_or_else(|_| root());
        Ok(Self {
            dir,
            old: Some(main.join("target/kind")),
        })
    }

    #[cfg(test)]
    fn at(dir: PathBuf, old: Option<PathBuf>) -> Self {
        Self { dir, old }
    }

    pub(crate) fn cert(&self) -> PathBuf {
        self.dir.join("ws-ca.crt")
    }

    fn key(&self) -> PathBuf {
        self.dir.join("ws-ca.key")
    }

    /// The directory, made private to the user.
    fn private_dir(&self) -> Result<()> {
        let at = |e: std::io::Error| format!("{}: {e}", self.dir.display());
        fs::create_dir_all(&self.dir).map_err(at)?;
        fs::set_permissions(&self.dir, Permissions::from_mode(0o700)).map_err(at)
    }

    /// Move a CA from where earlier versions kept it, so one the user already
    /// trusts carries over; where it was, if it moved.
    fn adopt(&self) -> Result<Option<PathBuf>> {
        let Some(old) = &self.old else {
            return Ok(None);
        };
        let names = ["ws-ca.crt", "ws-ca.key"];
        let there = |dir: &Path| names.map(|n| dir.join(n).exists());
        if there(&self.dir) != [false, false] || there(old) != [true, true] {
            return Ok(None);
        }
        self.private_dir()?;
        for name in names {
            let (from, to) = (old.join(name), self.dir.join(name));
            let moved = fs::rename(&from, &to).or_else(|_| {
                // Another filesystem: fs::copy keeps the key's mode.
                fs::copy(&from, &to).and_then(|_| fs::remove_file(&from))
            });
            moved.map_err(|e| {
                format!(
                    "couldn't move kind's local CA from {} to {}: {e}\n\
                     help: move ws-ca.crt and ws-ca.key there yourself, then run this again",
                    from.display(),
                    self.dir.display()
                )
            })?;
        }
        Ok(Some(old.clone()))
    }

    /// The certificate's PEM, once made.
    pub(crate) fn pem(&self) -> Option<String> {
        fs::read_to_string(self.cert()).ok()
    }

    /// Make the CA unless it's there (or at its old place, then move it).
    pub(crate) fn ensure(&self) -> Result<Ensured> {
        if let Some(old) = self.adopt()? {
            return Ok(Ensured::Moved(old));
        }
        let (cert, key) = (self.cert(), self.key());
        match (cert.exists(), key.exists()) {
            (true, true) => Ok(Ensured::There),
            (false, false) => self.make().map(|()| Ensured::Made),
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
        self.private_dir()?;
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

impl Ensured {
    /// What to tell the user, if anything.
    pub(crate) fn said(&self, ca: &Ca) -> Option<String> {
        match self {
            Self::There => None,
            Self::Made => Some(format!("made kind's local CA, {}", ca.cert().display())),
            Self::Moved(from) => Some(format!(
                "moved kind's local CA from {} to {}, where cargo clean can't reach it",
                from.display(),
                ca.dir.display()
            )),
        }
    }
}

/// `cargo xtask kind-ca`: make the CA if needed and print how to trust it.
pub(crate) fn kind_ca() -> Result<()> {
    let ca = Ca::here()?;
    if let Some(said) = ca.ensure()?.said(&ca) {
        println!("{said}\n");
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
     Or in Keychain Access: File > Import Items... > {cert}
     into \"login\" (Cmd+Shift+G in the file dialog takes a path), then double-click \"{NAME}\" > Trust > When using this certificate: Always Trust.
  2. Quit and reopen Chrome.

Firefox and Zen (their own certificate store):
  1. Settings > Privacy & Security > Certificates > View Certificates...
  2. Authorities > Import... > {cert}
     (Cmd+Shift+G in the file dialog takes a path)
  3. Tick \"Trust this CA to identify websites\", then OK.

Remove any \"Pedagog kind sessions CA\" you trusted before (each cluster made its own).
If that folder is deleted, the next kind-deploy makes a new CA: remove the old one
(\"{NAME}\") and trust the new one.
"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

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
        let ca = Ca::at(dir.join("data/pedagog/kind-ca"), None);
        assert_eq!(ca.ensure().unwrap(), Ensured::Made);
        assert_eq!(ca.ensure().unwrap(), Ensured::There, "made once");
        assert_eq!(mode(&ca.key()), 0o600);
        assert_eq!(mode(&ca.dir), 0o700);
        assert!(!ca.dir.join("ws-ca.cnf").exists());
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
        let ca = Ca::at(dir.clone(), None);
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
    fn a_ca_in_target_kind_moves_to_the_data_directory_once() {
        let dir = scratch("moved");
        let old = dir.join("checkout/target/kind");
        let made = Ca::at(old.clone(), None);
        made.ensure().unwrap();
        let pem = made.pem().unwrap();
        let ca = Ca::at(dir.join("data/pedagog/kind-ca"), Some(old.clone()));
        assert_eq!(ca.ensure().unwrap(), Ensured::Moved(old.clone()));
        assert_eq!(ca.pem().as_deref(), Some(pem.as_str()), "the same CA");
        assert_eq!(mode(&ca.key()), 0o600);
        assert_eq!(mode(&ca.dir), 0o700);
        assert!(!old.join("ws-ca.crt").exists() && !old.join("ws-ca.key").exists());
        assert_eq!(ca.ensure().unwrap(), Ensured::There);
        let said = Ensured::Moved(old).said(&ca).unwrap();
        assert!(said.contains("target/kind to "), "{said}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_ca_in_the_data_directory_wins_over_an_old_one() {
        let dir = scratch("both");
        Ca::at(dir.join("new"), None).ensure().unwrap();
        let old = Ca::at(dir.join("old"), None);
        old.ensure().unwrap();
        let ca = Ca::at(dir.join("new"), Some(dir.join("old")));
        assert_eq!(ca.ensure().unwrap(), Ensured::There);
        assert!(old.cert().exists(), "the old one is left alone");
        assert_ne!(ca.pem(), old.pem());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_ca_lives_in_the_users_data_directory() {
        fn os(s: &str) -> Option<&OsStr> {
            Some(OsStr::new(s))
        }
        let home = os("/Users/me");
        assert_eq!(
            ca_dir(None, true, home, os("/elsewhere")),
            Some("/Users/me/Library/Application Support/pedagog/kind-ca".into())
        );
        assert_eq!(
            ca_dir(None, false, os("/home/me"), None),
            Some("/home/me/.local/share/pedagog/kind-ca".into())
        );
        assert_eq!(
            ca_dir(None, false, os("/home/me"), os("/data")),
            Some("/data/pedagog/kind-ca".into())
        );
        assert_eq!(
            ca_dir(None, false, os("/home/me"), os("relative")),
            Some("/home/me/.local/share/pedagog/kind-ca".into()),
            "the XDG spec ignores a relative XDG_DATA_HOME"
        );
        assert_eq!(
            ca_dir(os("/ci/target/kind-ca"), true, home, None),
            Some("/ci/target/kind-ca".into())
        );
        assert_eq!(
            ca_dir(os(""), false, os("/h"), None),
            Some("/h/.local/share/pedagog/kind-ca".into())
        );
        assert_eq!(ca_dir(None, true, None, None), None);
        assert_eq!(ca_dir(None, false, os(""), None), None);
        assert_eq!(
            ca_dir(None, false, None, os("/data")),
            Some("/data/pedagog/kind-ca".into())
        );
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
        let cert = "/Users/me/Library/Application Support/pedagog/kind-ca/ws-ca.crt";
        let steps = trust_steps(Path::new(cert), "AB:CD");
        assert!(steps.contains("SHA-256 AB:CD"));
        assert!(steps.contains(&format!(
            "security add-trusted-cert -r trustRoot -k ~/Library/Keychains/login.keychain-db '{cert}'"
        )));
        assert!(steps.contains(&format!("Authorities > Import... > {cert}")));
        assert!(steps.contains("Trust this CA to identify websites"));
    }
}
