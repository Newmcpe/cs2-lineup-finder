use std::collections::HashSet;

use bevy::math::Vec3;

use crate::map::{ContactKind, MapGeometry};

const LEAF_SIZE: usize = 8;
const WALKABLE_Z: f32 = 0.7;
const COLLISION_EPSILON: f32 = 0.000_1;

#[derive(Debug, Clone, Copy)]
struct Bounds {
    min: Vec3,
    max: Vec3,
}

impl Bounds {
    fn merged(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    fn overlaps(self, other: Self) -> bool {
        self.min.cmple(other.max).all() && self.max.cmpge(other.min).all()
    }

    fn around_move(start: Vec3, end: Vec3, half_size: Vec3) -> Self {
        Self {
            min: start.min(end) - half_size,
            max: start.max(end) + half_size,
        }
    }
}

#[derive(Debug)]
struct Triangle {
    vertices: [Vec3; 3],
    normal: Vec3,
    bounds: Bounds,
    layers: u8,
    contact: ContactKind,
}

impl Triangle {
    fn new(vertices: [Vec3; 3], layers: u8, contact: ContactKind) -> Option<Self> {
        let [a, b, c] = vertices;
        if !a.is_finite() || !b.is_finite() || !c.is_finite() {
            return None;
        }
        let normal = (b - a).cross(c - a).try_normalize()?;
        Some(Self {
            vertices,
            normal,
            bounds: Bounds {
                min: a.min(b).min(c),
                max: a.max(b).max(c),
            },
            layers,
            contact,
        })
    }

    fn axes(&self) -> impl Iterator<Item = Vec3> {
        let [a, b, c] = self.vertices;
        let cardinal = [Vec3::X, Vec3::Y, Vec3::Z];
        [self.normal]
            .into_iter()
            .chain(cardinal)
            .chain([b - a, c - b, a - c].into_iter().flat_map(move |edge| {
                cardinal
                    .into_iter()
                    .filter_map(move |axis| edge.cross(axis).try_normalize())
            }))
    }

    fn ground_z(&self, point: Vec3) -> Option<f32> {
        if self.normal.z < WALKABLE_Z {
            return None;
        }
        let [a, b, c] = self.vertices;
        let ab = b - a;
        let ac = c - a;
        let ap = point - a;
        let determinant = ab.x * ac.y - ab.y * ac.x;
        let u = (ap.x * ac.y - ap.y * ac.x) / determinant;
        let v = (ab.x * ap.y - ab.y * ap.x) / determinant;
        (u >= -COLLISION_EPSILON && v >= -COLLISION_EPSILON && u + v <= 1.0 + COLLISION_EPSILON)
            .then_some(a.z + u * ab.z + v * ac.z)
    }

    fn sweep(&self, sweep: &Sweep, max_fraction: f32) -> Option<SweepHit> {
        if !self.bounds.overlaps(sweep.bounds) {
            return None;
        }
        let [a, b, c] = self.vertices;
        let from_a = sweep.start - a;
        let b = b - a;
        let c = c - a;
        let mut enter = f32::NEG_INFINITY;
        let mut exit = max_fraction;
        let mut normal = Vec3::ZERO;

        // A translating box and a triangle can meet across a face or an edge pair.
        // The intersection interval is the overlap of their projections on all such axes.
        for axis in self.axes() {
            let radius = sweep.half_size.dot(axis.abs());
            let projection_b = b.dot(axis);
            let projection_c = c.dot(axis);
            let low = projection_b.min(projection_c).min(0.0) - radius;
            let high = projection_b.max(projection_c).max(0.0) + radius;
            let origin = from_a.dot(axis);
            let speed = sweep.delta.dot(axis);
            if speed.abs() <= COLLISION_EPSILON {
                if origin < low || origin > high {
                    return None;
                }
                continue;
            }
            let first = (low - origin) / speed;
            let last = (high - origin) / speed;
            let axis_enter = first.min(last);
            if axis_enter > enter {
                enter = axis_enter;
                normal = if speed > 0.0 { -axis } else { axis };
            }
            exit = exit.min(first.max(last));
            if enter > exit || exit < 0.0 {
                return None;
            }
        }

        // An initial contact behind the moving box must not turn into a second impact.
        (enter >= -COLLISION_EPSILON && normal != Vec3::ZERO).then_some(SweepHit {
            fraction: enter.max(0.0),
            normal,
            contact: self.contact,
        })
    }

