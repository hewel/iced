//! Isolate a group of drawing commands and retain its painted pixels.
use crate::{Point, Rectangle, Transformation};
use std::sync::{Arc, Weak};

/// An opaque slot for the last pixels painted into a group by a renderer.
///
/// Cloning shares the slot. No widget state or input handlers are retained.
/// Dropping the last handle allows the renderer to release the stored pixels.
#[derive(Debug, Default, Clone)]
pub struct Snapshot(Arc<()>);

impl Snapshot {
    /// Weak identity for renderer-local caches.
    pub fn token(&self) -> Weak<()> {
        Arc::downgrade(&self.0)
    }
}

/// An ordered compositing operation. Groups may be nested.
#[derive(Debug, Clone)]
pub enum Group {
    /// Start drawing onto a transparent surface.
    Begin,
    /// Composite the isolated surface over its parent.
    End {
        /// Region to composite, in logical pixels.
        bounds: Rectangle,
        /// Corner radius of the clip.
        radius: f32,
        /// Opacity applied once after all children have painted.
        opacity: f32,
        /// Optionally retain the isolated pixels before applying opacity.
        snapshot: Option<Snapshot>,
    },
    /// Draw pixels retained by a previous [`Group::End`] on this renderer.
    Paint {
        /// Stored paint.
        snapshot: Snapshot,
        /// New top-left corner.
        position: Point,
        /// Opacity of the retained group.
        opacity: f32,
    },
}

impl Group {
    /// Resolves the operation in the coordinate space of the target.
    pub fn transform(self, transform: Transformation) -> Self {
        match self {
            Self::Begin => Self::Begin,
            Self::End {
                bounds,
                radius,
                opacity,
                snapshot,
            } => Self::End {
                bounds: bounds * transform,
                radius: (radius * transform.scale_factor()).max(0.0),
                opacity: opacity.clamp(0.0, 1.0),
                snapshot,
            },
            Self::Paint {
                snapshot,
                position,
                opacity,
            } => Self::Paint {
                snapshot,
                position: position * transform,
                opacity: opacity.clamp(0.0, 1.0),
            },
        }
    }
}
