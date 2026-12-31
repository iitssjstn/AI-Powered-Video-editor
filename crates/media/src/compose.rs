//! CPU compositor. `frontend/src/engine/compositor.ts` implements the same maths in WebGL;
//! `frontend/e2e/parity.spec.ts` compares both on real footage.

use cutline_core::eval::{Fx, Layer};
use cutline_core::{parse_color, ChromaKey, ColorAdjust};
use rayon::prelude::*;

/// Straight-alpha RGBA image.
#[derive(Debug, Clone, PartialEq)]
pub struct Sprite {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl Sprite {
    pub fn empty() -> Self {
        Self { w: 0, h: 0, data: vec![] }
    }
    pub fn solid(w: u32, h: u32, color: [u8; 4]) -> Self {
        Self { w, h, data: color.repeat((w * h) as usize) }
    }
    pub fn to_png(&self) -> anyhow::Result<Vec<u8>> {
        use image::ImageEncoder;
        let mut out = vec![];
        image::codecs::png::PngEncoder::new(&mut out).write_image(
            &self.data,
            self.w,
            self.h,
            image::ExtendedColorType::Rgba8,
        )?;
        Ok(out)
    }
}

struct Grade {
    lut: [[f32; 256]; 3],
    saturation: f32,
    vignette: f32,
    neutral: bool,
}

impl Grade {
    fn new(c: &ColorAdjust, vignette: f64) -> Self {
        let neutral = *c == ColorAdjust::default() && vignette == 0.0;
        let gain = 2f64.powf(c.exposure * 1.5);
        let channel = [
            gain * (1.0 + 0.25 * c.temperature),
            gain * (1.0 - 0.2 * c.tint),
            gain * (1.0 - 0.25 * c.temperature),
        ];
        let k = 1.0 + c.contrast * if c.contrast > 0.0 { 1.5 } else { 1.0 };
        let mut lut = [[0f32; 256]; 3];
        for (ch, table) in lut.iter_mut().enumerate() {
            for (i, v) in table.iter_mut().enumerate() {
                let mut x = i as f64 / 255.0 * channel[ch] + c.brightness * 0.5;
                x = (x - 0.5) * k + 0.5;
                let b = x.clamp(0.0, 1.0);
                x += c.shadows * 0.25 * (1.0 - b) * (1.0 - b) + c.highlights * 0.25 * b * b;
                *v = x.clamp(0.0, 1.0) as f32;
            }
        }
        Self { lut, saturation: 1.0 + c.saturation as f32, vignette: vignette as f32, neutral }
    }

    #[inline]
    fn apply(&self, rgb: [f32; 3], u: f32, v: f32) -> [f32; 3] {
        if self.neutral {
            return rgb;
        }
        let mut c = [0f32; 3];
        for i in 0..3 {
            // Interpolated samples fall between table entries.
            let x = rgb[i] * 255.0;
            let lo = x as usize;
            let hi = (lo + 1).min(255);
            c[i] = self.lut[i][lo.min(255)] + (self.lut[i][hi] - self.lut[i][lo.min(255)]) * (x - lo as f32);
        }
        let l = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let mut f = 1.0;
        if self.vignette > 0.0 {
            let d = ((u - 0.5) * (u - 0.5) + (v - 0.5) * (v - 0.5)).sqrt() / std::f32::consts::FRAC_1_SQRT_2;
            let s = ((d - 0.4) / 0.6).clamp(0.0, 1.0);
            f = 1.0 - self.vignette * s * s * (3.0 - 2.0 * s);
        }
        c.map(|v| ((l + (v - l) * self.saturation) * f).clamp(0.0, 1.0))
    }
}

/// Pseudo-random number 0-1 from three integers; the shader does exactly the same.
#[inline]
fn hash(x: u32, y: u32, z: u32) -> f32 {
    let mut n = x.wrapping_mul(1597334677) ^ y.wrapping_mul(3812015801) ^ z.wrapping_mul(2798796415);
    n = (n ^ (n >> 15)).wrapping_mul(2246822519);
    n ^= n >> 13;
    (n & 0xff_ffff) as f32 / 16_777_215.0
}

/// Effects that look up other pixels, change colours or make a colour transparent.
struct Pixels {
    fx: Fx,
    /// Height of the layer divided by its width.
    aspect: f32,
    key: Option<Key>,
    /// Needs samples from other places than the pixel itself.
    moves: bool,
    recolors: bool,
}

struct Key {
    cb: f32,
    cr: f32,
    from: f32,
    to: f32,
    /// Strongest channel of the key colour, whose spill is removed.
    channel: usize,
}

fn chroma(c: [f32; 3]) -> (f32, f32) {
    let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    ((c[2] - y) / 1.8556, (c[0] - y) / 1.5748)
}

impl Pixels {
    fn new(fx: &Fx, key: Option<&ChromaKey>, aspect: f32) -> Self {
        let key = key.and_then(|k| {
            let c = parse_color(&k.color)?;
            let rgb = [0, 1, 2].map(|i| c[i] as f32 / 255.0);
            let (cb, cr) = chroma(rgb);
            let from = k.tolerance as f32 * 0.5;
            let channel = (0..3).max_by(|a, b| rgb[*a].total_cmp(&rgb[*b])).unwrap_or(1);
            Some(Key { cb, cr, from, to: from + 0.01 + k.softness as f32 * 0.3, channel })
        });
        let moves = fx.glitch > 0.0
            || fx.rgb_split > 0.0
            || fx.pixelate > 0.0
            || fx.sharpen > 0.0
            || fx.mirror >= 0.5;
        let recolors = fx.flash > 0.0
            || fx.grain > 0.0
            || fx.scanlines > 0.0
            || fx.sepia > 0.0
            || fx.invert > 0.0
            || fx.posterize > 0.0;
        Self { fx: fx.clone(), aspect, key, moves, recolors }
    }

