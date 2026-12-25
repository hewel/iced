#![allow(missing_docs)]
#![allow(dead_code)]

use iced_graphics as graphics;
use iced_graphics::core;

mod blur;
mod engine;
mod group;
mod layer;
mod text;

#[cfg(feature = "image")]
mod raster;

#[cfg(feature = "svg")]
mod vector;

#[cfg(feature = "geometry")]
mod geometry;

use crate::core::backend;
use crate::core::gradient;
use crate::core::image;
use crate::core::renderer;
use crate::core::{Background, Color, Font, Point, Rectangle, Size, Transformation};
use crate::graphics::compositor;
use crate::graphics::mesh;
use crate::graphics::shape::RoundedRectangle;
use crate::graphics::text::{Editor, Paragraph};
use crate::graphics::{Shell, Text, Viewport};

use std::collections::VecDeque;
use std::num::NonZeroU32;

const ACCURACY: f64 = 0.1;

pub struct Renderer {
    settings: renderer::Settings,
    layers: layer::Stack,
    groups: group::Groups,
    scene_blur: blur::Scene,
    text: text::Pipeline,
    #[cfg(feature = "image")]
    raster: raster::Pipeline,
    #[cfg(feature = "svg")]
    vector: vector::Pipeline,
    scale: Option<renderer::Scale>,
}

impl Renderer {
    pub fn new(settings: renderer::Settings) -> Self {
        Self {
            settings,
            layers: layer::Stack::new(),
            groups: group::Groups::default(),
            scene_blur: blur::Scene::default(),
            text: text::Pipeline::new(),
            #[cfg(feature = "image")]
            raster: raster::Pipeline::new(),
            #[cfg(feature = "svg")]
            vector: vector::Pipeline::new(),
            scale: None,
        }
    }

    pub fn layers(&mut self) -> &[layer::Layer] {
        self.layers.merge();
        self.layers.as_slice()
    }

    fn render_to_target(
        &mut self,
        vello: &mut vello_cpu::RenderContext,
        resources: &mut vello_cpu::Resources,
        viewport: &Viewport,
        background_color: Color,
        buffer: &mut [u8],
        damage: &[softbuffer::Rect],
    ) {
        if damage.is_empty() || viewport.physical_width() == 0 || viewport.physical_height() == 0 {
            return;
        }

        let target_width = viewport.physical_width();
        let target_height = viewport.physical_height();
        assert!(
            u16::try_from(target_width).is_ok() && u16::try_from(target_height).is_ok(),
            "iced_vello_cpu target dimensions {target_width}x{target_height} exceed u16::MAX"
        );

        self.layers.merge();
        self.scene_blur.begin_frame();

        let scale_factor = viewport.scale_factor();
        let scale_transform = Transformation::scale(scale_factor);
        let mut target = engine::PixelTarget::new(target_width, target_height, buffer);

        // Replace damaged regions once with the premultiplied BGRA background.
        // Every subsequent Vello segment composites with `TargetInit::SrcOver`,
        // avoiding double-drawing the background or clearing previous segments.
        engine::fill_background(&mut target, damage, background_color);

        let mut segment = VelloSegment::new(vello, resources, damage);

        for layer in self.layers.iter() {
            let layer_clip = layer.bounds * scale_factor;
            if let Some(op) = &layer.group {
                segment.materialize(&mut target);
                self.groups.apply(
                    op.clone().transform(scale_transform),
                    buffer,
                    viewport.physical_size(),
                    layer_clip,
                );
                target = engine::PixelTarget::new(
                    target_width,
                    target_height,
                    self.groups.pixels(buffer),
                );
            }

            if let Some(backdrop) = layer.backdrop_blur {
                segment.materialize(&mut target);

                self.scene_blur.apply(
                    &mut target,
                    layer_clip,
                    damage,
                    renderer::Backdrop {
                        bounds: backdrop.bounds * scale_factor,
                        blur: backdrop.blur.scaled(scale_factor),
                        optics: backdrop.optics.map(|optics| optics.scaled(scale_factor)),
                        border_radius: engine::scaled_radius(backdrop.border_radius, scale_factor),
                        ..backdrop
                    },
                );
            }

            if !layer.quads.is_empty() {
                segment.materialize(&mut target);

                for (quad, background) in &layer.quads {
                    engine::draw_quad(
                        quad,
                        background,
                        scale_transform,
                        &mut target,
                        layer_clip,
                        damage,
                    );
                }
            }

            #[cfg(feature = "geometry")]
            if !layer.primitives.is_empty() {
                use vello_cpu::kurbo;
                use vello_cpu::kurbo::Shape;

                for group in &layer.primitives {
                    let Some(clip_bounds) =
                        (group.clip_bounds() * scale_factor).intersection(&layer_clip)
                    else {
                        continue;
                    };

                    let vello = segment.begin();
                    vello.push_clip_path(&into_rect(clip_bounds).to_path(ACCURACY));
                    vello.set_transform(
                        kurbo::Affine::scale(f64::from(scale_factor)).pre_translate(kurbo::Vec2 {
                            x: f64::from(group.clip_bounds().x),
                            y: f64::from(group.clip_bounds().y),
                        }),
                    );

                    for primitive in group.as_slice() {
                        match primitive {
                            geometry::Primitive::Fill { path, paint, rule } => {
                                vello.set_paint(paint.clone());
                                vello.set_fill_rule(*rule);
                                vello.fill_path(path);
                            }
                            geometry::Primitive::Stroke {
                                path,
                                paint,
                                stroke,
                            } => {
                                vello.set_paint(paint.clone());
                                vello.set_stroke(stroke.clone());
                                vello.stroke_path(path);
                            }
                        }
                    }

                    vello.reset_transform();
                    vello.pop_clip();
                }
            }

            for image in &layer.images {
                match image {
                    #[cfg(feature = "image")]
                    iced_graphics::Image::Raster {
                        image,
                        bounds,
                        clip_bounds: local_clip_bounds,
                    } => {
                        segment.materialize(&mut target);

                        let bounds = graphics::shape::snap(*bounds * scale_transform, image.snap);
                        let frame_bounds =
                            graphics::shape::snap(*local_clip_bounds * scale_transform, image.snap);
                        let Some(frame) = RoundedRectangle::new(
                            frame_bounds,
                            engine::scaled_radius(image.border_radius, scale_factor),
                            image.border_smoothing,
                        ) else {
                            continue;
                        };
                        let Some(clip_bounds) = frame_bounds.expand(0.5).intersection(&layer_clip)
                        else {
                            continue;
                        };

                        self.raster.draw(
                            image,
                            bounds,
                            &frame,
                            &mut target,
                            clip_bounds,
                            damage,
                            image.blur.scaled(scale_factor.abs()),
                        );
                    }
                    #[cfg(feature = "svg")]
                    iced_graphics::Image::Vector {
                        svg,
                        bounds,
                        clip_bounds,
                    } => {
                        use vello_cpu::kurbo::Shape;

                        let Some(clip_bounds) =
                            (*clip_bounds * scale_factor).intersection(&layer_clip)
                        else {
                            continue;
                        };

                        let vello = segment.begin();
                        vello.push_clip_path(&into_rect(clip_bounds).to_path(ACCURACY));
                        self.vector.draw(svg, *bounds, vello, scale_factor);
                        vello.pop_clip();
                    }
                    #[cfg(not(feature = "image"))]
                    iced_graphics::Image::Raster { .. } => {}
                    #[cfg(not(feature = "svg"))]
                    iced_graphics::Image::Vector { .. } => {}
                }
            }

            if !layer.text.is_empty() {
                use vello_cpu::kurbo::Shape;

                for item in &layer.text {
                    for text in item.as_slice() {
                        match text {
                            Text::Paragraph {
                                paragraph,
                                position,
                                color,
                                clip_bounds,
                                transformation,
                            } => {
                                let transformation = scale_transform * *transformation;
                                let Some(clip_bounds) =
                                    (*clip_bounds * transformation).intersection(&layer_clip)
                                else {
                                    continue;
                                };

                                let vello = segment.begin();
                                vello.push_clip_path(&into_rect(clip_bounds).to_path(ACCURACY));

                                self.text.draw_paragraph(
                                    paragraph,
                                    *position,
                                    *color,
                                    vello,
                                    transformation,
                                );

                                vello.pop_clip();
                            }
                            Text::Editor {
                                editor,
                                position,
                                color,
                                clip_bounds,
                                transformation,
                            } => {
                                let transformation = scale_transform * *transformation;
                                let Some(clip_bounds) =
                                    (*clip_bounds * transformation).intersection(&layer_clip)
                                else {
                                    continue;
                                };

                                let vello = segment.begin();
                                vello.push_clip_path(&into_rect(clip_bounds).to_path(ACCURACY));

                                self.text.draw_editor(
                                    editor,
                                    *position,
                                    *color,
                                    vello,
                                    transformation,
                                );

                                vello.pop_clip();
                            }
                            Text::Cached {
                                content,
                                bounds,
                                color,
                                size,
                                line_height,
                                font,
                                align_x,
                                align_y,
                                shaping,
                                wrapping,
                                ellipsis,
                                clip_bounds,
                            } => {
                                let transformation = scale_transform * item.transformation();
                                let Some(clip_bounds) =
                                    (*clip_bounds * transformation).intersection(&layer_clip)
                                else {
                                    continue;
                                };

                                let vello = segment.begin();
                                vello.push_clip_path(&into_rect(clip_bounds).to_path(ACCURACY));

                                self.text.draw_cached(
                                    content,
                                    *bounds,
                                    *color,
                                    *size,
                                    *line_height,
                                    *font,
                                    *align_x,
                                    *align_y,
                                    *shaping,
                                    *wrapping,
                                    *ellipsis,
                                    vello,
                                    transformation,
                                );

                                vello.pop_clip();
                            }
                            Text::Raw {
                                raw,
                                transformation,
                            } => {
                                let Some(buffer) = raw.buffer.upgrade() else {
                                    continue;
                                };

                                let transformation = scale_transform * *transformation;
                                let (width, height) = buffer.size();

                                let clip_bounds = Rectangle::new(
                                    raw.position,
                                    Size::new(
                                        width.unwrap_or(layer.bounds.width),
                                        height.unwrap_or(layer.bounds.height),
                                    ),
                                );

                                let Some(clip_bounds) =
                                    (clip_bounds * transformation).intersection(&layer_clip)
                                else {
                                    continue;
                                };

                                let vello = segment.begin();
                                vello.push_clip_path(&into_rect(clip_bounds).to_path(ACCURACY));

                                self.text.draw_raw(
                                    &buffer,
                                    raw.position,
                                    raw.color,
                                    vello,
                                    transformation,
                                );

                                vello.pop_clip();
                            }
                        }
                    }
                }
            }
        }

        segment.materialize(&mut target);

        self.text.trim_cache();

        #[cfg(feature = "image")]
        self.raster.trim_cache();

        #[cfg(feature = "svg")]
        self.vector.trim_cache();

        self.scene_blur.finish_frame();
    }
}

