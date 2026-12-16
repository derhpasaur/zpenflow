//! Cubic Bézier pen pressure response curve with input/output deadzones.
//!
//! Evaluates a monotonic cubic Bézier curve from `(0, 0)` to `(1, 1)` with
//! control points `(x1, y1)` and `(x2, y2)`, framed by an active input
//! window `[input_min, input_max]` and output range `[output_min, output_max]`.
//!
//! At construction time the curve is baked into a 257-entry uniform lookup
//! table (`LUT_SEGMENTS = 256`), so [`PressureCurve::eval`] is a constant-time
//! linear interpolation with zero loops or allocations in the pen hot path.

/// Number of uniform segments in the precomputed Bézier lookup table.
const LUT_SEGMENTS: usize = 256;

/// Pen pressure transfer function: input deadzones -> cubic Bézier -> output range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PressureCurve {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    input_min: f32,
    input_max: f32,
    output_min: f32,
    output_max: f32,
    lut: [f32; LUT_SEGMENTS + 1],
}

impl Default for PressureCurve {
    fn default() -> Self {
        Self::linear()
    }
}

impl PressureCurve {
    /// Identity curve (`y = x`, full `[0, 1]` input and output ranges).
    pub fn linear() -> Self {
        Self::new(0.25, 0.25, 0.75, 0.75, 0.0, 1.0, 0.0, 1.0)
    }

    /// Soft response: light pen force produces higher pressure early.
    pub fn soft() -> Self {
        Self::new(0.15, 0.45, 0.45, 0.85, 0.0, 1.0, 0.0, 1.0)
    }

    /// Firm response: requires firmer press to build higher pressure.
    pub fn firm() -> Self {
        Self::new(0.55, 0.15, 0.85, 0.55, 0.0, 1.0, 0.0, 1.0)
    }

    /// Build a pressure curve from normalized parameters. Out-of-range or
    /// non-finite values are clamped into valid domains so evaluation never
    /// produces `NaN` or out-of-bounds pressures.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        input_min: f32,
        input_max: f32,
        output_min: f32,
        output_max: f32,
    ) -> Self {
        let x1 = sanitize_unit(x1, 0.25);
        let y1 = sanitize_unit(y1, 0.25);
        let x2 = sanitize_unit(x2, 0.75);
        let y2 = sanitize_unit(y2, 0.75);

        let input_min = sanitize_unit(input_min, 0.0).min(0.99);
        let input_max = sanitize_unit(input_max, 1.0).max(input_min + 0.01).min(1.0);

        let output_min = sanitize_unit(output_min, 0.0);
        let output_max = sanitize_unit(output_max, 1.0).max(output_min);

        let lut = build_lut(x1, y1, x2, y2);
        Self {
            x1,
            y1,
            x2,
            y2,
            input_min,
            input_max,
            output_min,
            output_max,
            lut,
        }
    }

    pub fn control_points(&self) -> ((f32, f32), (f32, f32)) {
        ((self.x1, self.y1), (self.x2, self.y2))
    }

    pub fn input_deadzone(&self) -> (f32, f32) {
        (self.input_min, self.input_max)
    }

    pub fn output_range(&self) -> (f32, f32) {
        (self.output_min, self.output_max)
    }

    /// Map a raw `[0, 1]` pen pressure through the input deadzone, cubic
    /// Bézier curve, and output floor/ceiling.
    ///
    /// Samples at or below `input_min` (or `<= 0.0`) always return `0.0` so
    /// the activation threshold suppresses sub-threshold feather touches even
    /// when `output_min > 0.0`.
    #[inline]
    pub fn eval(&self, pressure: f32) -> f32 {
        if !pressure.is_finite() {
            return 0.0;
        }
        let p = pressure.clamp(0.0, 1.0);
        if p <= self.input_min || p <= 0.0 {
            return 0.0;
        }
        let span = self.input_max - self.input_min;
        let u = ((p - self.input_min) / span).clamp(0.0, 1.0);

        let scaled = u * (LUT_SEGMENTS as f32);
        let idx = (scaled as usize).min(LUT_SEGMENTS - 1);
        let frac = scaled - (idx as f32);
        let y = self.lut[idx] + (self.lut[idx + 1] - self.lut[idx]) * frac;

        (self.output_min + y * (self.output_max - self.output_min)).clamp(0.0, 1.0)
    }
}

