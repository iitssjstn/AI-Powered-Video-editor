// WebGL2 version of crates/media/src/compose.rs.
import type { ChromaKey } from "../types";
import type { Layer } from "./eval";

const VERTEX = `#version 300 es
uniform vec2 canvas, center, size; uniform float angle;
out vec2 uv;
void main() {
  vec2 q = vec2(gl_VertexID & 1, gl_VertexID >> 1);
  uv = q;
  vec2 p = (q - 0.5) * size;
  p = vec2(p.x * cos(angle) - p.y * sin(angle), p.x * sin(angle) + p.y * cos(angle)) + center;
  gl_Position = vec4(p.x / canvas.x * 2.0 - 1.0, 1.0 - p.y / canvas.y * 2.0, 0, 1);
}`;

const FRAGMENT = `#version 300 es
precision highp float;
in vec2 uv; out vec4 color;
uniform sampler2D image; uniform vec4 crop, view; uniform vec2 canvas, flip;
uniform float opacity, vignette, exposure, brightness, contrast, saturation, temperature, tint, shadows, highlights;
uniform float flash, glitch, rgb_split, pixelate, grain, sharpen, scanlines, sepia, invert, posterize, mirror, aspect;
uniform uint tick; uniform vec4 key; uniform vec3 keyRange;
float hash(uint x, uint y, uint z) {
  uint n = x * 1597334677u ^ y * 3812015801u ^ z * 2798796415u;
  n = (n ^ (n >> 15)) * 2246822519u;
  n ^= n >> 13;
  return float(n & 0xffffffu) / 16777215.0;
}
vec4 tex(vec2 p) {
  p = clamp(p, 0.0, 1.0);
  vec4 s = texture(image, crop.xy + mix(p, 1.0 - p, flip) * crop.zw);
  return vec4(s.a > 0.0 ? s.rgb / s.a : vec3(0), s.a);
}
vec2 chroma(vec3 c) {
  float y = dot(c, vec3(0.2126, 0.7152, 0.0722));
  return vec2((c.b - y) / 1.8556, (c.r - y) / 1.5748);
}
vec4 look() {
  vec2 p = uv;
  if (mirror >= 0.5 && p.x > 0.5) p.x = 1.0 - p.x;
  if (pixelate > 0.0) {
    float size = max(pixelate * 0.1, 0.002);
    vec2 cell = vec2(size, size / aspect);
    p = (floor(p / cell) + 0.5) * cell;
  }
  float split = rgb_split * 0.02;
  if (glitch > 0.0) {
    uint band = uint(p.y * 24.0), beat = tick / 2u;
    if (hash(band, beat, 1u) < glitch * 0.6) p.x += (hash(band, beat, 2u) - 0.5) * glitch * 0.3;
    split += glitch * 0.012;
  }
  vec4 c = tex(p);
  if (split > 0.0) {
    c.r = tex(p + vec2(split, 0)).r;
    c.b = tex(p - vec2(split, 0)).b;
  }
  if (sharpen > 0.0) {
    vec2 d = vec2(aspect, 1.0) / 540.0;
    vec3 mean = (tex(p - vec2(d.x, 0)).rgb + tex(p + vec2(d.x, 0)).rgb + tex(p - vec2(0, d.y)).rgb + tex(p + vec2(0, d.y)).rgb) / 4.0;
    c.rgb = clamp(c.rgb + sharpen * 2.0 * (c.rgb - mean), 0.0, 1.0);
  }
  if (key.w > 0.0) {
    c.a *= smoothstep(keyRange.x, keyRange.y, distance(chroma(c.rgb), key.xy));
    if (keyRange.z < 0.5) c.r = min(c.r, max(c.g, c.b));
    else if (keyRange.z < 1.5) c.g = min(c.g, max(c.r, c.b));
    else c.b = min(c.b, max(c.r, c.g));
  }
  return c;
}
vec3 recolor(vec3 c) {
  if (sepia > 0.0) {
    float l = dot(c, vec3(0.2126, 0.7152, 0.0722));
    c = mix(c, min(vec3(l * 1.12 + 0.06, l * 0.92 + 0.03, l * 0.7), 1.0), sepia);
  }
  if (posterize > 0.0) {
    float n = 14.0 - 11.0 * posterize;
    c = clamp(floor(c * n + 0.5) / n, 0.0, 1.0);
  }
  c = mix(c, 1.0 - c, invert);
  c *= 1.0 - scanlines * 0.4 * (0.5 - 0.5 * cos(uv.y * 180.0 * 6.28318531));
  if (grain > 0.0) c = clamp(c + grain * 0.4 * (hash(uint(uv.x * 960.0), uint(uv.y * 960.0 * aspect), tick) - 0.5), 0.0, 1.0);
  return mix(c, vec3(1), flash);
}
void main() {
  vec2 at = vec2(gl_FragCoord.x, canvas.y - gl_FragCoord.y) / canvas;
  if (at.x < view.x || at.y < view.y || at.x > view.z || at.y > view.w) discard;
  vec4 s = look();
  vec3 c = s.rgb;
  float gain = pow(2.0, exposure * 1.5);
  c *= gain * vec3(1.0 + 0.25 * temperature, 1.0 - 0.2 * tint, 1.0 - 0.25 * temperature);
  c += brightness * 0.5;
  c = (c - 0.5) * (1.0 + contrast * (contrast > 0.0 ? 1.5 : 1.0)) + 0.5;
  vec3 b = clamp(c, 0.0, 1.0);
  c += shadows * 0.25 * (1.0 - b) * (1.0 - b) + highlights * 0.25 * b * b;
  c = clamp(c, 0.0, 1.0);
  float l = dot(c, vec3(0.2126, 0.7152, 0.0722));
  float k = clamp((distance(uv, vec2(0.5)) / 0.70710678 - 0.4) / 0.6, 0.0, 1.0);
  c = clamp((l + (c - l) * (1.0 + saturation)) * (1.0 - vignette * k * k * (3.0 - 2.0 * k)), 0.0, 1.0);
  color = vec4(recolor(c), s.a * opacity);
}`;

