<div align="center">

<img src="assets/banner.svg" alt="undertow — Interactive WebGL2 & HTML wallpapers for Wayland" width="100%" />

<br />

[![Rust](https://img.shields.io/badge/Rust-0b0f14?style=for-the-badge&logo=rust&logoColor=5fd7a7)](https://www.rust-lang.org/)
[![Qt 6](https://img.shields.io/badge/Qt_6_QML-0b0f14?style=for-the-badge&logo=qt&logoColor=5fd7a7)](https://www.qt.io/)
[![Wayland](https://img.shields.io/badge/Wayland-wlr--layer--shell-0b0f14?style=for-the-badge&logo=wayland&logoColor=38a6c8)](https://wayland.freedesktop.org/)
[![WebGL2](https://img.shields.io/badge/WebGL2-22_Presets-0b0f14?style=for-the-badge&logo=webgl&logoColor=c4f7e2)](#showcase)
[![Lively Compatible](https://img.shields.io/badge/Lively-Compatible-0b0f14?style=for-the-badge&logo=sparkles&logoColor=5fd7a7)](#writing-a-wallpaper)

**KDE Plasma · Hyprland · niri · sway · river** *(not GNOME)*

</div>

<p align="center"><img src="assets/divider.svg" alt="" width="70%" /></p>

## Showcase

All 22 presets are self-contained WebGL2 / Canvas2D scenes embedded directly inside the binary — no external assets or build steps required.

<div align="center">

| ![Event Horizon](assets/previews/blackhole.webp) | ![Aurora](assets/previews/aurora.webp) | ![Rainroom](assets/previews/rainroom.webp) |
| :---: | :---: | :---: |
| **`blackhole`** · Kerr raymarched black hole | **`aurora`** · Arctic fjord & curtains | **`rainroom`** · Refractive rainy neon glass |
| ![Dunes](assets/previews/dunes.webp) | ![Eclipse](assets/previews/eclipse.webp) | ![Nebula](assets/previews/nebula.webp) |
| :---: | :---: | :---: |
| **`dunes`** · Golden-hour Sahara | **`eclipse`** · Total solar K-corona | **`nebula`** · Deep-space emission ridges |
| ![Tide Pools](assets/previews/tide.webp) | ![Loom](assets/previews/loom.webp) | ![Ink](assets/previews/ink.webp) |
| :---: | :---: | :---: |
| **`tide`** · Aerial coastal surf | **`loom`** · Indigo silk & copper threads | **`ink`** · GPU Navier-Stokes fluid |

</div>

<details>
<summary><b>View all 22 built-in presets</b></summary>

| Category | Presets |
|---|---|
| **Atmospheric** | `aurora` · `dunes` · `eclipse` · `fireflies` · `rainroom` · `snow` · `tide` |
| **Space** | `blackhole` · `constellation` · `deepfield` · `nebula` · `orrery` |
| **Generative & Sim** | `contours` · `flock` · `flow` · `glyphs` · `ink` · `life` · `loom` · `ripples` |
| **Live Dashboards** | `overview` *(clock, weather, stats)* · `procmon` *(cores, RAM, net, top procs)* |

</details>

<p align="center"><img src="assets/divider.svg" alt="" width="70%" /></p>

## Architecture

<div align="center">
  <img src="assets/arch.svg" alt="undertow architecture" width="100%" />
</div>

- **Single shared Chromium renderer** across all monitors, capped memory cache (4 MiB), no disk cache/cookies/spellcheck.
- **Adaptive idle/active FPS** (30–45 FPS idle → 60 FPS on pointer interaction) and full `LifecycleState.Frozen` on pause.
- **Zero-wakeup `/proc` sampler** (`Condvar`-gated) and in-memory cached library/config lookups.

<p align="center"><img src="assets/divider.svg" alt="" width="70%" /></p>

## Install & Usage

Requires Rust, a C++ compiler, Python 3, Qt 6 (`base`, `declarative`, `webengine`), `layer-shell-qt`, and `git`.

```bash
# Arch
sudo pacman -S --needed base-devel python rust qt6-base qt6-declarative qt6-webengine layer-shell-qt git

make build                 # reproducible release binary (target/release/undertow)
cargo install --path .     # installs ~/.cargo/bin/undertow
# or system-wide (honours PREFIX, DESTDIR, CARGO_TARGET_DIR):
sudo make install
```

### Flatpak + `undertow-display`

When running Undertow inside Flatpak, Wayland compositors strip `zwlr_layer_shell_v1` from sandboxed clients (`wp_security_context_v1`). Undertow automatically detects this and provides:
- **Live in-app preview + static wallpaper apply** via `org.freedesktop.portal.Wallpaper` out of the box.
- **Full live animated & mouse-interactive Wayland backgrounds** via the tiny standalone `undertow-display` companion (~500 KB, zero Qt/Chromium dependencies):

```bash
curl -fsSL https://github.com/deltadasher/Undertow/releases/latest/download/undertow-display \
  -o ~/.local/bin/undertow-display && chmod +x ~/.local/bin/undertow-display
~/.local/bin/undertow-display
```

```bash
undertow                         # open picker & tray app
undertow --background            # start in tray only
undertow --headless              # no tray/picker (for custom shells)

undertow list [--json]           # list installed wallpapers
undertow set <id|https://url>    # switch wallpaper
undertow add <owner/repo|path>   # install from GitHub or symlink local folder
undertow update [id]             # git pull one or all wallpapers
undertow remove <id>             # uninstall a wallpaper
undertow props                   # show settings for current wallpaper
undertow prop <name> <value>     # update a setting live
undertow pause | resume | reload | quit
```

<p align="center"><img src="assets/divider.svg" alt="" width="70%" /></p>

## Writing a Wallpaper

Any folder with an `index.html` works (`undertow add ./my-wallpaper`). Lively Wallpaper packages (`LivelyInfo.json`, `LivelyProperties.json`, `livelyPropertyListener()`) work out of the box, or use an `undertow.json`:

```json
{
  "name": "My Wallpaper",
  "entry": "index.html",
  "feeds": ["stats"],
  "props": {
    "speed": { "type": "slider", "text": "Speed", "value": 1, "min": 0, "max": 5, "step": 0.1 },
    "glow":  { "type": "checkbox", "text": "Glow", "value": true },
    "tint":  { "type": "color", "text": "Tint", "value": "#5fd7a7" },
    "mode":  { "type": "dropdown", "text": "Mode", "value": 0, "items": ["Calm", "Wild"] },
    "label": { "type": "textbox", "text": "Caption", "value": "" }
  }
}
```

Wallpapers are served from `http://<id>.localhost:<port>/` with `window.undertow` pre-injected:

```js
window.undertow?.on('prop', ({ name, value }) => { /* initial + live updates */ });
window.undertow?.on('stats', s => { /* 1 Hz when "feeds": ["stats"] is set */ });
```

<details>
<summary><b>Notes & paths</b></summary>

- **KDE Plasma:** covers Plasma's desktop icons & right-click menu while active — pause or quit to restore them.
- **Privacy:** audio is muted; `overview` only contacts [Open-Meteo](https://open-meteo.com) when you set a city.
- **Paths:** `~/.config/undertow/config.json` · `~/.local/share/undertow/wallpapers/` · `~/.cache/undertow/thumbs/`

</details>
