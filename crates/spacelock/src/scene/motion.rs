//! ASCII choreography shared by the locker and Ratatui previews. Like
//! ratatui-showcase's art and particle passes, use the same path on both
//! sides of a scene cut. Positions are in character cells.
use super::{ICE, NIGHT, Scene, mix, noise};
use std::f32::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Transition {
    Vortex,
    Pour,
    Slices,
    Swarm,
    Decode,
    Ripple,
    Scatter,
    Crt,
}

const CUTS: [Transition; 8] = [
    Transition::Vortex,
    Transition::Pour,
    Transition::Slices,
    Transition::Swarm,
    Transition::Decode,
    Transition::Ripple,
    Transition::Scatter,
    Transition::Crt,
];

#[derive(Clone, Copy)]
pub(super) struct Motion {
    cut: Transition,
    idle: usize,
    phase: f32,
    time: f32,
}

pub(super) struct Glyph {
    pub ch: char,
    pub dx: f32,
    pub dy: f32,
}

impl Motion {
    pub fn seed() -> usize {
        fastrand::usize(0..CUTS.len())
    }

    pub fn new(seed: usize, scene: usize, time: f32, incoming: bool, strength: f32) -> Self {
        // The cut belongs to the boundary, not the scene being drawn.
        let boundary = seed + scene + usize::from(!incoming);
        Self {
            cut: CUTS[boundary % CUTS.len()],
            idle: (seed + scene) % 4,
            phase: if incoming { strength } else { -strength },
            time,
        }
    }

    pub fn strength(self) -> f32 {
        self.phase.abs()
    }

