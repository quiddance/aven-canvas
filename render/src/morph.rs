//! Transient freehand-to-vector preview. Pair the outlines once per hold so
//! display frames only interpolate positions, even for long strokes.
use crate::drawing::kurbo::{Affine, BezPath, PathEl, Point as P, flatten};
use crate::{Camera, marks::Mark, recognition::Fit};
use canvas_engine::Point;

pub struct Morph {
    pairs: Vec<(P, P)>,
    pub progress: f64,
}

impl Morph {
    pub fn new(samples: &[Point], fit: &Fit, zoom: f64, width: f64) -> Self {
        let source: Vec<_> = samples.iter().map(|&[x, y]| P::new(x, y)).collect();
        let target = if matches!(fit.mark, Mark::Line) {
            vec![source[0], *source.last().unwrap()]
        } else {
            contour(&source, fit, zoom, width)
        };
        Self {
            pairs: match_paths(&source, &target),
            progress: 0.,
        }
    }

    pub fn path(&self, camera: Camera) -> BezPath {
        let mut path = BezPath::new();
        for (i, &(a, b)) in self.pairs.iter().enumerate() {
            let p = a.lerp(b, self.progress);
            let [x, y] = camera.screen([p.x, p.y]);
            if i == 0 {
                path.move_to((x, y));
            } else {
                path.line_to((x, y));
            }
        }
        path
    }
}

fn contour(source: &[P], fit: &Fit, zoom: f64, width: f64) -> Vec<P> {
    // The committed stroke is entirely inside the shape. Aim for its centerline.
    let b = fit.bounds;
    let inset = (width * 0.5).min(0.49 * b.width().min(b.height()));
    let outline = fit.mark.outline(b.inflate(-inset, -inset), 0.);
    let rotate = Affine::rotate_about(fit.angle, b.center());
    let mut ring = Vec::new();
    flatten(outline.iter(), 0.1 / zoom, |el| {
        if let PathEl::MoveTo(p) | PathEl::LineTo(p) = el {
            ring.push(rotate * p);
        }
    });
    // Match the winding and close the small gap equally from both ends.
    let winding = |path: &[P]| {
        path.windows(2)
            .map(|p| (p[0] - b.center()).cross(p[1] - b.center()))
            .sum::<f64>()
    };
    if winding(source) * winding(&ring) < 0. {
        ring.reverse();
    }
    let seam = source[0].midpoint(*source.last().unwrap());
    let mut nearest = (f64::INFINITY, 0, ring[0]);
    for (i, &a) in ring.iter().enumerate() {
        let v = ring[(i + 1) % ring.len()] - a;
        let p = a + v * ((seam - a).dot(v) / v.dot(v).max(1e-18)).clamp(0., 1.);
        let distance = seam.distance(p);
        if distance < nearest.0 {
            nearest = (distance, i + 1, p);
        }
    }
    ring.rotate_left(nearest.1);
    ring.insert(0, nearest.2);
    ring.push(nearest.2);
    ring
}

// Merge both sets of arc-length breakpoints. This retains every ink sample
// at the start and every corner at the end, regardless of pointer speed.
fn match_paths(source: &[P], target: &[P]) -> Vec<(P, P)> {
    fn distances(path: &[P]) -> Vec<f64> {
        let mut d = Vec::with_capacity(path.len());
        d.push(0.);
        for p in path.windows(2) {
            d.push(d.last().unwrap() + p[0].distance(p[1]));
        }
        let length = *d.last().unwrap();
        for t in &mut d {
            *t /= length;
        }
        d
    }
    let a = distances(source);
    let b = distances(target);
    let mut pairs = Vec::with_capacity(a.len() + b.len());
    pairs.push((source[0], target[0]));
    let (mut i, mut j) = (1, 1);
    while i < a.len() && j < b.len() {
        let t = a[i].min(b[j]);
        let sample = |p: &[P], d: &[f64], k: usize| {
            if t == d[k] {
                p[k]
            } else {
                p[k - 1].lerp(p[k], (t - d[k - 1]) / (d[k] - d[k - 1]))
            }
        };
        pairs.push((sample(source, &a, i), sample(target, &b, j)));
        if t == a[i] {
            i += 1;
        }
        if t == b[j] {
            j += 1;
        }
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recognition::recognize;

    #[test]
    fn midway_line_keeps_endpoints_and_preserves_sample_detail() {
        let stroke = [[0., 0.], [50., 4.], [100., 0.]];
        let mut morph = Morph::new(&stroke, &recognize(&stroke, 1.).unwrap(), 1., 4.);
        morph.progress = 0.5;
        let path = morph.path(Camera {
            origin: [0., 0.],
            scale: 1.,
        });
        assert_eq!(
            path.elements(),
            &[
                PathEl::MoveTo(P::ZERO),
                PathEl::LineTo(P::new(50., 2.)),
                PathEl::LineTo(P::new(100., 0.)),
            ]
        );
    }

    #[test]
    fn contours_keep_direction_and_close_at_the_pen_seam() {
        for sign in [1., -1.] {
            for radius in [48., 96.] {
                let points: Vec<_> = (0..=80)
                    .map(|i| {
                        let angle = 1.23 + sign * f64::from(i) * std::f64::consts::TAU / 81.;
                        let (x, y) = (100. * angle.cos(), radius * angle.sin());
                        [x * 0.8 - y * 0.6, x * 0.6 + y * 0.8]
                    })
                    .collect();
                let fit = recognize(&points, 1.).unwrap();
                let m = Morph::new(&points, &fit, 1., 4.);
                assert_eq!(m.pairs[0].1, m.pairs.last().unwrap().1);
                assert!(m.pairs.iter().all(|(a, b)| a.distance(*b) < 12.));
            }
        }
    }

    #[test]
    fn sparse_square_keeps_all_corners_even_when_the_seam_is_on_a_side() {
        let stroke = [
            [50., 0.],
            [0., 0.],
            [0., 100.],
            [100., 100.],
            [100., 0.],
            [49., 0.],
        ];
        let fit = recognize(&stroke, 1.).unwrap();
        let m = Morph::new(&stroke, &fit, 1., 4.);
        assert!(m.pairs.iter().all(|(a, b)| a.distance(*b) < 5.));
        for x in [2., 98.] {
            for y in [2., 98.] {
                assert!(m.pairs.iter().any(|(_, p)| p.distance(P::new(x, y)) < 0.01));
            }
        }
    }
}
