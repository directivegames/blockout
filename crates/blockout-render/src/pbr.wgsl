// Realistic light for play mode: a sun with shadows, a daylight sky, and
// surfaces with a roughness and a metalness (physically based shading, or
// PBR). Colours are linear until the end, where they are fitted to what a
// screen can show.
//
// The passes, in order: the sun's depth (shadow maps), the camera's depth,
// the occlusion texture made from both, then the picture.

struct Globals {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    sun: vec4<f32>,
    background: vec4<f32>,
    // Clip space back to the world.
    from_clip: mat4x4<f32>,
    // The world to each shadow map, finest first.
    sun_view_proj: array<mat4x4<f32>, 4>,
    // Half the width each shadow map covers, in metres.
    shadow_reach: vec4<f32>,
    // The directions of the shadow maps' x and y in the world.
    sun_right: vec4<f32>,
    sun_up: vec4<f32>,
    // x, y, width, height of the picture, in pixels.
    viewport: vec4<f32>,
    // x: texels across a shadow map. y: metres its depth covers.
    // z: pixels a metre covers, one metre away. w: seconds.
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;

// For the picture.
@group(1) @binding(0) var shadow_maps: texture_depth_2d_array;
@group(1) @binding(1) var shadow_sampler: sampler_comparison;
@group(1) @binding(2) var occlusion_map: texture_2d<f32>;
@group(1) @binding(3) var smooth_sampler: sampler;
// The light of lamps, and how much of the sky is seen.
@group(1) @binding(5) var light_map: texture_2d<f32>;
// For the occlusion pass.
@group(1) @binding(4) var depth_map: texture_depth_2d;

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
    @location(3) grid: f32,
    // Roughness, metalness, glow.
    @location(4) material: vec3<f32>,
    @location(5) uv: vec2<f32>,
    @location(6) light: vec4<f32>,
    // Where the light is in its picture, if not less than 0.
    @location(7) spot: vec2<f32>,
};

struct VertexOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) grid: f32,
    @location(4) material: vec3<f32>,
    @location(5) uv: vec2<f32>,
    // Never read outside the face: past its edge is the light of another.
    @location(6) @interpolate(perspective, centroid) light: vec4<f32>,
    @location(7) @interpolate(perspective, centroid) spot: vec2<f32>,
};

@vertex
fn vs_pbr(v: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip = g.view_proj * vec4<f32>(v.pos, 1.0);
    out.world = v.pos;
    out.normal = v.normal;
    out.color = v.color;
    out.grid = v.grid;
    out.material = v.material;
    out.uv = v.uv;
    out.light = v.light;
    out.spot = v.spot;
    return out;
}

@vertex
fn vs_sun_depth(
    @location(0) pos: vec3<f32>,
    @builtin(instance_index) map: u32,
) -> @builtin(position) vec4<f32> {
    return g.sun_view_proj[map] * vec4<f32>(pos, 1.0);
}

@vertex
fn vs_eye_depth(@location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32> {
    return g.view_proj * vec4<f32>(pos, 1.0);
}

// The same two, for materials with holes.
struct HolesOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_sun_holes(
    @location(0) pos: vec3<f32>,
    @location(5) uv: vec2<f32>,
    @builtin(instance_index) map: u32,
) -> HolesOut {
    return HolesOut(g.sun_view_proj[map] * vec4<f32>(pos, 1.0), uv);
}

@vertex
fn vs_eye_holes(@location(0) pos: vec3<f32>, @location(5) uv: vec2<f32>) -> HolesOut {
    return HolesOut(g.view_proj * vec4<f32>(pos, 1.0), uv);
}

@fragment
fn fs_holes(in: HolesOut) {
    if textureSample(picture, picture_sampler, in.uv + m.scroll.xy * g.params.w).a < 0.5 {
        discard;
    }
}

// One triangle that covers the picture, at the far end of the depth range.
@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 1.0, 1.0);
}

const PI: f32 = 3.14159265;
const SUN_COLOR: vec3<f32> = vec3<f32>(3.5, 3.15, 2.65);

