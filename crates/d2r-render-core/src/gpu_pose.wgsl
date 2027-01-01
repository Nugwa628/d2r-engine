// Compute shader matching CPU raw20 linear-blend skinning (d2r-map::generation::object_pose::skin_meshes).
@group(0) @binding(0) var<storage, read> source: array<u32>;
@group(0) @binding(1) var<storage, read> pose: array<vec4<u32>>;
@group(0) @binding(2) var<storage, read_write> rows: array<u32>;

struct Blend {
    x: vec4<f32>,
    y: vec4<f32>,
    z: vec4<f32>,
}

fn bytes(word: u32) -> vec3<f32> {
    let b = vec3<i32>(vec3<u32>(word << 24u, word << 16u, word << 8u)) >> vec3<u32>(24u);
    return max(vec3<f32>(b) / 127.0, vec3<f32>(-1.0));
}

// Half-away-from-zero rounding before integer truncation, matching CPU round_for_cast.
fn nearest(v: vec3<f32>) -> vec3<i32> {
    return vec3<i32>(v + select(vec3<f32>(0.49999997), vec3<f32>(-0.49999997), v < vec3<f32>(0.0)));
}

fn turned(m: Blend, v: vec3<f32>) -> vec3<f32> {
    let d = vec3<f32>(
        v.x * m.x.x + v.y * m.x.y + v.z * m.x.z,
        v.x * m.y.x + v.y * m.y.y + v.z * m.y.z,
        v.x * m.z.x + v.y * m.z.y + v.z * m.z.z);
    let l = sqrt(d.x * d.x + d.y * d.y + d.z * d.z);
    return select(d, d / l, l > 0.0);
}

fn packed(v: vec3<f32>, last: u32) -> u32 {
    let b = vec3<u32>(nearest(clamp(v, vec3<f32>(-1.0), vec3<f32>(1.0)) * 127.0)) & vec3<u32>(255u);
    return b.x | (b.y << 8u) | (b.z << 16u) | (last & 0xff000000u);
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let head = pose[0];
    if id.x >= head.x {
        return;
    }
    let at = id.x * 12u;
    let v = bitcast<vec3<f32>>(vec3<u32>(source[at], source[at + 1u], source[at + 2u]));
    let normal = source[at + 3u];
    let tangent = source[at + 4u];
    let w = bitcast<vec4<f32>>(vec4<u32>(source[at + 6u], source[at + 7u], source[at + 8u], source[at + 9u]));
    let ab = source[at + 10u];
    let cd = source[at + 11u];
    let j = vec4<u32>(1u) + vec4<u32>(ab & 0xffffu, ab >> 16u, cd & 0xffffu, cd >> 16u) * 3u;
    let m = Blend(
        bitcast<vec4<f32>>(pose[j.x]) * w.x + bitcast<vec4<f32>>(pose[j.y]) * w.y
            + bitcast<vec4<f32>>(pose[j.z]) * w.z + bitcast<vec4<f32>>(pose[j.w]) * w.w,
        bitcast<vec4<f32>>(pose[j.x + 1u]) * w.x + bitcast<vec4<f32>>(pose[j.y + 1u]) * w.y
            + bitcast<vec4<f32>>(pose[j.z + 1u]) * w.z + bitcast<vec4<f32>>(pose[j.w + 1u]) * w.w,
        bitcast<vec4<f32>>(pose[j.x + 2u]) * w.x + bitcast<vec4<f32>>(pose[j.y + 2u]) * w.y
            + bitcast<vec4<f32>>(pose[j.z + 2u]) * w.z + bitcast<vec4<f32>>(pose[j.w + 2u]) * w.w);
    let p = vec3<f32>(
        v.x * m.x.x + v.y * m.x.y + v.z * m.x.z + m.x.w,
        v.x * m.y.x + v.y * m.y.y + v.z * m.y.z + m.y.w,
        v.x * m.z.x + v.y * m.z.y + v.z * m.z.z + m.z.w);
    let stored = vec3<u32>(clamp(nearest((p / bitcast<f32>(head.z)) * 32767.0), vec3<i32>(-32767), vec3<i32>(32767))) & vec3<u32>(0xffffu);
    let out = id.x * 5u;
    rows[out] = stored.x | (stored.y << 16u);
    rows[out + 1u] = stored.z | (head.y << 16u);
    rows[out + 2u] = packed(turned(m, bytes(normal)), normal);
    rows[out + 3u] = packed(turned(m, bytes(tangent)), tangent);
    rows[out + 4u] = source[at + 5u];
}
