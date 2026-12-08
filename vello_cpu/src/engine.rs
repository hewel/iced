use crate::core::gradient;
use crate::core::renderer::Quad;
use crate::core::{Background, Color, Gradient, Point, Rectangle, Size, Transformation, Vector};
use crate::graphics::shape::{self, RoundedRectangle};

/// Alignment-safe mutable view over a premultiplied BGRA pixel buffer.
pub(crate) struct PixelTarget<'a> {
    width: u32,
    height: u32,
    bytes: &'a mut [u8],
}

impl<'a> PixelTarget<'a> {
    pub(crate) fn new(width: u32, height: u32, bytes: &'a mut [u8]) -> Self {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .expect("Pixel target dimensions must not overflow");
        assert_eq!(
            bytes.len(),
            expected,
            "Pixel target buffer length must match dimensions"
        );
        Self {
            width,
            height,
            bytes,
        }
    }

    #[inline]
    pub(crate) fn width(&self) -> u32 {
        self.width
    }

    #[inline]
    pub(crate) fn height(&self) -> u32 {
        self.height
    }

    #[inline]
    pub(crate) fn pixels(&self) -> &[[u8; 4]] {
        self.bytes.as_chunks::<4>().0
    }

    #[inline]
    pub(crate) fn pixels_mut(&mut self) -> &mut [[u8; 4]] {
        self.bytes.as_chunks_mut::<4>().0
    }

    #[inline]
    pub(crate) fn as_bytes_mut(&mut self) -> &mut [u8] {
        self.bytes
    }
}

/// Immutable view over a premultiplied BGRA pixel buffer.
#[derive(Clone, Copy)]
pub(crate) struct PixelRef<'a> {
    width: u32,
    height: u32,
    pixels: &'a [[u8; 4]],
}

impl<'a> PixelRef<'a> {
    pub(crate) fn from_u32_slice(width: u32, height: u32, pixels: &'a [u32]) -> Self {
        let expected = (width as usize)
            .checked_mul(height as usize)
            .expect("Pixel source dimensions must not overflow");
        assert_eq!(
            pixels.len(),
            expected,
            "Pixel source length must match dimensions"
        );
        Self {
            width,
            height,
            pixels: bytemuck::cast_slice(pixels),
        }
    }

    #[inline]
    pub(crate) fn width(&self) -> u32 {
        self.width
    }

    #[inline]
    pub(crate) fn height(&self) -> u32 {
        self.height
    }

    #[inline]
    pub(crate) fn pixels(&self) -> &'a [[u8; 4]] {
        self.pixels
    }
}

/// Replaces all pixels inside `damage` with the premultiplied BGRA background color.
pub(crate) fn fill_background(
    target: &mut PixelTarget<'_>,
    damage: &[softbuffer::Rect],
    background: Color,
) {
    let color = premultiplied_bgra_u8(background);
    let width = target.width();
    let height = target.height();
    let stride = width as usize;
    let pixels = target.pixels_mut();

    for y in 0..height {
        for_each_damage_span(y, 0, width, damage, |start, end| {
            let row = y as usize * stride;
            pixels[row + start as usize..row + end as usize].fill(color);
        });
    }
}

/// Computes the exact non-AA half-open physical pixel bounds `[left, top, right, bottom)`
/// whose pixel centers `(x + 0.5, y + 0.5)` lie within `clip` and the viewport.
pub(crate) fn clip_pixel_bounds(clip: Rectangle, width: u32, height: u32) -> Option<[u32; 4]> {
    let clipped = clip.intersection(&Rectangle::with_size(Size::new(
        width as f32,
        height as f32,
    )))?;
    let left = (clipped.x - 0.5).ceil().max(0.0) as u32;
    let top = (clipped.y - 0.5).ceil().max(0.0) as u32;
    let right = (clipped.x + clipped.width - 0.5)
        .ceil()
        .clamp(0.0, width as f32) as u32;
    let bottom = (clipped.y + clipped.height - 0.5)
        .ceil()
        .clamp(0.0, height as f32) as u32;
    (right > left && bottom > top).then_some([left, top, right, bottom])
}

/// Computes the physical pixel ROI of `bounds` constrained by the exact non-AA `clip`
/// pixel membership and viewport dimensions.
pub(crate) fn clipped_roi(
    bounds: Rectangle,
    clip: Rectangle,
    width: u32,
    height: u32,
) -> Option<[u32; 4]> {
    let [cl, ct, cr, cb] = clip_pixel_bounds(clip, width, height)?;
    let [bl, bt, br, bb] = pixel_roi(bounds, clip, width, height)?;
    let left = cl.max(bl);
    let top = ct.max(bt);
    let right = cr.min(br);
    let bottom = cb.min(bb);
    (right > left && bottom > top).then_some([left, top, right, bottom])
}

