use ratatui::layout::Rect;

use super::PaneId;

/// Axis along which a pane is divided.
#[derive(Clone, Copy)]
pub(crate) enum SplitAxis {
    /// Place panes beside each other.
    LeftRight,
    /// Place panes one above the other.
    TopBottom,
}

impl SplitAxis {
    /// Chooses a split axis from the pane's physical pixel aspect ratio.
    pub(crate) fn for_pane(area: Rect, output_size: (i32, i32), grid_size: (u16, u16)) -> Self {
        let is_tall = u128::from(area.height)
            * u128::from(output_size.1.max(1) as u32)
            * u128::from(grid_size.0.max(1))
            > u128::from(area.width)
                * u128::from(output_size.0.max(1) as u32)
                * u128::from(grid_size.1.max(1));

        if is_tall {
            Self::TopBottom
        } else {
            Self::LeftRight
        }
    }

    /// Divides a cell rectangle evenly and optionally shares the border cell.
    pub(crate) fn divide(self, area: Rect, share_border: bool) -> (Rect, Rect) {
        let share_border = share_border
            && match self {
                Self::LeftRight => area.width >= 5 && area.height >= 3,
                Self::TopBottom => area.height >= 5 && area.width >= 3,
            };

        match self {
            Self::LeftRight => {
                let first_width = area.width / 2 + u16::from(share_border && area.width % 2 != 0);
                let shared_cell = u16::from(share_border);
                let second_width = area.width - first_width + shared_cell;
                let second_x = area
                    .x
                    .saturating_add(first_width.saturating_sub(shared_cell));
                (
                    Rect::new(area.x, area.y, first_width, area.height),
                    Rect::new(second_x, area.y, second_width, area.height),
                )
            }
            Self::TopBottom => {
                let first_height =
                    area.height / 2 + u16::from(share_border && area.height % 2 != 0);
                let shared_cell = u16::from(share_border);
                let second_height = area.height - first_height + shared_cell;
                let second_y = area
                    .y
                    .saturating_add(first_height.saturating_sub(shared_cell));
                (
                    Rect::new(area.x, area.y, area.width, first_height),
                    Rect::new(area.x, second_y, area.width, second_height),
                )
            }
        }
    }
}

/// Stores the recursive arrangement of panes.
pub(crate) struct PaneLayout {
    root: Option<Node>,
}

/// A leaf identifies a pane and each branch splits its area into two parts.
enum Node {
    Pane(PaneId),
    Split {
        axis: SplitAxis,
        first: Box<Node>,
        second: Box<Node>,
    },
}

impl PaneLayout {
    /// Creates a layout containing one pane.
    pub(crate) fn new(pane: PaneId) -> Self {
        Self {
            root: Some(Node::Pane(pane)),
        }
    }

    /// Splits the selected pane along the requested axis.
    pub(crate) fn split(&mut self, pane: PaneId, new_pane: PaneId, axis: SplitAxis) -> bool {
        self.root
            .as_mut()
            .is_some_and(|root| Self::split_node(root, pane, new_pane, axis))
    }

    /// Removes a pane and collapses any split that no longer has two children.
    pub(crate) fn remove(&mut self, pane: PaneId) -> bool {
        let Some(root) = self.root.take() else {
            return false;
        };
        let (root, removed) = Self::remove_node(root, pane);
        self.root = root;
        removed
    }

    /// Returns each pane's rectangle, optionally sharing border cells at splits.
    pub(crate) fn arrange(&self, area: Rect, share_borders: bool) -> Vec<(PaneId, Rect)> {
        let mut panes = Vec::new();
        if let Some(root) = &self.root {
            Self::arrange_node(root, area, share_borders, &mut panes);
        }
        panes
    }

    /// Replaces the matching leaf with a pair of leaves.
    fn split_node(node: &mut Node, pane: PaneId, new_pane: PaneId, axis: SplitAxis) -> bool {
        match node {
            Node::Pane(id) if *id == pane => {
                *node = Node::Split {
                    axis,
                    first: Box::new(Node::Pane(pane)),
                    second: Box::new(Node::Pane(new_pane)),
                };
                true
            }
            Node::Pane(_) => false,
            Node::Split { first, second, .. } => {
                Self::split_node(first, pane, new_pane, axis)
                    || Self::split_node(second, pane, new_pane, axis)
            }
        }
    }

