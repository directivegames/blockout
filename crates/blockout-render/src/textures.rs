//! The pictures of materials on the GPU.

use std::collections::{BTreeSet, HashMap};
use std::time::{Instant, SystemTime};

use blockout_core::material::{Material, Pictures, See};
use wgpu::util::DeviceExt as _;

use crate::scene::linear3;

/// Larger pictures are made smaller.
const LARGEST: u32 = 2048;
/// Files are looked at again after this long, in case they changed.
const LOOK_AGAIN: f32 = 1.0;

/// A material as the shaders read it.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniform {
    color: [f32; 4],
    /// Roughness, metalness, glow, and 1 when the glow has its own picture.
    light: [f32; 4],
    /// How far the picture moves in a second, and the picture of the glow.
    scroll: [f32; 4],
    /// 1 when the see-through channel says where it shines; what can be
    /// seen through: 0 nothing, 1 holes, 2 all, 3 only light.
    see: [f32; 4],
}

fn uniform(m: &Material, has_glow: bool) -> Uniform {
    let [r, g, b] = linear3(m.color).map(|c| c * m.bright);
    let see = match m.see {
        See::Solid => 0.0,
        See::Cutout => 1.0,
        See::Blend => 2.0,
        See::Add => 3.0,
    };
    Uniform {
        color: [r, g, b, m.cover.min(1.0)],
        light: [m.rough, m.metal, m.glow, f32::from(u8::from(has_glow))],
        scroll: [m.scroll[0], m.scroll[1], m.glow_scroll[0], m.glow_scroll[1]],
        see: [f32::from(u8::from(m.gloss)), see, 0.0, 0.0],
    }
}

struct Picture {
    view: Option<wgpu::TextureView>,
    /// When the file was last written.
    stamp: Option<SystemTime>,
}

/// Loads pictures once, and makes what the shaders need for each material.
pub struct Textures {
    pub layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    white: wgpu::TextureView,
    from: Pictures,
    pictures: HashMap<String, Picture>,
    looked: Option<Instant>,
    materials: Vec<Material>,
    pub groups: Vec<wgpu::BindGroup>,
}

impl Textures {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let picture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("material"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                picture(1),
                picture(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("material"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 8,
            ..Default::default()
        });
        Self {
            layout,
            sampler,
            white: upload(device, queue, 1, 1, vec![255; 4]),
            from: Pictures::default(),
            pictures: HashMap::new(),
            looked: None,
            materials: Vec::new(),
            groups: Vec::new(),
        }
    }

    /// Gets `materials` ready to draw, with pictures from `from`. A picture
    /// that cannot be read is white, so its material shows only its colour.
    pub fn set(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        materials: &[Material],
        from: &Pictures,
    ) {
        let mut same = self.materials == materials;
        if self.from != *from {
            self.pictures.clear();
            self.from = from.clone();
            same = false;
        } else if same
            && self
                .looked
                .is_some_and(|t| t.elapsed().as_secs_f32() < LOOK_AGAIN)
        {
            return;
        }
        self.looked = Some(Instant::now());
        let names: BTreeSet<&str> = materials.iter().flat_map(|m| m.images()).collect();
        self.pictures.retain(|n, _| names.contains(n.as_str()));
        for name in names {
            let written = |f: std::path::PathBuf| std::fs::metadata(f).ok()?.modified().ok();
            let stamp = match from.kept.contains_key(name) {
                true => None,
                false => from.file(name).and_then(written),
            };
            if self.pictures.get(name).is_some_and(|p| p.stamp == stamp) {
                continue;
            }
            same = false;
            let view = decode(from, name).map(|(w, h, px)| upload(device, queue, w, h, px));
            self.pictures
                .insert(name.to_string(), Picture { view, stamp });
        }
        if same {
            return;
        }
        self.materials = materials.to_vec();
        let view = |name: &str| self.pictures.get(name).and_then(|p| p.view.as_ref());
        self.groups = materials
            .iter()
            .map(|m| {
                let glow = view(&m.glow_image);
                let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("material"),
                    contents: bytemuck::bytes_of(&uniform(m, glow.is_some())),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                let picture =
                    |v: Option<_>| wgpu::BindingResource::TextureView(v.unwrap_or(&self.white));
                let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("material"),
                    layout: &self.layout,
                    entries: &[
                        entry(0, buffer.as_entire_binding()),
                        entry(1, picture(view(&m.image))),
                        entry(2, picture(glow)),
                        entry(3, wgpu::BindingResource::Sampler(&self.sampler)),
                    ],
                })
            })
            .collect();
    }
}

