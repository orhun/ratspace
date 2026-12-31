use super::{Frame, NIGHT, Scene};
use font8x8::{BASIC_FONTS, UnicodeFonts};

pub const LOGO: [&str; 6] = [
    r"               __",
    r"   _________ _/ /__________  ____ _________",
    r"  / ___/ __ `/ __/ ___/ __ \/ __ `/ ___/ _ \",
    r" / /  / /_/ / /_(__  ) /_/ / /_/ / /__/  __/",
    r"/_/   \__,_/\__/____/ .___/\__,_/\___/\___/",
    r"                   /_/",
];

pub(super) const LOGO_WIDTH: i32 = LOGO[2].len() as i32;
pub(super) const LOGO_HEIGHT: i32 = LOGO.len() as i32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[cfg_attr(feature = "wayland", derive(clap::ValueEnum))]
#[serde(rename_all = "kebab-case")]
pub enum Position {
    #[default]
    Center,
    TopLeft,
    Top,
    TopRight,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Position {
    pub(super) fn cell_size(self) -> (i32, i32) {
        if self == Self::Center {
            (8, 14)
        } else {
            (5, 9)
        }
    }

    // Use the same anchors for framebuffer pixels and terminal preview cells.
    pub(super) fn origin(self, dx: i32, dy: i32, margin: i32) -> (i32, i32) {
        let x = margin.min(dx / 2);
        let y = margin.min(dy / 2);
        match self {
            Self::Center => (dx / 2, dy / 2),
            Self::TopLeft => (x, y),
            Self::Top => (dx / 2, y),
            Self::TopRight => (dx - x, y),
            Self::BottomLeft => (x, dy - y),
            Self::Bottom => (dx / 2, dy - y),
            Self::BottomRight => (dx - x, dy - y),
        }
    }
}

// Span the full cell so diagonals and underscores join across rows and columns.
fn strokes(ch: char, w: i32, h: i32, mut point: impl FnMut(i32, i32)) {
    let glyph = BASIC_FONTS.get(ch).unwrap_or_default();
    for y in 0..h {
        match ch {
            '/' => point(w - 1 - y * w / h, y),
            '\\' => point(y * w / h, y),
            '_' if y != h - 1 => (),
            _ => {
                let bits = glyph[(y * 8 / h) as usize];
                for x in 0..w {
                    if ch == '_' || bits & (1 << (x * 8 / w)) != 0 {
                        point(x, y);
                    }
                }
            }
        }
    }
}

impl Scene {
    pub(super) fn wordmark(&mut self, frame: Frame, position: Position) {
        let (w, h) = position.cell_size();
        // Keep the bottom anchors clear of the password even before typing.
        let height = match position {
            Position::Bottom | Position::BottomLeft | Position::BottomRight => {
                self.prompt_y() - super::PROMPT_HALF_HEIGHT
            }
            _ => self.h,
        };
        let (left, top) = position.origin(self.w - LOGO_WIDTH * w, height - LOGO_HEIGHT * h, 10);
        // Outline first so neighboring glyphs stay joined over bright scenes.
        for outline in [true, false] {
            for (row, line) in LOGO.iter().enumerate() {
                for (col, ch) in line.chars().enumerate().filter(|&(_, c)| c != ' ') {
                    let glyph = frame
                        .motion
                        .glyph(ch, col, row, LOGO_WIDTH as usize, LOGO.len());
                    if glyph.ch == ' ' {
                        continue;
                    }
                    let x = left + col as i32 * w + (glyph.dx * w as f32).round() as i32;
                    let y = top + row as i32 * h + (glyph.dy * h as f32).round() as i32;
                    let ch = glyph.ch;
                    if outline {
                        strokes(ch, w, h, |dx, dy| {
                            for (i, j) in [(0, -1), (-1, 0), (2, 0), (0, 2), (1, 1)] {
                                self.dot(x + dx + i, y + dy + j, NIGHT);
                            }
                        });
                    } else {
                        let color = self.letter_color(frame, col, row);
                        strokes(ch, w, h, |dx, dy| {
                            self.dot(x + dx, y + dy, color);
                            if position == Position::Center {
                                self.dot(x + dx + 1, y + dy, color);
                                self.dot(x + dx, y + dy + 1, color);
                            }
                        });
                    }
                }
            }
        }
    }

    pub(super) fn letter_color(&self, frame: Frame, col: usize, row: usize) -> u32 {
        use super::{GOLD, ICE, Shader, mix, noise};
        if let Some(color) = self.ink(col, row) {
            // Keep the dark bands of chrome and fire legible against busy backdrops.
            let [_, r, g, b] = color.to_be_bytes();
            let luma = (3. * f32::from(r) + 6. * f32::from(g) + f32::from(b)) / 10.;
            return mix(color, 0xffffffff, (150. - luma) / (255. - luma).max(1.));
        }
        // Sample only the occupied ASCII cells when there is no Vulkan device.
        let (x, y, t) = (col as f32, row as f32, frame.time);
        let wave = |phase: f32| 0.5 + 0.5 * phase.sin();
        let glint = wave(x * 0.18 + y * 0.25 - t * 1.3);
        let sparkle =
            || wave(noise((col + LOGO_WIDTH as usize * row) as u32) * 32. + t * 3.).powi(10);
        let tint = match frame.ink {
            Shader::Moonlight => mix(0xff82aaff, 0xffffffff, glint),
            Shader::Stardust => mix(0xffb69ceb, ICE, glint),
            Shader::Solar | Shader::Random => mix(GOLD, 0xffffefb8, glint),
            Shader::Gold => mix(0xffff9a43, 0xffffee88, glint),
            Shader::Glitter => mix(GOLD, 0xffffffff, sparkle()),
            Shader::Sheen => mix(0xff81c4ff, 0xffffffff, glint.powi(6)),
            Shader::Pulse => mix(0xffff89cb, ICE, wave((x - 22.).abs() * 0.32 - 2. * t)),
            Shader::Scanline => mix(0xff59debc, 0xffffffff, wave(y * 2. - t * 3.).powi(5)),
            Shader::Chrome => mix(0xff7c9ae4, 0xfff1e4be, wave(y + glint)),
            Shader::Fire | Shader::Lava => mix(0xffff5542, 0xffffdf7e, wave(x * 0.57 + y - t * 3.)),
            Shader::Marble | Shader::Plasma => {
                mix(0xffcd86fa, ICE, wave(x * 0.32 + (y + t).sin() * 2. - t))
            }
            Shader::Stripes => mix(0xff89ddff, 0xffff9e7a, wave(x + y - t * 3.).round()),
            Shader::Flow | Shader::Rainbow | Shader::Holo => {
                let p = x * 0.14 + y * 0.35 - t;
                let channel = |a| (105. + 150. * wave(p + a)) as u32;
                0xff000000 | channel(0.) << 16 | channel(2.1) << 8 | channel(4.2)
            }
        };
        mix(
            0xffffe6ad,
            mix(tint, 0xffffffff, glint * 0.25),
            frame.ink_fade,
        )
    }
}
