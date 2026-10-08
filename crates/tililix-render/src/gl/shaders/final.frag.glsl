// Final pass, the custom-shader insertion point: the scene (premultiplied linear, bottom-up)
// becomes premultiplied sRGB, top-down. Un-premultiply, encode, re-premultiply.
uniform sampler2D u_scene;
layout(location = 0) out vec4 o_color;

void main() {
    ivec2 size = textureSize(u_scene, 0);
    ivec2 p = ivec2(gl_FragCoord.xy);
    vec4 c = texelFetch(u_scene, ivec2(p.x, size.y - 1 - p.y), 0);
    if (c.a <= 0.0) {
        o_color = vec4(0.0);
        return;
    }
    o_color = vec4(unlinearize(min(c.rgb / c.a, vec3(1.0))) * c.a, c.a);
}
