// One Kitty placement, from uniforms (one instance per draw).
uniform vec4 u_dest;         // x, y, w, h: device px relative to the grid origin
uniform vec4 u_src;          // x, y, w, h: source texels
uniform vec2 u_image_size;   // texels
out vec2 v_uv;

void main() {
    vec2 corner = quad_corner();
    gl_Position = to_clip(u_grid_origin + u_dest.xy + corner * u_dest.zw);
    v_uv = (u_src.xy + corner * u_src.zw) / u_image_size;
}
