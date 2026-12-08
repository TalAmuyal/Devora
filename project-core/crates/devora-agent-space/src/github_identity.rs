//! An agent's GitHub identity: who it acts as on GitHub, set by the user only (in the agent's settings), and stored
//! with the agent as a reference to a secret, never the secret itself.
//!
//! - A token (a personal access token): `gh` runs with `GH_TOKEN` set to it.
//! - A GitHub App, by its ID and private key: Devora signs a JWT with the key, finds the App's installation for the
//!   repository's owner (the repository validated first, since the agent names it and it goes into an API path),
//!   and mints an installation token, which `gh` runs with as `GH_TOKEN`. Minted tokens are kept in memory for the
//!   process, one per App and installation (so every agent with that App shares it), and minted again
//!   [`RENEW_BEFORE`] seconds before they expire, or after GitHub refused one (a 401, from a poll or the agent's
//!   `gh`).
//!
//! The secret is a file, which must be the user's and readable by no one else (as ssh wants of a key), or a keychain
//! item (`devora_platform::credentials`). Neither it nor a token minted from it is written anywhere: not the space's
//! database, a subscription's state, the transcript, a notification, a tool's answer or the log; every error that
//! could carry one goes through [`redacted`]. That is what the identity protects, and no more: the agent runs as the
//! user, so its own shell could read the file or the item itself. What it can't do is switch its identity through
//! Devora, since only the user sets it.
//!
//! The JWT reaches GitHub through `gh api -H "Authorization: Bearer …"`, since `gh` takes a header from its command
//! line only, and `GH_TOKEN` would be sent as `token`, which GitHub refuses for a JWT. A command line is readable by
//! every local user (`ps`), so the JWT is made to live [`JWT_LIFE`] seconds, enough for the two calls that mint a
//! token, and is used about once an hour per App and owner. The core has no HTTP client, and adding one is a bigger
//! dependency than that window on a single-user Mac.

use crate::github::{Answer, Fetch};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use devora_platform::credentials::{Item, Keychain};
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::DecodePrivateKey;
use rsa::sha2::{Digest, Sha256};
use rsa::signature::{SignatureEncoding, Signer};
use rsa::RsaPrivateKey;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::MetadataExt;
use std::sync::{Mutex, OnceLock};

/// Seconds before a minted token's expiry that it is minted again.
pub(crate) const RENEW_BEFORE: u64 = 5 * 60;
/// Seconds a JWT is valid for, from a minute back (for a clock running ahead of GitHub's) to a minute ahead.
const JWT_LIFE: u64 = 120;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum GitHubIdentity {
    /// A personal access token.
    Token { secret: Secret },
    /// A GitHub App; its secret is its private key (PEM).
    App { app_id: u64, secret: Secret },
}

impl GitHubIdentity {
    pub fn secret(&self) -> &Secret {
        match self {
            GitHubIdentity::Token { secret } | GitHubIdentity::App { secret, .. } => secret,
        }
    }
}

/// Where a secret is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Secret {
    /// A path, absolute or `~/…`.
    File(String),
    Keychain {
        service: String,
        account: String,
    },
}

