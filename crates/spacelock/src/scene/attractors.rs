//! Point plots inspired by ratatui-showcase's particles.wgsl (MIT, see shaders/LICENSE).
//! Project directly into the existing frame, including on machines without Vulkan.
use super::{Animation, Scene, mix};

impl Scene {
    pub(super) fn attractor(&mut self, mode: Animation, t: f32, fade: f32) {
        const POINTS: usize = 18000;
        let scale = self.w.min(self.h) as f32;
        let mut plot = |x: f32, y: f32, color| {
            let x = self.w / 2 + (x * scale) as i32;
            let y = self.h / 2 + (y * scale) as i32;
            if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
                let pixel = &mut self.pixels[(y * self.w + x) as usize];
                *pixel = mix(*pixel, color, 0.24 * fade);
            }
        };
        // Restart the same orbit each frame. Move the camera, so even a
        // chaotic system draws stable filaments rather than random speckles.
        let (mut x, mut y, mut z) = (0.1_f32, 0.2_f32, 25.);
        match mode {
            Animation::Lorenz => {
                let (s, c) = (0.28 * t).sin_cos();
                for _ in 0..POINTS {
                    (x, y, z) = (
                        x + 0.04 * (y - x),
                        y + 0.004 * (x * (28. - z) - y),
                        z + 0.004 * (x * y - 8. / 3. * z),
                    );
                    plot(
                        (x * c - y * s) / 48.,
                        (25. - z) / 54.,
                        mix(0xff83bdff, 0xffffb362, 0.5 + (y * c + x * s) / 35.),
                    );
                }
            }
            Animation::Clifford | Animation::Dejong => {
                let (s, c) = (0.12 * t).sin_cos();
                for _ in 0..POINTS {
                    (x, y) = if mode == Animation::Clifford {
                        (
                            (-1.7 * y).sin() - 0.1 * (1.7 * x).cos(),
                            (1.3 * x).sin() - 1.21 * (1.3 * y).cos(),
                        )
                    } else {
                        (
                            (1.641 * y).sin() - (1.902 * x).cos(),
                            (0.316 * x).sin() - (1.525 * y).cos(),
                        )
                    };
                    let (u, v) = if mode == Animation::Clifford {
                        (x * 0.35, y * 0.21)
                    } else {
                        (x * 0.23, (y - 0.18) * 0.27)
                    };
                    plot(
                        u * c - v * s,
                        u * s + v * c,
                        mix(0xff64e4ed, 0xffc674fe, 0.5 + u + v),
                    );
                }
            }
            _ => {}
        }
    }
}
