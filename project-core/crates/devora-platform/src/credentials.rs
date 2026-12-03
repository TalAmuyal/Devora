//! Secrets in the macOS keychain, as generic-password items named by a service and an account, byte-compatible with
//! how Debi reads them (the Go `credentials` package via `go-keyring`). For now, Devora is macOS-only, so we shell out
//! to `/usr/bin/security` exactly as `go-keyring` does: an item stored here is therefore readable by `debi` and vice
//! versa, and its ACL trusts `/usr/bin/security` for both, so neither side triggers an access prompt. An item another
//! app made makes macOS ask once.
//!
//! Every keychain secret goes through one [`Keychain`] ([`keychain`]): the Asana API token (service `devora-asana`,
//! the login's account, the same convention as `project-debi/internal/credentials`) and an agent's GitHub identity.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use std::collections::BTreeMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

const SECURITY_BIN: &str = "/usr/bin/security";
const ASANA_SERVICE: &str = "devora-asana";

/// A generic-password item of the keychain.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Item {
    pub service: String,
    pub account: String,
}

impl Item {
    /// The item of `service` for the user's login account, as Debi names its items.
    pub fn for_login(service: &str) -> Result<Self, String> {
        Ok(Self {
            service: service.into(),
            account: account()?,
        })
    }
}

/// The keychain's secrets, by item. Tests use memory, so they never inspect or mutate the login keychain.
pub trait Keychain: Send + Sync {
    /// The item's secret, or `None` when there is none.
    fn get(&self, item: &Item) -> Result<Option<String>, String>;
    /// Stores (or replaces) the item's secret, trimmed; an empty one is refused.
    fn set(&self, item: &Item, secret: &str) -> Result<(), String>;
    /// Removes the item; succeeds when there is none.
    fn clear(&self, item: &Item) -> Result<(), String>;
}

/// The process's keychain: memory in a test run (`DEVORA_TEST_MODE=1`, which both acceptance harnesses launch with),
/// else the login keychain.
pub fn keychain() -> Arc<dyn Keychain> {
    static KEYCHAIN: OnceLock<Arc<dyn Keychain>> = OnceLock::new();
    Arc::clone(KEYCHAIN.get_or_init(|| {
        if cfg!(test) || std::env::var("DEVORA_TEST_MODE").as_deref() == Ok("1") {
            Arc::new(MemoryKeychain::default())
        } else {
            Arc::new(SystemKeychain)
        }
    }))
}

#[derive(Default)]
pub struct MemoryKeychain(Mutex<BTreeMap<Item, String>>);

impl Keychain for MemoryKeychain {
    fn get(&self, item: &Item) -> Result<Option<String>, String> {
        Ok(self.0.lock().map_err(|e| e.to_string())?.get(item).cloned())
    }

    fn set(&self, item: &Item, secret: &str) -> Result<(), String> {
        let secret = nonempty(secret)?;
        self.0
            .lock()
            .map_err(|e| e.to_string())?
            .insert(item.clone(), secret.into());
        Ok(())
    }

    fn clear(&self, item: &Item) -> Result<(), String> {
        self.0.lock().map_err(|e| e.to_string())?.remove(item);
        Ok(())
    }
}

struct SystemKeychain;

impl Keychain for SystemKeychain {
    fn get(&self, item: &Item) -> Result<Option<String>, String> {
        read_keychain(item)
    }
    fn set(&self, item: &Item, secret: &str) -> Result<(), String> {
        write_keychain(item, secret)
    }
    fn clear(&self, item: &Item) -> Result<(), String> {
        remove_keychain(item)
    }
}

fn nonempty(secret: &str) -> Result<&str, String> {
    let secret = secret.trim();
    if secret.is_empty() {
        return Err("the secret must not be empty".into());
    }
    Ok(secret)
}

/// The shared user's credential, independent of which profile's settings card is open.
/// UI hosts can inject a store; tests use memory so they never inspect or mutate the login keychain.
pub trait TokenStore: Send + Sync {
    fn get(&self) -> Result<Option<String>, String>;
    fn set(&self, token: &str) -> Result<(), String>;
    fn clear(&self) -> Result<(), String>;
}

#[derive(Default)]
pub struct MemoryTokenStore(Mutex<Option<String>>);

impl TokenStore for MemoryTokenStore {
    fn get(&self) -> Result<Option<String>, String> {
        Ok(self.0.lock().map_err(|e| e.to_string())?.clone())
    }

    fn set(&self, token: &str) -> Result<(), String> {
        let token = token.trim();
        if token.is_empty() {
            return Err("the token must not be empty".into());
        }
        *self.0.lock().map_err(|e| e.to_string())? = Some(token.into());
        Ok(())
    }

    fn clear(&self) -> Result<(), String> {
        *self.0.lock().map_err(|e| e.to_string())? = None;
        Ok(())
    }
}

/// The Asana token's item on the process's keychain.
struct AsanaTokenStore(Arc<dyn Keychain>);

