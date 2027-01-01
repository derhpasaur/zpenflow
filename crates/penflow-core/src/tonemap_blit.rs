//! GPU compositor that converts a DDA frame texture (any of the four
//! supported scan-out formats) into the pipeline's BGRA8 keepalive,
//! applying the appropriate tonemap when the source is HDR, linear-light
//! 2x2 area downscaling when capture and encode dimensions differ, and
//! BT.709 luma-preserving ClearType chroma suppression on horizontal
//! downscales.
//!
//! # Why
//!
//! The simple `CopyResource(keepalive_BGRA, dda_frame)` step the pipeline
//! used to do works only when the DDA returns a BGRA8 frame. On a physical
//! display in HDR mode, Windows' compositor scans out in
//! `DXGI_FORMAT_R16G16B16A16_FLOAT` (scRGB linear) — `CopyResource`
//! between mismatched formats silently no-ops, leaving the keepalive at
//! the black it was explicitly cleared to. Symptom on the tablet:
//! a pure-black video stream with only the OS cursor visible.
//!
//! `ID3D11VideoProcessor` (the API we already use for BGRA→NV12) **cannot
//! accept `R16G16B16A16_FLOAT` as INPUT** on common drivers — verified on
//! NVIDIA RTX 5070 with `CheckVideoProcessorFormat` returning OUTPUT-only
//! caps for that format. Industry-wide, the standard solution is a custom
//! HLSL shader; Microsoft's [DirectXTK `ToneMapPostProcess`][tk], LizardByte
//! Sunshine's HDR encoder, and the ReShade HDR shader collection all
//! follow that pattern. We do the same.
//!
//! # How
//!
//! One pixel shader, full-screen triangle, constant buffer selecting the
//! input color space, downscale tap offsets, and ClearType anti-fringe
//! parameters:
//!
//! | DDA format                    | `input_color_space` | Path                                                            |
//! |-------------------------------|---------------------|-----------------------------------------------------------------|
//! | `B8G8R8A8_UNORM`              | 0 (sRGB SDR)        | `CopyResource` at 1:1; 2x2 linear area + CT anti-fringe on scale|
//! | `R8G8B8A8_UNORM`              | 0 (sRGB SDR)        | 1-tap passthrough at 1:1; 2x2 linear area + CT anti-fringe      |
//! | `R10G10B10A2_UNORM` (HDR10)   | 2 (PQ)              | PQ decode → BT.2020→BT.709 → ACES → sRGB (+ CT anti-fringe)     |
//! | `R16G16B16A16_FLOAT` (scRGB)  | 1 (scRGB linear)    | linear average → ÷ `scrgb_sdr_scale` → sRGB (+ CT anti-fringe)  |
//!
//! Generality is preserved by D3D11's design: `Texture2D<float4>` sampling
//! is format-agnostic at the shader level — the SRV's `Format` field
//! controls how raw bytes get unpacked into a `float4`. So the **same
//! shader** handles all four input formats; only the color-space cbuffer
//! field needs to be per-format.
//!
//! # Algorithms
//!
//! The HDR math (`ToneMapACESFilmic`, `ST2084ToLinear`, BT.2020→BT.709
//! matrix) uses industry-standard public formulae (DirectXTK `Utilities.fxh`,
//! ITU-R BT.2087-0). sRGB encode/decode uses the exact IEC 61966-2-1
//! piecewise transfer function so SDR downscaling round-trips without dark
//! shadow drift. ClearType chroma suppression runs in two stages (closed-form
//! RGB subpixel unshift + polarity/twin-fringe-gated damping) while locking
//! exact BT.709 luma so downstream NV12 4:2:0 encoding retains full Y-plane
//! text sharpness.
//!
//! [tk]: https://github.com/microsoft/DirectXTK/blob/main/Src/Shaders/ToneMap.fx

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use windows::Win32::Graphics::Direct3D::{
    D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D11_SRV_DIMENSION_TEXTURE2D, D3D_PRIMITIVE_TOPOLOGY,
};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Buffer, ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView,
    ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BUFFER_DESC, D3D11_COMPARISON_NEVER, D3D11_CPU_ACCESS_WRITE,
    D3D11_CULL_NONE, D3D11_FILL_SOLID, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_MAP_WRITE_DISCARD,
    D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_VIEW_DESC, D3D11_RENDER_TARGET_VIEW_DESC_0,
    D3D11_RTV_DIMENSION_TEXTURE2D, D3D11_SAMPLER_DESC, D3D11_SHADER_RESOURCE_VIEW_DESC,
    D3D11_SHADER_RESOURCE_VIEW_DESC_0, D3D11_TEX2D_RTV, D3D11_TEX2D_SRV, D3D11_TEXTURE2D_DESC,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DYNAMIC, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R10G10B10A2_UNORM,
    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM,
};

use crate::d3d11::compile_hlsl;
use crate::d3d11::D3d11Context;
use crate::error::{EngineError, EngineResult};

// SAFETY: lives on the single pipeline thread; D3D11 device is multithread
// protected for MF reach-ins.
unsafe impl Send for TonemapBlitter {}