    // Wipe only the generated background. The password prompt always draws last.
    // These are row operations on the current buffer, never a second full frame.
    pub fn wipe(self, scene: &mut Scene) {
        let p = self.strength();
        if p == 0. {
            return;
        }
        let (w, h) = (scene.w as usize, scene.h as usize);
        let edge = mix(NIGHT, ICE, 1.6 * p * (1. - p));
        match self.cut {
            Transition::Vortex | Transition::Crt => {
                let radius = (1. - p) * (w as f32).hypot(h as f32) * 0.5;
                for (y, row) in scene.pixels.chunks_exact_mut(w).enumerate() {
                    let dy = y.abs_diff(h / 2) as f32;
                    let half = if self.cut == Transition::Vortex {
                        (radius * radius - dy * dy).max(0.).sqrt() as usize
                    } else if dy <= h as f32 * 0.5 * (1. - p).powi(2) {
                        w / 2
                    } else {
                        0
                    };
                    if half >= w / 2 {
                        continue;
                    }
                    row[..w / 2 - half].fill(NIGHT);
                    row[w / 2 + half..].fill(NIGHT);
                    if half > 0 {
                        row[w / 2 - half] = edge;
                        row[w / 2 + half - 1] = edge;
                    }
                }
            }
            Transition::Slices => {
                let offset = (p * p * w as f32) as usize;
                for (y, row) in scene.pixels.chunks_exact_mut(w).enumerate() {
                    if (y * 10 / h).is_multiple_of(2) == (self.phase > 0.) {
                        row.copy_within(..w - offset, offset);
                        row[..offset].fill(NIGHT);
                    } else {
                        row.copy_within(offset.., 0);
                        row[w - offset..].fill(NIGHT);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn glyph(self, ch: char, col: usize, row: usize, width: usize, rows: usize) -> Glyph {
        let t = self.time;
        let u = (col as f32 + 0.5) / width as f32;
        let x = (u - 0.5) * width as f32;
        let y = row as f32 - (rows - 1) as f32 * 0.5;
        let p = self.strength();
        // Keep adjacent strokes together during the hold.
        let (dx, dy) = match self.idle {
            0 => (0., 0.4 * (u * 5.2 - t * 1.6).sin()),
            1 => (0.8 * (t * 0.82).sin(), 0.38 * (t * 1.64).sin()),
            2 => (0., (u - 0.5) * 0.82 * (t * 1.2).sin()),
            _ => (0., 0.4 * ((u - 0.5).abs() * 6. - t * 1.6).cos()),
        };
        let mut glyph = Glyph {
            ch,
            dx: dx * (1. - p),
            dy: dy * (1. - p),
        };
        if p == 0. {
            return glyph;
        }
        let id = (row * width + col) as u32;
        let n = noise(id + 19);
        // On tall or wide outputs the escaping glyphs can still be on screen.
        // Dissolve them at the seam before they re-enter from the opposite side.
        if matches!(self.cut, Transition::Pour | Transition::Slices) && p > 0.80 + 0.19 * n {
            glyph.ch = ' ';
            return glyph;
        }
        let incoming = self.phase > 0.;
        let direction = if incoming { -1. } else { 1. };
        let (dx, dy) = match self.cut {
            Transition::Vortex => {
                let (s, c) = (self.phase * (4.2 + n * 0.8)).sin_cos();
                let radius = (1. - p) * (1. + 0.7 * p);
                (
                    radius * (x * c - 1.8 * y * s) - x,
                    radius * (x * s / 1.8 + y * c) - y,
                )
            }
            Transition::Pour => {
                let travel = (p * 1.65 - noise(col as u32 + 97) * 0.65).max(0.);
                (0., direction * (22. + n * 6.) * travel * travel)
            }
            Transition::Slices => {
                let side = if row.is_multiple_of(2) { -1. } else { 1. };
                (side * direction * (52. + 3. * y.abs()) * p * p, 0.)
            }
            Transition::Swarm => {
                let (s, c) = (n * TAU + t * 1.7).sin_cos();
                let radius = 15. + noise(id + 113) * 8.;
                (p * (radius * c - x), p * (radius * s * 0.43 - y))
            }
            Transition::Decode => {
                const SYMBOLS: &[u8] = b"01/\\:+=*#<>@";
                let sweep = if incoming { 1. - u } else { u };
                if p > 0.08 + 0.7 * sweep + 0.18 * n {
                    glyph.ch = SYMBOLS[(id as usize + (t * 13.) as usize) % SYMBOLS.len()] as char;
                }
                (0., (p - 0.4).max(0.) * (n - 0.5) * 7.)
            }
            Transition::Ripple => {
                let a = (x.abs() * 0.38 - t * 5.).sin();
                (0., a * p * 3. + y * p * 0.65)
            }
            Transition::Scatter => {
                let (s, c) = (n * TAU).sin_cos();
                let radius = 11. + 19. * noise(id + 229);
                (p * (x * 0.5 + radius * c), p * (y + radius * s * 0.5))
            }
            Transition::Crt => (-x * ((p - 0.65) / 0.35).max(0.), -y * (p * 1.6).min(1.)),
        };
        glyph.dx += dx;
        glyph.dy += dy;
        glyph
    }
}

#[test]
fn the_same_cut_joins_two_different_holds() {
    for cut in 0..CUTS.len() {
        let leaving = Motion::new(0, cut, 14.99, false, 1.);
        let entering = Motion::new(0, cut + 1, 15.01, true, 1.);
        assert_eq!(leaving.cut, entering.cut);
        let mut moved = false;
        for col in 0..45 {
            let at = |t| Motion::new(0, cut, t, true, 0.).glyph('/', col, 3, 45, 6);
            let a = at(4.);
            let b = at(5.);
            moved |= (a.dx - b.dx).abs() + (a.dy - b.dy).abs() > 0.1;
            assert_eq!(a.ch, '/');
            assert!(a.dx.abs() < 1. && a.dy.abs() < 0.5);
        }
        assert!(moved);
    }
}

#[test]
fn transitions_keep_the_screen_opaque_and_the_prompt_in_front() {
    use super::{Animation, Position, Prompt, Shader, Show};
    let show = Show::new(Animation::Stars, Shader::Flow);
    let mut scene = Scene::software(5120, 720);
    let prompt = Prompt::Password(5);
    scene.prompt(prompt, 0.);
    let center = scene.prompt_y() as usize * scene.w as usize + scene.w as usize / 2;
    let reference = scene.pixels[center - 44..center + 44].to_vec();
    for cut in 0..CUTS.len() {
        for phase in [0.35, 0.75, 1.] {
            let mut frame = show.frame(15.);
            frame.fade = 1. - phase;
            frame.motion = Motion::new(cut, 0, 15., true, phase);
            scene.draw(frame, prompt, Position::Bottom);
            assert!(scene.pixels.iter().all(|pixel| pixel >> 24 == 255));
            assert_eq!(scene.pixels[center - 44..center + 44], reference);
        }
    }
}