impl TokenStore for AsanaTokenStore {
    fn get(&self) -> Result<Option<String>, String> {
        self.0.get(&Item::for_login(ASANA_SERVICE)?)
    }
    fn set(&self, token: &str) -> Result<(), String> {
        self.0.set(&Item::for_login(ASANA_SERVICE)?, token)
    }
    fn clear(&self) -> Result<(), String> {
        self.0.clear(&Item::for_login(ASANA_SERVICE)?)
    }
}

/// The Asana token's store for the process, so both UI scopes see the same token.
pub fn token_store() -> Arc<dyn TokenStore> {
    Arc::new(AsanaTokenStore(keychain()))
}

/// `go-keyring` base64-encodes secrets behind this prefix so multi-line / non-ASCII values survive the keychain round-trip; we write and read the same format for full interop.
const BASE64_PREFIX: &str = "go-keyring-base64:";
/// A legacy `go-keyring` hex-encoding prefix, decoded on read for completeness.
const HEX_PREFIX: &str = "go-keyring-encoded:";

/// Resolves the keychain account the way Debi's `credentials` package does: `$USER`, else the system login name (via `id -un`, which resolves the same `getpwuid` entry as Go's `user.Current`).
fn account() -> Result<String, String> {
    if let Ok(user) = std::env::var("USER") {
        if !user.is_empty() {
            return Ok(user);
        }
    }
    let out = Command::new("/usr/bin/id")
        .arg("-un")
        .output()
        .map_err(|e| format!("failed to resolve current user: {e}"))?;
    if !out.status.success() {
        return Err("failed to resolve current user via `id -un`".to_string());
    }
    let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if name.is_empty() {
        return Err("could not determine current user".to_string());
    }
    Ok(name)
}

/// Quotes a token for the `security -i` command line, mirroring `go-keyring`'s shell escaping: wrap in single quotes, escaping any embedded single quote as `'\''`.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Decodes a value read from the keychain, mirroring `go-keyring`'s `Get`: strip and decode the base64 / hex prefix if present, otherwise return the value verbatim.
fn decode_secret(raw: &str) -> Result<String, String> {
    if let Some(rest) = raw.strip_prefix(BASE64_PREFIX) {
        let bytes = BASE64
            .decode(rest)
            .map_err(|e| format!("failed to decode keychain secret: {e}"))?;
        return String::from_utf8(bytes)
            .map_err(|e| format!("keychain secret is not valid UTF-8: {e}"));
    }
    if let Some(rest) = raw.strip_prefix(HEX_PREFIX) {
        let bytes = decode_hex(rest)?;
        return String::from_utf8(bytes)
            .map_err(|e| format!("keychain secret is not valid UTF-8: {e}"));
    }
    Ok(raw.to_string())
}

fn decode_hex(s: &str) -> Result<Vec<u8>, String> {
    if !s.len().is_multiple_of(2) {
        return Err("invalid hex-encoded keychain secret".to_string());
    }
    (0..s.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&s[i..i + 2], 16)
                .map_err(|e| format!("invalid hex-encoded keychain secret: {e}"))
        })
        .collect()
}

/// Returns the stored Asana token, or `None` when no token is stored.
pub fn get_asana_token() -> Result<Option<String>, String> {
    token_store().get()
}

fn read_keychain(item: &Item) -> Result<Option<String>, String> {
    let out = Command::new(SECURITY_BIN)
        .args([
            "find-generic-password",
            "-wa",
            &item.account,
            "-s",
            &item.service,
        ])
        .output()
        .map_err(|e| format!("failed to run security: {e}"))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("could not be found") {
            return Ok(None);
        }
        return Err(format!("keychain read failed: {}", stderr.trim()));
    }

    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let token = decode_secret(&raw)?;
    Ok((!token.is_empty()).then_some(token))
}

/// Whether an Asana token is currently stored.
pub fn asana_token_present() -> Result<bool, String> {
    Ok(get_asana_token()?.is_some())
}

/// Stores (or replaces) the Asana token in the keychain.
pub fn set_asana_token(token: &str) -> Result<(), String> {
    token_store().set(token)
}

