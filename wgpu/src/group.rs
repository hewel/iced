use crate::core::renderer::Group;
use crate::core::{Rectangle, Vector};
use crate::graphics::group::{Region, Snapshots};
use crate::{Engine, blur, nudge};
use wgpu::util::DeviceExt;

#[derive(Default)]
pub struct Groups {
    pipeline: Option<wgpu::RenderPipeline>,
    snapshots: Snapshots<wgpu::TextureView>,
    surfaces: Vec<Option<blur::Target>>,
    depth: usize,
    peak: usize,
}

impl Groups {
    pub fn trim(&mut self) {
        self.snapshots.trim();
        self.surfaces.truncate(self.peak);
        self.peak = 0;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn apply(
        &mut self,
        engine: &Engine,
        encoder: &mut wgpu::CommandEncoder,
        root: &wgpu::TextureView,
        scene: &mut blur::Scene,
        size: [u32; 2],
        clip: Rectangle,
        op: Group,
    ) -> wgpu::TextureView {
        let device = &engine.device;
        let pipeline = self
            .pipeline
            .get_or_insert_with(|| pipeline(device, engine.format));
        // Switching the scene source also routes nested backdrop filters to
        // the isolated surface. Nothing is submitted outside the normal frame.
        match op {
            Group::Begin => {
                if self.surfaces.len() == self.depth {
                    self.surfaces.push(None);
                }
                let slot = &mut self.surfaces[self.depth];
                if slot.as_ref().is_none_or(|t| t.size != size) {
                    *slot = Some(scene.pipeline.group_target(device, size));
                }
                std::mem::swap(slot, &mut scene.source);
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
                let slot = &mut self.surfaces[self.depth];
                std::mem::swap(slot, &mut scene.source);
                let source = &slot.as_ref().unwrap().view;
                let dest = if self.depth == 0 {
                    root
                } else {
                    &scene.source.as_ref().unwrap().view
                };
                if let Some(region) = Region::new(bounds, radius, clip) {
                    let rect = region.pixels;
                    if let Some(id) = snapshot {
                        let extent = wgpu::Extent3d {
                            width: rect.width,
                            height: rect.height,
                            depth_or_array_layers: 1,
                        };
                        let cache = self.snapshots.store(&id, region, || {
                            let texture = device.create_texture(&wgpu::TextureDescriptor {
                                label: Some("iced group snapshot"),
                                // GLES needs two layers for a texture array, like the blur pipeline.
                                size: wgpu::Extent3d {
                                    depth_or_array_layers: source.texture().depth_or_array_layers(),
                                    ..extent
                                },
                                mip_level_count: 1,
                                sample_count: 1,
                                dimension: wgpu::TextureDimension::D2,
                                format: engine.format,
                                usage: wgpu::TextureUsages::TEXTURE_BINDING
                                    | wgpu::TextureUsages::COPY_DST,
                                view_formats: &[],
                            });
                            sampling_view(&texture)
                        });
                        let mut from = source.texture().as_image_copy();
                        from.origin = wgpu::Origin3d {
                            x: rect.x,
                            y: rect.y,
                            z: 0,
                        };
                        encoder.copy_texture_to_texture(
                            from,
                            cache.texture().as_image_copy(),
                            extent,
                        );
                    }
                    composite(
                        device,
                        pipeline,
                        encoder,
                        dest,
                        &sampling_view(source.texture()),
                        rect,
                        Vector::ZERO,
                        bounds,
                        region.radius,
                        opacity,
                    );
                }
            }
            Group::Paint {
                snapshot,
                position,
                opacity,
            } => {
                let dest = if self.depth == 0 {
                    root
                } else {
                    &scene.source.as_ref().unwrap().view
                };
                if let Some((region, source)) = self.snapshots.get(&snapshot) {
                    let (pixels, bounds) = region.translated(position);
                    if let Some(rect) = pixels.intersection(&clip).and_then(nudge::snap) {
                        composite(
                            device,
                            pipeline,
                            encoder,
                            dest,
                            source,
                            rect,
                            Vector::new(pixels.x, pixels.y),
                            bounds,
                            region.radius,
                            opacity,
                        );
                    }
                }
            }
        }
        if self.depth == 0 {
            root.clone()
        } else {
            scene.source.as_ref().unwrap().view.clone()
        }
    }
}

fn sampling_view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..wgpu::TextureViewDescriptor::default()
    })
}

fn pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("iced group"),
        source: wgpu::ShaderSource::Wgsl(include_str!("shader/group.wgsl").into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("iced group"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn composite(
    device: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    encoder: &mut wgpu::CommandEncoder,
    dest: &wgpu::TextureView,
    source: &wgpu::TextureView,
    rect: Rectangle<u32>,
    offset: Vector,
    bounds: Rectangle,
    radius: f32,
    opacity: f32,
) {
    if opacity <= 0.0 {
        return;
    }
    let mask = [
        bounds.center_x(),
        bounds.center_y(),
        bounds.width * 0.5,
        bounds.height * 0.5,
        offset.x,
        offset.y,
        opacity,
        radius,
    ];
    let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("iced group mask"),
        contents: bytemuck::bytes_of(&mask),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("iced group"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(source),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: uniform.as_entire_binding(),
            },
        ],
    });
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("composite group"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: dest,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Load,
                store: wgpu::StoreOp::Store,
            },
        })],
        ..wgpu::RenderPassDescriptor::default()
    });
    pass.set_pipeline(pipeline);
    pass.set_scissor_rect(rect.x, rect.y, rect.width, rect.height);
    pass.set_bind_group(0, &bindings, &[]);
    pass.draw(0..3, 0..1);
}
