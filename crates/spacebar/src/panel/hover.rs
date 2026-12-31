//! Only the small card animates. A synchronized subsurface follows the bar
//! automatically, has no exclusive zone and never receives pointer events.
use super::{Panel, Position, SubcompositorState};
use crate::{Tone, preview::Preview};
use anyhow::Result;
use ratatui::{buffer::Buffer, layout::Rect, style::Color};
use ratatui_smithay::RatatuiSmithay;
use smithay_client_toolkit::{compositor::Region, shell::WaylandSurface};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use wayland_client::{
    QueueHandle,
    protocol::{wl_shm, wl_subsurface::WlSubsurface, wl_surface::WlSurface},
};

const DELAY: Duration = Duration::from_millis(180);
const FRAME: Duration = Duration::from_millis(16);
type Target = (i32, Arc<Preview>);

pub(super) struct Hover {
    subs: Option<SubcompositorState>,
    pub pointer: Option<f64>,
    pub next: Option<Instant>,
    pub latency_due: Option<Instant>,
    target: Option<Target>,
    card: Option<Card>,
    opacity: f32,
    last: Option<Instant>,
}

impl Hover {
    pub fn new(subs: Option<SubcompositorState>) -> Self {
        Self {
            subs,
            pointer: None,
            next: None,
            latency_due: None,
            target: None,
            card: None,
            opacity: 0.,
            last: None,
        }
    }

    pub fn due(&self, now: Instant) -> bool {
        self.next.is_some_and(|t| t <= now)
    }

    pub fn refresh(&mut self) {
        if let Some(card) = &mut self.card {
            card.rendered = None;
        }
        self.next = Some(Instant::now());
    }

    pub fn leave(&mut self) {
        self.pointer = None;
        self.target(None, Instant::now());
    }

    fn target(&mut self, target: Option<Target>, now: Instant) {
        if self.target == target {
            return;
        }
        if matches!(
            target.as_ref().map(|(_, p)| p.as_ref()),
            Some(Preview::Network { .. })
        ) {
            self.latency_due.get_or_insert(now + DELAY);
        } else {
            self.latency_due = None;
        }
        self.target = target;
        if self.opacity > 0. {
            self.next = Some(now);
        } else if self.target.is_none() {
            self.next = None;
        } else {
            // Live updates must not keep restarting the initial delay.
            self.next.get_or_insert(now + DELAY);
        }
    }

    fn advance(&mut self, now: Instant, animate: bool) -> f32 {
        let dt = self
            .last
            .map_or(FRAME, |t| now.duration_since(t))
            .as_secs_f32();
        let opening = self.target.is_some();
        let goal = if opening { 1. } else { 0. };
        let speed = if opening { 1. / 0.15 } else { 1. / 0.10 };
        self.opacity = if animate {
            (self.opacity + if opening { dt * speed } else { -dt * speed }).clamp(0., 1.)
        } else {
            goal
        };
        self.next = (self.opacity != goal).then_some(now + FRAME);
        self.last = self.next.map(|_| now);
        self.opacity * self.opacity * (3. - 2. * self.opacity)
    }
}

struct Card {
    role: WlSubsurface,
    surface: WlSurface,
    scale: i32,
    font: f32,
    renderer: RatatuiSmithay,
    rendered: Option<Target>,
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Drop for Card {
    fn drop(&mut self) {
        self.role.destroy();
        self.surface.destroy();
    }
}

impl Panel {
    pub(super) fn sync_hover(&mut self, now: Instant) {
        let target = if self.settings.theme.previews
            && self.hover.subs.is_some()
            && !(self.model.panel.leader && self.settings.tabs.minimap)
            && self.pressed.is_none()
        {
            self.hover
                .pointer
                .and_then(|x| self.painter.as_ref()?.preview(x))
        } else {
            None
        };
        self.hover.target(target, now);
    }