const VERTEX_HLSL: &str = r#"
// Full-screen triangle generated from SV_VertexID — no vertex buffer
// needed. Vertex IDs 0/1/2 produce a triangle that covers the entire
// viewport with UV (0,0)..(1,1).
struct VS_OUT {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};
VS_OUT vs_main(uint vid : SV_VertexID) {
    VS_OUT o;
    float2 ndc = float2((vid << 1) & 2, vid & 2);
    o.uv = ndc;
    // Flip Y so UV (0,0) corresponds to NDC (-1, +1) (top-left).
    o.pos = float4(ndc * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return o;
}
"#;

const PIXEL_HLSL: &str = r#"
Texture2D<float4> input_tex : register(t0);
SamplerState      samp      : register(s0);

cbuffer ConvertParams : register(b0) {
    uint   input_color_space; // 0=sRGB SDR, 1=scRGB linear, 2=HDR10 PQ
    // The "SDR content brightness" slider in Windows HDR settings.
    // Read from `DisplayConfigGetDeviceInfo(GET_SDR_WHITE_LEVEL)`.
    float  scrgb_sdr_scale;
    // target / active UV multiplier so [0, active) maps onto [0, 1].
    float2 uv_scale;
    // Quarter-dest-pixel offset `(0.25 / active_w, 0.25 / active_h)` on axes
    // that are downscaling, or `0.0` at 1:1.
    float2 tap_offset_uv;
    // Clamp ceiling `((active_w - 0.5) / active_w, (active_h - 0.5) / active_h)`
    // so mod-8 padded border pixels replicate the last active pixel identically.
    float2 uv_max;
    // Max fractional shift along `right - left` corresponding to 1/3 source px:
    // `min(2.0 / (3.0 * scale_x), 0.5)` when horizontally downscaling + enabled,
    // or `0.0` to bypass ClearType suppression (0 extra fetches).
    float  ct_unshift_max;
    // Horizontal flank offset in source UV: `max(1.25 / active_w, 2.5 / src_w)`,
    // placing flank taps cleanly outside the ~2 source-px ClearType fringe.
    float  ct_flank_uv;
    // Max Stage-2 chroma damping factor (default 0.92).
    float  ct_strength;
    float  _pad;
};

static const float3 LUMA_709 = float3(0.2126, 0.7152, 0.0722);

// === IEC 61966-2-1 exact piecewise sRGB <-> linear ===

float3 SRGBToLinear(float3 c) {
    c = saturate(c);
    float3 low  = c / 12.92;
    float3 high = pow((c + 0.055) / 1.055, 2.4);
    return lerp(low, high, step(0.04045, c));
}

float3 LinearToSRGB(float3 c) {
    c = saturate(c);
    float3 low  = c * 12.92;
    // Floor at the transition point so `pow` never evaluates log2(0).
    float3 high = 1.055 * pow(max(c, 0.0031308), 1.0 / 2.4) - 0.055;
    return lerp(low, high, step(0.0031308, c));
}

// === DirectXTK `Utilities.fxh` (MIT, Microsoft) ===

float3 ToneMapACESFilmic(float3 x) {
    float a = 2.51, b = 0.03, c = 2.43, d = 0.59, e = 0.14;
    return saturate((x * (a * x + b)) / (x * (c * x + d) + e));
}

float3 ST2084ToLinear(float3 v) {
    float3 m = pow(max(saturate(v), 0.0), 1.0 / 78.84375);
    return pow(max(m - 0.8359375, 0.0) /
               max(18.8515625 - 18.6875 * m, 1e-6),
               1.0 / 0.1593017578);
}

static const float3x3 REC2020_TO_REC709 = {
     1.6605, -0.5876, -0.0728,
    -0.1246,  1.1329, -0.0083,
    -0.0182, -0.1006,  1.1187,
};

float3 ScrgbLinearToSRGB(float3 scrgb_linear) {
    return LinearToSRGB(saturate(scrgb_linear / max(scrgb_sdr_scale, 0.0001)));
}

float3 Hdr10LinearToSRGB(float3 linear_bt2020_abs) {
    const float SCRGB_WHITE_NITS = 80.0;
    float3 linear_bt2020_scrgb = linear_bt2020_abs * (10000.0 / SCRGB_WHITE_NITS);
    float3 linear_rec709 = mul(REC2020_TO_REC709, linear_bt2020_scrgb);
    // Clamp out-of-gamut negatives before ACES: negative inputs bend
    // back positive in its numerator and lift saturated colors to white.
    return LinearToSRGB(ToneMapACESFilmic(max(linear_rec709, 0.0)));
}

float3 SampleDisplaySRGB(float2 uv) {
    float3 raw = input_tex.SampleLevel(samp, uv, 0.0).rgb;
    if (input_color_space == 0) {
        return saturate(raw);
    } else if (input_color_space == 1) {
        return ScrgbLinearToSRGB(raw);
    } else {
        return Hdr10LinearToSRGB(ST2084ToLinear(raw));
    }
}

// === Two-stage BT.709 luma-preserving ClearType chroma suppressor ===

float MaxAbs3(float3 v) {
    float3 a = abs(v);
    return max(a.r, max(a.g, a.b));
}

float ClearTypeAxisWeight(float3 rgb) {
    // RGB ClearType fringes always lie on the orange-cyan axis (G between R and B).
    float g_out = max(min(rgb.r, rgb.b) - rgb.g, rgb.g - max(rgb.r, rgb.b));
    return 1.0 - smoothstep(0.015, 0.06, g_out);
}

float3 SuppressClearType(
    float3 avg_s,
    float3 left_s,
    float3 right_s,
    float2 base_uv
) {
    float y_orig = dot(avg_s, LUMA_709);

    // --- Stage 1: Closed-form RGB subpixel unshift (reuses 2x2 inner taps) ---
    // Minimizes (R(t) - G)^2 + (B(t) - G)^2 for R shifted +1/3 px, B shifted -1/3 px,
    // without letting R or B overshoot G (prevents turning clipped orange tails green).
    float dr = right_s.r - left_s.r;
    float db = right_s.b - left_s.b;
    float rg = avg_s.r - avg_s.g;
    float bg = avg_s.b - avg_s.g;

    float ct_axis0 = ClearTypeAxisWeight(avg_s);
    float t_opt = clamp((-rg * dr + bg * db) / (dr * dr + db * db + 1e-6),
                        0.0, ct_unshift_max) * ct_axis0;

    float r1 = avg_s.r + t_opt * dr;
    float b1 = avg_s.b - t_opt * db;
    r1 = (rg > 0.0) ? max(r1, avg_s.g) : min(r1, avg_s.g);
    b1 = (bg > 0.0) ? max(b1, avg_s.g) : min(b1, avg_s.g);

    float3 s1 = float3(r1, avg_s.g, b1);
    // Lock exact BT.709 luma after subpixel alignment.
    s1 = saturate(s1 + (y_orig - dot(s1, LUMA_709)));

    // --- Stage 2: Neutral-flank step & twin-fringe stem chroma damping ---
    float3 s_l = SampleDisplaySRGB(base_uv - float2(ct_flank_uv, 0.0));
    float3 s_r = SampleDisplaySRGB(base_uv + float2(ct_flank_uv, 0.0));

    float y_l  = dot(s_l, LUMA_709);
    float y_r  = dot(s_r, LUMA_709);
    float y_m1 = dot(left_s, LUMA_709);
    float y_p1 = dot(right_s, LUMA_709);

    float flank_c = max(MaxAbs3(s_l - y_l), MaxAbs3(s_r - y_r));

    float  y1     = dot(s1, LUMA_709);
    float3 c1     = s1 - y1;
    float  c1_mag = MaxAbs3(c1);
    float  rb1    = s1.r - s1.b;
    float  ct_axis1   = ClearTypeAxisWeight(s1);
    float  chroma_cap = 1.0 - smoothstep(0.32, 0.48, c1_mag);

    // (A) Monotonic neutral step edge: y_l - y_r matches RGB ClearType polarity.
    float flank_pol      = (y_l - y_r) * sign(rb1);
    float step_gate      = smoothstep(0.12, 0.35, flank_pol);
    float neutral_flanks = 1.0 - smoothstep(0.04, 0.16, flank_c);
    float damp_step      = step_gate * neutral_flanks;

    // (B) Thin ClearType stem: opposite-sign R-B twin fringe nearby + wide chroma cancellation.
    //     Protects thin painted artist strokes (which lack an opposite-hue twin 1-2 px away).
    float rb_l  = s_l.r - s_l.b;
    float rb_r  = s_r.r - s_r.b;
    float rb_m1 = left_s.r - left_s.b;
    float rb_p1 = right_s.r - right_s.b;

    float opp_rb = (rb1 >= 0.0)
        ? -min(min(rb_l, rb_m1), min(rb_p1, rb_r))
        :  max(max(rb_l, rb_m1), max(rb_p1, rb_r));
    float has_opp_fringe = smoothstep(0.03, 0.10, opp_rb);

    float slope_orange   = max(y_l - y_r, max(y_m1 - y_p1, 0.85 * (y_m1 - y_r)));
    float slope_cyan     = max(y_r - y_l, max(y_p1 - y_m1, 0.85 * (y_p1 - y_l)));
    float pol_slope      = (rb1 >= 0.0) ? slope_orange : slope_cyan;
    float local_pol_gate = smoothstep(0.15, 0.45, pol_slope);

    float3 wide_s = 0.25 * (s_l + left_s + right_s + s_r);
    float  cw_mag = MaxAbs3(wide_s - dot(wide_s, LUMA_709));
    float  cancel_ratio = 1.0 - smoothstep(0.35, 0.75, cw_mag / max(c1_mag, 1e-5));

    float damp_stem = has_opp_fringe * local_pol_gate * cancel_ratio;
    float damp      = max(damp_step, damp_stem) * ct_axis1 * chroma_cap;

    // Convex lerp toward `y1` preserves exact BT.709 luma and stays strictly in [0, 1].
    return y1 + c1 * (1.0 - ct_strength * damp);
}

// === Main ===

struct VS_OUT {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

float4 ps_main(VS_OUT i) : SV_TARGET {
    float2 base_uv = min(i.uv * uv_scale, uv_max);
    bool downscale = (tap_offset_uv.x > 0.0) || (tap_offset_uv.y > 0.0);

    if (!downscale) {
        // 1:1 passthrough / single-tap tonemap (zero extra fetches).
        if (input_color_space == 0) {
            return input_tex.SampleLevel(samp, base_uv, 0.0);
        }
        return float4(SampleDisplaySRGB(base_uv), 1.0);
    }

    float2 uv0 = base_uv + float2(-tap_offset_uv.x, -tap_offset_uv.y);
    float2 uv1 = base_uv + float2( tap_offset_uv.x, -tap_offset_uv.y);
    float2 uv2 = base_uv + float2(-tap_offset_uv.x,  tap_offset_uv.y);
    float2 uv3 = base_uv + float2( tap_offset_uv.x,  tap_offset_uv.y);

    float3 avg_s;
    float3 left_s;
    float3 right_s;

    if (input_color_space == 0) {
        // SDR sRGB: 2x2 linear-light area filter.
        float3 c0 = SRGBToLinear(input_tex.SampleLevel(samp, uv0, 0.0).rgb);
        float3 c1 = SRGBToLinear(input_tex.SampleLevel(samp, uv1, 0.0).rgb);
        float3 c2 = SRGBToLinear(input_tex.SampleLevel(samp, uv2, 0.0).rgb);
        float3 c3 = SRGBToLinear(input_tex.SampleLevel(samp, uv3, 0.0).rgb);

        float3 left_lin  = 0.5 * (c0 + c2);
        float3 right_lin = 0.5 * (c1 + c3);
        avg_s = LinearToSRGB(0.5 * (left_lin + right_lin));

        if (ct_unshift_max > 0.0) {
            left_s  = LinearToSRGB(left_lin);
            right_s = LinearToSRGB(right_lin);
            return float4(SuppressClearType(avg_s, left_s, right_s, base_uv), 1.0);
        }
        return float4(avg_s, 1.0);
    }

    if (input_color_space == 1) {
        // scRGB linear: average directly in linear light before SDR scale normalization.
        float3 c0 = input_tex.SampleLevel(samp, uv0, 0.0).rgb;
        float3 c1 = input_tex.SampleLevel(samp, uv1, 0.0).rgb;
        float3 c2 = input_tex.SampleLevel(samp, uv2, 0.0).rgb;
        float3 c3 = input_tex.SampleLevel(samp, uv3, 0.0).rgb;

        float3 left_lin  = 0.5 * (c0 + c2);
        float3 right_lin = 0.5 * (c1 + c3);
        avg_s = ScrgbLinearToSRGB(0.5 * (left_lin + right_lin));

        if (ct_unshift_max > 0.0) {
            left_s  = ScrgbLinearToSRGB(left_lin);
            right_s = ScrgbLinearToSRGB(right_lin);
            return float4(SuppressClearType(avg_s, left_s, right_s, base_uv), 1.0);
        }
        return float4(avg_s, 1.0);
    }

    // input_color_space == 2 (HDR10 PQ): decode EOTF per tap, average in linear BT.2020.
    float3 c0 = ST2084ToLinear(input_tex.SampleLevel(samp, uv0, 0.0).rgb);
    float3 c1 = ST2084ToLinear(input_tex.SampleLevel(samp, uv1, 0.0).rgb);
    float3 c2 = ST2084ToLinear(input_tex.SampleLevel(samp, uv2, 0.0).rgb);
    float3 c3 = ST2084ToLinear(input_tex.SampleLevel(samp, uv3, 0.0).rgb);

    float3 left_lin  = 0.5 * (c0 + c2);
    float3 right_lin = 0.5 * (c1 + c3);
    avg_s = Hdr10LinearToSRGB(0.5 * (left_lin + right_lin));

    if (ct_unshift_max > 0.0) {
        left_s  = Hdr10LinearToSRGB(left_lin);
        right_s = Hdr10LinearToSRGB(right_lin);
        return float4(SuppressClearType(avg_s, left_s, right_s, base_uv), 1.0);
    }
    return float4(avg_s, 1.0);
}
"#;

/// Default Stage-2 ClearType chroma damping strength (keeps ~8% floor so
/// subtle anti-aliased transitions never look harsh/quantized).
const DEFAULT_CT_STRENGTH: f32 = 0.92;

/// Constant-buffer layout matching the HLSL `ConvertParams`.
/// 48 bytes (three 16-byte register slots) per HLSL cbuffer packing rules.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct ConvertParams {
    input_color_space: u32,
    scrgb_sdr_scale: f32,
    uv_scale: [f32; 2],
    tap_offset_uv: [f32; 2],
    uv_max: [f32; 2],
    ct_unshift_max: f32,
    ct_flank_uv: f32,
    ct_strength: f32,
    _pad: f32,
}

#[allow(clippy::too_many_arguments)]
fn compute_convert_params(
    cs: InputColorSpace,
    scrgb_sdr_scale: f32,
    cleartype_suppression: bool,
    src_w: u32,
    src_h: u32,
    active_w: u32,
    active_h: u32,
    target_w: u32,
    target_h: u32,
) -> ConvertParams {
    let sw = src_w.max(1) as f32;
    let aw = active_w.max(1) as f32;
    let ah = active_h.max(1) as f32;

    let downscale_x = src_w > active_w;
    let downscale_y = src_h > active_h;

    let tap_x = if downscale_x { 0.25 / aw } else { 0.0 };
    let tap_y = if downscale_y { 0.25 / ah } else { 0.0 };

    // ClearType subpixel fringing is strictly horizontal; only engage the
    // suppressor when downscaling horizontally and enabled.
    let (ct_unshift_max, ct_flank_uv, ct_strength) = if downscale_x && cleartype_suppression {
        let scale_x = sw / aw;
        let unshift_max = (2.0 / (3.0 * scale_x)).min(0.5);
        let flank_uv = (1.25 / aw).max(2.5 / sw);
        (unshift_max, flank_uv, DEFAULT_CT_STRENGTH)
    } else {
        (0.0, 0.0, 0.0)
    };

    ConvertParams {
        input_color_space: cs as u32,
        scrgb_sdr_scale,
        uv_scale: [target_w as f32 / aw, target_h as f32 / ah],
        tap_offset_uv: [tap_x, tap_y],
        uv_max: [(aw - 0.5) / aw, (ah - 0.5) / ah],
        ct_unshift_max,
        ct_flank_uv,
        ct_strength,
        _pad: 0.0,
    }
}

/// Logical input color space the shader knows how to consume. Drives
/// the cbuffer's `input_color_space` field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputColorSpace {
    /// sRGB-encoded SDR. BGRA8 / RGBA8 sources.
    SdrSrgb = 0,
    /// scRGB linear, BT.709 primaries, full range. Possibly > 1.0 for
    /// HDR highlights. Source: `R16G16B16A16_FLOAT` from a
    /// Windows-HDR-on desktop.
    ScrgbLinear = 1,
    /// HDR10 PQ, BT.2020 primaries. Source: `R10G10B10A2_UNORM` from a
    /// fullscreen-exclusive HDR app or Auto-HDR.
    Hdr10Pq = 2,
}

