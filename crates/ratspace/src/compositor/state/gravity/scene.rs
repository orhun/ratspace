//! A single readback becomes a field of independent, colored glyphs. Physics
//! uses a bounded virtual screen, regardless of the native output resolution.
use font8x8::{BASIC_FONTS, UnicodeFonts};
use std::time::Instant;

type Point = (f32, f32);
type Ink = [u8; 4];

pub(super) struct Theme {
    pub background: [u8; 3],
    pub foreground: [u8; 3],
    pub wallpaper: bool,
    pub animations: bool,
}

struct Glyph {
    pos: Point,
    drift: Point,
    impulse: Point,
    ink: Ink,
    rows: [u8; 8],
}

pub(super) struct Universe {
    width: usize,
    height: usize,
    theme: Theme,
    glyphs: Vec<Glyph>,
    routes: Vec<(usize, usize)>,
    anchors: Vec<Option<usize>>,
    wake: [Point; 12],
    mouse: Point,
    zoom: f32,
    target: f32,
    held: bool,
    click: Option<(Point, f32, bool)>,
    rat: image::RgbaImage,
    last: Instant,
    age: f32,
}

fn random(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    (*seed >> 8) as f32 / 16777216.
}

fn rgba([r, g, b]: [u8; 3]) -> Ink {
    [r, g, b, 255]
}

impl Universe {
    pub(super) fn size((w, h): (i32, i32)) -> (i32, i32) {
        let s = (1440. / w as f32).min(900. / h as f32).min(1.);
        (
            (w as f32 * s).round().max(1.) as i32,
            (h as f32 * s).round().max(1.) as i32,
        )
    }

    pub(super) fn new(
        src: &[u8],
        size: (i32, i32),
        cells: &ratatui::buffer::Buffer,
        regions: &[(ratatui::layout::Rect, bool)],
        theme: Theme,
    ) -> Self {
        let (w, h) = Self::size(size);
        let (width, height) = (w as usize, h as usize);
        let (sw, sh) = (size.0 as usize, size.1 as usize);
        let mut seed = 0x5ca1ab1e;
        let mut glyphs = Vec::with_capacity(width * height / 88);
        let cols = (width / 8).max(1);
        let rows = (height / 11).max(1);
        let mut owners = vec![None; cols * rows];
        let mut centers = Vec::with_capacity(regions.len());
        // Rasterize the visible stacking order once. App pixels use the full
        // sampling grid. A large terminal glyph contributes only one letter.
        for (index, (r, app)) in regions.iter().enumerate() {
            let project = |x: u16, n: usize, total: u16| {
                (usize::from(x) * n)
                    .div_ceil(usize::from(total.max(1)))
                    .min(n)
            };
            let x0 = project(r.x, cols, cells.area.width);
            let x1 = project(r.right(), cols, cells.area.width);
            let y0 = project(r.y, rows, cells.area.height);
            let y1 = project(r.bottom(), rows, cells.area.height);
            centers.push((
                ((x0 + x1) * width / cols / 2) as f32,
                ((y0 + y1) * height / rows / 2) as f32,
            ));
            for y in y0..y1 {
                owners[y * cols + x0..y * cols + x1].fill(Some((index, *app)));
            }
        }
        // A connection follows a single free character at each end. No pane
        // geometry participates in the simulation after the initial sampling.
        let mut anchors = vec![None; regions.len()];
        let mut nearest = vec![f32::INFINITY; regions.len()];
        let [red, green, blue] = theme.background;
        for j in 0..rows {
            for i in 0..cols {
                let x = i * sw / cols;
                let y = j * sh / rows;
                let x1 = (i + 1) * sw / cols;
                let y1 = (j + 1) * sh / rows;
                let mut contrast = 0;
                let mut lowest = 765;
                let mut ink = rgba(theme.foreground);
                // Pick the pixel furthest from the background, including dark
                // letters on light themes. Bound sampling on high-DPI screens.
                for v in (y..y1).step_by((y1 - y).div_ceil(14)) {
                    let row = &src[4 * (v * sw + x)..4 * (v * sw + x1)];
                    for &[r, g, b, _] in
                        row.as_chunks::<4>().0.iter().step_by((x1 - x).div_ceil(10))
                    {
                        let d = usize::from(r.abs_diff(red))
                            + usize::from(g.abs_diff(green))
                            + usize::from(b.abs_diff(blue));
                        lowest = lowest.min(d);
                        if d > contrast {
                            contrast = d;
                            ink = [r, g, b, 255];
                        }
                    }
                }
                let cell = (
                    (i * usize::from(cells.area.width) / cols) as u16,
                    (j * usize::from(cells.area.height) / rows) as u16,
                );
                let region = owners[j * cols + i];
                let duplicate = (i > 0
                    && (i - 1) * usize::from(cells.area.width) / cols == usize::from(cell.0))
                    || (j > 0
                        && (j - 1) * usize::from(cells.area.height) / rows == usize::from(cell.1));
                let terminal = region
                    .filter(|(_, app)| !*app)
                    .and_then(|_| cells.cell(cell));
                let ch = terminal
                    .and_then(|c| c.symbol().chars().next())
                    .filter(char::is_ascii_graphic);
                let ascii = if let Some(ch) = ch {
                    if duplicate {
                        continue;
                    }
                    ink = match terminal.map(|c| c.fg) {
                        Some(ratatui::style::Color::Rgb(r, g, b)) => [r, g, b, 255],
                        _ if contrast < 36 => rgba(theme.foreground),
                        _ => ink,
                    };
                    ch
                } else {
                    if contrast < 36 || (theme.wallpaper && region.is_none()) {
                        continue;
                    }
                    let ramp = b".:;=+ox#%@";
                    // Flat fills use sparse marks so text and edges stand out.
                    char::from(ramp[(contrast - lowest * 2 / 3) * ramp.len() / 766])
                };
                let pos = (
                    (i as f32 + 0.5) * w as f32 / cols as f32,
                    (j as f32 + 0.5) * h as f32 / rows as f32,
                );
                if let Some((index, _)) = region {
                    let (u, v) = centers[index];
                    let d = (pos.0 - u).powi(2) + (pos.1 - v).powi(2);
                    if d < nearest[index] {
                        nearest[index] = d;
                        anchors[index] = Some(glyphs.len());
                    }
                }
                let angle = random(&mut seed) * std::f32::consts::TAU;
                let (dy, dx) = angle.sin_cos();
                let speed = 5. + random(&mut seed) * 29.;
                glyphs.push(Glyph {
                    pos,
                    ink,
                    rows: BASIC_FONTS.get(ascii).unwrap_or_default(),
                    drift: (dx * speed, dy * speed),
                    impulse: (0., 0.),
                });
            }
        }
        Self {
            width,
            height,
            theme,
            glyphs,
            anchors,
            wake: [(w as f32 / 2., h as f32 / 2.); 12],
            routes: Vec::new(),
            rat: image::load_from_memory(include_bytes!("rat.png"))
                .expect("bundled mascot")
                .into_rgba8(),
            mouse: (w as f32 / 2., h as f32 / 2.),
            zoom: 1.,
            target: 1.,
            held: false,
            click: None,
            last: Instant::now(),
            age: 0.,
        }
    }