/// Iterates over pairwise-disjoint horizontal spans `[start, end)` within `[left, right)`
/// that belong to the union of `damage` rectangles at scanline `y`.
pub(crate) fn for_each_damage_span(
    y: u32,
    left: u32,
    right: u32,
    damage: &[softbuffer::Rect],
    mut f: impl FnMut(u32, u32),
) {
    if left >= right || damage.is_empty() {
        return;
    }

    if damage.len() == 1 {
        let rect = damage[0];
        if y >= rect.y && y < rect.y.saturating_add(rect.height.get()) {
            let start = left.max(rect.x);
            let end = right.min(rect.x.saturating_add(rect.width.get()));
            if start < end {
                f(start, end);
            }
        }
        return;
    }

    let mut stack = [(0u32, 0u32); 16];
    let mut stack_len = 0usize;
    let mut heap: Vec<(u32, u32)> = Vec::new();

    for rect in damage {
        if y >= rect.y && y < rect.y.saturating_add(rect.height.get()) {
            let start = left.max(rect.x);
            let end = right.min(rect.x.saturating_add(rect.width.get()));
            if start < end {
                if heap.is_empty() && stack_len < stack.len() {
                    stack[stack_len] = (start, end);
                    stack_len += 1;
                } else {
                    if heap.is_empty() {
                        heap.extend_from_slice(&stack[..stack_len]);
                    }
                    heap.push((start, end));
                }
            }
        }
    }

    let spans: &mut [(u32, u32)] = if heap.is_empty() {
        &mut stack[..stack_len]
    } else {
        heap.as_mut_slice()
    };

    if spans.is_empty() {
        return;
    }

    spans.sort_unstable_by_key(|&(start, _)| start);
    let mut current = spans[0];
    for &(start, end) in &spans[1..] {
        if start <= current.1 {
            current.1 = current.1.max(end);
        } else {
            f(current.0, current.1);
            current = (start, end);
        }
    }
    f(current.0, current.1);
}

struct LinearGradient {
    start: Point,
    dx: f32,
    dy: f32,
    inv_len_sq: f32,
    stops: [(f32, [f32; 4]); 8],
    len: usize,
}

impl LinearGradient {
    fn new(linear: &gradient::Linear, bounds: Rectangle, transformation: Transformation) -> Self {
        let reference_bounds = linear
            .reference_bounds
            .map(|reference| reference * transformation)
            .unwrap_or(bounds);
        let (start, end) = reference_bounds.chord(linear.angle);
        let dx = end.x - start.x;
        let dy = end.y - start.y;
        let len_sq = dx * dx + dy * dy;

        let mut stops = [(0.0f32, [0.0f32; 4]); 8];
        let mut len = 0usize;
        for stop in linear.stops.into_iter().flatten() {
            stops[len] = (stop.offset, premultiplied(stop.color));
            len += 1;
        }
        if len == 0 {
            stops[0] = (0.0, premultiplied(Color::BLACK));
            len = 1;
        }
        stops[..len].sort_by(|a, b| a.0.total_cmp(&b.0));

        let inv_len_sq = if len_sq > 0.0 && len_sq.is_finite() {
            1.0 / len_sq
        } else {
            0.0
        };

        Self {
            start,
            dx,
            dy,
            inv_len_sq,
            stops,
            len,
        }
    }

