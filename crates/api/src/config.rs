//! api configuration, from the environment.

use std::time::Duration;

use pedagog_core::recipe::primitives::Target;

pub const DATABASE_URL: &str = "DATABASE_URL";
pub const LISTEN_ADDR: &str = "PEDAGOG_LISTEN_ADDR";
pub const INTERNAL_LISTEN_ADDR: &str = "PEDAGOG_INTERNAL_LISTEN_ADDR";
pub const PUBLIC_URL: &str = "PEDAGOG_PUBLIC_URL";
pub const COOKIE_SECURE: &str = "PEDAGOG_COOKIE_SECURE";
pub const SMTP_HOST: &str = "PEDAGOG_SMTP_HOST";
pub const SMTP_PORT: &str = "PEDAGOG_SMTP_PORT";
pub const SMTP_TLS: &str = "PEDAGOG_SMTP_TLS";
pub const SMTP_USER: &str = "PEDAGOG_SMTP_USER";
pub const SMTP_PASSWORD: &str = "PEDAGOG_SMTP_PASSWORD";
pub const MAIL_FROM_NAME: &str = "PEDAGOG_MAIL_FROM_NAME";
pub const MAIL_FROM_ADDRESS: &str = "PEDAGOG_MAIL_FROM_ADDRESS";
pub const MAIL_REPLY_TO: &str = "PEDAGOG_MAIL_REPLY_TO";
pub const LOGIN_DOMAIN: &str = "PEDAGOG_LOGIN_DOMAIN";
pub const JOBS_URL: &str = "PEDAGOG_JOBS_URL";
pub const REGISTRY_URL: &str = "PEDAGOG_REGISTRY_URL";
pub const INSTANCE_TARGET: &str = "PEDAGOG_INSTANCE_TARGET";
pub const MAX_UPLOAD_BYTES: &str = "PEDAGOG_MAX_UPLOAD_BYTES";
pub const MAIL_PER_SECOND: &str = "PEDAGOG_MAIL_PER_SECOND";
pub const WEB_DIR: &str = "PEDAGOG_WEB_DIR";
pub const DEV_SIGN_IN: &str = "PEDAGOG_DEV_SIGN_IN";
pub const SESSION_DOMAIN: &str = "PEDAGOG_SESSION_DOMAIN";

const DEFAULT_LISTEN: &str = "0.0.0.0:8080";
const DEFAULT_INTERNAL_LISTEN: &str = "0.0.0.0:8081";
const DEFAULT_JOBS_URL: &str = "http://pedagog-jobs.pedagog-builds.svc:8080";
/// jobs' Service for each enabled registry's interface (`k8s::registries`).
const DEFAULT_REGISTRY_URL: &str = "http://registry-{id}.pedagog-registries.svc:8080";
/// jobs' own default limit on an assignment archive.
const DEFAULT_MAX_UPLOAD: usize = 50 << 20;

#[derive(Clone)]
pub struct Config {
    pub database_url: String,
    pub listen_addr: String,
    /// In-cluster only (Traefik's ForwardAuth): never behind the public route.
    pub internal_listen_addr: String,
    /// Where people reach the platform; used in emails.
    pub public_url: String,
    /// Mark the session cookie `Secure` (off only for plain-HTTP local dev).
    pub cookie_secure: bool,
    pub smtp: Smtp,
    pub limits: AuthLimits,
    /// Canvas roster logins become `<login>@<this>`.
    pub login_domain: String,
    /// jobs' internal endpoints (uploads, submissions).
    pub jobs_url: String,
    /// Where a registry's interface listens, `{id}` standing for the
    /// registry's id.
    pub registry_url: String,
    /// What the instance's sessions run on (mixed architectures aren't
    /// supported yet), for warnings about locks without it.
    pub instance_target: Target,
    /// The largest assignment archive passed on to jobs.
    pub max_upload_bytes: usize,
    /// How many notices are sent per second, at most.
    pub mail_per_second: u32,
    /// The web UI's built files, served outside `/api`; none: the api alone.
    pub web_dir: Option<std::path::PathBuf>,
    /// Testing mode: anyone can sign in as anyone, with no code. For local
    /// development and demos only.
    pub dev_sign_in: bool,
    /// Workspace sessions, when `PEDAGOG_SESSIONS` turns them on.
    pub sessions: Option<SessionHosts>,
}

/// Where session hosts are: `<assignment>-<code>.<domain>`, at `port` if not 443.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionHosts {
    pub domain: String,
    pub port: Option<u16>,
}

