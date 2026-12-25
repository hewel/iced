//! Animate your applications.
pub mod spring;
pub use spring::Spring;

use crate::time::{Duration, Instant};

pub use lilt::{Easing, FloatRepresentable as Float, Interpolable};

thread_local! {
    static SYSTEM_REDUCED_MOTION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Returns the desktop preference reported to the current UI thread.
/// Defaults to false if the host does not supply a preference.
pub fn reduced_motion() -> bool {
    SYSTEM_REDUCED_MOTION.get()
}

/// Updates the desktop preference on the current UI thread. Returns whether
/// it changed, so the host can wake any windows with active animations.
pub fn set_system_reduced_motion(reduced: bool) -> bool {
    SYSTEM_REDUCED_MOTION.replace(reduced) != reduced
}

/// Motion preferences passed down a widget tree during event handling.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    /// Overrides the physics of descendant springs, if supplied.
    pub spring: Option<spring::Physics>,
    /// Settle motion immediately instead of scheduling further frames.
    pub reduced_motion: bool,
    /// Presented origin of the nearest position-animating ancestor. Nested
    /// participants track displacements relative to this origin.
    pub origin: crate::Vector,
    /// Accumulated travel of sliding pages, excluded from shared elements.
    pub slide: crate::Vector,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            spring: None,
            reduced_motion: reduced_motion(),
            origin: crate::Vector::ZERO,
            slide: crate::Vector::ZERO,
        }
    }
}

/// The animation of some particular state.
///
/// It tracks state changes and allows projecting interpolated values
/// through time.
#[derive(Debug, Clone)]
pub struct Animation<T>
where
    T: Clone + Copy + PartialEq + Float,
{
    raw: lilt::Animated<T, Instant>,
    duration: Duration, // TODO: Expose duration getter in `lilt`
}

impl<T> Animation<T>
where
    T: Clone + Copy + PartialEq + Float,
{
    /// Creates a new [`Animation`] with the given initial state.
    pub fn new(state: T) -> Self {
        Self {
            raw: lilt::Animated::new(state),
            duration: Duration::from_millis(100),
        }
    }

    /// Sets the [`Easing`] function of the [`Animation`].
    ///
    /// See the [Easing Functions Cheat Sheet](https://easings.net) for
    /// details!
    pub fn easing(mut self, easing: Easing) -> Self {
        self.raw = self.raw.easing(easing);
        self
    }

    /// Sets the duration of the [`Animation`] to 100ms.
    pub fn very_quick(self) -> Self {
        self.duration(Duration::from_millis(100))
    }

    /// Sets the duration of the [`Animation`] to 200ms.
    pub fn quick(self) -> Self {
        self.duration(Duration::from_millis(200))
    }

    /// Sets the duration of the [`Animation`] to 400ms.
    pub fn slow(self) -> Self {
        self.duration(Duration::from_millis(400))
    }

    /// Sets the duration of the [`Animation`] to 500ms.
    pub fn very_slow(self) -> Self {
        self.duration(Duration::from_millis(500))
    }

    /// Sets the duration of the [`Animation`] to the given value.
    pub fn duration(mut self, duration: Duration) -> Self {
        self.raw = self.raw.duration(duration.as_secs_f32() * 1_000.0);
        self.duration = duration;
        self
    }

    /// Sets a delay for the [`Animation`].
    pub fn delay(mut self, duration: Duration) -> Self {
        self.raw = self.raw.delay(duration.as_secs_f64() as f32 * 1000.0);
        self
    }

    /// Makes the [`Animation`] repeat a given amount of times.
    ///
    /// Providing 1 repetition plays the animation twice in total.
    pub fn repeat(mut self, repetitions: u32) -> Self {
        self.raw = self.raw.repeat(repetitions);
        self
    }

    /// Makes the [`Animation`] repeat forever.
    pub fn repeat_forever(mut self) -> Self {
        self.raw = self.raw.repeat_forever();
        self
    }

    /// Makes the [`Animation`] automatically reverse when repeating.
    pub fn auto_reverse(mut self) -> Self {
        self.raw = self.raw.auto_reverse();
        self
    }

    /// Transitions the [`Animation`] from its current state to the given new state
    /// at the given time.
    pub fn go(mut self, new_state: T, at: Instant) -> Self {
        self.go_mut(new_state, at);
        self
    }

    /// Transitions the [`Animation`] from its current state to the given new state
    /// at the given time, by reference.
    pub fn go_mut(&mut self, new_state: T, at: Instant) {
        self.raw.transition(new_state, at);
    }

    /// Returns true if the [`Animation`] is currently in progress.
    ///
    /// An [`Animation`] is in progress when it is transitioning to a different state.
    pub fn is_animating(&self, at: Instant) -> bool {
        self.raw.in_progress(at)
    }

    /// Projects the [`Animation`] into an interpolated value at the given [`Instant`]; using the
    /// closure provided to calculate the different keyframes of interpolated values.
    ///
    /// If the [`Animation`] state is a `bool`, you can use the simpler [`interpolate`] method.
    ///
    /// [`interpolate`]: Animation::interpolate
    pub fn interpolate_with<I>(&self, f: impl Fn(T) -> I, at: Instant) -> I
    where
        I: Interpolable,
    {
        self.raw.animate(f, at)
    }

    /// Returns the current state of the [`Animation`].
    pub fn value(&self) -> T {
        self.raw.value
    }
}

impl Animation<f32> {
    /// Projects the [`Animation`] into an interpolated value at the given [`Instant`].
    pub fn interpolate(&self, at: Instant) -> f32 {
        self.interpolate_with(std::convert::identity, at)
    }
}

impl Animation<bool> {
    /// Projects the [`Animation`] into an interpolated value at the given [`Instant`]; using the
    /// `start` and `end` values as the origin and destination keyframes.
    pub fn interpolate<I>(&self, start: I, end: I, at: Instant) -> I
    where
        I: Interpolable + Clone,
    {
        self.raw.animate_bool(start, end, at)
    }

    /// Returns the remaining [`Duration`] of the [`Animation`].
    pub fn remaining(&self, at: Instant) -> Duration {
        Duration::from_secs_f32(self.interpolate(self.duration.as_secs_f32(), 0.0, at))
    }
}
