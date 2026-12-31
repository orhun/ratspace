use super::Prompt;
use font8x8::{BASIC_FONTS, UnicodeFonts};

mod attractors;
mod gpu;
mod motion;
#[cfg(feature = "preview")]
mod preview;
#[cfg(feature = "preview")]
pub use preview::Preview;
#[cfg(feature = "wayland")]
pub use preview::{preview, preview_at};
mod show;
mod space;
mod wordmark;
pub use show::{Animation, Shader};
pub(crate) use show::{Frame, Show};
pub use wordmark::{LOGO, Position};
use wordmark::{LOGO_HEIGHT, LOGO_WIDTH};

const NIGHT: u32 = 0xff0c1323;
const GOLD: u32 = 0xfff6c453;
const ICE: u32 = 0xffaedfff;
const SUCCESS: u32 = 0xff70edb0;
const PROMPT_HALF_WIDTH: i32 = 44;
const PROMPT_HALF_HEIGHT: i32 = 12;

/// Fixed pixel budget, independent of display DPI. Pixels are native ARGB8888.
pub struct Scene {
    w: i32,
    h: i32,
    pixels: Vec<u32>,
    worker: Option<gpu::Worker>,
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let n = (t.clamp(0., 1.) * 256.) as u32;
    let channel =
        |shift: u32| (((a >> shift & 255) * (256 - n) + (b >> shift & 255) * n) >> 8) << shift;
    0xff000000 | channel(16) | channel(8) | channel(0)
}

fn noise(mut n: u32) -> f32 {
    n = (n ^ (n >> 16)).wrapping_mul(0x7feb352d);
    n = (n ^ (n >> 15)).wrapping_mul(0x846ca68b);
    (n ^ (n >> 16)) as f32 / u32::MAX as f32
}

impl Scene {
    pub fn new(width: i32, height: i32) -> Self {
        let mut scene = Self::software(width, height);
        scene.worker = gpu::Worker::new();
        scene
    }

    fn software(width: i32, height: i32) -> Self {
        let mut scene = Self {
            w: gpu::WIDTH as i32 * 2,
            h: 0,
            pixels: Vec::new(),
            worker: None,
        };
        scene.resize(width, height);
        scene
    }

    pub fn resize(&mut self, width: i32, height: i32) {
        self.h = (i64::from(height.max(1)) * i64::from(self.w) / i64::from(width.max(1)))
            .clamp(168, i64::from(gpu::MAX_HEIGHT) * 2) as i32;
        let len = (self.w * self.h) as usize;
        if self.pixels.len() != len {
            // An unlock sweep can only reuse a frame with the same center.
            self.pixels.clear();
            self.pixels.resize(len, NIGHT);
        }
    }

