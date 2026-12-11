// Dual-pass Kawase blur shader for real-time frosted-glass backdrop.
// Runs on Intel Arc iGPU with zero CPU readback.

struct BlurParams {
    texel_size: vec2<f32>,
    offset: f32,
    _pad: f32,
};

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_sampler: sampler;
@group(0) @binding(2) var<uniform> params: BlurParams;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) idx: u32) -> VsOut {
    // Fullscreen triangle covering [-1, 1] x [-1, 1]
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -3.0),
        vec2<f32>(-1.0,  1.0),
        vec2<f32>( 3.0,  1.0),
    );
    let p = positions[idx];
    var out: VsOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.uv = vec2<f32>((p.x + 1.0) * 0.5, (1.0 - p.y) * 0.5);
    return out;
}

@fragment
fn fs_kawase_down(in: VsOut) -> @location(0) vec4<f32> {
    let half = params.texel_size * params.offset;
    var sum = textureSample(src_tex, src_sampler, in.uv) * 4.0;
    sum += textureSample(src_tex, src_sampler, in.uv + vec2<f32>(-half.x, -half.y));
    sum += textureSample(src_tex, src_sampler, in.uv + vec2<f32>( half.x, -half.y));
    sum += textureSample(src_tex, src_sampler, in.uv + vec2<f32>(-half.x,  half.y));
    sum += textureSample(src_tex, src_sampler, in.uv + vec2<f32>( half.x,  half.y));
    return sum / 8.0;
}

@fragment
fn fs_kawase_up(in: VsOut) -> @location(0) vec4<f32> {
    let d = params.texel_size * params.offset;
    var sum = vec4<f32>(0.0);
    sum += textureSample(src_tex, src_sampler, in.uv + vec2<f32>(-d.x * 2.0, 0.0));
    sum += textureSample(src_tex, src_sampler, in.uv + vec2<f32>(-d.x,  d.y)) * 2.0;
    sum += textureSample(src_tex, src_sampler, in.uv + vec2<f32>( 0.0,  d.y * 2.0));
    sum += textureSample(src_tex, src_sampler, in.uv + vec2<f32>( d.x,  d.y)) * 2.0;
    sum += textureSample(src_tex, src_sampler, in.uv + vec2<f32>( d.x * 2.0, 0.0));
    sum += textureSample(src_tex, src_sampler, in.uv + vec2<f32>( d.x, -d.y)) * 2.0;
    sum += textureSample(src_tex, src_sampler, in.uv + vec2<f32>( 0.0, -d.y * 2.0));
    sum += textureSample(src_tex, src_sampler, in.uv + vec2<f32>(-d.x, -d.y)) * 2.0;
    return sum / 12.0;
}