/// Mirrors `go-keyring`'s `Set`: feed the `add-generic-password` command on stdin (so the secret never appears in the
/// process list) and store it base64-encoded behind the well-known prefix.
fn write_keychain(item: &Item, secret: &str) -> Result<(), String> {
    let secret = nonempty(secret)?;
    let encoded = format!("{BASE64_PREFIX}{}", BASE64.encode(secret.as_bytes()));
    let command = format!(
        "add-generic-password -U -s {} -a {} -w {}\n",
        shell_quote(&item.service),
        shell_quote(&item.account),
        shell_quote(&encoded),
    );
    fits_security(&command)?;

    let mut child = Command::new(SECURITY_BIN)
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to run security: {e}"))?;
    {
        let mut stdin = child.stdin.take().ok_or("failed to open security stdin")?;
        stdin
            .write_all(command.as_bytes())
            .map_err(|e| format!("failed to send command to security: {e}"))?;
    } // drop stdin so `security -i` stops reading and runs the command

    let out = child
        .wait_with_output()
        .map_err(|e| format!("security failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "failed to store the secret in the keychain: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

/// The longest command line `security -i` reads whole; past it, the line (and the secret) would be cut.
const SECURITY_LINE: usize = 4000;

/// Refuses a command `security -i` couldn't read whole, rather than store a secret cut short.
fn fits_security(command: &str) -> Result<(), String> {
    if command.len() > SECURITY_LINE {
        return Err(format!(
            "the secret is too long for the keychain's `security` tool to store ({} bytes once encoded, at most \
             {SECURITY_LINE}); keep it in a file instead",
            command.len()
        ));
    }
    Ok(())
}

/// Removes the stored Asana token. Idempotent: succeeds even when no token is stored.
pub fn clear_asana_token() -> Result<(), String> {
    token_store().clear()
}

fn remove_keychain(item: &Item) -> Result<(), String> {
    let out = Command::new(SECURITY_BIN)
        .args([
            "delete-generic-password",
            "-a",
            &item.account,
            "-s",
            &item.service,
        ])
        .output()
        .map_err(|e| format!("failed to run security: {e}"))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("could not be found") {
            return Ok(());
        }
        return Err(format!("keychain delete failed: {}", stderr.trim()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_memory_store_trims_replaces_and_clears_without_system_commands() {
        let store = MemoryTokenStore::default();
        assert_eq!(store.get().unwrap(), None);
        store.set("  first-token  ").unwrap();
        assert_eq!(store.get().unwrap().as_deref(), Some("first-token"));
        assert!(store.set(" \n ").is_err());
        assert_eq!(store.get().unwrap().as_deref(), Some("first-token"));
        store.set("replacement").unwrap();
        assert_eq!(store.get().unwrap().as_deref(), Some("replacement"));
        store.clear().unwrap();
        store.clear().unwrap();
        assert_eq!(store.get().unwrap(), None);
    }

    #[test]
    fn a_memory_keychain_keeps_each_item_apart_and_trims_refuses_and_clears() {
        let keychain = MemoryKeychain::default();
        let item = |service: &str| Item {
            service: service.into(),
            account: "me".into(),
        };
        keychain.set(&item("a"), " one\n").unwrap();
        keychain.set(&item("b"), "two").unwrap();
        assert!(keychain.set(&item("a"), " \n ").is_err());
        assert_eq!(keychain.get(&item("a")).unwrap().as_deref(), Some("one"));
        assert_eq!(keychain.get(&item("b")).unwrap().as_deref(), Some("two"));
        keychain.clear(&item("a")).unwrap();
        keychain.clear(&item("a")).unwrap();
        assert_eq!(keychain.get(&item("a")).unwrap(), None);
        assert_eq!(keychain.get(&item("b")).unwrap().as_deref(), Some("two"));
    }

    #[test]
    fn a_secret_security_would_cut_is_refused_and_a_github_app_key_fits() {
        let command = |secret: &str| {
            format!(
                "add-generic-password -U -s 'devora-github' -a 'An agent' -w '{BASE64_PREFIX}{}'\n",
                BASE64.encode(secret)
            )
        };
        // GitHub's App keys are 2048-bit RSA: about 1.7 KB of PEM.
        assert!(fits_security(&command(&"k".repeat(1700))).is_ok());
        let refused = fits_security(&command(&"k".repeat(3300))).unwrap_err();
        assert!(refused.contains("keep it in a file instead"), "{refused}");
    }

    #[test]
    fn test_decode_secret_base64_prefix() {
        let encoded = format!("{BASE64_PREFIX}{}", BASE64.encode(b"asana-tok/123:abc"));
        assert_eq!(decode_secret(&encoded).unwrap(), "asana-tok/123:abc");
    }

    #[test]
    fn test_decode_secret_hex_prefix() {
        // "hi" = 0x68 0x69
        assert_eq!(decode_secret("go-keyring-encoded:6869").unwrap(), "hi");
    }

    #[test]
    fn test_decode_secret_raw_passthrough() {
        // A token written raw (e.g. via `security add-generic-password -w`) has no prefix.
        assert_eq!(decode_secret("plain-token").unwrap(), "plain-token");
    }

    #[test]
    fn test_decode_secret_rejects_bad_base64() {
        assert!(decode_secret("go-keyring-base64:not valid!!").is_err());
    }

    #[test]
    fn test_shell_quote_escapes_single_quotes() {
        assert_eq!(shell_quote("ab'c"), r"'ab'\''c'");
        assert_eq!(shell_quote("plain"), "'plain'");
    }

    #[test]
    fn test_account_prefers_user_env() {
        // account() returns $USER when set; we only read it, never mutate the global.
        if let Ok(user) = std::env::var("USER") {
            if !user.is_empty() {
                assert_eq!(account().unwrap(), user);
            }
        }
    }
}
