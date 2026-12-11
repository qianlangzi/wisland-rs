// Wisland liquid-glass fill, stroke, shadow, and edge breathing-glow shaders.
// Outputs premultiplied RGBA for Windows DirectComposition (DXGI_ALPHA_MODE_PREMULTIPLIED).

struct GlassUniforms {
    viewport_size: vec2<f32>,
    // Body bounding box in logical pixels: (left, top, width, height)
    body_rect: vec4<f32>,
    // Glass tint color 1 (sRGB 0..1, straight alpha)
    tint1: vec4<f32>,
    // Glass tint color 2 (for gradient themes like "sky"; alpha == 0 disables gradient)
    tint2: vec4<f32>,
    // Top rim highlight & bottom rim highlight (straight alpha)
    rim_top: vec4<f32>,
    rim_bottom: vec4<f32>,
    // Outer subtle outline color
    outline: vec4<f32>,
    // Breathing glow color & alpha (rgb = light color, a = current breath intensity 0..1)
    breath_color: vec4<f32>,
    // x = edge index (0=top, 1=bottom, 2=left, 3=right), y = breath_band_px, z = has_backdrop (0 or 1), w = backdrop_fade (0..1)
    flags: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: GlassUniforms;
@group(0) @binding(1) var backdrop_tex: texture_2d<f32>;
@group(0) @binding(2) var backdrop_sampler: sampler;

struct VertexIn {
    @location(0) pos: vec2<f32>,
    // Optional per-vertex color/alpha override (used for shadow / stroke passes)
    @location(1) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) logical_pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

fn logical_to_clip(pos: vec2<f32>, viewport: vec2<f32>) -> vec4<f32> {
    let ndc_x = (pos.x / viewport.x) * 2.0 - 1.0;
    let ndc_y = 1.0 - (pos.y / viewport.y) * 2.0;
    return vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
}

@vertex
fn vs_main(in: VertexIn) -> VsOut {
    var out: VsOut;
    out.clip_pos = logical_to_clip(in.pos, u.viewport_size);
    out.logical_pos = in.pos;
    out.uv = in.pos / u.viewport_size;
    out.color = in.color;
    return out;
}

// Evaluates Wisland's BREATH_STOPS profile:
// (0.00, 1.00), (0.07, 0.92), (0.17, 0.55), (0.30, 0.26), (0.52, 0.09), (1.00, 0.00)
fn breath_profile(t: f32) -> f32 {
    if t <= 0.0 {
        return 1.0;
    } else if t < 0.07 {
        return mix(1.00, 0.92, t / 0.07);
    } else if t < 0.17 {
        return mix(0.92, 0.55, (t - 0.07) / 0.10);
    } else if t < 0.30 {
        return mix(0.55, 0.26, (t - 0.17) / 0.13);
    } else if t < 0.52 {
        return mix(0.26, 0.09, (t - 0.30) / 0.22);
    } else if t < 1.00 {
        return mix(0.09, 0.00, (t - 0.52) / 0.48);
    }
    return 0.0;
}

fn premultiply(c: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(c.rgb * c.a, c.a);
}

fn over_premul(src: vec4<f32>, dst: vec4<f32>) -> vec4<f32> {
    return src + dst * (1.0 - src.a);
}

// Main liquid-glass body fill: blurred backdrop + theme tint/gradient + breathing glow.
@fragment
fn fs_glass_fill(in: VsOut) -> @location(0) vec4<f32> {
    let bx = u.body_rect.x;
    let by = u.body_rect.y;
    let bw = max(u.body_rect.z, 1.0);
    let bh = max(u.body_rect.w, 1.0);

    // 1. Theme tint (solid or angled gradient matching theme.py tint_brush)
    var tint = u.tint1;
    if u.tint2.a > 0.001 {
        // Linear gradient from (left, top) to (left + 0.25*w, bottom)
        let dir = vec2<f32>(bw * 0.25, bh);
        let rel = in.logical_pos - vec2<f32>(bx, by);
        let t = clamp(dot(rel, dir) / max(dot(dir, dir), 1.0), 0.0, 1.0);
        tint = mix(u.tint1, u.tint2, t);
    }

    var out_col: vec4<f32>;
    if u.flags.z > 0.5 {
        let bg = textureSample(backdrop_tex, backdrop_sampler, clamp(in.uv, vec2<f32>(0.0), vec2<f32>(1.0)));
        let bg_premul = vec4<f32>(bg.rgb, 1.0);
        out_col = over_premul(premultiply(tint), bg_premul);
    } else {
        // Translucent fallback when exclude_from_capture == false (no screen readback flicker)
        out_col = premultiply(tint);
    }

    // 2. Edge breathing glow band (active on new messages)
    let breath_alpha = u.breath_color.a;
    if breath_alpha > 0.001 {
        let edge = i32(round(u.flags.x));
        let band = max(u.flags.y, 10.0);
        var dist = 0.0;
        if edge == 0 {
            dist = in.logical_pos.y - by;
        } else if edge == 1 {
            dist = (by + bh) - in.logical_pos.y;
        } else if edge == 2 {
            dist = in.logical_pos.x - bx;
        } else {
            dist = (bx + bw) - in.logical_pos.x;
        }
        let bt = clamp(dist / band, 0.0, 1.0);
        let glow_a = breath_profile(bt) * breath_alpha;
        let glow = premultiply(vec4<f32>(u.breath_color.rgb, glow_a));
        out_col = over_premul(glow, out_col);
    }

    return out_col;
}

// Rim highlight stroke: vertical linear gradient from rim_top to rim_bottom.
@fragment
fn fs_rim_stroke(in: VsOut) -> @location(0) vec4<f32> {
    let by = u.body_rect.y;
    let bh = max(u.body_rect.w, 1.0);
    let t = clamp((in.logical_pos.y - by) / bh, 0.0, 1.0);
    let c = mix(u.rim_top, u.rim_bottom, t);
    return premultiply(c);
}

// Solid color pass (used for 3-layer soft drop shadow & outer outline).
@fragment
fn fs_solid(in: VsOut) -> @location(0) vec4<f32> {
    return premultiply(in.color);
}
