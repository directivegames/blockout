//! The GPU side: pipelines, buffers, and drawing a frame.

use std::time::Instant;

use blockout_core::light::Baked;
use blockout_core::material::{Material, See};
use glam::camera::rh::proj::directx as proj;
use glam::camera::rh::view;
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt as _;

use crate::Camera;
use crate::scene::{self, Geometry, Tris, VERTEX_ATTRIBUTES, Vertex};
use crate::textures::Textures;

pub const SAMPLE_COUNT: u32 = 4;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const OCCLUSION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
/// The width and height of each shadow map in texels.
const SHADOW_SIZE: u32 = 2048;
/// Half the width each shadow map covers, in metres. They lie inside each
/// other: the finest is near the camera, and has texels of 7 mm.
const SHADOW_REACH: [f32; SHADOW_MAPS] = [7.0, 18.0, 42.0, 110.0];
const SHADOW_MAPS: usize = 4;
/// How far toward the sun and away from it the shadow maps see, in metres.
const SHADOW_DEPTH: f32 = 150.0;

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
    // The rest is for the realistic light; `shader.wgsl` stops above.
    from_clip: [[f32; 4]; 4],
    sun_view_proj: [[[f32; 4]; 4]; SHADOW_MAPS],
    shadow_reach: [f32; SHADOW_MAPS],
    sun_right: [f32; 4],
    sun_up: [f32; 4],
    viewport: [f32; 4],
    params: [f32; 4],
}

struct Targets {
    size: (u32, u32),
    msaa: wgpu::TextureView,
    depth: wgpu::TextureView,
}

/// What the realistic light needs besides [`Targets`]. Made when it is
/// first used.
struct PbrTargets {
    size: (u32, u32),
    /// The camera's depth, one sample a pixel.
    depth: wgpu::TextureView,
    occlusion: wgpu::TextureView,
    /// Reads `depth`.
    occlusion_bg: wgpu::BindGroup,
    /// Reads the shadow maps and `occlusion`.
    picture_bg: wgpu::BindGroup,
}

/// The pipelines for faces with a material.
struct Skins {
    solid: wgpu::RenderPipeline,
    glass: wgpu::RenderPipeline,
}

/// The realistic light: shadow maps, a depth pass, an occlusion pass and
/// the picture.
struct Pbr {
    sun_depth: wgpu::RenderPipeline,
    /// The same two for materials with holes.
    sun_depth_holes: wgpu::RenderPipeline,
    eye_depth_holes: wgpu::RenderPipeline,
    eye_depth: wgpu::RenderPipeline,
    occlusion: wgpu::RenderPipeline,
    sky: wgpu::RenderPipeline,
    solid: wgpu::RenderPipeline,
    glass: wgpu::RenderPipeline,
    pictures: Skins,
    occlusion_layout: wgpu::BindGroupLayout,
    picture_layout: wgpu::BindGroupLayout,
    /// All the shadow maps, to read; and each one, to draw into.
    shadow_maps: wgpu::TextureView,
    shadow_layers: Vec<wgpu::TextureView>,
    shadow_sampler: wgpu::Sampler,
    smooth_sampler: wgpu::Sampler,
    /// The light of lamps on flat faces.
    light_map: Option<wgpu::TextureView>,
    targets: Option<PbrTargets>,
}

/// What moves every frame: the lifts and the mannequin.
struct Figure {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    /// Indices to draw; 0 draws nothing.
    count: u32,
    /// How many of them the camera sees; the others only throw a shadow.
    /// Those are the body's when the camera is in its head.
    seen: u32,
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

/// The faces of one material.
struct GpuPicture {
    /// Its place in [`Textures::groups`].
    material: usize,
    see: See,
    tris: GpuTris,
}

#[derive(Default)]
struct GpuScene {
    solid: Option<GpuTris>,
    glass: Option<GpuTris>,
    overlay: Option<GpuTris>,
    pictures: Vec<GpuPicture>,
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
    pbr: Pbr,
    realistic: bool,
    figure: Option<Figure>,
    pictures: Skins,
    textures: Textures,
    started: Instant,
}

struct PipelineSpec<'a> {
    shader: &'a wgpu::ShaderModule,
    layout: &'a wgpu::PipelineLayout,
    label: &'a str,
    vs: &'a str,
    fs: &'a str,
    topology: wgpu::PrimitiveTopology,
    cull: Option<wgpu::Face>,
    blend: Option<wgpu::BlendState>,
    depth_write: bool,
}

