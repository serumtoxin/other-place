use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::storage;

pub const LOGIN: &str = "auth";
pub const WEB_TOKEN: &str = "web-token";
const NAMES: [&str; 2] = [LOGIN, WEB_TOKEN];

const SERVICE: &str = "Other Place";
const ACCOUNT: &str = "login";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    System,
    File,
}

trait Vault: Send {
    fn read(&self) -> Result<Option<String>, String>;
    fn write(&self, text: &str) -> Result<(), String>;
    fn clear(&self) -> Result<(), String>;
}

struct SystemVault {
    service: &'static str,
}

impl SystemVault {
    fn entry(&self) -> Result<keyring::Entry, String> {
        keyring::Entry::new(self.service, ACCOUNT).map_err(|e| e.to_string())
    }
}

impl Vault for SystemVault {
    fn read(&self) -> Result<Option<String>, String> {
        match self.entry()?.get_password() {
            Ok(text) => Ok(Some(text)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn write(&self, text: &str) -> Result<(), String> {
        self.entry()?.set_password(text).map_err(|e| e.to_string())
    }

    fn clear(&self) -> Result<(), String> {
        match self.entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

struct Store {
    dir: PathBuf,
    vault: Box<dyn Vault>,
    place: Place,
    values: BTreeMap<String, Value>,
}

fn file(name: &str) -> String {
    format!("{name}.json")
}

impl Store {
    fn open(dir: PathBuf, vault: Box<dyn Vault>) -> Self {
        let mut store = Store { dir, vault, place: Place::System, values: BTreeMap::new() };
        match store.vault.read() {
            Ok(Some(text)) => match serde_json::from_str(&text) {
                Ok(values) => store.values = values,
                Err(_) => log::warn!("the saved login couldn't be read; log in again"),
            },
            Ok(None) => {}
            Err(e) => {
                log::warn!("no system keychain to use ({e}); the login is kept in a private file instead");
                store.place = Place::File;
            }
        }
        let files = store.read_files();
        if !files.is_empty() {
            store.values.extend(files);
            if store.place == Place::System {
                store.save();
            }
        }
        store
    }

    fn read_files(&self) -> BTreeMap<String, Value> {
        let mut found = BTreeMap::new();
        for name in NAMES {
            let path = self.dir.join(file(name));
            storage::owner_only(&path, 0o600);
            let Ok(text) = fs::read_to_string(&path) else { continue };
            match serde_json::from_str::<Value>(&text) {
                Ok(Value::Null) => {}
                Ok(Value::String(s)) if s.is_empty() => {}
                Ok(value) => {
                    found.insert(name.to_string(), value);
                }
                Err(_) => log::warn!("{} is damaged; log in again", file(name)),
            }
        }
        found
    }

    fn save(&mut self) {
        if self.place == Place::System {
            let saved = if self.values.is_empty() {
                self.vault.clear()
            } else {
                serde_json::to_string(&self.values).map_err(|e| e.to_string()).and_then(|text| {
                    self.vault.write(&text)?;
                    match self.vault.read()? {
                        Some(back) if back == text => Ok(()),
                        _ => Err("it didn't read back".to_string()),
                    }
                })
            };
            match saved {
                Ok(()) => {
                    for name in NAMES {
                        let _ = fs::remove_file(self.dir.join(file(name)));
                    }
                    return;
                }
                Err(e) => {
                    log::error!("couldn't save the login to the system keychain ({e}); keeping it in a private file");
                    self.place = Place::File;
                }
            }
        }
        for name in NAMES {
            match self.values.get(name) {
                Some(value) => storage::save_in(&self.dir, &file(name), value, true),
                None => {
                    let _ = fs::remove_file(self.dir.join(file(name)));
                }
            }
        }
    }

    fn set(&mut self, name: &str, value: Option<Value>) {
        if self.values.get(name) == value.as_ref() {
            return;
        }
        match value {
            Some(value) => self.values.insert(name.to_string(), value),
            None => self.values.remove(name),
        };
        self.save();
    }
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    let mut guard = STORE.lock().unwrap_or_else(|e| e.into_inner());
    let store = guard.get_or_insert_with(|| Store::open(storage::config_dir(), Box::new(SystemVault { service: SERVICE })));
    f(store)
}

pub fn get<T: DeserializeOwned>(name: &str) -> Option<T> {
    with(|s| s.values.get(name).cloned()).and_then(|v| serde_json::from_value(v).ok())
}

pub fn set<T: Serialize>(name: &str, value: &T) {
    match serde_json::to_value(value) {
        Ok(value) => with(|s| s.set(name, Some(value))),
        Err(e) => log::error!("couldn't save the login: {e}"),
    }
}

pub fn remove(name: &str) {
    with(|s| s.set(name, None));
}

pub fn place() -> Place {
    with(|s| s.place)
}

pub fn place_note() -> &'static str {
    match place() {
        Place::System if cfg!(target_os = "macos") => "Your login is kept in the macOS Keychain, where other apps can't read it.",
        Place::System if cfg!(target_os = "windows") => "Your login is kept in Windows Credential Manager, protected by your Windows account.",
        Place::System => "Your login is kept in your system keyring, where other apps need your permission to read it.",
        Place::File => {
            "No system keychain was available, so your login is kept in a file only your account can read. Other programs you run could read it; set up a keyring (GNOME Keyring, KWallet or KeePassXC) and it moves there by itself."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[derive(Default)]
    struct Fake {
        text: Option<String>,
        missing: bool,
        read_only: bool,
    }

    #[derive(Clone, Default)]
    struct FakeVault(Arc<Mutex<Fake>>);

    impl Vault for FakeVault {
        fn read(&self) -> Result<Option<String>, String> {
            let fake = self.0.lock().unwrap();
            if fake.missing { Err("no keychain".into()) } else { Ok(fake.text.clone()) }
        }

        fn write(&self, text: &str) -> Result<(), String> {
            let mut fake = self.0.lock().unwrap();
            if fake.missing || fake.read_only {
                return Err("refused".into());
            }
            fake.text = Some(text.to_string());
            Ok(())
        }

        fn clear(&self) -> Result<(), String> {
            self.0.lock().unwrap().text = None;
            Ok(())
        }
    }

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("other-place-test-secrets-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn get(store: &Store, name: &str) -> Option<String> {
        store.values.get(name).map(|v| v.to_string())
    }

    #[test]
    fn old_files_move_into_the_keychain() {
        let dir = temp("move");
        fs::write(dir.join("auth.json"), r#"{"access_token":"a","login":"me"}"#).unwrap();
        fs::write(dir.join("web-token.json"), r#""web""#).unwrap();
        let vault = FakeVault::default();
        let store = Store::open(dir.clone(), Box::new(vault.clone()));
        assert_eq!(store.place, Place::System);
        assert_eq!(get(&store, WEB_TOKEN).as_deref(), Some(r#""web""#));
        let kept = vault.0.lock().unwrap().text.clone().unwrap();
        assert!(kept.contains(r#""access_token":"a""#) && kept.contains(r#""web-token":"web""#), "{kept}");
        assert!(!dir.join("auth.json").exists() && !dir.join("web-token.json").exists());

        let again = Store::open(dir.clone(), Box::new(vault));
        assert_eq!(again.values, store.values);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_a_keychain_private_files_are_used() {
        let dir = temp("file");
        let vault = FakeVault::default();
        vault.0.lock().unwrap().missing = true;
        let mut store = Store::open(dir.clone(), Box::new(vault.clone()));
        assert_eq!(store.place, Place::File);
        store.set(LOGIN, Some(serde_json::json!({"access_token": "a"})));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(dir.join("auth.json")).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let again = Store::open(dir.clone(), Box::new(vault.clone()));
        assert_eq!(again.values, store.values);

        vault.0.lock().unwrap().missing = false;
        let moved = Store::open(dir.clone(), Box::new(vault.clone()));
        assert_eq!(moved.place, Place::System);
        assert!(!dir.join("auth.json").exists());
        assert!(vault.0.lock().unwrap().text.is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_is_newer_than_the_keychain() {
        let dir = temp("newer");
        let vault = FakeVault::default();
        vault.0.lock().unwrap().text = Some(r#"{"auth":{"access_token":"old"},"web-token":"web"}"#.into());
        fs::write(dir.join("auth.json"), r#"{"access_token":"new"}"#).unwrap();
        let store = Store::open(dir.clone(), Box::new(vault));
        assert_eq!(get(&store, LOGIN).as_deref(), Some(r#"{"access_token":"new"}"#));
        assert_eq!(get(&store, WEB_TOKEN).as_deref(), Some(r#""web""#));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_save_keeps_the_login_in_a_file() {
        let dir = temp("refused");
        let vault = FakeVault::default();
        vault.0.lock().unwrap().read_only = true;
        let mut store = Store::open(dir.clone(), Box::new(vault));
        store.set(LOGIN, Some(serde_json::json!({"access_token": "a"})));
        assert_eq!(store.place, Place::File);
        assert!(dir.join("auth.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn logging_out_empties_the_keychain() {
        let dir = temp("logout");
        let vault = FakeVault::default();
        let mut store = Store::open(dir.clone(), Box::new(vault.clone()));
        store.set(LOGIN, Some(serde_json::json!({"access_token": "a"})));
        assert!(vault.0.lock().unwrap().text.is_some());
        store.set(LOGIN, None);
        assert!(vault.0.lock().unwrap().text.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn real_keychain_round_trip() {
        let vault = SystemVault { service: "Other Place self-test" };
        vault.clear().unwrap();
        assert_eq!(vault.read().unwrap(), None);
        vault.write(r#"{"auth":"not a real login"}"#).unwrap();
        assert_eq!(vault.read().unwrap().as_deref(), Some(r#"{"auth":"not a real login"}"#));
        vault.clear().unwrap();
        assert_eq!(vault.read().unwrap(), None);
    }
}
