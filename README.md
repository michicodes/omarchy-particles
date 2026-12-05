<p align="center">
  <img src="assets/icon.svg" width="64" height="64" alt="omarchy-particles icon">
</p>

<h1 align="center">omarchy-particles</h1>

<p align="center">
  A GPU-rendered, animated particle network for Wayland (Hyprland / Omarchy) — built in Rust with <code>wgpu</code> and <code>wlr-layer-shell</code>.<br>
  Runs as a <strong>live desktop background</strong> or an <strong>interactive screensaver</strong> at native HiDPI resolution for ~1–2% CPU.
</p>

<p align="center">
  <img src="assets/preview.png" alt="omarchy-particles preview">
</p>

---

## Highlights

- **Pitch-black OLED aesthetic**: automatically taps into the active **Omarchy theme accent** (`primary = "omarchy"`, falling back to `#29B7B3`) paired with Rosa (`#F74F9E`) and distance-faded 1 px links, with full palette and link-coloring customization.
- **Depth & organic lifecycle**: configurable per-particle depth (`z = rand^depth_curve`) drives size, brightness, parallax drift speed, and soft radial glows. Particles flash in with a brief burst overshoot, drift steadily, and slowly burn off while replacement bursts keep population steady (or switch `immortal = true` for a classic constant-population field).
- **Dual Wayland layer-shell modes**:
  - **Background (`--mode background`)**: `bottom` layer (above static wallpaper, below windows), 60 fps default, no keyboard grab, click anywhere on the desktop to spawn a particle burst.
  - **Screensaver (`--mode screensaver`)**: `overlay` layer, exclusive keyboard focus, hidden cursor, smooth `OutCubic` fade-in/out, dismissed by any key press, click, scroll, or pointer travel > 24 px.
  - **Zero-flash lock handoff (`--mode screensaver --lock`)**: launches your lock command (default `omarchy-system-lock`, configurable for `hyprlock`, `swaylock`, etc.) on first input and stays visible until the lock screen covers it — never flashing the desktop in between.
- **Native HiDPI & multi-monitor**: uses `wp_fractional_scale_v1` + `wp_viewporter` so particles and 1 px links render razor-sharp at native physical resolution (e.g. `5120×2160` at scale 2) with independent simulations per output and monitor hotplug support.
- **Zero wasted CPU**: strictly paced by Wayland `wl_surface.frame` callbacks. When covered by fullscreen windows, a screensaver, or a lock screen, frame callbacks pause and the process sleeps in `epoll_wait` at **~0% CPU**.
- **Fully tunable**: every visual and behavioral parameter — colors, palettes, particle count/size/depth/parallax, links, glows, flash/burn-off curves, burst physics, fades, FPS, and GPU selection — lives in `~/.config/omarchy-particles/config.toml` and CLI flags.
- **Ready-to-use Omarchy plugin**: drop-in service plugin under [`plugin/`](plugin/) with idle-timeout integration, inhibitor support, live Omarchy theme reload, and `omarchy-shell` IPC commands.

---

## Performance

Measured on Hyprland 0.57 at `5120×2160` @ scale 2 (logical `2560×1080`) on Vulkan (`top -b -d 3 -p <pid>`):

| Mode / Renderer | Native Resolution | Target FPS | CPU (`top`) | Private RSS |
| --- | --- | ---: | ---: | ---: |
| QML `Canvas` prototype (baseline) | 2560×1080 | 30 | ~147–150% | — |
| `omarchy-particles --mode background` (visible, 30 fps) | **5120×2160** | 30 | **1.0–1.3%** | ~29–43 MB |
| `omarchy-particles --mode background` / `screensaver` (visible, 60 fps) | **5120×2160** | 60 | **1.7–2.0%** | ~29–43 MB |
| `omarchy-particles` (occluded / hidden workspace) | **5120×2160** | 0 | **0.0%** | ~28 MB |

---

## Installation

### 1. Omarchy Plugin + Binary (recommended)

Requires Rust (`cargo`) and a Vulkan-capable GPU driver (`mesa` or `nvidia-utils`).

```bash
git clone https://github.com/michicodes/omarchy-particles.git
cd omarchy-particles
./plugin/install.sh
```

`plugin/install.sh` builds the release binary, installs:
- `~/.local/bin/omarchy-particles`
- `~/.config/omarchy/plugins/particles.network/{manifest.json,Service.qml}`
- `~/.config/omarchy-particles/config.toml` (only if not already present)

