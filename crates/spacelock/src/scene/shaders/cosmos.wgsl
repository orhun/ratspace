// The sky stays in screen space as the objects in front of it rotate.
// World coordinates are isotropic and fit the shorter side of the display.
const NIGHT_SKY = vec3(0.045, 0.073, 0.133);
const STARLIGHT = vec3(0.71, 0.84, 1.0);
const AMBER = vec3(0.965, 0.77, 0.326);
const IRIS = vec3(0.43, 0.36, 0.83);

fn sky(p: vec2<f32>, pixel: vec2<u32>, t: f32) -> vec3<f32> {
    let dust = fbm(p * 3.2 + vec2(t * 0.009, 1.3));
    let cloud = exp(-7.0 * abs(p.y + 0.37 * p.x + dust * 0.22 - 0.12));
    let grain = hash(pixel.x, pixel.y);
    var c = NIGHT_SKY + vec3(0.044, 0.055, 0.15) * (dust * cloud + 0.15) + (grain - 0.5) * 0.013;
    let seed = hash(pixel.x + 23u, pixel.y + 97u);
    if seed > 0.989 {
        let glint = 0.65 + 0.35 * sin(t * (0.8 + grain) + 99.0 * seed + 7.0 * grain);
        c += mix(STARLIGHT, AMBER, smoothstep(0.85, 1.0, grain)) * glint * (0.18 + 0.75 * pow((seed - 0.989) / 0.011, 4.0));
    }
    return c;
}

fn ringed_planet(uv: vec2<f32>, space: vec3<f32>, t: f32) -> vec3<f32> {
    let p = rot(0.31 + 0.025 * sin(t * 0.13)) * (uv - vec2(0.025 * sin(0.11 * t), 0.0));
    let r = length(p);
    let radius = 0.228;
    let light = normalize(vec3(-0.82, -0.5, 0.25));
    var c = space + IRIS * (0.18 * exp(-12.0 * abs(r - radius)));
    if r < radius {
        let n = vec3(p, sqrt(max(0.0, radius * radius - r * r))) / radius;
        let bands = n.y + 0.049 * fbm(n.xy * 5.0 + vec2(t * 0.06, 0.0));
        let gas = 0.5 + 0.25 * sin(bands * 26.0) + 0.15 * sin(bands * 73.0) + 0.10 * sin(bands * 135.0);
        let storm = mix(hex(0x887dbdu), hex(0xffcc88u), gas);
        let day = smoothstep(-0.09, 0.85, dot(n, light));
        c = mix(hex(0x151932u), storm, day) + STARLIGHT * pow(1.0 - n.z, 3.0) * 0.45;
        let shadow = length(vec2(p.x + 0.9 * n.z * radius, p.y / 0.24));
        c *= 1.0 - 0.37 * smoothstep(0.28, 0.30, shadow) * (1.0 - smoothstep(0.46, 0.47, shadow));
    }
    let ring = length(vec2(p.x, p.y / 0.255));
    if (r >= radius || p.y > 0.0) && ring > 0.278 && ring < 0.475 {
        let gap = 1.0 - smoothstep(0.002, 0.009, abs(ring - 0.408));
        let bands = 0.65 + 0.11 * sin(257.0 * ring) + 0.17 * sin(118.0 * ring);
        let sunlight = 1.0 - 0.78 * smoothstep(0.01, 0.15, p.x) * (1.0 - smoothstep(0.012, 0.052, abs(p.y + 0.065)));
        let dust = mix(hex(0x7680b3u), hex(0xffdfa6u), smoothstep(0.28, 0.41, ring));
        c = mix(c, dust * sunlight, bands * (1.0 - gap) * smoothstep(0.278, 0.298, ring));
    }
    let moon = uv - vec2(0.39 * cos(t * 0.145), 0.30 * sin(t * 0.145 + 0.4));
    let m = length(moon);
    if m < 0.024 { c = mix(hex(0x30345au), STARLIGHT, clamp(0.45 + dot(moon, light.xy) * 25.0, 0.0, 1.0)); }
    return c;
}