impl Secret {
    /// The secret, trimmed. `home` expands a `~/` path.
    pub fn read(&self, home: Option<&str>, keychain: &dyn Keychain) -> Result<String, String> {
        match self {
            Secret::File(path) => {
                let path = match (path.strip_prefix("~/"), home) {
                    (Some(rest), Some(home)) => format!("{home}/{rest}"),
                    (Some(_), None) => {
                        return Err(format!("{path}: there is no home to expand `~` with"))
                    }
                    (None, _) if !path.starts_with('/') => {
                        return Err(format!(
                            "{path}: the secret's path must be absolute, or start with `~/`"
                        ))
                    }
                    (None, _) => path.clone(),
                };
                // One handle, checked and then read, so the file checked is the file read; non-blocking, so a pipe
                // in its place can't hold the read up.
                use std::io::Read;
                use std::os::unix::fs::OpenOptionsExt;
                let mut file = std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open(&path)
                    .map_err(|error| format!("{path}: {error}"))?;
                let metadata = file
                    .metadata()
                    .map_err(|error| format!("{path}: {error}"))?;
                if !metadata.is_file() {
                    return Err(format!(
                        "{path} isn't a file, so Devora won't use it as a secret"
                    ));
                }
                // SAFETY: getuid can't fail.
                let me = unsafe { libc::getuid() };
                if metadata.uid() != me {
                    return Err(format!(
                        "{path} isn't yours, so Devora won't use it as a secret"
                    ));
                }
                if metadata.mode() & 0o077 != 0 {
                    return Err(format!(
                        "{path} can be read by others (mode {:o}), so Devora won't use it as a secret; \
                         make it yours alone: chmod 600 {path}",
                        metadata.mode() & 0o777
                    ));
                }
                let mut secret = String::new();
                file.read_to_string(&mut secret)
                    .map_err(|error| format!("{path}: {error}"))?;
                nonempty(secret.trim(), &path)
            }
            Secret::Keychain { service, account } => {
                let item = Item {
                    service: service.clone(),
                    account: account.clone(),
                };
                let named = format!("the keychain item {service} ({account})");
                let secret = keychain
                    .get(&item)?
                    .ok_or_else(|| format!("there is no keychain item {service} ({account})"))?;
                nonempty(secret.trim(), &named)
            }
        }
    }
}

/// The keychain service a secret pasted into Devora is stored under ([`Secret::store_pasted`]).
pub const PASTED_SERVICE: &str = "devora-github";

impl Secret {
    /// Stores a pasted secret in a keychain item of its own: Devora's service, and an account named after `agent` with
    /// a random suffix (`Builder-7f3a`), one no item has yet. Keychain accounts are the user's across profiles, and
    /// storing replaces, so an account taken from the name alone would let a paste for one agent replace another's
    /// secret (a same-named agent in another profile, or the agent's own while its new identity isn't saved yet).
    pub fn store_pasted(
        keychain: &dyn Keychain,
        agent: &str,
        secret: &str,
    ) -> Result<Secret, String> {
        const TRIES: usize = 16;
        for _ in 0..TRIES {
            let suffix = uuid::Uuid::new_v4().simple().to_string();
            let item = Item {
                service: PASTED_SERVICE.into(),
                account: format!("{agent}-{}", &suffix[..4]),
            };
            if keychain.get(&item)?.is_none() {
                keychain.set(&item, secret)?;
                return Ok(Secret::Keychain {
                    service: item.service,
                    account: item.account,
                });
            }
        }
        Err(format!(
            "no free keychain account for {agent} after {TRIES} tries"
        ))
    }

    /// [`Secret::read`] on a blocking thread, since it reads a file or runs `security`.
    pub async fn read_apart(
        &self,
        home: Option<&str>,
        keychain: std::sync::Arc<dyn Keychain>,
    ) -> Result<String, String> {
        let (secret, home) = (self.clone(), home.map(str::to_owned));
        tokio::task::spawn_blocking(move || secret.read(home.as_deref(), keychain.as_ref()))
            .await
            .map_err(|error| error.to_string())?
    }
}

fn nonempty(secret: &str, named: &str) -> Result<String, String> {
    if secret.is_empty() {
        return Err(format!("{named} is empty"));
    }
    Ok(secret.to_owned())
}

/// The user's own GitHub credentials in an environment, which `gh` and other tools would act as.
const USERS_TOKENS: [&str; 2] = ["GH_TOKEN", "GITHUB_TOKEN"];

/// Makes the launch `environment` of an agent with an identity act as the identity only: the user's own tokens go,
/// and git reaches github.com as the identity (`git_as_identity`).
pub fn launch_as_identity(environment: &mut BTreeMap<String, String>) {
    for variable in USERS_TOKENS {
        environment.remove(variable);
    }
    git_as_identity(environment);
}

