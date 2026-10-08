// R8 coverage with Ghostty's linear correction (cell_text.f.glsl use_linear_correction),
// premultiplied RGBA colour glyphs without it, and solid quads.
const uint COLOR_ATLAS = 1u;
const uint SOLID = 2u;

uniform sampler2D u_atlas_r8;
uniform sampler2D u_atlas_rgba;

flat in vec4 v_color;
flat in vec4 v_bg;     // premultiplied linear background the correction blends against
flat in uint v_flags;
in vec2 v_tex;
layout(location = 0) out vec4 o_color;

void main() {
    if ((v_flags & SOLID) != 0u) {
        o_color = v_color;
        return;
    }
    ivec2 texel = ivec2(floor(v_tex));
    // Clamped to each atlas: a never-synced grid samples a 1x1 stand-in, and a rect past the
    // edge must not fetch out of bounds (undefined in GL).
    if ((v_flags & COLOR_ATLAS) != 0u) {
        ivec2 last_rgba = textureSize(u_atlas_rgba, 0) - ivec2(1);
        vec4 c = texelFetch(u_atlas_rgba, clamp(texel, ivec2(0), last_rgba), 0);   // premultiplied sRGB
        vec3 straight = c.a > 0.0 ? c.rgb / c.a : vec3(0.0);
        float a = c.a * v_color.a;
        o_color = vec4(linearize(min(straight, vec3(1.0))) * a, a);
        return;
    }
    vec4 color = v_color;
    ivec2 last_r8 = textureSize(u_atlas_r8, 0) - ivec2(1);
    float a = texelFetch(u_atlas_r8, clamp(texel, ivec2(0), last_r8), 0).r;
    float fg_l = luminance(color.rgb);
    float bg_l = luminance(v_bg.rgb);
    if (abs(fg_l - bg_l) > 0.001) {
        float blend_l = linearize1(unlinearize1(fg_l) * a + unlinearize1(bg_l) * (1.0 - a));
        a = clamp((blend_l - bg_l) / (fg_l - bg_l), 0.0, 1.0);
    }
    o_color = color * a;
}
