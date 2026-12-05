use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFIG_TOML: &str = r##"# omarchy-particles configuration
# Default location: ~/.config/omarchy-particles/config.toml
# Every setting below can also be overridden on the command line (see `omarchy-particles --help`).

[colors]
# Primary particle & link color: "omarchy" follows the active Omarchy theme accent
# (falling back to #29B7B3 outside Omarchy), or specify any #RRGGBB / #RGB hex color.
primary = "omarchy"
# Secondary particle & link color (#RRGGBB, #RGB, or "omarchy")
secondary = "#F74F9E"
# Fraction of particles using the secondary color (0.0 .. 1.0)
secondary_share = 0.33333334
# Optional multi-color palette; when non-empty, overrides primary/secondary for particle colors
# palette = ["omarchy", "#F74F9E", "#7AA2F7"]
# Background color (pitch black by default for OLED displays)
background = "#000000"

[particles]
# Target particles per 800x1000 logical pixels (~484 on 2560x1080)
density = 140.0
# Optional fixed particle count per output (overrides density when set)
# count = 500
# Hard particle cap multiplier relative to target count (during bursts)
cap_factor = 1.3
# Base particle radius range in logical pixels (before depth scaling)
size_min = 1.0
size_max = 3.0
# Depth distribution exponent: z = rand^depth_curve (0 = far, 1 = close; >1 biases toward far)
depth_curve = 1.4
# Size multiplier from far (z = 0) to close (z = 1)
depth_size_min = 0.6
depth_size_max = 1.5
# Opacity range from far (z = 0) to close (z = 1)
depth_alpha_min = 0.35
depth_alpha_max = 0.95
# Drift speed in logical pixels per 60 Hz frame (particles.js move.speed / 2)
speed = 2.0
# Parallax speed multiplier from far (z = 0) to close (z = 1)
parallax_min = 0.6
parallax_max = 1.2

[links]
# Draw connecting lines between nearby particles
enabled = true
# Maximum link distance in logical pixels
distance = 150.0
# Base opacity of links at distance 0 (fades linearly to 0 at max distance)
opacity = 0.4
# Upper clamp on link opacity
max_opacity = 0.5
# Link stroke width in logical pixels
width = 1.0
# Link coloring mode: "matching" (secondary only if both ends match), "blend", "primary", or "secondary"
color_mode = "matching"

[glow]
# Soft radial glow around close and flashing particles
enabled = true
# Glow radius multiplier relative to particle radius
scale = 3.2
# Minimum depth z (0..1) that emits a persistent glow
depth_threshold = 0.6
# Base glow opacity
intensity = 0.12
# Extra glow opacity added with depth above depth_threshold
depth_boost = 0.25
# Upper clamp on glow opacity
max_opacity = 0.5

[lifecycle]
# Set true to disable particle aging/burn-off (classic constant-population particles.js field)
immortal = false
# Particle lifetime range in seconds
life_min = 25.0
life_max = 50.0
# Initial burst flash duration in seconds
flash_duration = 0.5
# Brightness overshoot added during flash (1.0 + flash_brightness at peak)
flash_brightness = 0.8
# Radius overshoot added during flash (1.0 + flash_scale at spawn)
flash_scale = 0.7
# Slow fade-out duration at end of life in seconds
burn_off_duration = 18.0
# Burn-off alpha falloff exponent (higher = faster initial fade)
burn_off_curve = 1.6
# Minimum radius multiplier reached at the end of burn-off
burn_off_min_scale = 0.55

[bursts]
# Automatically spawn replacement bursts to keep the screen steadily populated
auto_burst = true
# Particles per automatic replacement burst
min = 2
max = 5
# Timing randomness around the steady-state interval (0.3 => 0.7x .. 1.3x)
jitter = 0.3
# Spatial spread around burst center in logical pixels
spread = 12.0
# Initial velocity multiplier for newly burst particles
kick = 1.8
# Particles spawned per desktop click in background mode (0 disables click bursts)
click = 6

