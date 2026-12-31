//! Text sprites. The browser preview downloads these same sprites, so captions and titles
//! look identical in preview and export.

use crate::compose::{box_blur_alpha, Sprite};
use cosmic_text::{
    fontdb, Align, Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style, SwashCache, SwashContent,
    Weight,
};
use cutline_core::{parse_color, TextAlign, TextStyle, Word};
use std::sync::{Mutex, OnceLock};

static FONT_FILES: [&[u8]; 11] = [
    include_bytes!("../../../assets/fonts/Inter-Regular.otf"),
    include_bytes!("../../../assets/fonts/Inter-Bold.otf"),
    include_bytes!("../../../assets/fonts/Inter-Black.otf"),
    include_bytes!("../../../assets/fonts/Inter-Italic.otf"),
    include_bytes!("../../../assets/fonts/Inter-BoldItalic.otf"),
    include_bytes!("../../../assets/fonts/Montserrat-Regular.ttf"),
    include_bytes!("../../../assets/fonts/Montserrat-Bold.ttf"),
    include_bytes!("../../../assets/fonts/Montserrat-Black.ttf"),
    include_bytes!("../../../assets/fonts/Montserrat-BoldItalic.ttf"),
    include_bytes!("../../../assets/fonts/Anton-Regular.ttf"),
    include_bytes!("../../../assets/fonts/BebasNeue-Regular.ttf"),
];

struct Engine {
    fonts: FontSystem,
    cache: SwashCache,
}

fn engine() -> &'static Mutex<Engine> {
    static E: OnceLock<Mutex<Engine>> = OnceLock::new();
    E.get_or_init(|| {
        let mut db = fontdb::Database::new();
        for f in FONT_FILES {
            db.load_font_data(f.to_vec());
        }
        // Only used as fallback for scripts and emoji the bundled fonts lack.
        db.load_system_fonts();
        Mutex::new(Engine {
            fonts: FontSystem::new_with_locale_and_db("en-US".into(), db),
            cache: SwashCache::new(),
        })
    })
}

fn over(dst: &mut [u8], color: [u8; 4], coverage: f32) {
    let sa = coverage * color[3] as f32 / 255.0;
    if sa <= 0.0 {
        return;
    }
    let da = dst[3] as f32 / 255.0;
    let a = sa + da * (1.0 - sa);
    for i in 0..3 {
        let v = (color[i] as f32 * sa + dst[i] as f32 * da * (1.0 - sa)) / a;
        dst[i] = v.round() as u8;
    }
    dst[3] = (a * 255.0).round() as u8;
}