/// The vertex shader that covers the picture and reads no vertices.
const FULL: &str = "vs_full";
const TRIANGLES: wgpu::PrimitiveTopology = wgpu::PrimitiveTopology::TriangleList;

fn vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &VERTEX_ATTRIBUTES,
    }
}

/// A pipeline that draws the scene in colour.
fn color_pipeline(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    s: PipelineSpec,
) -> wgpu::RenderPipeline {
    let buffers = [Some(vertex_layout())];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(s.label),
        layout: Some(s.layout),
        vertex: wgpu::VertexState {
            module: s.shader,
            entry_point: Some(s.vs),
            compilation_options: Default::default(),
            buffers: if s.vs == FULL { &[] } else { &buffers },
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
            module: s.shader,
            entry_point: Some(s.fs),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: s.blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// A pipeline that draws only the scene's depth, one sample a pixel.
fn depth_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    vs: &str,
    holes: bool,
    bias: wgpu::DepthBiasState,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(vs),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vs),
            compilation_options: Default::default(),
            buffers: &[Some(vertex_layout())],
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias,
        }),
        multisample: Default::default(),
        fragment: holes.then(|| wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_holes"),
            compilation_options: Default::default(),
            targets: &[],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    (width, height): (u32, u32),
    sample_count: u32,
    format: wgpu::TextureFormat,
    read: bool,
) -> wgpu::TextureView {
    let mut usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
    if read {
        usage |= wgpu::TextureUsages::TEXTURE_BINDING;
    }
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

impl Pbr {
    fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        globals: &wgpu::BindGroupLayout,
        material: &wgpu::BindGroupLayout,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("realistic light"),
            source: wgpu::ShaderSource::Wgsl(include_str!("pbr.wgsl").into()),
        });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let image = |sample_type| wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let picture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("realistic picture"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                ),
                entry(
                    1,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                ),
                entry(
                    2,
                    image(wgpu::TextureSampleType::Float { filterable: true }),
                ),
                entry(
                    3,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
                entry(
                    5,
                    image(wgpu::TextureSampleType::Float { filterable: true }),
                ),
            ],
        });
        let occlusion_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("occlusion"),
            entries: &[entry(4, image(wgpu::TextureSampleType::Depth))],
        });
        let layout = |groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("realistic light"),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let depth_only = layout(&[Some(globals)]);
        let depth_holes = layout(&[Some(globals), None, Some(material)]);
        let plain = layout(&[Some(globals), Some(&picture_layout)]);
        let with_material = layout(&[Some(globals), Some(&picture_layout), Some(material)]);
        // Faces the sun only grazes go a little away from it. Otherwise they
        // shade the wall beside them, in teeth, at inside corners.
        let bias = wgpu::DepthBiasState {
            constant: 0,
            slope_scale: 2.5,
            clamp: 0.0,
        };
        let make = |label, vs, fs, cull, blend, depth_write| {
            color_pipeline(
                device,
                format,
                PipelineSpec {
                    shader: &shader,
                    layout: if fs == "fs_picture" {
                        &with_material
                    } else {
                        &plain
                    },
                    label,
                    vs,
                    fs,
                    topology: TRIANGLES,
                    cull,
                    blend,
                    depth_write,
                },
            )
        };
        let occlusion = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("occlusion"),
            layout: Some(&layout(&[Some(globals), Some(&occlusion_layout)])),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some(FULL),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_occlusion"),
                compilation_options: Default::default(),
                targets: &[Some(OCCLUSION_FORMAT.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let linear = wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        };
        let shadows = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow maps"),
            size: wgpu::Extent3d {
                width: SHADOW_SIZE,
                height: SHADOW_SIZE,
                depth_or_array_layers: SHADOW_MAPS as u32,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        Self {
            sun_depth: depth_pipeline(device, &shader, &depth_only, "vs_sun_depth", false, bias),
            sun_depth_holes: depth_pipeline(
                device,
                &shader,
                &depth_holes,
                "vs_sun_holes",
                true,
                bias,
            ),
            eye_depth_holes: depth_pipeline(
                device,
                &shader,
                &depth_holes,
                "vs_eye_holes",
                true,
                Default::default(),
            ),
            eye_depth: depth_pipeline(
                device,
                &shader,
                &depth_only,
                "vs_eye_depth",
                false,
                Default::default(),
            ),
            occlusion,
            sky: make("sky", FULL, "fs_sky", None, None, false),
            solid: make(
                "realistic solid",
                "vs_pbr",
                "fs_pbr",
                Some(wgpu::Face::Back),
                None,
                true,
            ),
            glass: make(
                "realistic glass",
                "vs_pbr",
                "fs_pbr",
                None,
                Some(wgpu::BlendState::ALPHA_BLENDING),
                false,
            ),
            pictures: Skins {
                solid: make(
                    "realistic pictures",
                    "vs_pbr",
                    "fs_picture",
                    Some(wgpu::Face::Back),
                    None,
                    true,
                ),
                glass: make(
                    "realistic see-through pictures",
                    "vs_pbr",
                    "fs_picture",
                    None,
                    Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    false,
                ),
            },
            occlusion_layout,
            picture_layout,
            shadow_maps: shadows.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            }),
            shadow_layers: (0..SHADOW_MAPS as u32)
                .map(|layer| {
                    shadows.create_view(&wgpu::TextureViewDescriptor {
                        dimension: Some(wgpu::TextureViewDimension::D2),
                        base_array_layer: layer,
                        array_layer_count: Some(1),
                        ..Default::default()
                    })
                })
                .collect(),
            shadow_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                compare: Some(wgpu::CompareFunction::LessEqual),
                ..linear.clone()
            }),
            smooth_sampler: device.create_sampler(&linear),
            light_map: None,
            targets: None,
        }
    }

    fn ensure_targets(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        if self.targets.as_ref().is_some_and(|t| t.size == size) {
            return;
        }
        let none = || texture(device, "no light", (1, 1), 1, OCCLUSION_FORMAT, true);
        let light_map = self.light_map.get_or_insert_with(none);
        let depth = texture(device, "camera depth", size, 1, DEPTH_FORMAT, true);
        let occlusion = texture(device, "occlusion", size, 1, OCCLUSION_FORMAT, true);
        let view = wgpu::BindingResource::TextureView;
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        self.targets = Some(PbrTargets {
            size,
            occlusion_bg: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("occlusion"),
                layout: &self.occlusion_layout,
                entries: &[entry(4, view(&depth))],
            }),
            picture_bg: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("realistic picture"),
                layout: &self.picture_layout,
                entries: &[
                    entry(0, view(&self.shadow_maps)),
                    entry(1, wgpu::BindingResource::Sampler(&self.shadow_sampler)),
                    entry(2, view(&occlusion)),
                    entry(3, wgpu::BindingResource::Sampler(&self.smooth_sampler)),
                    entry(5, view(light_map)),
                ],
            }),
            depth,
            occlusion,
        });
    }
}