    /// Removes a pane leaf and returns the simplified subtree.
    fn remove_node(node: Node, pane: PaneId) -> (Option<Node>, bool) {
        match node {
            Node::Pane(id) if id == pane => (None, true),
            Node::Pane(id) => (Some(Node::Pane(id)), false),
            Node::Split {
                axis,
                first,
                second,
            } => {
                let (first, removed) = Self::remove_node(*first, pane);
                if removed {
                    return match first {
                        Some(first) => (
                            Some(Node::Split {
                                axis,
                                first: Box::new(first),
                                second,
                            }),
                            true,
                        ),
                        None => (Some(*second), true),
                    };
                }

                let first = first.expect("unmatched pane leaves the first subtree intact");
                let (second, removed) = Self::remove_node(*second, pane);
                if removed {
                    return match second {
                        Some(second) => (
                            Some(Node::Split {
                                axis,
                                first: Box::new(first),
                                second: Box::new(second),
                            }),
                            true,
                        ),
                        None => (Some(first), true),
                    };
                }

                let second = second.expect("unmatched pane leaves the second subtree intact");
                (
                    Some(Node::Split {
                        axis,
                        first: Box::new(first),
                        second: Box::new(second),
                    }),
                    false,
                )
            }
        }
    }

    /// Recursively assigns a rectangle to every pane leaf.
    fn arrange_node(node: &Node, area: Rect, share_borders: bool, panes: &mut Vec<(PaneId, Rect)>) {
        match node {
            Node::Pane(id) => panes.push((*id, area)),
            Node::Split {
                axis,
                first,
                second,
            } => {
                let (first_area, second_area) = axis.divide(area, share_borders);
                Self::arrange_node(first, first_area, share_borders, panes);
                Self::arrange_node(second, second_area, share_borders, panes);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::layout::Rect;

    use super::{super::PaneId, PaneLayout, SplitAxis};

    #[test]
    fn single_pane_uses_the_full_area() {
        let area = Rect::new(4, 2, 81, 24);
        let layout = PaneLayout::new(PaneId(0));

        assert_eq!(layout.arrange(area, false), vec![(PaneId(0), area)]);
    }

    #[test]
    fn split_partitions_odd_width_without_gaps_or_overlap() {
        let area = Rect::new(4, 2, 81, 24);
        let mut layout = PaneLayout::new(PaneId(0));

        assert!(layout.split(PaneId(0), PaneId(1), SplitAxis::LeftRight));
        assert_eq!(
            layout.arrange(area, false),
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

        assert!(layout.split(PaneId(0), PaneId(1), SplitAxis::LeftRight));
        assert!(layout.split(PaneId(1), PaneId(2), SplitAxis::LeftRight));
        assert_eq!(
            layout.arrange(area, false),
            vec![
                (PaneId(0), Rect::new(0, 0, 40, 24)),
                (PaneId(1), Rect::new(40, 0, 20, 24)),
                (PaneId(2), Rect::new(60, 0, 20, 24)),
            ]
        );
    }

    #[test]
    fn removing_either_pane_expands_the_other_to_fill_the_area() {
        let area = Rect::new(0, 0, 80, 24);

        for (removed, remaining) in [(PaneId(0), PaneId(1)), (PaneId(1), PaneId(0))] {
            let mut layout = PaneLayout::new(PaneId(0));
            assert!(layout.split(PaneId(0), PaneId(1), SplitAxis::LeftRight));

            assert!(layout.remove(removed));
            assert_eq!(layout.arrange(area, false), vec![(remaining, area)]);
        }
    }

    #[test]
    fn removing_nested_pane_collapses_only_its_split() {
        let area = Rect::new(0, 0, 80, 24);
        let mut layout = PaneLayout::new(PaneId(0));
        assert!(layout.split(PaneId(0), PaneId(1), SplitAxis::LeftRight));
        assert!(layout.split(PaneId(1), PaneId(2), SplitAxis::LeftRight));

        assert!(layout.remove(PaneId(1)));
        assert_eq!(
            layout.arrange(area, false),
            vec![
                (PaneId(0), Rect::new(0, 0, 40, 24)),
                (PaneId(2), Rect::new(40, 0, 40, 24)),
            ]
        );
    }

    #[test]
    fn removing_the_last_pane_leaves_an_empty_layout() {
        let area = Rect::new(0, 0, 80, 24);
        let mut layout = PaneLayout::new(PaneId(0));

        assert!(layout.remove(PaneId(0)));
        assert!(layout.arrange(area, false).is_empty());
    }
}