struct VelloSegment<'a> {
    vello: &'a mut vello_cpu::RenderContext,
    resources: &'a mut vello_cpu::Resources,
    damage_clip: vello_cpu::kurbo::BezPath,
    active: bool,
}

impl<'a> VelloSegment<'a> {
    fn new(
        vello: &'a mut vello_cpu::RenderContext,
        resources: &'a mut vello_cpu::Resources,
        damage: &[softbuffer::Rect],
    ) -> Self {
        use vello_cpu::kurbo::Shape;

        let mut damage_clip = vello_cpu::kurbo::BezPath::new();
        for region in damage {
            damage_clip.extend(
                vello_cpu::kurbo::Rect {
                    x0: f64::from(region.x),
                    y0: f64::from(region.y),
                    x1: f64::from(region.x + u32::from(region.width)),
                    y1: f64::from(region.y + u32::from(region.height)),
                }
                .to_path(ACCURACY),
            );
        }

        Self {
            vello,
            resources,
            damage_clip,
            active: false,
        }
    }

    fn begin(&mut self) -> &mut vello_cpu::RenderContext {
        if !self.active {
            self.vello.reset();
            self.vello.push_clip_path(&self.damage_clip);
            self.active = true;
        }
        self.vello
    }

    fn materialize(&mut self, target: &mut engine::PixelTarget<'_>) {
        if !self.active {
            return;
        }

        self.vello.pop_clip();
        self.vello.flush();

        let pixmap = vello_cpu::PixmapMut::new(
            target.width() as u16,
            target.height() as u16,
            target.as_bytes_mut(),
        )
        .expect("Buffer size matches renderer dimensions");

        self.vello.render_with(
            pixmap,
            self.resources,
            vello_cpu::RasterizerSettings {
                target_init: vello_cpu::TargetInit::SrcOver,
                ..Default::default()
            },
        );

        self.vello.reset();
        self.active = false;
    }
}

fn into_color(Color { r, g, b, a }: Color) -> vello_cpu::color::AlphaColor<vello_cpu::color::Srgb> {
    // `softbuffer` expects BGRA
    vello_cpu::color::AlphaColor::<vello_cpu::color::Srgb>::new([b, g, r, a])
}

fn into_gradient(
    start: Point,
    end: Point,
    stops: &[Option<gradient::ColorStop>],
) -> vello_cpu::peniko::Gradient {
    vello_cpu::peniko::Gradient {
        kind: vello_cpu::peniko::GradientKind::Linear(
            vello_cpu::peniko::LinearGradientPosition::new((start.x, start.y), (end.x, end.y)),
        ),
        stops: vello_cpu::peniko::ColorStops(
            stops
                .iter()
                .copied()
                .filter_map(|stop| {
                    let stop = stop?;

                    Some(vello_cpu::peniko::ColorStop {
                        offset: stop.offset,
                        color: vello_cpu::color::DynamicColor {
                            cs: vello_cpu::color::ColorSpaceTag::Srgb,
                            flags: vello_cpu::color::Flags::default(),
                            components: [stop.color.b, stop.color.g, stop.color.r, stop.color.a],
                        },
                    })
                })
                .collect(),
        ),
        ..vello_cpu::peniko::Gradient::default()
    }
}

fn into_rect(rectangle: Rectangle) -> vello_cpu::kurbo::Rect {
    vello_cpu::kurbo::Rect {
        x0: f64::from(rectangle.x),
        y0: f64::from(rectangle.y),
        x1: f64::from(rectangle.x + rectangle.width),
        y1: f64::from(rectangle.y + rectangle.height),
    }
}

fn into_point(point: Point) -> vello_cpu::kurbo::Point {
    vello_cpu::kurbo::Point::new(f64::from(point.x), f64::from(point.y))
}

impl core::Renderer for Renderer {
    fn blur_backdrop(&mut self, blur: impl Into<core::Blur>) {
        let blur = blur.into().normalized();
        if blur.maximum() > 0.0 {
            let (layer, transformation) = self.layers.barrier();
            layer.backdrop_blur = Some(renderer::Backdrop {
                bounds: layer.bounds,
                blur: blur.scaled(transformation.scale_factor().abs()),
                border_radius: 0.0.into(),
                border_smoothing: 0.0,
                optics: None,
                quality: core::glass::Quality::default(),
            });
        }
    }

    fn draw_backdrop(&mut self, backdrop: renderer::Backdrop) {
        let blur = backdrop.blur.normalized();
        let optics = backdrop
            .optics
            .map(core::glass::Optics::normalized)
            .filter(|optics| optics.is_visible());
        if blur.maximum() > 0.0 || optics.is_some() {
            let (layer, transformation) = self.layers.barrier();
            layer.backdrop_blur = Some(renderer::Backdrop {
                bounds: backdrop.bounds * transformation,
                blur: blur.scaled(transformation.scale_factor().abs()),
                optics: optics.map(|optics| optics.scaled(transformation.scale_factor().abs())),
                border_radius: engine::scaled_radius(
                    backdrop.border_radius,
                    transformation.scale_factor(),
                ),
                ..backdrop
            });
        }
    }

