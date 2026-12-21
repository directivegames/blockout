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

struct VertexIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    // 1: draw the grid on it; 0: plain.
    @location(3) grid: f32,
};

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) grid: f32,
};

fn transform(v: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip = g.view_proj * vec4<f32>(v.pos, 1.0);
    out.world = v.pos;
    out.normal = v.normal;
    out.color = v.color;
    out.grid = v.grid;
    return out;
}

@vertex
fn vs_main(v: VertexIn) -> VertexOut {
    return transform(v);
}

// Lines and overlays: pulled a little toward the camera so they sit on top
// of the faces they lie on.
@vertex
fn vs_line(v: VertexIn) -> VertexOut {
    var out = transform(v);
    out.clip.z = max(out.clip.z - 0.0004 * out.clip.w, 0.0);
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

    let sun = max(dot(n, g.sun.xyz), 0.0);
    let sky = mix(vec3<f32>(0.55, 0.52, 0.50), vec3<f32>(1.0, 1.0, 1.05), n.y * 0.5 + 0.5);
    var color = in.color.rgb * (0.62 * sky + 0.55 * sun * vec3<f32>(1.0, 0.97, 0.9));
    color = color * (1.0 - in.grid * (0.32 * major + 0.12 * minor * (1.0 - major)));

    let dist = length(in.world - g.eye.xyz);
    let fog = smoothstep(120.0, 600.0, dist);
    color = mix(color, g.background.rgb, fog);
    return vec4<f32>(color, in.color.a);
}

// Unlit: lines, tints and ribbons.
@fragment
fn fs_flat(in: VertexOut) -> @location(0) vec4<f32> {
    return in.color;
}
