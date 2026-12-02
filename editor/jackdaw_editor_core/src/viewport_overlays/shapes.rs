//! Line drawings for the always-on entity markers, one per kind of entity,
//! each shaped like the thing it stands for.
//!
//! Every shape is authored in a small local space (about ±0.2 units) and
//! placed by a [`Pen`]: an origin, a rotation and a scale. Shapes that read
//! as an icon (sun, speaker, cloud) are drawn with the viewing camera's
//! rotation so they face it; shapes that carry a direction (camera, spot
//! lamp, spawn point) are drawn with the entity's own rotation, where
//! forward is `-Z` and up is `+Y`.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use bevy::prelude::*;

use super::EntityGizmoGroup;

/// Places local-space line work in the world.
pub(super) struct Pen<'a, 'w, 's> {
    gizmos: &'a mut Gizmos<'w, 's, EntityGizmoGroup>,
    origin: Vec3,
    rotation: Quat,
    scale: f32,
    color: Color,
}

impl<'a, 'w, 's> Pen<'a, 'w, 's> {
    pub(super) fn new(
        gizmos: &'a mut Gizmos<'w, 's, EntityGizmoGroup>,
        origin: Vec3,
        rotation: Quat,
        scale: f32,
        color: Color,
    ) -> Self {
        Self {
            gizmos,
            origin,
            rotation,
            scale,
            color,
        }
    }

    fn world(&self, local: Vec3) -> Vec3 {
        self.origin + self.rotation * (local * self.scale)
    }

    fn line(&mut self, a: Vec3, b: Vec3) {
        let (a, b) = (self.world(a), self.world(b));
        self.gizmos.line(a, b, self.color);
    }

    /// Consecutive points joined up, and back to the first when `closed`.
    fn path(&mut self, points: &[Vec3], closed: bool) {
        for pair in points.windows(2) {
            self.line(pair[0], pair[1]);
        }
        if closed && points.len() > 2 {
            self.line(points[points.len() - 1], points[0]);
        }
    }

    /// An arc around `center` in the plane spanned by `u` and `v`, from
    /// angle `from` to `to` in radians, measured from `u` toward `v`.
    fn arc(&mut self, center: Vec3, u: Vec3, v: Vec3, radius: f32, from: f32, to: f32) {
        let sweep = to - from;
        let segments = ((sweep.abs() / TAU) * 24.0).ceil().max(3.0) as usize;
        let at = |i: usize| {
            let angle = from + sweep * (i as f32 / segments as f32);
            center + (u * angle.cos() + v * angle.sin()) * radius
        };
        for i in 0..segments {
            self.line(at(i), at(i + 1));
        }
    }

    fn circle(&mut self, center: Vec3, u: Vec3, v: Vec3, radius: f32) {
        self.arc(center, u, v, radius, 0.0, TAU);
    }

    /// The twelve edges of an axis-aligned box.
    fn cuboid(&mut self, min: Vec3, max: Vec3) {
        let corner = |x: bool, y: bool, z: bool| {
            Vec3::new(
                if x { max.x } else { min.x },
                if y { max.y } else { min.y },
                if z { max.z } else { min.z },
            )
        };
        for (a, b) in [(false, false), (false, true), (true, false), (true, true)] {
            self.line(corner(false, a, b), corner(true, a, b));
            self.line(corner(a, false, b), corner(a, true, b));
            self.line(corner(a, b, false), corner(a, b, true));
        }
    }

    /// Short strokes pointing away from `center` in the XY plane.
    fn rays(&mut self, center: Vec3, inner: f32, outer: f32, angles: impl Iterator<Item = f32>) {
        for angle in angles {
            let dir = Vec3::new(angle.cos(), angle.sin(), 0.0);
            self.line(center + dir * inner, center + dir * outer);
        }
    }
}

