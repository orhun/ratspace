//! Pixel-art couriers. Cache each pose once and move its crop between cells.
use super::{super::FontLayer, route::Route};
use rustc_hash::FxHashMap;
use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    utils::{Rectangle, Transform},
};

// The sprite pivots around its body, with room for the tail on turns.
pub(super) const RADIUS: i32 = 12;

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct Pose {
    left: bool,
    tilt: i8,
    phase: usize,
    unit: i32,
}

#[derive(Default)]
pub(in crate::compositor::renderer) struct Rats {
    poses: FxHashMap<Pose, MemoryRenderBuffer>,
    cell: (usize, usize),
}

impl Rats {
    pub(super) fn layer(
        &mut self,
        path: &Route,
        step: i64,
        cell: (usize, usize),
        viewport: ratatui::layout::Rect,
    ) -> Option<FontLayer> {
        let unit = path.unit;
        let radius = i64::from(unit) * 6;
        let (x, y) = path.at(step);
        if !(-2 * radius..i64::from(viewport.width) * cell.0 as i64 + 2 * radius).contains(&x)
            || !(-2 * radius..i64::from(viewport.height) * cell.1 as i64 + 2 * radius).contains(&y)
        {
            return None;
        }
        // Sample ahead and behind the body so it leans into the turn.
        let (x0, y0) = path.at((step - radius).max(0));
        let (x1, y1) = path.at((step + radius).min(path.length));
        let (dx, dy) = ((x1 - x0).abs(), y1 - y0);
        let span = (dx + dy.abs()).max(1);
        let pose = Pose {
            left: path.left(),
            tilt: (4.0 * dy as f64 / span as f64).round() as i8,
            phase: (step / i64::from(9 * unit)) as usize % 4,
            unit,
        };
        let position = (
            (2 * x + x0 + x1) / 4,
            (2 * y + y0 + y1) / 4 - i64::from(2 * unit) * dx / span,
        );
        if self.cell != cell {
            self.cell = cell;
            self.poses.clear();
        }
        let (w, h) = (cell.0 as i32, cell.1 as i32);
        // Transparent padding lets a whole-cell layer move a pixel at a time.
        let pad = w.max(h);
        let half = RADIUS * unit;
        let side = 2 * (half + pad);
        let pixels = self.poses.entry(pose).or_insert_with(|| sprite(pose, side));
        let x = position.0 as i32 - half;
        let y = position.1 as i32 - half;
        let left = x.div_euclid(w);
        let top = y.div_euclid(h);
        let width = (x + 2 * half + w - 1).div_euclid(w) - left;
        let height = (y + 2 * half + h - 1).div_euclid(h) - top;
        Some(FontLayer {
            pixels: pixels.clone(),
            bounds: Rectangle::new((left, top).into(), (width, height).into()),
            source: Rectangle::new(
                (
                    f64::from(pad - x.rem_euclid(w)),
                    f64::from(pad - y.rem_euclid(h)),
                )
                    .into(),
                (f64::from(width * w), f64::from(height * h)).into(),
            ),
        })
    }
}

fn sprite(pose: Pose, side: i32) -> MemoryRenderBuffer {
    let Pose {
        unit,
        phase,
        left,
        tilt,
    } = pose;
    // A single yellow silhouette, with a notch for the eye. Only the tail moves.
    const BODY: [&[u8]; 7] = [
        b"      ##",
        b"     ###",
        b"  #######",
        b" #######.#",
        b"###########",
        b" ########",
        b"  #####",
    ];
    const TAIL: [[i32; 7]; 4] = [
        [0, 0, 1, 1, 0, -1, -1],
        [0, -1, 0, 1, 1, 0, -1],
        [0, -1, -1, 0, 1, 1, 0],
        [0, 0, -1, -1, 0, 1, 1],
    ];
    let pixel = |x: i32, y: i32| {
        if let Some(dy) = TAIL[phase].get((-5 - x) as usize) {
            return y == *dy;
        }
        BODY.get((y + 4) as usize)
            .and_then(|row| row.get((x + 4) as usize))
            == Some(&b'#')
    };
    // Rotate only on a cache miss, with nearest-neighbour sampling for crisp pixels.
    let mut rgba = vec![0; (side * side * 4) as usize];
    let (sin, cos) = (f64::from(tilt) * std::f64::consts::FRAC_PI_8).sin_cos();
    let center = side / 2;
    let half = RADIUS * unit;
    for y in -half..half {
        for x in -half..half {
            let u = (f64::from(x) + 0.5) / f64::from(unit) * if left { -1.0 } else { 1.0 };
            let v = (f64::from(y) + 0.5) / f64::from(unit);
            let col = (cos * u + sin * v).floor() as i32;
            let row = (-sin * u + cos * v).floor() as i32;
            if pixel(col, row) {
                let at = (((y + center) * side + (x + center)) * 4) as usize;
                rgba[at..at + 4].copy_from_slice(&[255, 207, 69, 255]);
            }
        }
    }
    MemoryRenderBuffer::from_slice(
        &rgba,
        Fourcc::Abgr8888,
        (side, side),
        1,
        Transform::Normal,
        None,
    )
}
