use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

const DIR: &str = "Other Place";
const OLD_DIR: &str = "glimmer";
const BROKEN_KEPT: usize = 3;

pub fn config_dir() -> PathBuf {
    static DIR_PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let dir = DIR_PATH.get_or_init(|| {
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        let dir = base.join(DIR);
        adopt_old_dir(&base.join(OLD_DIR), &dir);
        let _ = fs::create_dir_all(&dir);
        owner_only(&dir, 0o700);
        dir
    });
    let _ = fs::create_dir_all(dir);
    dir.clone()
}

pub fn cache_dir() -> Option<PathBuf> {
    static DIR_PATH: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR_PATH
        .get_or_init(|| {
            let base = dirs::cache_dir()?;
            let dir = base.join(DIR);
            adopt_old_dir(&base.join(OLD_DIR), &dir);
            fs::create_dir_all(&dir).ok()?;
            Some(dir)
        })
        .clone()
}

fn adopt_old_dir(old: &Path, new: &Path) {
    if new.exists() || !old.is_dir() {
        return;
    }
    match fs::rename(old, new) {
        Ok(()) => log::info!("moved {} to {}", old.display(), new.display()),
        Err(e) => {
            log::warn!("couldn't move {}: {e}; copying instead", old.display());
            if fs::create_dir_all(new).is_ok() {
                for entry in fs::read_dir(old).into_iter().flatten().flatten() {
                    if entry.file_type().is_ok_and(|t| t.is_file()) {
                        let _ = fs::copy(entry.path(), new.join(entry.file_name()));
                    }
                }
            }
        }
    }
}

pub struct Problem {
    pub title: String,
    pub body: String,
}

static PROBLEMS: Mutex<Vec<Problem>> = Mutex::new(Vec::new());

pub fn take_problems() -> Vec<Problem> {
    std::mem::take(&mut *PROBLEMS.lock().unwrap_or_else(|e| e.into_inner()))
}

fn report(title: String, body: String) {
    log::warn!("{title}: {body}");
    PROBLEMS.lock().unwrap_or_else(|e| e.into_inner()).push(Problem { title, body });
}

pub fn load<T: DeserializeOwned + Serialize + Default>(name: &str) -> T {
    load_in(&config_dir(), name)
}

pub fn save<T: Serialize>(name: &str, value: &T) {
    save_in(&config_dir(), name, value, false);
}

fn label(name: &str) -> &str {
    match name {
        "users.json" => "saved channel notes",
        "history.json" => "watch history",
        _ => name.trim_end_matches(".json"),
    }
}

fn sibling(name: &str, tag: &str) -> String {
    match name.strip_suffix(".json") {
        Some(stem) => format!("{stem}.{tag}.json"),
        None => format!("{name}.{tag}"),
    }
}

fn load_in<T: DeserializeOwned + Serialize + Default>(dir: &Path, name: &str) -> T {
    let path = dir.join(name);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            log::warn!("couldn't open {name}: {}", e.kind());
            return recover(dir, name, None);
        }
    };
    match serde_json::from_str::<T>(&text) {
        Ok(value) => {
            if let Ok(clean) = serde_json::to_string_pretty(&value) {
                let _ = write_file(&dir.join(sibling(name, "backup")), clean.as_bytes(), false);
            }
            value
        }
        Err(e) => {
            log::warn!("{name} didn't read ({:?} error at line {} column {})", e.classify(), e.line(), e.column());
            recover(dir, name, Some(&text))
        }
    }
}

fn recover<T: DeserializeOwned + Serialize + Default>(dir: &Path, name: &str, text: Option<&str>) -> T {
    let value = rescue(dir, name, text);
    save_in(dir, name, &value, false);
    value
}

