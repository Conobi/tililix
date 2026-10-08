// Kitty images are straight sRGB RGBA8: linearise, then premultiply (no luminance correction).
uniform sampler2D u_image;
in vec2 v_uv;
layout(location = 0) out vec4 o_color;

void main() {
    vec4 c = texture(u_image, v_uv);
    o_color = vec4(linearize(c.rgb) * c.a, c.a);
}
