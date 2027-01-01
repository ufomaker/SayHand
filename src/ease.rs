//! How something gets from one place to another: slowly at first, quickly, and slowly again, each in its own way.

/// A curve as in CSS, from exactly 0, 0 to exactly 1, 1.
pub fn curve([x1, y1, x2, y2]: [f32; 4], x: f32) -> f32 {
    if x <= 0.0 || x >= 1.0 {
        return x.clamp(0.0, 1.0);
    }
    let at = |a: f32, b: f32, t: f32| 3.0 * a * t * (1.0 - t).powi(2) + 3.0 * b * t * t * (1.0 - t) + t.powi(3);
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..18 {
        let mid = (lo + hi) / 2.0;
        if at(x1, x2, mid) < x { lo = mid } else { hi = mid }
    }
    at(y1, y2, (lo + hi) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_curve_begins_and_ends_exactly() {
        for c in [[0.7, 0.0, 0.3, 1.0], [0.36, 0.0, 0.16, 1.0]] {
            assert_eq!([-1.0, 0.0, 1.0, 2.0].map(|x| curve(c, x)), [0.0, 0.0, 1.0, 1.0]);
            assert!((0..100).all(|i| curve(c, i as f32 / 100.0) <= curve(c, (i + 1) as f32 / 100.0)));
        }
    }
}
