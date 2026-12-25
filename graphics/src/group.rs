//! Shared bookkeeping for isolated, premultiplied drawing groups.
use crate::core::renderer::Snapshot;
use crate::core::{Point, Rectangle, Vector};

use std::collections::HashMap;
use std::sync::Weak;

/// The physical region retained for a group, possibly cropped by the viewport.
#[derive(Clone, Copy, Debug)]
pub struct Region {
    /// Pixels in the original render target.
    pub pixels: Rectangle<u32>,
    /// Full frame before cropping.
    pub bounds: Rectangle,
    /// Uniform clip radius in physical pixels.
    pub radius: f32,
}

impl Region {
    /// Clips a group to the visible target before allocating storage.
    pub fn new(bounds: Rectangle, radius: f32, clip: Rectangle) -> Option<Self> {
        let pixels = bounds.intersection(&clip)?.snap()?;
        Some(Self {
            pixels,
            bounds,
            radius: radius.min(bounds.width.min(bounds.height) * 0.5),
        })
    }

    /// Places the cropped paint at a new origin, keeping its original dimensions.
    pub fn translated(self, position: Point) -> (Rectangle, Rectangle) {
        let delta = position - self.bounds.position();
        let offset = Vector::new(delta.x.round(), delta.y.round());
        (Rectangle::from(self.pixels) + offset, self.bounds + offset)
    }
}

/// Captured pixels belong to one renderer, even if the widget moves to a new surface.
pub struct Snapshots<T>(HashMap<usize, (Weak<()>, Region, T)>);

impl<T> Default for Snapshots<T> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<T> Snapshots<T> {
    /// Stores a capture, reusing the allocation when the dimensions match.
    pub fn store(&mut self, id: &Snapshot, region: Region, create: impl FnOnce() -> T) -> &mut T {
        use std::collections::hash_map::Entry;
        let token = id.token();
        // The weak handle keeps this address unique until the cache entry is removed.
        let entry = match self.0.entry(token.as_ptr() as usize) {
            Entry::Occupied(entry) => {
                let slot = entry.into_mut();
                if slot.1.pixels.size() != region.pixels.size() {
                    slot.2 = create();
                }
                slot.1 = region;
                slot
            }
            Entry::Vacant(entry) => entry.insert((token, region, create())),
        };
        &mut entry.2
    }

    /// Returns the latest visible capture.
    pub fn get(&self, id: &Snapshot) -> Option<(Region, &T)> {
        self.0
            .get(&(id.token().as_ptr() as usize))
            .map(|(_, region, paint)| (*region, paint))
    }

    /// Releases paint whose owner has gone away.
    pub fn trim(&mut self) {
        self.0.retain(|_, (token, _, _)| token.strong_count() != 0);
    }
}
