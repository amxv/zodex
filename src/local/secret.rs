use std::fmt;
#[cfg(target_os = "linux")]
use std::fs;
#[cfg(target_os = "linux")]
use std::io::Write as _;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[cfg(target_os = "macos")]
use std::{
    env, fs,
    io::Write as _,
    os::unix::fs::{MetadataExt as _, PermissionsExt as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use anyhow::Context as _;
use anyhow::{Result, bail};

const MAX_RUNTIME_KEY_BYTES: usize = 16 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub struct RuntimeKey(String);

impl RuntimeKey {
    pub fn new(raw: impl Into<String>) -> Result<Self> {
        let raw = raw.into();
        if raw.is_empty() {
            bail!("OpenAI tunnel runtime key must not be empty");
        }
        if raw.len() > MAX_RUNTIME_KEY_BYTES {
            bail!("OpenAI tunnel runtime key is unexpectedly large");
        }
        if raw.contains('\0') || raw.contains('\n') || raw.contains('\r') {
            bail!("OpenAI tunnel runtime key must be a single line");
        }
        Ok(Self(raw))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RuntimeKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("RuntimeKey(<redacted>)")
    }
}

pub trait RuntimeKeyStore: Send + Sync {
    fn get(&self) -> Result<Option<RuntimeKey>>;
    fn set(&self, key: &RuntimeKey) -> Result<()>;
    fn delete(&self) -> Result<()>;
}

#[cfg(target_os = "macos")]
pub struct MacKeychainRuntimeKeyStore;

#[cfg(target_os = "windows")]
pub struct WindowsCredentialRuntimeKeyStore;

#[cfg(target_os = "linux")]
pub struct LinuxFileRuntimeKeyStore {
    path: PathBuf,
}

#[cfg(target_os = "linux")]
impl LinuxFileRuntimeKeyStore {
    pub fn new(paths: &super::LocalPaths) -> Self {
        Self {
            path: paths.runtime_key_file(),
        }
    }
}

/// The helper of an install from before 1.3.1, beside its CLI.
#[cfg(target_os = "macos")]
const OLD_KEYCHAIN_BROKER: &str = "zodex-keychain-v1";
/// The helper a new install uses. Never change it: the login Keychain gives
/// the key only to the exact helper that stored it.
#[cfg(target_os = "macos")]
const KEYCHAIN_BROKER: &str = "zodex-keychain-v1-cb79dd24";

// The login Keychain associates the secret with the helper's *code hash*, not
// merely with its signer or its place, and a helper serves only a `zodex` in its
// own folder. So every helper Zodex ever published ships unchanged beside the
// CLI in Zodex.app (apps/keychain-helper/published), and an install that moved
// into the app keeps using the one it had: scripts/install.sh records its name
// in the `keychain-helper` settings file. Future protocols must use a different
// file name and an explicit migration.
#[cfg(target_os = "macos")]
fn mac_keychain_broker_path() -> Result<PathBuf> {
    let operator = env::current_exe()?
        .canonicalize()
        .context("failed to resolve Zodex executable")?;
    let recorded = super::LocalPaths::discover()?.keychain_helper_file();
    mac_keychain_broker_path_for(&operator, &recorded)
}

#[cfg(target_os = "macos")]
fn mac_keychain_broker_path_for(operator: &Path, recorded: &Path) -> Result<PathBuf> {
    let folder = operator
        .parent()
        .context("Zodex executable has no parent directory")?;
    let old = folder.join(OLD_KEYCHAIN_BROKER);
    let broker = if fs::symlink_metadata(&old).is_ok() {
        old
    } else {
        let name = match fs::read_to_string(recorded) {
            Ok(name) => name.trim().to_owned(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                KEYCHAIN_BROKER.to_owned()
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to read {}", recorded.display()));
            }
        };
        // Another helper would not find the key, or make macOS ask for the
        // login password, so never fall back to one.
        let known = name
            .strip_prefix("zodex-keychain-v1-")
            .is_some_and(|id| id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit()));
        if !known {
            bail!("{} does not name a Keychain helper", recorded.display());
        }
        folder.join(name)
    };
    validate_mac_keychain_broker(&broker).context(
        "Zodex's stable Keychain helper is missing; reinstall Zodex using the official installer",
    )?;
    Ok(broker)
}

#[cfg(target_os = "macos")]
fn validate_mac_keychain_broker(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("Keychain broker {} is missing", path.display()))?;
    if !metadata.file_type().is_file()
        || metadata.uid() != unsafe { nix::libc::geteuid() }
        || metadata.permissions().mode() & 0o111 == 0
        || metadata.permissions().mode() & 0o022 != 0
    {
        bail!(
            "Keychain broker must be an executable regular file owned by this user, not a link or writable by other users"
        );
    }
    let status = Command::new("/usr/bin/codesign")
        .arg("--verify")
        .arg("--strict")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("failed to verify Keychain broker signature")?;
    if !status.success() {
        bail!("Keychain broker signature is invalid; refusing to use a modified credential reader");
    }
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod broker_choice_tests {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt as _, symlink},
        path::Path,
    };

    use super::{KEYCHAIN_BROKER, OLD_KEYCHAIN_BROKER, mac_keychain_broker_path_for};

    fn helper(path: &Path) {
        // Apple's own binaries serve only as code-signed fixtures; this test
        // never runs them and never accesses Keychain.
        fs::copy("/bin/echo", path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn an_install_keeps_the_helper_that_stored_its_key() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Zodex.app/Contents/Helpers");
        fs::create_dir_all(&folder).unwrap();
        let operator = folder.join("zodex");
        let recorded = temp.path().join("keychain-helper");
        let other = "zodex-keychain-v1-dbd03fa9";
        for name in [KEYCHAIN_BROKER, other] {
            helper(&folder.join(name));
        }
        let choose = || mac_keychain_broker_path_for(&operator, &recorded);
        assert_eq!(choose().unwrap(), folder.join(KEYCHAIN_BROKER));
        fs::write(&recorded, format!("{other}\n")).unwrap();
        assert_eq!(choose().unwrap(), folder.join(other));
        // Never another helper than the recorded one.
        for bad in ["zodex-keychain-v1-00000000", "../../evil", ""] {
            fs::write(&recorded, bad).unwrap();
            assert!(choose().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn an_install_that_has_not_moved_uses_the_helper_beside_it() {
        let temp = tempfile::tempdir().unwrap();
        let operator = temp.path().join("zodex");
        let recorded = temp.path().join("keychain-helper");
        let old = temp.path().join(OLD_KEYCHAIN_BROKER);
        helper(&old);
        assert_eq!(
            mac_keychain_broker_path_for(&operator, &recorded).unwrap(),
            old
        );
        fs::rename(&old, temp.path().join("elsewhere")).unwrap();
        symlink(temp.path().join("elsewhere"), &old).unwrap();
        assert!(mac_keychain_broker_path_for(&operator, &recorded).is_err());
    }
}

#[cfg(target_os = "macos")]
fn mac_keychain_broker_call(action: &str, input: Option<&[u8]>) -> Result<Vec<u8>> {
    let path = mac_keychain_broker_path()?;
    let mut child = Command::new(path)
        .arg(action)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to start stable Zodex Keychain broker")?;
    if let Some(input) = input
        && let Some(mut stdin) = child.stdin.take()
    {
        stdin
            .write_all(input)
            .context("failed to send tunnel credential to Keychain broker")?;
    }
    let result = child.wait_with_output()?;
    if !result.status.success() {
        let detail = String::from_utf8_lossy(&result.stderr);
        bail!(
            "Zodex Keychain broker denied {action}: {}",
            detail.chars().take(400).collect::<String>().trim()
        );
    }
    Ok(result.stdout)
}

// Keep the legacy item intact until migration succeeds. Do not export the key,
// change the Keychain ACL to allow all applications, or silently swallow a
// failed write and keep re-prompting on every startup.
#[cfg(test)]
fn get_or_migrate_runtime_key(
    current: &dyn RuntimeKeyStore,
    legacy: &dyn RuntimeKeyStore,
) -> Result<Option<RuntimeKey>> {
    if let Some(key) = current.get()? {
        return Ok(Some(key));
    }
    let Some(key) = legacy.get()? else {
        return Ok(None);
    };
    current
        .set(&key)
        .context("failed to migrate OpenAI tunnel runtime key into the updated Keychain item")?;
    Ok(Some(key))
}

#[cfg(test)]
fn delete_current_and_legacy_runtime_keys(
    current: &dyn RuntimeKeyStore,
    legacy: &dyn RuntimeKeyStore,
) -> Result<()> {
    // Do not stop at the first error; leaving either copy behind after a
    // credential reset would retain a usable tunnel credential.
    let current_result = current.delete();
    let legacy_result = legacy.delete();
    current_result.and(legacy_result)
}

#[cfg(target_os = "macos")]
impl RuntimeKeyStore for MacKeychainRuntimeKeyStore {
    fn get(&self) -> Result<Option<RuntimeKey>> {
        let response = mac_keychain_broker_call("get", None)?;
        if response == b"0\n" {
            return Ok(None);
        }
        let value = response
            .strip_prefix(b"1\n")
            .context("Keychain broker returned an invalid credential response")?;
        Ok(Some(RuntimeKey::new(String::from_utf8(value.to_vec())?)?))
    }

    fn set(&self, key: &RuntimeKey) -> Result<()> {
        if mac_keychain_broker_call("set", Some(key.expose().as_bytes()))? != b"ok\n" {
            bail!("Keychain broker returned an invalid storage acknowledgement");
        }
        Ok(())
    }

    fn delete(&self) -> Result<()> {
        if mac_keychain_broker_call("delete", None)? != b"ok\n" {
            bail!("Keychain broker returned an invalid delete acknowledgement");
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
impl WindowsCredentialRuntimeKeyStore {
    const SERVICE: &'static str = "com.amxv.zodex.local";
    const ACCOUNT: &'static str = "openai-tunnel-runtime-key";

    fn entry() -> Result<keyring::Entry> {
        keyring::Entry::new(Self::SERVICE, Self::ACCOUNT)
            .context("failed to open Windows Credential Manager entry for Zodex Local")
    }
}

#[cfg(target_os = "windows")]
impl RuntimeKeyStore for WindowsCredentialRuntimeKeyStore {
    fn get(&self) -> Result<Option<RuntimeKey>> {
        match Self::entry()?.get_password() {
            Ok(value) => Ok(Some(RuntimeKey::new(value)?)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error).context(
                "failed to read OpenAI tunnel runtime key from Windows Credential Manager",
            ),
        }
    }

    fn set(&self, key: &RuntimeKey) -> Result<()> {
        Self::entry()?
            .set_password(key.expose())
            .context("failed to store OpenAI tunnel runtime key in Windows Credential Manager")
    }

    fn delete(&self) -> Result<()> {
        match Self::entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error).context(
                "failed to remove OpenAI tunnel runtime key from Windows Credential Manager",
            ),
        }
    }
}

#[cfg(target_os = "linux")]
impl RuntimeKeyStore for LinuxFileRuntimeKeyStore {
    fn get(&self) -> Result<Option<RuntimeKey>> {
        if !self.path.exists() {
            return Ok(None);
        }
        super::private_fs::verify_user_only_file(&self.path)?;
        let value = fs::read_to_string(&self.path).with_context(|| {
            format!(
                "failed to read OpenAI tunnel runtime key from {}",
                self.path.display()
            )
        })?;
        Ok(Some(RuntimeKey::new(value)?))
    }

    fn set(&self, key: &RuntimeKey) -> Result<()> {
        let parent = self
            .path
            .parent()
            .context("Linux runtime-key path has no parent")?;
        fs::create_dir_all(parent).with_context(|| {
            format!(
                "failed to create Linux credential directory {}",
                parent.display()
            )
        })?;
        super::private_fs::set_user_only_directory(parent)?;

        let mut temp = tempfile::NamedTempFile::new_in(parent)
            .context("failed to create temporary Linux runtime-key file")?;
        super::private_fs::set_user_only_file(temp.path())?;
        temp.write_all(key.expose().as_bytes())
            .context("failed to write Linux runtime-key file")?;
        temp.as_file()
            .sync_all()
            .context("failed to sync Linux runtime-key file")?;
        temp.persist(&self.path)
            .map_err(|error| error.error)
            .with_context(|| {
                format!(
                    "failed to persist OpenAI tunnel runtime key at {}",
                    self.path.display()
                )
            })?;
        super::private_fs::set_user_only_file(&self.path)?;
        Ok(())
    }

    fn delete(&self) -> Result<()> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error).with_context(|| {
                format!(
                    "failed to remove OpenAI tunnel runtime key from {}",
                    self.path.display()
                )
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::RuntimeKey;

    #[test]
    fn runtime_key_debug_is_always_redacted() {
        let secret = RuntimeKey::new("sk-secret-fixture").unwrap();
        let debug = format!("{secret:?}");
        assert_eq!(debug, "RuntimeKey(<redacted>)");
        assert!(!debug.contains("sk-secret-fixture"));
    }

    #[test]
    fn runtime_key_rejects_empty_multiline_and_nul_values() {
        for value in ["", "a\nb", "a\rb", "a\0b"] {
            assert!(RuntimeKey::new(value).is_err(), "{value:?} should fail");
        }
    }
}

#[cfg(test)]
mod migration_tests {
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use anyhow::{Result, bail};

    use super::{
        RuntimeKey, RuntimeKeyStore, delete_current_and_legacy_runtime_keys,
        get_or_migrate_runtime_key,
    };

    #[derive(Default)]
    struct FakeStore {
        value: Mutex<Option<RuntimeKey>>,
        reads: AtomicUsize,
        writes: AtomicUsize,
        reject_read: bool,
        reject_write: bool,
        reject_delete: bool,
    }

    impl FakeStore {
        fn with_key(raw: &str) -> Self {
            Self {
                value: Mutex::new(Some(RuntimeKey::new(raw).unwrap())),
                ..Self::default()
            }
        }
    }

    impl RuntimeKeyStore for FakeStore {
        fn get(&self) -> Result<Option<RuntimeKey>> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            if self.reject_read {
                bail!("read denied");
            }
            Ok(self.value.lock().unwrap().clone())
        }

        fn set(&self, key: &RuntimeKey) -> Result<()> {
            self.writes.fetch_add(1, Ordering::SeqCst);
            if self.reject_write {
                bail!("write denied");
            }
            *self.value.lock().unwrap() = Some(key.clone());
            Ok(())
        }

        fn delete(&self) -> Result<()> {
            if self.reject_delete {
                bail!("delete denied");
            }
            *self.value.lock().unwrap() = None;
            Ok(())
        }
    }

    #[test]
    fn existing_signed_item_never_reads_or_overwrites_legacy_item() {
        let signed = FakeStore::with_key("current");
        let legacy = FakeStore::with_key("old");
        assert_eq!(
            get_or_migrate_runtime_key(&signed, &legacy).unwrap(),
            Some(RuntimeKey::new("current").unwrap())
        );
        assert_eq!(signed.writes.load(Ordering::SeqCst), 0);
        assert_eq!(legacy.reads.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn legacy_item_is_copied_once_without_deleting_the_rollback_copy() {
        let signed = FakeStore::default();
        let legacy = FakeStore::with_key("old");
        let expected = Some(RuntimeKey::new("old").unwrap());

        assert_eq!(
            get_or_migrate_runtime_key(&signed, &legacy).unwrap(),
            expected
        );
        assert_eq!(signed.writes.load(Ordering::SeqCst), 1);
        assert_eq!(legacy.get().unwrap(), expected);

        assert_eq!(
            get_or_migrate_runtime_key(&signed, &legacy).unwrap(),
            expected
        );
        assert_eq!(signed.writes.load(Ordering::SeqCst), 1);
        assert_eq!(legacy.reads.load(Ordering::SeqCst), 2); // explicit check only
    }

    #[test]
    fn missing_both_items_does_not_create_a_credential() {
        let signed = FakeStore::default();
        let legacy = FakeStore::default();
        assert_eq!(get_or_migrate_runtime_key(&signed, &legacy).unwrap(), None);
        assert_eq!(signed.writes.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn migration_failure_preserves_the_legacy_key_and_surfaces_an_error() {
        let signed = FakeStore {
            reject_write: true,
            ..FakeStore::default()
        };
        let legacy = FakeStore::with_key("old");
        let error = get_or_migrate_runtime_key(&signed, &legacy).unwrap_err();
        assert!(error.to_string().contains("failed to migrate"));
        assert!(!error.to_string().contains("old"));
        assert_eq!(legacy.get().unwrap(), Some(RuntimeKey::new("old").unwrap()));
    }

    #[test]
    fn signed_item_read_errors_do_not_fall_back_to_stale_legacy_key() {
        let signed = FakeStore {
            reject_read: true,
            ..FakeStore::default()
        };
        let legacy = FakeStore::with_key("stale");
        assert!(get_or_migrate_runtime_key(&signed, &legacy).is_err());
        assert_eq!(legacy.reads.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn reset_removes_both_items() {
        let signed = FakeStore::with_key("new");
        let legacy = FakeStore::with_key("old");
        delete_current_and_legacy_runtime_keys(&signed, &legacy).unwrap();
        assert_eq!(signed.get().unwrap(), None);
        assert_eq!(legacy.get().unwrap(), None);
    }

    #[test]
    fn reset_attempts_legacy_deletion_even_if_primary_delete_fails() {
        let signed = FakeStore {
            reject_delete: true,
            ..FakeStore::with_key("new")
        };
        let legacy = FakeStore::with_key("old");
        assert!(delete_current_and_legacy_runtime_keys(&signed, &legacy).is_err());
        assert_eq!(signed.get().unwrap(), Some(RuntimeKey::new("new").unwrap()));
        assert_eq!(legacy.get().unwrap(), None);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use std::os::unix::fs::PermissionsExt as _;

    use tempfile::tempdir;

    use super::{LinuxFileRuntimeKeyStore, RuntimeKey, RuntimeKeyStore};
    use crate::local::LocalPaths;

    #[test]
    fn linux_runtime_key_store_is_user_only_and_round_trips() {
        let dir = tempdir().unwrap();
        let paths = LocalPaths::from_roots(
            dir.path().join("config"),
            dir.path().join("data"),
            dir.path().join("state"),
        )
        .unwrap();
        let store = LinuxFileRuntimeKeyStore::new(&paths);
        let key = RuntimeKey::new("linux-runtime-secret").unwrap();

        assert!(store.get().unwrap().is_none());
        store.set(&key).unwrap();
        assert_eq!(store.get().unwrap(), Some(key));
        assert_eq!(
            std::fs::metadata(paths.runtime_key_file())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );

        store.delete().unwrap();
        assert!(store.get().unwrap().is_none());
    }
}