    fn blur_statistics(&self) -> renderer::BlurStatistics {
        #[cfg(feature = "image")]
        let image = self.raster.blur_statistics();
        #[cfg(not(feature = "image"))]
        let image = renderer::BlurStatistics::default();
        renderer::BlurStatistics {
            scene_hits: self.scene_blur.hits,
            scene_misses: self.scene_blur.misses,
            retained_bytes: self.scene_blur.retained_bytes() + image.retained_bytes,
            ..image
        }
    }

    fn group(&mut self, operation: renderer::Group) {
        let (layer, transform) = self.layers.barrier();
        layer.group = Some(operation.transform(transform));
    }

    fn start_layer(&mut self, bounds: Rectangle) {
        self.layers.push_clip(bounds);
    }

    fn end_layer(&mut self) {
        self.layers.pop_clip();
    }

    fn start_transformation(&mut self, transformation: Transformation) {
        self.layers.push_transformation(transformation);
    }

    fn end_transformation(&mut self) {
        self.layers.pop_transformation();
    }

    fn fill_quad(&mut self, quad: renderer::Quad, background: impl Into<Background>) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_quad(quad, background.into(), transformation);
    }

    fn allocate_image(
        &self,
        _handle: &image::Handle,
        callback: impl FnOnce(Result<image::Allocation, image::Error>) + Send + 'static,
    ) {
        // TODO: Concurrency
        #[cfg(feature = "image")]
        callback(self.raster.load(_handle));

        #[cfg(not(feature = "image"))]
        callback(Err(image::Error::Unsupported));
    }

    fn hint(&mut self, scale: renderer::Scale) {
        self.scale = Some(scale);
    }

    fn scale(&self) -> Option<renderer::Scale> {
        self.scale
    }

    fn reset(&mut self, new_bounds: Rectangle) {
        self.layers.reset(new_bounds);
        self.groups.trim();
    }

    fn settings(&self) -> renderer::Settings {
        self.settings
    }
}

impl core::text::Renderer for Renderer {
    type Paragraph = Paragraph;
    type Editor = Editor;

    const ICON_FONT: Font = Font::new("Iced-Icons");
    const CHECKMARK_ICON: char = '\u{f00c}';
    const ARROW_DOWN_ICON: char = '\u{e800}';
    const ICED_LOGO: char = '\u{e801}';
    const SCROLL_UP_ICON: char = '\u{e802}';
    const SCROLL_DOWN_ICON: char = '\u{e803}';
    const SCROLL_LEFT_ICON: char = '\u{e804}';
    const SCROLL_RIGHT_ICON: char = '\u{e805}';

    fn fill_paragraph(
        &mut self,
        paragraph: &Self::Paragraph,
        position: core::Point,
        color: core::Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_paragraph(paragraph, position, color, clip_bounds, transformation);
    }

    fn fill_editor(
        &mut self,
        editor: &Self::Editor,
        position: core::Point,
        color: core::Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_editor(editor, position, color, clip_bounds, transformation);
    }

    fn fill_text(
        &mut self,
        text: core::Text<String>,
        position: core::Point,
        color: core::Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text(text, position, color, clip_bounds, transformation);
    }
}

impl graphics::text::Renderer for Renderer {
    fn fill_raw(&mut self, raw: graphics::text::Raw) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text_raw(raw, transformation);
    }
}

#[cfg(feature = "geometry")]
impl graphics::geometry::Renderer for Renderer {
    type Geometry = geometry::Geometry;
    type Frame = geometry::Frame;

    fn new_frame(&self, bounds: Rectangle) -> Self::Frame {
        geometry::Frame::new(bounds)
    }

    fn draw_geometry(&mut self, geometry: Self::Geometry) {
        pub use geometry::Geometry;

        let (layer, transformation) = self.layers.current_mut();

        match geometry {
            Geometry::Live {
                primitives,
                images,
                text,
                clip_bounds,
            } => {
                layer.draw_primitive_group(primitives, clip_bounds, transformation);

                for image in images {
                    layer.draw_image(image, transformation);
                }

                layer.draw_text_group(text, clip_bounds, transformation);
            }
            Geometry::Cache(cache) => {
                layer.draw_primitive_cache(cache.primitives, cache.clip_bounds, transformation);

                for image in cache.images.iter() {
                    layer.draw_image(image.clone(), transformation);
                }

                layer.draw_text_cache(cache.text, cache.clip_bounds, transformation);
            }
        }
    }
}

#[cfg(feature = "image")]
impl image::Renderer for Renderer {
    type Handle = image::Handle;

    fn load_image(&self, handle: &image::Handle) -> Result<image::Allocation, image::Error> {
        self.raster.load(handle)
    }

    fn measure_image(&self, handle: &image::Handle) -> Option<core::Size<u32>> {
        self.raster.dimensions(handle)
    }

    fn draw_image(&mut self, image: core::Image, bounds: Rectangle, clip_bounds: Rectangle) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_raster(image, bounds, clip_bounds, transformation);
    }
}

#[cfg(feature = "svg")]
impl core::svg::Renderer for Renderer {
    fn measure_svg(&self, handle: &core::svg::Handle) -> core::Size<u32> {
        self.vector.viewport_dimensions(handle)
    }

    fn draw_svg(&mut self, svg: core::Svg, bounds: Rectangle, clip_bounds: Rectangle) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_svg(svg, bounds, clip_bounds, transformation);
    }
}

impl mesh::Renderer for Renderer {
    fn draw_mesh(&mut self, _mesh: mesh::Mesh) {
        log::warn!("iced_vello_cpu does not support drawing meshes");
    }

    fn draw_mesh_cache(&mut self, _cache: mesh::Cache) {
        log::warn!("iced_vello_cpu does not support drawing meshes");
    }
}

impl compositor::Default for Renderer {
    type Compositor = Compositor;
}

pub struct Compositor {
    context: softbuffer::Context<Box<dyn compositor::Display>>,
    settings: backend::Settings,
}

#[derive(Debug, Clone)]
struct Frame {
    background: Color,
    scale_factor: f32,
    has_backdrop: bool,
    layers: Vec<layer::Layer>,
}

impl Frame {
    fn from_settled(background: Color, scale_factor: f32, layers: &[layer::Layer]) -> Self {
        Self {
            background,
            scale_factor,
            has_backdrop: has_backdrop_layers(layers),
            layers: layers.to_vec(),
        }
    }

    fn damage(
        &self,
        background: Color,
        scale_factor: f32,
        has_backdrop: bool,
        layers: &[layer::Layer],
        logical_size: Size,
    ) -> Vec<Rectangle> {
        if self.background != background
            || self.scale_factor != scale_factor
            || self.has_backdrop
            || has_backdrop
        {
            return vec![Rectangle::with_size(logical_size)];
        }

        graphics::damage::diff(
            &self.layers,
            layers,
            |layer| vec![layer.bounds],
            |previous, current| layer::Layer::damage(previous, current, scale_factor),
        )
    }
}

fn has_backdrop_layers(layers: &[layer::Layer]) -> bool {
    layers.iter().any(|layer| layer.backdrop_blur.is_some())
}

pub struct Surface {
    window: softbuffer::Surface<Box<dyn compositor::Display>, Box<dyn compositor::Window>>,
    renderer: vello_cpu::RenderContext,
    resources: vello_cpu::Resources,
    frames: VecDeque<Frame>,
    max_age: u8,
}

