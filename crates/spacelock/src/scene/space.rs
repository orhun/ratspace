//! Low-cost counterparts to the space shaders for displays without Vulkan.
//! Blend directly into the starfield, without allocating a second framebuffer.
use super::{Animation, GOLD, ICE, Scene, mix, noise};

const SHADOW: u32 = 0xff080e1b;
const LILAC: u32 = 0xff9881ed;
const BLUE: u32 = 0xff659eff;
const SUN: u32 = 0xffffe0aa;

impl Scene {
    pub(super) fn space(&mut self, mode: Animation, t: f32, fade: f32) {
        self.stars(t, false, 1.);
        if fade == 0. {
            return;
        }
        let scale = self.w.min(self.h) as f32;
        let (cx, cy) = (self.w / 2, self.h / 2);
        // Pixel offsets from the centre, with a common scale for both axes.
        let mut paint = |x: i32, y: i32, color, strength: f32| {
            let (col, row) = (x + cx, y + cy);
            if (0..self.w).contains(&col) && (0..self.h).contains(&row) {
                let p = &mut self.pixels[(row * self.w + col) as usize];
                *p = mix(*p, color, fade * strength);
            }
        };
        match mode {
            Animation::Saturn | Animation::Eclipse | Animation::Singularity => {
                orbit(mode, scale, t, paint);
            }
            Animation::Galaxy => {
                for i in 0..18000 {
                    let r = 0.54 * noise(i).powi(2);
                    let angle = std::f32::consts::TAU / 3. * (i % 3) as f32 - 9. * r
                        + t * 0.08
                        + noise(i + 18000) * 0.92;
                    let (y, x) = angle.sin_cos();
                    let scatter = (noise(i + 36000) - 0.5) * 0.042;
                    let v = r * (0.55 * y - 0.37 * x) + scatter;
                    paint(
                        (r * x * scale) as i32,
                        (v * scale) as i32,
                        mix(SUN, BLUE, r * 4.),
                        0.15 + noise(i + 54000) * 0.6,
                    );
                }
            }
            Animation::Nebula => {
                let width = (scale * 0.15) as i32;
                for col in -cx..cx {
                    let x = col as f32 / scale;
                    for i in 0..6 {
                        let u = x * 5. + t * 0.075 + i as f32 * 0.38;
                        let y = -0.42 * x
                            + 0.11 * u.cos()
                            + 0.043 * (u * 3.4).sin()
                            + 0.014 * (u * 9.).sin();
                        let tint = mix(LILAC, ICE, 0.45 + 0.5 * (u * 2.).cos());
                        for j in -width..=width {
                            let f = 1. - j.abs() as f32 / width as f32;
                            paint(col, (y * scale) as i32 + j, tint, 0.27 * f.powi(4));
                        }
                    }
                }
            }
            Animation::Comets => {
                for col in -cx..cx {
                    for i in 0..3 {
                        let a = col as f32 / scale * 11. + i as f32 * 3.7 + t * 0.05;
                        let peak = 0.29
                            + 0.069 * i as f32
                            + 0.06 * a.sin()
                            + 0.03 * (a * 2.7).sin()
                            + 0.012 * (a * 6.).cos();
                        let tint = mix(0xff30365a, SHADOW, i as f32 * 0.5);
                        for row in (peak * scale) as i32..self.h - cy {
                            paint(col, row, tint, 1.);
                        }
                    }
                }
                for i in 0..4 {
                    let time = t * 0.24 + i as f32 * 0.25;
                    let age = time.fract() * 2.1;
                    if age >= 1. {
                        continue;
                    }
                    let seed = time as u32 + i * 1024;
                    let x = noise(seed) * 0.95 - 0.05 - age * 0.7;
                    let y = noise(seed + 103) * 0.46 - 0.49 + age * 0.32;
                    let fire = (std::f32::consts::PI * age).sin();
                    for j in 0..(scale * 0.25) as i32 {
                        let power = fire * (1. - j as f32 / scale * 4.).powi(3);
                        for k in -2..=2i32 {
                            paint(
                                (x * scale) as i32 + j,
                                (y * scale - 0.46 * j as f32) as i32 + k,
                                ICE,
                                power / (1 + k.abs()) as f32,
                            );
                        }
                    }
                }
            }
            Animation::Horizon => {
                let sun = (t * 0.18).sin() * 0.19 - 0.08;
                for col in -cx..cx {
                    let x = col as f32 / scale;
                    let border = 1.29 - (1.21_f32.powi(2) - (x - 0.09).powi(2)).max(0.).sqrt();
                    let light = 1. / (1. + ((x - sun) * 9.).powi(2));
                    let air = mix(BLUE, SUN, light);
                    for row in ((border - 0.24) * scale) as i32..self.h - cy {
                        let y = row as f32 / scale;
                        let d = (y - border).abs();
                        if y > border {
                            paint(col, row, SHADOW, 1.);
                        }
                        let glow =
                            1. / (1. + (d * 47.).powi(2)) + light * (1. - d * 5.).max(0.) * 0.4;
                        paint(col, row, mix(air, 0xffffffff, 1. - d * 150.), glow);
                    }
                }
            }
            _ => unreachable!("legacy scenes use their own fallback"),
        }
    }
}

