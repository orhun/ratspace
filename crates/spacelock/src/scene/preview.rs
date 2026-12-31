//! Interactive, unlocked Ratatui preview. Never connects to the compositor or PAM.
use super::{
    Animation, Frame, LOGO, LOGO_HEIGHT, LOGO_WIDTH, NIGHT, Position, Scene, Shader, Show,
};
#[cfg(feature = "wayland")]
use crate::FRAME_INTERVAL;
#[cfg(feature = "wayland")]
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::{buffer::Buffer, layout::Rect, style::Color, text::Line, widgets::Widget};
use std::time::Instant;

fn rgb(pixel: u32) -> Color {
    let [_, r, g, b] = pixel.to_be_bytes();
    Color::Rgb(r, g, b)
}

/// Live terminal view without an output grab, password state or authentication.
pub struct Preview {
    scene: Scene,
    show: Show,
    position: Position,
    random: Show,
    start: Instant,
}

impl Preview {
    pub fn new(config: &crate::Config) -> Self {
        Self {
            scene: Scene::new(16, 9),
            show: Show::configured(config),
            position: config.position,
            random: Show::new(Animation::Random, Shader::Random),
            start: Instant::now(),
        }
    }

    /// Keep the GPU worker and animation clock when the selection changes.
    pub fn configure(&mut self, config: &crate::Config) {
        self.show = Show::configured(config);
        self.position = config.position;
    }

    pub fn render(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        animation: Option<Animation>,
        shader: Option<Shader>,
    ) {
        if area.is_empty() {
            return;
        }
        self.scene.resize(
            area.width.into(),
            i32::from(area.height.saturating_sub(1)) * 2,
        );
        let mut frame = self.show.frame(self.start.elapsed().as_secs_f32() + 2.);
        if let Some(animation) = animation {
            frame.scene = if animation == Animation::Random {
                self.random.frame(frame.time).scene
            } else {
                animation
            };
            frame.fade = 1.;
        }
        if let Some(shader) = shader {
            frame.ink = if shader == Shader::Random {
                self.random.frame(frame.time).ink
            } else {
                shader
            };
            frame.ink_fade = 1.;
        }
        self.scene.update(frame);
        self.scene.background(frame);
        paint(&self.scene, frame, self.position, area, buf, false);
    }
}

fn paint(
    scene: &Scene,
    frame: Frame,
    position: Position,
    area: Rect,
    buf: &mut Buffer,
    controls: bool,
) {
    if area.is_empty() {
        return;
    }
    let rows = area.height.saturating_sub(1);
    for y in 0..rows {
        for x in 0..area.width {
            let sample = |half| {
                let col = usize::from(x) * scene.w as usize / usize::from(area.width);
                let row = (usize::from(y) * 2 + half) * scene.h as usize / (usize::from(rows) * 2);
                rgb(scene.pixels[row * scene.w as usize + col])
            };
            buf[(area.x + x, area.y + y)]
                .set_char('▀')
                .set_fg(sample(0))
                .set_bg(sample(1));
        }
    }

    // Keep an ASCII wordmark even in the narrow configuration sidebar.
    const SMALL: [&str; 3] = [
        r" _   _ ___  __ _   _   __ __",
        r"|_) /_\ |  (_ |_) /_\ /  |_",
        r"| \ | | |  __)|   | | \__|__",
    ];
    let (art, width): (&[&str], _) =
        if i32::from(area.width) >= LOGO_WIDTH && i32::from(rows) >= LOGO_HEIGHT {
            (&LOGO, LOGO_WIDTH)
        } else {
            (&SMALL, SMALL[0].len() as i32)
        };
    let dx = i32::from(area.width) - width;
    let dy = i32::from(rows) - art.len() as i32;
    if dx >= 0 && dy >= 0 {
        let (left, top) = position.origin(dx, dy, 1);
        for (row, line) in art.iter().enumerate() {
            for (col, ch) in line.chars().enumerate().filter(|&(_, c)| c != ' ') {
                let glyph = frame.motion.glyph(ch, col, row, width as usize, art.len());
                if glyph.ch == ' ' {
                    continue;
                }
                // Keep sub-cell idle motion from jittering the text by a whole cell.
                let offset = |v: f32| (v * frame.motion.strength()).round() as i32;
                let x = left + col as i32 + offset(glyph.dx);
                let y = top + row as i32 + offset(glyph.dy);
                if !(0..i32::from(area.width)).contains(&x) || !(0..i32::from(rows)).contains(&y) {
                    continue;
                }
                let tint = scene.letter_color(
                    frame,
                    col * LOGO_WIDTH as usize / width as usize,
                    row * LOGO.len() / art.len(),
                );
                buf[(area.x + x as u16, area.y + y as u16)]
                    .set_char(glyph.ch)
                    .set_fg(rgb(tint))
                    .set_bg(rgb(NIGHT));
            }
        }
    }
    let status = if scene.worker.is_none() {
        format!("{:?} + {:?} (CPU)", frame.scene.software(), frame.ink)
    } else {
        format!("{:?} + {:?}", frame.scene, frame.ink)
    };
    let label = if controls {
        format!("Preview  {status}   b scene   s shader   Space both   q quit")
    } else {
        status
    };
    Line::from(label)
        .centered()
        .render(Rect::new(area.x, area.bottom() - 1, area.width, 1), buf);
}

