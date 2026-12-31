pub(super) struct Star {
    pub(super) x: u32,
    y: u32,
    phase: u32,
    period: u32,
    glint: bool,
}

impl Star {
    pub(super) fn paint(
        &self,
        canvas: &mut [u8],
        width: u32,
        unit: u32,
        tick: u32,
        muted: [u8; 3],
    ) {
        // Fade into the existing background. Each star takes 4–9 seconds per cycle.
        let phase = (tick.wrapping_add(self.phase) % self.period) as f32 / self.period as f32;
        let light = 0.5 - 0.5 * (phase * std::f32::consts::TAU).cos();
        let opacity = if self.glint {
            light
        } else {
            0.12 + light * 0.65
        };
        let center = ((self.y * width + self.x) * 4) as usize;
        let mut pixel = [0, 0, 0, 255];
        for (i, fg) in muted.into_iter().rev().enumerate() {
            let bg = f32::from(canvas[center + i]);
            pixel[i] = (bg + (f32::from(fg) - bg) * opacity).round() as u8;
        }
        let radius = if self.glint { 2 * unit } else { 0 };
        for y in self.y - radius..self.y + radius + unit {
            for x in self.x - radius..self.x + radius + unit {
                if (self.x..self.x + unit).contains(&x) || (self.y..self.y + unit).contains(&y) {
                    let offset = ((y * width + x) * 4) as usize;
                    canvas[offset..offset + 4].copy_from_slice(&pixel);
                }
            }
        }
    }
}

pub(super) fn starfield(width: u32, height: u32, scale: u32) -> Vec<Star> {
    // Positions stay fixed as labels appear and disappear.
    let rows = height / scale;
    if rows < 7 {
        return Vec::new();
    }
    let mut seed = 0x5EED_u32;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    (3..(width / scale).saturating_sub(20))
        .step_by(21)
        .map(|x| Star {
            x: (x + random() % 17) * scale,
            y: (3 + random() % (rows - 6)) * scale,
            phase: random() % 36,
            period: 16 + random() % 21,
            glint: random().is_multiple_of(9),
        })
        .collect()
}

#[test]
fn stars_fit_even_on_small_fractional_outputs() {
    for scale in 1..=4 {
        for w in 1..=160 {
            let h = 12 * scale;
            let mut canvas = vec![0; (w * h * 4) as usize];
            for star in starfield(w, h, scale) {
                star.paint(&mut canvas, w, scale, 0, [255; 3]);
            }
        }
    }
}

#[test]
fn glints_fade_in_and_out_in_place() {
    let star = Star {
        x: 4,
        y: 4,
        phase: 0,
        period: 24,
        glint: true,
    };
    let frame = |tick| {
        let mut pixels = [0; 9 * 9 * 4];
        star.paint(&mut pixels, 9, 1, tick, [240, 160, 80]);
        pixels
    };
    let center = (4 * 9 + 4) * 4;
    assert_eq!(frame(0)[center], 0);
    assert_eq!(&frame(12)[center..center + 4], &[80, 160, 240, 255]);
    assert!(frame(6)[center] < frame(12)[center]);
    assert_eq!(frame(0), frame(24));
}
