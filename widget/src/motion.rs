//! Spring motion, layout projection and keyed replacement.
//!
//! [`motion`] animates a stable widget's geometry. [`replace`] also discards
//! the previous child when its key changes, keeping only its painted pixels.
//! Wrap participants in [`motion_config`] to tune physics or disable motion
//! for a whole subtree. Frames use iced's regular window redraws.
//!
//! ```
//! use iced_widget::{button, motion_config, replace, Widget};
//! use iced_widget::motion::{Mode, Layout};
//!
//! fn page(selected: bool, reduced: bool) -> impl Widget<bool> {
//!     let label = if selected { "Close details" } else { "Details" };
//!     motion_config(
//!         replace(selected, button(label).on_press(!selected))
//!             .mode(Mode::Slide)
//!             .layout(Layout::Size)
//!     ).reduced_motion(reduced)
//! }
//! ```
mod projection;
mod shared;

pub use crate::core::animation::spring::Physics;
use crate::core::animation::{self, Spring};
use crate::core::layout::{self, Layout as Bounds};
use crate::core::renderer::{self, Group, Snapshot};
use crate::core::time::{Duration, Instant, milliseconds};
use crate::core::widget::{self, Id, Operation, Tree, tree};
use crate::core::{
    self, Event, Length, Rectangle, Shell, Size, Vector, Widget, mouse, overlay, window,
};
use crate::transition::Transition;
use projection::Projection;
use std::cell::OnceCell;
use std::hash::{DefaultHasher, Hash, Hasher};

/// Which changes to the allocated rectangle are animated.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Use the new rectangle immediately.
    None,
    /// Animate the origin only.
    Position,
    /// Animate the dimensions only.
    Size,
    /// Animate the origin and dimensions.
    #[default]
    Both,
}

/// How a keyed replacement reveals the new content.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Crossfade the two pages.
    #[default]
    Fade,
    /// Fade out the old page before fading in the new one.
    FadeThrough,
    /// Crossfade while moving both pages in the chosen direction.
    Slide,
    /// Replace content immediately, independently of layout motion.
    Instant,
}

/// Direction of travel of a sliding page.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Towards the left.
    #[default]
    Left,
    /// Towards the right.
    Right,
    /// Towards the top.
    Up,
    /// Towards the bottom.
    Down,
}

/// Follows a numeric target, rebuilding only the animated view on each frame.
/// Starts at the first target. For a custom initial position use
/// [`crate::transition()`] with [`Spring::initial`].
pub fn spring<'a, Message, W>(
    target: f32,
    view: impl Fn(f32) -> W + 'a,
) -> Transition<'a, Message, W, Spring> {
    Transition::new(
        move || Spring::new(target),
        target,
        move |spring, _| view(spring.value()),
    )
}

/// Animates changes to the position and size of a stable widget.
pub fn motion<'a, Message, W>(content: W) -> Motion<'a, Message, W> {
    Motion {
        content,
        layout: Layout::Both,
        key: None,
        identity: 0,
        id: None,
        widget_id: None,
        group: false,
        spring: None,
        reduced_motion: None,
        mode: Mode::Fade,
        duration: milliseconds(200),
        direction: Direction::Left,
        distance: 24.0,
        radius: 0.0,
        opacity: 1.0,
        translation: Vector::ZERO,
        on_finish: None,
    }
}

/// Replaces the live child on a key change. Only its last paint can outlive it.
/// The default effect is a 200 ms crossfade. Geometry is animated independently.
pub fn replace<'a, Message, W>(key: impl Hash, content: W) -> Motion<'a, Message, W> {
    Motion {
        key: Some(hash(key)),
        ..motion(content)
    }
}

/// Provides inherited motion preferences without projecting the wrapper.
pub fn motion_config<'a, Message, W>(content: W) -> Motion<'a, Message, W> {
    motion(content).layout(Layout::None)
}

