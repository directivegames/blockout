//! The camera: where it is, which way it looks, perspective or flat.

use blockout_core::geom::Aabb;
use glam::camera::rh::proj::directx as proj;
use glam::camera::rh::view;
use glam::{Mat4, Vec2, Vec3, Vec4};

/// Near and far planes.
const NEAR: f32 = 0.05;
const FAR: f32 = 4000.0;

/// A camera. Yaw is clockwise from north seen from above (0 looks north,
/// -Z; a quarter turn looks east, +X). Pitch is up from level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub eye: Vec3,
    /// Radians, 0 = looking north (-Z), clockwise seen from above.
    pub yaw: f32,
    /// Radians, positive looks up.
    pub pitch: f32,
    /// Vertical field of view in radians (perspective only).
    pub fov_y: f32,
    /// Half the view's height in metres for a flat (orthographic) view.
    pub ortho: Option<f32>,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            eye: Vec3::new(0.0, 10.0, 15.0),
            yaw: 0.0,
            pitch: -0.5,
            fov_y: 60f32.to_radians(),
            ortho: None,
        }
    }
}

impl Camera {
    /// The level direction the camera faces, without pitch.
    pub fn flat_forward(&self) -> Vec3 {
        Vec3::new(self.yaw.sin(), 0.0, -self.yaw.cos())
    }

    /// The direction the camera looks.
    pub fn forward(&self) -> Vec3 {
        let (sp, cp) = self.pitch.sin_cos();
        Vec3::new(self.yaw.sin() * cp, sp, -self.yaw.cos() * cp)
    }

    /// Right of the view, level with the ground.
    pub fn right(&self) -> Vec3 {
        Vec3::new(self.yaw.cos(), 0.0, self.yaw.sin())
    }

    /// Screen-up direction in the world.
    pub fn up(&self) -> Vec3 {
        let f = self.forward();
        if f.y.abs() > 0.999 {
            // Straight down (or up): screen-up is the way the yaw faces.
            self.flat_forward() * -f.y.signum()
        } else {
            self.right().cross(f).normalize()
        }
    }

    pub fn view(&self) -> Mat4 {
        view::look_to_mat4(self.eye, self.forward(), self.up())
    }

    pub fn proj(&self, aspect: f32) -> Mat4 {
        let aspect = aspect.max(1e-3);
        match self.ortho {
            Some(h) => proj::orthographic(-h * aspect, h * aspect, -h, h, NEAR, FAR),
            None => proj::perspective(self.fov_y, aspect, NEAR, FAR),
        }
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.proj(aspect) * self.view()
    }

    /// The ray under a point of the view, in normalised device coordinates
    /// (-1 to 1, +y up): origin and unit direction.
    pub fn ray(&self, ndc: Vec2, aspect: f32) -> (Vec3, Vec3) {
        let inv = self.view_proj(aspect).inverse();
        let unproject = |z: f32| {
            let p = inv * Vec4::new(ndc.x, ndc.y, z, 1.0);
            p.truncate() / p.w
        };
        let near = unproject(0.0);
        let far = unproject(1.0);
        (near, (far - near).normalize())
    }

    /// Where a world point lands in the view, in normalised device
    /// coordinates, if it is in front of the camera.
    pub fn project(&self, p: Vec3, aspect: f32) -> Option<Vec2> {
        let c = self.view_proj(aspect) * p.extend(1.0);
        (c.w > 1e-5).then(|| Vec2::new(c.x / c.w, c.y / c.w))
    }

    /// A perspective camera at `yaw` and `pitch` (radians) that shows all of
    /// `bounds`.
    pub fn frame(bounds: &Aabb, yaw: f32, pitch: f32) -> Camera {
        let mut cam = Camera {
            yaw,
            pitch,
            ..Camera::default()
        };
        let radius = (bounds.size().length() / 2.0).max(1.0);
        let dist = radius / (cam.fov_y / 2.0).sin() * 1.05;
        cam.eye = bounds.center() - cam.forward() * dist;
        cam
    }

    /// Looking straight down, flat, north up, showing all of `bounds` in a
    /// square view.
    pub fn top(bounds: &Aabb) -> Camera {
        Self::top_fit(bounds, 1.0)
    }

    /// [`Camera::top`] for a view of the given width / height.
    pub fn top_fit(bounds: &Aabb, aspect: f32) -> Camera {
        let s = bounds.size();
        let half = (s.z / 2.0).max(s.x / 2.0 / aspect.max(1e-3)).max(1.0) * 1.08;
        let c = bounds.center();
        Camera {
            eye: Vec3::new(c.x, bounds.max.y + 50.0, c.z),
            yaw: 0.0,
            pitch: -std::f32::consts::FRAC_PI_2,
            fov_y: 60f32.to_radians(),
            ortho: Some(half),
        }
    }

    /// An angled overview from the south-west, looking north-east and down.
    pub fn iso(bounds: &Aabb) -> Camera {
        Self::frame(bounds, 45f32.to_radians(), -35f32.to_radians())
    }

    /// [`Camera::iso`] fitted tightly to a view of the given width / height.
    pub fn iso_fit(bounds: &Aabb, aspect: f32) -> Camera {
        let mut cam = Self::iso(bounds);
        fit(&mut cam, bounds, aspect);
        cam
    }
}

/// Moves a perspective camera along its view direction until the corners
/// of `bounds` just fill the view.
fn fit(cam: &mut Camera, bounds: &Aabb, aspect: f32) {
    let f = cam.forward();
    let r = cam.right();
    let u = cam.up();
    let tan_y = (cam.fov_y / 2.0).tan();
    let tan_x = tan_y * aspect;
    let c = bounds.center();
    let mut dist: f32 = 1.0;
    for i in 0..8u32 {
        let p = Vec3::new(
            if i & 1 == 0 {
                bounds.min.x
            } else {
                bounds.max.x
            },
            if i & 2 == 0 {
                bounds.min.y
            } else {
                bounds.max.y
            },
            if i & 4 == 0 {
                bounds.min.z
            } else {
                bounds.max.z
            },
        ) - c;
        let (x, y, z) = (p.dot(r), p.dot(u), p.dot(f));
        // Distance from the centre at which this corner sits on the edge.
        dist = dist.max(x.abs() / tan_x - z).max(y.abs() / tan_y - z);
    }
    cam.eye = c - f * dist * 1.06;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaw_turns_clockwise_from_north() {
        let mut c = Camera {
            pitch: 0.0,
            ..Camera::default()
        };
        assert!(c.forward().abs_diff_eq(Vec3::NEG_Z, 1e-5));
        c.yaw = std::f32::consts::FRAC_PI_2;
        assert!(c.forward().abs_diff_eq(Vec3::X, 1e-5));
    }

    #[test]
    fn the_top_view_has_north_up_and_east_right() {
        let b = Aabb::new(Vec3::splat(-5.0), Vec3::splat(5.0));
        let c = Camera::top(&b);
        let north = c.project(Vec3::new(0.0, 0.0, -4.0), 1.0).unwrap();
        let east = c.project(Vec3::new(4.0, 0.0, 0.0), 1.0).unwrap();
        assert!(north.y > 0.5, "{north}");
        assert!(east.x > 0.5, "{east}");
    }

    #[test]
    fn a_ray_through_the_centre_goes_where_the_camera_looks() {
        let c = Camera::default();
        let (_, dir) = c.ray(Vec2::ZERO, 1.5);
        assert!(dir.abs_diff_eq(c.forward(), 1e-4));
    }
}