    #[inline]
    fn sample(&self, tex: impl Fn(f32, f32) -> [f32; 4], u: f32, v: f32) -> [f32; 4] {
        if !self.moves {
            return self.keyed(tex(u, v));
        }
        let fx = &self.fx;
        let (mut x, mut y) = (u, v);
        if fx.mirror >= 0.5 && x > 0.5 {
            x = 1.0 - x;
        }
        if fx.pixelate > 0.0 {
            let size = (fx.pixelate as f32 * 0.1).max(0.002);
            let tall = size / self.aspect;
            x = ((x / size).floor() + 0.5) * size;
            y = ((y / tall).floor() + 0.5) * tall;
        }
        let mut split = fx.rgb_split as f32 * 0.02;
        if fx.glitch > 0.0 {
            let g = fx.glitch as f32;
            let (band, beat) = ((y * 24.0) as u32, fx.tick / 2);
            if hash(band, beat, 1) < g * 0.6 {
                x += (hash(band, beat, 2) - 0.5) * g * 0.3;
            }
            split += g * 0.012;
        }
        let mut c = tex(x, y);
        if split > 0.0 {
            c[0] = tex(x + split, y)[0];
            c[2] = tex(x - split, y)[2];
        }
        if fx.sharpen > 0.0 {
            let (dy, dx) = (1.0 / 540.0, self.aspect / 540.0);
            let near = [tex(x - dx, y), tex(x + dx, y), tex(x, y - dy), tex(x, y + dy)];
            for i in 0..3 {
                let mean = (near[0][i] + near[1][i] + near[2][i] + near[3][i]) / 4.0;
                c[i] = (c[i] + fx.sharpen as f32 * 2.0 * (c[i] - mean)).clamp(0.0, 1.0);
            }
        }
        self.keyed(c)
    }

    #[inline]
    fn keyed(&self, mut c: [f32; 4]) -> [f32; 4] {
        if let Some(k) = &self.key {
            let (cb, cr) = chroma([c[0], c[1], c[2]]);
            let d = ((cb - k.cb).powi(2) + (cr - k.cr).powi(2)).sqrt();
            let t = ((d - k.from) / (k.to - k.from)).clamp(0.0, 1.0);
            c[3] *= t * t * (3.0 - 2.0 * t);
            let other = c[(k.channel + 1) % 3].max(c[(k.channel + 2) % 3]);
            c[k.channel] = c[k.channel].min(other);
        }
        c
    }