impl SessionHosts {
    fn parse(text: &str) -> anyhow::Result<Self> {
        let text = text.trim().trim_start_matches('.');
        let (domain, port) = match text.rsplit_once(':') {
            Some((d, p)) => (
                d,
                Some(
                    p.parse()
                        .map_err(|_| anyhow::anyhow!("{SESSION_DOMAIN}: {p:?} isn't a port"))?,
                ),
            ),
            None => (text, None),
        };
        anyhow::ensure!(!domain.is_empty(), "{SESSION_DOMAIN} names no domain");
        Ok(SessionHosts {
            domain: domain.to_ascii_lowercase(),
            port: port.filter(|&p| p != 443),
        })
    }

    /// A session's host name, `<assignment>-<code>.<domain>`.
    pub fn host(&self, slug: &str, code: &str) -> String {
        format!("{slug}-{code}.{}", self.domain)
    }

    /// The https origin of a session's host.
    pub fn origin(&self, slug: &str, code: &str) -> String {
        match self.port {
            Some(p) => format!("https://{}:{p}", self.host(slug, code)),
            None => format!("https://{}", self.host(slug, code)),
        }
    }

    /// A host name's assignment and code, if it's a session host.
    pub fn parse_host(&self, host: &str) -> Option<(String, String)> {
        let name = host
            .rsplit_once(':')
            .map_or(host, |(h, _)| h)
            .to_ascii_lowercase();
        let label = name.strip_suffix(&format!(".{}", self.domain))?;
        let (slug, code) = label.rsplit_once('-')?;
        (!slug.is_empty() && code.len() == 4 && !label.contains('.'))
            .then(|| (slug.to_owned(), code.to_owned()))
    }
}

/// How mail leaves: a relay that may or may not want a login, with or
/// without TLS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Smtp {
    pub host: String,
    pub port: u16,
    pub tls: TlsMode,
    /// `(user, password)` when the relay wants a login.
    pub login: Option<(String, String)>,
    pub from_name: String,
    pub from_address: String,
    pub reply_to: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsMode {
    /// Plain SMTP (a trusted relay, or Mailpit).
    None,
    /// Upgrade with STARTTLS (submission, usually 587).
    StartTls,
    /// TLS from the start (usually 465).
    Tls,
}

impl TlsMode {
    fn parse(s: &str) -> anyhow::Result<Self> {
        match s {
            "none" => Ok(TlsMode::None),
            "starttls" => Ok(TlsMode::StartTls),
            "tls" => Ok(TlsMode::Tls),
            other => anyhow::bail!("{SMTP_TLS} must be none, starttls or tls, not {other:?}"),
        }
    }

    fn default_port(self) -> u16 {
        match self {
            TlsMode::None => 25,
            TlsMode::StartTls => 587,
            TlsMode::Tls => 465,
        }
    }
}

/// Login-code and session lifetimes.
#[derive(Clone, Copy, Debug)]
pub struct AuthLimits {
    pub code_ttl: Duration,
    pub code_attempts: i32,
    pub code_interval: Duration,
    pub web_session: Duration,
    pub cli_session: Duration,
}

