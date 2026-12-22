//! The GPU side: pipelines, buffers, and drawing a frame.

use glam::Vec3;
use wgpu::util::DeviceExt as _;

use crate::Camera;
use crate::scene::{self, Geometry, Tris, VERTEX_ATTRIBUTES, Vertex};

pub const SAMPLE_COUNT: u32 = 4;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// What is around the level: colours in sRGB.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Backdrop {
    /// Behind everything.
    pub sky: [f32; 3],
    /// The see-through ground under the level.
    pub ground: [f32; 3],
}

/// The light backdrop of images, and of the app before it has a theme.
impl Default for Backdrop {
    fn default() -> Self {
        Self {
            sky: [0.86, 0.88, 0.91],
            ground: [0.78, 0.8, 0.83],
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    eye: [f32; 4],
    sun: [f32; 4],
    background: [f32; 4],
}

struct Targets {
    size: (u32, u32),
    msaa: wgpu::TextureView,
    depth: wgpu::TextureView,
}

/// Triangles on the GPU.
struct GpuTris {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
}

fn upload_tris(device: &wgpu::Device, label: &str, t: &Tris) -> Option<GpuTris> {
    if t.indices.is_empty() {
        return None;
    }
    Some(GpuTris {
        vertices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::cast_slice(&t.vertices),
            usage: wgpu::BufferUsages::VERTEX,
        }),
        indices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::cast_slice(&t.indices),
            usage: wgpu::BufferUsages::INDEX,
        }),
        count: t.indices.len() as u32,
    })
}

#[derive(Default)]
struct GpuScene {
    solid: Option<GpuTris>,
    glass: Option<GpuTris>,
    overlay: Option<GpuTris>,
    lines: Option<(wgpu::Buffer, u32)>,
}

/// Draws a level's shapes.
pub struct Renderer {
    format: wgpu::TextureFormat,
    solid: wgpu::RenderPipeline,
    glass: wgpu::RenderPipeline,
    overlay: wgpu::RenderPipeline,
    lines: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    globals_bg: wgpu::BindGroup,
    targets: Option<Targets>,
    scene: GpuScene,
    sky: [f32; 3],
}

struct PipelineSpec<'a> {
    label: &'a str,
    vs: &'a str,
    fs: &'a str,
    topology: wgpu::PrimitiveTopology,
    cull: Option<wgpu::Face>,
    blend: bool,
    depth_write: bool,
}