/// A number from 0 to 2 in 16 bits.
fn half(v: f32) -> u16 {
    // Smaller ones are not worth keeping.
    if v < 1.0 / 16384.0 {
        return 0;
    }
    ((v.to_bits() + (1 << 12)) >> 13).wrapping_sub(112 << 10) as u16
}

fn light_picture(device: &wgpu::Device, queue: &wgpu::Queue, light: &Baked) -> wgpu::TextureView {
    let halves: Vec<[u16; 4]> = light.pixels.iter().map(|p| p.map(half)).collect();
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("light of lamps"),
                size: wgpu::Extent3d {
                    width: light.size[0],
                    height: light.size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            Default::default(),
            bytemuck::cast_slice(&halves),
        )
        .create_view(&Default::default())
}

/// The world as the sun sees it: +X right, +Y up, looking along -Z.
fn sun_view(sun: Vec3) -> Mat4 {
    view::look_to_mat4(Vec3::ZERO, -sun, Vec3::Z)
}

/// Where a shadow map that covers `reach` looks: from the sun, at the world
/// around the camera, more of it ahead than behind. It moves in whole
/// texels, so shadow edges do not crawl.
fn sun_view_proj(camera: &Camera, sun: Vec3, reach: f32) -> Mat4 {
    let turn = sun_view(sun);
    let texel = 2.0 * reach / SHADOW_SIZE as f32;
    let c = turn.transform_point3(camera.eye + camera.forward() * reach * 0.6);
    let (x, y) = ((c.x / texel).round() * texel, (c.y / texel).round() * texel);
    let (r, z) = (reach, -turn.transform_point3(camera.eye).z);
    proj::orthographic(
        x - r,
        x + r,
        y - r,
        y + r,
        z - SHADOW_DEPTH,
        z + SHADOW_DEPTH,
    ) * turn
}