/// Scopes shared [layout IDs](Motion::layout_id) to this subtree and window.
///
/// Use one occurrence per ID. Ambiguous IDs never transfer geometry.
pub fn layout_group<'a, Message, W>(content: W) -> Motion<'a, Message, W> {
    Motion {
        group: true,
        ..motion_config(content)
    }
}

fn hash(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// A stable slot whose layout and painted contents can animate independently.
pub struct Motion<'a, Message, W> {
    content: W,
    layout: Layout,
    key: Option<u64>,
    identity: u64,
    id: Option<Id>,
    widget_id: Option<Id>,
    group: bool,
    spring: Option<Physics>,
    reduced_motion: Option<bool>,
    mode: Mode,
    duration: Duration,
    direction: Direction,
    distance: f32,
    radius: f32,
    opacity: f32,
    translation: Vector,
    on_finish: Option<Box<dyn Fn() -> Message + 'a>>,
}

impl<'a, Message, W> Motion<'a, Message, W> {
    /// Selects the changes that should animate after layout.
    pub fn layout(mut self, layout: Layout) -> Self {
        self.layout = layout;
        self
    }

    /// Changing this key forgets the old geometry without remounting the child.
    pub fn layout_key(mut self, key: impl Hash) -> Self {
        self.identity = hash(key);
        self
    }

    /// Identifies the slot for [`is_animating`]. Independent of its shared layout ID.
    pub fn id(mut self, id: impl Into<Id>) -> Self {
        self.widget_id = Some(id.into());
        self
    }

    /// Shares geometry across replacements inside the nearest [`layout_group`].
    pub fn layout_id(mut self, id: impl Into<Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Overrides the physics of this slot and descendant springs.
    pub fn spring(mut self, physics: Physics) -> Self {
        assert!(
            physics.is_valid(),
            "spring parameters must be finite and positive"
        );
        self.spring = Some(physics);
        self
    }

    /// Overrides the inherited preference. When true, settle on the next
    /// redraw without scheduling more frames. Supply the application's
    /// accessibility preference at the outermost scope.
    pub fn reduced_motion(mut self, reduced: bool) -> Self {
        self.reduced_motion = Some(reduced);
        self
    }

    /// Sets the replacement effect.
    pub fn mode(mut self, mode: Mode) -> Self {
        self.mode = mode;
        self
    }

    /// Sets the replacement duration. Zero is equivalent to [`Mode::Instant`].
    pub fn duration(mut self, duration: Duration) -> Self {
        self.duration = duration;
        self
    }

    /// Sets the direction of travel for [`Mode::Slide`].
    pub fn direction(mut self, direction: Direction) -> Self {
        self.direction = direction;
        self
    }

    /// Sets the travel distance in logical pixels (default 24).
    pub fn distance(mut self, distance: f32) -> Self {
        assert!(distance.is_finite() && distance >= 0.0);
        self.distance = distance;
        self
    }

    /// Rounds the clip of the presented frame in logical pixels.
    pub fn radius(mut self, radius: f32) -> Self {
        assert!(radius.is_finite() && radius >= 0.0);
        self.radius = radius;
        self
    }

    /// Sets opacity for the entire composited subtree.
    pub fn opacity(mut self, opacity: f32) -> Self {
        assert!(opacity.is_finite());
        self.opacity = opacity.clamp(0.0, 1.0);
        self
    }

    /// Offsets painting and hit testing independently of layout motion.
    pub fn translate(mut self, offset: Vector) -> Self {
        assert!(offset.x.is_finite() && offset.y.is_finite());
        self.translation = offset;
        self
    }

    /// Emits a message once both geometry and content have settled.
    pub fn on_finish(mut self, message: Message) -> Self
    where
        Message: Clone + 'a,
    {
        self.on_finish = Some(Box::new(move || message.clone()));
        self
    }

    fn policy(&self, inherited: animation::Motion) -> animation::Motion {
        animation::Motion {
            spring: self.spring.or(inherited.spring),
            reduced_motion: self.reduced_motion.unwrap_or(inherited.reduced_motion),
            ..inherited
        }
    }
}

#[derive(Default)]
struct State {
    identity: u64,
    key: Option<u64>,
    id: Option<Id>,
    projection: Option<Box<Projection>>,
    group: bool,
    slot: Option<Box<shared::Slot>>,
    shared: Option<shared::Participant>,
    paint: OnceCell<Snapshot>,
    outgoing: Option<Snapshot>,
    started: Option<Instant>,
    progress: f32,
    active: bool,
    slide: Vector,
}

struct Frame {
    bounds: Rectangle,
    incoming: Vector,
    outgoing: Vector,
    alpha: f32,
    old_alpha: f32,
    clip: bool,
    radius: f32,
}

impl Frame {
    fn content(&self, layout: Bounds) -> Bounds {
        layout
            .resize(self.bounds.size())
            .move_to(self.bounds.position() + self.incoming)
    }

