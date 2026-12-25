use super::{Layout, Physics};
use crate::core::animation::Spring;
use crate::core::time::Instant;
use crate::core::{Rectangle, Size, Vector};

#[derive(Clone)]
pub(super) struct Projection {
    axes: [Spring; 4],
    last: Instant,
}

impl Projection {
    pub fn new(bounds: Rectangle, now: Instant) -> Self {
        Self {
            axes: coordinates(bounds).map(Spring::new),
            last: now,
        }
    }

    pub fn advance(&mut self, bounds: Rectangle, mode: Layout, physics: Physics, now: Instant) {
        for (i, (spring, target)) in self.axes.iter_mut().zip(coordinates(bounds)).enumerate() {
            let animate = match mode {
                Layout::Both => true,
                Layout::Position => i < 2,
                Layout::Size => i >= 2,
                Layout::None => false,
            };
            if !animate {
                *spring = Spring::new(target);
                continue;
            }
            let was_moving = !spring.settled();
            spring.configure(physics);
            spring.retarget(target);
            // A change from rest presents the old frame before moving. In
            // flight, retargeting keeps advancing at the current velocity.
            if was_moving && now > self.last {
                let _ = spring.tick(now);
            }
        }
        self.last = self.last.max(now);
    }

    pub fn moving(&self) -> bool {
        self.axes.iter().any(|spring| !spring.settled())
    }

    pub fn offset(&self) -> Vector {
        let [x, y, _, _] = &self.axes;
        Vector::new(x.value() - x.target(), y.value() - y.target())
    }

    pub fn size(&self) -> Size {
        Size::new(self.axes[2].value().max(0.0), self.axes[3].value().max(0.0))
    }
}

fn coordinates(bounds: Rectangle) -> [f32; 4] {
    [bounds.x, bounds.y, bounds.width, bounds.height]
}
