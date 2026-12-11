#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    pub x: f32,
    pub v: f32,
    pub target: f32,
    pub k: f32,
    pub c: f32,
    pub eps: f32,
}

impl Default for Spring {
    fn default() -> Self {
        Self::new(0.0, 300.0, 0.8, 0.05)
    }
}

impl Spring {
    pub fn new(value: f32, stiffness: f32, ratio: f32, eps: f32) -> Self {
        Self {
            x: value,
            v: 0.0,
            target: value,
            k: stiffness,
            c: 2.0 * ratio * stiffness.sqrt(),
            eps,
        }
    }

    pub fn tune(&mut self, stiffness: f32, ratio: f32) {
        self.k = stiffness;
        self.c = 2.0 * ratio * stiffness.sqrt();
    }

    pub fn to(&mut self, target: f32, stiffness: Option<f32>, ratio: Option<f32>) {
        self.target = target;
        if let Some(stiffness) = stiffness {
            self.tune(
                stiffness,
                ratio.unwrap_or_else(|| self.c / (2.0 * self.k.sqrt())),
            );
        }
    }

    pub fn snap(&mut self, value: f32) {
        self.x = value;
        self.target = value;
        self.v = 0.0;
    }

    pub fn step(&mut self, dt: f32) {
        if self.is_at_rest() {
            self.snap(self.target);
            return;
        }
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let steps = ((dt / (1.0 / 240.0)).ceil() as u32).max(1);
        let substep = dt / steps as f32;
        for _ in 0..steps {
            let acceleration = -self.k * (self.x - self.target) - self.c * self.v;
            self.v += acceleration * substep;
            self.x += self.v * substep;
        }
    }

    pub fn is_at_rest(&self) -> bool {
        (self.x - self.target).abs() < self.eps && self.v.abs() < self.eps * 8.0
    }
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
pub fn clamp(x: f32, lo: f32, hi: f32) -> f32 {
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}
pub fn smooth(t: f32) -> f32 {
    let t = clamp(t, 0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - clamp(t, 0.0, 1.0)).powi(3)
}