fn rescue<T: DeserializeOwned + Serialize + Default>(dir: &Path, name: &str, text: Option<&str>) -> T {
    let what = label(name);
    let kept = text.and_then(|text| set_aside(dir, name, text));
    let where_kept = match &kept {
        Some(file) => format!(" The damaged file was kept as {file}."),
        None => String::new(),
    };
    if let Some(found) = text.and_then(|t| serde_json::from_str::<Value>(t).ok())
        && let Some((value, dropped)) = salvage::<T>(&found)
    {
        let body = if dropped == 0 {
            format!("Everything in it was recovered.{where_kept}")
        } else {
            format!("Kept everything that could be read; {dropped} {} went back to default.{where_kept}", if dropped == 1 { "entry" } else { "entries" })
        };
        report(format!("Your {what} file was damaged"), body);
        return value;
    }
    if let Ok(backup) = fs::read_to_string(dir.join(sibling(name, "backup")))
        && let Ok(value) = serde_json::from_str::<T>(&backup)
    {
        report(format!("Your {what} file was damaged"), format!("Restored the copy saved the last time the app started.{where_kept}"));
        return value;
    }
    report(format!("Your {what} file was damaged"), format!("It couldn't be recovered, so it starts fresh.{where_kept}"));
    T::default()
}

fn set_aside(dir: &Path, name: &str, text: &str) -> Option<String> {
    let file = sibling(name, &format!("broken-{}", chrono::Local::now().format("%Y%m%d-%H%M%S")));
    write_file(&dir.join(&file), text.as_bytes(), false).ok()?;
    let prefix = sibling(name, "broken-");
    let prefix = prefix.trim_end_matches(".json");
    let mut old: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .map(|e| e.path())
        .collect();
    old.sort();
    let extra = old.len().saturating_sub(BROKEN_KEPT);
    for path in &old[..extra] {
        let _ = fs::remove_file(path);
    }
    Some(file)
}

fn salvage<T: DeserializeOwned + Serialize + Default>(found: &Value) -> Option<(T, usize)> {
    let mut root = serde_json::to_value(T::default()).ok()?;
    let fits = |v: &Value| T::deserialize(v).is_ok();
    let mut dropped = 0;
    merge(&mut root, String::new(), found, &fits, &mut dropped);
    Some((serde_json::from_value(root).ok()?, dropped))
}

fn merge(root: &mut Value, at: String, found: &Value, fits: &dyn Fn(&Value) -> bool, dropped: &mut usize) {
    let Some(slot) = root.pointer_mut(&at) else { return };
    let old = std::mem::replace(slot, found.clone());
    if fits(root) {
        return;
    }
    *root.pointer_mut(&at).expect("just written") = old;
    match (root.pointer(&at).expect("exists"), found) {
        (Value::Object(base), Value::Object(found)) => {
            let missing: Vec<String> = found.keys().filter(|k| !base.contains_key(*k)).cloned().collect();
            for key in found.keys() {
                let child = format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"));
                if missing.contains(key) {
                    let insert = |root: &mut Value, v: Option<Value>| {
                        if let Some(Value::Object(map)) = root.pointer_mut(&at) {
                            match v {
                                Some(v) => map.insert(key.clone(), v),
                                None => map.remove(key),
                            };
                        }
                    };
                    insert(root, Some(found[key].clone()));
                    if !fits(root) {
                        insert(root, None);
                        *dropped += 1;
                    }
                } else {
                    merge(root, child, &found[key], fits, dropped);
                }
            }
        }
        (Value::Array(_), Value::Array(items)) => {
            let old = root.pointer(&at).cloned().unwrap_or(Value::Null);
            let mut kept = Vec::new();
            for item in items {
                *root.pointer_mut(&at).expect("exists") = Value::Array(vec![item.clone()]);
                if fits(root) {
                    kept.push(item.clone());
                } else {
                    *dropped += 1;
                }
            }
            *root.pointer_mut(&at).expect("exists") = Value::Array(kept);
            if !fits(root) {
                *root.pointer_mut(&at).expect("exists") = old;
                *dropped += 1;
            }
        }
        _ => *dropped += 1,
    }
}

