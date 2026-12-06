
struct R {
  fit: vec2f,        // image size / screen size, for letterboxing
  mixv: f32,
  persist: f32,
  zoom: f32,
  pixel: f32,
  trails: f32,
  pad: f32,
};
@group(0) @binding(0) var<uniform> U: R;
@group(0) @binding(1) var bent: texture_2d<f32>;
@group(0) @binding(2) var clean: texture_2d<f32>;
@group(0) @binding(3) var prev: texture_2d<f32>;
@group(0) @binding(4) var lin: sampler;
@group(0) @binding(5) var near: sampler;

struct VO { @builtin(position) pos: vec4f, @location(0) uv: vec2f };

@vertex fn vs(@builtin(vertex_index) vi: u32) -> VO {
  var p = array<vec2f, 3>(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
  var o: VO;
  o.pos = vec4f(p[vi], 0.0, 1.0);
  o.uv = vec2f(p[vi].x * 0.5 + 0.5, 0.5 - p[vi].y * 0.5);
  return o;
}

@fragment fn fs(in: VO) -> @location(0) vec4f {
  let iuv = (in.uv - 0.5) / U.fit + 0.5;
  let b1 = textureSampleLevel(bent, lin, iuv, 0.0);
  let b2 = textureSampleLevel(bent, near, iuv, 0.0);
  let c = textureSampleLevel(clean, lin, iuv, 0.0);
  var col = mix(c.rgb, select(b1.rgb, b2.rgb, U.pixel > 0.5), U.mixv);
  if (any(iuv < vec2f(0.0)) || any(iuv > vec2f(1.0))) { col = vec3f(0.0); }
  if (U.trails > 0.0) {
    let puv = (in.uv - 0.5) * (1.0 - U.zoom) + 0.5;
    let pv = textureSampleLevel(prev, lin, puv, 0.0).rgb * U.persist;
    col = max(col, pv);
  }
  return vec4f(col, 1.0);
}