impl Renderer {
    /// A renderer drawing into textures of `format`, which should be an sRGB
    /// format: the shader writes linear colour.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let textures = Textures::new(device, queue);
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
        let with_material = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("blockout pictures"),
            bind_group_layouts: &[Some(&globals_layout), None, Some(&textures.layout)],
            immediate_size: 0,
        });
        let make = |s: PipelineSpec| color_pipeline(device, format, s);
        let solid = make(PipelineSpec {
            shader: &shader,
            layout: &layout,
            label: "solid",
            vs: "vs_main",
            fs: "fs_main",
            topology: TRIANGLES,
            cull: Some(wgpu::Face::Back),
            blend: None,
            depth_write: true,
        });
        let glass = make(PipelineSpec {
            shader: &shader,
            layout: &layout,
            label: "glass",
            vs: "vs_main",
            fs: "fs_main",
            topology: TRIANGLES,
            cull: None,
            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
            depth_write: false,
        });
        let pictures = Skins {
            solid: make(PipelineSpec {
                shader: &shader,
                layout: &with_material,
                label: "pictures",
                vs: "vs_main",
                fs: "fs_picture",
                topology: TRIANGLES,
                cull: Some(wgpu::Face::Back),
                blend: None,
                depth_write: true,
            }),
            glass: make(PipelineSpec {
                shader: &shader,
                layout: &with_material,
                label: "see-through pictures",
                vs: "vs_main",
                fs: "fs_picture",
                topology: TRIANGLES,
                cull: None,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                depth_write: false,
            }),
        };
        let overlay = make(PipelineSpec {
            shader: &shader,
            layout: &layout,
            label: "overlay",
            vs: "vs_line",
            fs: "fs_flat",
            topology: TRIANGLES,
            cull: None,
            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
            depth_write: false,
        });
        let lines = make(PipelineSpec {
            shader: &shader,
            layout: &layout,
            label: "lines",
            vs: "vs_line",
            fs: "fs_flat",
            topology: wgpu::PrimitiveTopology::LineList,
            cull: None,
            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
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
            pbr: Pbr::new(device, format, &globals_layout, &textures.layout),
            pictures,
            textures,
            started: Instant::now(),
            realistic: false,
            figure: None,
        }
    }

    /// Rebuilds what is drawn from `input`. Cheap enough to call on every
    /// change for blockout-sized levels.
    pub fn set_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        input: &crate::SceneInput,
    ) {
        self.sky = input.backdrop.sky;
        self.realistic = input.realistic;
        let geo = scene::build(input);
        if let Some(from) = input.pictures {
            let materials = &input.level.materials;
            self.textures.set(device, queue, materials, from);
        }
        if input.realistic {
            let light = input.light.map(|l| light_picture(device, queue, l));
            if light.is_some() || self.pbr.light_map.is_some() {
                self.pbr.light_map = light;
                // Made again with the new picture.
                self.pbr.targets = None;
            }
        }
        self.upload(device, &geo, &input.level.materials);
    }

    /// The lifts and the mannequin for the next frame, or none. They move
    /// every frame, so they are apart from the level. The camera sees the
    /// first `seen` indices; the others only throw a shadow, for the view
    /// from the body's own eyes.
    pub fn set_figure(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        figure: Option<(&Tris, u32)>,
    ) {
        let Some((tris, seen)) = figure.filter(|(t, _)| !t.indices.is_empty()) else {
            self.figure = None;
            return;
        };
        let vertices: &[u8] = bytemuck::cast_slice(&tris.vertices);
        let indices: &[u8] = bytemuck::cast_slice(&tris.indices);
        let fits = self.figure.as_ref().is_some_and(|f| {
            f.vertices.size() == vertices.len() as u64 && f.indices.size() == indices.len() as u64
        });
        if !fits {
            let make = |usage, size: usize| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("figure"),
                    size: size as u64,
                    usage: usage | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            };
            self.figure = Some(Figure {
                vertices: make(wgpu::BufferUsages::VERTEX, vertices.len()),
                indices: make(wgpu::BufferUsages::INDEX, indices.len()),
                count: 0,
                seen,
            });
        }
        if let Some(f) = &mut self.figure {
            queue.write_buffer(&f.vertices, 0, vertices);
            queue.write_buffer(&f.indices, 0, indices);
            f.count = tris.indices.len() as u32;
            f.seen = seen;
        }
    }

    fn upload(&mut self, device: &wgpu::Device, g: &Geometry, materials: &[Material]) {
        self.scene = GpuScene {
            solid: upload_tris(device, "solid", &g.solid),
            glass: upload_tris(device, "glass", &g.glass),
            overlay: upload_tris(device, "overlay", &g.overlay),
            pictures: g
                .pictures
                .iter()
                .filter_map(|(m, t)| {
                    Some(GpuPicture {
                        material: *m,
                        see: materials[*m].see,
                        tris: upload_tris(device, "pictures", t)?,
                    })
                })
                .collect(),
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
        let make = |label, format| texture(device, label, size, SAMPLE_COUNT, format, false);
        self.targets = Some(Targets {
            size,
            msaa: make("msaa colour", self.format),
            depth: make("depth", DEPTH_FORMAT),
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
        let sun = if self.realistic {
            // Lower, for shadows that show the shapes.
            Vec3::new(0.52, 0.85, 0.38).normalize()
        } else {
            Vec3::new(0.4, 1.0, 0.25).normalize()
        };
        let view_proj = camera.view_proj(aspect);
        let globals = Globals {
            view_proj: view_proj.to_cols_array_2d(),
            eye: camera.eye.extend(1.0).to_array(),
            sun: sun.extend(0.0).to_array(),
            background: [bg[0], bg[1], bg[2], 1.0],
            from_clip: view_proj.inverse().to_cols_array_2d(),
            sun_view_proj: SHADOW_REACH
                .map(|reach| sun_view_proj(camera, sun, reach).to_cols_array_2d()),
            shadow_reach: SHADOW_REACH,
            sun_right: sun_view(sun).row(0).truncate().extend(0.0).to_array(),
            sun_up: sun_view(sun).row(1).truncate().extend(0.0).to_array(),
            viewport: [x, y, w, h],
            params: [
                SHADOW_SIZE as f32,
                2.0 * SHADOW_DEPTH,
                h * 0.5 / (camera.fov_y * 0.5).tan(),
                // Starts again every hour, to stay exact.
                (self.started.elapsed().as_secs_f64() % 3600.0) as f32,
            ],
        };
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));

        if self.realistic {
            self.pbr.ensure_targets(device, size);
            self.realistic_passes(encoder, [x, y, w, h]);
        }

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
        let (mut solid, mut glass) = (&self.solid, &self.glass);
        let mut pictures = &self.pictures;
        if self.realistic
            && let Some(t) = &self.pbr.targets
        {
            (solid, glass) = (&self.pbr.solid, &self.pbr.glass);
            pictures = &self.pbr.pictures;
            pass.set_bind_group(1, &t.picture_bg, &[]);
            pass.set_pipeline(&self.pbr.sky);
            pass.draw(0..3, 0..1);
        }
        if let Some(t) = &self.scene.solid {
            draw(&mut pass, solid, t);
        }
        let (through, opaque): (Vec<_>, Vec<_>) = self
            .scene
            .pictures
            .iter()
            .partition(|p| matches!(p.see, See::Blend | See::Add));
        for p in opaque {
            pass.set_bind_group(2, &self.textures.groups[p.material], &[]);
            draw(&mut pass, &pictures.solid, &p.tris);
        }
        if let Some(f) = &self.figure {
            pass.set_pipeline(solid);
            f.draw(&mut pass, f.seen, 0..1);
        }
        if let Some((buf, n)) = &self.scene.lines {
            pass.set_pipeline(&self.lines);
            pass.set_vertex_buffer(0, buf.slice(..));
            pass.draw(0..*n, 0..1);
        }
        if let Some(t) = &self.scene.glass {
            draw(&mut pass, glass, t);
        }
        for p in through {
            pass.set_bind_group(2, &self.textures.groups[p.material], &[]);
            draw(&mut pass, &pictures.glass, &p.tris);
        }
        if let Some(t) = &self.scene.overlay {
            draw(&mut pass, &self.overlay, t);
        }
    }

    /// The passes before the picture: the sun's depth into each shadow map, the camera's depth,
    /// and the occlusion made from it.
    fn realistic_passes(&self, encoder: &mut wgpu::CommandEncoder, [x, y, w, h]: [f32; 4]) {
        let Some(targets) = &self.pbr.targets else {
            return;
        };
        let layers = self.pbr.shadow_layers.iter().zip(0u32..);
        let shadows = layers.map(|(view, i)| ("shadows", view, &self.pbr.sun_depth, Some(i)));
        let eye = ("camera depth", &targets.depth, &self.pbr.eye_depth, None);
        for (label, view, pipeline, map) in shadows.chain([eye]) {
            let from_eye = map.is_none();
            // The shader knows which shadow map it draws by the instance.
            let instance = map.unwrap_or(0)..map.unwrap_or(0) + 1;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            if from_eye {
                pass.set_viewport(x, y, w, h, 0.0, 1.0);
            }
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.globals_bg, &[]);
            if let Some(t) = &self.scene.solid {
                pass.set_vertex_buffer(0, t.vertices.slice(..));
                pass.set_index_buffer(t.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..t.count, 0, instance.clone());
            }
            // Only what has holes needs its picture here.
            let holes = |p: &&GpuPicture| p.see == See::Cutout;
            let all = &self.scene.pictures;
            for p in all.iter().filter(|p| p.see == See::Solid) {
                p.tris.draw(&mut pass, instance.clone());
            }
            if let Some(f) = &self.figure {
                f.draw(
                    &mut pass,
                    if from_eye { f.seen } else { f.count },
                    instance.clone(),
                );
            }
            pass.set_pipeline(match from_eye {
                true => &self.pbr.eye_depth_holes,
                false => &self.pbr.sun_depth_holes,
            });
            for p in all.iter().filter(holes) {
                pass.set_bind_group(2, &self.textures.groups[p.material], &[]);
                p.tris.draw(&mut pass, instance.clone());
            }
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("occlusion"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &targets.occlusion,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_viewport(x, y, w, h, 0.0, 1.0);
        pass.set_pipeline(&self.pbr.occlusion);
        pass.set_bind_group(0, &self.globals_bg, &[]);
        pass.set_bind_group(1, &targets.occlusion_bg, &[]);
        pass.draw(0..3, 0..1);
    }
}

impl GpuTris {
    fn draw(&self, pass: &mut wgpu::RenderPass, instance: std::ops::Range<u32>) {
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.count, 0, instance);
    }
}

