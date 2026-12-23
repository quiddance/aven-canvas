//! Fit a single held stroke in document space. Use screen-space thresholds
//! for gesture size and pointer jitter. The original samples remain available until release.
use crate::drawing::kurbo::{Point as P, Rect, Vec2};
use crate::marks::Mark;
use canvas_engine::Point;

pub struct Fit {
    pub mark: Mark,
    pub bounds: Rect,
    pub angle: f64,
}

const COUNT: usize = 64;

fn point([x, y]: Point) -> P {
    P::new(x, y)
}

// Sample by distance so a slow corner carries no more weight than a quick one.
fn resample(points: &[Point], length: f64) -> [P; COUNT] {
    let mut i = 0;
    let mut along = 0.;
    std::array::from_fn(|k| {
        let target = length * k as f64 / COUNT as f64;
        loop {
            let a = point(points[i]);
            let b = point(points[(i + 1) % points.len()]);
            let span = a.distance(b);
            if along + span >= target || i + 1 == points.len() {
                break a.lerp(b, (target - along) / span.max(1e-9));
            }
            along += span;
            i += 1;
        }
    })
}

pub fn recognize(points: &[Point], zoom: f64) -> Option<Fit> {
    let start = point(*points.first()?);
    let end = point(*points.last()?);
    let length: f64 = points
        .windows(2)
        .map(|w| point(w[0]).distance(point(w[1])))
        .sum();
    let min_size = (24. / zoom).max(12.);
    let chord = start.distance(end);
    if chord >= min_size && length <= chord * 1.16 {
        let axis = (end - start) / chord;
        let tolerance = (chord * 0.055).max(2.5 / zoom);
        if points
            .iter()
            .all(|p| (point(*p) - start).cross(axis).abs() <= tolerance)
        {
            return Some(Fit {
                mark: Mark::Line,
                bounds: Rect::from_center_size(start.midpoint(end), (chord, 1.)),
                angle: axis.angle(),
            });
        }
    }
    if points.len() < 5 || length < min_size * 2.5 || chord > length * 0.085 {
        return None;
    }
    let samples = resample(points, length + chord);
    let mut best = None;
    let mut score = 0.105;
    // Project onto candidate axes. A quarter turn covers both width/height
    // orders. Compare normalized distances to the box and oval contours.
    for degrees in -45i32..45 {
        let angle = f64::from(degrees).to_radians();
        let u = Vec2::from_angle(angle);
        let v = Vec2::new(-u.y, u.x);
        let local = samples.map(|p| P::new((p - start).dot(u), (p - start).dot(v)));
        let rect = local.iter().fold(Rect::ZERO, |r, &p| r.union_pt(p));
        let (w, h) = (rect.width(), rect.height());
        let major = w.max(h);
        let minor = w.min(h);
        if minor < min_size || minor < major * 0.2 {
            continue;
        }
        let center = rect.center();
        let mut errors = [0_f64; 2];
        let mut worst = [0_f64; 2];
        let mut winding = 0.;
        let normalize = |p: P| Vec2::new(2. * (p.x - center.x) / w, 2. * (p.y - center.y) / h);
        let mut last = normalize(local[COUNT - 1]);
        for p in local {
            let q = normalize(p);
            winding += last.cross(q).atan2(last.dot(q));
            last = q;
            for (i, radius) in [q.hypot(), q.x.abs().max(q.y.abs())]
                .into_iter()
                .enumerate()
            {
                let error = (radius - 1.).abs();
                errors[i] += error * error;
                worst[i] = worst[i].max(error);
            }
        }
        // Reject retraced strokes, multiple laps and partial contours.
        if (winding.abs() - std::f64::consts::TAU).abs() > 0.01 {
            continue;
        }
        for (i, sum) in errors.into_iter().enumerate() {
            let square = i == 1;
            if square && minor < major * 0.78 {
                continue;
            }
            let perimeter = if square {
                2. * (w + h)
            } else {
                std::f64::consts::PI * (1.5 * (w + h) - ((3. * w + h) * (w + 3. * h)).sqrt() * 0.5)
            };
            let error = (sum / COUNT as f64).sqrt();
            if error >= score
                || worst[i] > 0.26
                || !(0.85..=1.18).contains(&((length + chord) / perimeter))
            {
                continue;
            }
            let circle = !square && minor >= major * 0.87;
            let size = if circle || square {
                [(w + h) * 0.5; 2]
            } else {
                [w, h]
            };
            best = Some(Fit {
                mark: if square {
                    Mark::Rectangle
                } else {
                    Mark::Ellipse
                },
                bounds: Rect::from_center_size(
                    start + u * center.x + v * center.y,
                    (size[0], size[1]),
                ),
                angle: if circle || degrees.abs() <= 3 {
                    0.
                } else {
                    angle
                },
            });
            score = error;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    #[test]
    fn fits_noisy_loops_in_either_direction_at_multiple_scales() {
        for zoom in [0.18, 1., 4.] {
            for radius in [95., 45.] {
                let stroke: Vec<_> = (0..=90)
                    .map(|i| {
                        let a = -f64::from(i) * TAU / 92.;
                        let d = (a * 5.).sin() * 3.;
                        let (x, y) = ((100. + d) * a.cos(), (radius + d) * a.sin());
                        [(x * 0.8 - y * 0.6) / zoom, (x * 0.6 + y * 0.8) / zoom]
                    })
                    .collect();
                let fit = recognize(&stroke, zoom).unwrap();
                assert!(matches!(fit.mark, Mark::Ellipse));
                let mut reverse = stroke.clone();
                reverse.reverse();
                assert!(matches!(
                    recognize(&reverse, zoom).unwrap().mark,
                    Mark::Ellipse
                ));
                if radius > 90. {
                    assert!((fit.bounds.width() - fit.bounds.height()).abs() < 1e-6);
                    assert_eq!(fit.angle, 0.);
                } else {
                    assert!((fit.angle - 0.644).abs() < 0.06);
                    assert!((fit.bounds.width() * zoom - 200.).abs() < 9.);
                }
            }
            let stroke = [
                [1., 2.],
                [22., 0.],
                [99., 3.],
                [101., 49.],
                [98., 107.],
                [-3., 100.],
                [1., 8.],
            ]
            .map(|[x, y]| [x / zoom, y / zoom]);
            let fit = recognize(&stroke, zoom).unwrap();
            assert!(matches!(fit.mark, Mark::Rectangle));
            assert!((fit.bounds.width() - fit.bounds.height()).abs() < 1e-6);
        }
    }

    #[test]
    fn rejects_open_curves_taps_zigzags_and_retracing() {
        assert!(recognize(&[[0., 0.], [10., 1.]], 1.).is_none());
        assert!(recognize(&[[1., 1.], [50., 50.], [100., 0.]], 1.).is_none());
        assert!(
            recognize(
                &[[0., 0.], [100., 0.], [0., 100.], [100., 100.], [0., 0.]],
                1.
            )
            .is_none()
        );
        assert!(recognize(&[[0., 0.], [100., 0.], [0., 0.], [100., 0.]], 1.).is_none());
        assert!(
            recognize(
                &[[0., 0.], [100., 0.], [100., 30.], [0., 30.], [0., 0.]],
                1.
            )
            .is_none()
        );
    }
}
