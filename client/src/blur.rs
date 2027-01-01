use egui::{Pos2, Rect};
use glow::HasContext;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlurEdge {
    /// Blur & fade intensifies toward the top edge of `band_rect`.
    Top,
    /// Localized soft-feathered frosted pill blur (e.g. behind typing text), without dark scrim.
    Pill,
}

#[derive(Clone, Debug)]
pub struct EdgeBlurParams {
    pub band_rect: Rect,
    pub feed_rect: Rect,
    /// Inner target rect for `BlurEdge::Pill` (defaults to `band_rect` for Top/Bottom).
    pub pill_rect: Rect,
    pub corner_radius_pt: f32,
    pub edge: BlurEdge,
    pub max_radius_pt: f32,
    /// Background opacity factor (`0.0` = passive transparent over game, `1.0` = active dark backdrop).
    pub bg_fade: f32,
    /// Overall visibility alpha of the overlay controls (`tab_alpha` or `1.0`).
    pub intensity: f32,
}

struct GlBlurState {
    program: glow::Program,
    vao: glow::VertexArray,
    _vbo: glow::Buffer,
    tex: glow::Texture,
    tex_w: i32,
    tex_h: i32,
    u_tex: Option<glow::UniformLocation>,
    u_tex_size: Option<glow::UniformLocation>,
    u_copy_origin: Option<glow::UniformLocation>,
    u_band_rect: Option<glow::UniformLocation>,
    u_feed_rect: Option<glow::UniformLocation>,
    u_pill_rect: Option<glow::UniformLocation>,
    u_corner_px: Option<glow::UniformLocation>,
    u_direction: Option<glow::UniformLocation>,
    u_max_radius: Option<glow::UniformLocation>,
    u_bg_fade: Option<glow::UniformLocation>,
    u_intensity: Option<glow::UniformLocation>,
    u_ppp: Option<glow::UniformLocation>,
}

#[derive(Clone)]
pub struct EdgeBlurRenderer {
    inner: Option<Arc<Mutex<GlBlurState>>>,
}

const VERT_SRC: &str = r#"#version 140
in vec2 a_pos;
uniform vec4 u_band_rect;
out vec2 v_fb_px;