[behavior]
# Frame-rate caps per mode (1 .. 240; both default to 60 fps)
background_fps = 60
screensaver_fps = 60
# Pointer travel in logical pixels (Manhattan distance) required to dismiss screensaver
dismiss_distance = 24.0
# Startup grace period in ms before pointer motion can dismiss screensaver
grace_ms = 250
# Screensaver fade durations in milliseconds (OutCubic)
fade_in_ms = 600
fade_out_ms = 120
# Command spawned on first input when launched with --lock
lock_cmd = "omarchy-system-lock"
# Maximum time in ms to keep the screensaver up after spawning lock_cmd
lock_fallback_ms = 4000
# Graphics backend: "auto", "vulkan", or "gl"
backend = "auto"
# GPU selection preference: "auto", "high-performance", or "low-power"
gpu = "auto"
"##;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Background,
    Screensaver,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Auto,
    Vulkan,
    Gl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GpuPreference {
    Auto,
    HighPerformance,
    LowPower,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkColorMode {
    Matching,
    Blend,
    Primary,
    Secondary,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgb(pub [f32; 3]);

impl Rgb {
    pub const TEAL: Self = Self([0x29 as f32 / 255.0, 0xB7 as f32 / 255.0, 0xB3 as f32 / 255.0]);
    pub const ROSA: Self = Self([0xF7 as f32 / 255.0, 0x4F as f32 / 255.0, 0x9E as f32 / 255.0]);
    pub const BLACK: Self = Self([0.0, 0.0, 0.0]);

    pub fn parse(input: &str) -> Result<Self> {
        let trimmed = input.trim();
        if trimmed.eq_ignore_ascii_case("omarchy") || trimmed.eq_ignore_ascii_case("theme") {
            return Ok(read_omarchy_accent().unwrap_or(Self::TEAL));
        }
        let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
        match hex.len() {
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16)
                    .with_context(|| format!("invalid hex color '{input}'"))?;
                let g = u8::from_str_radix(&hex[2..4], 16)
                    .with_context(|| format!("invalid hex color '{input}'"))?;
                let b = u8::from_str_radix(&hex[4..6], 16)
                    .with_context(|| format!("invalid hex color '{input}'"))?;
                Ok(Self([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0]))
            }
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16)
                    .with_context(|| format!("invalid hex color '{input}'"))?;
                let g = u8::from_str_radix(&hex[1..2], 16)
                    .with_context(|| format!("invalid hex color '{input}'"))?;
                let b = u8::from_str_radix(&hex[2..3], 16)
                    .with_context(|| format!("invalid hex color '{input}'"))?;
                Ok(Self([
                    (r * 17) as f32 / 255.0,
                    (g * 17) as f32 / 255.0,
                    (b * 17) as f32 / 255.0,
                ]))
            }
            _ => bail!("invalid color '{input}': expected #RRGGBB, #RGB, or 'omarchy'"),
        }
    }
}

pub fn read_omarchy_accent() -> Option<Rgb> {
    let home = std::env::var_os("HOME")?;
    let home = PathBuf::from(home);
    let candidates = [
        home.join(".local/state/omarchy/current/theme/colors.toml"),
        home.join(".config/omarchy/current/theme/colors.toml"),
    ];
    for path in candidates {
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(val) = toml::from_str::<toml::Value>(&content) else {
            continue;
        };
        if let Some(accent) = val.get("accent").and_then(|v| v.as_str())
            && let Ok(rgb) = Rgb::parse(accent)
        {
            return Some(rgb);
        }
    }
    None
}

#[derive(Debug, Parser)]
#[command(
    name = "omarchy-particles",
    version,
    about = "GPU-rendered animated particle network for Wayland (live wallpaper & screensaver)"
)]
pub struct Cli {
    /// Run mode: desktop background (bottom layer) or screensaver (overlay layer)
    #[arg(long, value_enum, default_value_t = Mode::Screensaver)]
    pub mode: Mode,

    /// Screensaver mode: run the lock command on first input and stay visible until covered
    #[arg(long)]
    pub lock: bool,

    /// Lock command to execute when --lock is active
    #[arg(long)]
    pub lock_cmd: Option<String>,

    /// Maximum ms to keep screensaver visible after spawning lock command
    #[arg(long)]
    pub lock_fallback_ms: Option<u64>,

    /// Render in a normal xdg-toplevel window instead of layer-shell (for testing / screenshots)
    #[arg(long)]
    pub window: bool,

