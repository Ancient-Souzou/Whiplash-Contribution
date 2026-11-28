//! A small 3D vector and the game's heading convention.
//!
//! World axes: x east, y north, z up. A heading is in radians, counter-clockwise from north; its
//! forward vector is `(-sin h, cos h, 0)`.

use core::ops::{Add, Mul, Neg, Sub};

/// A position or direction in world space (metres).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ZERO: Vec3 = Vec3::new(0.0, 0.0, 0.0);
    pub const UP: Vec3 = Vec3::new(0.0, 0.0, 1.0);

    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    pub fn dot(self, o: Vec3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    pub fn length(self) -> f32 {
        libm::sqrtf(self.dot(self))
    }

    pub fn distance(self, o: Vec3) -> f32 {
        (self - o).length()
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }
}

impl Add for Vec3 {
    type Output = Vec3;
    fn add(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl Sub for Vec3 {
    type Output = Vec3;
    fn sub(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl Mul<f32> for Vec3 {
    type Output = Vec3;
    fn mul(self, k: f32) -> Vec3 {
        Vec3::new(self.x * k, self.y * k, self.z * k)
    }
}
impl Neg for Vec3 {
    type Output = Vec3;
    fn neg(self) -> Vec3 {
        Vec3::new(-self.x, -self.y, -self.z)
    }
}

/// Wraps an angle to `(-π, π]`.
pub fn wrap_angle(a: f32) -> f32 {
    use core::f32::consts::{PI, TAU};
    let mut a = libm::fmodf(a, TAU);
    if a <= -PI {
        a += TAU;
    } else if a > PI {
        a -= TAU;
    }
    a
}

/// The ground-plane forward vector of a heading.
pub fn forward(heading: f32) -> Vec3 {
    Vec3::new(-libm::sinf(heading), libm::cosf(heading), 0.0)
}

/// The heading of a forward vector (its z is ignored).
pub fn heading_of(forward: Vec3) -> f32 {
    wrap_angle(libm::atan2f(-forward.x, forward.y))
}

/// Rows right, forward, up of an upright entity facing `heading`.
pub fn basis(heading: f32) -> [Vec3; 3] {
    let (s, c) = (libm::sinf(heading), libm::cosf(heading));
    [Vec3::new(c, s, 0.0), Vec3::new(-s, c, 0.0), Vec3::UP]
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::f32::consts::{FRAC_PI_2, PI};

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn heading_round_trip() {
        for h in [0.0, 0.5, FRAC_PI_2, -2.0, PI] {
            assert!(close(wrap_angle(heading_of(forward(h)) - h), 0.0), "{h}");
        }
        // North is heading 0; west is +90°.
        assert!(close(heading_of(Vec3::new(0.0, 1.0, 0.0)), 0.0));
        assert!(close(heading_of(Vec3::new(-1.0, 0.0, 0.0)), FRAC_PI_2));
    }

    #[test]
    fn basis_is_orthonormal_and_matches_forward() {
        let [r, f, u] = basis(1.1);
        assert!(close(r.dot(f), 0.0) && close(r.dot(u), 0.0) && close(f.dot(u), 0.0));
        assert!(close(r.length(), 1.0) && close(f.length(), 1.0));
        assert!((f - forward(1.1)).length() < 1e-6);
    }

    #[test]
    fn vector_ops() {
        let a = Vec3::new(1.0, 2.0, 2.0);
        assert!(close(a.length(), 3.0));
        assert_eq!(a + a * 2.0 - a, a * 2.0);
        assert!(close(a.distance(Vec3::ZERO), 3.0));
        assert!(!Vec3::new(f32::NAN, 0.0, 0.0).is_finite());
        assert!(close(wrap_angle(3.0 * PI), PI));
    }
}