/// Map a DXGI scan-out format to the `InputColorSpace` we feed the
/// shader. Returns `None` for formats the blitter doesn't handle —
/// callers must either use `CopyResource` (1:1 BGRA8 only) or fail loudly.
///
/// `B8G8R8A8_UNORM` maps to `InputColorSpace::SdrSrgb` so callers can
/// intentionally route BGRA8 frames through the shader path whenever
/// `capture_size != encode_size` (linear-light GPU downscaling).
pub fn input_color_space_for(fmt: DXGI_FORMAT) -> Option<InputColorSpace> {
    match fmt {
        f if f == DXGI_FORMAT_B8G8R8A8_UNORM => Some(InputColorSpace::SdrSrgb),
        f if f == DXGI_FORMAT_R8G8B8A8_UNORM => Some(InputColorSpace::SdrSrgb),
        f if f == DXGI_FORMAT_R16G16B16A16_FLOAT => Some(InputColorSpace::ScrgbLinear),
        f if f == DXGI_FORMAT_R10G10B10A2_UNORM => Some(InputColorSpace::Hdr10Pq),
        _ => None,
    }
}

/// GPU shader blitter that composites captured DDA/WGC frames into the
/// pipeline's encode-sized BGRA8 keepalive (`target_w × target_h`).
///
/// Handles HDR/non-BGRA8 format conversion (scRGB linear, HDR10 PQ,
/// RGBA8 swizzle), 2x2 linear-light GPU downscaling, and BT.709
/// luma-preserving ClearType chroma suppression.
pub struct TonemapBlitter {
    active_w: u32,
    active_h: u32,
    target_w: u32,
    target_h: u32,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    rasterizer: ID3D11RasterizerState,
    target_rtv: ID3D11RenderTargetView,
    /// Dynamic constant buffer; refreshed per-frame.
    constant_buffer: ID3D11Buffer,
    /// scRGB → SDR-range divisor read from `DisplayConfigGetDeviceInfo`.
    scrgb_sdr_scale: AtomicU32,
    /// Toggle for RGB ClearType anti-fringe suppression on horizontal downscales.
    cleartype_suppression: AtomicBool,
}

