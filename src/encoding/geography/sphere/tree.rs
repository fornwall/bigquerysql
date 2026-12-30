//! Finds edges by where they are.

use super::crossing::crossing_sign;
use super::distance::{ChordAngle, update_edge_pair_min_distance, update_min_distance};
use super::{Edge, Point, count_step};

/// A box in space with sides along the axes.
#[derive(Debug, Clone, Copy)]
pub struct Bounds {
    low: [f64; 3],
    high: [f64; 3],
}

impl Bounds {
    /// The box of nothing, which is apart from all others.
    pub const EMPTY: Bounds = Bounds {
        low: [f64::INFINITY; 3],
        high: [f64::NEG_INFINITY; 3],
    };

    /// A box around the whole sphere.
    pub const SPHERE: Bounds = Bounds {
        low: [-1.1; 3],
        high: [1.1; 3],
    };

    /// A box around an edge.
    pub fn of_edge([a, b]: Edge) -> Bounds {
        // The arc is at most this far from the chord, and the chord is in the box of its ends.
        let half_chord2 = 0.25 * (a - b).norm2();
        let bulge = 1.0 - (1.0 - half_chord2).max(0.0).sqrt() + 1e-15;
        Bounds::of_points(a, b).expanded(bulge)
    }

    fn of_points(a: Point, b: Point) -> Bounds {
        let mut bounds = Bounds::EMPTY;
        bounds.add(&Bounds {
            low: a.0,
            high: a.0,
        });
        bounds.add(&Bounds {
            low: b.0,
            high: b.0,
        });
        bounds
    }

    /// The box with all of its sides moved out by `margin`.
    #[must_use]
    pub fn expanded(self, margin: f64) -> Bounds {
        Bounds {
            low: self.low.map(|side| side - margin),
            high: self.high.map(|side| side + margin),
        }
    }

    /// Makes the box large enough for another one.
    pub fn add(&mut self, other: &Bounds) {
        for axis in 0..3 {
            self.low[axis] = self.low[axis].min(other.low[axis]);
            self.high[axis] = self.high[axis].max(other.high[axis]);
        }
    }

    /// Whether two boxes have a point in common.
    #[inline]
    pub fn intersects(&self, other: &Bounds) -> bool {
        (0..3).all(|axis| self.low[axis] <= other.high[axis] && other.low[axis] <= self.high[axis])
    }

    /// The square of the distance between two boxes.
    fn distance2(&self, other: &Bounds) -> f64 {
        (0..3)
            .map(|axis| {
                let gap = (self.low[axis] - other.high[axis])
                    .max(other.low[axis] - self.high[axis])
                    .max(0.0);
                gap * gap
            })
            .sum()
    }

    /// The square of the largest distance between points of two boxes.
    fn farthest2(&self, other: &Bounds) -> f64 {
        (0..3)
            .map(|axis| {
                let span =
                    (self.high[axis] - other.low[axis]).max(other.high[axis] - self.low[axis]);
                span * span
            })
            .sum()
    }
}

/// The arc between two points, which tells quickly from most boxes that it is not in them.
struct Arc {
    /// At a right angle to all of the arc.
    across: Point,
    /// The direction of its middle, and how far all of it lies that way.
    along: Point,
    least: f64,
}

impl Arc {
    /// Coordinates and products of points are off by less.
    const MARGIN: f64 = 1e-14;

    fn new([a, b]: Edge) -> Arc {
        let along = a + b;
        Arc {
            across: a.cross(b),
            along,
            least: along.dot(a).min(along.dot(b)) - Arc::MARGIN,
        }
    }

    #[inline]
    fn may_meet(&self, bounds: &Bounds) -> bool {
        // The products of a direction with the points of the box go from `middle` - `reach` to
        // `middle` + `reach`, both doubled.
        let range = |direction: Point| {
            let (mut middle, mut reach) = (0.0, 0.0);
            for axis in 0..3 {
                let part = direction.0[axis];
                middle += part * (bounds.high[axis] + bounds.low[axis]);
                reach += part.abs() * (bounds.high[axis] - bounds.low[axis]);
            }
            (middle, reach)
        };
        let (middle, reach) = range(self.across);
        if middle.abs() > reach + 2.0 * Arc::MARGIN {
            return false;
        }
        let (middle, reach) = range(self.along);
        middle + reach >= 2.0 * self.least
    }
}

/// How many edges a leaf of the tree holds.
const LEAF: usize = 8;

/// A tree of boxes around edges.
#[derive(Debug, Clone, Default)]
pub struct Tree {
    nodes: Vec<Node>,
    /// The edges' numbers, those of one node next to each other, with their boxes.
    items: Vec<(u32, Bounds)>,
}

#[derive(Debug, Clone)]
struct Node {
    bounds: Bounds,
    /// The items below the node.
    start: u32,
    end: u32,
    /// The second child; the first one follows the node. Zero in a leaf.
    second: u32,
}

impl Tree {
    /// Holds the edges, numbered in their order.
    pub fn new(edges: impl Iterator<Item = Edge>) -> Tree {
        Tree::of_boxes(edges.map(Bounds::of_edge))
    }

    /// Holds boxes, numbered in their order.
    pub fn of_boxes(boxes: impl Iterator<Item = Bounds>) -> Tree {
        let mut tree = Tree {
            nodes: Vec::new(),
            items: (0..).zip(boxes).collect(),
        };
        if !tree.items.is_empty() {
            tree.add_node(0, tree.items.len());
        }
        tree
    }

    /// A box around everything in the tree.
    pub fn bounds(&self) -> Bounds {
        self.nodes.first().map_or(Bounds::EMPTY, |root| root.bounds)
    }