    /// Initial window size WxH when --window is set (e.g. 1280x540)
    #[arg(long)]
    pub size: Option<String>,

    /// Exit cleanly after N seconds (useful for automated tests and benchmarks)
    #[arg(long)]
    pub exit_after: Option<f64>,

    /// Path to a TOML config file (defaults to ~/.config/omarchy-particles/config.toml if present)
    #[arg(long, short)]
    pub config: Option<PathBuf>,

    /// Print the default config.toml to stdout and exit
    #[arg(long)]
    pub print_default_config: bool,

    /// Graphics backend (auto prefers Vulkan and falls back to GL)
    #[arg(long, value_enum)]
    pub backend: Option<Backend>,

    /// GPU selection preference
    #[arg(long, value_enum)]
    pub gpu: Option<GpuPreference>,

    /// Override frame-rate cap (1..240)
    #[arg(long)]
    pub fps: Option<u32>,

    /// Primary particle/link color ("omarchy", #RRGGBB, or #RGB)
    #[arg(long, alias = "teal")]
    pub primary: Option<String>,

    /// Secondary particle/link color (#RRGGBB, #RGB, or "omarchy")
    #[arg(long, alias = "rosa")]
    pub secondary: Option<String>,

    /// Share of secondary-colored particles (0.0 .. 1.0)
    #[arg(long, alias = "rosa-share")]
    pub secondary_share: Option<f32>,

    /// Comma-separated palette of colors (overrides primary/secondary when set)
    #[arg(long, value_delimiter = ',')]
    pub palette: Option<Vec<String>>,

    /// Background color (#RRGGBB or #RGB)
    #[arg(long)]
    pub background: Option<String>,

    /// Target particles per 800x1000 logical pixels
    #[arg(long)]
    pub density: Option<f32>,

    /// Fixed particle count per output (overrides density)
    #[arg(long)]
    pub count: Option<usize>,

    /// Minimum base particle radius in logical pixels
    #[arg(long)]
    pub size_min: Option<f32>,

    /// Maximum base particle radius in logical pixels
    #[arg(long)]
    pub size_max: Option<f32>,

    /// Depth distribution exponent (z = rand^depth_curve)
    #[arg(long)]
    pub depth_curve: Option<f32>,

    /// Disable connecting links between nearby particles
    #[arg(long)]
    pub no_links: bool,

    /// Maximum link distance in logical pixels
    #[arg(long)]
    pub link_distance: Option<f32>,

    /// Base link opacity at distance 0
    #[arg(long)]
    pub link_opacity: Option<f32>,

    /// Link stroke width in logical pixels
    #[arg(long)]
    pub link_width: Option<f32>,

    /// Link coloring mode
    #[arg(long, value_enum)]
    pub link_color_mode: Option<LinkColorMode>,

    /// Drift speed per 60 Hz frame
    #[arg(long)]
    pub speed: Option<f32>,

    /// Disable particle aging/burn-off
    #[arg(long)]
    pub immortal: bool,

    /// Minimum particle lifetime in seconds
    #[arg(long)]
    pub life_min: Option<f32>,

    /// Maximum particle lifetime in seconds
    #[arg(long)]
    pub life_max: Option<f32>,

    /// Initial burst flash duration in seconds
    #[arg(long)]
    pub flash: Option<f32>,

    /// Final burn-off duration in seconds
    #[arg(long)]
    pub burn_off: Option<f32>,

    /// Disable automatic replacement bursts
    #[arg(long)]
    pub no_auto_burst: bool,

    /// Minimum auto-burst size
    #[arg(long)]
    pub burst_min: Option<u32>,

    /// Maximum auto-burst size
    #[arg(long)]
    pub burst_max: Option<u32>,

    /// Particles spawned per click in background mode (0 disables)
    #[arg(long)]
    pub click_burst: Option<u32>,

    /// Hard cap multiplier relative to target particle count
    #[arg(long)]
    pub cap_factor: Option<f32>,

    /// Disable soft glows around close/flashing particles
    #[arg(long)]
    pub no_glow: bool,

    /// Glow radius multiplier relative to particle radius
    #[arg(long)]
    pub glow_scale: Option<f32>,

