//! A single readback becomes a field of independent, colored glyphs. Physics
//! uses a bounded virtual screen, regardless of the native output resolution.
use font8x8::{BASIC_FONTS, UnicodeFonts};
use std::time::Instant;

type Point = (f32, f32);
type Ink = [u8; 4];

struct Glyph {
    home: Point,
    pos: Point,
    velocity: Point,
    ink: Ink,
    rows: [u8; 8],
    cluster: usize,
}

#[derive(Default)]
struct Cloud {
    offset: Point,
    velocity: Point,
}

pub(super) struct Universe {
    width: usize,
    height: usize,
    still: Vec<u8>,
    glyphs: Vec<Glyph>,
    clouds: Vec<Cloud>,
    routes: Vec<(usize, usize)>,
    centers: Vec<Point>,
    wake: [Point; 12],
    pickup: Option<(Point, f32)>,
    mouse: Point,
    pan: Point,
    zoom: f32,
    target: f32,
    held: Option<usize>,
    shock: Option<(Point, f32)>,
    cheese: [Point; 6],
    seed: u32,
    score: u32,
    rat: image::RgbaImage,
    last: Instant,
    age: f32,
    pub(super) returning: Option<f32>,
}

fn random(seed: &mut u32) -> f32 {
    *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    (*seed >> 8) as f32 / 16777216.
}
fn smooth(v: f32) -> f32 {
    let t = v.clamp(0., 1.);
    t * t * (3. - 2. * t)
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
    ) -> Self {
        let (w, h) = Self::size(size);
        let (width, height) = (w as usize, h as usize);
        let (sw, sh) = (size.0 as usize, size.1 as usize);
        let mut still = vec![0; 4 * width * height];
        if (width, height) == (sw, sh) {
            still.copy_from_slice(src);
        } else {
            for (i, p) in still.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let at = ((i / width * sh / height) * sw + (i % width * sw / width)) * 4;
                p.copy_from_slice(&src[at..at + 4]);
            }
        }
        let mut seed = 0x5ca1ab1e;
        let mut glyphs = Vec::with_capacity(width * height / 88);
        let mut clouds = Vec::with_capacity(regions.len() + 1);
        for _ in 0..=regions.len() {
            clouds.push(Cloud {
                offset: (0., 0.),
                velocity: (
                    (random(&mut seed) - 0.5) * 29.,
                    (random(&mut seed) - 0.5) * 20.,
                ),
            });
        }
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
        // Sample highlights for contrast and use the actual terminal glyph
        // when there is one. Dim large uniform areas on light pages.
        for j in 0..rows {
            for i in 0..cols {
                let x = i * width / cols;
                let y = j * height / rows;
                let x1 = (i + 1) * width / cols;
                let y1 = (j + 1) * height / rows;
                let mut max = 0;
                let mut min = 765;
                let mut ink = [0, 0, 0, 255];
                for v in (y..y1).step_by(((y1 - y) / 14).max(1)) {
                    let row = &still[4 * (v * width + x)..4 * (v * width + x1)];
                    for pixel in row
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .step_by(((x1 - x) / 10).max(1))
                    {
                        let l = pixel[0] as u32 + pixel[1] as u32 + pixel[2] as u32;
                        min = min.min(l);
                        if l > max {
                            max = l;
                            ink.copy_from_slice(pixel);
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
                if ch.is_some() {
                    if duplicate {
                        continue;
                    }
                    if let Some(ratatui::style::Color::Rgb(r, g, b)) = terminal.map(|c| c.fg) {
                        ink = [r, g, b, 255];
                    } else if max < 150 {
                        ink = [184, 209, 239, 255];
                    }
                }
                if max < 138 && ch.is_none() && random(&mut seed) > 0.025 {
                    continue;
                }
                let ramp = b"  .:;=+ox#%@";
                let idx = ((max - min / 2) as usize * ramp.len() / 766).max(2);
                let ascii = ch.unwrap_or(char::from(ramp[idx]));
                for c in &mut ink[..3] {
                    *c = if min > 540 {
                        (*c as f32 * 0.52) as u8
                    } else {
                        c.saturating_add(17)
                    };
                }
                ink[3] = 255;
                let home = (((x + x1) / 2) as f32, ((y + y1) / 2) as f32);
                glyphs.push(Glyph {
                    home,
                    pos: home,
                    ink,
                    rows: BASIC_FONTS.get(ascii).unwrap_or_default(),
                    velocity: (
                        (random(&mut seed) - 0.5) * 32.,
                        (random(&mut seed) - 0.5) * 24.,
                    ),
                    cluster: region.map_or(0, |(n, _)| n + 1),
                });
            }
        }
        let cheese = std::array::from_fn(|_| {
            (
                (0.07 + random(&mut seed) * 0.86) * w as f32,
                (0.07 + random(&mut seed) * 0.86) * h as f32,
            )
        });
        Self {
            width,
            height,
            still,
            glyphs,
            clouds,
            centers,
            wake: [(w as f32 / 2., h as f32 / 2.); 12],
            pickup: None,
            routes: Vec::new(),
            cheese,
            seed,
            score: 0,
            rat: image::load_from_memory(include_bytes!("rat.png"))
                .expect("bundled mascot")
                .into_rgba8(),
            mouse: (w as f32 / 2., h as f32 / 2.),
            pan: (0., 0.),
            zoom: 1.,
            target: 1.,
            held: None,
            shock: None,
            last: Instant::now(),
            age: 0.,
            returning: None,
        }
    }

    pub(super) fn route(&mut self, a: usize, b: usize) {
        self.routes.push((a, b));
    }

    pub(super) fn pointer(&mut self, normalized: (f64, f64)) {
        let next = (
            normalized.0.clamp(0., 1.) as f32 * self.width as f32,
            normalized.1.clamp(0., 1.) as f32 * self.height as f32,
        );
        if self.age == 0. {
            self.wake.fill(next);
        }
        if let Some(i) = self.held {
            let d = (
                (next.0 - self.mouse.0) / self.zoom,
                (next.1 - self.mouse.1) / self.zoom,
            );
            let cloud = &mut self.clouds[i];
            cloud.offset.0 += d.0;
            cloud.offset.1 += d.1;
            cloud.velocity = (
                (d.0 * 38.).clamp(-450., 450.),
                (d.1 * 38.).clamp(-450., 450.),
            );
        }
        self.mouse = next;
    }
    pub(super) fn scroll(&mut self, amount: f64) {
        self.target = (self.target * (-amount as f32 * 0.009).exp()).clamp(0.45, 2.4);
    }
    fn world(&self) -> Point {
        let a = (self.width as f32 * 0.5, self.height as f32 * 0.5);
        (
            (self.mouse.0 - a.0) / self.zoom + a.0 + self.pan.0,
            (self.mouse.1 - a.1) / self.zoom + a.1 + self.pan.1,
        )
    }
    pub(super) fn button(&mut self, left: bool, pressed: bool) {
        let (x, y) = self.world();
        if left {
            self.held = if pressed {
                self.glyphs
                    .iter()
                    .min_by_key(|g| ((g.pos.0 - x).powi(2) + (g.pos.1 - y).powi(2)) as u32)
                    .map(|g| g.cluster)
            } else {
                None
            };
        } else if pressed {
            self.shock = Some((self.mouse, self.age));
            for g in &mut self.glyphs {
                let (dx, dy) = (g.pos.0 - x, g.pos.1 - y);
                let power = 90000. / (dx * dx + dy * dy + 2600.);
                g.velocity.0 += dx * power;
                g.velocity.1 += dy * power;
            }
        }
    }

    pub(super) fn draw(&mut self, now: Instant, buf: &mut [u8]) -> bool {
        let dt = now
            .saturating_duration_since(self.last)
            .as_secs_f32()
            .min(0.05);
        self.last = now;
        self.age += dt;
        if let Some(t) = &mut self.returning {
            *t += dt;
        }
        let ret = self.returning.unwrap_or(0.);
        let back = smooth(ret / 0.64);
        let (w, h) = (self.width as f32, self.height as f32);
        let edge = |x: f32| ((x - 0.94).max(0.) + (x - 0.06).min(0.)) * 5100.;
        self.pan.0 += edge(self.mouse.0 / w) * dt / self.zoom;
        self.pan.1 += edge(self.mouse.1 / h) * dt / self.zoom;
        self.zoom += (self.target - self.zoom) * (dt * 9.).min(1.);
        let (mx, my) = self.world();
        let pan = self.pan;
        let zoom = self.zoom;
        let screen = |(x, y): Point| {
            (
                (x - pan.0 - w / 2.) * zoom + w / 2.,
                (y - pan.1 - h / 2.) * zoom + h / 2.,
            )
        };
        let mut canvas = Canvas {
            buf,
            w: self.width as i32,
            h: self.height as i32,
        };
        let bg = [6, 11, 26, 255];
        let first = canvas.w as usize * 4;
        canvas.buf[..first].as_chunks_mut::<4>().0.fill(bg);
        let mut filled = first;
        while filled < canvas.buf.len() {
            let n = filled.min(canvas.buf.len() - filled);
            canvas.buf.copy_within(..n, filled);
            filled += n;
        }
        let mut seed = 42;
        for _ in 0..310 {
            let depth = random(&mut seed);
            let x = (random(&mut seed) * w - pan.0 * depth - self.age * 7. * depth).rem_euclid(w);
            let y = (random(&mut seed) * h - pan.1 * depth).rem_euclid(h);
            let b = (95. + 65. * (depth * 472. + self.age * 2.).sin()) as u8;
            canvas.put(x as i32, y as i32, [b / 2, b, b.saturating_add(52), 255]);
        }
        let drift = smooth((self.age - 0.42) / 0.88);
        for (i, c) in self.clouds.iter_mut().enumerate() {
            if self.held != Some(i) {
                let a = self.age * 0.74 + i as f32 * 2.7;
                c.offset.0 += (c.velocity.0 + 9. * a.cos()) * dt * drift;
                c.offset.1 += (c.velocity.1 + 6. * a.sin()) * dt * drift;
                c.velocity.0 *= 1. - dt * 0.6;
                c.velocity.1 *= 1. - dt * 0.6;
            }
        }
        let attract = self.held.is_some();
        let relax = 1. - dt * 1.65;
        for g in &mut self.glyphs {
            let c = &self.clouds[g.cluster];
            let dx = mx - g.pos.0;
            let dy = my - g.pos.1;
            let r = dx * dx + dy * dy;
            let strength = if attract {
                170000. / (r + 4200.)
            } else {
                -52000. / (r + 1800.)
            };
            let tx = g.home.0 + c.offset.0;
            let ty = g.home.1 + c.offset.1;
            g.velocity.0 = g.velocity.0 * relax
                + dt * ((tx - g.pos.0) * 3.1 + dx * strength - dy * strength * 0.46);
            g.velocity.1 = g.velocity.1 * relax
                + dt * ((ty - g.pos.1) * 3.1 + dy * strength + dx * strength * 0.46);
            g.pos.0 += dt * g.velocity.0 * drift;
            g.pos.1 += dt * g.velocity.1 * drift;
            let (x, y) = screen(g.pos);
            let x = x + (g.home.0 - x) * back;
            let y = y + (g.home.1 - y) * back;
            canvas.glyph(x as i32, y as i32, &g.rows, g.ink);
        }
        if let Some(((x, y), t)) = self.shock
            && self.age - t < 0.6
        {
            for i in 0..100 {
                let a = i as f32 * std::f32::consts::TAU / 100.;
                let radius = (self.age - t) * 540.;
                canvas.put(
                    (x + a.cos() * radius) as i32,
                    (y + a.sin() * radius) as i32,
                    [255, 203, 100, 255],
                );
            }
        }
        if ret == 0. && self.age > 0.52 {
            for (i, c) in self.cheese.iter_mut().enumerate() {
                let (mut x, mut y) = screen(*c);
                x = x.rem_euclid(w);
                y = (y + (self.age * 1.6 + i as f32).sin() * 7.).rem_euclid(h);
                if (x - self.mouse.0).hypot(y - self.mouse.1) < 26. {
                    self.pickup = Some(((x, y), self.age));
                    self.score = self.score.saturating_add(1);
                    *c = (
                        mx + (random(&mut self.seed) - 0.5) * w,
                        my + (random(&mut self.seed) - 0.5) * h,
                    );
                } else {
                    canvas.cheese(x as i32, y as i32);
                }
            }
            if let Some(((x, y), when)) = self.pickup {
                let t = (self.age - when) / 0.42;
                if t < 1. {
                    for i in 0..12 {
                        let angle = std::f32::consts::TAU * i as f32 / 12.;
                        let radius = 52. * smooth(t);
                        canvas.put(
                            (x + radius * angle.cos()) as i32,
                            (y + radius * angle.sin()) as i32,
                            [255, 210, 90, 255],
                        );
                    }
                }
            }
            self.wake.rotate_right(1);
            self.wake[0] = self.mouse;
            for (i, &(x, y)) in self.wake.iter().enumerate() {
                let b = 230 - i as u8 * 16;
                canvas.put(x as i32 - 12, y as i32 + 3, [b / 2, b, b, 255]);
            }
            for (i, &(a, b)) in self.routes.iter().enumerate() {
                let center = |n: usize| {
                    let p = self.centers[n];
                    let c = self.clouds[n + 1].offset;
                    screen((p.0 + c.0, p.1 + c.1))
                };
                let (x, y) = center(a);
                let (u, v) = center(b);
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
            let scale = 1. + self.score.min(10) as f32 * 0.08;
            canvas.astronaut(&self.rat, self.mouse, scale);
        }
        // CRT sweep in either direction. A rapid escape reverses at the current row.
        let scan = (smooth(self.age / 0.55) * (1. - smooth((ret - 0.38) / 0.4)) * h) as usize;
        if scan < self.height {
            let at = scan * first;
            canvas.buf[at..].copy_from_slice(&self.still[at..]);
            canvas.buf[at..at + first]
                .as_chunks_mut::<4>()
                .0
                .fill([139, 218, 250, 255]);
        }
        ret >= 0.78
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
    fn cheese(&mut self, x: i32, y: i32) {
        for j in -7..7 {
            for i in (-9..=9).filter(|i| j >= 0 || *i >= -9 - j * 2) {
                let hole = (i + 3) * (i + 3) + (j - 3) * (j - 3) < 5
                    || (i - 4) * (i - 4) + (j + 2) * (j + 2) < 4;
                self.put(
                    x + i,
                    y + j,
                    if hole {
                        [207, 119, 38, 255]
                    } else if j < 0 {
                        [255, 236, 132, 255]
                    } else {
                        [255, 184, 55, 255]
                    },
                );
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
    fn astronaut(&mut self, rat: &image::RgbaImage, (x, y): Point, s: f32) {
        for j in 0..(48. * s) as i32 {
            for i in 0..(56. * s) as i32 {
                let pixel = rat.get_pixel((i as f32 / s) as u32, (j as f32 / s) as u32);
                if pixel.0[3] > 127 {
                    self.put(
                        x as i32 + i - (28. * s) as i32,
                        y as i32 + j - (24. * s) as i32,
                        pixel.0,
                    );
                }
            }
        }
    }
}

#[test]
fn bounded_grid_scatter_and_return() {
    use ratatui::{buffer::Buffer, layout::Rect};
    assert_eq!(Universe::size((7680, 4320)), (1440, 810));
    let rect = Rect::new(0, 0, 10, 5);
    let mut buffer = Buffer::empty(rect);
    buffer[(2, 3)].set_symbol("R");
    let mut pixels = vec![255; 80 * 60 * 4];
    let mut scene = Universe::new(&pixels, (80, 60), &buffer, &[(rect, false)]);
    assert!(
        scene
            .glyphs
            .iter()
            .any(|g| g.rows == BASIC_FONTS.get('R').unwrap())
    );
    scene.pointer((0.3, 0.6));
    scene.button(false, true);
    let start = scene.last;
    let tick = std::time::Duration::from_millis(32);
    for i in 1..50 {
        assert!(!scene.draw(start + tick * i, &mut pixels));
    }
    scene.returning = Some(0.);
    for i in 50..80 {
        if scene.draw(start + tick * i, &mut pixels) {
            return;
        }
    }
    panic!("failed to return");
}