    #[inline]
    fn recolor(&self, mut c: [f32; 3], u: f32, v: f32) -> [f32; 3] {
        if !self.recolors {
            return c;
        }
        let fx = &self.fx;
        let mix = |a: f32, b: f32, k: f64| a + (b - a) * k as f32;
        if fx.sepia > 0.0 {
            let l = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            let old = [l * 1.12 + 0.06, l * 0.92 + 0.03, l * 0.7];
            c = [0, 1, 2].map(|i| mix(c[i], old[i].min(1.0), fx.sepia));
        }
        if fx.posterize > 0.0 {
            let n = 14.0 - 11.0 * fx.posterize as f32;
            c = c.map(|x| ((x * n + 0.5).floor() / n).clamp(0.0, 1.0));
        }
        if fx.invert > 0.0 {
            c = c.map(|x| mix(x, 1.0 - x, fx.invert));
        }
        if fx.scanlines > 0.0 {
            let k = 0.5 - 0.5 * (v * 180.0 * std::f32::consts::TAU).cos();
            c = c.map(|x| x * (1.0 - fx.scanlines as f32 * 0.4 * k));
        }
        if fx.grain > 0.0 {
            let n = hash((u * 960.0) as u32, (v * 960.0 * self.aspect) as u32, fx.tick) - 0.5;
            c = c.map(|x| (x + fx.grain as f32 * 0.4 * n).clamp(0.0, 1.0));
        }
        if fx.flash > 0.0 {
            c = c.map(|x| mix(x, 1.0, fx.flash));
        }
        c
    }
}

/// Draws `sprite` (already cropped to the layer's visible source area) onto an RGBA canvas.
/// `ratio` converts project pixels to output pixels.
pub fn draw(
    canvas: &mut Sprite,
    sprite: &Sprite,
    layer: &Layer,
    flip: (bool, bool),
    key: Option<&ChromaKey>,
    ratio: f64,
) {
    if sprite.w == 0 || sprite.h == 0 || layer.opacity <= 0.0 {
        return;
    }
    let (cw, ch) = (canvas.w as f64, canvas.h as f64);
    let (w, h) = (layer.w * ratio, layer.h * ratio);
    if w < 0.5 || h < 0.5 {
        return;
    }
    let blurred;
    let sprite = if layer.blur > 0.05 {
        let sigma = layer.blur * canvas.h as f64 / 1080.0 * sprite.h as f64 / h;
        let mut s = sprite.clone();
        box_blur(&mut s, sigma as f32);
        blurred = s;
        &blurred
    } else {
        sprite
    };
    let grade = Grade::new(&layer.color, layer.vignette);
    let pixels = Pixels::new(&layer.fx, key, (h / w) as f32);
    let plain = grade.neutral && !pixels.recolors && pixels.key.is_none();
    let (cx, cy) = (layer.cx * cw, layer.cy * ch);
    let (sin, cos) = layer.rotation.to_radians().sin_cos();
    let (ex, ey) = ((w * cos.abs() + h * sin.abs()) / 2.0, (w * sin.abs() + h * cos.abs()) / 2.0);
    let clamp = |v: f64, max: u32| v.clamp(0.0, max as f64) as usize;
    let x0 = clamp((cx - ex).max(layer.window[0] * cw).floor(), canvas.w);
    let x1 = clamp((cx + ex).min(layer.window[2] * cw).ceil(), canvas.w);
    let y0 = clamp((cy - ey).max(layer.window[1] * ch).floor(), canvas.h);
    let y1 = clamp((cy + ey).min(layer.window[3] * ch).ceil(), canvas.h);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let stride = canvas.w as usize * 4;
    let opacity = layer.opacity as f32;
    let (left, top) = (cx - w / 2.0, cy - h / 2.0);
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    let aligned = layer.rotation == 0.0
        && !pixels.moves
        && flip == (false, false)
        && near(w, sprite.w as f64)
        && near(h, sprite.h as f64)
        && near(left, left.round())
        && near(top, top.round());
    let window = layer.window.map(|v| v as f32);
    let (cwf, chf) = (canvas.w as f32, canvas.h as f32);
    let (sw, sh) = (sprite.w as usize, sprite.h as usize);

    canvas.data[y0 * stride..y1 * stride].par_chunks_mut(stride).enumerate().for_each(|(i, row)| {
        let y = y0 + i;
        let py = (y as f32 + 0.5) / chf;
        if py < window[1] || py > window[3] {
            return;
        }
        for x in x0..x1 {
            let px = (x as f32 + 0.5) / cwf;
            if px < window[0] || px > window[2] {
                continue;
            }
            let dst = &mut row[x * 4..x * 4 + 4];
            let (rgba, u, v);
            if aligned {
                let sx = x as i64 - left.round() as i64;
                let sy = y as i64 - top.round() as i64;
                if sx < 0 || sy < 0 || sx >= sw as i64 || sy >= sh as i64 {
                    continue;
                }
                let s = &sprite.data[(sy as usize * sw + sx as usize) * 4..][..4];
                if plain && s[3] == 255 && opacity >= 1.0 {
                    dst.copy_from_slice(s);
                    continue;
                }
                rgba = pixels.keyed([
                    s[0] as f32 / 255.0,
                    s[1] as f32 / 255.0,
                    s[2] as f32 / 255.0,
                    s[3] as f32 / 255.0,
                ]);
                u = (sx as f32 + 0.5) / sw as f32;
                v = (sy as f32 + 0.5) / sh as f32;
            } else {
                let (dx, dy) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
                let lu = (dx * cos + dy * sin) / w + 0.5;
                let lv = (-dx * sin + dy * cos) / h + 0.5;
                if !(0.0..1.0).contains(&lu) || !(0.0..1.0).contains(&lv) {
                    continue;
                }
                u = lu as f32;
                v = lv as f32;
                let tex = |u: f32, v: f32| {
                    let (u, v) = (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
                    bilinear(sprite, if flip.0 { 1.0 - u } else { u }, if flip.1 { 1.0 - v } else { v })
                };
                rgba = pixels.sample(tex, u, v);
            }
            let c = pixels.recolor(grade.apply([rgba[0], rgba[1], rgba[2]], u, v), u, v);
            let a = rgba[3] * opacity;
            for k in 0..3 {
                dst[k] = (c[k] * 255.0 * a + dst[k] as f32 * (1.0 - a) + 0.5) as u8;
            }
        }
    });
}

#[inline]
fn bilinear(s: &Sprite, u: f32, v: f32) -> [f32; 4] {
    let (w, h) = (s.w as usize, s.h as usize);
    let x = (u * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
    let y = (v * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
    let (ix, iy) = (x as usize, y as usize);
    let (fx, fy) = (x - ix as f32, y - iy as f32);
    let (jx, jy) = ((ix + 1).min(w - 1), (iy + 1).min(h - 1));
    let at = |x: usize, y: usize| &s.data[(y * w + x) * 4..(y * w + x) * 4 + 4];
    let (a, b, c, d) = (at(ix, iy), at(jx, iy), at(ix, jy), at(jx, jy));
    let mut out = [0f32; 4];
    // Weight colour by alpha so transparent pixels do not darken glyph edges.
    let weights = [(1.0 - fx) * (1.0 - fy), fx * (1.0 - fy), (1.0 - fx) * fy, fx * fy];
    let mut alpha = 0.0;
    for (p, k) in [a, b, c, d].into_iter().zip(weights) {
        let pa = p[3] as f32 / 255.0 * k;
        alpha += pa;
        for i in 0..3 {
            out[i] += p[i] as f32 / 255.0 * pa;
        }
    }
    if alpha > 0.0 {
        for v in out.iter_mut().take(3) {
            *v /= alpha;
        }
    }
    out[3] = alpha;
    out
}

/// Three box passes approximate a Gaussian closely.
fn radii(sigma: f32) -> [usize; 3] {
    let ideal = (12.0 * sigma * sigma / 3.0 + 1.0).sqrt();
    let mut lo = ideal.floor() as i32;
    if lo % 2 == 0 {
        lo -= 1;
    }
    let lf = lo as f32;
    let m = ((12.0 * sigma * sigma - 3.0 * lf * lf - 12.0 * lf - 9.0) / (-4.0 * lf - 4.0)).round() as i32;
    [0, 1, 2].map(|i| ((if i < m { lo } else { lo + 2 }).max(1) as usize - 1) / 2)
}

fn blur_line<const N: usize>(src: &[u8], dst: &mut [u8], len: usize, r: usize) {
    let at = |i: i64| (i.clamp(0, len as i64 - 1) as usize) * N;
    let mut sum = [0u32; N];
    for i in -(r as i64)..=r as i64 {
        for (k, s) in sum.iter_mut().enumerate() {
            *s += src[at(i) + k] as u32;
        }
    }
    let n = (2 * r + 1) as u32;
    for i in 0..len {
        for (k, s) in sum.iter_mut().enumerate() {
            dst[i * N + k] = ((*s + n / 2) / n) as u8;
            *s += src[at(i as i64 + r as i64 + 1) + k] as u32;
            *s -= src[at(i as i64 - r as i64) + k] as u32;
        }
    }
}

fn blur_rows<const N: usize>(data: &mut [u8], w: usize, r: [usize; 3]) {
    data.par_chunks_mut(w * N).for_each(|row| {
        let mut tmp = vec![0u8; row.len()];
        for r in r.into_iter().filter(|r| *r > 0) {
            blur_line::<N>(row, &mut tmp, w, r);
            row.copy_from_slice(&tmp);
        }
    });
}

fn transpose<const N: usize>(src: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; src.len()];
    out.par_chunks_mut(h * N).enumerate().for_each(|(x, col)| {
        for y in 0..h {
            col[y * N..y * N + N].copy_from_slice(&src[(y * w + x) * N..(y * w + x) * N + N]);
        }
    });
    out
}

fn blur<const N: usize>(data: &mut Vec<u8>, w: usize, h: usize, sigma: f32) {
    if sigma < 0.3 || w == 0 || h == 0 {
        return;
    }
    let r = radii(sigma);
    blur_rows::<N>(data, w, r);
    let mut t = transpose::<N>(data, w, h);
    blur_rows::<N>(&mut t, h, r);
    *data = transpose::<N>(&t, h, w);
}

fn box_blur(s: &mut Sprite, sigma: f32) {
    blur::<4>(&mut s.data, s.w as usize, s.h as usize, sigma);
}

pub fn box_blur_alpha(mask: &mut Vec<u8>, w: usize, h: usize, sigma: f32) {
    blur::<1>(mask, w, h, sigma);
}