fn eclipse(p: vec2<f32>, space: vec3<f32>, t: f32) -> vec3<f32> {
    let r = length(p);
    let edge = r - 0.236;
    let a = atan2(p.y, p.x + 0.00001);
    let rays = fbm(vec2(19.0 * a, 0.18 * t + r * 2.0));
    let sun = vec2(0.023 * cos(t * 0.31), 0.018 * sin(t * 0.31));
    let rim = length(p - sun) - 0.226;
    let light = exp(-max(0.0, rim) * 10.0);
    let glow = AMBER * (0.24 + 0.76 * rays) * light * light + IRIS * light * 0.22;
    let corona = vec3(1.0, 0.87, 0.64) * (1.0 - smoothstep(-0.002, 0.006, rim));
    let moon = hex(0x090f1eu) + IRIS * 0.08 * exp(-abs(edge) * 38.0);
    return mix(moon, space + glow + corona, smoothstep(-0.003, 0.002, edge)) + AMBER * 0.68 * exp(-abs(edge) * 231.0);
}

fn clouds(p: vec2<f32>, space: vec3<f32>, t: f32) -> vec3<f32> {
    let q = rot(0.47) * p;
    let fog = fbm(q * 3.4 + vec2(1.1, t * 0.021));
    let swirl = fbm(q * 7.0 + vec2(fog * 2.9, t * 0.032));
    let ridge = abs(q.y + 0.32 * (swirl - 0.45) + 0.4 * (fog - 0.5));
    let filaments = fbm(q * 15.0 + vec2(swirl * 3.0, fog - t * 0.02));
    let cloud = mix(hex(0x6643b1u), hex(0x479ecau), smoothstep(0.33, 0.69, swirl));
    return space + cloud * exp(-6.0 * ridge) * filaments + mix(IRIS, AMBER, fog) * exp(-25.0 * ridge) * smoothstep(0.42, 0.72, filaments);
}

fn spiral(uv: vec2<f32>, space: vec3<f32>, t: f32) -> vec3<f32> {
    let p = (rot(0.43) * uv) * vec2(1.0, 1.75);
    let r = length(p);
    let twist = rot(4.0 * log(0.08 + r) - 0.078 * t) * p;
    let swirl = atan2(twist.y, twist.x + 0.00001);
    let dust = fbm(twist * 16.0 + vec2(t * 0.019, 0.0));
    let arm = 0.5 + 0.5 * cos(3.0 * swirl + 4.0 * dust);
    let trail = (arm * arm + 0.25) * dust * exp(-6.0 * r * r);
    let glow = mix(vec3(0.99, 0.74, 0.52), vec3(0.31, 0.51, 0.98), smoothstep(0.05, 0.29, r));
    return space + glow * trail * 1.17 + IRIS * exp(-5.0 * r) * 0.43 + vec3(1., 0.88, 0.67) * exp(-16.0 * r);
}

fn limb(uv: vec2<f32>, space: vec3<f32>, t: f32) -> vec3<f32> {
    let p = uv - vec2(0.09, 1.29 + 0.026 * sin(0.13 * t));
    let d = length(p) - 1.21;
    let sunrise = exp(-6.0 * abs(p.x + 0.17 - 0.19 * sin(t * 0.18)));
    let air = mix(hex(0x477fdbu), hex(0xffbb75u), sunrise);
    let rim = air * exp(-abs(d) * 43.0) + STARLIGHT * exp(-abs(d) * 160.0);
    if d > 0.0 { return space + rim + sunrise * AMBER * exp(-d * 9.0); }
    let world = vec2(p.x * 3.0 - t * 0.023, sqrt(-d) * 3.2);
    let land = fbm(world * 3.3);
    let cities = smoothstep(0.51, 0.60, land) * smoothstep(0.77, 0.92, value_noise(world * 102.0));
    return hex(0x090f1du) + rim * 0.76 + air * (0.09 + 0.55 * land) * exp(12.0 * d) + AMBER * cities * 0.92;
}

