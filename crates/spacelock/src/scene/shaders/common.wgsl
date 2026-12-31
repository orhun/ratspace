// Adapted from gold-silver-copper/ratatui-showcase (MIT, see LICENSE).
// Shared by the background and wordmark passes. No desktop texture is bound.
struct Params {
    width: u32,
    height: u32,
    scene: u32,
    ink: u32,
    time: f32,
    elapsed: f32,
    fade: f32,
    ink_fade: f32,
}
@group(0) @binding(0) var<uniform> cfg: Params;
@group(0) @binding(1) var<storage, read_write> image: array<u32>;

fn view_aspect() -> f32 { return f32(cfg.width) / f32(cfg.height); }
const PI: f32 = 3.14159265;
const TAU: f32 = 6.28318531;
const WHITE: vec3<f32> = vec3<f32>(1.0);
fn hash(x: u32, y: u32) -> f32 {
    var h = (x * 0x9e3779b1u) ^ (y * 0x85ebca77u);
    h ^= h >> 15u;
    h *= 0x2c1b3c6du;
    h ^= h >> 12u;
    return f32(h & 0xffffffu) / 16777216.0;
}

fn hash3(x: u32, y: u32, z: u32) -> f32 { return hash(x ^ (z * 0x27d4eb2du), y + z * 0x165667b1u); }
fn hashf(x: f32, y: f32) -> f32 { return hash(u32(max(x, 0.0)), u32(max(y, 0.0))); }

fn wrap(x: f32) -> f32 { return x - floor(x); }
fn smoothed(e0: f32, e1: f32, x: f32) -> f32 { return smoothstep(e0, e1, x); }
fn lerp(a: vec3<f32>, b: vec3<f32>, t: f32) -> vec3<f32> { return mix(a, b, clamp(t, 0.0, 1.0)); }

/// Blends in linear light.
fn mixl(a: vec3<f32>, b: vec3<f32>, t: f32) -> vec3<f32> {
    return sqrt(max(mix(a * a, b * b, clamp(t, 0.0, 1.0)), vec3(0.0)));
}

fn luma(c: vec3<f32>) -> f32 { return dot(c, vec3(0.3, 0.59, 0.11)); }

fn hsl(h: f32, s: f32, l: f32) -> vec3<f32> {
    let a = s * min(l, 1.0 - l);
    let k = (vec3(0.0, 8.0, 4.0) + wrap(h) * 12.0) % vec3(12.0);
    return l - a * clamp(min(k - 3.0, 9.0 - k), vec3(-1.0), vec3(1.0));
}

fn hex(h: u32) -> vec3<f32> {
    return vec3(f32((h >> 16u) & 0xffu), f32((h >> 8u) & 0xffu), f32(h & 0xffu)) / 255.0;
}

fn rot(a: f32) -> mat2x2<f32> { return mat2x2(cos(a), sin(a), -sin(a), cos(a)); }

fn value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = p - i;
    let s = f * f * (3.0 - 2.0 * f);
    let a = hashf(i.x + 4096.0, i.y + 4096.0);
    let b = hashf(i.x + 4097.0, i.y + 4096.0);
    let c = hashf(i.x + 4096.0, i.y + 4097.0);
    let d = hashf(i.x + 4097.0, i.y + 4097.0);
    return mix(mix(a, b, s.x), mix(c, d, s.x), s.y);
}

fn fbm(p: vec2<f32>) -> f32 {
    var sum = 0.0;
    var amp = 0.5;
    var q = p;
    for (var i = 0; i < 4; i++) {
        sum += amp * value_noise(q);
        q = q * 2.03 + vec2(17.0, 9.0);
        amp *= 0.5;
    }
    return sum;
}