    #[inline]
    fn sample(&self, point: Point) -> [f32; 4] {
        if self.inv_len_sq == 0.0 {
            return [0.0; 4];
        }
        let t = ((point.x - self.start.x) * self.dx + (point.y - self.start.y) * self.dy)
            * self.inv_len_sq;
        if t <= self.stops[0].0 || self.len == 1 {
            return self.stops[0].1;
        }
        let last = self.len - 1;
        if t >= self.stops[last].0 {
            return self.stops[last].1;
        }
        for i in 0..last {
            let (o0, c0) = self.stops[i];
            let (o1, c1) = self.stops[i + 1];
            if t <= o1 {
                let span = o1 - o0;
                let factor = if span > 0.0 {
                    ((t - o0) / span).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                return std::array::from_fn(|channel| {
                    c0[channel] + (c1[channel] - c0[channel]) * factor
                });
            }
        }
        self.stops[last].1
    }
}

/// Rasterizes a [`Quad`] with exact superellipse SDF corners, distance-scaled inside borders,
/// smoothstep shadows, and reference-bounds linear gradients into `target`.
pub(crate) fn draw_quad(
    quad: &Quad,
    background: &Background,
    transformation: Transformation,
    target: &mut PixelTarget<'_>,
    clip_bounds: Rectangle,
    damage: &[softbuffer::Rect],
) {
    let scale = transformation.scale_factor();
    let bounds = shape::snap(quad.bounds * transformation, quad.snap);
    let Some(frame) = RoundedRectangle::new(
        bounds,
        scaled_radius(quad.border.radius, scale),
        quad.border.smoothing,
    ) else {
        return;
    };
    let Some(envelope) = quad_envelope(quad, transformation) else {
        return;
    };
    let Some([left, top, right, bottom]) =
        clipped_roi(envelope, clip_bounds, target.width(), target.height())
    else {
        return;
    };

    let width = scaled_length(quad.border.width, scale).min(bounds.width.min(bounds.height) * 0.5);
    let saturated = width > 0.0 && width >= bounds.width.min(bounds.height) * 0.5;
    let border = premultiplied(quad.border.color);
    let shadow = premultiplied(quad.shadow.color);
    let offset = shadow_offset(quad.shadow.offset, scale);
    let blur = shadow_blur(quad.shadow.blur_radius, scale);

    let (solid, gradient) = match background {
        Background::Color(color) => (Some(premultiplied(*color)), None),
        Background::Gradient(Gradient::Linear(linear)) => (
            None,
            Some(LinearGradient::new(linear, bounds, transformation)),
        ),
    };

    let stride = target.width() as usize;
    let pixels = target.pixels_mut();

    // A rectangular solid's fully covered interior is a span, not a set
    // of distance queries. The remaining boundary still uses the same AA.
    let rectangular = <[f32; 4]>::from(quad.border.radius)
        .into_iter()
        .all(|radius| shape::normalize_length(radius) == 0.0);
    let interior_left = ((bounds.x + width + 0.5).ceil().max(0.0) as u32).clamp(left, right);
    let interior_right = ((bounds.x + bounds.width - width - 0.5).floor().max(0.0) as u32)
        .clamp(interior_left, right);

    for y in top..bottom {
        let interior = if rectangular
            && !saturated
            && solid.is_some()
            && y as f32 + 0.5 >= bounds.y + width + 0.5
            && y as f32 + 0.5 <= bounds.y + bounds.height - width - 0.5
        {
            interior_left..interior_right
        } else {
            left..left
        };

        for_each_damage_span(y, left, right, damage, |span_left, span_right| {
            let row = y as usize * stride;

            let fast_start = span_left.max(interior.start);
            let fast_end = span_right.min(interior.end);

            if fast_start < fast_end {
                if let Some(fill) = solid {
                    let slice = &mut pixels[row + fast_start as usize..row + fast_end as usize];
                    if fill[3] == 1.0 {
                        let mut color = [0u8; 4];
                        source_over(&mut color, fill);
                        slice.fill(color);
                    } else {
                        for dst in slice {
                            source_over(dst, fill);
                        }
                    }
                }
            }

            let left_end = if fast_start < fast_end {
                fast_start
            } else {
                span_right
            };
            let right_start = if fast_start < fast_end {
                fast_end
            } else {
                span_right
            };

            for x in (span_left..left_end).chain(right_start..span_right) {
                let point = Point::new(x as f32 + 0.5, y as f32 + 0.5);
                let distance = frame.distance(point);
                let outer = shape::coverage(distance);
                let inner = if saturated {
                    0.0
                } else {
                    shape::coverage(distance + width)
                };
                let border_coverage = (outer - inner).max(0.0);
                let fill = solid.unwrap_or_else(|| {
                    gradient
                        .as_ref()
                        .expect("Linear gradient field")
                        .sample(point)
                });
                let shadow_coverage = if shadow[3] > 0.0 && outer < 1.0 {
                    let distance = frame.distance(point - offset);
                    (if blur > 0.0 {
                        1.0 - smoothstep(-blur, blur, distance)
                    } else {
                        shape::coverage(distance)
                    }) * (1.0 - outer)
                } else {
                    0.0
                };
                let source = std::array::from_fn(|channel| {
                    fill[channel] * inner
                        + border[channel] * border_coverage
                        + shadow[channel] * shadow_coverage
                });
                source_over(&mut pixels[row + x as usize], source);
            }
        });
    }
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let x = ((x - a) / (b - a)).clamp(0.0, 1.0);

    x * x * (3.0 - 2.0 * x)
}

pub(crate) fn scaled_length(value: f32, scale: f32) -> f32 {
    (f64::from(shape::normalize_length(value)) * f64::from(scale)).clamp(0.0, f64::from(f32::MAX))
        as f32
}

pub(crate) fn scaled_radius(
    radius: crate::core::border::Radius,
    scale: f32,
) -> crate::core::border::Radius {
    let [top_left, top_right, bottom_right, bottom_left] =
        <[f32; 4]>::from(radius).map(|value| scaled_length(value, scale));
    crate::core::border::Radius {
        top_left,
        top_right,
        bottom_right,
        bottom_left,
    }
}

pub(crate) fn shadow_offset(offset: Vector, scale: f32) -> Vector {
    Vector::new(
        if offset.x.is_finite() {
            offset.x * scale
        } else {
            0.0
        },
        if offset.y.is_finite() {
            offset.y * scale
        } else {
            0.0
        },
    )
}

pub(crate) fn shadow_blur(blur: f32, scale: f32) -> f32 {
    if blur.is_finite() {
        scaled_length(blur, scale)
    } else {
        0.0
    }
}

pub(crate) fn quad_envelope(quad: &Quad, transformation: Transformation) -> Option<Rectangle> {
    let bounds = shape::snap(quad.bounds * transformation, quad.snap);
    let _ = RoundedRectangle::new(bounds, 0.0.into(), 0.0)?;
    let envelope = if quad.shadow.color.a > 0.0 {
        let scale = transformation.scale_factor();
        bounds.union(
            &(bounds + shadow_offset(quad.shadow.offset, scale))
                .expand(shadow_blur(quad.shadow.blur_radius, scale)),
        )
    } else {
        bounds
    };
    Some(envelope.expand(0.5))
}

pub(crate) fn image_envelope(
    bounds: Rectangle,
    frame: Rectangle,
    rotation: f32,
) -> Option<Rectangle> {
    let _ = RoundedRectangle::new(bounds, 0.0.into(), 0.0)?;
    let _ = RoundedRectangle::new(frame, 0.0.into(), 0.0)?;
    if !rotation.is_finite() {
        return None;
    }
    let (sin, cos) = rotation.sin_cos();
    let width = bounds.width * cos.abs() + bounds.height * sin.abs();
    let height = bounds.width * sin.abs() + bounds.height * cos.abs();
    Rectangle::new(
        Point::new(
            bounds.center_x() - width * 0.5,
            bounds.center_y() - height * 0.5,
        ),
        Size::new(width, height),
    )
    .expand(0.5)
    .intersection(&frame.expand(0.5))
}

pub(crate) fn pixel_roi(
    bounds: Rectangle,
    clip: Rectangle,
    width: u32,
    height: u32,
) -> Option<[u32; 4]> {
    let bounds = bounds
        .intersection(&clip)?
        .intersection(&Rectangle::with_size(Size::new(
            width as f32,
            height as f32,
        )))?;
    let left = bounds.x.floor().max(0.0) as u32;
    let top = bounds.y.floor().max(0.0) as u32;
    let right = (bounds.x + bounds.width).ceil().min(width as f32) as u32;
    let bottom = (bounds.y + bounds.height).ceil().min(height as f32) as u32;
    (right > left && bottom > top).then_some([left, top, right, bottom])
}

#[inline]
pub(crate) fn premultiplied(color: Color) -> [f32; 4] {
    [
        color.b * color.a,
        color.g * color.a,
        color.r * color.a,
        color.a,
    ]
}

#[inline]
pub(crate) fn premultiplied_bgra_u8(color: Color) -> [u8; 4] {
    let premul = crate::into_color(color).premultiply().to_rgba8();
    [premul.r, premul.g, premul.b, premul.a]
}

#[inline]
pub(crate) fn pixel_channels(pixel: [u8; 4]) -> [f32; 4] {
    pixel.map(|channel| f32::from(channel) / 255.0)
}

#[inline]
pub(crate) fn source_over(target: &mut [u8; 4], source: [f32; 4]) {
    let destination = pixel_channels(*target);
    let result: [u8; 4] = std::array::from_fn(|channel| {
        ((source[channel] + destination[channel] * (1.0 - source[3])).clamp(0.0, 1.0) * 255.0)
            .round() as u8
    });
    let alpha = result[3];
    *target = [
        result[0].min(alpha),
        result[1].min(alpha),
        result[2].min(alpha),
        alpha,
    ];
}