    fn viewport(&self, viewport: &Rectangle) -> Rectangle {
        if self.clip {
            viewport.intersection(&self.bounds).unwrap_or_default()
        } else {
            *viewport
        }
    }

    fn cursor(&self, cursor: mouse::Cursor, viewport: Rectangle) -> mouse::Cursor {
        if self.alpha <= 0.0 || !cursor.is_over(viewport) {
            return cursor.obstruct();
        }
        if self.radius > 0.0
            && let Some(p) = cursor.position()
        {
            let r = self
                .radius
                .min(self.bounds.width.min(self.bounds.height) * 0.5);
            let dx = ((p.x - self.bounds.center_x()).abs() - self.bounds.width * 0.5 + r).max(0.0);
            let dy = ((p.y - self.bounds.center_y()).abs() - self.bounds.height * 0.5 + r).max(0.0);
            if dx * dx + dy * dy > r * r {
                return cursor.obstruct();
            }
        }
        cursor
    }
}

impl<Message, W> Motion<'_, Message, W> {
    fn advance(
        &self,
        state: &mut State,
        now: Instant,
        bounds: Rectangle,
        policy: animation::Motion,
    ) {
        if policy.reduced_motion || self.layout == Layout::None {
            state.projection = None;
        } else {
            let projection = state
                .projection
                .get_or_insert_with(|| Box::new(Projection::new(bounds, now)));
            projection.advance(bounds, self.layout, policy.spring.unwrap_or_default(), now);
        }
        if state.outgoing.is_some() {
            let start = *state.started.get_or_insert(now);
            state.progress =
                if policy.reduced_motion || self.mode == Mode::Instant || self.duration.is_zero() {
                    1.0
                } else {
                    (now.saturating_duration_since(start).as_secs_f32()
                        / self.duration.as_secs_f32())
                    .min(1.0)
                };
            if state.progress >= 1.0 {
                state.outgoing = None;
                state.started = None;
                if let Some(slot) = &mut state.slot {
                    slot.settle();
                }
            }
        }
        state.active =
            state.outgoing.is_some() || state.projection.as_ref().is_some_and(|p| p.moving());
    }

    fn frame(&self, state: &State, layout: Bounds) -> Frame {
        let mut offset = self.translation - state.slide;
        let mut size = layout.size();
        if let Some(projection) = &state.projection {
            offset += projection.offset();
            size = projection.size();
        }
        let progress = state.progress;
        let (alpha, old_alpha) = match self.mode {
            Mode::Fade | Mode::Slide => (progress, 1.0 - progress),
            Mode::FadeThrough => (
                (progress * 2.0 - 1.0).max(0.0),
                (1.0 - progress * 2.0).max(0.0),
            ),
            Mode::Instant => (1.0, 0.0),
        };
        let travel = if self.mode == Mode::Slide {
            match self.direction {
                Direction::Left => Vector::new(-self.distance, 0.0),
                Direction::Right => Vector::new(self.distance, 0.0),
                Direction::Up => Vector::new(0.0, -self.distance),
                Direction::Down => Vector::new(0.0, self.distance),
            }
        } else {
            Vector::ZERO
        };
        Frame {
            bounds: Rectangle::new(layout.position() + offset, size),
            incoming: travel * (progress - 1.0),
            outgoing: travel * progress,
            alpha,
            old_alpha,
            clip: self.key.is_some()
                || self.radius > 0.0
                || self.opacity < 1.0
                || size != layout.size(),
            radius: self.radius,
        }
    }
}

