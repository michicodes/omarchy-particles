struct Globals {
    viewport_size: vec2<f32>,
    scale: f32,
    link_half_width: f32,
    global_alpha: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
}

@group(0) @binding(0)
var<uniform> globals: Globals;

fn logical_to_clip(p: vec2<f32>) -> vec4<f32> {
    let ndc = vec2<f32>(
        (p.x / globals.viewport_size.x) * 2.0 - 1.0,
        1.0 - (p.y / globals.viewport_size.y) * 2.0,
    );
    return vec4<f32>(ndc, 0.0, 1.0);
}

// ---------- Links ----------

struct LinkIn {
    @location(0) p0: vec2<f32>,
    @location(1) p1: vec2<f32>,
    @location(2) color: vec4<f32>,
}

struct LinkOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) perp_dist: f32,
    @location(2) along: f32,
    @location(3) half_len: f32,
    @location(4) eff_half_w: f32,
}

@vertex
fn vs_link(@builtin(vertex_index) vid: u32, inst: LinkIn) -> LinkOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0,  1.0),
    );
    let c = corners[vid];
    let delta = inst.p1 - inst.p0;
    let len = length(delta);
    let dir = select(vec2<f32>(1.0, 0.0), delta / len, len > 1e-4);
    let normal = vec2<f32>(-dir.y, dir.x);
    let mid = (inst.p0 + inst.p1) * 0.5;
    let half_len = len * 0.5;

    let aa = 1.0 / max(globals.scale, 1.0);
    let min_half_w = 0.5 * aa;
    let eff_half_w = max(globals.link_half_width, min_half_w);
    let thin_attenuation = clamp(globals.link_half_width / min_half_w, 0.0, 1.0);

    let pad_along = half_len + aa;
    let pad_perp = eff_half_w + aa;

    let along = c.x * pad_along;
    let perp = c.y * pad_perp;
    let pos = mid + dir * along + normal * perp;

    var out: LinkOut;
    out.clip_pos = logical_to_clip(pos);
    out.color = vec4<f32>(inst.color.rgb, inst.color.a * thin_attenuation);
    out.perp_dist = perp;
    out.along = along;
    out.half_len = half_len;
    out.eff_half_w = eff_half_w;
    return out;
}

@fragment
fn fs_link(in: LinkOut) -> @location(0) vec4<f32> {
    let aa = 1.0 / max(globals.scale, 1.0);
    let cov_w = 1.0 - smoothstep(max(in.eff_half_w - 0.5 * aa, 0.0), in.eff_half_w + 0.5 * aa, abs(in.perp_dist));
    let cov_l = 1.0 - smoothstep(max(in.half_len - 0.5 * aa, 0.0), in.half_len + 0.5 * aa, abs(in.along));
    let a = in.color.a * cov_w * cov_l;
    if (a <= 0.001) {
        discard;
    }
    return vec4<f32>(in.color.rgb * a * globals.global_alpha, a);
}

// ---------- Glows & Dots ----------

struct CircleIn {
    @location(0) pos: vec2<f32>,
    @location(1) radius: f32,
    @location(2) color: vec4<f32>,
}

struct CircleOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) local_px: vec2<f32>,
    @location(2) radius: f32,
}

@vertex
fn vs_circle(@builtin(vertex_index) vid: u32, inst: CircleIn) -> CircleOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0,  1.0),
    );
    let c = corners[vid];
    let aa = 1.0 / max(globals.scale, 1.0);
    let extent = inst.radius + aa;
    let local_px = c * extent;

    var out: CircleOut;
    out.clip_pos = logical_to_clip(inst.pos + local_px);
    out.color = inst.color;
    out.local_px = local_px;
    out.radius = inst.radius;
    return out;
}

@fragment
fn fs_glow(in: CircleOut) -> @location(0) vec4<f32> {
    let dist = length(in.local_px) / max(in.radius, 1e-4);
    if (dist >= 1.0) {
        discard;
    }
    // Smooth radial falloff: bright around the core dot, softly fading to zero at radius.
    let t = 1.0 - dist;
    let falloff = t * t * (3.0 - 2.0 * t);
    let a = in.color.a * falloff;
    if (a <= 0.001) {
        discard;
    }
    return vec4<f32>(in.color.rgb * a * globals.global_alpha, a);
}

@fragment
fn fs_dot(in: CircleOut) -> @location(0) vec4<f32> {
    let aa = 1.0 / max(globals.scale, 1.0);
    let d = length(in.local_px);
    let cov = 1.0 - smoothstep(max(in.radius - 0.5 * aa, 0.0), in.radius + 0.5 * aa, d);
    if (cov <= 0.001) {
        discard;
    }
    let a = in.color.a * cov;
    return vec4<f32>(in.color.rgb * a * globals.global_alpha, a);
}