impl Renderer {
    /// A renderer drawing into textures of `format`, which should be an sRGB
    /// format: the shader writes linear colour.
    pub fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("blockout shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("blockout"),
            bind_group_layouts: &[Some(&globals_layout)],
            immediate_size: 0,
        });
        let make = |s: PipelineSpec| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(s.label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(s.vs),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Vertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &VERTEX_ATTRIBUTES,
                    })],
                },
                primitive: wgpu::PrimitiveState {
                    topology: s.topology,
                    cull_mode: s.cull,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(s.depth_write),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: SAMPLE_COUNT,
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(s.fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: s.blend.then_some(wgpu::BlendState::ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let solid = make(PipelineSpec {
            label: "solid",
            vs: "vs_main",
            fs: "fs_main",
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull: Some(wgpu::Face::Back),
            blend: false,
            depth_write: true,
        });
        let glass = make(PipelineSpec {
            label: "glass",
            vs: "vs_main",
            fs: "fs_main",
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull: None,
            blend: true,
            depth_write: false,
        });
        let overlay = make(PipelineSpec {
            label: "overlay",
            vs: "vs_line",
            fs: "fs_flat",
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull: None,
            blend: true,
            depth_write: false,
        });
        let lines = make(PipelineSpec {
            label: "lines",
            vs: "vs_line",
            fs: "fs_flat",
            topology: wgpu::PrimitiveTopology::LineList,
            cull: None,
            blend: true,
            depth_write: false,
        });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        Self {
            format,
            solid,
            glass,
            overlay,
            lines,
            globals,
            globals_bg,
            targets: None,
            scene: GpuScene::default(),
            sky: Backdrop::default().sky,
        }
    }

    /// Rebuilds what is drawn from `input`. Cheap enough to call on every
    /// change for blockout-sized levels.
    pub fn set_scene(
        &mut self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        input: &crate::SceneInput,
    ) {
        self.sky = input.backdrop.sky;
        let geo = scene::build(input);
        self.upload(device, &geo);
    }

    fn upload(&mut self, device: &wgpu::Device, g: &Geometry) {
        self.scene = GpuScene {
            solid: upload_tris(device, "solid", &g.solid),
            glass: upload_tris(device, "glass", &g.glass),
            overlay: upload_tris(device, "overlay", &g.overlay),
            lines: (!g.lines.is_empty()).then(|| {
                (
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("lines"),
                        contents: bytemuck::cast_slice(&g.lines),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
                    g.lines.len() as u32,
                )
            }),
        };
    }

    fn ensure_targets(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        if self.targets.as_ref().is_some_and(|t| t.size == size) {
            return;
        }
        let extent = wgpu::Extent3d {
            width: size.0.max(1),
            height: size.1.max(1),
            depth_or_array_layers: 1,
        };
        let make = |format, label| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: extent,
                    mip_level_count: 1,
                    sample_count: SAMPLE_COUNT,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        self.targets = Some(Targets {
            size,
            msaa: make(self.format, "msaa colour"),
            depth: make(DEPTH_FORMAT, "depth"),
        });
    }

    /// Draws the scene into `target` (this renderer's format, `size`
    /// pixels). The whole target is cleared to the background; the level is
    /// drawn inside `viewport` (x, y, width, height in pixels), seen by
    /// `camera`.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        viewport: [f32; 4],
        camera: &Camera,
    ) {
        let size = (size.0.max(1), size.1.max(1));
        self.ensure_targets(device, size);
        // Keep the viewport inside the target.
        let x = viewport[0].clamp(0.0, size.0 as f32 - 1.0);
        let y = viewport[1].clamp(0.0, size.1 as f32 - 1.0);
        let w = viewport[2].min(size.0 as f32 - x).max(1.0);
        let h = viewport[3].min(size.1 as f32 - y).max(1.0);
        let aspect = w / h;
        let bg = scene::linear3(self.sky);
        let sun = Vec3::new(0.4, 1.0, 0.25).normalize();
        let globals = Globals {
            view_proj: camera.view_proj(aspect).to_cols_array_2d(),
            eye: camera.eye.extend(1.0).to_array(),
            sun: sun.extend(0.0).to_array(),
            background: [bg[0], bg[1], bg[2], 1.0],
        };
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));

        let targets = self.targets.as_ref().unwrap();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scene"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &targets.msaa,
                depth_slice: None,
                resolve_target: Some(target),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: bg[0] as f64,
                        g: bg[1] as f64,
                        b: bg[2] as f64,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Discard,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &targets.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_viewport(x, y, w, h, 0.0, 1.0);
        pass.set_scissor_rect(x as u32, y as u32, w as u32, h as u32);
        pass.set_bind_group(0, &self.globals_bg, &[]);
        let draw = |pass: &mut wgpu::RenderPass, pipe: &wgpu::RenderPipeline, t: &GpuTris| {
            pass.set_pipeline(pipe);
            pass.set_vertex_buffer(0, t.vertices.slice(..));
            pass.set_index_buffer(t.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..t.count, 0, 0..1);
        };
        if let Some(t) = &self.scene.solid {
            draw(&mut pass, &self.solid, t);
        }
        if let Some((buf, n)) = &self.scene.lines {
            pass.set_pipeline(&self.lines);
            pass.set_vertex_buffer(0, buf.slice(..));
            pass.draw(0..*n, 0..1);
        }
        if let Some(t) = &self.scene.glass {
            draw(&mut pass, &self.glass, t);
        }
        if let Some(t) = &self.scene.overlay {
            draw(&mut pass, &self.overlay, t);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn shader_is_valid() {
        let src = include_str!("shader.wgsl");
        let module = naga::front::wgsl::parse_str(src)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(src)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{}", e.emit_to_string(src)));
    }

    #[test]
    fn globals_match_the_shader_layout() {
        // mat4 + three vec4.
        assert_eq!(std::mem::size_of::<super::Globals>(), 64 + 48);
        assert_eq!(std::mem::size_of::<super::Vertex>(), 44);
    }
}