impl Default for AuthLimits {
    fn default() -> Self {
        Self {
            code_ttl: Duration::from_secs(10 * 60),
            code_attempts: 5,
            code_interval: Duration::from_secs(60),
            web_session: Duration::from_secs(12 * 3600),
            cli_session: Duration::from_secs(30 * 24 * 3600),
        }
    }
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        Self::from_vars(|k| std::env::var(k).ok())
    }

    fn from_vars(var: impl Fn(&str) -> Option<String>) -> anyhow::Result<Self> {
        let required = |k: &str| var(k).ok_or_else(|| anyhow::anyhow!("{k} must be set"));
        let tls = TlsMode::parse(&var(SMTP_TLS).unwrap_or_else(|| "none".to_owned()))?;
        let port = match var(SMTP_PORT) {
            Some(p) => p
                .parse()
                .map_err(|_| anyhow::anyhow!("{SMTP_PORT} must be a port number, got {p:?}"))?,
            None => tls.default_port(),
        };
        let login = match (var(SMTP_USER), var(SMTP_PASSWORD)) {
            (Some(u), Some(p)) if !u.is_empty() => Some((u, p)),
            (Some(u), None) if !u.is_empty() => {
                anyhow::bail!("{SMTP_USER} is set without {SMTP_PASSWORD}")
            }
            _ => None,
        };
        Ok(Self {
            database_url: required(DATABASE_URL)?,
            listen_addr: var(LISTEN_ADDR).unwrap_or_else(|| DEFAULT_LISTEN.to_owned()),
            internal_listen_addr: var(INTERNAL_LISTEN_ADDR)
                .unwrap_or_else(|| DEFAULT_INTERNAL_LISTEN.to_owned()),
            public_url: required(PUBLIC_URL)?.trim_end_matches('/').to_owned(),
            cookie_secure: var(COOKIE_SECURE).as_deref() != Some("false"),
            smtp: Smtp {
                host: required(SMTP_HOST)?,
                port,
                tls,
                login,
                from_name: var(MAIL_FROM_NAME).unwrap_or_else(|| "Pedagog".to_owned()),
                from_address: required(MAIL_FROM_ADDRESS)?,
                reply_to: var(MAIL_REPLY_TO).filter(|r| !r.is_empty()),
            },
            limits: AuthLimits::default(),
            login_domain: var(LOGIN_DOMAIN).unwrap_or_else(|| "ufl.edu".to_owned()),
            jobs_url: var(JOBS_URL)
                .unwrap_or_else(|| DEFAULT_JOBS_URL.to_owned())
                .trim_end_matches('/')
                .to_owned(),
            registry_url: {
                let url = var(REGISTRY_URL).unwrap_or_else(|| DEFAULT_REGISTRY_URL.to_owned());
                anyhow::ensure!(
                    url.contains("{id}"),
                    "{REGISTRY_URL} must say where the registry's id goes, as {{id}}"
                );
                url
            },
            instance_target: instance_target(var(INSTANCE_TARGET).as_deref())?,
            max_upload_bytes: match var(MAX_UPLOAD_BYTES) {
                Some(n) => n.parse().map_err(|_| {
                    anyhow::anyhow!("{MAX_UPLOAD_BYTES} must be a number of bytes, got {n:?}")
                })?,
                None => DEFAULT_MAX_UPLOAD,
            },
            mail_per_second: match var(MAIL_PER_SECOND) {
                Some(n) => n.parse().ok().filter(|&n: &u32| n > 0).ok_or_else(|| {
                    anyhow::anyhow!("{MAIL_PER_SECOND} must be a positive number, got {n:?}")
                })?,
                None => 5,
            },
            web_dir: var(WEB_DIR).filter(|d| !d.is_empty()).map(Into::into),
            dev_sign_in: matches!(var(DEV_SIGN_IN).as_deref(), Some("1" | "true")),
            sessions: if pedagog_core::env::sessions_on(
                var(pedagog_core::env::PEDAGOG_SESSIONS).as_deref(),
            ) {
                let domain = var(SESSION_DOMAIN).ok_or_else(|| {
                    anyhow::anyhow!("sessions are on, so {SESSION_DOMAIN} must be set")
                })?;
                Some(SessionHosts::parse(&domain)?)
            } else {
                None
            },
        })
    }
}