const BLUR = `#version 300 es
precision highp float;
in vec2 uv; out vec4 color;
uniform sampler2D image; uniform vec4 crop; uniform vec2 dir; uniform float sigma;
void main() {
  vec4 sum = vec4(0); float total = 0.0;
  float radius = ceil(sigma * 3.0), stride = max(1.0, radius / 48.0);
  for (float i = -48.0; i <= 48.0; i++) {
    float d = i * stride;
    if (abs(d) > radius) continue;
    float w = exp(-0.5 * d * d / (sigma * sigma));
    vec2 p = clamp(uv + dir * d, 0.0, 1.0);
    sum += texture(image, crop.xy + p * crop.zw) * w; total += w;
  }
  color = sum / total;
}`;

export type Source = TexImageSource;

export interface Drawable {
  layer: Layer;
  /** Changes when the pixels change; video frames always upload again. */
  key: string | null;
  source: Source | [number, number, number, number];
  crop: [number, number, number, number];
  flip: [boolean, boolean];
  key_color?: ChromaKey;
}

/** Position in the colour plane, thresholds and strongest channel, as in compose.rs. */
function keying(k: ChromaKey) {
  const rgb = [1, 3, 5].map((i) => parseInt(k.color.slice(i, i + 2), 16) / 255);
  const y = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
  const from = k.tolerance * 0.5;
  // The last one wins when equal, like max_by in Rust.
  const channel = rgb.reduce((best, v, i) => (v >= rgb[best] ? i : best), 0);
  return { at: [(rgb[2] - y) / 1.8556, (rgb[0] - y) / 1.5748] as const, from, to: from + 0.01 + k.softness * 0.3, channel };
}

export class Compositor {
  private gl: WebGL2RenderingContext;
  private main: WebGLProgram;
  private blur: WebGLProgram;
  private uniforms = new Map<WebGLProgram, Map<string, WebGLUniformLocation | null>>();
  private cache = new Map<string, WebGLTexture>();
  private live: WebGLTexture;
  private targets: { fb: WebGLFramebuffer; tex: WebGLTexture; w: number; h: number }[] = [];