pub(crate) fn save_in<T: Serialize>(dir: &Path, name: &str, value: &T, private: bool) {
    let text = match serde_json::to_string_pretty(value) {
        Ok(text) => text,
        Err(e) => return log::error!("failed to serialize {name}: {e}"),
    };
    let path = dir.join(name);
    let tmp = dir.join(format!("{name}.tmp"));
    let result = write_file(&tmp, text.as_bytes(), private).and_then(|()| fs::rename(&tmp, &path));
    match result {
        Ok(()) => {
            #[cfg(unix)]
            let _ = fs::File::open(dir).and_then(|d| d.sync_all());
        }
        Err(e) => {
            log::error!("couldn't save {name}: {}", e.kind());
            let _ = fs::remove_file(&tmp);
        }
    }
}

fn write_file(path: &Path, bytes: &[u8], private: bool) -> std::io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    if private {
        owner_only(path, 0o600);
    }
    file.write_all(bytes)?;
    file.sync_all()
}

pub(crate) fn owner_only(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path.exists() {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
        }
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("other-place-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
    #[serde(default)]
    struct Inner {
        volume: f32,
        name: String,
    }

    #[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
    #[serde(default)]
    struct Doc {
        inner: Inner,
        count: u32,
        list: Vec<u32>,
        map: std::collections::HashMap<String, u32>,
    }

    #[test]
    fn old_folder_is_moved_once() {
        let base = temp("adopt");
        let (old, new) = (base.join("glimmer"), base.join("Other Place"));
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("settings.json"), "{}").unwrap();

        adopt_old_dir(&old, &new);
        assert!(!old.exists());
        assert_eq!(fs::read_to_string(new.join("settings.json")).unwrap(), "{}");

        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("settings.json"), "old").unwrap();
        adopt_old_dir(&old, &new);
        assert_eq!(fs::read_to_string(new.join("settings.json")).unwrap(), "{}");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn bad_fields_keep_the_rest() {
        let dir = temp("salvage");
        fs::write(
            dir.join("doc.json"),
            r#"{"inner":{"volume":"loud","name":"kept"},"count":7,"list":[1,"x",3],"map":{"a":1,"b":"no"}}"#,
        )
        .unwrap();
        let doc: Doc = load_in(&dir, "doc.json");
        assert_eq!(serde_json::from_str::<Doc>(&fs::read_to_string(dir.join("doc.json")).unwrap()).unwrap(), doc);
        assert_eq!(doc.inner, Inner { volume: 0., name: "kept".into() });
        assert_eq!(doc.count, 7);
        assert_eq!(doc.list, vec![1, 3]);
        assert_eq!(doc.map.get("a"), Some(&1));
        assert!(!doc.map.contains_key("b"));
        assert!(fs::read_dir(&dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("doc.broken-")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_file_falls_back_to_the_backup() {
        let dir = temp("backup");
        save_in(&dir, "doc.json", &Doc { count: 5, ..Default::default() }, false);
        let _: Doc = load_in(&dir, "doc.json");
        fs::write(dir.join("doc.json"), r#"{"count": 9, "inner": {"#).unwrap();
        let doc: Doc = load_in(&dir, "doc.json");
        assert_eq!(doc.count, 5);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_few_broken_copies_are_kept() {
        let dir = temp("broken");
        for i in 0..5 {
            fs::write(dir.join(format!("doc.broken-2026010{i}-000000.json")), "x").unwrap();
        }
        set_aside(&dir, "doc.json", "x");
        let n = fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("doc.broken-")).count();
        assert_eq!(n, BROKEN_KEPT);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn private_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("private");
        save_in(&dir, "auth.json", &Some(1u32), true);
        let mode = fs::metadata(dir.join("auth.json")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let _ = fs::remove_dir_all(&dir);
    }
}
