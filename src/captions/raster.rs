//! Compose text in display space after grading, motion blur and transitions.
//! A cue owns only its bounding rectangle. The encoder receives the original
//! mapped frame above and below the affected rows, including on the GPU path.
use super::{Caption, Look, Timeline};
use anyhow::{Context, Result, ensure};
use rune_text::{SystemFontFamily, SystemFontStyle, SystemTextEngine};
use std::io::Write;

type Dims = (usize, usize);
#[derive(Clone, Copy, Default)]
struct Pixel {
    ink: u8,
    keep: u8,
}
impl Pixel {
    fn mix(self, original: u32, ink: u32, black: u32) -> u32 {
        let (a, b) = (self.ink as u32, self.keep as u32);
        (a * ink + b * original + (255 - a - b) * black + 127) / 255
    }
}
struct Patch {
    dims: Dims,
    cue: Caption,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    mask: Vec<Pixel>,
    rgb: [u8; 3],
}
#[derive(Default)]
pub(crate) struct Cache(Option<Patch>);
impl Cache {
    fn get(&mut self, cue: &Caption, dims: Dims) -> Result<&Patch> {
        if !self
            .0
            .as_ref()
            .is_some_and(|p| p.dims == dims && p.cue == *cue)
        {
            self.0 = Some(Patch::draw(cue, dims)?);
        }
        Ok(self.0.as_ref().unwrap())
    }
    pub fn paint(
        &mut self,
        t: &Timeline,
        f: usize,
        dims: Dims,
        bytes: &mut [u8],
        deep: bool,
    ) -> Result<()> {
        if t.captions_visible()
            && let Some(cue) = t.caption(f)
        {
            let p = self.get(cue, dims)?;
            p.rgb(&mut bytes[p.y * dims.0 * if deep { 6 } else { 4 }..], deep);
        }
        Ok(())
    }
}
impl Patch {
    fn draw(cue: &Caption, dims @ (w, h): Dims) -> Result<Self> {
        let mut engine = SystemTextEngine::new().context(
            "Caption fonts unavailable. Install Fontconfig, FreeType and a sans-serif font",
        )?;
        let look = cue.style.look;
        let family = if look == Look::Mono {
            SystemFontFamily::Monospace
        } else {
            SystemFontFamily::Sans
        };
        let weight = match look {
            Look::Mono => 500,
            Look::Title => 800,
            _ => 700,
        };
        let mut size = (w.min(h) as f32 * cue.style.size as f32 / 100.).max(3.);
        // Shape explicit lines separately. Wrap for portrait and reduce the
        // size for exceptionally long text rather than clipping a line.
        let (lines, pw, ph) = loop {
            let style = SystemFontStyle::new(size)
                .with_family(family)
                .with_weight(weight);
            let mut lines = Vec::new();
            let mut widest = 0f32;
            let mut height = 0.;
            for line in cue.text.lines() {
                for row in engine
                    .shape_lines(line, style, Some(w as f32 * 0.84))
                    .context("Cannot shape subtitle")?
                {
                    widest = widest.max(row.width);
                    height += row.line_height;
                    lines.push(row);
                }
            }
            let pw = ((widest + size).ceil() as usize).next_multiple_of(4);
            let ph = ((height + size * 0.48).ceil() as usize).next_multiple_of(2);
            if pw <= w && ph <= h * 4 / 5 {
                break (lines, pw, ph);
            }
            ensure!(size > 3., "Caption too long for this canvas");
            size = (size * 0.85).max(3.);
        };
        let mut alpha = vec![0u8; pw * ph];
        let mut top = size * 0.24;
        for row in lines {
            for g in &row.glyphs {
                let glyph = engine
                    .rasterize_placement(g, size)
                    .context("Cannot rasterize subtitle")?;
                if glyph.width == 0 {
                    continue;
                }
                let x = ((pw as f32 - row.width) * 0.5 + g.x).round() as i32 + glyph.left;
                let y = (top + g.y - row.baseline_y + row.ascent).round() as i32 - glyph.top;
                for (j, line) in glyph.pixels.chunks_exact(glyph.width as usize).enumerate() {
                    let y = (y + j as i32) as usize;
                    if y >= ph {
                        continue;
                    }
                    for (k, &v) in line.iter().enumerate() {
                        let x = (x + k as i32) as usize;
                        if x < pw {
                            let a = &mut alpha[y * pw + x];
                            *a = (*a).max(v);
                        }
                    }
                }
            }
            top += row.line_height;
        }
        ensure!(
            alpha.iter().any(|&a| a != 0),
            "Caption has no visible glyphs"
        );
        let plate = matches!(look, Look::Box | Look::Mono);
        let radius = (size * 0.055).round().max(1.) as usize;
        let mut edge = vec![0; alpha.len()];
        if !plate {
            for (i, a) in edge.iter_mut().enumerate() {
                let x = i % pw;
                *a = *alpha[i - x.min(radius)..=i + (pw - 1 - x).min(radius)]
                    .iter()
                    .max()
                    .unwrap();
            }
        }
        let corner = (size * 0.22).ceil() as usize;
        let mask = alpha
            .into_iter()
            .enumerate()
            .map(|(i, ink)| {
                let (x, y) = (i % pw, i / pw);
                let shade = if plate {
                    let dx = corner.saturating_sub(x.min(pw - 1 - x));
                    let dy = corner.saturating_sub(y.min(ph - 1 - y));
                    if dx * dx + dy * dy > corner * corner {
                        0
                    } else {
                        193
                    }
                } else {
                    (y.saturating_sub(radius)..=(y + radius).min(ph - 1))
                        .map(|j| edge[j * pw + x])
                        .max()
                        .unwrap()
                };
                Pixel {
                    ink,
                    keep: ((255 - ink as u32) * (255 - shade as u32) / 255) as u8,
                }
            })
            .collect();
        let x = ((w - pw) / 2) & !1;
        let y = (h * cue.style.y as usize / 100)
            .saturating_sub(ph / 2)
            .min(h - ph)
            & !1;
        Ok(Self {
            dims,
            cue: cue.clone(),
            x,
            y,
            w: pw,
            h: ph,
            mask,
            rgb: if look == Look::Yellow {
                [255, 217, 72]
            } else {
                [255; 3]
            },
        })
    }
    fn rgb(&self, rows: &mut [u8], deep: bool) {
        let stride = if deep { 6 } else { 4 };
        for (line, mask) in rows
            .chunks_exact_mut(self.dims.0 * stride)
            .zip(self.mask.chunks_exact(self.w))
        {
            for (pixel, &m) in line[self.x * stride..].chunks_exact_mut(stride).zip(mask) {
                if deep {
                    for (p, v) in pixel.as_chunks_mut::<2>().0.iter_mut().zip(self.rgb) {
                        *p = (m.mix(u16::from_le_bytes(*p) as u32, v as u32 * 257, 0) as u16)
                            .to_le_bytes();
                    }
                } else {
                    for (p, v) in pixel.iter_mut().zip(self.rgb) {
                        *p = m.mix(*p as u32, v as u32, 0) as u8;
                    }
                }
            }
        }
    }
    // Match the left-sited [1,2,1] horizontal prefilter in stitch.wgsl.
    fn chroma(&self, x: usize, y: usize) -> Pixel {
        let (mut ink, mut keep) = (0, 0);
        for row in [y, y + 1] {
            let k = row * self.w + x;
            let outside = Pixel { ink: 0, keep: 255 };
            for m in [
                if x > 0 { self.mask[k - 1] } else { outside },
                self.mask[k],
                self.mask[k],
                self.mask[k + 1],
            ] {
                ink += m.ink as u32;
                keep += m.keep as u32;
            }
        }
        Pixel {
            ink: (ink / 8) as u8,
            keep: (keep / 8) as u8,
        }
    }
    fn yuv(&self, rows: &mut [u8], ten: bool, chroma: bool) {
        let [r, g, b] = self.rgb.map(|v| v as f32 / 255.);
        let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let scale = if ten { 4 } else { 1 };
        let codes = [
            16. + 219. * l,
            128. + 112. * (b - l) / 0.9278,
            128. + 112. * (r - l) / 0.7874,
        ]
        .map(|v| (v * scale as f32).round() as u32);
        let black = if chroma { 128 } else { 16 } * scale;
        let stride = if ten { 2 } else { 1 };
        for (y, line) in rows.chunks_exact_mut(self.dims.0 * stride).enumerate() {
            let mut pixel = |x: usize, m: Pixel, color: u32| {
                let i = (self.x + x) * stride;
                if ten {
                    let v = u16::from_le_bytes([line[i], line[i + 1]]) >> 6;
                    line[i..i + 2].copy_from_slice(
                        &((m.mix(v as u32, color, black) as u16) << 6).to_le_bytes(),
                    );
                } else {
                    line[i] = m.mix(line[i] as u32, color, black) as u8;
                }
            };
            if chroma {
                for x in (0..self.w).step_by(2) {
                    let m = self.chroma(x, y * 2);
                    pixel(x, m, codes[1]);
                    pixel(x + 1, m, codes[2]);
                }
            } else {
                for x in 0..self.w {
                    pixel(x, self.mask[y * self.w + x], codes[0]);
                }
            }
        }
    }
}