/// The colour of the light a material gives, as strong as can be.
pub fn light_color(from: &Pictures, m: &Material) -> [f32; 3] {
    let image = match m.glow_image.is_empty() {
        true => &m.image,
        false => &m.glow_image,
    };
    let mut sum = [0.0f32; 3];
    if let Some((_, _, px)) = decode(from, image) {
        for p in px.as_chunks::<4>().0.iter() {
            for i in 0..3 {
                sum[i] += f32::from(p[i]);
            }
        }
    }
    if sum == [0.0; 3] {
        sum = [1.0; 3];
    }
    let c = [0, 1, 2].map(|i| sum[i] * m.color[i]);
    let most = c.into_iter().fold(f32::MIN_POSITIVE, f32::max);
    c.map(|v| v / most)
}

fn decode(from: &Pictures, name: &str) -> Option<(u32, u32, Vec<u8>)> {
    let bytes = from.read(name).ok()?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    reader.limits(limits);
    let px = reader.decode().ok()?.into_rgba8();
    let (mut w, mut h) = px.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let mut px = px.into_raw();
    while w.max(h) > LARGEST {
        (w, h, px) = half(w, h, &px);
    }
    Some((w, h, px))
}

/// The picture at half its size. Colours are averaged as light, not as the
/// numbers in the file, which would come out too dark.
fn half(w: u32, h: u32, px: &[u8]) -> (u32, u32, Vec<u8>) {
    use std::sync::LazyLock;
    static LIGHT: LazyLock<[f32; 256]> =
        LazyLock::new(|| std::array::from_fn(|i| crate::scene::linear(i as f32 / 255.0)));
    let light = &*LIGHT;
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = Vec::with_capacity((nw * nh * 4) as usize);
    for y in 0..nh {
        for x in 0..nw {
            let mut sum = [0.0f32; 4];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (sx, sy) = ((x * 2 + dx).min(w - 1), (y * 2 + dy).min(h - 1));
                let i = ((sy * w + sx) * 4) as usize;
                for k in 0..3 {
                    sum[k] += light[usize::from(px[i + k])];
                }
                sum[3] += f32::from(px[i + 3]);
            }
            for v in &sum[..3] {
                let v = v / 4.0;
                let s = if v <= 0.003_130_8 {
                    v * 12.92
                } else {
                    1.055 * v.powf(1.0 / 2.4) - 0.055
                };
                out.push((s * 255.0 + 0.5) as u8);
            }
            out.push((sum[3] / 4.0 + 0.5) as u8);
        }
    }
    (nw, nh, out)
}

/// Puts a picture on the GPU, with all its smaller sizes for far away.
fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    mut px: Vec<u8>,
) -> wgpu::TextureView {
    let levels = width.max(height).ilog2() + 1;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("picture"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let (mut w, mut h) = (width, height);
    for level in 0..levels {
        if level > 0 {
            (w, h, px) = half(w, h, &px);
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &px,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }
    texture.create_view(&Default::default())
}

#[cfg(test)]
mod tests {
    use super::half;

    #[test]
    fn half_of_black_and_white_is_as_light_as_both_together() {
        let mut px = [0, 0, 0, 0].repeat(2);
        px.extend([255; 8]);
        let (w, h, out) = half(2, 2, &px);
        assert_eq!((w, h, out), (1, 1, vec![188, 188, 188, 128]));
        assert_eq!(half(4, 1, &[9; 16]).0, 2);
    }
}
