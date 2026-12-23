//! Camera quad placement, ported from `computeTransformMatrix`/`getQuadNdc`.
//! Matrices are column-major 3x3 in GL-style y-up NDC.

use crate::scene::{FitMode, Transform};

pub type Mat3 = [f32; 9];

fn multiply(a: &Mat3, b: &Mat3) -> Mat3 {
    let mut r = [0.0; 9];
    for col in 0..3 {
        for row in 0..3 {
            r[col * 3 + row] =
                a[row] * b[col * 3] + a[3 + row] * b[col * 3 + 1] + a[6 + row] * b[col * 3 + 2];
        }
    }
    r
}

/// `src_size` is the video size (16:9 assumed before the first frame).
pub fn matrix(t: &Transform, src_size: Option<(u32, u32)>, canvas: (u32, u32), inset: f32) -> Mat3 {
    let canvas_aspect = canvas.0 as f32 / (canvas.1.max(1)) as f32;
    let src_aspect = match src_size {
        Some((w, h)) if w > 0 && h > 0 => w as f32 / h as f32,
        _ => 16.0 / 9.0,
    };
    let (sin, cos) = t.rotation.to_radians().sin_cos();
    let user_sx = t.scale_x * if t.flip_h { -1.0 } else { 1.0 };
    let user_sy = t.scale_y * if t.flip_v { -1.0 } else { 1.0 };

    // Rotate in pixel-proportional space so 90° keeps the source aspect.
    let aabb_w = cos.abs() * src_aspect + sin.abs();
    let aabb_h = sin.abs() * src_aspect + cos.abs();
    let (fit_x, fit_y) = match t.fit_mode {
        FitMode::Cover => {
            let fit = (canvas_aspect / aabb_w).max(1.0 / aabb_h) * inset;
            (fit, fit)
        }
        FitMode::Stretch => (canvas_aspect / aabb_w * inset, inset / aabb_h),
        FitMode::Contain => {
            let fit = (canvas_aspect / aabb_w).min(1.0 / aabb_h) * inset;
            (fit, fit)
        }
    };

    let to_pixel = [src_aspect, 0., 0., 0., 1., 0., 0., 0., 1.];
    let user = [user_sx, 0., 0., 0., user_sy, 0., 0., 0., 1.];
    let rotation = [cos, sin, 0., -sin, cos, 0., 0., 0., 1.];
    let fit = [fit_x, 0., 0., 0., fit_y, 0., 0., 0., 1.];
    let to_ndc = [1.0 / canvas_aspect, 0., 0., 0., 1., 0., 0., 0., 1.];
    let translation = [1., 0., 0., 0., 1., 0., t.offset_x, t.offset_y, 1.];

    multiply(
        &translation,
        &multiply(
            &to_ndc,
            &multiply(&fit, &multiply(&rotation, &multiply(&user, &to_pixel))),
        ),
    )
}

/// NDC corners of the quad: (-1,-1), (1,-1), (1,1), (-1,1) mapped by `m`.
pub fn quad(m: &Mat3) -> [[f32; 2]; 4] {
    [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]]
        .map(|[x, y]| [m[0] * x + m[3] * y + m[6], m[1] * x + m[4] * y + m[7]])
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: Option<(u32, u32)> = Some((1920, 1080));
    const CANVAS: (u32, u32) = (3840, 2160);

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    fn extent(q: [[f32; 2]; 4]) -> (f32, f32) {
        let xs = q.map(|p| p[0]);
        let ys = q.map(|p| p[1]);
        let span = |v: [f32; 4]| {
            v.iter().fold(f32::MIN, |a, &b| a.max(b)) - v.iter().fold(f32::MAX, |a, &b| a.min(b))
        };
        (span(xs), span(ys))
    }

    #[test]
    fn contain_fills_matching_canvas() {
        let q = quad(&matrix(&Transform::default(), HD, CANVAS, 1.0));
        let want = [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]];
        for (p, w) in q.iter().zip(want) {
            assert!(close(p[0], w[0]) && close(p[1], w[1]), "{q:?}");
        }
    }

    #[test]
    fn rotated_quad_keeps_source_aspect() {
        let t = Transform {
            rotation: 90.0,
            ..Default::default()
        };
        let (w, h) = extent(quad(&matrix(&t, HD, CANVAS, 1.0)));
        assert!(close(h, 2.0), "{h}");
        assert!(close(w, 2.0 * (9.0f32 / 16.0).powi(2)), "{w}");
    }

    #[test]
    fn offset_translates_in_ndc() {
        let t = Transform {
            offset_x: 0.5,
            ..Default::default()
        };
        let q = quad(&matrix(&t, HD, CANVAS, 1.0));
        assert!(close(q[0][0], -0.5) && close(q[1][0], 1.5), "{q:?}");
    }
}