    fn intersects(&self, center: Vec3, half_size: Vec3, bounds: Bounds) -> bool {
        if !self.bounds.overlaps(bounds) {
            return false;
        }
        let [a, b, c] = self.vertices;
        self.axes().all(|axis| {
            let range = half_size.dot(axis.abs()) - COLLISION_EPSILON;
            let origin = (center - a).dot(axis);
            let b = (b - a).dot(axis);
            let c = (c - a).dot(axis);
            b.min(c).min(0.0) < origin + range && b.max(c).max(0.0) > origin - range
        })
    }
}

#[derive(Debug)]
struct Node {
    bounds: Bounds,
    next: usize,
    first: usize,
    count: u8,
    layers: u8,
}

impl Node {
    fn build(nodes: &mut Vec<Node>, triangles: &mut [Triangle], first: usize) {
        let Some((bounds, layers)) = triangles
            .iter()
            .map(|triangle| (triangle.bounds, triangle.layers))
            .reduce(|(left, left_layers), (right, right_layers)| {
                (left.merged(right), left_layers | right_layers)
            })
        else {
            return;
        };
        let index = nodes.len();
        let leaf = triangles.len() <= LEAF_SIZE;
        let count = if leaf { triangles.len() as u8 } else { 0 };
        nodes.push(Self {
            bounds,
            next: 0,
            first,
            count,
            layers,
        });

        if !leaf {
            let diagonal = bounds.max - bounds.min;
            let axis = if diagonal.x >= diagonal.y && diagonal.x >= diagonal.z {
                0
            } else {
                usize::from(diagonal.z > diagonal.y) + 1
            };
            let middle = triangles.len() / 2;
            triangles.select_nth_unstable_by(middle, |a, b| {
                let a = a.bounds.min[axis] + a.bounds.max[axis];
                let b = b.bounds.min[axis] + b.bounds.max[axis];
                a.total_cmp(&b)
            });
            let (left, right) = triangles.split_at_mut(middle);
            Self::build(nodes, left, first);
            Self::build(nodes, right, first + middle);
        }
        nodes[index].next = nodes.len();
    }
}

struct Sweep {
    start: Vec3,
    delta: Vec3,
    half_size: Vec3,
    bounds: Bounds,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum CollisionLayer {
    Grenade = 1,
    Player = 2,
    FireGround = 4,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct SweepHit {
    pub fraction: f32,
    pub normal: Vec3,
    pub contact: ContactKind,
}

/// Static grenade and player collision geometry in native CS2 coordinates.
#[derive(Debug)]
pub struct CollisionWorld {
    triangles: Vec<Triangle>,
    nodes: Vec<Node>,
    navigation: Vec<Triangle>,
}

impl CollisionWorld {
    pub fn new(map: &MapGeometry) -> Self {
        let grenade = CollisionLayer::Grenade as u8;
        let player = CollisionLayer::Player as u8;
        let fire_ground = CollisionLayer::FireGround as u8;
        let excluded = map.player_excluded.iter().copied().collect::<HashSet<_>>();
        let mut triangles =
            map.triangles
                .iter()
                .enumerate()
                .filter_map(|(index, triangle)| {
                    if matches!(triangle.contact, ContactKind::Sky) {
                        return None;
                    }
                    let mut layers = if excluded.contains(&index) {
                        grenade
                    } else {
                        grenade | player
                    };
                    if matches!(
                        triangle.contact,
                        ContactKind::Solid | ContactKind::Breakable { .. }
                    ) {
                        layers |= fire_ground;
                    }
                    Triangle::new(triangle.vertices, layers, triangle.contact)
                })
                .chain(map.player_clip.iter().filter_map(|triangle| {
                    Triangle::new(triangle.vertices, player, triangle.contact)
                }))
                .collect::<Vec<_>>();
        let mut nodes =
            Vec::with_capacity(triangles.len().div_ceil(LEAF_SIZE).next_power_of_two() * 2);
        Node::build(&mut nodes, &mut triangles, 0);
        let navigation = map
            .navigation
            .iter()
            .filter_map(|&vertices| {
                let [a, b, c] = vertices;
                let vertices = if (b - a).cross(c - a).z >= 0.0 {
                    vertices
                } else {
                    [a, c, b]
                };
                Triangle::new(vertices, player, ContactKind::Solid)
            })
            .collect();
        Self {
            triangles,
            nodes,
            navigation,
        }
    }

    fn visit(
        &self,
        bounds: Bounds,
        layer: CollisionLayer,
        mut visit: impl FnMut(&Triangle) -> bool,
    ) -> bool {
        let layer = layer as u8;
        let mut index = 0;
        // Nodes are in depth-first order so each missed subtree skips to its sibling.
        while let Some(node) = self.nodes.get(index) {
            if node.layers & layer == 0 || !node.bounds.overlaps(bounds) {
                index = node.next;
            } else if node.count == 0 {
                index += 1;
            } else {
                let first = node.first;
                let end = first + usize::from(node.count);
                if self.triangles[first..end]
                    .iter()
                    .any(|triangle| triangle.layers & layer != 0 && visit(triangle))
                {
                    return true;
                }
                index = node.next;
            }
        }
        false
    }

    pub(super) fn sweep(
        &self,
        start: Vec3,
        end: Vec3,
        half_size: Vec3,
        layer: CollisionLayer,
    ) -> Option<SweepHit> {
        self.sweep_matching(start, end, half_size, layer, |_| true)
    }

    pub(super) fn sweep_matching(
        &self,
        start: Vec3,
        end: Vec3,
        half_size: Vec3,
        layer: CollisionLayer,
        matches: impl Fn(ContactKind) -> bool,
    ) -> Option<SweepHit> {
        let sweep = Sweep {
            start,
            delta: end - start,
            half_size,
            bounds: Bounds::around_move(start, end, half_size),
        };
        let mut closest: Option<SweepHit> = None;
        self.visit(sweep.bounds, layer, |triangle| {
            if !matches(triangle.contact) {
                return false;
            }
            let max = closest.map_or(1.0, |hit| hit.fraction);
            if let Some(hit) = triangle.sweep(&sweep, max)
                && closest.is_none_or(|old| {
                    hit.fraction < old.fraction
                        || hit.normal.dot(sweep.delta) < old.normal.dot(sweep.delta)
                })
            {
                closest = Some(hit);
            }
            false
        });
        closest
    }

    pub(super) fn may_contact_arc(
        &self,
        start: Vec3,
        end: Vec3,
        apex_z: f32,
        half_size: Vec3,
    ) -> bool {
        let mut bounds = Bounds::around_move(start, end, half_size);
        bounds.max.z = bounds.max.z.max(apex_z + half_size.z);
        self.visit(bounds, CollisionLayer::Grenade, |triangle| {
            triangle.bounds.overlaps(bounds)
        })
    }

    pub(super) fn intersects(&self, center: Vec3, half_size: Vec3, layer: CollisionLayer) -> bool {
        let bounds = Bounds::around_move(center, center, half_size);
        self.visit(bounds, layer, |triangle| {
            triangle.intersects(center, half_size, bounds)
        })
    }

    pub(crate) fn ground_below(&self, point: Vec3, depth: f32) -> Option<Vec3> {
        let bottom = point.z - depth;
        let bounds = Bounds::around_move(point, point.with_z(bottom), Vec3::ZERO);
        let mut top: Option<f32> = None;
        self.visit(bounds, CollisionLayer::Player, |triangle| {
            if !triangle.bounds.overlaps(bounds) {
                return false;
            }
            if let Some(z) = triangle.ground_z(point)
                && z >= bottom
                && z <= point.z
                && top.is_none_or(|old| z > old)
            {
                top = Some(z);
            }
            false
        });
        top.map(|height| point.with_z(height))
    }

    pub(crate) fn visit_ground(
        &self,
        center: Vec3,
        extent: Vec3,
        step: f32,
        mut visit: impl FnMut(Vec3),
    ) {
        let bounds = Bounds::around_move(center, center, extent);
        let mut collect = |triangle: &Triangle| {
            if triangle.normal.z < WALKABLE_Z || !triangle.bounds.overlaps(bounds) {
                return false;
            }
            let min = (triangle.bounds.min.max(bounds.min) - center) / step;
            let max = (triangle.bounds.max.min(bounds.max) - center) / step;
            let x_range = min.x.ceil() as i32..=max.x.floor() as i32;
            let y_range = min.y.ceil() as i32..=max.y.floor() as i32;
            let [a, b, c] = triangle.vertices;
            let centroid = (a + b + c) / 3.0;
            if (Bounds {
                min: centroid,
                max: centroid,
            })
            .overlaps(bounds)
            {
                visit(centroid);
            }
            for x in x_range {
                for y in y_range.clone() {
                    let point = center + Vec3::new(x as f32 * step, y as f32 * step, 0.0);
                    if let Some(z) = triangle.ground_z(point)
                        && z >= bounds.min.z
                        && z <= bounds.max.z
                    {
                        visit(point.with_z(z));
                    }
                }
            }
            false
        };
        if self.navigation.is_empty() {
            self.visit(bounds, CollisionLayer::Player, collect);
        } else {
            for triangle in &self.navigation {
                collect(triangle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_sweep_hits_a_thin_wall_at_the_box_edge() {
        let wall = Triangle::new(
            [
                Vec3::new(0.0, -20.0, -20.0),
                Vec3::new(0.0, 20.0, -20.0),
                Vec3::new(0.0, 0.0, 20.0),
            ],
            CollisionLayer::Grenade as u8,
            ContactKind::Solid,
        )
        .expect("the wall forms a nondegenerate triangle");
        let start = Vec3::X * 9.0;
        let end = -Vec3::X * 7.0;
        let half_size = Vec3::splat(2.0);
        let sweep = Sweep {
            start,
            delta: end - start,
            half_size,
            bounds: Bounds::around_move(start, end, half_size),
        };
        let hit = wall.sweep(&sweep, 1.0).expect("the sweep crosses the wall");
        assert_eq!(hit.fraction, 7.0 / 16.0);
        assert_eq!(hit.normal, Vec3::X);
    }

    #[test]
    fn nearly_passing_a_triangle_corner_does_not_hit_the_face_plane() {
        let ground = Triangle::new(
            [Vec3::ZERO, Vec3::X * 10.0, Vec3::Y * 10.0],
            CollisionLayer::Grenade as u8,
            ContactKind::Solid,
        )
        .expect("the ground forms a nondegenerate triangle");
        let start = Vec3::new(8.0, 8.0, 10.0);
        let end = start.with_z(-10.0);
        let half_size = Vec3::splat(2.0);
        let sweep = Sweep {
            start,
            delta: end - start,
            half_size,
            bounds: Bounds::around_move(start, end, half_size),
        };
        assert!(ground.sweep(&sweep, 1.0).is_none());
    }
}
