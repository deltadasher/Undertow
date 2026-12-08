//! Desktop integration: the "start at login" entry and the app-launcher entry.
//! Both are plain .desktop files pointing at wherever this binary currently lives.

use crate::config;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use std::{env, fs};

const ICON: &str = include_str!("../assets/undertow.svg");
const APP_ID: &str = "io.github.deltadasher.Undertow";

pub fn is_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

/// Probes the active Wayland compositor's wl_registry for `zwlr_layer_shell_v1`.
/// Returns false on X11, GNOME, or inside Flatpak when wp_security_context_v1 strips it.
pub fn has_layer_shell() -> bool {
    static CACHED: OnceLock<bool> = OnceLock::new();
    *CACHED.get_or_init(probe_layer_shell)
}

fn probe_layer_shell() -> bool {
    let Some(display) = env::var_os("WAYLAND_DISPLAY").filter(|s| !s.is_empty()) else {
        return false;
    };
    let sock_path = if Path::new(&display).is_absolute() {
        PathBuf::from(display)
    } else {
        let Some(runtime) = env::var_os("XDG_RUNTIME_DIR").filter(|s| !s.is_empty()) else {
            return false;
        };
        PathBuf::from(runtime).join(display)
    };

    let Ok(mut stream) = UnixStream::connect(&sock_path) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));

    // wl_display(1).get_registry(opcode=1, size=12, new_id=2)
    // wl_display(1).sync(opcode=0, size=12, new_id=3)
    let mut req = [0u8; 24];
    req[0..4].copy_from_slice(&1u32.to_ne_bytes());
    req[4..8].copy_from_slice(&((12u32 << 16) | 1).to_ne_bytes());
    req[8..12].copy_from_slice(&2u32.to_ne_bytes());
    req[12..16].copy_from_slice(&1u32.to_ne_bytes());
    req[16..20].copy_from_slice(&(12u32 << 16).to_ne_bytes());
    req[20..24].copy_from_slice(&3u32.to_ne_bytes());
    if stream.write_all(&req).is_err() {
        return false;
    }

    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let mut off = 0usize;
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => break,
        }
        while off + 8 <= buf.len() {
            let obj = u32::from_ne_bytes(buf[off..off + 4].try_into().unwrap());
            let word = u32::from_ne_bytes(buf[off + 4..off + 8].try_into().unwrap());
            let opcode = word & 0xffff;
            let size = (word >> 16) as usize;
            if size < 8 || off + size > buf.len() {
                break;
            }
            if obj == 2 && opcode == 0 && size >= 16 {
                let slen = u32::from_ne_bytes(buf[off + 12..off + 16].try_into().unwrap()) as usize;
                if slen > 1 && 16 + slen <= size {
                    if &buf[off + 16..off + 16 + slen - 1] == b"zwlr_layer_shell_v1" {
                        return true;
                    }
                }
            } else if obj == 3 && opcode == 0 {
                // wl_callback.done: all initial globals have been received.
                return false;
            }
            off += size;
        }
    }
    false
}

fn autostart_file() -> PathBuf {
    config::config_home().join("autostart/undertow.desktop")
}
fn launcher_file() -> PathBuf {
    config::data_home().join("applications/undertow.desktop")
}
fn icon_file() -> PathBuf {
    config::data_home().join("icons/hicolor/scalable/apps/undertow.svg")
}

fn exe() -> String {
    env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "undertow".into())
}

fn autostart_entry() -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Undertow\nComment=Interactive live wallpapers\n\
         Exec=\"{}\" --background\nIcon=undertow\nTerminal=false\nNoDisplay=true\n\
         X-GNOME-Autostart-enabled=true\n",
        exe()
    )
}

/// The entry app launchers index (KRunner, Kickoff, fuzzel, rofi, wofi...).
/// The keywords are what make a search for "wallpaper" find it.
fn launcher_entry() -> String {
    let exe = exe();
    format!(
        "[Desktop Entry]\nType=Application\nName=Undertow\nGenericName=Live Wallpaper\n\
         Comment=Pick and install interactive live wallpapers\n\
         Keywords=wallpaper;live;animated;interactive;background;desktop;lively;web;\n\
         Exec=\"{exe}\"\nTryExec={exe}\nIcon=undertow\nTerminal=false\n\
         Categories=Settings;DesktopSettings;\nStartupNotify=true\nStartupWMClass=undertow\n\
         SingleMainWindow=true\nActions=pause;resume;quit;\n\n\
         [Desktop Action pause]\nName=Pause Wallpaper\nExec=\"{exe}\" pause\n\n\
         [Desktop Action resume]\nName=Resume Wallpaper\nExec=\"{exe}\" resume\n\n\
         [Desktop Action quit]\nName=Quit Undertow\nExec=\"{exe}\" quit\n"
    )
}

fn write(path: PathBuf, content: &str) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Err(e) = fs::write(&path, content) {
        eprintln!("undertow: could not write {}: {e}", path.display());
    }
}

pub fn autostart_enabled() -> bool {
    if is_flatpak() {
        return config::flag("autostart", false);
    }
    autostart_file().exists()
}

pub fn set_autostart(on: bool) {
    if is_flatpak() {
        let res = crate::backend::qobject::request_background(on);
        if res >= 0 {
            config::set_flag("autostart", res == 1);
        }
        return;
    }
    if on {
        write(icon_file(), ICON);
        write(autostart_file(), &autostart_entry());
    } else {
        let _ = fs::remove_file(autostart_file());
    }
}

pub fn launcher_enabled() -> bool {
    is_flatpak() || launcher_file().exists() || packaged()
}

/// A copy installed by a package or `make install` already makes undertow searchable.
fn packaged() -> bool {
    let dirs = env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    dirs.split(':').any(|dir| {
        if dir.is_empty() {
            return false;
        }
        let apps = PathBuf::from(dir).join("applications");
        apps.join("undertow.desktop").exists() || apps.join(format!("{APP_ID}.desktop")).exists()
    })
}

/// Called when the app starts with its own interface: undertow is findable in
/// the app launcher unless the user has turned that off. The entry is rewritten
/// when the binary has moved, so it never points at a stale path.
pub fn ensure_launcher() {
    if is_flatpak() || !config::flag("launcher", true) || packaged() {
        return;
    }
    // The icon is kept current too, so a new build's artwork reaches the launcher.
    if fs::read_to_string(icon_file()).ok().as_deref() != Some(ICON) {
        write(icon_file(), ICON);
    }
    let wanted = launcher_entry();
    if fs::read_to_string(launcher_file()).ok().as_deref() != Some(wanted.as_str()) {
        write(launcher_file(), &wanted);
    }
}

pub fn set_launcher(on: bool) {
    config::set_flag("launcher", on);
    if on {
        write(icon_file(), ICON);
        write(launcher_file(), &launcher_entry());
    } else {
        let _ = fs::remove_file(launcher_file());
    }
}