    /// Pointer travel (logical px, Manhattan) before screensaver dismisses
    #[arg(long)]
    pub dismiss_distance: Option<f32>,

    /// Screensaver startup grace period in ms before pointer motion dismisses
    #[arg(long)]
    pub grace_ms: Option<u64>,

    /// Screensaver fade-in duration in ms
    #[arg(long)]
    pub fade_in_ms: Option<u32>,

    /// Screensaver fade-out duration in ms
    #[arg(long)]
    pub fade_out_ms: Option<u32>,

    /// Layer-shell namespace override
    #[arg(long)]
    pub namespace: Option<String>,

    /// Only attach to specific output name(s) (repeatable; default is all outputs)
    #[arg(long = "output")]
    pub outputs: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FileConfig {
    colors: FileColors,
    particles: FileParticles,
    links: FileLinks,
    glow: FileGlow,
    lifecycle: FileLifecycle,
    bursts: FileBursts,
    behavior: FileBehavior,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FileColors {
    primary: Option<String>,
    teal: Option<String>,
    secondary: Option<String>,
    rosa: Option<String>,
    secondary_share: Option<f32>,
    rosa_share: Option<f32>,
    palette: Option<Vec<String>>,
    background: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FileParticles {
    density: Option<f32>,
    count: Option<usize>,
    cap_factor: Option<f32>,
    size_min: Option<f32>,
    size_max: Option<f32>,
    depth_curve: Option<f32>,
    depth_size_min: Option<f32>,
    depth_size_max: Option<f32>,
    depth_alpha_min: Option<f32>,
    depth_alpha_max: Option<f32>,
    speed: Option<f32>,
    parallax_min: Option<f32>,
    parallax_max: Option<f32>,
    // Legacy flat keys kept for backwards compatibility
    link_distance: Option<f32>,
    link_opacity: Option<f32>,
    link_width: Option<f32>,
    life_min: Option<f32>,
    life_max: Option<f32>,
    flash: Option<f32>,
    burn_off: Option<f32>,
    burst_min: Option<u32>,
    burst_max: Option<u32>,
    click_burst: Option<u32>,
    glow: Option<bool>,
    glow_scale: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FileLinks {
    enabled: Option<bool>,
    distance: Option<f32>,
    opacity: Option<f32>,
    max_opacity: Option<f32>,
    width: Option<f32>,
    color_mode: Option<LinkColorMode>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FileGlow {
    enabled: Option<bool>,
    scale: Option<f32>,
    depth_threshold: Option<f32>,
    intensity: Option<f32>,
    depth_boost: Option<f32>,
    max_opacity: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FileLifecycle {
    immortal: Option<bool>,
    life_min: Option<f32>,
    life_max: Option<f32>,
    flash_duration: Option<f32>,
    flash: Option<f32>,
    flash_brightness: Option<f32>,
    flash_scale: Option<f32>,
    burn_off_duration: Option<f32>,
    burn_off: Option<f32>,
    burn_off_curve: Option<f32>,
    burn_off_min_scale: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FileBursts {
    auto_burst: Option<bool>,
    min: Option<u32>,
    max: Option<u32>,
    jitter: Option<f32>,
    spread: Option<f32>,
    kick: Option<f32>,
    click: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FileBehavior {
    background_fps: Option<u32>,
    screensaver_fps: Option<u32>,
    dismiss_distance: Option<f32>,
    grace_ms: Option<u64>,
    fade_in_ms: Option<u32>,
    fade_out_ms: Option<u32>,
    lock_cmd: Option<String>,
    lock_fallback_ms: Option<u64>,
    backend: Option<Backend>,
    gpu: Option<GpuPreference>,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub mode: Mode,
    pub lock: bool,
    pub lock_cmd: String,
    pub lock_fallback_ms: u64,
    pub window: bool,
    pub window_size: (u32, u32),
    pub exit_after: Option<f64>,
    pub backend: Backend,
    pub gpu: GpuPreference,
    pub fps: u32,
    pub namespace: String,
    pub outputs: Vec<String>,

    // Colors
    pub primary: Rgb,
    pub secondary: Rgb,
    pub secondary_share: f32,
    pub palette: Vec<Rgb>,
    pub background: Rgb,

    // Particles
    pub density: f32,
    pub count: Option<usize>,
    pub cap_factor: f32,
    pub size_min: f32,
    pub size_max: f32,
    pub depth_curve: f32,
    pub depth_size_min: f32,
    pub depth_size_max: f32,
    pub depth_alpha_min: f32,
    pub depth_alpha_max: f32,
    pub speed: f32,
    pub parallax_min: f32,
    pub parallax_max: f32,

    // Links
    pub links_enabled: bool,
    pub link_distance: f32,
    pub link_opacity: f32,
    pub link_max_opacity: f32,
    pub link_width: f32,
    pub link_color_mode: LinkColorMode,

    // Glow
    pub glow: bool,
    pub glow_scale: f32,
    pub glow_depth_threshold: f32,
    pub glow_intensity: f32,
    pub glow_depth_boost: f32,
    pub glow_max_opacity: f32,

    // Lifecycle
    pub immortal: bool,
    pub life_min: f32,
    pub life_max: f32,
    pub flash: f32,
    pub flash_brightness: f32,
    pub flash_scale: f32,
    pub burn_off: f32,
    pub burn_off_curve: f32,
    pub burn_off_min_scale: f32,

    // Bursts
    pub auto_burst: bool,
    pub burst_min: u32,
    pub burst_max: u32,
    pub burst_jitter: f32,
    pub burst_spread: f32,
    pub burst_kick: f32,
    pub click_burst: u32,

    // Behavior
    pub dismiss_distance: f32,
    pub grace_ms: u64,
    pub fade_in_ms: u32,
    pub fade_out_ms: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            mode: Mode::Screensaver,
            lock: false,
            lock_cmd: "omarchy-system-lock".to_string(),
            lock_fallback_ms: 4000,
            window: false,
            window_size: (1280, 720),
            exit_after: None,
            backend: Backend::Auto,
            gpu: GpuPreference::Auto,
            fps: 60,
            namespace: "omarchy-particles-screensaver".to_string(),
            outputs: Vec::new(),

            primary: Rgb::TEAL,
            secondary: Rgb::ROSA,
            secondary_share: 1.0 / 3.0,
            palette: Vec::new(),
            background: Rgb::BLACK,

            density: 140.0,
            count: None,
            cap_factor: 1.3,
            size_min: 1.0,
            size_max: 3.0,
            depth_curve: 1.4,
            depth_size_min: 0.6,
            depth_size_max: 1.5,
            depth_alpha_min: 0.35,
            depth_alpha_max: 0.95,
            speed: 2.0,
            parallax_min: 0.6,
            parallax_max: 1.2,

            links_enabled: true,
            link_distance: 150.0,
            link_opacity: 0.4,
            link_max_opacity: 0.5,
            link_width: 1.0,
            link_color_mode: LinkColorMode::Matching,

            glow: true,
            glow_scale: 3.2,
            glow_depth_threshold: 0.6,
            glow_intensity: 0.12,
            glow_depth_boost: 0.25,
            glow_max_opacity: 0.5,

            immortal: false,
            life_min: 25.0,
            life_max: 50.0,
            flash: 0.5,
            flash_brightness: 0.8,
            flash_scale: 0.7,
            burn_off: 18.0,
            burn_off_curve: 1.6,
            burn_off_min_scale: 0.55,

            auto_burst: true,
            burst_min: 2,
            burst_max: 5,
            burst_jitter: 0.3,
            burst_spread: 12.0,
            burst_kick: 1.8,
            click_burst: 6,

            dismiss_distance: 24.0,
            grace_ms: 250,
            fade_in_ms: 600,
            fade_out_ms: 120,
        }
    }
}

impl Config {
    pub fn load(cli: Cli) -> Result<Self> {
        let file = load_file_config(cli.config.as_deref())?;
        let mut cfg = Self {
            mode: cli.mode,
            lock: cli.lock,
            window: cli.window,
            exit_after: cli.exit_after,
            outputs: cli.outputs,
            // Automatically follow the active Omarchy theme accent by default,
            // falling back to #29B7B3 when no Omarchy theme is present.
            primary: read_omarchy_accent().unwrap_or(Rgb::TEAL),
            ..Self::default()
        };

        if let Some(size_str) = cli.size {
            cfg.window_size = parse_size(&size_str)?;
        }

        // Colors
        if let Some(s) = cli.primary.or(file.colors.primary).or(file.colors.teal) {
            cfg.primary = Rgb::parse(&s)?;
        }
        if let Some(s) = cli.secondary.or(file.colors.secondary).or(file.colors.rosa) {
            cfg.secondary = Rgb::parse(&s)?;
        }
        if let Some(share) = cli
            .secondary_share
            .or(file.colors.secondary_share)
            .or(file.colors.rosa_share)
        {
            cfg.secondary_share = share.clamp(0.0, 1.0);
        }
        if let Some(raw_palette) = cli.palette.or(file.colors.palette) {
            let mut parsed = Vec::with_capacity(raw_palette.len());
            for entry in raw_palette {
                if !entry.trim().is_empty() {
                    parsed.push(Rgb::parse(&entry)?);
                }
            }
            cfg.palette = parsed;
        }
        if let Some(bg) = cli.background.or(file.colors.background) {
            cfg.background = Rgb::parse(&bg)?;
        }

        // Particles
        if let Some(v) = cli.density.or(file.particles.density) {
            cfg.density = v.max(0.0);
        }
        if let Some(v) = cli.count.or(file.particles.count) {
            cfg.count = Some(v);
        }
        if let Some(v) = cli.cap_factor.or(file.particles.cap_factor) {
            cfg.cap_factor = v.max(1.0);
        }
        if let Some(v) = cli.size_min.or(file.particles.size_min) {
            cfg.size_min = v.max(0.2);
        }
        if let Some(v) = cli.size_max.or(file.particles.size_max) {
            cfg.size_max = v.max(cfg.size_min);
        } else if cfg.size_max < cfg.size_min {
            cfg.size_max = cfg.size_min;
        }
        if let Some(v) = cli.depth_curve.or(file.particles.depth_curve) {
            cfg.depth_curve = v.max(0.1);
        }
        if let Some(v) = file.particles.depth_size_min {
            cfg.depth_size_min = v.max(0.05);
        }
        if let Some(v) = file.particles.depth_size_max {
            cfg.depth_size_max = v.max(cfg.depth_size_min);
        }
        if let Some(v) = file.particles.depth_alpha_min {
            cfg.depth_alpha_min = v.clamp(0.0, 1.0);
        }
        if let Some(v) = file.particles.depth_alpha_max {
            cfg.depth_alpha_max = v.clamp(cfg.depth_alpha_min, 1.0);
        }
        if let Some(v) = cli.speed.or(file.particles.speed) {
            cfg.speed = v.max(0.0);
        }
        if let Some(v) = file.particles.parallax_min {
            cfg.parallax_min = v.max(0.0);
        }
        if let Some(v) = file.particles.parallax_max {
            cfg.parallax_max = v.max(cfg.parallax_min);
        }

        // Links
        if let Some(v) = file.links.enabled {
            cfg.links_enabled = v;
        }
        if cli.no_links {
            cfg.links_enabled = false;
        }
        if let Some(v) = cli
            .link_distance
            .or(file.links.distance)
            .or(file.particles.link_distance)
        {
            cfg.link_distance = v.max(1.0);
        }
        if let Some(v) = cli
            .link_opacity
            .or(file.links.opacity)
            .or(file.particles.link_opacity)
        {
            cfg.link_opacity = v.clamp(0.0, 1.0);
        }
        if let Some(v) = file.links.max_opacity {
            cfg.link_max_opacity = v.clamp(0.0, 1.0);
        }
        if let Some(v) = cli
            .link_width
            .or(file.links.width)
            .or(file.particles.link_width)
        {
            cfg.link_width = v.max(0.25);
        }
        if let Some(v) = cli.link_color_mode.or(file.links.color_mode) {
            cfg.link_color_mode = v;
        }

        // Glow
        if let Some(v) = file.glow.enabled.or(file.particles.glow) {
            cfg.glow = v;
        }
        if cli.no_glow {
            cfg.glow = false;
        }
        if let Some(v) = cli
            .glow_scale
            .or(file.glow.scale)
            .or(file.particles.glow_scale)
        {
            cfg.glow_scale = v.max(1.0);
        }
        if let Some(v) = file.glow.depth_threshold {
            cfg.glow_depth_threshold = v.clamp(0.0, 1.0);
        }
        if let Some(v) = file.glow.intensity {
            cfg.glow_intensity = v.clamp(0.0, 1.0);
        }
        if let Some(v) = file.glow.depth_boost {
            cfg.glow_depth_boost = v.max(0.0);
        }
        if let Some(v) = file.glow.max_opacity {
            cfg.glow_max_opacity = v.clamp(0.0, 1.0);
        }

        // Lifecycle
        if let Some(v) = file.lifecycle.immortal {
            cfg.immortal = v;
        }
        if cli.immortal {
            cfg.immortal = true;
        }
        if let Some(v) = cli
            .life_min
            .or(file.lifecycle.life_min)
            .or(file.particles.life_min)
        {
            cfg.life_min = v.max(0.5);
        }
        if let Some(v) = cli
            .life_max
            .or(file.lifecycle.life_max)
            .or(file.particles.life_max)
        {
            cfg.life_max = v.max(cfg.life_min);
        } else if cfg.life_max < cfg.life_min {
            cfg.life_max = cfg.life_min;
        }
        if let Some(v) = cli
            .flash
            .or(file.lifecycle.flash_duration)
            .or(file.lifecycle.flash)
            .or(file.particles.flash)
        {
            cfg.flash = v.max(0.0);
        }
        if let Some(v) = file.lifecycle.flash_brightness {
            cfg.flash_brightness = v.max(0.0);
        }
        if let Some(v) = file.lifecycle.flash_scale {
            cfg.flash_scale = v.max(0.0);
        }
        if let Some(v) = cli
            .burn_off
            .or(file.lifecycle.burn_off_duration)
            .or(file.lifecycle.burn_off)
            .or(file.particles.burn_off)
        {
            cfg.burn_off = v.max(0.0);
        }
        if let Some(v) = file.lifecycle.burn_off_curve {
            cfg.burn_off_curve = v.max(0.1);
        }
        if let Some(v) = file.lifecycle.burn_off_min_scale {
            cfg.burn_off_min_scale = v.clamp(0.05, 1.0);
        }

        // Bursts
        if let Some(v) = file.bursts.auto_burst {
            cfg.auto_burst = v;
        }
        if cli.no_auto_burst {
            cfg.auto_burst = false;
        }
        if let Some(v) = cli
            .burst_min
            .or(file.bursts.min)
            .or(file.particles.burst_min)
        {
            cfg.burst_min = v;
        }
        if let Some(v) = cli
            .burst_max
            .or(file.bursts.max)
            .or(file.particles.burst_max)
        {
            cfg.burst_max = v.max(cfg.burst_min);
        } else if cfg.burst_max < cfg.burst_min {
            cfg.burst_max = cfg.burst_min;
        }
        if let Some(v) = file.bursts.jitter {
            cfg.burst_jitter = v.clamp(0.0, 0.95);
        }
        if let Some(v) = file.bursts.spread {
            cfg.burst_spread = v.max(0.0);
        }
        if let Some(v) = file.bursts.kick {
            cfg.burst_kick = v.max(0.0);
        }
        if let Some(v) = cli
            .click_burst
            .or(file.bursts.click)
            .or(file.particles.click_burst)
        {
            cfg.click_burst = v;
        }

        // Behavior
        let default_fps = match cfg.mode {
            Mode::Background => file.behavior.background_fps.unwrap_or(60),
            Mode::Screensaver => file.behavior.screensaver_fps.unwrap_or(60),
        };
        cfg.fps = cli.fps.unwrap_or(default_fps).clamp(1, 240);

        if let Some(v) = cli.dismiss_distance.or(file.behavior.dismiss_distance) {
            cfg.dismiss_distance = v.max(0.0);
        }
        if let Some(v) = cli.grace_ms.or(file.behavior.grace_ms) {
            cfg.grace_ms = v;
        }
        if let Some(v) = cli.fade_in_ms.or(file.behavior.fade_in_ms) {
            cfg.fade_in_ms = v;
        }
        if let Some(v) = cli.fade_out_ms.or(file.behavior.fade_out_ms) {
            cfg.fade_out_ms = v;
        }
        if let Some(v) = cli.lock_cmd.or(file.behavior.lock_cmd) {
            cfg.lock_cmd = v;
        }
        if let Some(v) = cli.lock_fallback_ms.or(file.behavior.lock_fallback_ms) {
            cfg.lock_fallback_ms = v.max(500);
        }
        if let Some(v) = cli.backend.or(file.behavior.backend) {
            cfg.backend = v;
        }
        if let Some(v) = cli.gpu.or(file.behavior.gpu) {
            cfg.gpu = v;
        }

        cfg.namespace = cli.namespace.unwrap_or_else(|| match cfg.mode {
            Mode::Background => "omarchy-particles-background".to_string(),
            Mode::Screensaver => "omarchy-particles-screensaver".to_string(),
        });

        Ok(cfg)
    }
}

fn default_config_path() -> Option<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        let p = PathBuf::from(xdg).join("omarchy-particles/config.toml");
        if p.is_file() {
            return Some(p);
        }
    }
    let home = std::env::var_os("HOME")?;
    let p = PathBuf::from(home).join(".config/omarchy-particles/config.toml");
    p.is_file().then_some(p)
}

fn load_file_config(explicit: Option<&Path>) -> Result<FileConfig> {
    let path = match explicit {
        Some(p) => Some(p.to_path_buf()),
        None => default_config_path(),
    };
    let Some(path) = path else {
        return Ok(FileConfig::default());
    };
    let content = std::fs::read_to_string(&path)
        .with_context(|| format!("failed to read config file {}", path.display()))?;
    toml::from_str(&content)
        .with_context(|| format!("failed to parse TOML config {}", path.display()))
}

fn parse_size(s: &str) -> Result<(u32, u32)> {
    let (w, h) = s
        .split_once('x')
        .or_else(|| s.split_once('X'))
        .with_context(|| format!("invalid --size '{s}': expected WxH (e.g. 1280x540)"))?;
    let w: u32 = w.parse().with_context(|| format!("invalid width in '{s}'"))?;
    let h: u32 = h.parse().with_context(|| format!("invalid height in '{s}'"))?;
    if w == 0 || h == 0 {
        bail!("--size dimensions must be non-zero");
    }
    Ok((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_colors() {
        let teal = Rgb::parse("#29B7B3").unwrap();
        assert!((teal.0[0] - 0x29 as f32 / 255.0).abs() < 1e-6);
        assert!((teal.0[1] - 0xB7 as f32 / 255.0).abs() < 1e-6);
        assert!((teal.0[2] - 0xB3 as f32 / 255.0).abs() < 1e-6);

        let short = Rgb::parse("#f0a").unwrap();
        assert!((short.0[0] - 1.0).abs() < 1e-6);
        assert!((short.0[1] - 0.0).abs() < 1e-6);
        assert!((short.0[2] - 0xaa as f32 / 255.0).abs() < 1e-6);
    }

    #[test]
    fn default_toml_parses_all_sections() {
        let parsed: FileConfig = toml::from_str(DEFAULT_CONFIG_TOML).unwrap();
        assert_eq!(parsed.colors.primary.as_deref(), Some("omarchy"));
        assert_eq!(parsed.particles.density, Some(140.0));
        assert_eq!(parsed.particles.depth_curve, Some(1.4));
        assert_eq!(parsed.links.distance, Some(150.0));
        assert_eq!(parsed.links.color_mode, Some(LinkColorMode::Matching));
        assert_eq!(parsed.glow.scale, Some(3.2));
        assert_eq!(parsed.lifecycle.flash_duration, Some(0.5));
        assert_eq!(parsed.lifecycle.burn_off_duration, Some(18.0));
        assert_eq!(parsed.bursts.click, Some(6));
        assert_eq!(parsed.behavior.background_fps, Some(60));
        assert_eq!(parsed.behavior.screensaver_fps, Some(60));
        assert_eq!(parsed.behavior.gpu, Some(GpuPreference::Auto));
    }

    #[test]
    fn example_config_matches_default_constant() {
        assert_eq!(include_str!("../config.example.toml"), DEFAULT_CONFIG_TOML);
    }
}