impl graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn new(
        settings: backend::Settings,
        display: impl compositor::Display + Clone,
        _compatible_window: impl compositor::Window + Clone,
        _shell: Shell,
    ) -> Result<Self, backend::Error> {
        if !settings.backend.is_software() && !settings.backend.matches("vello-cpu") {
            return Err(backend::Error::GraphicsAdapterNotFound {
                backend: "vello-cpu",
                reason: backend::Reason::DidNotMatch {
                    preferred_backend: settings.backend,
                },
            });
        }

        #[allow(unsafe_code)]
        let context =
            softbuffer::Context::new(Box::new(display) as _).expect("Create softbuffer context");

        Ok(Self { context, settings })
    }

    fn create_renderer(&self, settings: renderer::Settings) -> Renderer {
        Renderer::new(settings)
    }

    fn create_surface(&mut self, window: impl compositor::Window + Clone) -> Self::Surface {
        let window = softbuffer::Surface::new(&self.context, Box::new(window.clone()) as _)
            .expect("Create softbuffer surface for window");

        Surface {
            window,
            renderer: vello_cpu::RenderContext::new(1, 1),
            resources: vello_cpu::Resources::new(),
            frames: VecDeque::new(),
            max_age: 0,
        }
    }

    fn configure_surface(&mut self, surface: &mut Self::Surface, width: u32, height: u32) {
        let width_u16 = u16::try_from(width).expect("Surface width must fit in u16");
        let height_u16 = u16::try_from(height).expect("Surface height must fit in u16");

        surface
            .window
            .resize(
                NonZeroU32::new(width).expect("Non-zero width"),
                NonZeroU32::new(height).expect("Non-zero height"),
            )
            .expect("Resize surface");

        surface.renderer = vello_cpu::RenderContext::new(width_u16, height_u16);

        // The back buffers are reallocated, so all frame history is invalid.
        surface.frames.clear();
        surface.max_age = 0;
    }

    fn information(&self) -> compositor::Information {
        compositor::Information {
            adapter: String::from("CPU"),
            backend: String::from("vello-cpu"),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &iced_graphics::Viewport,
        background_color: core::Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        let mut buffer = surface
            .window
            .buffer_mut()
            .map_err(|_| compositor::SurfaceError::Lost)?;

        let age = buffer.age();
        let scale_factor = viewport.scale_factor();
        let logical_size = viewport.logical_size();
        let settled_layers = renderer.layers().to_vec();
        let has_backdrop = has_backdrop_layers(&settled_layers);

        let old_frame = {
            surface.max_age = surface.max_age.max(age);
            surface.frames.truncate(surface.max_age as usize);

            if age > 0 {
                surface.frames.get(age as usize - 1)
            } else {
                None
            }
        };

        let buffer_damage_logical = old_frame
            .map(|last_frame| {
                last_frame.damage(
                    background_color,
                    scale_factor,
                    has_backdrop,
                    &settled_layers,
                    logical_size,
                )
            })
            .unwrap_or_else(|| vec![Rectangle::with_size(logical_size)]);

        let buffer_damage: Vec<softbuffer::Rect> = if buffer_damage_logical.is_empty() {
            vec![]
        } else {
            physical_damage(buffer_damage_logical, viewport).collect()
        };

        let screen_damage: Option<Vec<softbuffer::Rect>> = if age <= 1 {
            None
        } else {
            let screen_damage_logical = surface
                .frames
                .front()
                .map(|current_frame| {
                    current_frame.damage(
                        background_color,
                        scale_factor,
                        has_backdrop,
                        &settled_layers,
                        logical_size,
                    )
                })
                .unwrap_or_else(|| vec![Rectangle::with_size(logical_size)]);

            Some(if screen_damage_logical.is_empty() {
                vec![]
            } else {
                physical_damage(screen_damage_logical, viewport).collect()
            })
        };

        let present_damage = screen_damage.as_ref().unwrap_or(&buffer_damage);
        if present_damage.is_empty() {
            return Ok(());
        }

        if !buffer_damage.is_empty() {
            draw_to_buffer(
                renderer,
                &mut surface.renderer,
                &mut surface.resources,
                viewport,
                background_color,
                bytemuck::cast_slice_mut(&mut buffer),
                &buffer_damage,
            );
        }

        on_pre_present();
        let result = buffer
            .present_with_damage(present_damage)
            .map_err(|_| compositor::SurfaceError::Lost);

        if result.is_ok() {
            surface.frames.push_front(Frame {
                background: background_color,
                scale_factor,
                has_backdrop,
                layers: settled_layers,
            });
        } else {
            surface.frames.clear();
            surface.max_age = 0;
        }

        result
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &iced_graphics::Viewport,
        background_color: core::Color,
    ) -> Vec<u8> {
        screenshot(renderer, viewport, background_color)
    }
}

impl renderer::Headless for Renderer {
    async fn new(settings: renderer::Settings, backend: Option<&str>) -> Option<Self>
    where
        Self: Sized,
    {
        if backend.is_some_and(|backend| !["vello-cpu", "vello_cpu", "software"].contains(&backend))
        {
            return None;
        }

        Some(Self::new(settings))
    }

    fn name(&self) -> String {
        "vello_cpu".to_owned()
    }

    fn screenshot(
        &mut self,
        size: core::Size<u32>,
        scale_factor: f32,
        background_color: core::Color,
    ) -> Vec<u8> {
        screenshot(
            self,
            &Viewport::with_physical_size(
                size,
                renderer::Scale {
                    window: 1.0,
                    application: scale_factor,
                },
            ),
            background_color,
        )
    }
}

fn draw_to_buffer(
    renderer: &mut Renderer,
    vello: &mut vello_cpu::RenderContext,
    resources: &mut vello_cpu::Resources,
    viewport: &Viewport,
    background_color: Color,
    buffer: &mut [u8],
    damage: &[softbuffer::Rect],
) {
    renderer.render_to_target(vello, resources, viewport, background_color, buffer, damage);
}

fn physical_damage(
    damage: Vec<Rectangle>,
    viewport: &Viewport,
) -> impl Iterator<Item = softbuffer::Rect> {
    let to_rect = |rectangle: Rectangle<u32>| {
        Some(softbuffer::Rect {
            x: rectangle.x,
            y: rectangle.y,
            width: NonZeroU32::new(rectangle.width)?,
            height: NonZeroU32::new(rectangle.height)?,
        })
    };

    graphics::damage::physical(
        graphics::damage::group(damage, Rectangle::with_size(viewport.logical_size())),
        viewport,
    )
    .filter_map(to_rect)
}

fn screenshot(renderer: &mut Renderer, viewport: &Viewport, background_color: Color) -> Vec<u8> {
    let width = viewport.physical_width();
    let height = viewport.physical_height();
    if width == 0 || height == 0 {
        return Vec::new();
    }

    let width_u16 = u16::try_from(width).expect("Screenshot width must fit in u16");
    let height_u16 = u16::try_from(height).expect("Screenshot height must fit in u16");

    let mut vello = vello_cpu::RenderContext::new(width_u16, height_u16);
    let mut resources = vello_cpu::Resources::new();

    let byte_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .expect("Screenshot buffer size must not overflow");
    let mut screenshot = vec![0u8; byte_len];

    let full = [softbuffer::Rect {
        x: 0,
        y: 0,
        width: NonZeroU32::new(width).expect("Non-zero screenshot width"),
        height: NonZeroU32::new(height).expect("Non-zero screenshot height"),
    }];

    draw_to_buffer(
        renderer,
        &mut vello,
        &mut resources,
        viewport,
        background_color,
        &mut screenshot,
        &full,
    );

    for pixel in screenshot.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }

    screenshot
}

#[cfg(test)]
mod damage_clip {
    use super::*;
    use iced_graphics::core::Renderer as _;
    use iced_graphics::core::renderer::Quad;