#[cfg(feature = "wayland")]
pub fn preview(animation: Animation, shader: Shader) -> std::io::Result<()> {
    preview_at(animation, shader, Position::Center)
}

#[cfg(feature = "wayland")]
pub fn preview_at(animation: Animation, shader: Shader, position: Position) -> std::io::Result<()> {
    ratatui::run(|terminal| {
        let size = terminal.size()?;
        let mut scene = Scene::new(i32::from(size.width), i32::from(size.height) * 2);
        let mut show = Show::new(animation, shader);
        let mut start = Instant::now();
        loop {
            let tick = Instant::now();
            let frame = show.frame(start.elapsed().as_secs_f32());
            scene.update(frame);
            scene.background(frame);
            terminal.draw(|f| paint(&scene, frame, position, f.area(), f.buffer_mut(), true))?;
            if !event::poll(FRAME_INTERVAL.saturating_sub(tick.elapsed()))? {
                continue;
            }
            let key = match event::read()? {
                Event::Resize(w, h) => {
                    scene.resize(i32::from(w), i32::from(h) * 2);
                    continue;
                }
                Event::Key(key) => key,
                _ => continue,
            };
            if key.kind == KeyEventKind::Release {
                continue;
            }
            // Random is zero and excluded from ALL, so each discriminant indexes its successor.
            let scene = Animation::ALL[frame.scene as usize % Animation::ALL.len()];
            let ink = Shader::ALL[frame.ink as usize % Shader::ALL.len()];
            show = match key.code {
                KeyCode::Esc | KeyCode::Char('q') => return Ok(()),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(());
                }
                KeyCode::Char('b') | KeyCode::Right => Show::new(scene, frame.ink),
                KeyCode::Char('s') => Show::new(frame.scene, ink),
                KeyCode::Char(' ') => Show::new(scene, ink),
                _ => continue,
            };
            start = Instant::now();
        }
    })
}

#[test]
fn preview_fits_small_terminals() {
    let scene = Scene::software(1280, 720);
    let frame = Show::new(Animation::Stars, Shader::Chrome).frame(2.);
    for (w, h) in [(0, 0), (1, 1), (3, 2), (28, 4), (44, 7), (80, 24)] {
        let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
        paint(&scene, frame, Position::Center, buf.area, &mut buf, true);
        if w >= LOGO_WIDTH as u16 {
            let left = (w - LOGO_WIDTH as u16) / 2;
            let top = (h - 1 - LOGO_HEIGHT as u16) / 2;
            for (row, line) in LOGO.iter().enumerate() {
                for (col, ch) in line.chars().enumerate().filter(|&(_, c)| c != ' ') {
                    assert_eq!(
                        buf[(left + col as u16, top + row as u16)].symbol(),
                        ch.to_string()
                    );
                }
            }
        }
    }
}
