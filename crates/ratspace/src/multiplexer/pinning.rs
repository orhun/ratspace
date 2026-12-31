//! Each tab owns its layout. Shared leaves refer to the same live pane.
use super::{Multiplexer, PaneId, SplitAxis, Tab};
use serde::Deserialize;
use std::num::NonZeroUsize;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Membership {
    Tabs(Vec<usize>),
    All,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Rule {
    Number(NonZeroUsize),
    List(Vec<NonZeroUsize>),
    Pattern(String),
}

impl<'de> Deserialize<'de> for Membership {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        match Rule::deserialize(d)? {
            Rule::Number(n) => Ok(Self::Tabs(vec![n.get()])),
            Rule::List(list) if (1..=32).contains(&list.len()) => {
                let mut numbers = Vec::new();
                for n in list {
                    if !numbers.contains(&n.get()) {
                        numbers.push(n.get());
                    }
                }
                Ok(Self::Tabs(numbers))
            }
            Rule::Pattern(p) if p == "*" => Ok(Self::All),
            _ => Err(D::Error::custom(
                "expected a tab number, 1 to 32 tab numbers or '*'",
            )),
        }
    }
}

impl Tab {
    fn add_pinned(&mut self, id: PaneId, axis: SplitAxis) {
        let active = self.active_pane;
        let empty = self.layout.is_empty();
        self.split(active, id, axis);
        if !empty {
            self.active_pane = active;
        }
    }
}

impl Multiplexer {
    pub(crate) fn pinned(&self, id: PaneId) -> bool {
        self.pane(id).is_some_and(|p| p.pin_all)
            || self
                .tabs
                .iter()
                .filter(|tab| tab.layout.contains(id))
                .nth(1)
                .is_some()
    }

    pub(crate) fn membership(&self, id: PaneId) -> Membership {
        if self.pane(id).is_some_and(|p| p.pin_all) {
            return Membership::All;
        }
        Membership::Tabs(
            self.tabs
                .iter()
                .filter(|tab| tab.layout.contains(id))
                .map(|tab| tab.name.parse().expect("numeric tab name"))
                .collect(),
        )
    }

    pub(crate) fn set_membership(
        &mut self,
        id: PaneId,
        membership: &Membership,
        grid: (u16, u16),
        output: (i32, i32),
    ) -> bool {
        let Some(source) = self.tab_for_pane(id) else {
            return false;
        };
        if self.pane(id).is_none_or(|p| p.is_dialog()) {
            return false;
        }
        let active = self.active_tab().id;
        let home = self.tabs[source].id;
        let focused = self.active_pane_id() == id;
        let numbers = match membership {
            Membership::All => self.tabs.iter().map(|t| t.name.parse().unwrap()).collect(),
            Membership::Tabs(tabs) => tabs.clone(),
        };
        let pane = self.pane_mut(id).unwrap();
        pane.pin_all = matches!(membership, Membership::All);
        for &number in &numbers {
            if let Some(i) = self.numbered_tab(number) {
                if !self.tabs[i].layout.contains(id) {
                    let (_, axis) = self.tab_split(i, grid, output);
                    self.tabs[i].add_pinned(id, axis);
                }
            } else {
                let mut tab = Tab::new(id, number);
                tab.id = self.next_id;
                self.next_id.0 += 1;
                self.insert_tab(tab, number);
            }
        }
        let keep = |tab: &Tab| numbers.contains(&tab.name.parse().unwrap());
        for i in (0..self.tabs.len()).rev() {
            if self.tabs[i].layout.contains(id) && !keep(&self.tabs[i]) {
                self.detach_pane(id, i);
            }
        }
        let previous = self.tabs.iter().position(|t| t.id == active);
        if focused || previous.is_none() {
            self.active_tab = self
                .tabs
                .iter()
                .position(|t| t.id == home && t.layout.contains(id))
                .or_else(|| self.numbered_tab(numbers[0]))
                .unwrap();
            self.active_tab_mut().active_pane = id;
        } else if let Some(i) = previous {
            self.active_tab = i;
        }
        true
    }

    pub(super) fn include_pinned(&self, tab: &mut Tab) {
        for (&id, pane) in &self.panes {
            if pane.pin_all && !tab.layout.contains(id) {
                tab.add_pinned(id, SplitAxis::LeftRight);
            }
        }
    }

    /// Release only this tab's view of a pane that is still in use elsewhere.
    pub(crate) fn release_shared(&mut self, id: PaneId, tab: PaneId) -> bool {
        let Some(index) = self
            .tabs
            .iter()
            .position(|t| t.id == tab && t.layout.contains(id))
        else {
            return false;
        };
        if !self
            .tabs
            .iter()
            .any(|t| t.id != tab && t.layout.contains(id))
        {
            return false;
        }
        self.detach_pane(id, index);
        true
    }

    /// Retire the tab's references first. Only request close on its exclusive panes.
    pub(crate) fn release_active_tab(&mut self) -> (Vec<PaneId>, bool) {
        if self.active_tab_empty() && self.tabs.len() > 1 {
            self.tabs.remove(self.active_tab);
            self.active_tab = self.active_tab.min(self.tabs.len() - 1);
            return (Vec::new(), true);
        }
        let mut changed = false;
        let mut exclusive = Vec::new();
        let tab = self.active_tab_id();
        for id in self.active_tab_pane_ids() {
            if self.release_shared(id, tab) {
                changed = true;
            } else {
                exclusive.push(id);
            }
        }
        (exclusive, changed)
    }
}