impl Figure {
    fn draw(&self, pass: &mut wgpu::RenderPass, count: u32, instance: std::ops::Range<u32>) {
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..count, 0, instance);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn shaders_are_valid() {
        for src in [include_str!("shader.wgsl"), include_str!("pbr.wgsl")] {
            check_shader(src);
        }
    }

    fn check_shader(src: &str) {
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
        // Six mat4 and eight vec4.
        assert_eq!(std::mem::size_of::<super::Globals>(), 6 * 64 + 8 * 16);
        assert_eq!(std::mem::size_of::<super::Vertex>(), 88);
    }

    #[test]
    fn shadow_maps_cover_what_is_near_and_move_in_whole_texels() {
        use glam::Vec3;
        let sun = Vec3::new(0.52, 0.85, 0.38).normalize();
        let camera = |x: f32| crate::Camera {
            eye: Vec3::new(x, 1.7, 3.0),
            yaw: 0.7,
            pitch: -0.2,
            fov_y: 1.3,
            ortho: None,
        };
        for reach in super::SHADOW_REACH {
            let c = camera(0.0);
            let map = super::sun_view_proj(&c, sun, reach);
            // From a little behind the camera to well ahead of it.
            for along in [-0.3, 0.0, 1.0, 1.5] {
                let p = map.project_point3(c.eye + c.forward() * reach * along);
                assert!(
                    p.x.abs() < 1.0 && p.y.abs() < 1.0,
                    "{along} of {reach} m: {p}"
                );
                assert!((0.0..1.0).contains(&p.z));
            }
            let moved = super::sun_view_proj(&camera(0.123), sun, reach);
            let by = (moved.project_point3(c.eye) - map.project_point3(c.eye)) / 2.0
                * super::SHADOW_SIZE as f32;
            for by in [by.x, by.y] {
                assert!((by - by.round()).abs() < 0.05, "moved by {by} texels");
            }
        }
    }
}