/// A film camera: body, a lens hood widening forward, two reels on top and
/// a tick marking which way is up. Drawn with the entity's rotation.
pub(super) fn camera(pen: &mut Pen) {
    let (hx, hy, hz) = (0.09, 0.08, 0.14);
    pen.cuboid(Vec3::new(-hx, -hy, -hz), Vec3::new(hx, hy, hz));

    // Lens hood, from the front face out to a wider opening.
    let (near, far, reach) = (0.035, 0.08, 0.13);
    let ring = |half: f32, z: f32| {
        [
            Vec3::new(half, half, z),
            Vec3::new(-half, half, z),
            Vec3::new(-half, -half, z),
            Vec3::new(half, -half, z),
        ]
    };
    let inner = ring(near, -hz);
    let outer = ring(far, -hz - reach);
    pen.path(&inner, true);
    pen.path(&outer, true);
    for (a, b) in inner.into_iter().zip(outer) {
        pen.line(a, b);
    }

    // Film reels, side on.
    let reel = 0.07;
    for z in [-0.07, 0.07] {
        pen.circle(Vec3::new(0.0, hy + reel, z), Vec3::Z, Vec3::Y, reel);
    }

    // Up tick above the hood opening.
    let top = Vec3::new(0.0, far + 0.06, -hz - reach);
    pen.path(
        &[
            Vec3::new(-0.04, far + 0.01, -hz - reach),
            top,
            Vec3::new(0.04, far + 0.01, -hz - reach),
        ],
        true,
    );
}

/// A light bulb: glass, screw base and rays. Faces the viewer.
pub(super) fn bulb(pen: &mut Pen) {
    let center = Vec3::new(0.0, 0.04, 0.0);
    let radius = 0.11;
    // The glass, open at the bottom where the base meets it.
    pen.arc(center, Vec3::X, Vec3::Y, radius, -1.05, PI + 1.05);
    let neck = 0.055;
    let (top, bottom) = (-0.055, -0.14);
    pen.path(
        &[
            Vec3::new(-neck, top, 0.0),
            Vec3::new(-neck, bottom, 0.0),
            Vec3::new(neck, bottom, 0.0),
            Vec3::new(neck, top, 0.0),
        ],
        false,
    );
    pen.line(
        Vec3::new(-neck, -0.10, 0.0),
        Vec3::new(neck, -0.10, 0.0),
    );
    pen.rays(
        center,
        radius + 0.03,
        radius + 0.09,
        (0..5).map(|i| i as f32 * (PI / 4.0)),
    );
}

/// A stage lamp: a housing that opens toward where the light points.
/// Drawn with the entity's rotation.
pub(super) fn spot_lamp(pen: &mut Pen) {
    let (back, front) = (0.12, -0.10);
    let (small, large) = (0.045, 0.13);
    pen.circle(Vec3::new(0.0, 0.0, back), Vec3::X, Vec3::Y, small);
    pen.circle(Vec3::new(0.0, 0.0, front), Vec3::X, Vec3::Y, large);
    for i in 0..4 {
        let angle = i as f32 * FRAC_PI_2;
        let dir = Vec3::new(angle.cos(), angle.sin(), 0.0);
        pen.line(
            dir * small + Vec3::Z * back,
            dir * large + Vec3::Z * front,
        );
        // Light leaving the opening.
        pen.line(
            dir * (large * 0.6) + Vec3::Z * (front - 0.03),
            dir * (large * 0.9) + Vec3::Z * (front - 0.12),
        );
    }
}

/// A sun: a disc ringed with rays. Faces the viewer.
pub(super) fn sun(pen: &mut Pen) {
    pen.circle(Vec3::ZERO, Vec3::X, Vec3::Y, 0.09);
    pen.rays(
        Vec3::ZERO,
        0.13,
        0.20,
        (0..8).map(|i| i as f32 * (TAU / 8.0)),
    );
}

/// A loudspeaker with two sound waves. Faces the viewer.
pub(super) fn speaker(pen: &mut Pen) {
    // Magnet box, then the cone flaring to the right.
    pen.path(
        &[
            Vec3::new(-0.08, 0.05, 0.0),
            Vec3::new(-0.16, 0.05, 0.0),
            Vec3::new(-0.16, -0.05, 0.0),
            Vec3::new(-0.08, -0.05, 0.0),
        ],
        false,
    );
    pen.path(
        &[
            Vec3::new(-0.08, 0.05, 0.0),
            Vec3::new(0.01, 0.13, 0.0),
            Vec3::new(0.01, -0.13, 0.0),
            Vec3::new(-0.08, -0.05, 0.0),
        ],
        false,
    );
    let mouth = Vec3::new(0.01, 0.0, 0.0);
    for radius in [0.09, 0.16] {
        pen.arc(mouth, Vec3::X, Vec3::Y, radius, -0.75, 0.75);
    }
}