    fn scene() -> Renderer {
        let mut renderer = Renderer::new(renderer::Settings::default());

        renderer.start_layer(Rectangle {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        });

        // Red quad, top-left.
        renderer.fill_quad(
            Quad {
                bounds: Rectangle {
                    x: 10.0,
                    y: 10.0,
                    width: 30.0,
                    height: 30.0,
                },
                ..Default::default()
            },
            Background::Color(Color::from_rgb(1.0, 0.0, 0.0)),
        );

        // Green quad, bottom-right.
        renderer.fill_quad(
            Quad {
                bounds: Rectangle {
                    x: 60.0,
                    y: 60.0,
                    width: 30.0,
                    height: 30.0,
                },
                ..Default::default()
            },
            Background::Color(Color::from_rgb(0.0, 1.0, 0.0)),
        );

        renderer.end_layer();
        renderer
    }

    fn pixel(buffer: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * width + x) as usize) * 4;
        [buffer[i], buffer[i + 1], buffer[i + 2], buffer[i + 3]]
    }

    fn assert_incremental(scale: f32, background: Color) {
        let physical = (100.0 * scale) as u32;
        let viewport = Viewport::with_physical_size(
            Size::new(physical, physical),
            renderer::Scale {
                window: 1.0,
                application: scale,
            },
        );

        let mut vello = vello_cpu::RenderContext::new(physical as u16, physical as u16);

        // Full render (ground truth).
        let mut full = vec![0; (physical * physical) as usize * 4];
        draw_to_buffer(
            &mut scene(),
            &mut vello,
            &mut vello_cpu::Resources::new(),
            &viewport,
            background,
            &mut full,
            &full_damage(&viewport),
        );

        // Back buffer holding a distinct previous frame.
        let mut back = vec![0; (physical * physical) as usize * 4];
        for chunk in back.as_chunks_mut::<4>().0 {
            *chunk = [0, 0, 255, 255];
        }

        // Incrementally render the region around the red quad. The damage is
        // specified in logical coordinates and converted to the physical rects
        // that `draw_to_buffer` clips to (via the same helper `present()` uses).
        let damage = vec![Rectangle {
            x: 5.0,
            y: 5.0,
            width: 50.0,
            height: 50.0,
        }];
        let regions: Vec<_> = physical_damage(damage, &viewport).collect();

        draw_to_buffer(
            &mut scene(),
            &mut vello,
            &mut vello_cpu::Resources::new(),
            &viewport,
            background,
            &mut back,
            &regions,
        );

        // Sample points, in physical coordinates.
        let red_center = (30.0 * scale) as u32; // inside the red quad
        let background_point = (8.0 * scale) as u32; // inside the clip, plain background
        let green_center = (75.0 * scale) as u32; // inside the green quad

        // The damaged region matches a full render.
        assert_eq!(
            pixel(&back, physical, red_center, red_center),
            pixel(&full, physical, red_center, red_center)
        );
        assert_eq!(
            pixel(&back, physical, background_point, background_point),
            pixel(&full, physical, background_point, background_point)
        );

        // The undamaged region (green quad) keeps the previous content.
        assert_eq!(
            pixel(&back, physical, green_center, green_center),
            [0, 0, 255, 255]
        );
    }

    #[test]
    fn incremental_render_preserves_undamaged_pixels() {
        let background = Color::from_rgb(0.1, 0.1, 0.1);
        assert_incremental(1.0, background);
        assert_incremental(2.0, background);
    }

    #[test]
    fn incremental_render_with_translucent_background() {
        // The damaged regions are cleared to transparent before the
        // translucent background composites over them, so the old buffer
        // contents must not bleed through.
        let background = Color::from_rgba(0.1, 0.1, 0.1, 0.5);
        assert_incremental(1.0, background);
        assert_incremental(2.0, background);
    }

    #[test]
    fn translucent_background_full_render_clears_old_contents() {
        // A full-viewport render with a translucent background clears the
        // damaged regions to transparent first, so the old buffer contents
        // must not bleed through.
        let physical = 100u32;
        let viewport = Viewport::with_physical_size(
            Size::new(physical, physical),
            renderer::Scale {
                window: 1.0,
                application: 1.0,
            },
        );
        let background = Color::from_rgba(0.1, 0.1, 0.1, 0.5);

        let mut vello = vello_cpu::RenderContext::new(physical as u16, physical as u16);

        // Ground truth: a full render into a fresh (zeroed) buffer.
        let mut full = vec![0; (physical * physical) as usize * 4];
        draw_to_buffer(
            &mut scene(),
            &mut vello,
            &mut vello_cpu::Resources::new(),
            &viewport,
            background,
            &mut full,
            &full_damage(&viewport),
        );

        // Back buffer holding a distinct, opaque previous frame.
        let mut back = vec![0; (physical * physical) as usize * 4];
        for chunk in back.as_chunks_mut::<4>().0 {
            *chunk = [0, 0, 255, 255];
        }

        // Render the same scene in full over the stale back buffer.
        draw_to_buffer(
            &mut scene(),
            &mut vello,
            &mut vello_cpu::Resources::new(),
            &viewport,
            background,
            &mut back,
            &full_damage(&viewport),
        );

        // A plain background point must match the clean full render, i.e. the
        // stale opaque contents were cleared rather than blended through.
        let background_point = 8u32;
        assert_eq!(
            pixel(&back, physical, background_point, background_point),
            pixel(&full, physical, background_point, background_point),
        );
    }

    #[test]
    fn empty_damage_is_a_no_op() {
        // An empty damage list must leave the buffer untouched, as
        // `Compositor::present` relies on it to skip re-rendering a buffer
        // that already holds the current scene
        let physical = 100u32;
        let viewport = Viewport::with_physical_size(
            Size::new(physical, physical),
            renderer::Scale {
                window: 1.0,
                application: 1.0,
            },
        );

        let mut vello = vello_cpu::RenderContext::new(physical as u16, physical as u16);
        let mut buffer = vec![0; (physical * physical) as usize * 4];
        for chunk in buffer.as_chunks_mut::<4>().0 {
            *chunk = [9, 9, 9, 255];
        }

        draw_to_buffer(
            &mut scene(),
            &mut vello,
            &mut vello_cpu::Resources::new(),
            &viewport,
            Color::from_rgb(0.1, 0.1, 0.1),
            &mut buffer,
            &[],
        );

        // The buffer is untouched.
        assert_eq!(pixel(&buffer, physical, 0, 0), [9, 9, 9, 255]);
        assert_eq!(pixel(&buffer, physical, 50, 50), [9, 9, 9, 255]);
    }

    #[test]
    fn disjoint_damage_preserves_sentinel_between_regions() {
        let physical = 100u32;
        let viewport = Viewport::with_physical_size(
            Size::new(physical, physical),
            renderer::Scale {
                window: 1.0,
                application: 1.0,
            },
        );
        let mut vello = vello_cpu::RenderContext::new(physical as u16, physical as u16);
        let mut buffer = vec![0; (physical * physical) as usize * 4];
        for chunk in buffer.as_chunks_mut::<4>().0 {
            *chunk = [42, 43, 44, 255];
        }

        let regions = vec![
            softbuffer::Rect {
                x: 10,
                y: 10,
                width: NonZeroU32::new(30).unwrap(),
                height: NonZeroU32::new(30).unwrap(),
            },
            softbuffer::Rect {
                x: 60,
                y: 60,
                width: NonZeroU32::new(30).unwrap(),
                height: NonZeroU32::new(30).unwrap(),
            },
        ];

        draw_to_buffer(
            &mut scene(),
            &mut vello,
            &mut vello_cpu::Resources::new(),
            &viewport,
            Color::from_rgb(0.1, 0.1, 0.1),
            &mut buffer,
            &regions,
        );

        // Inside red quad (BGRA: B=0, G=0, R=255, A=255)
        assert_eq!(pixel(&buffer, physical, 20, 20), [0, 0, 255, 255]);
        // Sentinel between the two damage rects is untouched.
        assert_eq!(pixel(&buffer, physical, 50, 50), [42, 43, 44, 255]);
        // Inside green quad (BGRA: B=0, G=255, R=0, A=255)
        assert_eq!(pixel(&buffer, physical, 70, 70), [0, 255, 0, 255]);
    }

    #[test]
    fn segmented_executor_orders_barriers_text_and_translucent_background() {
        use crate::core::text::Renderer as _;

        let physical = 120u32;
        let viewport = Viewport::with_physical_size(
            Size::new(physical, physical),
            renderer::Scale {
                window: 1.0,
                application: 1.0,
            },
        );
        let bounds = Rectangle::with_size(viewport.logical_size());
        let background = Color::from_rgba(0.0, 0.0, 1.0, 0.5);

        let build = || {
            let mut renderer = Renderer::new(renderer::Settings::default());
            renderer.reset(bounds);

            // Lower sharp red quad + Vello text
            renderer.fill_quad(
                Quad {
                    bounds: Rectangle::new(Point::new(10.0, 10.0), Size::new(40.0, 40.0)),
                    ..Default::default()
                },
                Color::from_rgb(1.0, 0.0, 0.0),
            );
            renderer.fill_text(
                core::Text {
                    content: "H".to_owned(),
                    bounds: Size::new(40.0, 40.0),
                    size: core::Pixels(24.0),
                    line_height: core::text::LineHeight::default(),
                    font: Font::DEFAULT,
                    align_x: core::text::Alignment::Left,
                    align_y: core::alignment::Vertical::Top,
                    shaping: core::text::Shaping::Basic,
                    wrapping: core::text::Wrapping::None,
                    ellipsis: core::text::Ellipsis::None,
                    hint_factor: None,
                },
                Point::new(60.0, 10.0),
                Color::WHITE,
                bounds,
            );

            // First barrier: blurred + tinted glass over the lower scene
            renderer.draw_backdrop(renderer::Backdrop {
                bounds: Rectangle::new(Point::new(20.0, 20.0), Size::new(80.0, 80.0)),
                blur: core::Blur::Uniform(4.0),
                border_radius: 0.0.into(),
                border_smoothing: 0.0,
                optics: Some(core::glass::Optics {
                    tint: Color::from_rgba(1.0, 0.0, 0.0, 0.5),
                    ..Default::default()
                }),
                quality: core::glass::Quality::Quality,
            });

            // Intermediate green quad
            renderer.fill_quad(
                Quad {
                    bounds: Rectangle::new(Point::new(35.0, 35.0), Size::new(50.0, 50.0)),
                    ..Default::default()
                },
                Color::from_rgb(0.0, 1.0, 0.0),
            );

            // Second barrier over the intermediate quad
            renderer.draw_backdrop(renderer::Backdrop {
                bounds: Rectangle::new(Point::new(40.0, 40.0), Size::new(40.0, 40.0)),
                blur: core::Blur::Uniform(2.0),
                border_radius: 0.0.into(),
                border_smoothing: 0.0,
                optics: None,
                quality: core::glass::Quality::Quality,
            });

            // Final sharp white foreground quad
            renderer.fill_quad(
                Quad {
                    bounds: Rectangle::new(Point::new(50.0, 50.0), Size::new(20.0, 20.0)),
                    ..Default::default()
                },
                Color::WHITE,
            );
            renderer
        };

        // Render over a stale opaque buffer (window path) vs fresh screenshot (headless path).
        let mut vello = vello_cpu::RenderContext::new(physical as u16, physical as u16);
        let mut stale = vec![200u8; (physical * physical) as usize * 4];
        draw_to_buffer(
            &mut build(),
            &mut vello,
            &mut vello_cpu::Resources::new(),
            &viewport,
            background,
            &mut stale,
            &full_damage(&viewport),
        );
        // Convert BGRA to RGBA for direct comparison against screenshot().
        for px in stale.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }

        let shot = screenshot(&mut build(), &viewport, background);
        assert_eq!(
            stale, shot,
            "window buffer and screenshot must match byte-for-byte"
        );

        // Plain translucent blue background outside glass keeps alpha ~128.
        let bg = pixel(&shot, physical, 5, 5);
        assert!(bg[3].abs_diff(128) <= 1 && bg[2] > 100 && bg[0] == 0);

        // Red-tinted glass over half-alpha blue yields red > 100 and alpha ~191.
        let tinted = pixel(&shot, physical, 25, 90);
        assert!(tinted[0] > 100, "expected red tint in RGBA, got {tinted:?}");
        assert!(
            tinted[3].abs_diff(191) <= 2,
            "expected single source-over alpha, got {tinted:?}"
        );

        // Final foreground quad stays sharp opaque white.
        assert_eq!(pixel(&shot, physical, 60, 60), [255, 255, 255, 255]);
    }

    #[test]
    fn expired_raw_text_does_not_skip_subsequent_layers() {
        use crate::graphics::text::Renderer as _;

        let physical = 64u32;
        let viewport = Viewport::with_physical_size(
            Size::new(physical, physical),
            renderer::Scale {
                window: 1.0,
                application: 1.0,
            },
        );
        let bounds = Rectangle::with_size(viewport.logical_size());
        let mut renderer = Renderer::new(renderer::Settings::default());
        renderer.reset(bounds);

        let expired = std::sync::Weak::new();
        renderer.fill_raw(graphics::text::Raw {
            buffer: expired,
            position: Point::ORIGIN,
            color: Color::WHITE,
            clip_bounds: bounds,
        });

        renderer.with_layer(bounds, |renderer| {
            renderer.fill_quad(
                Quad {
                    bounds: Rectangle::new(Point::new(10.0, 10.0), Size::new(20.0, 20.0)),
                    ..Default::default()
                },
                Color::from_rgb(0.0, 1.0, 0.0),
            );
        });

        let shot = screenshot(&mut renderer, &viewport, Color::BLACK);
        assert_eq!(pixel(&shot, physical, 20, 20), [0, 255, 0, 255]);
    }

    #[test]
    fn frame_history_invalidates_on_backdrop_and_scale_change() {
        use crate::graphics::Layer as _;

        let size = Size::new(100.0, 100.0);
        let plain_layer = vec![layer::Layer::with_bounds(Rectangle::with_size(size))];
        let mut backdrop_layer = layer::Layer::with_bounds(Rectangle::with_size(size));
        backdrop_layer.backdrop_blur = Some(renderer::Backdrop {
            bounds: Rectangle::with_size(size),
            blur: core::Blur::Uniform(4.0),
            border_radius: 0.0.into(),
            border_smoothing: 0.0,
            optics: None,
            quality: core::glass::Quality::Quality,
        });
        let glass_layers = vec![backdrop_layer];

        let plain_frame = Frame::from_settled(Color::BLACK, 1.0, &plain_layer);
        let glass_frame = Frame::from_settled(Color::BLACK, 1.0, &glass_layers);

        // Identical plain frames have no damage.
        assert!(
            plain_frame
                .damage(Color::BLACK, 1.0, false, &plain_layer, size)
                .is_empty()
        );
        // Scale change forces full viewport damage.
        assert_eq!(
            plain_frame.damage(Color::BLACK, 2.0, false, &plain_layer, size),
            vec![Rectangle::with_size(size)]
        );
        // Entering or leaving a backdrop forces full viewport damage.
        assert_eq!(
            plain_frame.damage(Color::BLACK, 1.0, true, &glass_layers, size),
            vec![Rectangle::with_size(size)]
        );
        assert_eq!(
            glass_frame.damage(Color::BLACK, 1.0, false, &plain_layer, size),
            vec![Rectangle::with_size(size)]
        );
    }

    #[test]
    fn physical_damage_scales_clamps_and_drops() {
        // 100x100 physical at scale 2.0 => 50x50 logical.
        let viewport = Viewport::with_physical_size(
            Size::new(100, 100),
            renderer::Scale {
                window: 1.0,
                application: 2.0,
            },
        );

        fn as_tuple(rects: impl Iterator<Item = softbuffer::Rect>) -> Vec<(u32, u32, u32, u32)> {
            rects
                .map(|r| (r.x, r.y, r.width.get(), r.height.get()))
                .collect()
        }

        // Scaled then expanded by the 2px margin: (10,10,20,20)*2 = (20,20,40,40),
        // expanded to (18,18,44,44).
        let damage = vec![Rectangle {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        }];
        assert_eq!(
            as_tuple(physical_damage(damage, &viewport)),
            vec![(18, 18, 44, 44)]
        );

        // Clamped at the top-left (the expand pushes it negative; the clipped
        // part is dropped, so the width shrinks accordingly).
        let damage = vec![Rectangle {
            x: 0.0,
            y: 0.0,
            width: 5.0,
            height: 5.0,
        }];
        assert_eq!(
            as_tuple(physical_damage(damage, &viewport)),
            vec![(0, 0, 12, 12)]
        );

        // Clamped at the bottom-right (extends past the viewport).
        let damage = vec![Rectangle {
            x: 45.0,
            y: 45.0,
            width: 20.0,
            height: 20.0,
        }];
        assert_eq!(
            as_tuple(physical_damage(damage, &viewport)),
            vec![(88, 88, 12, 12)]
        );

        // Entirely outside the viewport => dropped (zero area after clamping).
        let damage = vec![Rectangle {
            x: 55.0,
            y: 55.0,
            width: 10.0,
            height: 10.0,
        }];
        assert_eq!(physical_damage(damage, &viewport).count(), 0);
    }
}