// The daylight sky in a direction, without the sun itself.
fn sky(dir: vec3<f32>) -> vec3<f32> {
    let up = dir.y;
    let zenith = vec3<f32>(0.16, 0.34, 0.72);
    let horizon = vec3<f32>(0.72, 0.82, 0.94);
    let ground = vec3<f32>(0.30, 0.29, 0.27);
    let above = mix(horizon, zenith, pow(clamp(up, 0.0, 1.0), 0.55));
    var c = mix(above, ground, smoothstep(0.0, 0.12, -up));
    // Paler and warmer around the sun.
    let s = max(dot(dir, g.sun.xyz), 0.0);
    c += vec3<f32>(1.0, 0.85, 0.6) * (0.18 * pow(s, 8.0) + 0.25 * pow(s, 90.0));
    return c;
}

// The sky's light on a surface facing `n`, from all directions together.
fn sky_light(n: vec3<f32>) -> vec3<f32> {
    let above = vec3<f32>(0.50, 0.57, 0.70);
    let side = vec3<f32>(0.47, 0.48, 0.50);
    let below = vec3<f32>(0.33, 0.31, 0.28);
    let level = mix(side, above, max(n.y, 0.0));
    return mix(level, below, max(-n.y, 0.0));
}

fn tone_map(c: vec3<f32>) -> vec3<f32> {
    // Krzysztof Narkowicz's fit of the ACES film curve.
    let x = c * 0.58;
    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14),
        vec3<f32>(0.0), vec3<f32>(1.0));
}

// The light that `tone_map` turns into `c`.
fn before_tone_map(c: vec3<f32>) -> vec3<f32> {
    // Bright light is eased toward the most the screen shows, not cut off,
    // so the light around a lamp fades without an edge.
    let over = max(c - 0.65, vec3<f32>(0.0));
    let y = min(c, vec3<f32>(0.65)) + 0.27 * over / (over + 0.27);
    let a = 2.51 - 2.43 * y;
    let b = 0.03 - 0.59 * y;
    return (sqrt(b * b + 4.0 * a * 0.14 * y) - b) / (2.0 * a) / 0.58;
}

fn world_at(pixel: vec2<f32>, depth: f32) -> vec3<f32> {
    let uv = (pixel - g.viewport.xy) / g.viewport.zw;
    let h = g.from_clip * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    return h.xyz / h.w;
}

@fragment
fn fs_sky(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let dir = normalize(world_at(at.xy, 1.0) - g.eye.xyz);
    let disc = smoothstep(0.9994, 0.9998, dot(dir, g.sun.xyz));
    return vec4<f32>(tone_map(sky(dir) + disc * SUN_COLOR * 4.0), 1.0);
}

// How much of the sky and nearby light a point misses because something is
// close to it: 1 in the open, less in corners and under things. From the
// depth picture (scalable ambient obscurance, McGuire and others, 2012).
@fragment
fn fs_occlusion(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let px = vec2<i32>(at.xy);
    let depth = textureLoad(depth_map, px, 0);
    if depth >= 1.0 {
        return vec4<f32>(1.0);
    }
    let p = world_at(at.xy, depth);
    // The face's direction, from the neighbours on the same face.
    let l = world_at(at.xy + vec2<f32>(-1.0, 0.0), textureLoad(depth_map, px + vec2<i32>(-1, 0), 0));
    let r = world_at(at.xy + vec2<f32>(1.0, 0.0), textureLoad(depth_map, px + vec2<i32>(1, 0), 0));
    let u = world_at(at.xy + vec2<f32>(0.0, -1.0), textureLoad(depth_map, px + vec2<i32>(0, -1), 0));
    let d = world_at(at.xy + vec2<f32>(0.0, 1.0), textureLoad(depth_map, px + vec2<i32>(0, 1), 0));
    var dx = r - p;
    if distance(l, p) < distance(r, p) { dx = p - l; }
    var dy = d - p;
    if distance(u, p) < distance(d, p) { dy = p - u; }
    let n = normalize(cross(dy, dx));

    let radius = 0.7;
    let away = distance(p, g.eye.xyz);
    let reach = min(radius * g.params.z / away, 220.0);
    if reach < 2.0 {
        return vec4<f32>(1.0);
    }
    // A turn that differs in each pixel of a 4 by 4 block; the picture
    // averages the block.
    let cell = vec2<u32>(px) % vec2<u32>(4u);
    let turn = f32((cell.x * 5u + cell.y * 7u + (cell.x ^ cell.y) * 2u) % 16u) / 16.0;
    let lo = g.viewport.xy;
    let hi = g.viewport.xy + g.viewport.zw - 1.0;
    var sum = 0.0;
    let count = 14;
    for (var i = 0; i < count; i++) {
        let t = (f32(i) + 0.5 + turn * 0.5) / f32(count);
        let angle = (t * 5.0 + turn) * 2.0 * PI;
        let q = at.xy + vec2<f32>(cos(angle), sin(angle)) * t * reach;
        if any(q < lo) || any(q > hi) { continue; }
        let qd = textureLoad(depth_map, vec2<i32>(q), 0);
        let v = world_at(floor(q) + 0.5, qd) - p;
        let vv = dot(v, v);
        let f = max(radius * radius - vv, 0.0);
        sum += f * f * f * max((dot(v, n) - 0.012 - 0.001 * away) / (0.01 + vv), 0.0);
    }
    let r6 = pow(radius, 6.0);
    let open = max(0.3, 1.0 - sum * 1.5 * radius / (r6 * f32(count)));
    return vec4<f32>(open, open, open, 1.0);
}