/// A cloud: three bumps over a flat base. Faces the viewer.
pub(super) fn cloud(pen: &mut Pen) {
    let base = -0.07;
    let (left, right) = (-0.12, 0.11);
    pen.line(Vec3::new(left, base, 0.0), Vec3::new(right, base, 0.0));
    // Left bump, ending on the base line.
    pen.arc(
        Vec3::new(left, base + 0.05, 0.0),
        Vec3::X,
        Vec3::Y,
        0.05,
        0.9,
        PI + FRAC_PI_2,
    );
    // Middle bump, the tallest.
    pen.arc(
        Vec3::new(-0.02, base + 0.09, 0.0),
        Vec3::X,
        Vec3::Y,
        0.085,
        0.35,
        PI - 0.25,
    );
    // Right bump, ending on the base line.
    pen.arc(
        Vec3::new(right, base + 0.06, 0.0),
        Vec3::X,
        Vec3::Y,
        0.06,
        -FRAC_PI_2,
        PI - 0.9,
    );
}

/// A mirror ball: outline, a glint, and an equator that stays level in the
/// world so it reads as a sphere rather than a ring. `level` is the
/// rotation that undoes the pen's own, for the equator.
pub(super) fn mirror_ball(pen: &mut Pen, level: Quat) {
    let radius = 0.12;
    pen.circle(Vec3::ZERO, Vec3::X, Vec3::Y, radius);
    pen.arc(Vec3::ZERO, Vec3::X, Vec3::Y, radius * 0.65, 1.9, 2.9);
    pen.circle(Vec3::ZERO, level * Vec3::X, level * Vec3::Z, radius);
}

/// A play button on a film frame. Faces the viewer.
pub(super) fn play(pen: &mut Pen) {
    let (hx, hy) = (0.15, 0.11);
    pen.path(
        &[
            Vec3::new(-hx, -hy, 0.0),
            Vec3::new(hx, -hy, 0.0),
            Vec3::new(hx, hy, 0.0),
            Vec3::new(-hx, hy, 0.0),
        ],
        true,
    );
    pen.path(
        &[
            Vec3::new(-0.04, 0.06, 0.0),
            Vec3::new(-0.04, -0.06, 0.0),
            Vec3::new(0.07, 0.0, 0.0),
        ],
        true,
    );
    // Sprocket holes along both edges.
    for x in [-0.10, 0.0, 0.10] {
        for y in [-hy, hy] {
            let inward = -y.signum() * 0.025;
            pen.line(Vec3::new(x, y, 0.0), Vec3::new(x, y + inward, 0.0));
        }
    }
}

/// Three crossed axes, the usual mark for an entity that is only a
/// transform. Drawn with the entity's rotation.
pub(super) fn axes(pen: &mut Pen) {
    let reach = 0.16;
    for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
        pen.line(-axis * reach, axis * reach);
    }
}

/// A map pin standing on the spawn position, with an arrow on the ground
/// for the way a player faces. Drawn with the entity's rotation.
#[cfg_attr(not(feature = "multiplayer"), expect(dead_code))]
pub(super) fn spawn_pin(pen: &mut Pen) {
    let head = Vec3::new(0.0, 0.26, 0.0);
    let radius = 0.09;
    // The head, and the two sides running down to the point.
    pen.arc(head, Vec3::X, Vec3::Y, radius, -0.5, PI + 0.5);
    let shoulder = Vec3::new((-0.5_f32).cos() * radius, 0.26 + (-0.5_f32).sin() * radius, 0.0);
    pen.line(shoulder, Vec3::ZERO);
    pen.line(Vec3::new(-shoulder.x, shoulder.y, 0.0), Vec3::ZERO);
    pen.circle(head, Vec3::X, Vec3::Y, radius * 0.4);
    // The same outline turned a quarter, so it reads from the side too.
    pen.arc(head, Vec3::Z, Vec3::Y, radius, -0.5, PI + 0.5);
    pen.line(Vec3::new(0.0, shoulder.y, shoulder.x), Vec3::ZERO);
    pen.line(Vec3::new(0.0, shoulder.y, -shoulder.x), Vec3::ZERO);

    // Facing arrow on the ground.
    let tip = Vec3::new(0.0, 0.0, -0.26);
    pen.line(Vec3::ZERO, tip);
    pen.line(tip, tip + Vec3::new(0.05, 0.0, 0.07));
    pen.line(tip, tip + Vec3::new(-0.05, 0.0, 0.07));
}
