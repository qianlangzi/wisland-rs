//! Reusable physics-based animation primitives extracted from `wisland-core`.
//!
//! Plugin authors can use [`AnimatedValue`] or [`Spring`] directly inside
//! `IslandPlugin::tick` to get the same fluid spring motion as Wisland's
//! built-in pages without touching the core island renderer.

pub use wisland_core::spring::{Spring, clamp, ease_out, lerp, smooth};

/// Ergonomic wrapper around [`Spring`] with curated Wisland motion presets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimatedValue {
    spring: Spring,
}

impl AnimatedValue {
    /// Crisp, responsive spring suited for toggles, buttons, and tabs.
    pub fn snappy(initial: f32) -> Self {
        Self {
            spring: Spring::new(initial, 360.0, 0.85, 0.002),
        }
    }

    /// Smooth, calm spring suited for progress bars and meters.
    pub fn gentle(initial: f32) -> Self {
        Self {
            spring: Spring::new(initial, 180.0, 0.92, 0.001),
        }
    }

    /// Playful, slightly underdamped spring suited for highlight pulses.
    pub fn bouncy(initial: f32) -> Self {
        Self {
            spring: Spring::new(initial, 320.0, 0.65, 0.002),
        }
    }

    /// Creates an animated value with custom spring parameters.
    pub fn custom(initial: f32, stiffness: f32, damping_ratio: f32, eps: f32) -> Self {
        Self {
            spring: Spring::new(initial, stiffness, damping_ratio, eps),
        }
    }

    /// Sets a new animation target.
    pub fn set_target(&mut self, target: f32) {
        self.spring.target = target;
    }

    /// Immediately jumps to `value` without animating.
    pub fn snap(&mut self, value: f32) {
        self.spring.snap(value);
    }

    /// Advances the spring by `dt` seconds. Returns `true` if the value is still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.spring.is_at_rest() {
            if (self.spring.x - self.spring.target).abs() > 0.0 {
                self.spring.snap(self.spring.target);
                return true;
            }
            return false;
        }
        self.spring.step(dt);
        true
    }

    /// Current animated value.
    pub fn value(&self) -> f32 {
        self.spring.x
    }

    /// Current animation target.
    pub fn target(&self) -> f32 {
        self.spring.target
    }

    /// Returns `true` when the spring has settled at its target.
    pub fn is_at_rest(&self) -> bool {
        self.spring.is_at_rest()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animated_value_converges_and_rests() {
        let mut anim = AnimatedValue::snappy(0.0);
        assert!(!anim.step(1.0 / 60.0));
        anim.set_target(1.0);
        let mut steps = 0;
        while anim.step(1.0 / 60.0) && steps < 240 {
            steps += 1;
        }
        assert!(steps > 0 && steps < 240);
        assert!((anim.value() - 1.0).abs() < 0.01);
        assert!(anim.is_at_rest());
    }
}