pub(crate) struct Writer<'a> {
    timeline: &'a Timeline,
    dims: Dims,
    packed: Option<bool>,
    cache: Cache,
    rows: Vec<u8>,
}
impl<'a> Writer<'a> {
    pub fn new(t: &'a Timeline, dims: Dims, packed: bool) -> Option<Self> {
        (t.captions_visible() && !t.captions.is_empty()).then(|| Self {
            timeline: t,
            dims,
            packed: packed.then_some(t.output.hevc),
            cache: Cache::default(),
            rows: Vec::new(),
        })
    }
    pub fn write(&mut self, pipe: &mut impl Write, f: usize, bytes: &[u8]) -> Result<()> {
        let Some(cue) = self.timeline.caption(f) else {
            pipe.write_all(bytes)?;
            return Ok(());
        };
        let p = self.cache.get(cue, self.dims)?;
        let (w, h) = self.dims;
        let pitch = w * match self.packed {
            Some(true) => 2,
            Some(false) => 1,
            None => 6,
        };
        let mut cursor = 0;
        for plane in 0..=usize::from(self.packed.is_some()) {
            let start = (h * plane + (p.y >> plane)) * pitch;
            let end = start + (p.h >> plane) * pitch;
            pipe.write_all(&bytes[cursor..start])?;
            self.rows.clear();
            self.rows.extend_from_slice(&bytes[start..end]);
            match self.packed {
                Some(ten) => p.yuv(&mut self.rows, ten, plane == 1),
                None => p.rgb(&mut self.rows, true),
            }
            pipe.write_all(&self.rows)?;
            cursor = end;
        }
        pipe.write_all(&bytes[cursor..])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::captions::Style;
    #[test]
    fn repeated_video_changes_only_when_the_cue_is_live() -> Result<()> {
        let (w, h) = (320, 180);
        let mut t = Timeline::default();
        t.captions.push(Caption {
            start: 1,
            end: 3,
            text: "Lift\nNo. 3".into(),
            style: Style {
                look: Look::Yellow,
                ..Default::default()
            },
        });
        for packed in [false, true] {
            for ten in [false, true] {
                t.output.hevc = ten;
                let mut writer = Writer::new(&t, (w, h), packed).unwrap();
                let len = match (packed, ten) {
                    (false, _) => w * h * 6,
                    (true, true) => w * h * 3,
                    (true, false) => w * h * 3 / 2,
                };
                let mut data = vec![0; len];
                if packed {
                    if ten {
                        for (i, p) in data.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                            *p = if i < w * h { 64u16 << 6 } else { 512u16 << 6 }.to_le_bytes();
                        }
                    } else {
                        data[..w * h].fill(16);
                        data[w * h..].fill(128);
                    }
                }
                let mut out = Vec::new();
                for f in 0..4 {
                    writer.write(&mut out, f, &data)?;
                }
                let frames: Vec<_> = out.chunks_exact(data.len()).collect();
                assert_eq!(out.len(), 4 * data.len());
                assert_eq!(frames[0], data);
                assert_eq!(frames[1], frames[2]);
                assert_eq!(frames[3], data);
                assert_ne!(frames[1], data);
                if packed {
                    let stride = if ten { 2 } else { 1 };
                    let (y, uv) = frames[1].split_at(w * h * stride);
                    assert_ne!(uv, &data[w * h * stride..]);
                    if ten {
                        assert!(
                            y.as_chunks::<2>()
                                .0
                                .iter()
                                .any(|p| u16::from_le_bytes(*p) >> 6 > 750)
                        );
                        assert!(frames[1].as_chunks::<2>().0.iter().all(|p| p[0] & 63 == 0));
                    } else {
                        assert!(*y.iter().max().unwrap() > 190);
                    }
                } else {
                    let mut expected = data.clone();
                    Cache::default().paint(&t, 2, (w, h), &mut expected, true)?;
                    assert_eq!(frames[1], expected);
                }
            }
        }
        Ok(())
    }
    #[test]
    fn portrait_wrapping_cache_tracks_text_and_output_size() -> Result<()> {
        let mut t = Timeline::default();
        t.captions.push(Caption {
            start: 0,
            end: 5,
            text: "Down through the tree line\nThen over the ridge".into(),
            style: Style::default(),
        });
        let mut cache = Cache::default();
        for dims in [(180, 320), (384, 216), (180, 320)] {
            for look in [
                Look::Box,
                Look::Outline,
                Look::Title,
                Look::Mono,
                Look::Yellow,
            ] {
                t.captions[0].style = Style {
                    look,
                    size: 10,
                    y: 95,
                };
                let mut rgba = vec![32; dims.0 * dims.1 * 4];
                cache.paint(&t, 2, dims, &mut rgba, false)?;
                assert!(rgba.contains(&255));
                assert!(rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 32));
                let p = cache.0.as_ref().unwrap();
                assert!(p.x + p.w <= dims.0 && p.y + p.h <= dims.1);
                assert_eq!(p.cue.style.look, look);
            }
        }
        for (hidden, format) in [(true, 0), (false, 3)] {
            t.hide_captions = hidden;
            t.output.format = format;
            assert!(Writer::new(&t, (180, 320), true).is_none());
            let mut rgba = vec![32; 180 * 320 * 4];
            cache.paint(&t, 2, (180, 320), &mut rgba, false)?;
            assert!(rgba.iter().all(|&c| c == 32));
        }
        Ok(())
    }
}
