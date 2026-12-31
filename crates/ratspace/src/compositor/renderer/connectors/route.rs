use super::{Port, middle};

/// Follow the same elbows as draw_step, measuring distance in pixels so
/// couriers move at the same speed on horizontal and vertical legs.
pub(super) struct Route {
    points: [(i64, i64); 4],
    pub(super) length: i64,
    pub(super) unit: i32,
}

impl Route {
    pub(super) fn pixels(ends: &[Port; 2], cell: (usize, usize)) -> Self {
        let mut path = Self::track(ends, cell);
        path.extend(i64::from(super::rat::RADIUS * path.unit));
        path
    }

    pub(super) fn track([a, b]: &[Port; 2], cell: (usize, usize)) -> Self {
        let center = |x: i64, y: i64| {
            (
                x * cell.0 as i64 + cell.0 as i64 / 2,
                y * cell.1 as i64 + cell.1 as i64 / 2,
            )
        };
        let start = center(a.x, a.y);
        let end = center(b.x, b.y);
        let mid = |x: i64, y: i64| middle(x.min(y), x.max(y));
        let points = if a.vertical {
            let y = mid(a.y, b.y);
            [start, center(a.x, y), center(b.x, y), end]
        } else {
            let x = mid(a.x, b.x);
            [start, center(x, a.y), center(x, b.y), end]
        };
        let gap = if a.vertical {
            (end.1 - start.1).abs()
        } else {
            (end.0 - start.0).abs()
        };
        let unit = ((cell.1 as i32 + 6) / 12)
            .clamp(1, 3)
            .min((gap / 17).max(1) as i32);
        Self {
            points,
            unit,
            length: (end.0 - start.0).abs() + (end.1 - start.1).abs(),
        }
    }

    pub(super) fn left(&self) -> bool {
        self.points[0].0 > self.points[3].0
    }

    // A small lead-in and run-out let the pane borders hide the sprite gradually.
    fn extend(&mut self, distance: i64) {
        for (end, inner) in [(0, 1), (3, 2)] {
            let (x, y) = self.points[end];
            let (u, v) = self.points[inner];
            if (x, y) != (u, v) {
                self.points[end] = (
                    x + (x - u).signum() * distance,
                    y + (y - v).signum() * distance,
                );
                self.length += distance;
            }
        }
    }

    pub(super) fn at(&self, mut distance: i64) -> (i64, i64) {
        for &[(x, y), (u, v)] in self.points.array_windows() {
            let length = (u - x).abs() + (v - y).abs();
            if distance <= length {
                return (
                    x + (u - x).signum() * distance,
                    y + (v - y).signum() * distance,
                );
            }
            distance -= length;
        }
        self.points[3]
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Bounds, route};
    use super::*;
    use ratatui::{buffer::Buffer, layout::Rect, style::Color};

    #[test]
    fn rats_follow_the_same_pixel_path_in_reverse() {
        let a = Bounds::new(0, 0, 3, 3);
        let b = Bounds::new(7, 2, 3, 3);
        let mut cells = Buffer::empty(Rect::new(0, 0, 10, 10));
        for target in [b, b.transpose()] {
            let mut ends = route(a, target, Some((&mut cells, Color::Gray, true))).unwrap();
            let path = Route::pixels(&ends, (10, 24));
            ends.reverse();
            let back = Route::pixels(&ends, (10, 24));
            assert_eq!(path.length, back.length);
            let mut previous = path.at(0);
            for step in 1..=path.length {
                let next = path.at(step);
                assert_eq!(next, back.at(path.length - step));
                assert_eq!(previous.0.abs_diff(next.0) + previous.1.abs_diff(next.1), 1);
                previous = next;
            }
        }
    }

    #[test]
    fn transfer_follows_both_turns_in_either_direction() {
        let a = Bounds::new(0, 0, 3, 3);
        let b = Bounds::new(7, 2, 3, 3);
        for (source, target) in [(a, b), (b, a), (a, b.transpose()), (b.transpose(), a)] {
            let mut cells = Buffer::empty(Rect::new(0, 0, 10, 10));
            let ends = route(source, target, Some((&mut cells, Color::Gray, true))).unwrap();
            let path = Route::track(&ends, (1, 1));
            let mut previous = (ends[0].x, ends[0].y);
            for step in 1..path.length {
                let next = path.at(step);
                assert_ne!(cells[(next.0 as u16, next.1 as u16)].symbol(), " ");
                assert_eq!(previous.0.abs_diff(next.0) + previous.1.abs_diff(next.1), 1);
                previous = next;
            }
            assert_eq!(path.at(path.length), (ends[1].x, ends[1].y));
        }
    }
}
