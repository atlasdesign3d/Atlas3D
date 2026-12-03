//! Closed-form damped harmonic spring (0% idle CPU: stops repainting once settled).

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub v: f32,
    pub t: f32,
    pub vel: f32,
    pub k: f32,
    pub d: f32,
}

impl Spring {
    pub const fn new(initial: f32, k: f32, d: f32) -> Self {
        Self { v: initial, t: initial, vel: 0.0, k, d }
    }

    /// Advance analytically by `dt` seconds. Returns `true` if still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        let x0 = self.v - self.t;
        let v0 = self.vel;
        if x0.abs() < 1e-4 && v0.abs() < 1e-4 {
            self.v = self.t;
            self.vel = 0.0;
            return false;
        }
        let dt = dt.clamp(1.0 / 240.0, 0.05);
        let w0 = self.k.sqrt();
        let z = self.d / (2.0 * w0);
        if z < 1.0 {
            let wd = w0 * (1.0 - z * z).sqrt();
            let dec = (-z * w0 * dt).exp();
            let c = (wd * dt).cos();
            let s = (wd * dt).sin();
            let b = (v0 + z * w0 * x0) / wd;
            self.v = self.t + dec * (x0 * c + b * s);
            self.vel = dec * ((-z * w0 * x0 + wd * b) * c + (-z * w0 * b - wd * x0) * s);
        } else {
            let dec = (-w0 * dt).exp();
            let b = v0 + w0 * x0;
            self.v = self.t + dec * (x0 + b * dt);
            self.vel = dec * (b - w0 * (x0 + b * dt));
        }
        if (self.v - self.t).abs() < 1e-4 && self.vel.abs() < 1e-4 {
            self.v = self.t;
            self.vel = 0.0;
            false
        } else {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_spring_converges_and_stops_at_zero_idle() {
        let mut sp = Spring::new(0.0, 460.0, 34.0);
        sp.t = 100.0;
        let mut steps = 0;
        while sp.step(1.0 / 60.0) && steps < 300 {
            steps += 1;
        }
        assert!(steps < 120, "spring took too long to settle: {steps}");
        assert!((sp.v - 100.0).abs() < 1e-3);
        assert_eq!(sp.vel, 0.0);
        assert!(!sp.step(1.0 / 60.0), "settled spring must not keep requesting repaints");
    }
}