void main() {
    v_fb_px = u_band_rect.xy + a_pos * u_band_rect.zw;
    gl_Position = vec4(a_pos * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const FRAG_SRC: &str = r#"#version 140
in vec2 v_fb_px;
uniform sampler2D u_tex;
uniform vec2 u_tex_size;
uniform vec2 u_copy_origin;
uniform vec4 u_band_rect;
uniform vec4 u_feed_rect;
uniform vec4 u_pill_rect;
uniform float u_corner_px;
uniform float u_direction;
uniform float u_max_radius;
uniform float u_bg_fade;
uniform float u_intensity;
uniform float u_ppp;
out vec4 frag_color;

float rounded_box_sdf(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - half_size + vec2(r);
    return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}

vec4 sample_fb(vec2 fb_px) {
    vec2 local = fb_px - u_copy_origin;
    vec2 uv = clamp(local / u_tex_size, vec2(0.001), vec2(0.999));
    return texture(u_tex, uv);
}

vec4 blur_fb(vec2 fb_px, vec4 orig, float radius) {
    vec2 offsets[12] = vec2[12](
        vec2( 1.000,  0.000),
        vec2( 0.500,  0.866),
        vec2(-0.500,  0.866),
        vec2(-1.000,  0.000),
        vec2(-0.500, -0.866),
        vec2( 0.500, -0.866),
        vec2( 0.354,  0.354),
        vec2(-0.354,  0.354),
        vec2(-0.354, -0.354),
        vec2( 0.354, -0.354),
        vec2( 0.000,  1.250),
        vec2( 0.000, -1.250)
    );

    vec4 acc = orig * 0.10;
    float wsum = 0.10;
    for (int i = 0; i < 6; ++i) {
        acc += sample_fb(fb_px + offsets[i] * radius) * 0.075;
        wsum += 0.075;
    }
    for (int i = 6; i < 10; ++i) {
        acc += sample_fb(fb_px + offsets[i] * (radius * 0.55)) * 0.085;
        wsum += 0.085;
    }
    for (int i = 10; i < 12; ++i) {
        acc += sample_fb(fb_px + offsets[i] * (radius * 0.90)) * 0.055;
        wsum += 0.055;
    }
    return acc / wsum;
}

void main() {
    vec4 orig = sample_fb(v_fb_px);

    // Localized soft-feathered pill blur (pure frosted blur, no dark box or border)
    if (abs(u_direction) < 0.25) {
        vec2 pill_center = u_pill_rect.xy + u_pill_rect.zw * 0.5;
        vec2 pill_half = max(u_pill_rect.zw * 0.5, vec2(1.0));
        float pill_r = min(pill_half.x, pill_half.y);
        float pdist = rounded_box_sdf(v_fb_px - pill_center, pill_half, pill_r);

        float feather = max(11.0 * u_ppp, 7.0);
        float pill_mask = 1.0 - smoothstep(-feather * 0.45, feather, pdist);

        vec2 feed_center = u_feed_rect.xy + u_feed_rect.zw * 0.5;
        float fdist = rounded_box_sdf(v_fb_px - feed_center, u_feed_rect.zw * 0.5, u_corner_px);
        float feed_mask = 1.0 - smoothstep(-0.75, 0.75, fdist);

        float mask = clamp(pill_mask * u_intensity, 0.0, 1.0) * feed_mask;
        float radius = mask * u_max_radius;
        if (radius <= 0.15) {
            frag_color = orig;
            return;
        }
        vec4 b1 = blur_fb(v_fb_px, orig, radius * 0.65);
        vec4 b2 = blur_fb(v_fb_px, b1, radius);
        vec4 blurred = mix(b1, b2, 0.65);
        // Gently soften bright message glyphs beneath the typing text toward the chat's own surface tint
        vec3 chat_rgb = vec3(15.0 / 255.0, 16.0 / 255.0, 20.0 / 255.0);
        vec4 chat_premul = vec4(chat_rgb * blurred.a, blurred.a);
        vec4 frosted = mix(blurred, chat_premul, 0.34 * mask);
        frag_color = mix(orig, frosted, mask);
        return;
    }

    float raw_t = (u_direction > 0.0)
        ? (v_fb_px.y - u_band_rect.y) / max(u_band_rect.w, 1.0)
        : 1.0 - (v_fb_px.y - u_band_rect.y) / max(u_band_rect.w, 1.0);
    float t = clamp(raw_t, 0.0, 1.0);

    // Smooth ramp so blur intensifies smoothly across the fade zone and stays frosted behind buttons
    float ramp = smoothstep(0.0, 0.62, t);
    float radius = ramp * u_max_radius * u_intensity;

    if (radius <= 0.15) {
        frag_color = orig;
        return;
    }

    vec4 blurred = blur_fb(v_fb_px, orig, radius);

    // Gradual text fade & frosted liquid-glass scrim
    float dissolve = smoothstep(0.0, 0.72, t) * u_intensity;
    if (u_bg_fade > 0.03) {
        // Active chat box: smoothly blur text and tint toward frosted dark glass
        vec3 scrim_rgb = vec3(13.0 / 255.0, 14.0 / 255.0, 19.0 / 255.0);
        float target_alpha = clamp((0.72 + 0.22 * dissolve) * u_bg_fade, 0.0, 0.94);
        vec4 scrim_premul = vec4(scrim_rgb * target_alpha, target_alpha);
        float blend_amt = clamp(dissolve * 0.80, 0.0, 0.86);
        vec4 out_col = mix(blurred, scrim_premul, blend_amt);

        // Preserve exact rounded corners of feed_rect
        vec2 feed_center = u_feed_rect.xy + u_feed_rect.zw * 0.5;
        float dist = rounded_box_sdf(v_fb_px - feed_center, u_feed_rect.zw * 0.5, u_corner_px);
        float corner_mask = 1.0 - smoothstep(-0.75, 0.75, dist);
        frag_color = out_col * corner_mask;
    } else {
        // Passive transparent mode: blur floating text and dissolve alpha cleanly into game
        float keep = clamp(1.0 - dissolve * 0.94, 0.04, 1.0);
        frag_color = blurred * keep;
    }
}
"#;

unsafe fn compile_shader(
    gl: &glow::Context,
    shader_type: u32,
    src: &str,
) -> Result<glow::Shader, String> {
    let sh = gl.create_shader(shader_type)?;
    gl.shader_source(sh, src);
    gl.compile_shader(sh);
    if !gl.get_shader_compile_status(sh) {
        let log = gl.get_shader_info_log(sh);
        gl.delete_shader(sh);
        return Err(log);
    }
    Ok(sh)
}

impl EdgeBlurRenderer {
    pub fn new(gl_opt: Option<&Arc<glow::Context>>) -> Self {
        let Some(gl) = gl_opt else {
            return Self { inner: None };
        };

        let init = unsafe {
            let Ok(vs) = compile_shader(gl, glow::VERTEX_SHADER, VERT_SRC) else {
                return Self { inner: None };
            };
            let Ok(fs) = compile_shader(gl, glow::FRAGMENT_SHADER, FRAG_SRC) else {
                gl.delete_shader(vs);
                return Self { inner: None };
            };
            let Ok(program) = gl.create_program() else {
                gl.delete_shader(vs);
                gl.delete_shader(fs);
                return Self { inner: None };
            };
            gl.attach_shader(program, vs);
            gl.attach_shader(program, fs);
            gl.link_program(program);
            gl.delete_shader(vs);
            gl.delete_shader(fs);
            if !gl.get_program_link_status(program) {
                let log = gl.get_program_info_log(program);
                tracing::warn!(error = %log, "Progressive blur shader link failed; using gradient fallback");
                gl.delete_program(program);
                return Self { inner: None };
            }

            let Ok(vao) = gl.create_vertex_array() else {
                gl.delete_program(program);
                return Self { inner: None };
            };
            let Ok(vbo) = gl.create_buffer() else {
                gl.delete_vertex_array(vao);
                gl.delete_program(program);
                return Self { inner: None };
            };
            let Ok(tex) = gl.create_texture() else {
                gl.delete_buffer(vbo);
                gl.delete_vertex_array(vao);
                gl.delete_program(program);
                return Self { inner: None };
            };

            let quad: [f32; 8] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
            let quad_bytes: &[u8] =
                std::slice::from_raw_parts(quad.as_ptr() as *const u8, std::mem::size_of_val(&quad));

            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, quad_bytes, glow::STATIC_DRAW);
            if let Some(loc) = gl.get_attrib_location(program, "a_pos") {
                gl.enable_vertex_attrib_array(loc);
                gl.vertex_attrib_pointer_f32(loc, 2, glow::FLOAT, false, 8, 0);
            }
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);

            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            gl.bind_texture(glow::TEXTURE_2D, None);

            GlBlurState {
                u_tex: gl.get_uniform_location(program, "u_tex"),
                u_tex_size: gl.get_uniform_location(program, "u_tex_size"),
                u_copy_origin: gl.get_uniform_location(program, "u_copy_origin"),
                u_band_rect: gl.get_uniform_location(program, "u_band_rect"),
                u_feed_rect: gl.get_uniform_location(program, "u_feed_rect"),
                u_pill_rect: gl.get_uniform_location(program, "u_pill_rect"),
                u_corner_px: gl.get_uniform_location(program, "u_corner_px"),
                u_direction: gl.get_uniform_location(program, "u_direction"),
                u_max_radius: gl.get_uniform_location(program, "u_max_radius"),
                u_bg_fade: gl.get_uniform_location(program, "u_bg_fade"),
                u_intensity: gl.get_uniform_location(program, "u_intensity"),
                u_ppp: gl.get_uniform_location(program, "u_ppp"),
                program,
                vao,
                _vbo: vbo,
                tex,
                tex_w: 0,
                tex_h: 0,
            }
        };

        Self {
            inner: Some(Arc::new(Mutex::new(init))),
        }
    }

    pub fn is_available(&self) -> bool {
        self.inner.is_some()
    }

    pub fn paint_edge_blur(&self, painter: &egui::Painter, params: EdgeBlurParams) {
        let Some(ref state_arc) = self.inner else {
            paint_fallback_gradient(painter, &params);
            return;
        };
        if params.band_rect.width() < 2.0 || params.band_rect.height() < 2.0 || params.intensity <= 0.01 {
            return;
        }

        let state_clone = Arc::clone(state_arc);
        let cb_rect = params.band_rect;
        let cb = egui_glow::CallbackFn::new(move |info, gl_painter| {
            let gl = gl_painter.gl();
            let Ok(mut st) = state_clone.lock() else {
                return;
            };
            let ppp = info.pixels_per_point;
            let sw = info.screen_size_px[0] as i32;
            let sh = info.screen_size_px[1] as i32;
            if sw <= 0 || sh <= 0 {
                return;
            }

            let to_gl_rect = |r: Rect| -> (i32, i32, i32, i32) {
                let x0 = (r.min.x * ppp).floor() as i32;
                let x1 = (r.max.x * ppp).ceil() as i32;
                let y_top = (r.min.y * ppp).floor() as i32;
                let y_bot = (r.max.y * ppp).ceil() as i32;
                let gx0 = x0.clamp(0, sw);
                let gx1 = x1.clamp(0, sw);
                let gy0 = (sh - y_bot).clamp(0, sh);
                let gy1 = (sh - y_top).clamp(0, sh);
                (gx0, gy0, (gx1 - gx0).max(0), (gy1 - gy0).max(0))
            };

            let vp = info.viewport_in_pixels();
            let (bx, by, bw, bh) = (vp.left_px, vp.from_bottom_px, vp.width_px, vp.height_px);
            if bw <= 0 || bh <= 0 {
                return;
            }
            let (fx, fy, fw, fh) = to_gl_rect(params.feed_rect);
            let (px, py, pw, ph) = to_gl_rect(params.pill_rect);

            let pad = ((params.max_radius_pt * 1.6 * ppp).ceil() as i32).max(10);
            let cx0 = (bx - pad).clamp(0, sw);
            let cy0 = (by - pad).clamp(0, sh);
            let cx1 = (bx + bw + pad).clamp(0, sw);
            let cy1 = (by + bh + pad).clamp(0, sh);
            if cx1 <= cx0 || cy1 <= cy0 {
                return;
            }
            let cw = cx1 - cx0;
            let ch = cy1 - cy0;

            unsafe {
                let prev_scissor = gl.is_enabled(glow::SCISSOR_TEST);
                let prev_blend = gl.is_enabled(glow::BLEND);
                gl.disable(glow::SCISSOR_TEST);
                gl.disable(glow::BLEND);

                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(st.tex));
                if cw > st.tex_w || ch > st.tex_h {
                    st.tex_w = cw.max(st.tex_w).max(512);
                    st.tex_h = ch.max(st.tex_h).max(128);
                    gl.tex_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        glow::RGBA8 as i32,
                        st.tex_w,
                        st.tex_h,
                        0,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(None),
                    );
                }
                gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, cx0, cy0, cw, ch);

                gl.use_program(Some(st.program));
                if let Some(ref loc) = st.u_tex {
                    gl.uniform_1_i32(Some(loc), 0);
                }
                if let Some(ref loc) = st.u_tex_size {
                    gl.uniform_2_f32(Some(loc), st.tex_w as f32, st.tex_h as f32);
                }
                if let Some(ref loc) = st.u_copy_origin {
                    gl.uniform_2_f32(Some(loc), cx0 as f32, cy0 as f32);
                }
                if let Some(ref loc) = st.u_band_rect {
                    gl.uniform_4_f32(Some(loc), bx as f32, by as f32, bw as f32, bh as f32);
                }
                if let Some(ref loc) = st.u_feed_rect {
                    gl.uniform_4_f32(Some(loc), fx as f32, fy as f32, fw as f32, fh as f32);
                }
                if let Some(ref loc) = st.u_pill_rect {
                    gl.uniform_4_f32(Some(loc), px as f32, py as f32, pw as f32, ph as f32);
                }
                if let Some(ref loc) = st.u_corner_px {
                    gl.uniform_1_f32(Some(loc), params.corner_radius_pt * ppp);
                }
                if let Some(ref loc) = st.u_direction {
                    let dir = match params.edge {
                        BlurEdge::Top => 1.0,
                        BlurEdge::Pill => 0.0,
                    };
                    gl.uniform_1_f32(Some(loc), dir);
                }
                if let Some(ref loc) = st.u_max_radius {
                    gl.uniform_1_f32(Some(loc), params.max_radius_pt * ppp);
                }
                if let Some(ref loc) = st.u_bg_fade {
                    gl.uniform_1_f32(Some(loc), params.bg_fade);
                }
                if let Some(ref loc) = st.u_intensity {
                    gl.uniform_1_f32(Some(loc), params.intensity);
                }
                if let Some(ref loc) = st.u_ppp {
                    gl.uniform_1_f32(Some(loc), ppp);
                }

                gl.bind_vertex_array(Some(st.vao));
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);

                gl.bind_vertex_array(None);
                gl.bind_texture(glow::TEXTURE_2D, None);
                gl.use_program(None);
                if prev_blend {
                    gl.enable(glow::BLEND);
                }
                if prev_scissor {
                    gl.enable(glow::SCISSOR_TEST);
                }
            }
        });

        painter.add(egui::PaintCallback {
            rect: cb_rect,
            callback: Arc::new(cb),
        });
    }
}

/// Multi-stop cubic gradient fallback when GL context isn't present (e.g., headless tests).
fn paint_fallback_gradient(painter: &egui::Painter, params: &EdgeBlurParams) {
    if params.bg_fade <= 0.02 || params.intensity <= 0.01 || params.edge == BlurEdge::Pill {
        return;
    }
    let steps = 12;
    let mut mesh = egui::Mesh::default();
    let r = params.band_rect;
    for i in 0..=steps {
        let frac = i as f32 / steps as f32;
        let t = match params.edge {
            BlurEdge::Top => 1.0 - frac,
            BlurEdge::Pill => 0.0,
        };
        let ease = t * t * (3.0 - 2.0 * t);
        let alpha = (238.0 * ease * params.bg_fade * params.intensity).round() as u8;
        let col = egui::Color32::from_rgba_unmultiplied(14, 15, 20, alpha);
        let y = egui::lerp(r.top()..=r.bottom(), frac);
        mesh.colored_vertex(Pos2::new(r.left(), y), col);
        mesh.colored_vertex(Pos2::new(r.right(), y), col);
    }
    for i in 0..steps {
        let base = (i * 2) as u32;
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base + 1, base + 3, base + 2);
    }
    painter.add(egui::Shape::mesh(mesh));
}
