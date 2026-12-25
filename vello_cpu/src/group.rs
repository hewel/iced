use crate::core::renderer::Group;
use crate::core::{Rectangle, Size};
use crate::graphics::group::{Region, Snapshots};

#[derive(Default)]
pub struct Groups {
    snapshots: Snapshots<Vec<u8>>,
    surfaces: Vec<Vec<u8>>,
    depth: usize,
    peak: usize,
}

impl Groups {
    pub fn trim(&mut self) {
        self.snapshots.trim();
        self.surfaces.truncate(self.peak);
        self.peak = 0;
    }

    pub fn pixels<'a>(&'a mut self, root: &'a mut [u8]) -> &'a mut [u8] {
        self.surfaces[..self.depth]
            .last_mut()
            .map_or(root, Vec::as_mut_slice)
    }

    pub fn apply(&mut self, op: Group, root: &mut [u8], size: Size<u32>, clip: Rectangle) {
        let screen = Rectangle::from(Rectangle::with_size(size));
        let clip = screen.intersection(&clip).unwrap_or_default();
        let stride = size.width as usize * 4;
        match op {
            Group::Begin => {
                if self.depth == self.surfaces.len() {
                    self.surfaces.push(Vec::new());
                }
                let surface = &mut self.surfaces[self.depth];
                surface.resize(root.len(), 0);
                surface.fill(0);
                self.depth += 1;
                self.peak = self.peak.max(self.depth);
            }
            Group::End {
                bounds,
                opacity,
                radius,
                snapshot,
            } => {
                self.depth = self.depth.checked_sub(1).expect("unbalanced group");
                let Some(region) = Region::new(bounds, radius, clip) else {
                    return;
                };
                let (parents, children) = self.surfaces.split_at_mut(self.depth);
                let dest = parents.last_mut().map_or(root, Vec::as_mut_slice);
                let pixels = region.pixels;
                let start = pixels.y as usize * stride + pixels.x as usize * 4;
                let source = &children[0][start..];
                if let Some(id) = snapshot {
                    let row = pixels.width as usize * 4;
                    let saved = self
                        .snapshots
                        .store(&id, region, || vec![0; row * pixels.height as usize]);
                    for (out, input) in saved.chunks_exact_mut(row).zip(source.chunks(stride)) {
                        out.copy_from_slice(&input[..row]);
                    }
                }
                composite(
                    dest,
                    stride,
                    source,
                    stride,
                    pixels.into(),
                    bounds,
                    radius,
                    opacity,
                    clip,
                );
            }
            Group::Paint {
                snapshot,
                position,
                opacity,
            } => {
                if let Some((region, paint)) = self.snapshots.get(&snapshot) {
                    let (pixels, bounds) = region.translated(position);
                    let dest = self.surfaces[..self.depth]
                        .last_mut()
                        .map_or(root, Vec::as_mut_slice);
                    composite(
                        dest,
                        stride,
                        paint,
                        region.pixels.width as usize * 4,
                        pixels,
                        bounds,
                        region.radius,
                        opacity,
                        clip,
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn composite(
    dest: &mut [u8],
    stride: usize,
    source: &[u8],
    source_stride: usize,
    pixels: Rectangle,
    bounds: Rectangle,
    radius: f32,
    opacity: f32,
    clip: Rectangle,
) {
    let Some(area) = pixels.intersection(&clip).and_then(Rectangle::snap) else {
        return;
    };
    if opacity <= 0.0 {
        return;
    }
    for y in area.y..area.y + area.height {
        let row = (y as f32 - pixels.y) as usize * source_stride;
        for x in area.x..area.x + area.width {
            let offset = row + (x as f32 - pixels.x) as usize * 4;
            let src = &source[offset..offset + 4];
            if src[3] == 0 {
                continue;
            }
            let alpha = if radius > 0.0 {
                let dx = ((x as f32 + 0.5 - bounds.center_x()).abs() - bounds.width * 0.5 + radius)
                    .max(0.0);
                let dy = ((y as f32 + 0.5 - bounds.center_y()).abs() - bounds.height * 0.5
                    + radius)
                    .max(0.0);
                opacity * (radius + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0)
            } else {
                opacity
            };
            let rest = 1.0 - f32::from(src[3]) * alpha / 255.0;
            let index = y as usize * stride + x as usize * 4;
            for (to, from) in dest[index..index + 4].iter_mut().zip(src) {
                *to = (f32::from(*from) * alpha + f32::from(*to) * rest).round() as u8;
            }
        }
    }
}