// The average of the 4 by 4 block around a pixel.
fn occlusion(at: vec2<f32>) -> f32 {
    let size = vec2<f32>(textureDimensions(occlusion_map));
    var sum = 0.0;
    // Each read is where four pixels meet, so it averages those four.
    for (var i = 0u; i < 4u; i++) {
        let o = vec2<f32>(f32(i & 1u), f32(i >> 1u)) * 2.0 - 1.5;
        sum += textureSampleLevel(occlusion_map, smooth_sampler, (at + o) / size, 0.0).r;
    }
    return sum * 0.25;
}

// A value from 0 to 1 that differs evenly between neighbouring pixels
// (interleaved gradient noise, Jorge Jimenez).
fn dither(at: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(floor(at), vec2<f32>(0.06711056, 0.00583715))));
}

// Point `i` of a spiral that winds out from the middle.
fn spiral(i: i32, turn: f32) -> vec2<f32> {
    let a = f32(i) * 2.39996323 + turn * 2.0 * PI;
    return vec2<f32>(cos(a), sin(a));
}

// Half the width of a shadow's soft edge, for each metre between what casts
// it and where it falls. The real sun's is 0.005.
const SUN_SPREAD: f32 = 0.012;
// The widest soft edge, in metres.
const SOFTEST: f32 = 0.2;

// How much of the sun reaches a point: 0 in shadow, 1 in the light. Edges
// are sharp where the shadow meets what casts it, and get softer away from
// it (after "percentage-closer soft shadows", Fernando 2005).
fn sunlight(world: vec3<f32>, n: vec3<f32>, at: vec2<f32>) -> f32 {
    let turn = dither(at);
    // The finest map the point is in. Near a map's edge some pixels take
    // the next one already, so the change does not show as a line.
    var map = 0;
    var fade = 0.0;
    for (; map < 4; map++) {
        let q = (g.sun_view_proj[map] * vec4<f32>(world, 1.0)).xy;
        fade = smoothstep(0.86, 0.96, max(abs(q.x), abs(q.y)));
        if fade <= turn { break; }
    }
    if map == 4 { return 1.0; }

    let size = g.params.x;
    let deep = g.params.y;
    let reach = g.shadow_reach[map];
    let texel = 2.0 * reach / size;
    // Started a little off the face, or it would shade itself.
    let p = g.sun_view_proj[map] * vec4<f32>(world + n * texel * 1.5, 1.0);
    let uv = p.xy * vec2<f32>(0.5, -0.5) + 0.5;
    // How much nearer to the sun the face itself gets, for each metre
    // sideways: other points are compared with the face, not with this
    // point, so a wide edge does not shade the face it falls on.
    let slope = -vec2<f32>(dot(n, g.sun_right.xyz), dot(n, g.sun_up.xyz))
        / max(dot(n, g.sun.xyz), 0.12);
    let to_uv = vec2<f32>(0.5, -0.5) / reach;

    // How far off is what covers the sun? Look around, and count only what
    // is inside the cone from this point to the sun's disc.
    var sum = 0.0;
    var found = 0.0;
    for (var i = 0; i < 16; i++) {
        // The first looks straight at the sun, so what is right in the way
        // is never missed.
        let away = select(0.0, (f32(i) - 1.0 + turn) / 15.0 * SOFTEST, i > 0);
        let o = spiral(i, turn) * away;
        let q = clamp((uv + o * to_uv) * size, vec2<f32>(0.0), vec2<f32>(size - 1.0));
        let d = textureLoad(shadow_maps, vec2<i32>(q), map, 0);
        let above = (p.z - d) * deep - dot(slope, o);
        if above > texel && above * SUN_SPREAD + texel >= away {
            sum += above;
            found += 1.0;
        }
    }
    var soft = texel * 1.6;
    if found > 0.0 {
        soft = clamp(sum / found * SUN_SPREAD, soft, SOFTEST);
    }
    // A wide edge needs more points to be smooth.
    let count = select(16, 32, soft > texel * 4.0);
    sum = 0.0;
    for (var i = 0; i < count; i++) {
        let o = spiral(i, turn) * sqrt((f32(i) + 0.5) / f32(count)) * soft;
        let z = p.z - (dot(slope, o) + texel * 0.5) / deep;
        sum += textureSampleCompareLevel(shadow_maps, shadow_sampler, uv + o * to_uv, map, z);
    }
    // Eased at both ends, which hides the grain where an edge starts.
    let lit = smoothstep(0.0, 1.0, sum / f32(count));
    // The last map ends somewhere; fade instead of a hard edge.
    return select(lit, mix(lit, 1.0, fade), map == 3);
}