/// `PEDAGOG_INSTANCE_TARGET`, or the api's own processor: without mixed
/// clusters, that's the instance's.
fn instance_target(set: Option<&str>) -> anyhow::Result<Target> {
    match set.map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) => Target::ALL
            .into_iter()
            .find(|t| t.as_str() == name)
            .ok_or_else(|| {
                anyhow::anyhow!("{INSTANCE_TARGET} must be linux-arm64 or linux-x64, not {name:?}")
            }),
        None => Target::host().map_err(|e| anyhow::anyhow!("{e}: set {INSTANCE_TARGET}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::HashMap;

    fn config(pairs: &[(&str, &str)]) -> anyhow::Result<Config> {
        let vars: HashMap<String, String> = [
            (DATABASE_URL, "postgres://x"),
            (PUBLIC_URL, "https://pedagog.example/"),
            (SMTP_HOST, "relay.ufl.edu"),
            (MAIL_FROM_ADDRESS, "pedagog@ufl.edu"),
        ]
        .iter()
        .chain(pairs)
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
        Config::from_vars(|k| vars.get(k).cloned())
    }

    #[test]
    fn testing_mode_is_off_unless_asked_for() {
        assert!(!config(&[]).unwrap().dev_sign_in);
        assert!(!config(&[(DEV_SIGN_IN, "0")]).unwrap().dev_sign_in);
        assert!(!config(&[(DEV_SIGN_IN, "yes")]).unwrap().dev_sign_in);
        assert!(config(&[(DEV_SIGN_IN, "1")]).unwrap().dev_sign_in);
        assert!(config(&[(DEV_SIGN_IN, "true")]).unwrap().dev_sign_in);
    }

    #[test]
    fn a_trusted_relay_needs_only_a_host_and_sender() {
        let c = config(&[]).unwrap();
        assert_eq!(
            (c.smtp.port, c.smtp.tls, c.smtp.login.clone()),
            (25, TlsMode::None, None)
        );
        assert_eq!(c.public_url, "https://pedagog.example");
        assert!(c.cookie_secure);
        assert_eq!(c.smtp.from_name, "Pedagog");
        assert_eq!(c.jobs_url, DEFAULT_JOBS_URL);
        assert_eq!(
            c.registry_url,
            "http://registry-{id}.pedagog-registries.svc:8080"
        );
        assert!(config(&[(REGISTRY_URL, "http://registry:8080")]).is_err());
        assert_eq!(c.max_upload_bytes, 50 << 20);
        assert!(config(&[(MAX_UPLOAD_BYTES, "lots")]).is_err());
        assert_eq!(c.mail_per_second, 5);
        assert!(config(&[(MAIL_PER_SECOND, "0")]).is_err());
        assert_eq!(c.web_dir, None);
        assert_eq!(
            config(&[(WEB_DIR, "/srv/web")]).unwrap().web_dir,
            Some("/srv/web".into())
        );
    }

    #[test]
    fn the_instance_target_is_set_or_the_apis_own() {
        assert_eq!(
            config(&[(INSTANCE_TARGET, "linux-x64")])
                .unwrap()
                .instance_target,
            Target::LinuxX64
        );
        assert_eq!(
            config(&[(INSTANCE_TARGET, " linux-arm64 ")])
                .unwrap()
                .instance_target,
            Target::LinuxArm64
        );
        let err = config(&[(INSTANCE_TARGET, "arm64")])
            .err()
            .unwrap()
            .to_string();
        assert!(err.contains("must be linux-arm64 or linux-x64"), "{err}");
        let host = Target::host().unwrap();
        assert_eq!(config(&[]).unwrap().instance_target, host);
        assert_eq!(
            config(&[(INSTANCE_TARGET, "")]).unwrap().instance_target,
            host
        );
    }

    #[test]
    fn tls_modes_pick_their_usual_port() {
        assert_eq!(config(&[(SMTP_TLS, "starttls")]).unwrap().smtp.port, 587);
        assert_eq!(config(&[(SMTP_TLS, "tls")]).unwrap().smtp.port, 465);
        assert_eq!(
            config(&[(SMTP_TLS, "tls"), (SMTP_PORT, "2465")])
                .unwrap()
                .smtp
                .port,
            2465
        );
        assert!(config(&[(SMTP_TLS, "ssl")]).is_err());
    }

    #[test]
    fn a_login_needs_both_halves() {
        let c = config(&[(SMTP_USER, "pedagog"), (SMTP_PASSWORD, "secret")]).unwrap();
        assert_eq!(c.smtp.login, Some(("pedagog".into(), "secret".into())));
        assert!(config(&[(SMTP_USER, "pedagog")]).is_err());
    }

    #[test]
    fn sessions_are_off_unless_turned_on_with_their_domain() {
        assert_eq!(config(&[]).unwrap().sessions, None);
        assert!(config(&[("PEDAGOG_SESSIONS", "on")]).is_err());
        let on = config(&[
            ("PEDAGOG_SESSIONS", "on"),
            (SESSION_DOMAIN, "ws.localhost:18443"),
        ])
        .unwrap()
        .sessions
        .unwrap();
        assert_eq!(
            on.origin("ll", "a1b2"),
            "https://ll-a1b2.ws.localhost:18443"
        );
        assert_eq!(
            on.parse_host("LL-a1b2.ws.localhost:18443"),
            Some(("ll".into(), "a1b2".into()))
        );
        assert_eq!(
            on.parse_host("linked-list-a1b2.ws.localhost"),
            Some(("linked-list".into(), "a1b2".into()))
        );
        for other in [
            "ws.localhost",
            "a1b2.ws.localhost",
            "x.ll-a1b2.ws.localhost",
            "ll-a1b2.example.edu",
        ] {
            assert_eq!(on.parse_host(other), None, "{other}");
        }
        let prod = SessionHosts::parse("ws.pedagog.example:443").unwrap();
        assert_eq!(
            prod.origin("ll", "a1b2"),
            "https://ll-a1b2.ws.pedagog.example"
        );
    }

    #[test]
    fn required_settings_are_named() {
        let err = Config::from_vars(|_| None).err().unwrap().to_string();
        assert!(err.contains(DATABASE_URL), "{err}");
    }
}