and reloads Omarchy shell plugins automatically.

### 2. Arch Linux (`PKGBUILD`)

```bash
makepkg -si
```

Installs `/usr/bin/omarchy-particles`, `/usr/share/doc/omarchy-particles/config.example.toml`, and the Omarchy plugin files in `/usr/share/omarchy-particles/plugin/`. To enable the plugin after installing the package:

```bash
mkdir -p ~/.config/omarchy/plugins/particles.network
cp /usr/share/omarchy-particles/plugin/* ~/.config/omarchy/plugins/particles.network/
omarchy-shell shell reloadPlugins
```

### 3. Build from source only

```bash
cargo build --release
# Binary is at target/release/omarchy-particles
```

---

## Omarchy Plugin Usage

Once installed, the `particles.network` service plugin:
- Starts the live particle desktop background automatically (and reloads it live whenever you switch Omarchy themes).
- Watches `idle.screensaver` from `~/.config/omarchy/shell.json` and launches the screensaver when idle (respecting Omarchy's stay-awake toggle and app inhibitors such as video playback or calls).

Control it anytime via `omarchy-shell`:

```bash
# Show screensaver immediately
omarchy-shell particles.network show

# Show screensaver and lock on first input (bind this to your lock key)
omarchy-shell particles.network lock

# Dismiss screensaver
omarchy-shell particles.network hide

# Toggle live desktop background (hands desktop back to your theme wallpaper when off)
omarchy-shell particles.network wallpaper toggle
omarchy-shell particles.network wallpaper off
omarchy-shell particles.network wallpaper on

# Reload desktop background after editing ~/.config/omarchy-particles/config.toml
omarchy-shell particles.network reload

# Inspect plugin state as JSON
omarchy-shell particles.network state
```

To use it in place of Omarchy's built-in text screensaver, disable the built-in screensaver and bind your lock key in Hyprland to `omarchy-shell particles.network lock`.

---

## Standalone Wayland / Hyprland Usage

`omarchy-particles` has zero Omarchy runtime dependencies and works on any `wlr-layer-shell` Wayland compositor (Hyprland, Sway, Niri, River, etc.):

```bash
# Live desktop background (bottom layer, 60 fps default, click to spawn bursts)
omarchy-particles --mode background

# Screensaver (overlay layer, 60 fps, any input dismisses)
omarchy-particles --mode screensaver

# Screensaver with zero-flash lock handoff (works with hyprlock, swaylock, omarchy-system-lock, ...)
omarchy-particles --mode screensaver --lock --lock-cmd "hyprlock"

# Match the active Omarchy theme accent color (default) or override with hex
omarchy-particles --mode background --primary "#29B7B3" --secondary "#F74F9E"

# Multi-color palette with blended links
omarchy-particles --mode background --palette "#7AA2F7,#BB9AF7,#7DCFFF" --link-color-mode blend

# Run only on a specific monitor
omarchy-particles --mode background --output DP-1

# Preview in a regular desktop window
omarchy-particles --window --mode background --size 1280x540
```

---

## Configuration

`omarchy-particles` automatically loads `~/.config/omarchy-particles/config.toml` (or `$XDG_CONFIG_HOME/omarchy-particles/config.toml`) if present. Pass `--config <path>` for a custom file, or generate the full commented template:

```bash
mkdir -p ~/.config/omarchy-particles
omarchy-particles --print-default-config > ~/.config/omarchy-particles/config.toml
```

CLI flags always override values from `config.toml`. See [`config.example.toml`](config.example.toml) for every option with inline documentation.

### Sections at a Glance

- **`[colors]`**: `primary` (`"omarchy"`, `#RRGGBB`, or `#RGB`), `secondary`, `secondary_share`, optional `palette = [...]`, and `background`.
- **`[particles]`**: `density` (or fixed `count`), `cap_factor`, `size_min`/`size_max`, `depth_curve`, `depth_size_min`/`depth_size_max`, `depth_alpha_min`/`depth_alpha_max`, `speed`, and `parallax_min`/`parallax_max`.
- **`[links]`**: `enabled`, `distance`, `opacity`, `max_opacity`, `width`, and `color_mode` (`matching` | `blend` | `primary` | `secondary`).
- **`[glow]`**: `enabled`, `scale`, `depth_threshold`, `intensity`, `depth_boost`, and `max_opacity`.
- **`[lifecycle]`**: `immortal`, `life_min`/`life_max`, `flash_duration`, `flash_brightness`, `flash_scale`, `burn_off_duration`, `burn_off_curve`, and `burn_off_min_scale`.
- **`[bursts]`**: `auto_burst`, `min`/`max`, `jitter`, `spread`, `kick`, and `click`.
- **`[behavior]`**: `background_fps`, `screensaver_fps`, `dismiss_distance`, `grace_ms`, `fade_in_ms`, `fade_out_ms`, `lock_cmd`, `lock_fallback_ms`, `backend` (`auto` | `vulkan` | `gl`), and `gpu` (`auto` | `high-performance` | `low-power`).

### Example Tuning Recipes

**Follow Omarchy theme accent (subtle, slow desktop background):**
```toml
[colors]
primary = "omarchy"
secondary_share = 0.0

[particles]
density = 90.0
speed = 1.0
```

**Multi-color Tokyo Night constellation with blended links:**
```toml
[colors]
palette = ["#7AA2F7", "#BB9AF7", "#7DCFFF", "#F7768E"]
background = "#0A0C12"

[links]
color_mode = "blend"
distance = 170.0
opacity = 0.45
```

**Pure drifting starfield (no links, no aging):**
```toml
[links]
enabled = false

[lifecycle]
immortal = true

[particles]
density = 180.0
speed = 1.2
```

### CLI Options

Run `omarchy-particles --help` for the complete list of flags. Commonly used overrides:

| Flag | Description | Default |
| --- | --- | --- |
| `--mode <background\|screensaver>` | Layer-shell mode | `screensaver` |
| `--lock` | Run lock command on first input and hold until covered | `false` |
| `--lock-cmd <CMD>` | Command launched by `--lock` | `omarchy-system-lock` |
| `--window` | Render in an `xdg-toplevel` window instead of layer-shell | `false` |
| `--size <WxH>` | Initial window size when `--window` is set | `1280x720` |
| `-c, --config <PATH>` | Path to TOML config file | `~/.config/omarchy-particles/config.toml` |
| `--print-default-config` | Print commented default `config.toml` and exit | — |
| `--fps <N>` | Override frame-rate cap (`1`–`240`) | `60` |
| `--primary` / `--secondary` | Primary & secondary colors (`omarchy`, `#RRGGBB`, or `#RGB`) | `omarchy` / `#F74F9E` |
| `--palette <C1,C2,...>` | Comma-separated multi-color palette | none |
| `--density <F32>` / `--count <N>` | Area density or fixed particle count | `140.0` |
| `--speed <F32>` | Drift speed per 60 Hz frame | `2.0` |
| `--link-distance` / `--link-color-mode` / `--no-links` | Tune or disable links | `150.0`, `matching` |
| `--no-glow` / `--glow-scale <F32>` | Toggle or scale soft glows | enabled, `3.2` |
| `--immortal` / `--life-min` / `--life-max` | Lifecycle tuning | `25`–`50` s |
| `--flash` / `--burn-off` | Flash-in and burn-off durations (s) | `0.5` / `18.0` |
| `--burst-min` / `--burst-max` / `--click-burst` / `--no-auto-burst` | Burst tuning | `2`–`5`, click `6` |
| `--fade-in-ms` / `--fade-out-ms` | Screensaver fade durations | `600` / `120` |
| `--backend` / `--gpu` | Graphics backend & GPU power preference | `auto` / `auto` |
| `--output <NAME>` | Attach only to specific output(s) (repeatable) | all outputs |

---

## Architecture

- [`src/sim.rs`](src/sim.rs): Frame-rate-independent particle simulation in logical pixels with a zero-allocation flat CSR spatial hash grid for `O(N)` link discovery.
- [`src/render.rs`](src/render.rs) & [`src/shader.wgsl`](src/shader.wgsl): Single render pass per frame with 3 instanced draw calls (analytically antialiased 1 px links, smooth radial glows, SDF antialiased dots) in gamma-space non-sRGB blending matching HTML5/QML Canvas 2D.
- [`src/wayland.rs`](src/wayland.rs): `smithay-client-toolkit` + `calloop` event loop managing per-output `wlr-layer-shell` surfaces, `wp_fractional_scale_v1` + `wp_viewporter`, `wl_surface.frame` pacing, cursor hiding, screensaver dismissal, and clean `SIGINT`/`SIGTERM` shutdown.
- [`src/config.rs`](src/config.rs): Layered CLI + TOML configuration with live Omarchy theme accent integration.

---

## License

[MIT](LICENSE)