    pub fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    pub fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    pub fn bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.pixels)
    }

    fn dot(&mut self, x: i32, y: i32, color: u32) {
        if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
            self.pixels[(y * self.w + x) as usize] = color;
        }
    }

    fn glyph(&mut self, ch: char, x: i32, y: i32, color: u32) {
        if let Some(bitmap) = BASIC_FONTS.get(ch) {
            for (row, mut bits) in bitmap.into_iter().enumerate() {
                while bits != 0 {
                    let col = bits.trailing_zeros() as i32;
                    bits &= bits - 1;
                    self.dot(x + col, y + row as i32, color);
                }
            }
        }
    }

    fn ink(&self, x: usize, y: usize) -> Option<u32> {
        self.worker
            .as_ref()?
            .layers()?
            .1
            .get(y * gpu::INK_WIDTH as usize + x)
            .copied()
    }

    fn stars(&mut self, t: f32, warp: bool, fade: f32) {
        for i in 0..650 {
            let speed = 0.07 + noise(i + 707) * 0.18;
            let depth = (noise(i) + t * speed).fract();
            let scale = if warp { depth.powi(3) } else { 1. };
            let x = (noise(i + 1616) - 0.5) * self.w as f32;
            let y = (noise(i + 2424) - 0.5) * self.h as f32;
            let light = if warp {
                depth * depth
            } else {
                (depth * std::f32::consts::TAU).sin() * 0.32 + 0.38
            };
            let count = if warp {
                1 + (depth.powi(5) * 14.) as i32
            } else {
                1
            };
            for j in 0..count {
                let k = scale - j as f32 * 0.0025;
                self.dot(
                    self.w / 2 + (x * k) as i32,
                    self.h / 2 + (y * k) as i32,
                    mix(
                        NIGHT,
                        if i % 7 == 0 { GOLD } else { ICE },
                        fade * light * (1. - j as f32 / count as f32),
                    ),
                );
            }
        }
    }

    fn aurora(&mut self, t: f32, fade: f32) {
        for x in 0..self.w {
            let u = x as f32 * 0.014;
            let y =
                self.h as f32 * (0.62 + 0.13 * (u + t * 0.6).sin() + 0.055 * (u * 2.7 - t).cos());
            let tint = mix(
                0xff7854ec,
                0xff38e4c4,
                (u * 0.5 + t * 0.45).sin() * 0.5 + 0.5,
            );
            let power = 0.19 + 0.1 * (u * 11. + t).sin() + 0.07 * (u * 5. - t * 1.3).cos();
            for j in -120..24 {
                let l = if j < 0 {
                    1. + j as f32 / 120.
                } else {
                    1. - j as f32 / 24.
                };
                self.dot(x, y as i32 + j, mix(NIGHT, tint, l * l * power * fade));
            }
        }
    }

    fn rain(&mut self, t: f32, fade: f32) {
        let letters = b"ratspace01+.:";
        for i in 0..72 {
            let y =
                ((noise(i) * 900. + t * (24. + noise(i + 100) * 48.)) as i32 % (self.h + 180)) - 10;
            for k in 0..18 {
                let c =
                    letters[((i * 17 + k * 5 + (t * 3.) as u32) % letters.len() as u32) as usize];
                let tint = if k == 0 { 0xff6edcc2 } else { 0xff216465 };
                self.glyph(
                    c as char,
                    i as i32 * 10,
                    y - k as i32 * 10,
                    mix(NIGHT, tint, (1. - k as f32 / 18.) * fade),
                );
            }
        }
    }

    fn prompt_y(&self) -> i32 {
        self.h - PROMPT_HALF_HEIGHT - (self.h / 16).clamp(8, 36)
    }

    fn fallback(&mut self, mode: Animation, t: f32, fade: f32) {
        self.pixels.fill(NIGHT);
        match mode {
            Animation::Aurora => {
                self.aurora(t, fade);
                self.stars(t, false, fade);
            }
            Animation::Rain => self.rain(t, fade),
            Animation::Stars | Animation::Clifford | Animation::Dejong | Animation::Lorenz => {
                self.stars(t, false, fade)
            }
            Animation::Warp => self.stars(t, true, fade),
            mode => self.space(mode, t, fade),
        }
    }

    fn update(&mut self, frame: Frame) {
        if let Some(worker) = &mut self.worker
            && !worker.update(frame, (self.h as u32).div_ceil(2))
        {
            self.worker = None;
        }
    }

    fn background(&mut self, frame: Frame) {
        let mode = frame.scene;
        let effect = if mode != Animation::Rain
            && let Some((background, _)) = self.worker.as_ref().and_then(gpu::Worker::layers)
        {
            for (row, dst) in self.pixels.chunks_exact_mut(self.w as usize).enumerate() {
                let start = (row / 2) * (self.w as usize / 2);
                for (pair, &pixel) in dst
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(&background[start..])
                {
                    pair.fill(pixel);
                }
            }
            mode
        } else {
            let effect = mode.software();
            self.fallback(effect, frame.time, frame.fade);
            effect
        };
        self.attractor(effect, frame.time, frame.fade);
        if frame.fade < 1. {
            frame.motion.wipe(self);
        }
    }

    pub(super) fn draw(&mut self, frame: Frame, prompt: Prompt, position: Position) {
        let t = frame.time;
        self.update(frame);
        let mid = self.h / 2;
        if t < 0.24 && prompt == Prompt::Hidden {
            self.pixels.fill(NIGHT);
            // Collapse to a phosphor line without sampling the unlocked desktop.
            let p = t / 0.24;
            let half = ((1. - p.powi(4)) * self.w as f32 * 0.5) as i32;
            let rows = (mid as f32 * (1. - p).powi(6)) as i32;
            for j in -rows - 2..=rows + 2 {
                let color = mix(NIGHT, ICE, (1. - j.abs() as f32 / (rows + 3) as f32) * p);
                for i in -half..half {
                    self.dot(self.w / 2 + i, mid + j, color);
                }
            }
            return;
        }
        self.background(frame);
        self.wordmark(frame, position);
        self.prompt(prompt, t);
    }

    // Extend the prompt's edges into two scanlines, then open them vertically.
    // Each frame covers the previous one, even when the display skips a tick.
    pub(super) fn unlock(&mut self, progress: f32) {
        let ease = |p: f32| {
            let p = p.clamp(0., 1.);
            p * p * (3. - 2. * p)
        };
        let spread = ease(progress / 0.4);
        let open = ease((progress - 0.4) / 0.57);
        let (cx, cy) = (self.w / 2, self.prompt_y());
        let width = PROMPT_HALF_WIDTH + ((cx - PROMPT_HALF_WIDTH) as f32 * spread) as i32;
        let reach = |distance| {
            PROMPT_HALF_HEIGHT + ((distance + 5 - PROMPT_HALF_HEIGHT) as f32 * open) as i32
        };
        let top = cy - reach(cy);
        let bottom = cy + reach(self.h - cy);
        let glow = mix(NIGHT, SUCCESS, 0.7 + 0.3 * spread);
        for y in top.max(0)..=bottom.min(self.h - 1) {
            let distance = (y - top).min(bottom - y);
            let color = match distance {
                0 => glow,
                1..=4 => mix(NIGHT, glow, (5 - distance) as f32 * 0.09),
                _ => NIGHT,
            };
            let start = (y * self.w + cx - width) as usize;
            self.pixels[start..start + 2 * width as usize].fill(color);
        }
        self.label(
            "Unlocked",
            cy - 4,
            mix(SUCCESS, NIGHT, ease((progress - 0.55) / 0.35)),
        );
    }

    fn label(&mut self, label: &str, y: i32, color: u32) {
        let x = self.w / 2 - label.len() as i32 * 4;
        for (i, c) in label.chars().enumerate() {
            self.glyph(c, x + i as i32 * 8, y, color);
        }
    }

    fn prompt(&mut self, prompt: Prompt, t: f32) {
        let (label, color) = match prompt {
            Prompt::Hidden | Prompt::Accepted => return,
            Prompt::Password(_) => ("Password", GOLD),
            Prompt::Checking => ("Checking", ICE),
            Prompt::Rejected => ("Try again", 0xffff8888),
        };
        let (cx, cy) = (self.w / 2, self.prompt_y());
        let edge = mix(NIGHT, color, 0.66);
        for y in -PROMPT_HALF_HEIGHT..=PROMPT_HALF_HEIGHT {
            let start = ((cy + y) * self.w + cx - PROMPT_HALF_WIDTH) as usize;
            self.pixels[start..start + 2 * PROMPT_HALF_WIDTH as usize].fill(
                if y.abs() == PROMPT_HALF_HEIGHT {
                    edge
                } else {
                    0xff10192c
                },
            );
        }
        let y = if matches!(prompt, Prompt::Password(_)) {
            cy - 8
        } else {
            cy - 4
        };
        self.label(label, y, color);
        if let Prompt::Password(n) = prompt {
            let count = n.min(24) as i32;
            let left = cx - (count * 3 + 2) / 2;
            for dy in 3..=5 {
                for i in 0..count {
                    let x = left + i * 3;
                    self.dot(x, cy + dy, ICE);
                    self.dot(x + 1, cy + dy, ICE);
                }
                if t.fract() < 0.65 {
                    self.dot(left + count * 3, cy + dy, GOLD);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_prompt_keeps_long_passwords_and_feedback_inside_the_box() {
        let mut scene = Scene::software(1280, 720);
        assert!(scene.prompt_y() > scene.h * 9 / 10);
        for prompt in [
            Prompt::Password(0),
            Prompt::Password(usize::MAX),
            Prompt::Checking,
            Prompt::Rejected,
        ] {
            scene.pixels.fill(NIGHT);
            scene.prompt(prompt, 0.);
            let mut painted = 0;
            for (i, &pixel) in scene.pixels.iter().enumerate() {
                if pixel != NIGHT {
                    let x = i as i32 % scene.w - scene.w / 2;
                    let y = i as i32 / scene.w - scene.prompt_y();
                    assert!((-44..44).contains(&x) && (-12..=12).contains(&y));
                    painted += 1;
                }
            }
            assert_eq!(painted, 88 * 25);
        }
    }

    #[test]
    fn unlock_opens_from_the_prompt_and_stays_opaque() {
        let mut scene = Scene::software(1280, 720);
        scene.pixels.fill(ICE);
        scene.unlock(0.);
        assert!(scene.pixels.contains(&SUCCESS));
        assert_eq!(scene.pixels[0], ICE);
        scene.unlock(0.4);
        assert_eq!(scene.pixels[(scene.prompt_y() * scene.w) as usize], NIGHT);
        assert_eq!(scene.pixels[0], ICE);
        scene.unlock(0.75);
        assert!(scene.pixels.iter().all(|pixel| pixel >> 24 == 255));
        assert!(
            !scene.pixels[(scene.h / 3 * scene.w) as usize..(scene.h / 2 * scene.w) as usize]
                .contains(&ICE)
        );
        scene.resize(720, 1440);
        scene.unlock(0.76);
        assert!(!scene.pixels.contains(&ICE));
        scene.unlock(1.05);
        assert!(scene.pixels.iter().all(|&pixel| pixel == NIGHT));
    }

    #[test]
    fn ascii_logo_fits_and_stays_clear_of_the_prompt() {
        assert_eq!(
            LOGO.iter().map(|line| line.len()).max(),
            Some(LOGO_WIDTH as usize)
        );
        let frame = Show::new(Animation::Saturn, Shader::Moonlight).frame(5.);
        for (w, h) in [(1280, 720), (720, 1280), (5120, 720)] {
            let mut scene = Scene::software(w, h);
            for position in [
                Position::Center,
                Position::TopLeft,
                Position::Top,
                Position::TopRight,
                Position::BottomLeft,
                Position::Bottom,
                Position::BottomRight,
            ] {
                scene.pixels.fill(NIGHT);
                scene.wordmark(frame, position);
                let before = scene.pixels.clone();
                scene.prompt(Prompt::Password(4), 0.);
                let mut lit = 0;
                for (i, &pixel) in before.iter().enumerate() {
                    if pixel != NIGHT {
                        assert_eq!(scene.pixels[i], pixel);
                        lit += 1;
                    }
                }
                assert!(lit > 800);
            }
        }
    }

    #[test]
    fn scenes_are_opaque_and_animated() {
        for mode in Animation::ALL.iter().copied() {
            let mut scene = Scene::software(1280, 720);
            let show = Show::new(mode, Shader::Flow);
            scene.background(show.frame(2.));
            let first = scene.pixels.clone();
            scene.background(show.frame(3.));
            assert_ne!(first, scene.pixels);
            assert!(scene.pixels.iter().all(|p| p >> 24 == 255));
        }
    }
}