impl TonemapBlitter {
    /// Build a tonemap blitter that writes into `target_keepalive`
    /// (a BGRA8 texture; same buffer the rest of the pipeline already
    /// uses). `active_w` and `active_h` are the visible desktop region
    /// dimensions inside the keepalive; `target_w` and `target_h` are the
    /// full mod-8 encode keepalive dimensions (MUST match
    /// `target_keepalive`'s actual size).
    pub fn new(
        ctx: &D3d11Context,
        target_keepalive: &ID3D11Texture2D,
        active_w: u32,
        active_h: u32,
        target_w: u32,
        target_h: u32,
    ) -> EngineResult<Self> {
        let (vs_blob, vs_bytecode) = compile_hlsl(VERTEX_HLSL, "vs_main", "vs_5_0")?;
        let (_ps_blob, ps_bytecode) = compile_hlsl(PIXEL_HLSL, "ps_main", "ps_5_0")?;

        let mut vs: Option<ID3D11VertexShader> = None;
        unsafe {
            ctx.device
                .CreateVertexShader(vs_bytecode, None, Some(&mut vs))?;
        }
        let vs = vs.ok_or(EngineError::NotInitialized)?;
        drop(vs_blob);

        let mut ps: Option<ID3D11PixelShader> = None;
        unsafe {
            ctx.device
                .CreatePixelShader(ps_bytecode, None, Some(&mut ps))?;
        }
        let ps = ps.ok_or(EngineError::NotInitialized)?;

        let samp_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MipLODBias: 0.0,
            MaxAnisotropy: 1,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            BorderColor: [0.0; 4],
            MinLOD: 0.0,
            MaxLOD: 0.0,
        };
        let mut sampler: Option<ID3D11SamplerState> = None;
        unsafe {
            ctx.device
                .CreateSamplerState(&samp_desc, Some(&mut sampler))?;
        }
        let sampler = sampler.ok_or(EngineError::NotInitialized)?;