/// Makes the agent's git, in its launch `environment`, reach github.com as its identity: over HTTPS, whatever the
/// remote says, with credentials from the agent's `gh` shim (`debi gh auth git-credential`, which answers with the
/// identity's token for the repository git names). An SSH remote would otherwise go with the user's own key.
///
/// The rewrite covers the two forms GitHub hands out, `git@github.com:` and `ssh://git@github.com/`; others (a port,
/// another user name, `gist.github.com`) are left alone on purpose. It doesn't override the user's own rules that send
/// github.com to SSH: git applies one rewrite, the longest match (the first of equal ones, and the user's config comes
/// first), and a `pushInsteadOf` wins over it for a push. So with such a rule an HTTPS remote still goes over SSH, and
/// with a `pushInsteadOf` for `git@github.com:` so does an SSH remote's push.
///
/// Given through `GIT_CONFIG_*`, after any the user's environment gives, so no git config file holds it; the helpers
/// configured before it for github.com are reset. Without the shims (a launch from outside the bundle) there is no
/// helper to point at, and git is left as it is, never sent to HTTPS without one.
pub fn git_as_identity(environment: &mut BTreeMap<String, String>) {
    let Some(shims) = environment.get(crate::SHIMS).cloned() else {
        return;
    };
    let given: usize = environment
        .get("GIT_CONFIG_COUNT")
        .and_then(|count| count.parse().ok())
        .unwrap_or(0);
    let gh = format!("{shims}/gh").replace('\'', r"'\''");
    let entries = [
        ("credential.https://github.com.helper", String::new()),
        (
            "credential.https://github.com.helper",
            format!("!'{gh}' auth git-credential"),
        ),
        ("credential.https://github.com.useHttpPath", "true".into()),
        (
            "url.https://github.com/.insteadOf",
            "git@github.com:".into(),
        ),
        (
            "url.https://github.com/.insteadOf",
            "ssh://git@github.com/".into(),
        ),
    ];
    let count = given + entries.len();
    for (offset, (key, value)) in entries.into_iter().enumerate() {
        environment.insert(format!("GIT_CONFIG_KEY_{}", given + offset), key.into());
        environment.insert(format!("GIT_CONFIG_VALUE_{}", given + offset), value);
    }
    environment.insert("GIT_CONFIG_COUNT".into(), count.to_string());
}

/// What `gh` runs with for one repository's owner: the token, and the login it acts as.
#[derive(Clone)]
pub(crate) struct Acting {
    pub token: String,
    pub login: String,
}

impl std::fmt::Debug for Acting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Acting")
            .field("login", &self.login)
            .finish_non_exhaustive()
    }
}

struct Minted {
    acting: Acting,
    /// Unix milliseconds.
    expires: u64,
}

/// The tokens minted in this process, by App and owner, and the logins of tokens, by the token's hash.
#[derive(Default)]
struct Cache {
    /// By App and the repository owner it is installed for, which a validated `owner/name` names.
    installations: HashMap<(u64, String), Installation>,
    /// By App and installation.
    minted: HashMap<(u64, u64), Minted>,
    logins: HashMap<[u8; 32], String>,
}