fn hash(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2<f32>(0.1031, 0.1030));
    let r = q + dot(q, q.yx + 33.33);
    return fract((r.x + r.y) * (r.x * 7.31 + 1.7));
}

fn noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let s = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(hash(i), hash(i + vec2<f32>(1.0, 0.0)), s.x),
        mix(hash(i + vec2<f32>(0.0, 1.0)), hash(i + vec2<f32>(1.0, 1.0)), s.x),
        s.y);
}

fn grid_line(coord: vec2<f32>, spacing: f32) -> f32 {
    let c = coord / spacing;
    let w = max(fwidth(c), vec2<f32>(1e-5));
    let d = abs(fract(c - 0.5) - 0.5) / w;
    let line = 1.0 - min(min(d.x, d.y), 1.0);
    let crowd = 1.0 - smoothstep(0.15, 0.45, max(w.x, w.y));
    return line * crowd;
}

// The light of lamps on a place, and how much of the sky it sees.
fn lamps(light: vec4<f32>, spot: vec2<f32>) -> vec4<f32> {
    if spot.x < 0.0 {
        return max(light, vec4<f32>(0.0));
    }
    return textureSampleLevel(light_map, smooth_sampler, spot, 0.0);
}

@fragment
fn fs_pbr(in: VertexOut) -> @location(0) vec4<f32> {
    let n = normalize(in.normal);
    let a = abs(n);
    var uv = in.world.xz;
    if a.x >= a.y && a.x >= a.z {
        uv = in.world.zy;
    } else if a.z >= a.y {
        uv = in.world.xy;
    }
    let major = grid_line(uv, 1.0);
    let minor = grid_line(uv, 0.25);

    // Level pieces (those with a grid) get uneven plaster; the grid stays,
    // fainter, so the scale still reads.
    let blotch = noise(uv * 0.9) * 0.6 + noise(uv * 3.7 + 11.0) * 0.4 - 0.5;
    var base = in.color.rgb * (1.0 + in.grid * 0.14 * blotch);
    base *= 1.0 - in.grid * (0.22 * major + 0.06 * minor * (1.0 - major));
    let rough = clamp(in.material.x + in.grid * 0.16 * blotch, 0.08, 1.0);
    let glow = in.color.rgb * in.material.z;
    let color = shade(in.world, n, in.clip.xy, base, rough, in.material.y, glow,
        lamps(in.light, in.spot));
    return vec4<f32>(tone_map(color), in.color.a);
}

// How much the air hides of a point.
fn haze(world: vec3<f32>) -> f32 {
    let far = distance(world, g.eye.xyz);
    return (1.0 - exp(-max(far - 25.0, 0.0) * 0.0035)) * 0.8;
}