    pub(super) fn draw_hover(&mut self, qh: &QueueHandle<Self>, now: Instant) -> Result<()> {
        let opacity = self
            .hover
            .advance(now, self.settings.theme.animate_previews);
        let parent = self.layer.wl_surface();
        if opacity == 0. && self.hover.target.is_none() {
            if let Some(card) = &mut self.hover.card {
                card.surface.attach(None, 0, 0);
                card.surface.commit();
                card.rendered = None;
                parent.commit();
            }
            return Ok(());
        }
        let Some(painter) = self.painter.as_ref() else {
            return Ok(());
        };
        let a = &self.settings.theme;
        let scale = self.scale;
        let fg = painter.color(Tone::Normal);
        let bg = crate::rgb(&a.background)?;
        let bg = bg.map(|v| v.saturating_add(9));
        let font = (a.font_size * 0.90)
            .clamp(10., 28.)
            .min(self.width as f32 / 21.)
            .max(6.)
            * scale as f32;
        if self
            .hover
            .card
            .as_ref()
            .is_none_or(|c| c.scale != scale || c.font != font)
        {
            let Some(subs) = &self.hover.subs else {
                return Ok(());
            };
            let (role, surface) = subs.create_subsurface(parent.clone(), qh);
            let empty = Region::new(&self.compositor)?;
            surface.set_input_region(Some(empty.wl_region()));
            surface.set_buffer_scale(scale);
            let renderer = RatatuiSmithay::new(1, 1, font, &a.font, fg, bg)?;
            self.hover.card = Some(Card {
                role,
                surface,
                scale,
                font,
                renderer,
                rendered: None,
                width: 0,
                height: 0,
                pixels: vec![],
            });
        }
        let card = self.hover.card.as_mut().unwrap();
        if let Some(target) = &self.hover.target
            && card.rendered.as_ref() != Some(target)
        {
            let network;
            let preview = match target.1.as_ref() {
                Preview::Network {
                    interface, traffic, ..
                } if !self.model.latencies.is_empty() => {
                    network = Preview::Network {
                        interface: interface.clone(),
                        traffic: traffic.clone(),
                        sessions: self.model.latencies.clone(),
                    };
                    &network
                }
                preview => preview,
            };
            card.render(preview, bg, |tone| painter.color(tone))?;
            card.rendered = Some(target.clone());
        }
        let Some((mid, _)) = &card.rendered else {
            return Ok(());
        };
        let w = card.width as i32;
        let h = card.height as i32;
        let free = (self.width as i32 - w / scale).max(0);
        let edge = 6.min(free / 2);
        let x = (mid - w / scale / 2).clamp(edge, free - edge);
        let gap = (6. * opacity).round() as i32;
        let y = match self.settings.position {
            Position::Top => self.height as i32 + gap,
            Position::Bottom => -h / scale - gap,
        };
        card.role.set_position(x, y);
        let (buffer, canvas) = self
            .pool
            .create_buffer(w, h, w * 4, wl_shm::Format::Argb8888)?;
        if opacity >= 1. {
            canvas[..card.pixels.len()].copy_from_slice(&card.pixels);
        } else {
            let alpha = (opacity * 256.) as u16;
            for (dst, src) in canvas.iter_mut().zip(&card.pixels) {
                *dst = ((u16::from(*src) * alpha) >> 8) as u8;
            }
        }
        card.surface.damage_buffer(0, 0, w, h);
        buffer.attach_to(&card.surface)?;
        card.surface.commit();
        if self.hover.next.is_some() {
            parent.frame(qh, parent.clone());
            self.pending = true;
        }
        parent.commit();
        Ok(())
    }
}

impl Card {
    fn render(
        &mut self,
        preview: &Preview,
        background: [u8; 3],
        color: impl Fn(Tone) -> [u8; 3],
    ) -> Result<()> {
        let (cols, rows) = preview.size();
        let (cw, ch) = self.renderer.cell_pixel_size();
        let (w, h) = (cw * usize::from(cols), ch * usize::from(rows));
        let unit = self.scale as usize;
        let pad = unit * 9;
        self.width = w.next_multiple_of(unit);
        self.height = (h + 2 * pad).next_multiple_of(unit);
        self.renderer.resize(w as i32, h as i32);
        let rgb = |[r, g, b]: [u8; 3]| Color::Rgb(r, g, b);
        let mut buf = Buffer::empty(Rect::new(0, 0, cols, rows));
        preview.paint(&mut buf, |tone| rgb(color(tone)), rgb(background));
        self.renderer
            .draw(&buf, &(0..rows).collect::<Vec<_>>(), None)?;
        self.pixels.resize(self.width * self.height * 4, 0);
        let [r, g, b] = background;
        let border = color(Tone::Muted);
        let edge = |i: usize| border[i].midpoint(background[i]).midpoint(background[i]);
        for (y, line) in self.pixels.chunks_exact_mut(self.width * 4).enumerate() {
            for (x, p) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *p = if x < unit || x >= self.width - unit || y < unit || y >= self.height - unit {
                    [edge(2), edge(1), edge(0), 255]
                } else {
                    [b, g, r, 255]
                };
            }
        }
        let mut pixels = self.renderer.pixels().clone();
        let _ = pixels.render().draw(|bytes| {
            for (dst, src) in self
                .pixels
                .chunks_exact_mut(self.width * 4)
                .skip(pad)
                .zip(bytes.chunks_exact(w * 4))
            {
                for (d, s) in dst
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(src.as_chunks::<4>().0)
                    .skip(unit)
                    .take(w - unit * 2)
                {
                    *d = [s[2], s[1], s[0], 255];
                }
            }
            Ok::<_, std::convert::Infallible>(vec![])
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(text: &str) -> Option<Target> {
        Some((42, Arc::new(Preview::List(text.to_owned(), vec![]))))
    }

    #[test]
    fn network_refresh_is_delayed_and_stops_when_the_pointer_leaves() {
        let mut hover = Hover::new(None);
        let now = Instant::now();
        let network = Arc::new(Preview::Network {
            interface: "eth0".into(),
            traffic: vec![],
            sessions: vec![],
        });
        hover.target(Some((42, network.clone())), now);
        hover.target(Some((44, network)), now + FRAME);
        assert_eq!(hover.latency_due, Some(now + DELAY));
        hover.leave();
        assert_eq!(hover.latency_due, None);
    }

    #[test]
    fn passing_over_an_item_cancels_the_preview() {
        let mut hover = Hover::new(None);
        let now = Instant::now();
        hover.target(target("First"), now);
        hover.target(target("Updated"), now + FRAME);
        assert!(!hover.due(now + FRAME));
        assert!(hover.due(now + DELAY));
        hover.leave();
        assert!(hover.next.is_none());
    }

    #[test]
    fn animation_stops_and_reverses_without_jumping() {
        let mut hover = Hover::new(None);
        let now = Instant::now();
        hover.target(target("Test"), now);
        let start = now + DELAY;
        hover.advance(start, true);
        let halfway = hover.advance(start + FRAME * 4, true);
        hover.target(None, start + FRAME * 5);
        let closing = hover.advance(start + FRAME * 5, true);
        assert!(closing > 0. && closing < halfway);
        assert_eq!(hover.advance(start + FRAME * 15, true), 0.);
        assert!(hover.next.is_none());
        hover.target(target("Test"), now);
        assert_eq!(hover.advance(start, false), 1.);
        assert!(hover.next.is_none());
    }
}