        let raster_desc = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_NONE,
            FrontCounterClockwise: false.into(),
            DepthBias: 0,
            DepthBiasClamp: 0.0,
            SlopeScaledDepthBias: 0.0,
            DepthClipEnable: false.into(),
            ScissorEnable: false.into(),
            MultisampleEnable: false.into(),
            AntialiasedLineEnable: false.into(),
        };
        let mut rasterizer: Option<ID3D11RasterizerState> = None;
        unsafe {
            ctx.device
                .CreateRasterizerState(&raster_desc, Some(&mut rasterizer))?;
        }
        let rasterizer = rasterizer.ok_or(EngineError::NotInitialized)?;

        let rtv_desc = D3D11_RENDER_TARGET_VIEW_DESC {
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_RTV { MipSlice: 0 },
            },
        };
        let mut rtv: Option<ID3D11RenderTargetView> = None;
        unsafe {
            ctx.device
                .CreateRenderTargetView(target_keepalive, Some(&rtv_desc), Some(&mut rtv))?;
        }
        let target_rtv = rtv.ok_or(EngineError::NotInitialized)?;

        // Constant buffer — 48 bytes (three float4 slots), dynamic so
        // we can `Map(WRITE_DISCARD)` it each frame.
        let cb_desc = D3D11_BUFFER_DESC {
            ByteWidth: std::mem::size_of::<ConvertParams>() as u32,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: 0,
            StructureByteStride: 0,
        };
        let mut cb: Option<ID3D11Buffer> = None;
        unsafe {
            ctx.device.CreateBuffer(&cb_desc, None, Some(&mut cb))?;
        }
        let constant_buffer = cb.ok_or(EngineError::NotInitialized)?;

        Ok(Self {
            active_w,
            active_h,
            target_w,
            target_h,
            vs,
            ps,
            sampler,
            rasterizer,
            target_rtv,
            constant_buffer,
            scrgb_sdr_scale: AtomicU32::new(1.0_f32.to_bits()),
            cleartype_suppression: AtomicBool::new(true),
        })
    }

    /// Update the user's SDR-content-brightness scale factor (Windows
    /// HDR settings slider). Non-finite or non-positive values fall back to `1.0`.
    pub fn set_scrgb_sdr_scale(&self, scale: f32) {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        self.scrgb_sdr_scale
            .store(scale.to_bits(), Ordering::Release);
    }

    /// Enable or disable RGB ClearType anti-fringe suppression during
    /// horizontal downscaling (enabled by default). Lock-free; takes
    /// effect on the next `convert` call.
    pub fn set_cleartype_suppression(&self, enabled: bool) {
        self.cleartype_suppression.store(enabled, Ordering::Release);
    }

    fn current_scrgb_sdr_scale(&self) -> f32 {
        f32::from_bits(self.scrgb_sdr_scale.load(Ordering::Acquire))
    }

    /// Render `dda_frame` into the keepalive RTV (`target_w × target_h`)
    /// with the appropriate transfer function, tonemap, 2x2 linear-light
    /// area downscaling, and ClearType chroma suppression.
    pub fn convert(
        &self,
        ctx: &D3d11Context,
        dda_frame: &ID3D11Texture2D,
        dda_format: DXGI_FORMAT,
    ) -> EngineResult<()> {
        let cs = input_color_space_for(dda_format).ok_or_else(|| {
            eprintln!(
                "[tonemap_blit] unsupported DDA format {} — caller should not have routed it here",
                dda_format.0
            );
            EngineError::NotInitialized
        })?;

        let mut src_desc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            dda_frame.GetDesc(&mut src_desc);
        }

        // 1. Refresh the constant buffer.
        let params = compute_convert_params(
            cs,
            self.current_scrgb_sdr_scale(),
            self.cleartype_suppression.load(Ordering::Acquire),
            src_desc.Width,
            src_desc.Height,
            self.active_w,
            self.active_h,
            self.target_w,
            self.target_h,
        );
        unsafe {
            let mut mapped =
                windows::Win32::Graphics::Direct3D11::D3D11_MAPPED_SUBRESOURCE::default();
            ctx.immediate_context.Map(
                &self.constant_buffer,
                0,
                D3D11_MAP_WRITE_DISCARD,
                0,
                Some(&mut mapped),
            )?;
            std::ptr::copy_nonoverlapping(
                &params as *const _ as *const u8,
                mapped.pData as *mut u8,
                std::mem::size_of::<ConvertParams>(),
            );
            ctx.immediate_context.Unmap(&self.constant_buffer, 0);
        }

        // 2. Build an SRV against the DDA texture.
        let srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: dda_format,
            ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_SRV {
                    MostDetailedMip: 0,
                    MipLevels: 1,
                },
            },
        };
        let mut srv: Option<ID3D11ShaderResourceView> = None;
        unsafe {
            ctx.device
                .CreateShaderResourceView(dda_frame, Some(&srv_desc), Some(&mut srv))?;
        }
        let srv = srv.ok_or(EngineError::NotInitialized)?;

        // 3. Bind state and draw a 3-vertex full-screen triangle.
        let viewport = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: self.target_w as f32,
            Height: self.target_h as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let rtv_array = [Some(self.target_rtv.clone())];
        let srv_array = [Some(srv.clone())];
        let samp_array = [Some(self.sampler.clone())];
        let cb_array = [Some(self.constant_buffer.clone())];

        unsafe {
            ctx.immediate_context
                .OMSetRenderTargets(Some(&rtv_array), None);
            ctx.immediate_context
                .OMSetBlendState(None, None, 0xFFFFFFFF);
            ctx.immediate_context.RSSetState(&self.rasterizer);
            ctx.immediate_context
                .RSSetViewports(Some(std::slice::from_ref(&viewport)));
            ctx.immediate_context.IASetInputLayout(None);
            ctx.immediate_context
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(
                    D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST.0,
                ));
            ctx.immediate_context.VSSetShader(&self.vs, None);
            ctx.immediate_context.PSSetShader(&self.ps, None);
            ctx.immediate_context
                .PSSetShaderResources(0, Some(&srv_array));
            ctx.immediate_context.PSSetSamplers(0, Some(&samp_array));
            ctx.immediate_context
                .PSSetConstantBuffers(0, Some(&cb_array));
            ctx.immediate_context.Draw(3, 0);

            let null_srv: [Option<ID3D11ShaderResourceView>; 1] = [None];
            ctx.immediate_context
                .PSSetShaderResources(0, Some(&null_srv));
        }

        let _ = srv;
        Ok(())
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.target_w, self.target_h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::create_bgra_keepalive_texture;

    #[test]
    fn convert_params_cbuffer_layout_is_16_byte_aligned() {
        assert_eq!(std::mem::size_of::<ConvertParams>(), 48);
    }

    #[test]
    fn compute_convert_params_1to1_keeps_single_tap_and_disables_ct() {
        let p = compute_convert_params(
            InputColorSpace::ScrgbLinear,
            2.25,
            true,
            3840,
            2160,
            3840,
            2160,
            3840,
            2160,
        );
        assert_eq!(p.input_color_space, 1);
        assert_eq!(p.scrgb_sdr_scale, 2.25);
        assert_eq!(p.uv_scale, [1.0, 1.0]);
        assert_eq!(p.tap_offset_uv, [0.0, 0.0]);
        assert_eq!(p.ct_unshift_max, 0.0);
        assert_eq!(p.ct_flank_uv, 0.0);
        assert_eq!(p.ct_strength, 0.0);
        assert!((p.uv_max[0] - (3839.5 / 3840.0)).abs() < 1e-6);
        assert!((p.uv_max[1] - (2159.5 / 2160.0)).abs() < 1e-6);
    }

    #[test]
    fn compute_convert_params_downscale_enables_ct_with_bounded_shift() {
        // 3840x2160 -> active 2200x1238, mod-8 padded to 2200x1240 (scale_x = 1.7455).
        let p = compute_convert_params(
            InputColorSpace::SdrSrgb,
            1.0,
            true,
            3840,
            2160,
            2200,
            1238,
            2200,
            1240,
        );
        assert!((p.tap_offset_uv[0] - (0.25 / 2200.0)).abs() < 1e-7);
        assert!((p.tap_offset_uv[1] - (0.25 / 1238.0)).abs() < 1e-7);

        let expected_unshift = 2.0 / (3.0 * (3840.0 / 2200.0));
        assert!((p.ct_unshift_max - expected_unshift).abs() < 1e-6);
        assert!(p.ct_unshift_max > 0.0 && p.ct_unshift_max <= 0.5);

        let expected_flank = (1.25_f32 / 2200.0).max(2.5 / 3840.0);
        assert!((p.ct_flank_uv - expected_flank).abs() < 1e-7);
        assert!((p.ct_strength - DEFAULT_CT_STRENGTH).abs() < 1e-6);

        // Mild downscale (1.1x): ct_unshift_max must clamp at 0.5 (never extrapolate).
        let mild = compute_convert_params(
            InputColorSpace::SdrSrgb,
            1.0,
            true,
            2200,
            1238,
            2000,
            1126,
            2000,
            1128,
        );
        assert_eq!(mild.ct_unshift_max, 0.5);
    }

    #[test]
    fn compute_convert_params_respects_ct_disable_flag() {
        let p = compute_convert_params(
            InputColorSpace::SdrSrgb,
            1.0,
            false,
            3840,
            2160,
            2200,
            1238,
            2200,
            1240,
        );
        assert!(p.tap_offset_uv[0] > 0.0);
        assert_eq!(p.ct_unshift_max, 0.0);
        assert_eq!(p.ct_strength, 0.0);
    }

    #[test]
    fn input_color_space_mapping() {
        assert_eq!(
            input_color_space_for(DXGI_FORMAT_B8G8R8A8_UNORM),
            Some(InputColorSpace::SdrSrgb),
        );
        assert_eq!(
            input_color_space_for(DXGI_FORMAT_R8G8B8A8_UNORM),
            Some(InputColorSpace::SdrSrgb),
        );
        assert_eq!(
            input_color_space_for(DXGI_FORMAT_R10G10B10A2_UNORM),
            Some(InputColorSpace::Hdr10Pq),
        );
        assert_eq!(
            input_color_space_for(DXGI_FORMAT_R16G16B16A16_FLOAT),
            Some(InputColorSpace::ScrgbLinear),
        );
        assert_eq!(
            input_color_space_for(windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12),
            None,
        );
    }

    #[test]
    #[ignore = "requires real D3D11 video device; GitHub windows-latest VM has no GPU"]
    fn tonemap_smoke_scrgb() {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_USAGE_DEFAULT,
        };
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

        let ctx = D3d11Context::create_high_perf().expect("d3d11 ctx");
        let keepalive = create_bgra_keepalive_texture(&ctx.device, 256, 144).expect("keepalive");
        let blitter = TonemapBlitter::new(&ctx, &keepalive, 256, 144, 256, 144).expect("blitter");

        let desc = D3D11_TEXTURE2D_DESC {
            Width: 256,
            Height: 144,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut tex: Option<ID3D11Texture2D> = None;
        unsafe { ctx.device.CreateTexture2D(&desc, None, Some(&mut tex)) }.expect("rgba16f");
        let input = tex.expect("rgba16f handle");

        blitter
            .convert(&ctx, &input, DXGI_FORMAT_R16G16B16A16_FLOAT)
            .expect("scRGB convert");
    }

    #[test]
    #[ignore = "requires real D3D11 video device; GitHub windows-latest VM has no GPU"]
    fn tonemap_smoke_hdr10() {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_USAGE_DEFAULT,
        };
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

        let ctx = D3d11Context::create_high_perf().expect("d3d11 ctx");
        let keepalive = create_bgra_keepalive_texture(&ctx.device, 256, 144).expect("keepalive");
        let blitter = TonemapBlitter::new(&ctx, &keepalive, 256, 144, 256, 144).expect("blitter");

        let desc = D3D11_TEXTURE2D_DESC {
            Width: 256,
            Height: 144,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R10G10B10A2_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut tex: Option<ID3D11Texture2D> = None;
        unsafe { ctx.device.CreateTexture2D(&desc, None, Some(&mut tex)) }.expect("hdr10 tex");
        let input = tex.expect("hdr10 handle");

        blitter
            .convert(&ctx, &input, DXGI_FORMAT_R10G10B10A2_UNORM)
            .expect("HDR10 PQ convert");
    }

    #[test]
    #[ignore = "requires real D3D11 video device; GitHub windows-latest VM has no GPU"]
    fn tonemap_smoke_bgra_downscale_with_ct_suppression() {
        let ctx = D3d11Context::create_high_perf().expect("d3d11 ctx");
        let input = create_bgra_keepalive_texture(&ctx.device, 512, 288).expect("src bgra");
        let keepalive = create_bgra_keepalive_texture(&ctx.device, 296, 168).expect("dst bgra");
        // Active 294x166 padded to mod-8 296x168 — exercises both 2x2 area & CT suppression.
        let blitter = TonemapBlitter::new(&ctx, &keepalive, 294, 166, 296, 168).expect("blitter");

        blitter
            .convert(&ctx, &input, DXGI_FORMAT_B8G8R8A8_UNORM)
            .expect("BGRA downscale + CT convert");
    }
}
