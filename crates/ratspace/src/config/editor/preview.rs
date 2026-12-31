//! Interactive miniature desktop. Use the draft for visuals without touching the running session.
use super::{
    Editor, THEMES, Target,
    draw::{line, row},
    themes,
};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
    widgets::{Block, BorderType, Clear, Widget},
};
use std::path::PathBuf;
use toml_edit::Item;
mod panel;

#[derive(Default)]
pub(super) struct Sample {
    wallpaper: Option<(PathBuf, Option<image::RgbImage>)>,
    #[cfg(feature = "lock")]
    lock: Option<spacelock::Preview>,
}

#[cfg(feature = "lock")]
impl Sample {
    pub(super) fn clear_lock(&mut self) {
        self.lock = None;
    }
}

impl Editor {
    pub(super) fn animate(&self) -> bool {
        self.section() == "spacelock"
            || (self.tab < 3 && self.flag("compositor.animations", "enabled"))
    }

    fn flag(&self, group: &str, key: &str) -> bool {
        self.doc
            .get(group, key)
            .and_then(Item::as_bool)
            .unwrap_or_default()
    }

    fn text<'a>(&'a self, section: &str, key: &str) -> &'a str {
        if self.section() == section
            && self.name() == key
            && let Some(edit) = &self.edit
            && ((edit.channel.is_some() && themes::rgb(&edit.text).is_some())
                || matches!(key, "family" | "format"))
        {
            return &edit.text;
        }
        self.preview
            .as_ref()
            .and_then(|doc| super::document::table(doc, section)?.get(key))
            .or_else(|| self.doc.get(section, key))
            .and_then(Item::as_str)
            .unwrap_or_default()
    }

    pub(super) fn color(&self, section: &str, key: &str) -> Color {
        self.text(section, key)
            .parse()
            .unwrap_or(Color::Rgb(219, 230, 245))
    }

    fn number(&self, section: &str, key: &str) -> u16 {
        self.numeric(section, key)
            .unwrap_or_default()
            .clamp(0., 65535.) as u16
    }

    pub(super) fn desktop(&mut self, buf: &mut Buffer, r: Rect) {
        #[cfg(feature = "lock")]
        if self.section() == "spacelock" {
            self.lock_screen(buf, r);
            return;
        }

        self.hits.push((r, Target::Section("theme.space")));
        let space = "theme.space";
        let bg = self.color(space, "background");
        let tick = if self.animate() {
            self.started.elapsed().as_millis() as u64
        } else {
            0
        };
        buf.set_style(r, Style::new().bg(bg));
        let interval = self.number(space, "twinkle_interval_ms");
        let twinkle = self.number(space, "twinkle_strength") > 0;
        let stars = ["star_dim", "star_medium", "star_bright"].map(|k| self.color(space, k));
        for n in 0..(u32::from(r.width) * u32::from(r.height) / 12) {
            let hash = (n + 1).wrapping_mul(2654435761);
            let x = r.x + (hash % u32::from(r.width)) as u16;
            let y = r.y + ((hash >> 16) % u32::from(r.height)) as u16;
            let bright =
                interval != 0 && twinkle && (tick / u64::from(interval) + u64::from(n)) % 16 < 2;
            let level = if bright { 2 } else { (hash >> 13) as usize % 2 };
            buf[(x, y)]
                .set_symbol(["·", "·", "✦"][level])
                .set_fg(stars[level]);
        }
        let bottom = self.text("bar", "position") == "bottom";
        let bar = self.text("bar", "visibility") != "hidden"
            && self
                .doc
                .get("bar", "command")
                .and_then(Item::as_array)
                .is_some_and(|a| !a.is_empty());
        if bar {
            self.panel(buf, row(r, if bottom { r.height - 1 } else { 0 }));
        }
        let content = Rect::new(
            r.x,
            r.y + u16::from(bar && !bottom),
            r.width,
            r.height - u16::from(bar),
        );
        if content.height < 4 {
            return;
        }
        let h = if self.section() == "theme.space" {
            (content.height / 2).max(4)
        } else {
            content.height.saturating_sub(2).clamp(4, 16)
        };
        let inset = if content.height >= 15 { 3 } else { 1 };
        let y = content.y + (content.height - h) / 2;
        let split = (u32::from(content.width) * 55 / 100) as u16;
        let left = Rect::new(r.x + inset, y, split - inset - 1, h);
        let right = Rect::new(r.x + split + 1, y, r.width - split - inset - 1, h);
        let in_space = self.section() == space;
        self.wallpaper(buf, content, if in_space { space } else { "theme" });
        if self.tab == 2 && self.widget(buf, content) {
            return;
        }
        let tick_ms = self.number("compositor.animations", "transfer_ms").max(1);
        let slide = (tick % u64::from(tick_ms) * u64::from(h) / u64::from(tick_ms)) as u16;
        if self.section() == "compositor.animations" {
            let symbol = if self.text("compositor.animations", "transfer_style") == "rat" {
                "~•"
            } else {
                " •"
            };
            buf.set_string(
                left.right(),
                y + slide,
                symbol,
                Style::new().fg(self.color("spacebar.theme", "accent")),
            );
        }

        for (area, title, active) in [(left, "⠿  ~/orbit", true), (right, "⠿  Explorer", false)]
        {
            let border = self.color(
                "compositor.style",
                if active {
                    "active_border_color"
                } else {
                    "inactive_border_color"
                },
            );
            let style = Style::new().fg(self.color("theme", "foreground"));
            let opacity = if in_space {
                1.0
            } else {
                self.numeric("theme", "pane_opacity")
                    .unwrap_or_else(|| self.opacity())
                    .clamp(0., 1.)
            };
            let pane = self.color("theme", "background");
            for pos in area.positions() {
                let cell = &mut buf[pos];
                let bg = match (cell.bg, pane) {
                    (Color::Rgb(a, b, c), Color::Rgb(x, y, z)) => {
                        let tint = |v: u8, w: u8| {
                            (v as f64 * (1. - opacity) + w as f64 * opacity).round() as u8
                        };
                        Color::Rgb(tint(a, x), tint(b, y), tint(c, z))
                    }
                    _ => pane,
                };
                cell.reset();
                cell.set_style(style.bg(bg));
            }
            let border_style = self.text("compositor.style", "border");
            let kind = match border_style {
                "double" => BorderType::Double,
                "thick" => BorderType::Thick,
                "rounded" => BorderType::Rounded,
                _ => BorderType::Plain,
            };
            let block = if border_style == "none" {
                Block::default()
            } else {
                Block::bordered().border_type(kind)
            };
            let block = block.border_style(style.fg(border));
            let mut body = block.inner(area);
            block.render(area, buf);
            // The desktop reserves a title row even with borders disabled.
            let header = Rect::new(body.x, area.y, body.width, 1);
            let tint = self.color("theme.ui", if active { "active" } else { "inactive" });
            let title_style = Style::new()
                .bg(tint)
                .fg(self.color("theme.ui", if active { "text" } else { "muted" }));
            Clear.render(header, buf);
            buf.set_style(header, title_style);
            line(buf, header, title, title_style);
            if body.y == area.y {
                body.y += 1;
                body.height -= 1;
            }
            self.hits.push((area, Target::Section("compositor.style")));
            if active {
                self.hits.push((body, Target::Section("theme")));
                let ansi = if self.section() == "theme.bright" {
                    "theme.bright"
                } else {
                    "theme.normal"
                };
                line(
                    buf,
                    row(body, 0),
                    " $ cargo test",
                    style.fg(self.color(ansi, "blue")).bold(),
                );
                line(
                    buf,
                    row(body, 1),
                    " ✓  12 tests passed",
                    style.fg(self.color(ansi, "green")),
                );
                if body.height >= 4 {
                    let size = self.numeric("font", "size").unwrap_or_default();
                    let font = format!(" {size} px  {}", self.text("font", "family"));
                    let font_row = row(body, 2);
                    line(buf, font_row, &font, style);
                    self.hits.push((font_row, Target::Section("font")));
                }
                if body.height >= 7 {
                    for (i, (text, key)) in [
                        (" $ git status", "blue"),
                        (" On branch main", "white"),
                        (" Nothing to commit", "green"),
                        (" $ ▊", "yellow"),
                    ]
                    .iter()
                    .enumerate()
                    {
                        if i + 5 < body.height as usize {
                            line(
                                buf,
                                row(body, 4 + i as u16),
                                text,
                                style.fg(self.color(ansi, key)),
                            );
                        }
                    }
                }
                if body.height >= 3 {
                    for (i, key) in [
                        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
                    ]
                    .iter()
                    .enumerate()
                    {
                        let width = (body.width / 8).clamp(1, 4);
                        let swatch =
                            Rect::new(body.x + i as u16 * width, body.bottom() - 1, width, 1);
                        buf.set_style(swatch, Style::new().bg(self.color(ansi, key)));
                        self.hits.push((swatch, Target::Section(ansi)));
                    }
                }
            } else {
                self.hits.push((body, Target::Section("theme.ui")));
                for (i, text) in [
                    " ▾ orbit",
                    "   ▾ src",
                    "     main.rs",
                    "     config.rs",
                    "     ui.rs",
                    "   ▸ tests",
                    "   Cargo.toml",
                    "   Cargo.lock",
                    "   README.md",
                ]
                .iter()
                .enumerate()
                {
                    let r = row(body, i as u16);
                    if !r.is_empty() {
                        let group = if self.section() == "theme.bar" {
                            "theme.bar"
                        } else {
                            "theme.ui"
                        };
                        let style =
                            style.fg(self.color(group, if i == 0 { "muted" } else { "text" }));
                        if i == 2 {
                            buf.set_style(r, style.bg(self.color(group, "selected")));
                        }
                        line(buf, r, text, style);
                    }
                }
            }
        }
        if self.flag("notifications", "enabled")
            && (self.section() == "notifications" || self.tab == THEMES)
        {
            let position = self.text("notifications", "position");
            let w = (self.number("notifications", "width") / 2).clamp(18, content.width - 2);
            let margin =
                (self.number("notifications", "margin") / 12).min((content.height - 3) / 2);
            let x = if position.ends_with("left") {
                content.x + 1
            } else {
                content.right() - w - 1
            };
            let y = if position.starts_with("top") {
                content.y + margin
            } else {
                content.bottom() - 3 - margin
            };
            let toast = Rect::new(x, y, w, 3);
            Clear.render(toast, buf);
            let style = Style::new()
                .fg(self.color("theme.ui", "text"))
                .bg(self.color("theme.ui", "active"));
            buf.set_style(toast, style);
            line(
                buf,
                toast,
                "  ✦  Notifications",
                style.fg(self.color("theme.normal", "yellow")).bold(),
            );
            line(buf, row(toast, 1), "  Build finished", style);
            line(
                buf,
                row(toast, 2),
                &format!(
                    "  {}s   {} px",
                    self.number("notifications", "timeout"),
                    self.number("notifications", "font_size")
                ),
                style.fg(self.color("theme.ui", "muted")),
            );
            self.hits.push((toast, Target::Section("notifications")));
        }
    }

    fn wallpaper(&mut self, buf: &mut Buffer, r: Rect, section: &str) {
        let name = self.text(section, "background_image");
        if name.is_empty() {
            self.sample.wallpaper = None;
            return;
        }
        let path = if let Some(rest) = name.strip_prefix("~/") {
            dirs::home_dir().unwrap_or_default().join(rest)
        } else {
            self.doc.path.parent().unwrap().join(name)
        };
        if self
            .sample
            .wallpaper
            .as_ref()
            .is_none_or(|(p, _)| *p != path)
        {
            let thumb = crate::output::wallpaper::decode(&path)
                .ok()
                .map(|img| img.thumbnail(360, 200).into_rgb8());
            self.sample.wallpaper = Some((path, thumb));
        }
        if let Some((_, Some(image))) = &self.sample.wallpaper {
            for pos in r.positions() {
                let [red, green, blue] = image
                    .get_pixel(
                        u32::from(pos.x - r.x) * image.width() / u32::from(r.width),
                        u32::from(pos.y - r.y) * image.height() / u32::from(r.height),
                    )
                    .0;
                buf[pos]
                    .set_symbol(" ")
                    .set_bg(Color::Rgb(red, green, blue));
            }
        }
    }

    #[cfg(feature = "lock")]
    pub(super) fn lock_config(doc: &super::Document) -> spacelock::Config {
        let mut settings = toml_edit::Table::new();
        for key in ["animation", "shader", "position"] {
            if let Some(value) = doc.get("spacelock", key) {
                settings.insert(key, value.clone());
            }
        }
        toml::from_str(&settings.to_string()).unwrap_or_default()
    }

    #[cfg(feature = "lock")]
    pub(super) fn refresh_lock(&mut self) {
        if let Some(preview) = &mut self.sample.lock {
            preview.configure(&Self::lock_config(&self.doc));
        }
    }

    #[cfg(feature = "lock")]
    fn lock_screen(&mut self, buf: &mut Buffer, r: Rect) {
        let (animation, shader) = match (&self.effects, self.name()) {
            (Some(list), "animation") => (Some(list.highlighted(spacelock::Animation::ALL)), None),
            (Some(list), "shader") => (None, Some(list.highlighted(spacelock::Shader::ALL))),
            _ => (None, None),
        };
        let preview = self
            .sample
            .lock
            .get_or_insert_with(|| spacelock::Preview::new(&Self::lock_config(&self.doc)));
        preview.render(r, buf, animation, shader);
        self.hits.push((r, Target::Section("spacelock")));
    }
}
