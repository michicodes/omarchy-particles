use bytemuck::{Pod, Zeroable};

use crate::config::{Config, LinkColorMode};

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct LinkInstance {
    pub p0: [f32; 2],
    pub p1: [f32; 2],
    pub color: [f32; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct CircleInstance {
    pub pos: [f32; 2],
    pub radius: f32,
    pub _pad: f32,
    pub color: [f32; 4],
}

#[derive(Debug, Clone)]
pub struct Particle {
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub z: f32,
    pub r: f32,
    pub color: [f32; 3],
    pub color_idx: u16,
    pub born: f32,
    pub life: f32,
    pub a: f32,
    pub s: f32,
}

#[derive(Default)]
pub struct InstanceBuffers {
    pub links: Vec<LinkInstance>,
    pub glows: Vec<CircleInstance>,
    pub dots: Vec<CircleInstance>,
}

/// Spatial hash grid stored in flat CSR buffers to avoid per-frame allocations.
#[derive(Default)]
struct SpatialGrid {
    cols: usize,
    rows: usize,
    counts: Vec<usize>,
    offsets: Vec<usize>,
    cursor: Vec<usize>,
    indices: Vec<usize>,
}

impl SpatialGrid {
    fn rebuild(&mut self, particles: &[Particle], width: f32, height: f32, cell_size: f32) {
        let cols = ((width / cell_size).ceil() as usize).saturating_add(1).max(1);
        let rows = ((height / cell_size).ceil() as usize).saturating_add(1).max(1);
        let total = cols * rows;

        self.cols = cols;
        self.rows = rows;
        self.counts.clear();
        self.counts.resize(total, 0);

        let inv = 1.0 / cell_size;
        for p in particles {
            let cx = Self::coord(p.x, inv, cols);
            let cy = Self::coord(p.y, inv, rows);
            self.counts[cx + cy * cols] += 1;
        }

        self.offsets.clear();
        self.offsets.resize(total + 1, 0);
        let mut sum = 0usize;
        for (i, &c) in self.counts.iter().enumerate() {
            self.offsets[i] = sum;
            sum += c;
        }
        self.offsets[total] = sum;

        self.cursor.clear();
        self.cursor.extend_from_slice(&self.offsets[..total]);
        self.indices.resize(particles.len(), 0);

        for (idx, p) in particles.iter().enumerate() {
            let cx = Self::coord(p.x, inv, cols);
            let cy = Self::coord(p.y, inv, rows);
            let cell = cx + cy * cols;
            let pos = self.cursor[cell];
            self.indices[pos] = idx;
            self.cursor[cell] = pos + 1;
        }
    }

    #[inline]
    fn coord(v: f32, inv: f32, limit: usize) -> usize {
        let c = (v * inv).floor() as isize;
        c.clamp(0, (limit - 1) as isize) as usize
    }

    #[inline]
    fn cell_slice(&self, cx: usize, cy: usize) -> &[usize] {
        let cell = cx + cy * self.cols;
        &self.indices[self.offsets[cell]..self.offsets[cell + 1]]
    }
}

pub struct Simulation {
    pub width: f32,
    pub height: f32,
    pub particles: Vec<Particle>,
    pub target: usize,
    pub clock: f32,
    pub next_burst: f32,
    rng: fastrand::Rng,
    grid: SpatialGrid,
}

impl Simulation {
    pub fn new(width: f32, height: f32, seed: Option<u64>) -> Self {
        let rng = match seed {
            Some(s) => fastrand::Rng::with_seed(s),
            None => fastrand::Rng::new(),
        };
        Self {
            width,
            height,
            particles: Vec::new(),
            target: 0,
            clock: 0.0,
            next_burst: 0.0,
            rng,
            grid: SpatialGrid::default(),
        }
    }

    pub fn resize(&mut self, width: f32, height: f32, cfg: &Config) {
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let changed = (self.width - width).abs() > 0.5 || (self.height - height).abs() > 0.5;
        self.width = width;
        self.height = height;
        self.target = Self::compute_target(width, height, cfg);
        if self.particles.is_empty() {
            self.seed(cfg);
        } else if changed {
            for p in &mut self.particles {
                if p.x > width {
                    p.x = p.x.rem_euclid(width);
                }
                if p.y > height {
                    p.y = p.y.rem_euclid(height);
                }
            }
        }
    }

    #[inline]
    pub fn compute_target(width: f32, height: f32, cfg: &Config) -> usize {
        if let Some(fixed) = cfg.count {
            return fixed;
        }
        // Exact formula from Network.qml: Math.round(width * height / 1000 * density / 800)
        ((width * height / 1000.0) * (cfg.density / 800.0))
            .round()
            .max(0.0) as usize
    }

    #[inline]
    fn random(&mut self, min: f32, max: f32) -> f32 {
        min + self.rng.f32() * (max - min)
    }

    fn pick_color(&mut self, cfg: &Config) -> ([f32; 3], u16) {
        if !cfg.palette.is_empty() {
            let idx = self.rng.usize(..cfg.palette.len());
            (cfg.palette[idx].0, idx as u16)
        } else if self.rng.f32() < cfg.secondary_share {
            (cfg.secondary.0, 1)
        } else {
            (cfg.primary.0, 0)
        }
    }

    fn make_particle(&mut self, x: f32, y: f32, kick: f32, cfg: &Config) -> Particle {
        let z = self.rng.f32().powf(cfg.depth_curve);
        let vx = (self.rng.f32() - 0.5) * self.rng.f32() * kick;
        let vy = (self.rng.f32() - 0.5) * self.rng.f32() * kick;
        let base_r = self.random(cfg.size_min, cfg.size_max);
        let depth_scale = cfg.depth_size_min + (cfg.depth_size_max - cfg.depth_size_min) * z;
        let r = base_r * depth_scale;
        let (color, color_idx) = self.pick_color(cfg);
        let life = self.random(cfg.life_min, cfg.life_max);
        Particle {
            x,
            y,
            vx,
            vy,
            z,
            r,
            color,
            color_idx,
            born: self.clock,
            life,
            a: 0.0,
            s: 1.0,
        }
    }

    #[inline]
    pub fn evaluate_envelope(age: f32, life: f32, cfg: &Config) -> (f32, f32) {
        if cfg.immortal {
            if cfg.flash > 0.0 && age < cfg.flash {
                let t = (age / cfg.flash).max(0.0);
                let a = (t * 3.0).min(1.0) * (1.0 + cfg.flash_brightness * (1.0 - t));
                let s = 1.0 + cfg.flash_scale * (1.0 - t);
                return (a, s);
            }
            return (1.0, 1.0);
        }
        let left = life - age;
        if cfg.flash > 0.0 && age < cfg.flash {
            let t = (age / cfg.flash).max(0.0);
            let a = (t * 3.0).min(1.0) * (1.0 + cfg.flash_brightness * (1.0 - t));
            let s = 1.0 + cfg.flash_scale * (1.0 - t);
            (a, s)
        } else if cfg.burn_off > 0.0 && left < cfg.burn_off {
            let u = (left / cfg.burn_off).max(0.0);
            let a = u.powf(cfg.burn_off_curve);
            let s = cfg.burn_off_min_scale + (1.0 - cfg.burn_off_min_scale) * u;
            (a, s)
        } else {
            (1.0, 1.0)
        }
    }

    pub fn seed(&mut self, cfg: &Config) {
        self.target = Self::compute_target(self.width, self.height, cfg);
        self.particles.clear();
        self.particles
            .reserve((self.target as f32 * cfg.cap_factor).ceil() as usize + 8);
        for _ in 0..self.target {
            let x = self.rng.f32() * self.width;
            let y = self.rng.f32() * self.height;
            let mut p = self.make_particle(x, y, 1.0, cfg);
            if cfg.immortal {
                p.born = self.clock - cfg.flash - 1.0;
            } else {
                // Already mid-life so they don't all burn off together.
                let span = (p.life - cfg.flash).max(0.0);
                p.born = self.clock - self.rng.f32() * span;
            }
            let (a, s) = Self::evaluate_envelope(self.clock - p.born, p.life, cfg);
            p.a = a;
            p.s = s;
            self.particles.push(p);
        }
    }

    pub fn burst(&mut self, x: f32, y: f32, count: u32, cfg: &Config) {
        if count == 0 {
            return;
        }
        let cap = (self.target as f32) * cfg.cap_factor;
        let spread = cfg.burst_spread;
        for _ in 0..count {
            if (self.particles.len() as f32) >= cap {
                break;
            }
            let px = x + self.random(-spread, spread);
            let py = y + self.random(-spread, spread);
            let mut p = self.make_particle(px, py, cfg.burst_kick, cfg);
            let (a, s) = Self::evaluate_envelope(0.0, p.life, cfg);
            p.a = a;
            p.s = s;
            self.particles.push(p);
        }
    }

    fn auto_burst(&mut self, cfg: &Config) {
        if self.target == 0 || cfg.immortal || !cfg.auto_burst {
            self.next_burst = self.clock + 1.0;
            return;
        }
        let count = self
            .random(cfg.burst_min as f32, cfg.burst_max as f32)
            .round()
            .max(0.0) as u32;
        let x = self.rng.f32() * self.width;
        let y = self.rng.f32() * self.height;
        self.burst(x, y, count, cfg);

        let avg_life = (cfg.life_min + cfg.life_max) * 0.5;
        let per_second = (self.target as f32) / avg_life.max(0.1);
        let avg_burst = (cfg.burst_min + cfg.burst_max) as f32 * 0.5;
        let jitter = self.random(1.0 - cfg.burst_jitter, 1.0 + cfg.burst_jitter);
        let interval = jitter * avg_burst / per_second.max(1e-4);
        self.next_burst = self.clock + interval;
    }

    /// Advance simulation by `dt_seconds` (capped at 0.1s like Network.qml).
    pub fn step(&mut self, dt_seconds: f32, cfg: &Config) {
        if self.width <= 0.0 || self.height <= 0.0 {
            return;
        }
        if self.particles.is_empty() && (cfg.count.unwrap_or(0) > 0 || cfg.density > 0.0) {
            self.seed(cfg);
        }

        let seconds = dt_seconds.clamp(0.0, 0.1);
        let frames = seconds * 60.0;
        self.clock += seconds;

        if cfg.auto_burst && !cfg.immortal && self.clock >= self.next_burst {
            self.auto_burst(cfg);
        }

        let w = self.width;
        let h = self.height;
        let clock = self.clock;
        let speed = cfg.speed;
        let p_min = cfg.parallax_min;
        let p_span = cfg.parallax_max - cfg.parallax_min;
        let immortal = cfg.immortal;

        self.particles.retain_mut(|p| {
            let age = clock - p.born;
            if !immortal && age > p.life {
                return false;
            }
            let s = speed * frames * (p_min + p_span * p.z);
            p.x += p.vx * s;
            p.y += p.vy * s;
            if p.x - p.r > w {
                p.x = -p.r;
            } else if p.x + p.r < 0.0 {
                p.x = w + p.r;
            }
            if p.y - p.r > h {
                p.y = -p.r;
            } else if p.y + p.r < 0.0 {
                p.y = h + p.r;
            }
            let (a, scale) = Self::evaluate_envelope(age, p.life, cfg);
            p.a = a;
            p.s = scale;
            true
        });
    }

    #[inline]
    fn link_rgb(a: &Particle, b: &Particle, cfg: &Config) -> [f32; 3] {
        match cfg.link_color_mode {
            LinkColorMode::Matching => {
                if a.color_idx == b.color_idx {
                    a.color
                } else {
                    cfg.primary.0
                }
            }
            LinkColorMode::Blend => [
                (a.color[0] + b.color[0]) * 0.5,
                (a.color[1] + b.color[1]) * 0.5,
                (a.color[2] + b.color[2]) * 0.5,
            ],
            LinkColorMode::Primary => cfg.primary.0,
            LinkColorMode::Secondary => cfg.secondary.0,
        }
    }

    pub fn build_instances(&mut self, cfg: &Config, out: &mut InstanceBuffers) {
        out.links.clear();
        out.glows.clear();
        out.dots.clear();

        if self.particles.is_empty() || self.width <= 0.0 || self.height <= 0.0 {
            return;
        }

        if cfg.links_enabled && cfg.link_opacity > 0.0 {
            let l = cfg.link_distance;
            let d2_max = l * l;
            let inv_l = 1.0 / l;
            let link_opacity = cfg.link_opacity;
            let max_opacity = cfg.link_max_opacity;

            self.grid.rebuild(&self.particles, self.width, self.height, l);
            let cols = self.grid.cols;
            let rows = self.grid.rows;

            for (i, a) in self.particles.iter().enumerate() {
                if a.a <= 0.0 {
                    continue;
                }
                let cx = SpatialGrid::coord(a.x, inv_l, cols) as isize;
                let cy = SpatialGrid::coord(a.y, inv_l, rows) as isize;

                let y0 = (cy - 1).max(0) as usize;
                let y1 = (cy + 1).min((rows - 1) as isize) as usize;
                let x0 = (cx - 1).max(0) as usize;
                let x1 = (cx + 1).min((cols - 1) as isize) as usize;

                for ny in y0..=y1 {
                    for nx in x0..=x1 {
                        for &j in self.grid.cell_slice(nx, ny) {
                            if j <= i {
                                continue;
                            }
                            let b = &self.particles[j];
                            if b.a <= 0.0 {
                                continue;
                            }
                            let dx = a.x - b.x;
                            let dy = a.y - b.y;
                            let d2 = dx * dx + dy * dy;
                            if d2 > d2_max {
                                continue;
                            }
                            let dist_factor = link_opacity - link_opacity * d2.sqrt() * inv_l;
                            let depth_factor = 0.55 + 0.7 * (a.z + b.z) * 0.5;
                            let life_factor = a.a.min(b.a).min(1.0);
                            let alpha = (dist_factor * depth_factor * life_factor).min(max_opacity);
                            if alpha <= 0.01 {
                                continue;
                            }
                            let rgb = Self::link_rgb(a, b, cfg);
                            out.links.push(LinkInstance {
                                p0: [a.x, a.y],
                                p1: [b.x, b.y],
                                color: [rgb[0], rgb[1], rgb[2], alpha],
                            });
                        }
                    }
                }
            }
        }

        let alpha_min = cfg.depth_alpha_min;
        let alpha_span = cfg.depth_alpha_max - cfg.depth_alpha_min;

        for p in &self.particles {
            if p.a <= 0.0 {
                continue;
            }
            let r = p.r * p.s;
            let rgb = p.color;
            if cfg.glow && (p.z > cfg.glow_depth_threshold || p.s > 1.05) {
                let extra = (p.z - cfg.glow_depth_threshold).max(0.0);
                let glow_alpha = ((cfg.glow_intensity + cfg.glow_depth_boost * extra) * p.a)
                    .min(cfg.glow_max_opacity);
                if glow_alpha > 0.002 {
                    out.glows.push(CircleInstance {
                        pos: [p.x, p.y],
                        radius: r * cfg.glow_scale,
                        _pad: 0.0,
                        color: [rgb[0], rgb[1], rgb[2], glow_alpha],
                    });
                }
            }
            let dot_alpha = ((alpha_min + alpha_span * p.z) * p.a).min(1.0);
            if dot_alpha > 0.002 {
                out.dots.push(CircleInstance {
                    pos: [p.x, p.y],
                    radius: r,
                    _pad: 0.0,
                    color: [rgb[0], rgb[1], rgb[2], dot_alpha],
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Rgb;

    #[test]
    fn target_count_matches_qml_formula_and_fixed_override() {
        let mut cfg = Config::default();
        // 2560 * 1080 / 1000 * 140 / 800 = 483.84 -> 484
        assert_eq!(Simulation::compute_target(2560.0, 1080.0, &cfg), 484);
        assert_eq!(Simulation::compute_target(800.0, 800.0, &cfg), 112);

        cfg.count = Some(250);
        assert_eq!(Simulation::compute_target(2560.0, 1080.0, &cfg), 250);
    }

    #[test]
    fn envelope_flash_steady_and_burn_off() {
        let cfg = Config::default();
        let (a0, s0) = Simulation::evaluate_envelope(0.0, 40.0, &cfg);
        assert_eq!(a0, 0.0);
        assert!((s0 - 1.7).abs() < 1e-5);

        // Peak overshoot during flash (~t = 1/3)
        let (a_peak, s_peak) = Simulation::evaluate_envelope(0.5 / 3.0, 40.0, &cfg);
        assert!(a_peak > 1.4, "expected overshoot > 1.4, got {a_peak}");
        assert!(s_peak > 1.3);

        // Steady mid-life
        let (a_mid, s_mid) = Simulation::evaluate_envelope(10.0, 40.0, &cfg);
        assert_eq!((a_mid, s_mid), (1.0, 1.0));

        // Burn-off near end
        let (a_end, s_end) = Simulation::evaluate_envelope(39.0, 40.0, &cfg);
        assert!(a_end < 0.05 && a_end > 0.0);
        assert!(s_end > 0.55 && s_end < 0.65);
    }

    #[test]
    fn immortal_mode_keeps_particles_alive() {
        let cfg = Config {
            immortal: true,
            count: Some(50),
            ..Config::default()
        };
        let mut sim = Simulation::new(1280.0, 720.0, Some(7));
        sim.seed(&cfg);
        for _ in 0..(120 * 30) {
            sim.step(1.0 / 30.0, &cfg);
        }
        assert_eq!(sim.particles.len(), 50);
    }

    #[test]
    fn burst_respects_cap() {
        let cfg = Config::default();
        let mut sim = Simulation::new(1280.0, 720.0, Some(42));
        sim.seed(&cfg);
        let cap = (sim.target as f32 * cfg.cap_factor).ceil() as usize;
        for _ in 0..100 {
            sim.burst(500.0, 300.0, 10, &cfg);
        }
        assert!(sim.particles.len() <= cap);
    }

    #[test]
    fn steady_state_population_stays_stable() {
        let cfg = Config::default();
        let mut sim = Simulation::new(1920.0, 1080.0, Some(12345));
        sim.seed(&cfg);
        let target = sim.target;
        for _ in 0..(120 * 30) {
            sim.step(1.0 / 30.0, &cfg);
        }
        let n = sim.particles.len();
        assert!(
            n >= (target as f32 * 0.70) as usize && n <= (target as f32 * 1.31) as usize,
            "population drifted out of steady state: {n} vs target {target}"
        );
    }

    #[test]
    fn link_color_modes_matching_and_blend() {
        let mut cfg = Config::default();
        let mut sim = Simulation::new(400.0, 400.0, Some(1));
        sim.particles = vec![
            Particle {
                x: 100.0,
                y: 100.0,
                vx: 0.0,
                vy: 0.0,
                z: 0.8,
                r: 2.0,
                color: cfg.secondary.0,
                color_idx: 1,
                born: -5.0,
                life: 40.0,
                a: 1.0,
                s: 1.0,
            },
            Particle {
                x: 150.0,
                y: 100.0,
                vx: 0.0,
                vy: 0.0,
                z: 0.8,
                r: 2.0,
                color: cfg.secondary.0,
                color_idx: 1,
                born: -5.0,
                life: 40.0,
                a: 1.0,
                s: 1.0,
            },
            Particle {
                x: 100.0,
                y: 150.0,
                vx: 0.0,
                vy: 0.0,
                z: 0.8,
                r: 2.0,
                color: cfg.primary.0,
                color_idx: 0,
                born: -5.0,
                life: 40.0,
                a: 1.0,
                s: 1.0,
            },
        ];

        // Matching: only the secondary-secondary pair uses secondary
        let mut bufs = InstanceBuffers::default();
        sim.build_instances(&cfg, &mut bufs);
        assert_eq!(bufs.links.len(), 3);
        let rosa_links = bufs
            .links
            .iter()
            .filter(|l| (l.color[0] - cfg.secondary.0[0]).abs() < 1e-4)
            .count();
        assert_eq!(rosa_links, 1);

        // Blend: mixed pairs average the two endpoint colors
        cfg.link_color_mode = LinkColorMode::Blend;
        sim.build_instances(&cfg, &mut bufs);
        let expected_mid_r = (cfg.primary.0[0] + cfg.secondary.0[0]) * 0.5;
        let blended = bufs
            .links
            .iter()
            .filter(|l| (l.color[0] - expected_mid_r).abs() < 1e-4)
            .count();
        assert_eq!(blended, 2);

        // Disabled links
        cfg.links_enabled = false;
        sim.build_instances(&cfg, &mut bufs);
        assert!(bufs.links.is_empty());

        // Custom palette
        cfg.links_enabled = true;
        cfg.palette = vec![Rgb([1.0, 0.0, 0.0]), Rgb([0.0, 1.0, 0.0])];
        let mut sim2 = Simulation::new(400.0, 400.0, Some(99));
        sim2.seed(&cfg);
        assert!(sim2.particles.iter().all(|p| p.color == [1.0, 0.0, 0.0] || p.color == [0.0, 1.0, 0.0]));
    }
}