fn meteor_shower(p: vec2<f32>, space: vec3<f32>, t: f32) -> vec3<f32> {
    var c = space + IRIS * 0.22 * exp(-5.0 * abs(p.y - 0.32));
    let axis = normalize(vec2(-1.0, 0.46));
    for (var i = 0u; i < 4u; i++) {
        let time = t * 0.24 + f32(i) * 0.25;
        let age = fract(time) * 2.1;
        if age >= 1.0 { continue; }
        let seed = u32(time) + i * 1024u;
        let head = vec2(hash(seed, 7u) * 0.95 - 0.05, hash(seed, 11u) * 0.46 - 0.49) + axis * age * 0.77;
        let delta = p - head;
        let along = -dot(delta, axis);
        let across = abs(dot(delta, vec2(axis.y, -axis.x)));
        let fire = sin(PI * age);
        let trail = exp(-across * 235.0 - abs(along) * 14.0) * smoothstep(-0.007, 0.0, along);
        c += fire * (STARLIGHT * trail + vec3(1.0, 0.89, 0.67) * 1.5 * exp(-length(delta) * 135.0));
    }
    for (var layer = 0u; layer < 3u; layer++) {
        let z = f32(layer);
        let x = p.x * 5.0 + 0.012 * t * (z + 1.0);
        let ridge = 0.48 + 0.07 * z - 0.4 * fbm(vec2(x, 7.0 * z));
        if p.y>ridge { c = mix(hex(0x2d3257u), hex(0x0b1021u), z * 0.5); }
    }
    return c;
}

fn accretion(uv: vec2<f32>, space: vec3<f32>, t: f32) -> vec3<f32> {
    let p = rot(0.18) * uv;
    let r = length(p);
    let horizon = 0.145;
    let edge = abs(r - horizon);
    let bent = p.y + 0.185 * exp(-p.x * p.x * 24.0) * smoothstep(-0.025, 0.07, -p.y);
    let disk = length(vec2(p.x, bent * 5.5));
    let path = atan2(bent * 5.5, p.x + 0.00001) + t * 0.45;
    let streak = 0.5 + 0.5 * sin(disk * 80.0 + 2.0 * sin(path * 3.0) + 3.0 * path);
    let heat = mix(AMBER, vec3(0.85, 0.39, 0.29), smoothstep(0.21, 0.59, disk));
    let light = exp(-5.3 * disk) * (1.45 + 1.1 * streak) * smoothstep(-0.17, 0.22, -p.x + 0.28);
    let shadow = smoothstep(horizon - 0.003, horizon + 0.002, r);
    let halo = exp(-edge * 160.0) + 0.36 * exp(-edge * 22.0);
    return (space + IRIS * 0.2 * exp(-3.0 * r)) * shadow + heat * light * max(shadow, smoothstep(0.01, 0.03, p.y)) + vec3(1.0, 0.79, 0.49) * halo;
}

fn cosmos(uv: vec2<f32>, pixel: vec2<u32>) -> vec3<f32> {
    let p = (uv - 0.5) * vec2(f32(cfg.width), f32(cfg.height)) / f32(min(cfg.width, cfg.height));
    let t = cfg.time;
    let space = sky(p, pixel, t);
    var c = space;
    switch cfg.scene {
        case B_SATURN: { c = ringed_planet(p, space, t); }
        case B_ECLIPSE: { c = eclipse(p, space, t); }
        case B_NEBULA: { c = clouds(p, space, t); }
        case B_GALAXY: { c = spiral(p, space, t); }
        case B_HORIZON: { c = limb(p, space, t); }
        case B_COMETS: { c = meteor_shower(p, space, t); }
        case B_SINGULARITY: { c = accretion(p, space, t); }
        default: {}
    }
    return mix(space, c, cfg.fade);
}
