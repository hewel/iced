struct Mask {
    frame: vec4<f32>,
    offset: vec2<f32>,
    opacity: f32,
    radius: f32,
}

@group(0) @binding(0) var source: texture_2d_array<f32>;
@group(0) @binding(1) var<uniform> mask: Mask;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return vec4<f32>(x * 2.0 - 1.0, y * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    var alpha = mask.opacity;
    if mask.radius > 0.0 {
        let d = abs(pos.xy - mask.frame.xy) - mask.frame.zw + mask.radius;
        alpha *= clamp(mask.radius + 0.5 - length(max(d, vec2(0.0))), 0.0, 1.0);
    }
    return textureLoad(source, vec2<i32>(pos.xy - mask.offset), 0, 0) * alpha;
}
