//! Mouse gestures edit the draft only once, on release.
use super::{Drag, Editor, Focus, TABS, Target, themes};
use anyhow::Result;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

impl Editor {
    fn drag_to(&mut self, column: u16) {
        let (Some(drag), Some(edit)) = (&self.drag, &mut self.edit) else {
            return;
        };
        let fraction = (f64::from(column.saturating_sub(drag.area.x))
            / f64::from(drag.area.width.saturating_sub(1).max(1)))
        .min(1.);
        match drag.target {
            Target::Slider(_, slider) => edit.replace(slider.at(fraction).to_string()),
            Target::Channel(channel) => {
                let mut rgb = themes::rgb(&edit.text).unwrap_or_default();
                rgb[channel] = (255. * fraction).round() as u8;
                edit.channel = Some(channel);
                edit.replace(themes::hex(rgb));
            }
            _ => {}
        }
    }

    pub(super) fn mouse(&mut self, mouse: MouseEvent) -> Result<bool> {
        if self.discard {
            return Ok(false);
        }
        if matches!(
            mouse.kind,
            MouseEventKind::Drag(MouseButton::Left) | MouseEventKind::Up(MouseButton::Left)
        ) {
            if self.drag.is_some() {
                self.drag_to(mouse.column);
                if matches!(mouse.kind, MouseEventKind::Up(_))
                    && self.drag.take().is_some_and(|d| d.commit)
                {
                    self.accept()?;
                }
            }
            return Ok(false);
        }
        let hit = self
            .hits
            .iter()
            .rev()
            .find(|(rect, _)| rect.contains((mouse.column, mouse.row).into()))
            .copied();
        if let Some(effects) = &mut self.effects {
            self.message = None;
            match mouse.kind {
                MouseEventKind::ScrollUp => effects.navigate(-1),
                MouseEventKind::ScrollDown => effects.navigate(1),
                MouseEventKind::Down(MouseButton::Left) => match hit.map(|(_, target)| target) {
                    Some(Target::Effect(i)) => {
                        effects.cursor = i;
                        effects.toggle();
                    }
                    Some(Target::ApplyEffects) => self.accept_effects()?,
                    Some(Target::Save) => self.save()?,
                    Some(Target::Tab(tab)) => {
                        self.effects = None;
                        self.select(tab, 0)?;
                    }
                    _ => {}
                },
                _ => {}
            }
            return Ok(false);
        }
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
            && let Some((area, target)) = hit
        {
            self.drag = None;
            match target {
                Target::Save => {
                    self.save()?;
                    return Ok(false);
                }
                Target::Swatch(rgb) if let Some(edit) = &mut self.edit => {
                    edit.replace(themes::hex(rgb));
                    return Ok(false);
                }
                Target::Slider(_, _) | Target::Channel(_) => {
                    let commit = self.edit.is_none();
                    if let Target::Slider(field, _) = target {
                        if !commit && self.field != field {
                            return Ok(false);
                        }
                        self.focus = Focus::Fields;
                        self.field = field;
                        if commit {
                            self.enter()?;
                        }
                    }
                    self.drag = Some(Drag {
                        area,
                        target,
                        commit,
                    });
                    self.drag_to(mouse.column);
                    return Ok(false);
                }
                _ => {}
            }
        }
        if self.edit.is_none() {
            match mouse.kind {
                MouseEventKind::ScrollUp => self.navigate(-1)?,
                MouseEventKind::ScrollDown => self.navigate(1)?,
                MouseEventKind::Down(MouseButton::Left) => {
                    self.message = None;
                    match hit.map(|(_, target)| target) {
                        Some(Target::Tab(tab)) => self.select(tab, 0)?,
                        Some(Target::Group(group)) => {
                            self.select(self.tab, group)?;
                            self.enter()?;
                        }
                        Some(Target::Section(section)) => {
                            for (i, (_, groups)) in TABS.iter().enumerate() {
                                if let Some(group) = groups.iter().position(|(_, s)| s == &section)
                                {
                                    self.select(i, group)?;
                                    self.enter()?;
                                    break;
                                }
                            }
                        }
                        Some(Target::Row(row)) => {
                            if self.focus == Focus::Items {
                                self.item = row;
                            } else {
                                self.focus = Focus::Fields;
                                self.field = row;
                            }
                            self.enter()?;
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        Ok(false)
    }
}