    pub(super) fn route(&mut self, a: usize, b: usize) {
        if let (Some(a), Some(b)) = (self.anchors[a], self.anchors[b]) {
            self.routes.push((a, b));
        }
    }

    pub(super) fn pointer(&mut self, normalized: (f64, f64)) {
        let next = (
            normalized.0.clamp(0., 1.) as f32 * self.width as f32,
            normalized.1.clamp(0., 1.) as f32 * self.height as f32,
        );
        if self.age == 0. {
            self.wake.fill(next);
        }
        self.mouse = next;
    }

    pub(super) fn scroll(&mut self, amount: f64) {
        self.target = (self.target * (-amount as f32 * 0.009).exp()).clamp(0.45, 2.4);
    }

    pub(super) fn button(&mut self, left: bool, pressed: bool) {
        if left {
            self.held = pressed;
        }
        if !pressed {
            return;
        }
        self.click = Some((self.mouse, self.age, left));
        let radius = if left { 68. } else { 145. };
        for glyph in &mut self.glyphs {
            glyph.push(self.mouse, radius, if left { 1.4 } else { 2.6 });
        }
    }

    pub(super) fn draw(&mut self, now: Instant, buf: &mut [u8]) {
        let dt = now
            .saturating_duration_since(self.last)
            .as_secs_f32()
            .min(0.05);
        self.last = now;
        self.age += dt;
        let (w, h) = (self.width as f32, self.height as f32);
        let edge = |x: f32| ((x - 0.94).max(0.) + (x - 0.06).min(0.)) * 3100. * dt;
        let pan = (edge(self.mouse.0 / w), edge(self.mouse.1 / h));
        let previous = self.zoom;
        self.zoom += (self.target - self.zoom) * (dt * 9.).min(1.);
        let scale = self.zoom / previous;
        let mut canvas = Canvas {
            buf,
            w: self.width as i32,
            h: self.height as i32,
        };
        let bg = if self.theme.wallpaper {
            [0; 4]
        } else {
            rgba(self.theme.background)
        };
        let first = canvas.w as usize * 4;
        canvas.buf[..first].as_chunks_mut::<4>().0.fill(bg);
        let mut filled = first;
        while filled < canvas.buf.len() {
            let n = filled.min(canvas.buf.len() - filled);
            canvas.buf.copy_within(..n, filled);
            filled += n;
        }
        // One short entrance jolt, independent of the particles' trajectories.
        let jolt = if self.theme.animations {
            4. * (1. - self.age / 0.16).max(0.)
        } else {
            0.
        };
        let shake = (
            jolt * (self.age * 108.).sin(),
            jolt * (self.age * 86.).cos(),
        );
        let decay = 1. - dt * 1.55;
        let (radius, force) = if self.held { (84., 8.) } else { (46., 3.5) };
        let offset = (
            w * 0.5 * (1. - scale) - pan.0,
            h * 0.5 * (1. - scale) - pan.1,
        );
        for g in &mut self.glyphs {
            g.push(self.mouse, radius, force * dt);
            // Only the extra impulse fades. There is no spring or home position.
            g.pos.0 = wrap(
                g.pos.0 * scale + offset.0 + dt * (g.drift.0 * self.zoom + g.impulse.0),
                w,
            );
            g.pos.1 = wrap(
                g.pos.1 * scale + offset.1 + dt * (g.drift.1 * self.zoom + g.impulse.1),
                h,
            );
            g.impulse.0 *= decay;
            g.impulse.1 *= decay;
            canvas.glyph(
                (g.pos.0 + shake.0) as i32,
                (g.pos.1 + shake.1) as i32,
                &g.rows,
                g.ink,
            );
        }
        for (i, &(a, b)) in self.routes.iter().enumerate() {
            let (x, y) = self.glyphs[a].pos;
            let (u, v) = self.glyphs[b].pos;
            let t = (self.age * 0.28 + i as f32 * 0.37).fract();
            canvas.mouse(
                (x + t * (u - x)) as i32,
                (y + t * (v - y) + 6. * (t * 19.).sin()) as i32,
            );
        }
        for i in 0..4usize.saturating_sub(self.routes.len()) {
            let x = (self.age * (48. + i as f32 * 7.) + w * i as f32 * 0.31).rem_euclid(w);
            let y = h * (0.14 + i as f32 * 0.24) + (x * 0.02 + i as f32).sin() * 18.;
            canvas.mouse(x as i32, y as i32);
        }
        self.wake.rotate_right(1);
        self.wake[0] = self.mouse;
        for (i, &(x, y)) in self.wake.iter().enumerate() {
            let b = 230 - i as u8 * 16;
            canvas.put(x as i32 - 12, y as i32 + 3, [b / 2, b, b, 255]);
        }
        let mut kick = 0.;
        if let Some(((x, y), when, left)) = self.click {
            let t = ((self.age - when) / 0.34).min(1.);
            kick = (std::f32::consts::PI * t).sin() * (1. - t) * 1.6;
            if !left && t < 1. {
                for i in 0..52 {
                    let a = i as f32 * std::f32::consts::TAU / 52.;
                    let radius = t * 145.;
                    canvas.put(
                        (x + a.cos() * radius) as i32,
                        (y + a.sin() * radius) as i32,
                        rgba(self.theme.foreground),
                    );
                }
            }
            if t >= 1. {
                self.click = None;
            }
        }
        canvas.astronaut(&self.rat, self.mouse, kick);
    }
}

