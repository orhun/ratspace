use anyhow::{Context, Result};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style},
    widgets::{Block, BorderType, Borders, Widget},
};

use crate::config::{PaneBorder, PaneStyleConfig};

/// Draws pane borders and computes the content rectangle inside them.
#[derive(Clone, Copy)]
pub(super) struct PaneStyle {
    border: Option<BorderType>,
    active_border_color: Color,
    inactive_border_color: Color,
}

impl PaneStyle {
    /// Builds validated pane styling from the user's configuration.
    pub(super) fn new(config: &PaneStyleConfig) -> Result<Self> {
        let border = match config.border {
            PaneBorder::None => None,
            PaneBorder::Plain => Some(BorderType::Plain),
            PaneBorder::Rounded => Some(BorderType::Rounded),
            PaneBorder::Double => Some(BorderType::Double),
            PaneBorder::Thick => Some(BorderType::Thick),
        };

        Ok(Self {
            border,
            active_border_color: Self::parse_color(&config.active_border_color)
                .context("parse compositor.style.active_border_color")?,
            inactive_border_color: Self::parse_color(&config.inactive_border_color)
                .context("parse compositor.style.inactive_border_color")?,
        })
    }

    /// Returns the terminal and application area inside the pane frame.
    pub(super) fn inner_area(self, area: Rect) -> Rect {
        if self.frame_border(area).is_none() {
            return area;
        }

        Rect::new(
            area.x.saturating_add(1),
            area.y.saturating_add(1),
            area.width.saturating_sub(2),
            area.height.saturating_sub(2),
        )
    }

    /// Indicates whether pane splits should use a shared border cell.
    pub(super) fn shares_borders(self) -> bool {
        self.border.is_some()
    }

    /// Creates a pane frame widget with the selected focus color.
    pub(super) fn frame(self, active: bool) -> PaneFrame {
        PaneFrame {
            style: self,
            active,
        }
    }

    /// Returns a border when the pane is large enough to frame.
    fn frame_border(self, area: Rect) -> Option<BorderType> {
        self.border.filter(|_| area.width >= 3 && area.height >= 3)
    }

    /// Parses one configured color string.
    fn parse_color(value: &str) -> Result<Color> {
        value
            .parse()
            .with_context(|| format!("invalid color {value}"))
    }
}

/// Draws one pane's border as a Ratatui widget.
#[derive(Clone, Copy)]
pub(super) struct PaneFrame {
    style: PaneStyle,
    active: bool,
}

impl Widget for PaneFrame {
    fn render(self, area: Rect, buffer: &mut Buffer) {
        let Some(border) = self.style.frame_border(area) else {
            return;
        };
        let color = if self.active {
            self.style.active_border_color
        } else {
            self.style.inactive_border_color
        };

        Block::default()
            .borders(Borders::ALL)
            .border_type(border)
            .border_style(Style::default().fg(color))
            .render(area, buffer);
    }
}