fn sanitize_unit(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        fallback
    }
}

#[inline]
fn cubic_coord(c1: f64, c2: f64, t: f64) -> f64 {
    let inv = 1.0 - t;
    let inv2 = inv * inv;
    let t2 = t * t;
    3.0 * inv2 * t * c1 + 3.0 * inv * t2 * c2 + t2 * t
}

fn build_lut(x1: f32, y1: f32, x2: f32, y2: f32) -> [f32; LUT_SEGMENTS + 1] {
    let mut lut = [0.0f32; LUT_SEGMENTS + 1];
    lut[0] = 0.0;
    lut[LUT_SEGMENTS] = 1.0;

    let (x1, y1, x2, y2) = (x1 as f64, y1 as f64, x2 as f64, y2 as f64);

    for (i, slot) in lut.iter_mut().enumerate().take(LUT_SEGMENTS).skip(1) {
        let target_x = (i as f64) / (LUT_SEGMENTS as f64);
        // `cubic_coord(x1, x2, t)` is monotonically non-decreasing on [0, 1]
        // for all x1, x2 in [0, 1], so bisection always converges.
        let mut lo = 0.0f64;
        let mut hi = 1.0f64;
        for _ in 0..52 {
            let mid = 0.5 * (lo + hi);
            let x = cubic_coord(x1, x2, mid);
            if x < target_x {
                lo = mid;
            } else if x > target_x {
                hi = mid;
            } else {
                lo = mid;
                hi = mid;
                break;
            }
        }
        let t = 0.5 * (lo + hi);
        *slot = cubic_coord(y1, y2, t).clamp(0.0, 1.0) as f32;
    }
    lut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_curve_is_identity() {
        let c = PressureCurve::linear();
        for i in 0..=100 {
            let x = (i as f32) / 100.0;
            let y = c.eval(x);
            assert!((y - x).abs() < 1e-4, "linear eval({x}) = {y}, expected {x}");
        }
    }

    #[test]
    fn soft_is_above_linear_and_firm_is_below() {
        let soft = PressureCurve::soft();
        let firm = PressureCurve::firm();
        for x in [0.2, 0.4, 0.6, 0.8] {
            assert!(
                soft.eval(x) > x,
                "soft({x})={} should exceed {x}",
                soft.eval(x)
            );
            assert!(
                firm.eval(x) < x,
                "firm({x})={} should be below {x}",
                firm.eval(x)
            );
        }
    }

    #[test]
    fn input_deadzone_suppresses_below_min_and_saturates_above_max() {
        let c = PressureCurve::new(0.25, 0.25, 0.75, 0.75, 0.20, 0.80, 0.0, 1.0);
        assert_eq!(c.eval(0.0), 0.0);
        assert_eq!(c.eval(0.15), 0.0);
        assert_eq!(c.eval(0.20), 0.0);
        assert!((c.eval(0.50) - 0.50).abs() < 1e-3);
        assert_eq!(c.eval(0.80), 1.0);
        assert_eq!(c.eval(0.95), 1.0);
        assert_eq!(c.eval(1.0), 1.0);
    }

    #[test]
    fn output_range_scales_active_strokes_without_breaking_zero_floor() {
        let c = PressureCurve::new(0.25, 0.25, 0.75, 0.75, 0.10, 1.0, 0.20, 0.80);
        // At or below input_min stays strictly 0.0.
        assert_eq!(c.eval(0.0), 0.0);
        assert_eq!(c.eval(0.10), 0.0);
        // Just above input_min jumps to output_min (0.20).
        let just_active = c.eval(0.1005);
        assert!(
            (just_active - 0.20).abs() < 1e-2,
            "expected ~0.20, got {just_active}"
        );
        // Full press caps at output_max (0.80).
        assert!((c.eval(1.0) - 0.80).abs() < 1e-4);
    }

    #[test]
    fn sanitizes_non_finite_and_out_of_bounds_inputs() {
        let c = PressureCurve::new(f32::NAN, -5.0, 9.0, f32::INFINITY, -1.0, 2.0, -0.5, 1.5);
        assert_eq!(c.eval(f32::NAN), 0.0);
        assert_eq!(c.eval(-1.0), 0.0);
        assert_eq!(c.eval(2.0), 1.0);
    }
}