impl<Message, W> widget::Meta for Motion<'_, Message, W> {}

impl<Message, Theme, Renderer, W> Widget<Message, Theme, Renderer> for Motion<'_, Message, W>
where
    Renderer: core::Renderer,
    W: Widget<Message, Theme, Renderer>,
{
    fn size(&self) -> Size<Length> {
        self.content.size()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            identity: self.identity,
            key: self.key,
            progress: 1.0,
            ..State::default()
        })
    }

    fn diff(&mut self, tree: &mut Tree) {
        let origins = if self.group {
            tree.children.first().map(shared::origins)
        } else {
            None
        };
        let state = tree.state.downcast_mut::<State>();
        if state.identity != self.identity || state.id != self.id {
            state.projection = None;
        }
        state.identity = self.identity;
        state.id = self.id.clone().filter(|_| self.layout != Layout::None);
        state.shared = None;
        state.group = self.group;
        if state.key != self.key {
            // The old owner, focus and input handlers die here. A second
            // interruption uses the last composite, not a stack of old views.
            tree.children.clear();
            let paint = state.paint.take();
            state.outgoing = if self.key.is_some()
                && state.key.is_some()
                && self.mode != Mode::Instant
                && !self.duration.is_zero()
            {
                if paint.is_some()
                    && let Some(slot) = &mut state.slot
                {
                    slot.retire();
                }
                paint.or_else(|| state.outgoing.take())
            } else {
                None
            };
            state.key = self.key;
            state.started = None;
            state.progress = if state.outgoing.is_some() { 0.0 } else { 1.0 };
            if state.outgoing.is_none() {
                state.slot = None;
            }
        }
        tree.diff_children(std::slice::from_mut(&mut self.content));
        if self.group {
            shared::connect(&mut tree.children[0], origins.unwrap_or_default());
        }
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) {
        let child = &mut tree.children[0];
        self.content.layout(child, renderer, limits);
        tree.size = child.size;
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Bounds,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let mut policy = self.policy(shell.motion());
        state.slide = if state.shared.as_ref().is_some_and(|s| s.paired) {
            policy.slide
        } else {
            Vector::ZERO
        };
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            let was_active = state.active;
            self.advance(state, *now, layout.bounds() - policy.origin, policy);
            if state.active {
                shell.request_redraw();
            } else if was_active && let Some(on_finish) = &self.on_finish {
                shell.publish(on_finish());
            }
        }
        let frame = self.frame(state, layout);
        let viewport = frame.viewport(viewport);
        let cursor = if self.opacity > 0.0 {
            frame.cursor(cursor, viewport)
        } else {
            cursor.obstruct()
        };
        let child = frame.content(layout);
        // Pass the same presented layout to input, drawing, and overlays.
        // Descendants animate locally so ancestor travel is applied once.
        if matches!(self.layout, Layout::Both | Layout::Position) {
            policy.origin = child.position() - core::Point::ORIGIN;
        } else {
            policy.origin += child.position() - layout.position();
        }
        policy.slide += frame.incoming - state.slide;
        let previous = shell.replace_motion(policy);
        self.content.update(
            &mut tree.children[0],
            event,
            child,
            cursor,
            renderer,
            shell,
            &viewport,
        );
        let _ = shell.replace_motion(previous);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Bounds,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let frame = self.frame(state, layout);
        let viewport = frame.viewport(viewport);
        if viewport.width <= 0.0 || viewport.height <= 0.0 || self.opacity <= 0.0 {
            return;
        }
        let paint = (self.key.is_some() || state.shared.is_some())
            .then(|| state.paint.get_or_init(Snapshot::default));
        let isolate = paint.is_some() || self.opacity < 1.0 || self.radius > 0.0;
        if isolate {
            renderer.group(Group::Begin);
        } else if frame.clip {
            renderer.start_layer(viewport);
        }
        if let Some(old) = &state.outgoing {
            renderer.group(Group::Paint {
                snapshot: old.clone(),
                position: frame.bounds.position() + frame.outgoing,
                opacity: frame.old_alpha,
            });
        }
        if let Some(slot) = &state.slot {
            slot.begin(renderer, &frame);
        }
        if frame.alpha < 1.0 {
            renderer.group(Group::Begin);
        }
        self.content.draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            frame.content(layout),
            frame.cursor(cursor, viewport),
            &viewport,
        );
        if frame.alpha < 1.0 {
            renderer.group(Group::End {
                bounds: frame.bounds,
                radius: 0.0,
                opacity: frame.alpha,
                snapshot: None,
            });
        }
        if isolate {
            renderer.group(Group::End {
                bounds: frame.bounds,
                radius: self.radius,
                opacity: if state.shared.is_some() {
                    0.0
                } else {
                    self.opacity
                },
                snapshot: paint.cloned(),
            });
        } else if frame.clip {
            renderer.end_layer();
        }
        // Paint shared participants once above the replacing slot. They
        // never become part of an outgoing page's retained pixels.
        if let (Some(shared), Some(paint), Some(id)) = (&state.shared, paint, &state.id) {
            shared.save(id, paint, frame.bounds.position(), self.opacity);
        }
        if let Some(slot) = &state.slot {
            slot.finish(renderer, &frame, self.opacity);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Bounds,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let frame = self.frame(tree.state.downcast_ref(), layout);
        let viewport = frame.viewport(viewport);
        if self.opacity <= 0.0 {
            return mouse::Interaction::None;
        }
        self.content.mouse_interaction(
            &tree.children[0],
            frame.content(layout),
            frame.cursor(cursor, viewport),
            &viewport,
            renderer,
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Bounds,
        viewport: &Rectangle,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let frame = self.frame(state, layout);
        operation.custom(
            self.widget_id.as_ref(),
            frame.bounds,
            &mut Active(state.active),
        );
        self.content.operate(
            &mut tree.children[0],
            frame.content(layout),
            &frame.viewport(viewport),
            renderer,
            operation,
        );
    }

    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Bounds,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
        window: Size,
    ) -> Vec<overlay::Element<'a, Message, Theme, Renderer>> {
        let frame = self.frame(tree.state.downcast_ref(), layout);
        if frame.alpha <= 0.0 || self.opacity <= 0.0 {
            return Vec::new();
        }
        self.content.overlay(
            &mut tree.children[0],
            frame.content(layout),
            renderer,
            &frame.viewport(viewport),
            translation,
            window,
        )
    }
}

pub(crate) struct Active(pub bool);

/// Queries whether a motion slot, spring, or [`crate::transition()`] with this
/// widget ID was active at its last redraw. A missing widget returns false.
pub fn is_animating(id: impl Into<Id>) -> iced_runtime::Task<bool> {
    iced_runtime::task::widget(is_animating_raw(id.into()))
}

/// Returns the widget operation underlying [`is_animating`].
pub fn is_animating_raw(id: impl Into<Id>) -> impl Operation<bool> {
    struct Query(Id, bool);

    impl Operation<bool> for Query {
        fn traverse(&mut self, visit: &mut dyn FnMut(&mut dyn Operation<bool>)) {
            visit(self);
        }

        fn custom(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn std::any::Any) {
            if id == Some(&self.0)
                && let Some(Active(active)) = state.downcast_ref()
            {
                self.1 |= active;
            }
        }

        fn finish(&self) -> widget::operation::Outcome<bool> {
            widget::operation::Outcome::Some(self.1)
        }
    }

    Query(id.into(), false)
}
