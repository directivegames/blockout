// Blockout's shapes: flat colours by role, a sun and sky light, and a grid
// on every surface so the scale always reads. Colours are linear; the
// target is an sRGB texture.

struct Globals {
    view_proj: mat4x4<f32>,
    // xyz: the camera's position.
    eye: vec4<f32>,
    // xyz: toward the sun, unit length.
    sun: vec4<f32>,
    // rgb: the background (fog) colour, linear.
    background: vec4<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;

// The material of a surface.
struct Material {
    // The last is how much it covers of what is behind it.
    color: vec4<f32>,
    // Roughness, metalness, glow, and 1 when the glow has its own picture.
    light: vec4<f32>,
    // How far the picture moves in a second, and the picture of the glow.
    scroll: vec4<f32>,
    // x: 1 when the see-through channel says where it shines. y: what can
    // be seen through: 0 nothing, 1 holes, 2 all, 3 only light.
    see: vec4<f32>,
};
@group(2) @binding(0) var<uniform> m: Material;
@group(2) @binding(1) var picture: texture_2d<f32>;
@group(2) @binding(2) var glow_picture: texture_2d<f32>;
@group(2) @binding(3) var picture_sampler: sampler;

struct VertexIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    // 1: draw the grid on it; 0: plain.
    @location(3) grid: f32,
    @location(5) uv: vec2<f32>,
};

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) grid: f32,
    @location(4) uv: vec2<f32>,
};

fn transform(v: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip = g.view_proj * vec4<f32>(v.pos, 1.0);
    out.world = v.pos;
    out.normal = v.normal;
    out.color = v.color;
    out.grid = v.grid;
    out.uv = v.uv;
    return out;
}

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    return transform(v);
}

// Lines and overlays: pulled a little toward the camera so they sit on top
// of the faces they lie on. In perspective that is a part of the way there:
// 3 cm at 10 metres, so what is behind a wall does not show through it.
@vertex
fn vs_line(v: VertexIn) -> VertexOut {
    var out = transform(v);
    let flat_view = g.view_proj[0].w == 0.0 && g.view_proj[1].w == 0.0 && g.view_proj[2].w == 0.0;
    if flat_view {
        out.clip.z = max(out.clip.z - 0.00001 * out.clip.w, 0.0);
    } else {
        let at = g.view_proj * vec4<f32>(mix(v.pos, g.eye.xyz, 0.003), 1.0);
        out.clip.z = clamp(at.z / at.w, 0.0, 1.0) * out.clip.w;
    }
    return out;
}

// How much a point lies on a grid line of the given spacing: 1 on the
// line, 0 away from it, about one pixel wide, fading out where lines would
// crowd together.
fn grid_line(coord: vec2<f32>, spacing: f32) -> f32 {
    let c = coord / spacing;
    let w = max(fwidth(c), vec2<f32>(1e-5));
    let d = abs(fract(c - 0.5) - 0.5) / w;
    let line = 1.0 - min(min(d.x, d.y), 1.0);
    let crowd = 1.0 - smoothstep(0.15, 0.45, max(w.x, w.y));
    return line * crowd;
}

fn light(n: vec3<f32>) -> vec3<f32> {
    let sun = max(dot(n, g.sun.xyz), 0.0);
    let sky = mix(vec3<f32>(0.55, 0.52, 0.50), vec3<f32>(1.0, 1.0, 1.05), n.y * 0.5 + 0.5);
    return 0.62 * sky + 0.55 * sun * vec3<f32>(1.0, 0.97, 0.9);
}

fn fog(world: vec3<f32>) -> f32 {
    return smoothstep(120.0, 600.0, length(world - g.eye.xyz));
}

// Faces with a material. Colours are already weighted by how much they
// cover, so light alone can be added.
@fragment
fn fs_picture(in: VertexOut) -> @location(0) vec4<f32> {
    let p = textureSample(picture, picture_sampler, in.uv);
    let shine = textureSample(glow_picture, picture_sampler, in.uv).rgb;
    if m.see.y == 1.0 && p.a < 0.5 { discard; }
    let far = fog(in.world);
    let base = p.rgb * m.color.rgb * in.color.rgb;
    if m.see.y == 3.0 {
        return vec4<f32>(base * (1.0 - far), 0.0);
    }
    let glow = select(base, shine, m.light.w == 1.0) * m.light.z;
    let color = mix(base * light(normalize(in.normal)) + glow, g.background.rgb, far);
    let cover = select(1.0, p.a * m.color.a, m.see.y == 2.0);
    return vec4<f32>(color * cover, cover);
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let n = normalize(in.normal);
    let a = abs(n);
    // The two world axes across the face.
    var uv = in.world.xz;
    if a.x >= a.y && a.x >= a.z {
        uv = in.world.zy;
    } else if a.z >= a.y {
        uv = in.world.xy;
    }
    let major = grid_line(uv, 1.0);
    let minor = grid_line(uv, 0.25);

    var color = in.color.rgb * light(n);
    color = color * (1.0 - in.grid * (0.32 * major + 0.12 * minor * (1.0 - major)));

    color = mix(color, g.background.rgb, fog(in.world));
    return vec4<f32>(color, in.color.a);
}

// Unlit: lines, tints and ribbons.
@fragment
fn fs_flat(in: VertexOut) -> @location(0) vec4<f32> {
    return in.color;
}