// Faces with a material. Colours are already weighted by how much they
// cover, so light alone can be added.
@fragment
fn fs_picture(in: VertexOut) -> @location(0) vec4<f32> {
    let p = textureSample(picture, picture_sampler, in.uv + m.scroll.xy * g.params.w);
    let shine = textureSample(glow_picture, picture_sampler, in.uv + m.scroll.zw * g.params.w).rgb;
    if m.see.y == 1.0 && p.a < 0.5 { discard; }
    let base = p.rgb * m.color.rgb * in.color.rgb;
    if m.see.y == 3.0 {
        return vec4<f32>(tone_map(base) * (1.0 - haze(in.world)), 0.0);
    }
    let rough = clamp(mix(m.light.x, 0.3, m.see.x * p.a), 0.08, 1.0);
    let glow = select(base, shine * 1.5, m.light.w == 1.0) * m.light.z;
    let color = shade(in.world, normalize(in.normal), in.clip.xy, min(base, vec3<f32>(0.9)),
        rough, m.light.y, glow, lamps(in.light, in.spot));
    let cover = select(1.0, p.a * m.color.a, m.see.y == 2.0);
    return vec4<f32>(tone_map(color) * cover, cover);
}

// The light that comes from a point on a surface to the eye. `at` is its
// pixel.
fn shade(
    world: vec3<f32>,
    n: vec3<f32>,
    at: vec2<f32>,
    base: vec3<f32>,
    rough: f32,
    metal: f32,
    glow: vec3<f32>,
    lamps: vec4<f32>,
) -> vec3<f32> {
    let v = normalize(g.eye.xyz - world);
    let l = g.sun.xyz;
    let f0 = mix(vec3<f32>(0.04), base, metal);
    let diffuse = base * (1.0 - metal);

    // The sun: Lambert, and GGX for the shine.
    let h = normalize(v + l);
    let nl = max(dot(n, l), 0.0);
    let nv = max(dot(n, v), 1e-3);
    let nh = max(dot(n, h), 0.0);
    let vh = max(dot(v, h), 0.0);
    let al = rough * rough;
    let a2 = al * al;
    let dd = nh * nh * (a2 - 1.0) + 1.0;
    let dist = a2 / (PI * dd * dd);
    let vis = 0.5 / max(nl * sqrt(nv * nv * (1.0 - a2) + a2) + nv * sqrt(nl * nl * (1.0 - a2) + a2), 1e-4);
    let fres = f0 + (1.0 - f0) * pow(1.0 - vh, 5.0);
    var sun = 0.0;
    if nl > 0.0 {
        sun = sunlight(world, n, at);
    }
    var color = (diffuse / PI * (1.0 - fres) * PI * 0.55 + dist * vis * fres) * SUN_COLOR * nl * sun;

    // The sky, by direction and by mirror direction. The second part is
    // Karis's fit of how much of it a rough surface sends back.
    let open = occlusion(at);
    let c0 = vec4<f32>(-1.0, -0.0275, -0.572, 0.022);
    let c1 = vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let k = rough * c0 + c1;
    let a004 = min(k.x * k.x, exp2(-9.28 * nv)) * k.x + k.y;
    let env = f0 * (-1.04 * a004 + k.z) + 1.04 * a004 + k.w;
    let mirror = reflect(-v, n);
    let shine = mix(sky(mirror), sky_light(mirror), smoothstep(0.1, 0.7, rough));
    // A face in shadow mostly mirrors walls, not the sky.
    let sees_sky = mix(0.35, 1.0, sun);
    // Indoors there is less of the sky, but it never gets quite dark. Some
    // of its light also comes by way of other walls.
    let sky_in = mix(0.25, 1.0, sqrt(lamps.a));
    color += (diffuse * sky_light(n) + shine * env * sees_sky) * open * sky_in;
    // The light of lamps says how bright it looks in the end. The film curve
    // would make dark pictures much darker, so undo it.
    color += before_tone_map(diffuse * pow(lamps.rgb, vec3<f32>(2.2))) * open;
    color += glow;
    let air = haze(world) * smoothstep(0.0, 0.4, lamps.a);
    return mix(color, sky(normalize(vec3<f32>(-v.x, 0.02, -v.z))), air);
}
