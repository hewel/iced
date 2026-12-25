//! A damped spring driven by the window's redraw clock.
use crate::time::Instant;

/// The physical parameters and rest thresholds of a [`Spring`].
///
/// All values must be finite and positive. Changing the parameters of a
/// moving spring preserves both position and velocity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Physics {
    /// Spring constant.
    pub stiffness: f32,
    /// Viscous damping coefficient.
    pub damping: f32,
    /// Mass attached to the spring.
    pub mass: f32,
    /// Maximum distance from the target at rest.
    pub precision: f32,
    /// Maximum absolute speed at rest, in units per second.
    pub velocity_precision: f32,
}

impl Default for Physics {
    fn default() -> Self {
        Self {
            stiffness: 170.0,
            damping: 26.0,
            mass: 1.0,
            precision: 0.001,
            velocity_precision: 0.001,
        }
    }
}

impl Physics {
    /// Returns whether these parameters describe a damped spring.
    pub fn is_valid(self) -> bool {
        [
            self.stiffness,
            self.damping,
            self.mass,
            self.precision,
            self.velocity_precision,
        ]
        .into_iter()
        .all(|v| v.is_finite() && v > 0.0)
    }
}

/// A scalar spring. Retargeting it in flight preserves momentum.
///
/// Use with `iced::widget::transition` for automatic frame scheduling, or
/// call [`tick`](Self::tick) once per redraw until [`settled`](Self::settled).
/// Positions, targets, impulses and initial velocities must be finite.
#[derive(Debug, Clone, Copy)]
pub struct Spring {
    physics: Physics,
    // Accumulate in f64 so a subpixel rest threshold works at large coordinates.
    position: f64,
    velocity: f64,
    target: f64,
    previous: Option<Instant>,
    reduced_motion: bool,
    ignore_reduced_motion: bool,
}

impl Spring {
    /// Creates a spring at rest at `target`.
    pub fn new(target: f32) -> Self {
        assert!(target.is_finite(), "spring target must be finite");
        Self {
            physics: Physics::default(),
            position: target.into(),
            target: target.into(),
            velocity: 0.0,
            previous: None,
            reduced_motion: false,
            ignore_reduced_motion: false,
        }
    }

    /// Starts at a different position and moves towards the original target.
    pub fn initial(mut self, position: f32) -> Self {
        self.jump(position);
        self
    }

    /// Sets the physics of this spring.
    pub fn physics(mut self, physics: Physics) -> Self {
        self.configure(physics);
        self
    }

    /// Changes the physics without restarting the animation.
    ///
    /// # Panics
    /// Panics if [`Physics::is_valid`] is false.
    pub fn configure(&mut self, physics: Physics) {
        assert!(
            physics.is_valid(),
            "spring parameters must be finite and positive"
        );
        self.physics = physics;
        self.check_rest();
    }

    /// Allows this spring to keep moving when reduced motion is requested.
    pub fn ignore_reduced_motion(mut self, ignore: bool) -> Self {
        self.ignore_reduced_motion = ignore;
        self.check_rest();
        self
    }