/// Renders text for a canvas of `cw` x `ch` pixels. `scale` enlarges the glyphs themselves so
/// scaled titles stay sharp.
pub fn render(
    text: &str,
    style: &TextStyle,
    words: &[Word],
    active: Option<usize>,
    cw: u32,
    ch: u32,
    scale: f64,
) -> Sprite {
    let unit = cw.min(ch) as f64 / 1080.0 * scale;
    let size = (style.size * unit).clamp(1.0, 2000.0) as f32;
    let color = |s: &str| parse_color(s).unwrap_or([255; 4]);
    let up = |s: &str| if style.uppercase { s.to_uppercase() } else { s.to_string() };

    let attrs = Attrs::new()
        .family(Family::Name(&style.font))
        .weight(Weight(style.weight))
        .style(if style.italic { Style::Italic } else { Style::Normal });
    // Metadata carries the word index through shaping, for the highlight.
    let mut spans: Vec<(String, usize)> = vec![];
    if active.is_some() && words.len() > 1 {
        for (i, w) in words.iter().enumerate() {
            spans.push((up(&w.text) + if i + 1 < words.len() { " " } else { "" }, i + 1));
        }
    } else {
        spans.push((up(text), usize::from(active.is_some())));
    }

    let mut guard = engine().lock().unwrap_or_else(|e| e.into_inner());
    let Engine { fonts, cache } = &mut *guard;
    let max_w = (cw as f64 * style.max_width * scale.max(1e-3)) as f32;
    let mut buffer = Buffer::new_empty(Metrics::new(size, size * 1.2));
    buffer.set_size(Some(max_w), None);
    let align = match style.align {
        TextAlign::Left => Align::Left,
        TextAlign::Center => Align::Center,
        TextAlign::Right => Align::Right,
    };
    buffer.set_rich_text(
        spans.iter().map(|(s, i)| (s.as_str(), attrs.clone().metadata(*i))),
        &attrs,
        Shaping::Advanced,
        Some(align),
    );
    buffer.shape_until_scroll(fonts, false);

    let (mut x0, mut x1, mut y1) = (f32::MAX, 0f32, 0f32);
    for run in buffer.layout_runs() {
        for g in run.glyphs {
            x0 = x0.min(g.x);
            x1 = x1.max(g.x + g.w);
        }
        y1 = y1.max(run.line_top + run.line_height);
    }
    if x1 <= x0 {
        return Sprite::empty();
    }
    let outline = (style.outline_width * unit) as f32;
    let shadow = if style.shadow { (6.0 * unit) as f32 } else { 0.0 };
    let has_box = !style.box_color.is_empty();
    let pad = (outline + shadow * 2.5 + if has_box { size * 0.3 } else { size * 0.12 }).ceil() + 2.0;
    let w = ((x1 - x0) + pad * 2.0).ceil() as usize;
    let h = (y1 + pad * 2.0).ceil() as usize;
    let mut mask = vec![0u8; w * h];
    let mut fill = vec![0u8; w * h * 4];
    let (base, hot) = (color(&style.color), color(&style.highlight_color));
    for run in buffer.layout_runs() {
        for g in run.glyphs {
            let p = g.physical((pad - x0, pad + run.line_y), 1.0);
            let Some(img) = cache.get_image(fonts, p.cache_key).clone() else { continue };
            let c = if active.is_some_and(|a| a + 1 == g.metadata) { hot } else { base };
            let (gx, gy) = (p.x + img.placement.left, p.y - img.placement.top);
            let (gw, gh) = (img.placement.width as i32, img.placement.height as i32);
            for yy in 0..gh {
                for xx in 0..gw {
                    let (px, py) = (gx + xx, gy + yy);
                    if px < 0 || py < 0 || px >= w as i32 || py >= h as i32 {
                        continue;
                    }
                    let (src, dst) = ((yy * gw + xx) as usize, py as usize * w + px as usize);
                    let px = &mut fill[dst * 4..dst * 4 + 4];
                    let cov = match img.content {
                        SwashContent::Color => {
                            let s = &img.data[src * 4..src * 4 + 4];
                            over(px, [s[0], s[1], s[2], 255], s[3] as f32 / 255.0);
                            s[3]
                        }
                        SwashContent::Mask => {
                            over(px, c, img.data[src] as f32 / 255.0);
                            img.data[src]
                        }
                        SwashContent::SubpixelMask => {
                            let v = img.data[src * 4 + 1];
                            over(px, c, v as f32 / 255.0);
                            v
                        }
                    };
                    mask[dst] = mask[dst].max(cov);
                }
            }
        }
    }
    drop(guard);

    let mut out = vec![0u8; w * h * 4];
    if has_box {
        let c = color(&style.box_color);
        let m = pad - size * 0.3 + 1.0;
        let r = size * 0.2;
        let (hw, hh) = (w as f32 / 2.0 - m, h as f32 / 2.0 - m);
        for y in 0..h {
            for x in 0..w {
                // Signed distance to a rounded rectangle.
                let dx = ((x as f32 + 0.5 - w as f32 / 2.0).abs() - (hw - r)).max(0.0);
                let dy = ((y as f32 + 0.5 - h as f32 / 2.0).abs() - (hh - r)).max(0.0);
                let d = (dx * dx + dy * dy).sqrt() - r;
                over(&mut out[(y * w + x) * 4..][..4], c, (0.5 - d).clamp(0.0, 1.0));
            }
        }
    }
    let edge = if outline > 0.2 { dilate(&mask, w, h, outline) } else { mask };
    if shadow > 0.0 {
        let mut s = edge.clone();
        box_blur_alpha(&mut s, w, h, shadow * 0.5);
        let off = (shadow * 0.7).round() as usize;
        for y in off..h {
            for x in off..w {
                over(
                    &mut out[(y * w + x) * 4..][..4],
                    [0, 0, 0, 190],
                    s[(y - off) * w + x - off] as f32 / 255.0,
                );
            }
        }
    }
    if outline > 0.2 {
        let c = color(&style.outline_color);
        for (px, m) in out.as_chunks_mut::<4>().0.iter_mut().zip(&edge) {
            over(px, c, *m as f32 / 255.0);
        }
    }
    for (px, f) in out.as_chunks_mut::<4>().0.iter_mut().zip(fill.as_chunks::<4>().0) {
        over(px, [f[0], f[1], f[2], 255], f[3] as f32 / 255.0);
    }
    Sprite { w: w as u32, h: h as u32, data: out }
}

/// Grow a mask by `radius` pixels with a soft edge.
fn dilate(mask: &[u8], w: usize, h: usize, radius: f32) -> Vec<u8> {
    use rayon::prelude::*;
    let r = radius.ceil() as i32;
    let kernel: Vec<(i32, i32, f32)> = (-r..=r)
        .flat_map(|dy| (-r..=r).map(move |dx| (dx, dy)))
        .map(|(dx, dy)| (dx, dy, (radius + 0.5 - ((dx * dx + dy * dy) as f32).sqrt()).clamp(0.0, 1.0)))
        .filter(|k| k.2 > 0.0)
        .collect();
    let mut out = vec![0u8; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, px) in row.iter_mut().enumerate() {
            let mut best = 0f32;
            for &(dx, dy, k) in &kernel {
                let (sx, sy) = (x as i32 + dx, y as i32 + dy);
                if sx >= 0 && sy >= 0 && sx < w as i32 && sy < h as i32 {
                    best = best.max(mask[sy as usize * w + sx as usize] as f32 * k);
                }
            }
            *px = best.round() as u8;
        }
    });
    out
}