#[cfg(test)]
mod shadow {
    use super::*;
    use iced_graphics::core::Renderer as _;
    use iced_graphics::core::renderer::Quad;

    fn shadowed_scene() -> Renderer {
        let mut renderer = Renderer::new(renderer::Settings::default());

        renderer.start_layer(Rectangle {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        });

        renderer.fill_quad(
            Quad {
                bounds: Rectangle {
                    x: 10.0,
                    y: 10.0,
                    width: 20.0,
                    height: 20.0,
                },
                shadow: core::Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.8),
                    offset: core::Vector::new(5.0, 5.0),
                    blur_radius: 4.0,
                },
                ..Default::default()
            },
            Background::Color(Color::from_rgb(1.0, 1.0, 1.0)),
        );

        renderer.end_layer();
        renderer
    }

    fn pixel(buffer: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * width + x) as usize) * 4;
        [buffer[i], buffer[i + 1], buffer[i + 2], buffer[i + 3]]
    }

    fn assert_shadow(scale: f32) {
        let physical = (100.0 * scale) as u32;
        let viewport = Viewport::with_physical_size(
            Size::new(physical, physical),
            renderer::Scale {
                window: 1.0,
                application: scale,
            },
        );
        let background = Color::from_rgb(0.1, 0.1, 0.1);

        let mut vello = vello_cpu::RenderContext::new(physical as u16, physical as u16);
        let mut buffer = vec![0; (physical * physical) as usize * 4];

        draw_to_buffer(
            &mut shadowed_scene(),
            &mut vello,
            &mut vello_cpu::Resources::new(),
            &viewport,
            background,
            &mut buffer,
            &full_damage(&viewport),
        );

        let at = |x: f32, y: f32| pixel(&buffer, physical, (x * scale) as u32, (y * scale) as u32);

        // The quad is drawn on top of its shadow.
        assert!(at(20.0, 20.0)[0] > 200);

        // The shadow extends past the quad and its offset bounds towards the bottom-right.
        let background_pixel = at(3.0, 8.0);
        let offset_shadow_pixel = at(32.0, 32.0);
        let blurred_halo_pixel = at(36.0, 36.0);
        assert!(offset_shadow_pixel[0] < background_pixel[0]);
        assert!(blurred_halo_pixel[0] < background_pixel[0]);

        // Far away from the shadow, the background is untouched.
        assert_eq!(at(90.0, 90.0), background_pixel);
    }

    #[test]
    fn shadow_is_rendered() {
        assert_shadow(1.0);
        assert_shadow(2.0);
    }
}