impl Glyph {
    fn push(&mut self, origin: Point, radius: f32, force: f32) {
        let (dx, dy) = (self.pos.0 - origin.0, self.pos.1 - origin.1);
        let falloff = 1. - (dx * dx + dy * dy) / (radius * radius);
        if falloff > 0. {
            let amount = force * falloff * falloff;
            self.impulse.0 += dx * amount;
            self.impulse.1 += dy * amount;
        }
    }
}

// Recycle only after the entire glyph has crossed the edge.
fn wrap(x: f32, extent: f32) -> f32 {
    if x < -4. || x >= extent + 4. {
        (x + 4.).rem_euclid(extent + 8.) - 4.
    } else {
        x
    }
}

struct Canvas<'a> {
    buf: &'a mut [u8],
    w: i32,
    h: i32,
}
impl Canvas<'_> {
    #[inline]
    fn put(&mut self, x: i32, y: i32, color: Ink) {
        if (0..self.w).contains(&x) && (0..self.h).contains(&y) {
            let i = ((y * self.w + x) * 4) as usize;
            self.buf[i..i + 4].copy_from_slice(&color);
        }
    }
    fn glyph(&mut self, x: i32, y: i32, rows: &[u8; 8], color: Ink) {
        if x < -4 || y < -4 || x > self.w + 4 || y > self.h + 4 {
            return;
        }
        for (j, &bits) in rows.iter().enumerate() {
            let mut line = bits;
            while line != 0 {
                self.put(
                    x - 4 + line.trailing_zeros() as i32,
                    y - 4 + j as i32,
                    color,
                );
                line &= line - 1;
            }
        }
    }
    fn mouse(&mut self, x: i32, y: i32) {
        for (j, b) in [0x30u16, 0x78, 0xfc, 0x1fe, 0xfffc, 0x4000]
            .iter()
            .enumerate()
        {
            for i in 0..16 {
                if b & (1 << i) != 0 {
                    self.put(x + i, y + j as i32, [255, 206, 92, 255]);
                }
            }
        }
    }
    fn astronaut(&mut self, rat: &image::RgbaImage, (x, y): Point, kick: f32) {
        // Fire the jetpack and kick the astronaut up and forward, keeping its
        // pixel art sharp even at the peak of the jump.
        let x = x as i32 + (kick * 5.) as i32;
        let y = y as i32 - (kick * 8.) as i32;
        for i in 0..(kick * 23.) as i32 {
            let half = (23 - i) / 5;
            for dy in -half..=half {
                let color = if dy.abs() < half && i < 10 {
                    [255, 240, 159, 255]
                } else {
                    [255, 145, 67, 255]
                };
                self.put(x - 16 - i, y + 5 + i / 3 + dy, color);
            }
        }
        for (i, j, pixel) in rat.enumerate_pixels() {
            if pixel.0[3] > 127 {
                self.put(x + i as i32 - 28, y + j as i32 - 24, pixel.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{buffer::Buffer, layout::Rect};
    use std::time::Duration;

    fn sample() -> Universe {
        let area = Rect::new(0, 0, 40, 20);
        let mut cells = Buffer::empty(area);
        cells[(2, 3)].set_symbol("R");
        cells[(3, 3)].set_symbol("A");
        let theme = Theme {
            background: [242, 235, 221],
            foreground: [32, 29, 42],
            wallpaper: false,
            animations: true,
        };
        let mut pixels = vec![rgba(theme.background); 320 * 220];
        pixels[80 * 320 + 200] = [21, 17, 44, 255];
        Universe::new(
            pixels.as_flattened(),
            (320, 220),
            &cells,
            &[
                (Rect::new(0, 0, 20, 20), false),
                (Rect::new(20, 0, 20, 20), true),
            ],
            theme,
        )
    }

    #[test]
    fn immediate_ascii_uses_terminal_glyphs_and_dark_app_ink_on_light_themes() {
        assert_eq!(Universe::size((7680, 4320)), (1440, 810));
        let mut scene = sample();
        assert_eq!(scene.glyphs.len(), 3);
        assert_eq!(scene.glyphs[0].rows, BASIC_FONTS.get('R').unwrap());
        assert_eq!(scene.glyphs[2].ink, [21, 17, 44, 255]);
        let mut pixels = vec![0; 320 * 220 * 4];
        scene.draw(scene.last, &mut pixels);
        assert_eq!(&pixels[..4], &rgba(scene.theme.background));
        assert!(pixels.as_chunks::<4>().0.contains(&scene.glyphs[2].ink));
        scene.theme.wallpaper = true;
        scene.draw(scene.last, &mut pixels);
        assert_eq!(&pixels[..4], &[0; 4]);
    }

    #[test]
    fn same_pane_characters_drift_apart_and_never_spring_home() {
        let mut scene = sample();
        scene.pointer((0.8, 0.8));
        assert_ne!(scene.glyphs[0].drift, scene.glyphs[1].drift);
        scene.glyphs[0].drift = (20., 0.);
        scene.glyphs[1].drift = (-10., 0.);
        let start = scene.glyphs[0].pos.0;
        let mut pixels = vec![0; 320 * 220 * 4];
        for _ in 0..80 {
            scene.draw(scene.last + Duration::from_millis(50), &mut pixels);
        }
        assert!((scene.glyphs[0].pos.0 - start - 80.).abs() < 0.01);
        assert!(scene.glyphs[1].pos.0 > 290.);
    }

    #[test]
    fn clicking_reacts_locally_and_the_jetpack_stops() {
        let mut scene = sample();
        let pos = scene.glyphs[0].pos;
        scene.mouse = (pos.0 - 10., pos.1);
        scene.button(true, true);
        scene.button(true, false);
        assert!(scene.glyphs[0].impulse.0 > 0.);
        assert_eq!(scene.glyphs[2].impulse, (0., 0.));
        let mut pixels = vec![0; 320 * 220 * 4];
        scene.pointer((0.5, 0.5));
        for _ in 0..2 {
            scene.draw(scene.last + Duration::from_millis(50), &mut pixels);
        }
        assert!(pixels.as_chunks::<4>().0.contains(&[255, 145, 67, 255]));
        for _ in 0..6 {
            scene.draw(scene.last + Duration::from_millis(50), &mut pixels);
        }
        assert!(scene.click.is_none());
        assert!(!pixels.as_chunks::<4>().0.contains(&[255, 145, 67, 255]));
    }
}