    /// Applies a reduced-motion preference immediately, discarding old momentum.
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        self.check_rest();
    }

    /// Advances towards a target for one frame under the inherited motion
    /// policy. The override lasts for this frame only.
    pub fn follow(&mut self, target: f32, now: Instant, motion: super::Motion) {
        let original = self.physics;
        let reduced = self.reduced_motion;
        if let Some(physics) = motion.spring {
            self.configure(physics);
        }
        self.set_reduced_motion(motion.reduced_motion);
        self.retarget(target);
        let _ = self.tick(now);
        self.physics = original;
        self.reduced_motion = reduced;
    }

    /// Returns the current position.
    pub fn value(&self) -> f32 {
        self.position as f32
    }

    /// Returns the current speed with sign, in units per second.
    pub fn velocity(&self) -> f32 {
        self.velocity as f32
    }

    /// Returns the destination.
    pub fn target(&self) -> f32 {
        self.target as f32
    }

    /// Changes the destination, preserving the current position and velocity.
    pub fn retarget(&mut self, target: f32) {
        assert!(target.is_finite(), "spring target must be finite");
        self.target = target.into();
        self.check_rest();
    }

    /// Moves to `position` with zero velocity, then follows the existing target.
    pub fn jump(&mut self, position: f32) {
        assert!(position.is_finite(), "spring position must be finite");
        self.position = position.into();
        self.velocity = 0.0;
        self.previous = None;
        self.check_rest();
    }

    /// Adds velocity in units per second without displacing the spring.
    pub fn impulse(&mut self, delta: f32) {
        let velocity = self.velocity + f64::from(delta);
        assert!(
            (velocity as f32).is_finite(),
            "spring velocity must be finite"
        );
        self.velocity = velocity;
        self.check_rest();
    }

    /// Returns whether the spring has reached its destination and stopped.
    pub fn settled(&self) -> bool {
        self.position == self.target && self.velocity == 0.0
    }

    /// Advances once, returning true if another redraw is needed.
    ///
    /// The first frame uses 1/60 s. Stalls advance at most 32 ms and stale
    /// timestamps never advance the simulation or rewind its clock.
    pub fn tick(&mut self, now: Instant) -> bool {
        if self.settled() {
            return false;
        }
        let dt = match self.previous {
            Some(previous) if previous >= now => return true,
            Some(previous) => (now - previous).as_secs_f64().min(0.032),
            None => 1.0 / 60.0,
        };
        self.previous = Some(now);

        // Implicit midpoint remains stable even for stiff springs and uneven frames.
        let half = dt * 0.5;
        let k = f64::from(self.physics.stiffness) / f64::from(self.physics.mass);
        let c = f64::from(self.physics.damping) / f64::from(self.physics.mass);
        let mid = (self.velocity + half * k * (self.target - self.position))
            / (1.0 + half * (c + half * k));
        self.position += dt * mid;
        self.velocity = 2.0 * mid - self.velocity;
        self.check_rest();
        !self.settled()
    }

    fn check_rest(&mut self) {
        if (self.reduced_motion && !self.ignore_reduced_motion)
            || !self.value().is_finite()
            || !self.velocity().is_finite()
            || ((self.target - self.position).abs() <= f64::from(self.physics.precision)
                && self.velocity.abs() <= f64::from(self.physics.velocity_precision))
        {
            self.position = self.target;
            self.velocity = 0.0;
            self.previous = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::milliseconds;

    #[test]
    fn interruption_and_configuration_preserve_momentum() {
        let mut spring = Spring::new(100.0).initial(0.0);
        let now = Instant::now();
        assert!(spring.tick(now));
        let position = spring.value();
        let speed = spring.velocity();
        assert!(position > 0.0 && speed > 0.0);
        spring.retarget(-10.0);
        spring.configure(Physics {
            damping: 15.0,
            ..Physics::default()
        });
        assert_eq!((spring.value(), spring.velocity()), (position, speed));
        spring.impulse(100.0);
        assert!((spring.velocity() - speed - 100.0).abs() < 0.001);
        assert!(spring.tick(now + milliseconds(2)));
        assert!(spring.value() > position);
        spring.jump(20.0);
        assert_eq!(
            (spring.value(), spring.velocity(), spring.target()),
            (20.0, 0.0, -10.0)
        );
        for i in 1..=200 {
            if !spring.tick(now + milliseconds(i * 16)) {
                break;
            }
        }
        assert!(spring.settled());
        assert_eq!(spring.value(), -10.0);
    }

    #[test]
    fn duplicate_stale_and_delayed_frames() {
        let now = Instant::now();
        let mut spring = Spring::new(1.0).initial(0.0);
        assert!(spring.tick(now));
        let mut regular = spring;
        assert!(spring.tick(now));
        assert!(spring.tick(now - milliseconds(5)));
        assert!(spring.tick(now + milliseconds(1000)));
        assert!(regular.tick(now + milliseconds(32)));
        assert_eq!(spring.value(), regular.value());
    }

    #[test]
    fn reduction_drops_momentum_and_can_be_overridden() {
        let mut spring = Spring::new(1.0).initial(0.0);
        spring.set_reduced_motion(true);
        spring.impulse(40.0);
        spring.retarget(2.0);
        assert!(spring.settled());
        assert_eq!(spring.value(), 2.0);
        spring = spring.ignore_reduced_motion(true);
        assert_eq!(spring.velocity(), 0.0);
        spring.impulse(20.0);
        assert!(!spring.settled());
    }
}