  constructor(public canvas: HTMLCanvasElement) {
    const gl = canvas.getContext("webgl2", { alpha: false, antialias: false, preserveDrawingBuffer: true });
    if (!gl) throw new Error("WebGL2 is niet beschikbaar");
    this.gl = gl;
    this.main = this.program(VERTEX, FRAGMENT);
    this.blur = this.program(VERTEX, BLUR);
    this.live = this.texture();
    gl.bindVertexArray(gl.createVertexArray());
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, true);
    gl.pixelStorei(gl.UNPACK_COLORSPACE_CONVERSION_WEBGL, gl.NONE);
  }

  private program(vs: string, fs: string) {
    const gl = this.gl;
    const p = gl.createProgram();
    for (const [type, src] of [[gl.VERTEX_SHADER, vs], [gl.FRAGMENT_SHADER, fs]] as const) {
      const s = gl.createShader(type)!;
      gl.shaderSource(s, src);
      gl.compileShader(s);
      if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s) ?? "shader");
      gl.attachShader(p, s);
    }
    gl.linkProgram(p);
    this.uniforms.set(p, new Map());
    return p;
  }

  private u(p: WebGLProgram, name: string) {
    const m = this.uniforms.get(p)!;
    if (!m.has(name)) m.set(name, this.gl.getUniformLocation(p, name));
    return m.get(name)!;
  }

  private texture() {
    const gl = this.gl;
    const t = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, t);
    for (const [k, v] of [
      [gl.TEXTURE_MIN_FILTER, gl.LINEAR],
      [gl.TEXTURE_MAG_FILTER, gl.LINEAR],
      [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE],
      [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE],
    ])
      gl.texParameteri(gl.TEXTURE_2D, k, v);
    return t;
  }

  private upload(d: Drawable): WebGLTexture {
    const gl = this.gl;
    const put = () => {
      if (Array.isArray(d.source)) {
        const a = d.source[3] / 255;
        const px = new Uint8Array([d.source[0] * a, d.source[1] * a, d.source[2] * a, d.source[3]]);
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, px);
      } else gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, d.source);
    };
    if (d.key === null) {
      gl.bindTexture(gl.TEXTURE_2D, this.live);
      put();
      return this.live;
    }
    let t = this.cache.get(d.key);
    if (!t) {
      t = this.texture();
      put();
      if (this.cache.size > 80) {
        const [k, old] = this.cache.entries().next().value!;
        gl.deleteTexture(old);
        this.cache.delete(k);
      }
    } else {
      this.cache.delete(d.key);
      gl.bindTexture(gl.TEXTURE_2D, t);
    }
    this.cache.set(d.key, t);
    return t;
  }

  private target(i: number, w: number, h: number) {
    const gl = this.gl;
    let t = this.targets[i];
    if (!t || t.w !== w || t.h !== h) {
      if (t) {
        gl.deleteTexture(t.tex);
        gl.deleteFramebuffer(t.fb);
      }
      const tex = this.texture();
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
      const fb = gl.createFramebuffer();
      gl.bindFramebuffer(gl.FRAMEBUFFER, fb);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tex, 0);
      t = this.targets[i] = { fb, tex, w, h };
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, t.fb);
    return t.tex;
  }

  /** `ratio` converts project pixels to canvas pixels. */
  render(items: Drawable[], background: [number, number, number], ratio: number) {
    const gl = this.gl;
    const { width: W, height: H } = this.canvas;
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.viewport(0, 0, W, H);
    gl.disable(gl.BLEND);
    gl.clearColor(background[0] / 255, background[1] / 255, background[2] / 255, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
    for (const d of items) {
      const l = d.layer;
      const w = l.w * ratio;
      const h = l.h * ratio;
      if (w < 0.5 || h < 0.5) continue;
      let tex = this.upload(d);
      let crop = d.crop;
      if (l.blur > 0.05) {
        const bw = Math.max(1, Math.min(2048, Math.round(w)));
        const bh = Math.max(1, Math.min(2048, Math.round(h)));
        const sigma = (l.blur * H) / 1080;
        gl.disable(gl.BLEND);
        gl.useProgram(this.blur);
        gl.uniform2f(this.u(this.blur, "canvas"), bw, bh);
        gl.uniform2f(this.u(this.blur, "center"), bw / 2, bh / 2);
        gl.uniform2f(this.u(this.blur, "size"), bw, bh);
        gl.uniform1f(this.u(this.blur, "angle"), 0);
        gl.viewport(0, 0, bw, bh);
        for (const [i, dir, s] of [[0, [1 / w, 0], sigma], [1, [0, 1 / h], sigma]] as const) {
          const out = this.target(i, bw, bh);
          gl.bindTexture(gl.TEXTURE_2D, tex);
          gl.uniform4f(this.u(this.blur, "crop"), ...crop);
          gl.uniform2f(this.u(this.blur, "dir"), dir[0], dir[1]);
          gl.uniform1f(this.u(this.blur, "sigma"), s);
          gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
          tex = out;
          // Rendered textures have their first row at the bottom.
          crop = [0, 1, 1, -1];
        }
        gl.bindFramebuffer(gl.FRAMEBUFFER, null);
        gl.viewport(0, 0, W, H);
      }
      const p = this.main;
      gl.enable(gl.BLEND);
      gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
      gl.useProgram(p);
      gl.bindTexture(gl.TEXTURE_2D, tex);
      gl.uniform2f(this.u(p, "canvas"), W, H);
      gl.uniform2f(this.u(p, "center"), l.cx * W, l.cy * H);
      gl.uniform2f(this.u(p, "size"), w, h);
      gl.uniform1f(this.u(p, "angle"), (l.rotation * Math.PI) / 180);
      gl.uniform4f(this.u(p, "crop"), ...crop);
      gl.uniform4f(this.u(p, "view"), ...l.window);
      gl.uniform2f(this.u(p, "flip"), +d.flip[0], +d.flip[1]);
      gl.uniform1f(this.u(p, "opacity"), l.opacity);
      gl.uniform1f(this.u(p, "vignette"), l.vignette);
      for (const [k, v] of Object.entries(l.color)) gl.uniform1f(this.u(p, k), v);
      for (const [k, v] of Object.entries(l.fx)) if (k !== "tick") gl.uniform1f(this.u(p, k), v);
      gl.uniform1ui(this.u(p, "tick"), l.fx.tick);
      gl.uniform1f(this.u(p, "aspect"), h / w);
      const key = d.key_color && keying(d.key_color);
      gl.uniform4f(this.u(p, "key"), key?.at[0] ?? 0, key?.at[1] ?? 0, 0, key ? 1 : 0);
      gl.uniform3f(this.u(p, "keyRange"), key?.from ?? 0, key?.to ?? 1, key?.channel ?? 0);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    }
  }
}