// Inverse-map the tilted planet and disk so rotation never leaves holes.
fn orbit(mode: Animation, scale: f32, t: f32, mut paint: impl FnMut(i32, i32, u32, f32)) {
    let eclipse = mode == Animation::Eclipse;
    let hole = mode == Animation::Singularity;
    let radius = if hole { 0.145 } else { 0.23 };
    let (s, c) = (0.31 + 0.025 * (t * 0.13).sin()).sin_cos();
    let (sy, sx) = (t * 0.31).sin_cos();
    let half = (0.48 * scale) as i32;
    for row in -half..=half {
        let v = row as f32 / scale;
        for col in -half..=half {
            let u = col as f32 / scale;
            let (x, y) = (u * c - v * s, u * s + v * c);
            let d = (u * u + v * v).sqrt() - radius;
            if d < 0. {
                let surface = if hole || eclipse {
                    SHADOW
                } else {
                    let gas = mix(
                        0xff9880b2,
                        SUN,
                        0.5 + 0.26 * (y * 110. + t * 0.3).sin() + 0.18 * (y * 275.).sin(),
                    );
                    mix(SHADOW, gas, 0.24 - 3.1 * x - 1.6 * y)
                };
                paint(col, row, surface, 1.);
            }
            if hole || eclipse {
                let light = 0.52 + 0.48 * (x * sx + y * sy) / radius;
                let halo = 1. / (1. + (d * 28.).powi(2));
                let strength = if d >= 0. {
                    halo * (0.17 + 0.51 * light) * (1. - d * 4.).max(0.)
                } else {
                    0.
                };
                paint(col, row, SUN, strength + (1. - d.abs() * 185.).max(0.));
            }
            if eclipse || (d < 0. && y < 0.) {
                continue;
            }
            let bend = if hole && y < 0. {
                -0.17 / (1. + 35. * x * x)
            } else {
                0.
            };
            let ring = (x * x + ((y - bend) * 4.).powi(2)).sqrt();
            if hole && ring < 0.48 {
                let glow = (1. - ring / 0.48).powi(2);
                paint(
                    col,
                    row,
                    mix(SUN, GOLD, ring * 2.),
                    glow * (1.15 + 0.4 * (ring * 93. + t * 1.6).sin()),
                );
            } else if !hole && (0.28..0.47).contains(&ring) && (ring - 0.408).abs() > 0.006 {
                paint(
                    col,
                    row,
                    mix(LILAC, SUN, (ring - 0.28) * 6.),
                    0.7 + 0.2 * (ring * 210.).sin(),
                );
            }
        }
    }
}