    // The depth is the logarithm of the number of edges.
    fn add_node(&mut self, start: usize, end: usize) {
        let mut bounds = Bounds::EMPTY;
        for (_, item) in &self.items[start..end] {
            bounds.add(item);
        }
        let node = self.nodes.len();
        self.nodes.push(Node {
            bounds,
            start: start as u32,
            end: end as u32,
            second: 0,
        });
        if end - start <= LEAF {
            return;
        }
        let axis = (0..3)
            .max_by(|&a, &b| {
                let length = |axis: usize| bounds.high[axis] - bounds.low[axis];
                length(a).total_cmp(&length(b))
            })
            .unwrap_or(0);
        let middle = usize::midpoint(start, end);
        let center = |item: &(u32, Bounds)| item.1.low[axis] + item.1.high[axis];
        self.items[start..end]
            .select_nth_unstable_by(middle - start, |a, b| center(a).total_cmp(&center(b)));
        self.add_node(start, middle);
        self.nodes[node].second = self.nodes.len() as u32;
        self.add_node(middle, end);
    }

    /// Calls `visit` with the number of every edge whose box touches `bounds`, in no particular
    /// order.
    pub fn visit(&self, bounds: &Bounds, visit: &mut dyn FnMut(usize)) {
        self.visit_where(|item| item.intersects(bounds), visit);
    }

    /// Calls `visit` with the number of every edge that the arc between two points may meet, in no
    /// particular order.
    pub fn visit_along(&self, arc: Edge, visit: &mut dyn FnMut(usize)) {
        let arc = Arc::new(arc);
        self.visit_where(|item| arc.may_meet(item), visit);
    }

    fn visit_where(&self, is_near: impl Fn(&Bounds) -> bool, visit: &mut dyn FnMut(usize)) {
        if !self.nodes.first().is_some_and(|root| is_near(&root.bounds)) {
            return;
        }
        let mut pending = vec![0];
        while let Some(at) = pending.pop() {
            count_step();
            let node = &self.nodes[at];
            if at > 0 && !is_near(&node.bounds) {
                continue;
            }
            if node.second != 0 {
                pending.push(node.second as usize);
                pending.push(at + 1);
                continue;
            }
            for (number, item) in &self.items[node.start as usize..node.end as usize] {
                if is_near(item) {
                    visit(*number as usize);
                }
            }
        }
    }

    /// Lowers `least` to the distance from an edge to the nearest one in the tree, if that is
    /// less, and returns the number of that one. `edge_at` gives the edge with a number.
    pub fn nearest(
        &self,
        to: Edge,
        least: &mut ChordAngle,
        edge_at: &dyn Fn(usize) -> Edge,
    ) -> Option<usize> {
        let target = Bounds::of_edge(to);
        let mut found = None;
        self.visit_best_first(&|bounds| bounds.distance2(&target), &mut |number, near2| {
            if near2 > least.length2() {
                return false;
            }
            let Some(number) = number else { return true };
            let edge = edge_at(number);
            let lowered = if to[0] == to[1] {
                update_min_distance(to[0], edge, least)
            } else {
                update_edge_pair_min_distance(to, edge, least)
            };
            // The edge with the lowest number wins among equally near ones only where the
            // order of the visits happens to have it first; callers do not depend on it.
            if lowered {
                found = Some(number);
            }
            true
        });
        found
    }

    /// Visits the nodes and edges by a key that is lowest for the most promising ones. `visit` gets
    /// the number of an edge or `None` for a node, and the key, and says whether to go on there.
    fn visit_best_first(
        &self,
        key: &dyn Fn(&Bounds) -> f64,
        visit: &mut dyn FnMut(Option<usize>, f64) -> bool,
    ) {
        let mut pending = Vec::new();
        if let Some(root) = self.nodes.first() {
            pending.push((key(&root.bounds), 0));
        }
        while let Some((node_key, at)) = pending.pop() {
            count_step();
            if !visit(None, node_key) {
                continue;
            }
            let node = &self.nodes[at];
            if node.second != 0 {
                let mut children = [at + 1, node.second as usize]
                    .map(|child| (key(&self.nodes[child].bounds), child));
                if children[0].0 < children[1].0 {
                    children.swap(0, 1);
                }
                pending.extend(children);
                continue;
            }
            for (number, item) in &self.items[node.start as usize..node.end as usize] {
                visit(Some(*number as usize), key(item));
            }
        }
    }

    /// Visits the edges whose largest distance from `to` may exceed the square that `visit`
    /// returns, the most promising ones first.
    pub fn visit_farthest(&self, to: Edge, visit: &mut dyn FnMut(usize) -> f64) {
        let target = Bounds::of_edge(to);
        let mut limit = f64::NEG_INFINITY;
        self.visit_best_first(&|bounds| -bounds.farthest2(&target), &mut |number, key| {
            if -key < limit {
                return false;
            }
            if let Some(number) = number {
                limit = visit(number);
            }
            true
        });
    }
}

/// Calls `visit` with the numbers of every two edges, the lower one first, that cross or share a
/// vertex, and with whether they cross.
pub(super) fn visit_crossings(
    count: usize,
    edge_at: &dyn Fn(usize) -> Edge,
    visit: &mut dyn FnMut(usize, usize, bool),
) {
    let tree = Tree::new((0..count).map(edge_at));
    for a in 0..count {
        let edge = edge_at(a);
        tree.visit(&Bounds::of_edge(edge), &mut |b| {
            if b <= a {
                return;
            }
            match crossing_sign(edge, edge_at(b)) {
                1 => visit(a, b, true),
                0 => visit(a, b, false),
                _ => {}
            }
        });
    }
}