#[derive(Clone)]
struct Installation {
    id: u64,
    slug: String,
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Who `identity`, whose secret is `secret`, acts as for the repository `repo` (`owner/name`) at `now` (Unix ms),
/// asking GitHub through `fetch` when the cache doesn't know. `stale` drops what the cache has for it first, after a
/// 401.
pub(crate) async fn acting(
    identity: &GitHubIdentity,
    repo: &str,
    fetch: &mut impl Fetch,
    secret: &str,
    now: u64,
    stale: bool,
) -> Result<Acting, String> {
    let result = match identity {
        GitHubIdentity::Token { .. } => token_login(fetch, secret, stale).await,
        GitHubIdentity::App { app_id, .. } => {
            if repo.is_empty() {
                return Err(
                    "a GitHub App acts per repository, and this names none: run it in a repository, or pass --repo"
                        .into(),
                );
            }
            // It goes into an API path, and the agent names it.
            let (owner, _) = repository(repo)
                .ok_or_else(|| format!("{repo:?} isn't a repository's owner/name"))?;
            minted(fetch, *app_id, secret, owner, repo, now, stale).await
        }
    };
    result.map_err(|error| redacted(&error, &[secret]))
}

/// `repo`'s owner and name, when it is one: `owner/name` as GitHub allows them, and nothing else.
pub(crate) fn repository(repo: &str) -> Option<(&str, &str)> {
    let (owner, name) = repo.split_once('/')?;
    let owner_ok =
        !owner.is_empty() && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let name_ok = !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    (owner_ok && name_ok).then_some((owner, name))
}

async fn token_login(fetch: &mut impl Fetch, token: &str, stale: bool) -> Result<Acting, String> {
    let hash: [u8; 32] = Sha256::digest(token.as_bytes()).into();
    let known = {
        let mut cache = cache().lock().unwrap();
        if stale {
            cache.logins.remove(&hash);
        }
        cache.logins.get(&hash).cloned()
    };
    let login = match known {
        Some(login) => login,
        None => {
            let answer = fetch.as_token("user", token).await?;
            let login = (answer.status == 200)
                .then(|| answer.body["login"].as_str().map(str::to_owned))
                .flatten()
                .ok_or_else(|| format!("GitHub refused the token: {}", refusal(&answer)))?;
            cache().lock().unwrap().logins.insert(hash, login.clone());
            login
        }
    };
    Ok(Acting {
        token: token.to_owned(),
        login,
    })
}

async fn minted(
    fetch: &mut impl Fetch,
    app_id: u64,
    key: &str,
    owner: &str,
    repo: &str,
    now: u64,
    stale: bool,
) -> Result<Acting, String> {
    let installed_for = (app_id, owner.to_owned());
    let known = {
        let mut cache = cache().lock().unwrap();
        if stale {
            if let Some(installation) = cache.installations.remove(&installed_for) {
                cache.minted.remove(&(app_id, installation.id));
            }
        }
        cache
            .installations
            .get(&installed_for)
            .cloned()
            .and_then(|installation| {
                let minted = cache.minted.get(&(app_id, installation.id))?;
                (now + RENEW_BEFORE * 1000 < minted.expires).then(|| minted.acting.clone())
            })
    };
    if let Some(acting) = known {
        return Ok(acting);
    }
    let jwt = jwt(app_id, key, now / 1000)?;
    let result = async {
        let installation = cache()
            .lock()
            .unwrap()
            .installations
            .get(&installed_for)
            .cloned();
        let installation = match installation {
            Some(installation) => installation,
            None => {
                let app = fetch.as_app("GET", "app", &jwt).await?;
                let slug = (app.status == 200)
                    .then(|| app.body["slug"].as_str().map(str::to_owned))
                    .flatten()
                    .ok_or_else(|| format!("GitHub refused the App's key: {}", refusal(&app)))?;
                let found = fetch
                    .as_app("GET", &format!("repos/{repo}/installation"), &jwt)
                    .await?;
                let id = (found.status == 200)
                    .then(|| found.body["id"].as_u64())
                    .flatten()
                    .ok_or_else(|| {
                        format!(
                            "the App {slug} isn't installed for {repo}: {}",
                            refusal(&found)
                        )
                    })?;
                let installation = Installation { id, slug };
                cache()
                    .lock()
                    .unwrap()
                    .installations
                    .insert(installed_for.clone(), installation.clone());
                installation
            }
        };
        let access = fetch
            .as_app(
                "POST",
                &format!("app/installations/{}/access_tokens", installation.id),
                &jwt,
            )
            .await?;
        let token = (access.status == 201)
            .then(|| access.body["token"].as_str().map(str::to_owned))
            .flatten()
            .ok_or_else(|| {
                format!(
                    "GitHub didn't mint a token for {}: {}",
                    installation.slug,
                    refusal(&access)
                )
            })?;
        let expires = access.body["expires_at"]
            .as_str()
            .and_then(crate::subscriptions::unix_ms)
            .ok_or("GitHub's token has no expiry")?;
        Ok::<_, String>((
            installation.id,
            Minted {
                acting: Acting {
                    token,
                    login: format!("{}[bot]", installation.slug),
                },
                expires,
            },
        ))
    }
    .await
    .map_err(|error| redacted(&error, &[&jwt]))?;
    let (installation, minted) = result;
    let acting = minted.acting.clone();
    cache()
        .lock()
        .unwrap()
        .minted
        .insert((app_id, installation), minted);
    Ok(acting)
}

/// A JWT the App `app_id` signs with `key` (PEM, PKCS#1 as GitHub gives it, or PKCS#8) at `now` (Unix seconds).
pub(crate) fn jwt(app_id: u64, key: &str, now: u64) -> Result<String, String> {
    let key = RsaPrivateKey::from_pkcs1_pem(key)
        .or_else(|_| RsaPrivateKey::from_pkcs8_pem(key))
        .map_err(|_| "the App's private key isn't an RSA key in PEM".to_owned())?;
    let encoded = |value: serde_json::Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let back = 60;
    let payload = format!(
        "{}.{}",
        encoded(serde_json::json!({"alg": "RS256", "typ": "JWT"})),
        encoded(serde_json::json!({
            "iat": now.saturating_sub(back),
            "exp": now.saturating_sub(back) + JWT_LIFE,
            "iss": app_id.to_string(),
        }))
    );
    let signature = SigningKey::<Sha256>::new(key)
        .sign(payload.as_bytes())
        .to_bytes();
    Ok(format!("{payload}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

/// `text` with whatever looks like a GitHub token (`ghp_…`, `ghs_…`, `github_pat_…`, …) or a JWT replaced, for what
/// another program said, whose secrets Devora doesn't know.
pub(crate) fn without_tokens(text: &str) -> String {
    const PREFIXES: [&str; 7] = ["github_pat_", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "eyJ"];
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.';
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((at, prefix)) = PREFIXES
        .iter()
        .filter_map(|prefix| rest.find(prefix).map(|at| (at, *prefix)))
        .min()
    {
        let starts_word = rest[..at].chars().next_back().is_none_or(|c| !word(c));
        let length = rest[at..]
            .find(|c: char| !word(c))
            .unwrap_or(rest.len() - at);
        let long_enough = length >= prefix.len() + 16;
        kept.push_str(&rest[..at]);
        kept.push_str(if starts_word && long_enough {
            "[redacted]"
        } else {
            &rest[at..at + length]
        });
        rest = &rest[at + length..];
    }
    kept + rest
}

/// `text` with each of `secrets` replaced, so that an error can be shown or logged.
pub(crate) fn redacted(text: &str, secrets: &[&str]) -> String {
    secrets
        .iter()
        .filter(|secret| secret.len() >= 8)
        .fold(text.to_owned(), |text, secret| {
            text.replace(secret, "[redacted]")
        })
}

/// What GitHub said of a refusal, or its status.
fn refusal(answer: &Answer) -> String {
    answer.body["message"]
        .as_str()
        .map_or_else(|| format!("HTTP {}", answer.status), str::to_owned)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use devora_platform::credentials::MemoryKeychain;
    use rsa::pkcs1v15::{Signature, VerifyingKey};
    use rsa::signature::Verifier;

    pub(crate) const KEY: &str = include_str!("../tests/support/test-app-key.pem");

    #[test]
    fn a_pasted_secret_gets_an_item_of_its_own_and_never_replaces_another() {
        let keychain = MemoryKeychain::default();
        let theirs = Item {
            service: PASTED_SERVICE.into(),
            account: "Builder".into(),
        };
        keychain.set(&theirs, "ghp_theirs").unwrap();
        let first = Secret::store_pasted(&keychain, "Builder", "ghp_first").unwrap();
        let second = Secret::store_pasted(&keychain, "Builder", "ghp_second").unwrap();
        let Secret::Keychain { service, account } = &first else {
            panic!("{first:?}")
        };
        assert_eq!(service, PASTED_SERVICE);
        assert!(
            account.starts_with("Builder-") && account.len() == "Builder-".len() + 4,
            "{account}"
        );
        assert_ne!(first, second);
        assert_eq!(first.read(None, &keychain).unwrap(), "ghp_first");
        assert_eq!(second.read(None, &keychain).unwrap(), "ghp_second");
        assert_eq!(
            keychain.get(&theirs).unwrap().as_deref(),
            Some("ghp_theirs")
        );
    }

    #[test]
    fn a_jwt_is_signed_by_the_apps_key_and_lives_two_minutes_from_a_minute_back() {
        let jwt = jwt(42, KEY, 1_000).unwrap();
        let parts: Vec<_> = jwt.split('.').collect();
        let claims: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(
            claims,
            serde_json::json!({"iat": 940, "exp": 1_060, "iss": "42"})
        );
        let public = RsaPrivateKey::from_pkcs1_pem(KEY).unwrap().to_public_key();
        let signature =
            Signature::try_from(URL_SAFE_NO_PAD.decode(parts[2]).unwrap().as_slice()).unwrap();
        VerifyingKey::<Sha256>::new(public)
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
            .unwrap();
        assert!(super::jwt(42, "not a key", 0).is_err());
    }

    #[test]
    fn a_secret_file_must_be_the_users_alone_and_a_keychain_item_must_exist() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("token");
        std::fs::write(&path, "  ghp_secret\n").unwrap();
        let file = Secret::File(path.display().to_string());
        let keychain = MemoryKeychain::default();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let refused = file.read(None, &keychain).unwrap_err();
        assert!(
            refused.contains("can be read by others (mode 644)"),
            "{refused}"
        );
        assert!(refused.contains("chmod 600"), "{refused}");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(file.read(None, &keychain).unwrap(), "ghp_secret");
        let home = directory.path().display().to_string();
        assert_eq!(
            Secret::File("~/token".into())
                .read(Some(&home), &keychain)
                .unwrap(),
            "ghp_secret"
        );
        assert!(Secret::File("token".into())
            .read(Some(&home), &keychain)
            .is_err());
        let fifo = directory.path().join("fifo");
        let made = std::ffi::CString::new(fifo.display().to_string()).unwrap();
        // SAFETY: a valid path.
        assert_eq!(unsafe { libc::mkfifo(made.as_ptr(), 0o600) }, 0);
        let refused = Secret::File(fifo.display().to_string())
            .read(None, &keychain)
            .unwrap_err();
        assert!(refused.contains("isn't a file"), "{refused}");

        let item = Secret::Keychain {
            service: "devora-github".into(),
            account: "Delta".into(),
        };
        assert!(item
            .read(None, &keychain)
            .unwrap_err()
            .contains("there is no"));
        keychain
            .set(
                &Item {
                    service: "devora-github".into(),
                    account: "Delta".into(),
                },
                "from the keychain",
            )
            .unwrap();
        assert_eq!(item.read(None, &keychain).unwrap(), "from the keychain");
    }

    #[test]
    fn an_identity_is_stored_as_where_its_secret_is() {
        let app = GitHubIdentity::App {
            app_id: 7,
            secret: Secret::Keychain {
                service: "s".into(),
                account: "a".into(),
            },
        };
        let stored = serde_json::to_value(&app).unwrap();
        assert_eq!(
            stored,
            serde_json::json!({"kind": "app", "app_id": 7, "secret": {"keychain": {"service": "s", "account": "a"}}})
        );
        assert_eq!(
            serde_json::from_value::<GitHubIdentity>(stored).unwrap(),
            app
        );
        let token = serde_json::json!({"kind": "token", "secret": {"file": "~/t"}});
        assert_eq!(
            serde_json::from_value::<GitHubIdentity>(token).unwrap(),
            GitHubIdentity::Token {
                secret: Secret::File("~/t".into())
            }
        );
    }

    /// GitHub as minting asks it: the App (only for a JWT its key signed), its installation for `o`, and tokens that
    /// live an hour, numbered as they are minted; a token's login.
    struct Minting {
        minted: u32,
        asked: Vec<String>,
    }

    impl Fetch for Minting {
        async fn get(&mut self, _: &str, _: Option<&str>) -> Result<Answer, String> {
            unreachable!("minting asks as the App or as a token")
        }

        async fn as_token(&mut self, path: &str, token: &str) -> Result<Answer, String> {
            self.asked.push(format!("{path} as {token}"));
            Ok(answer(200, serde_json::json!({"login": "alice"})))
        }

        async fn as_app(&mut self, method: &str, path: &str, jwt: &str) -> Result<Answer, String> {
            self.asked.push(format!("{method} {path}"));
            let public = RsaPrivateKey::from_pkcs1_pem(KEY).unwrap().to_public_key();
            let (signed, signature) = jwt.rsplit_once('.').unwrap();
            let signature =
                Signature::try_from(URL_SAFE_NO_PAD.decode(signature).unwrap().as_slice()).unwrap();
            if VerifyingKey::<Sha256>::new(public)
                .verify(signed.as_bytes(), &signature)
                .is_err()
            {
                return Ok(answer(
                    401,
                    serde_json::json!({"message": "A JSON web token could not be decoded"}),
                ));
            }
            Ok(match (method, path) {
                ("GET", "app") => answer(200, serde_json::json!({"slug": "helper"})),
                ("GET", "repos/o/r/installation") => answer(200, serde_json::json!({"id": 99})),
                ("GET", _) => answer(404, serde_json::json!({"message": "Not Found"})),
                ("POST", "app/installations/99/access_tokens") => {
                    self.minted += 1;
                    answer(
                        201,
                        serde_json::json!({"token": format!("ghs_minted_{}", self.minted), "expires_at": "2026-12-01T10:00:00Z"}),
                    )
                }
                _ => unreachable!("{method} {path}"),
            })
        }
    }

    fn answer(status: u16, body: serde_json::Value) -> Answer {
        Answer {
            status,
            headers: Default::default(),
            body,
        }
    }

    // One token per App and owner, kept until five minutes before it expires, and minted again at once after a 401.
    #[tokio::test]
    async fn an_apps_token_is_minted_once_per_owner_kept_until_near_its_expiry_and_after_a_401_minted_again(
    ) {
        // A unique App ID, since the cache is the process's.
        let app = GitHubIdentity::App {
            app_id: 9_001,
            secret: Secret::File(String::new()),
        };
        let mut github = Minting {
            minted: 0,
            asked: vec![],
        };
        let at = |time: &str| crate::subscriptions::unix_ms(time).unwrap();
        let acting = acting(
            &app,
            "o/r",
            &mut github,
            KEY,
            at("2026-12-01T09:00:00Z"),
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            (acting.token.as_str(), acting.login.as_str()),
            ("ghs_minted_1", "helper[bot]")
        );
        assert_eq!(
            github.asked,
            [
                "GET app",
                "GET repos/o/r/installation",
                "POST app/installations/99/access_tokens"
            ]
        );
        let kept = super::acting(
            &app,
            "o/r",
            &mut github,
            KEY,
            at("2026-12-01T09:54:00Z"),
            false,
        )
        .await
        .unwrap();
        assert_eq!(kept.token, "ghs_minted_1");
        assert_eq!(github.asked.len(), 3, "the cached token answers");
        let renewed = super::acting(
            &app,
            "o/r",
            &mut github,
            KEY,
            at("2026-12-01T09:56:00Z"),
            false,
        )
        .await
        .unwrap();
        assert_eq!(renewed.token, "ghs_minted_2");
        let refused = super::acting(
            &app,
            "o/r",
            &mut github,
            KEY,
            at("2026-12-01T09:57:00Z"),
            true,
        )
        .await
        .unwrap();
        assert_eq!(refused.token, "ghs_minted_3");
        let asked = github.asked.len();
        for steering in [
            "x/../../app/installations/1?",
            "o",
            "o/r/extra",
            "o/r?per_page=1",
            "../r",
        ] {
            let refused = super::acting(
                &app,
                steering,
                &mut github,
                KEY,
                at("2026-12-01T09:57:00Z"),
                false,
            )
            .await
            .unwrap_err();
            assert!(
                refused.contains("isn't a repository's owner/name"),
                "{refused}"
            );
        }
        assert_eq!(github.asked.len(), asked, "nothing was asked for them");
        let elsewhere = super::acting(
            &app,
            "p/q",
            &mut github,
            KEY,
            at("2026-12-01T09:57:00Z"),
            false,
        )
        .await
        .unwrap_err();
        assert!(
            elsewhere.contains("the App helper isn't installed for p/q: Not Found"),
            "{elsewhere}"
        );
    }

    #[tokio::test]
    async fn a_tokens_login_is_asked_once_and_a_wrong_key_is_refused_without_saying_the_secret() {
        let mut github = Minting {
            minted: 0,
            asked: vec![],
        };
        let token = GitHubIdentity::Token {
            secret: Secret::File(String::new()),
        };
        for _ in 0..2 {
            let acting = acting(
                &token,
                "o/r",
                &mut github,
                "ghp_unique_to_this_test",
                0,
                false,
            )
            .await
            .unwrap();
            assert_eq!(acting.login, "alice");
        }
        assert_eq!(github.asked, ["user as ghp_unique_to_this_test"]);
        let other = include_str!("../tests/support/test-app-key.pem").replace("MII", "MIJ");
        let app = GitHubIdentity::App {
            app_id: 9_002,
            secret: Secret::File(String::new()),
        };
        let refused = acting(&app, "o/r", &mut github, &other, 0, false)
            .await
            .unwrap_err();
        assert!(!refused.contains("PRIVATE KEY"), "{refused}");
    }

    #[test]
    fn git_as_identity_follows_the_users_own_git_config_entries_and_needs_the_shims() {
        let mut environment = BTreeMap::from([("GIT_CONFIG_COUNT".to_owned(), "1".to_owned())]);
        git_as_identity(&mut environment);
        assert_eq!(
            environment.len(),
            1,
            "no shims, no helper: neither it nor the rewrite to HTTPS"
        );
        environment.insert(crate::SHIMS.into(), "/Apps/It's/agent-shims".into());
        git_as_identity(&mut environment);
        assert_eq!(environment["GIT_CONFIG_COUNT"], "6");
        assert_eq!(
            environment["GIT_CONFIG_KEY_1"],
            "credential.https://github.com.helper"
        );
        assert_eq!(environment["GIT_CONFIG_VALUE_1"], "");
        assert_eq!(
            environment["GIT_CONFIG_VALUE_2"],
            r"!'/Apps/It'\''s/agent-shims/gh' auth git-credential"
        );
        assert_eq!(
            environment["GIT_CONFIG_KEY_3"],
            "credential.https://github.com.useHttpPath"
        );
        assert_eq!(
            [4, 5].map(|n| (
                environment[&format!("GIT_CONFIG_KEY_{n}")].as_str(),
                environment[&format!("GIT_CONFIG_VALUE_{n}")].as_str()
            )),
            [
                ("url.https://github.com/.insteadOf", "git@github.com:"),
                ("url.https://github.com/.insteadOf", "ssh://git@github.com/")
            ]
        );
    }

    #[test]
    fn what_looks_like_a_token_or_a_jwt_is_redacted_and_ordinary_words_are_not() {
        assert_eq!(
            without_tokens("push failed: https://x-access-token:ghs_abcdefghijklmnop1234@github.com/o/r and eyJhbGciOiJSUzI1NiJ9.eyJpc3MiOiI0MiJ9.c2lnbmF0dXJlc2ln"),
            "push failed: https://x-access-token:[redacted]@github.com/o/r and [redacted]"
        );
        assert_eq!(
            without_tokens("ghp_ is a prefix; myghp_abcdefghijklmnopqrst"),
            "ghp_ is a prefix; myghp_abcdefghijklmnopqrst"
        );
    }

    #[test]
    fn redaction_replaces_every_secret() {
        assert_eq!(
            redacted(
                "gh said ghs_abcdefgh and ghs_abcdefgh",
                &["ghs_abcdefgh", "short"]
            ),
            "gh said [redacted] and [redacted]"
        );
    }
}
