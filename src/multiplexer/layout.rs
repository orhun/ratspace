use ratatui::layout::Rect;

use super::PaneId;

/// Stores the recursive left-to-right arrangement of panes.
pub(crate) struct PaneLayout {
    root: Node,
}

/// A leaf identifies a pane and each branch splits its area into two parts.
enum Node {
    Pane(PaneId),
    Split {
        axis: Axis,
        ratio: u16,
        first: Box<Node>,
        second: Box<Node>,
    },
}

/// Direction used to divide a pane's available cell area.
enum Axis {
    LeftRight,
}

impl PaneLayout {
    /// Creates a layout containing one pane.
    pub(crate) fn new(pane: PaneId) -> Self {
        Self {
            root: Node::Pane(pane),
        }
    }

    /// Splits the selected pane and places the new pane to its right.
    pub(crate) fn split(&mut self, pane: PaneId, new_pane: PaneId) -> bool {
        Self::split_node(&mut self.root, pane, new_pane)
    }

    /// Returns each pane's rectangle within the available terminal area.
    pub(crate) fn arrange(&self, area: Rect) -> Vec<(PaneId, Rect)> {
        let mut panes = Vec::new();
        Self::arrange_node(&self.root, area, &mut panes);
        panes
    }

    /// Replaces the matching leaf with a pair of leaves.
    fn split_node(node: &mut Node, pane: PaneId, new_pane: PaneId) -> bool {
        match node {
            Node::Pane(id) if *id == pane => {
                *node = Node::Split {
                    axis: Axis::LeftRight,
                    ratio: 50,
                    first: Box::new(Node::Pane(pane)),
                    second: Box::new(Node::Pane(new_pane)),
                };
                true
            }
            Node::Pane(_) => false,
            Node::Split { first, second, .. } => {
                Self::split_node(first, pane, new_pane) || Self::split_node(second, pane, new_pane)
            }
        }
    }

    /// Recursively assigns a rectangle to every pane leaf.
    fn arrange_node(node: &Node, area: Rect, panes: &mut Vec<(PaneId, Rect)>) {
        match node {
            Node::Pane(id) => panes.push((*id, area)),
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let (first_area, second_area) = Self::split_area(area, axis, *ratio);
                Self::arrange_node(first, first_area, panes);
                Self::arrange_node(second, second_area, panes);
            }
        }
    }

    /// Divides a cell rectangle at the requested percentage along one axis.
    fn split_area(area: Rect, axis: &Axis, ratio: u16) -> (Rect, Rect) {
        match axis {
            Axis::LeftRight => {
                let first_width = (u32::from(area.width) * u32::from(ratio) / 100) as u16;
                let second_width = area.width - first_width;
                (
                    Rect::new(area.x, area.y, first_width, area.height),
                    Rect::new(
                        area.x.saturating_add(first_width),
                        area.y,
                        second_width,
                        area.height,
                    ),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::layout::Rect;

    use super::{super::PaneId, PaneLayout};

    #[test]
    fn single_pane_uses_the_full_area() {
        let area = Rect::new(4, 2, 81, 24);
        let layout = PaneLayout::new(PaneId(0));

        assert_eq!(layout.arrange(area), vec![(PaneId(0), area)]);
    }

    #[test]
    fn split_partitions_odd_width_without_gaps_or_overlap() {
        let area = Rect::new(4, 2, 81, 24);
        let mut layout = PaneLayout::new(PaneId(0));

        assert!(layout.split(PaneId(0), PaneId(1)));
        assert_eq!(
            layout.arrange(area),
            vec![
                (PaneId(0), Rect::new(4, 2, 40, 24)),
                (PaneId(1), Rect::new(44, 2, 41, 24)),
            ]
        );
    }

    #[test]
    fn split_finds_and_divides_a_nested_pane() {
        let area = Rect::new(0, 0, 80, 24);
        let mut layout = PaneLayout::new(PaneId(0));

        assert!(layout.split(PaneId(0), PaneId(1)));
        assert!(layout.split(PaneId(1), PaneId(2)));
        assert_eq!(
            layout.arrange(area),
            vec![
                (PaneId(0), Rect::new(0, 0, 40, 24)),
                (PaneId(1), Rect::new(40, 0, 20, 24)),
                (PaneId(2), Rect::new(60, 0, 20, 24)),
            ]
        );
    }
}
