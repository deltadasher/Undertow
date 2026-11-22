//! Paths and the small JSON config file (`~/.config/undertow/config.json`).
//!
//! Shape: `{ "current": "<id>", "props": { "<id>": { "<name>": <value> } }, "launcher": <bool> }`

use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;
use std::{env, fs};

struct Cache {
    value: Value,
    mtime: Option<SystemTime>,
    loaded: bool,
}

static LOCK: Mutex<Cache> = Mutex::new(Cache { value: Value::Null, mtime: None, loaded: false });

fn home() -> PathBuf {
    PathBuf::from(env::var_os("HOME").unwrap_or_else(|| "/".into()))
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    match env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home().join(fallback),
    }
}

pub fn config_home() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
}
pub fn data_home() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share")
}
/// Wallpapers installed by the user (git clones and symlinks).
pub fn wallpaper_dir() -> PathBuf {
    data_home().join("undertow/wallpapers")
}
/// Built-in presets, unpacked from the binary on start.
pub fn preset_dir() -> PathBuf {
    data_home().join("undertow/presets")
}
pub fn thumb_dir() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache").join("undertow/thumbs")
}
fn config_file() -> PathBuf {
    config_home().join("undertow/config.json")
}

fn ensure_loaded(cache: &mut Cache) {
    let path = config_file();
    let mtime = fs::metadata(&path).and_then(|m| m.modified()).ok();
    if cache.loaded && cache.mtime == mtime {
        return;
    }
    cache.value = fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    cache.mtime = mtime;
    cache.loaded = true;
}

fn save(cache: &mut Cache) {
    let path = config_file();
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    // Write-then-rename so a crash never leaves a half-written config.
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, serde_json::to_vec(&cache.value).unwrap_or_default()).is_ok() {
        let _ = fs::rename(&tmp, &path);
        cache.mtime = fs::metadata(&path).and_then(|m| m.modified()).ok();
        cache.loaded = true;
    }
}

pub fn current() -> String {
    let mut c = LOCK.lock().unwrap();
    ensure_loaded(&mut c);
    c.value["current"].as_str().unwrap_or("snow").to_string()
}

pub fn set_current(id: &str) {
    let mut c = LOCK.lock().unwrap();
    ensure_loaded(&mut c);
    if c.value["current"].as_str() == Some(id) {
        return;
    }
    c.value["current"] = json!(id);
    save(&mut c);
}

/// Values the user has changed for one wallpaper.
pub fn saved_props(id: &str) -> Map<String, Value> {
    let mut c = LOCK.lock().unwrap();
    ensure_loaded(&mut c);
    c.value["props"][id].as_object().cloned().unwrap_or_default()
}

pub fn set_prop(id: &str, name: &str, value: Value) {
    let mut c = LOCK.lock().unwrap();
    ensure_loaded(&mut c);
    if !c.value["props"].is_object() {
        c.value["props"] = json!({});
    }
    if !c.value["props"][id].is_object() {
        c.value["props"][id] = json!({});
    }
    if c.value["props"][id].get(name) == Some(&value) {
        return;
    }
    c.value["props"][id][name] = value;
    save(&mut c);
}

pub fn reset_props(id: &str) {
    let mut c = LOCK.lock().unwrap();
    ensure_loaded(&mut c);
    if let Some(props) = c.value["props"].as_object_mut() {
        if props.remove(id).is_some() {
            save(&mut c);
        }
    }
}

/// A top-level on/off choice, e.g. `launcher`.
pub fn flag(name: &str, fallback: bool) -> bool {
    let mut c = LOCK.lock().unwrap();
    ensure_loaded(&mut c);
    c.value[name].as_bool().unwrap_or(fallback)
}

pub fn set_flag(name: &str, on: bool) {
    let mut c = LOCK.lock().unwrap();
    ensure_loaded(&mut c);
    if c.value[name].as_bool() == Some(on) {
        return;
    }
    c.value[name] = json!(on);
    save(&mut c);
}