#[cfg(all(test, feature = "image"))]
mod corner_smoothing_tests {
    use super::*;
    use crate::core::Renderer as _;
    use crate::core::image::Renderer as _;

    fn viewport(scale: f32) -> Viewport {
        Viewport::with_physical_size(
            Size::new(720, 720),
            renderer::Scale {
                window: 1.0,
                application: scale,
            },
        )
    }

    fn scene(renderer: &mut Renderer, handle: &core::image::Handle, scale: f32, state: usize) {
        renderer.reset(Rectangle::with_size(viewport(scale).logical_size()));
        renderer.with_layer(
            Rectangle::new(Point::new(1.0, 1.0), Size::new(170.0, 170.0)),
            |renderer| {
                renderer.with_translation(core::Vector::new(32.0, 32.0), |renderer| {
                    if state != 4 {
                        let image = core::Image::new(handle.clone())
                            .rotation(core::Radians(std::f32::consts::FRAC_PI_4))
                            .border_radius(core::border::top(24.0))
                            .border_smoothing(if state == 0 { 0.0 } else { 0.6 })
                            .snap(state != 3);
                        let image = if state >= 2 {
                            image.crop(Rectangle {
                                x: 3,
                                y: 2,
                                width: 7,
                                height: 9,
                            })
                        } else {
                            image
                        };
                        renderer.draw_image(
                            image,
                            Rectangle {
                                x: 0.499,
                                y: -0.499,
                                width: 98.002,
                                height: 101.0,
                            },
                            Rectangle {
                                x: -30.0,
                                y: -30.0,
                                width: 160.0,
                                height: 160.0,
                            },
                        );
                    }
                    renderer.draw_image(
                        core::Image::new(handle.clone()).snap(false),
                        Rectangle {
                            x: 107.0,
                            y: 4.0,
                            width: 12.0,
                            height: 18.0,
                        },
                        Rectangle {
                            x: 107.0,
                            y: 4.0,
                            width: 12.0,
                            height: 18.0,
                        },
                    );
                });
            },
        );
        renderer.with_transformation(
            Transformation::translate(9.25, 140.5) * Transformation::scale(1.25),
            |renderer| {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: Rectangle {
                            x: 0.25,
                            y: 0.5,
                            width: 28.0,
                            height: 20.0,
                        },
                        border: core::Border::default()
                            .rounded(8.0)
                            .smoothing(if state == 0 { 0.0 } else { 0.6 })
                            .width(1.0)
                            .color(Color::WHITE),
                        shadow: core::Shadow {
                            color: Color::BLACK,
                            offset: core::Vector::new(-3.0, 2.0),
                            blur_radius: 4.0,
                        },
                        snap: state != 3,
                    },
                    Color::from_rgb(0.2, 0.5, 0.8),
                );
                renderer.draw_image(
                    core::Image::new(handle.clone())
                        .border_radius(8.0)
                        .border_smoothing(0.6)
                        .snap(false),
                    Rectangle {
                        x: 33.25,
                        y: 0.5,
                        width: 28.0,
                        height: 20.0,
                    },
                    Rectangle {
                        x: 33.25,
                        y: 0.5,
                        width: 28.0,
                        height: 20.0,
                    },
                );
            },
        );
    }

    fn compare_transition(
        renderer: &mut Renderer,
        vello: &mut vello_cpu::RenderContext,
        resources: &mut vello_cpu::Resources,
        pixels: &mut [u8],
        previous: &Frame,
        scale: f32,
        label: &str,
    ) {
        let viewport = viewport(scale);
        let settled = renderer.layers().to_vec();
        let has_backdrop = has_backdrop_layers(&settled);
        let logical_damage = previous.damage(
            Color::TRANSPARENT,
            scale,
            has_backdrop,
            &settled,
            viewport.logical_size(),
        );
        let regions: Vec<_> = physical_damage(logical_damage, &viewport).collect();
        draw_to_buffer(
            renderer,
            vello,
            resources,
            &viewport,
            Color::TRANSPARENT,
            pixels,
            &regions,
        );

        let mut reference = vec![0u8; 720 * 720 * 4];
        draw_to_buffer(
            renderer,
            vello,
            resources,
            &viewport,
            Color::TRANSPARENT,
            &mut reference,
            &full_damage(&viewport),
        );
        assert_eq!(
            pixels,
            reference.as_slice(),
            "{label}, scale {} -> {scale}",
            previous.scale_factor
        );
    }

    #[test]
    fn corner_smoothing_damage_matches_full_redraw() {
        let rgba = (0..16 * 16)
            .flat_map(|index| [(index % 16 * 16) as u8, (index / 16 * 16) as u8, 96, 255])
            .collect::<Vec<_>>();
        let handle = core::image::Handle::from_rgba(16, 16, rgba);
        for scale in [1.0, 2.5, 4.0] {
            let mut renderer = Renderer::new(renderer::Settings::default());
            let mut vello = vello_cpu::RenderContext::new(720, 720);
            let mut resources = vello_cpu::Resources::new();
            let mut pixels = vec![0u8; 720 * 720 * 4];
            scene(&mut renderer, &handle, scale, 0);
            let vp = viewport(scale);
            draw_to_buffer(
                &mut renderer,
                &mut vello,
                &mut resources,
                &vp,
                Color::TRANSPARENT,
                &mut pixels,
                &full_damage(&vp),
            );
            for (state, label) in [
                (1, "smoothing"),
                (2, "crop"),
                (3, "snap"),
                (0, "restore snapped image"),
                (4, "remove rotated image"),
            ] {
                let previous = Frame::from_settled(Color::TRANSPARENT, scale, renderer.layers());
                scene(&mut renderer, &handle, scale, state);
                compare_transition(
                    &mut renderer,
                    &mut vello,
                    &mut resources,
                    &mut pixels,
                    &previous,
                    scale,
                    label,
                );
            }
            let previous = Frame::from_settled(Color::TRANSPARENT, scale, renderer.layers());
            let next_scale = if scale == 4.0 { 2.5 } else { 4.0 };
            scene(&mut renderer, &handle, next_scale, 1);
            compare_transition(
                &mut renderer,
                &mut vello,
                &mut resources,
                &mut pixels,
                &previous,
                next_scale,
                "viewport scale",
            );
        }
    }

    #[test]
    fn corner_smoothing_sublogical_damage_survives_grouping() {
        let handle = core::image::Handle::from_rgba(1, 1, vec![255; 4]);
        for scale in [2.5, 4.0] {
            let mut renderer = Renderer::new(renderer::Settings::default());
            let mut vello = vello_cpu::RenderContext::new(720, 720);
            let mut resources = vello_cpu::Resources::new();
            let vp = viewport(scale);
            let bounds = Rectangle::with_size(vp.logical_size());
            renderer.reset(bounds);
            let tiny = Rectangle {
                x: 30.125,
                y: 40.125,
                width: 0.1,
                height: 0.1,
            };
            // Also place a sublogical primitive right at the bottom-right viewport edge.
            let edge_tiny = Rectangle {
                x: bounds.width - 0.15,
                y: bounds.height - 0.15,
                width: 0.1,
                height: 0.1,
            };
            renderer.fill_quad(
                renderer::Quad {
                    bounds: tiny,
                    snap: false,
                    ..Default::default()
                },
                Color::WHITE,
            );
            renderer.fill_quad(
                renderer::Quad {
                    bounds: edge_tiny,
                    snap: false,
                    ..Default::default()
                },
                Color::WHITE,
            );
            renderer.draw_image(
                core::Image::new(handle.clone()).snap(false),
                tiny + core::Vector::new(10.0, 0.0),
                tiny + core::Vector::new(10.0, 0.0),
            );
            let mut pixels = vec![0u8; 720 * 720 * 4];
            draw_to_buffer(
                &mut renderer,
                &mut vello,
                &mut resources,
                &vp,
                Color::TRANSPARENT,
                &mut pixels,
                &full_damage(&vp),
            );
            let previous = Frame::from_settled(Color::TRANSPARENT, scale, renderer.layers());
            renderer.reset(bounds);
            compare_transition(
                &mut renderer,
                &mut vello,
                &mut resources,
                &mut pixels,
                &previous,
                scale,
                "remove sublogical primitives",
            );
        }
    }

    #[test]
    fn corner_smoothing_layer_transforms_preserve_image_quad_coverage() {
        let handle = core::image::Handle::from_rgba(1, 1, vec![255; 4]);
        let radius = core::border::Radius {
            top_left: 12.0,
            top_right: 5.0,
            bottom_right: 0.0,
            bottom_left: 18.0,
        };
        let bounds = Rectangle {
            x: 0.25,
            y: 0.5,
            width: 40.0,
            height: 30.0,
        };
        for scale in [1.0, 2.5, 4.0] {
            for snap in [false, true] {
                let mut renderer = Renderer::new(renderer::Settings::default());
                let vp = viewport(scale);
                let surface = Rectangle::with_size(vp.logical_size());
                let transform = Transformation::translate(20.25, 18.5) * Transformation::scale(1.5);
                renderer.reset(surface);
                renderer.with_transformation(transform, |renderer| {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds,
                            border: core::Border::default().rounded(radius).smoothing(0.6),
                            snap,
                            ..Default::default()
                        },
                        Color::WHITE,
                    );
                });
                let quad_pixels = screenshot(&mut renderer, &vp, Color::TRANSPARENT);

                renderer.reset(surface);
                renderer.with_transformation(transform, |renderer| {
                    renderer.draw_image(
                        core::Image::new(handle.clone())
                            .border_radius(radius)
                            .border_smoothing(0.6)
                            .snap(snap),
                        bounds,
                        bounds,
                    );
                });
                let image_pixels = screenshot(&mut renderer, &vp, Color::TRANSPARENT);

                for (quad, image) in quad_pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(image_pixels.as_chunks::<4>().0)
                {
                    assert!(
                        quad[3].abs_diff(image[3]) <= 1,
                        "scale {scale}, snap {snap}: quad {} image {}",
                        quad[3],
                        image[3]
                    );
                }
            }
        }
    }

    #[test]
    fn repeated_bad_image_lookup_returns_error_without_panicking() {
        let renderer = Renderer::new(renderer::Settings::default());
        let bad = core::image::Handle::from_bytes(vec![1, 2, 3, 4]);
        assert!(renderer.load_image(&bad).is_err());
        assert!(renderer.load_image(&bad).is_err());
        assert!(renderer.measure_image(&bad).is_none());
    }

    #[test]
    fn oversize_u32_source_image_preserves_dimensions_and_crop() {
        let width = 65_536u32;
        let mut rgba = vec![0u8; width as usize * 4];
        // Mark the very last pixel bright green.
        let last = (width as usize - 1) * 4;
        rgba[last..last + 4].copy_from_slice(&[0, 255, 0, 255]);
        let handle = core::image::Handle::from_rgba(width, 1, rgba);

        let mut renderer = Renderer::new(renderer::Settings::default());
        assert_eq!(renderer.measure_image(&handle), Some(Size::new(width, 1)));

        let vp = Viewport::with_physical_size(
            Size::new(16, 16),
            renderer::Scale {
                window: 1.0,
                application: 1.0,
            },
        );
        renderer.reset(Rectangle::with_size(vp.logical_size()));
        renderer.draw_image(
            core::Image::new(handle)
                .crop(Rectangle {
                    x: width - 1,
                    y: 0,
                    width: 1,
                    height: 1,
                })
                .filter_method(core::image::FilterMethod::Nearest),
            Rectangle::new(Point::ORIGIN, Size::new(16.0, 16.0)),
            Rectangle::new(Point::ORIGIN, Size::new(16.0, 16.0)),
        );
        let shot = screenshot(&mut renderer, &vp, Color::BLACK);
        assert_eq!(&shot[0..4], &[0, 255, 0, 255]);
    }
}

#[cfg(test)]
fn full_damage(viewport: &Viewport) -> Vec<softbuffer::Rect> {
    physical_damage(
        vec![Rectangle::with_size(viewport.logical_size())],
        viewport,
    )
    .collect()
}
