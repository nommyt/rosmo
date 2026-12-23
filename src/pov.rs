//! Frame a dark board against snow using the lower part of a leveled POV.
//! Estimate pitch only. Steering by board x would chase every carve.
use crate::{
    edit::Edit,
    media::{Clip, Decoder},
};
use anyhow::{Result, ensure};
const W: usize = 384;
const H: usize = 216;

#[derive(Clone, Copy, Debug)]
struct Tip {
    x: f32,
    y: f32,
}

fn tip(rgba: &[u8], prior: Option<Tip>) -> Option<Tip> {
    let green = |x: usize, y: usize| rgba[(y * W + x) * 4 + 1] as usize;
    // Local snow reference makes the threshold follow shade and sunlight.
    let mut snow: Vec<_> = (W / 4..W * 3 / 4)
        .step_by(3)
        .map(|x| green(x, H / 2))
        .collect();
    snow.sort_unstable();
    let reference = snow[snow.len() / 2];
    if reference < 48 {
        return None;
    }
    let dark = |x, y| green(x, y) * 100 < reference * 62;
    let mut best = None;
    let mut score = f32::INFINITY;
    for y in H * 55 / 100..H * 87 / 100 {
        let mut x = W / 4;
        while x < W * 3 / 4 {
            if !dark(x, y) {
                x += 1;
                continue;
            }
            let left = x;
            while x < W * 3 / 4 && dark(x, y) {
                x += 1;
            }
            let width = x - left;
            if !(6..=36).contains(&width) {
                continue;
            }
            let mid = (x + left) / 2;
            // A clear leading edge with a dark cap and material below it.
            if (left..x).filter(|&j| dark(j, y - 3)).count() * 3 > width
                || (mid - 5..=mid + 5).filter(|&j| dark(j, y + 2)).count() < 6
                || (mid - 10..=mid + 10).filter(|&j| dark(j, y + 9)).count() < 3
            {
                continue;
            }
            let p = Tip {
                x: mid as f32 / W as f32,
                y: y as f32 / H as f32,
            };
            let cost = prior.map_or((p.x - 0.5).abs() * 0.3 + (p.y - 0.71).abs(), |q| {
                (p.x - q.x).abs() * 0.6 + (p.y - q.y).abs()
            }) + 0.25 * p.y;
            if cost < score {
                score = cost;
                best = Some(p);
            }
        }
    }
    best
}

fn tilt(e: &Edit, y: f32, target: f32) -> f32 {
    let scale = e.base_lens().radius(e.camera[3]) * 2. * H as f32 / W as f32;
    let angle = |v: f32| {
        let a = ((v - 0.5) * scale * e.base_lens().lens_scale(0., 2. * v - 1.).y).atan();
        (a + (e.curvature * a.sin()).asin()).to_degrees()
    };
    (angle(target) - angle(y)).clamp(-10., 10.)
}

/// Fit a path inside a tolerance around the observed pitch. Each pass
/// propagates future or past constraints at a bounded angular speed.
/// Holding the base tilt when possible avoids following small vibrations.
fn path(points: &[Option<f32>], hz: f32) -> Vec<f32> {
    let mut bounds = Vec::with_capacity(points.len());
    for i in 0..points.len() {
        let local = &points[i.saturating_sub(1)..(i + 2).min(points.len())];
        let mut values = [0.; 3];
        let mut n = 0;
        for &v in local.iter().flatten() {
            values[n] = v;
            n += 1;
        }
        values[..n].sort_by(f32::total_cmp);
        bounds.push(if n >= 2 {
            let v = (values[(n - 1) / 2] + values[n / 2]) * 0.5;
            (v - 1.65, v + 1.65)
        } else {
            (-10., 10.)
        });
    }
    let step = 14. / hz;
    for _ in 0..2 {
        for i in 1..bounds.len() {
            let (lo, hi) = bounds[i - 1];
            bounds[i].0 = bounds[i].0.max(lo - step);
            bounds[i].1 = bounds[i].1.min(hi + step);
        }
        bounds.reverse();
    }
    let raw: Vec<_> = bounds
        .into_iter()
        .map(|(lo, hi)| {
            if lo > hi {
                (lo + hi) * 0.5
            } else {
                0_f32.clamp(lo, hi)
            }
        })
        .collect();
    let radius = (hz * 0.14).round().max(1.) as usize;
    (0..raw.len())
        .map(|i| {
            let mut sum = 0.;
            for j in 0..=2 * radius {
                let k = (i + j).saturating_sub(radius).min(raw.len() - 1);
                sum += raw[k] * (radius + 1 - j.abs_diff(radius)) as f32;
            }
            sum / (radius + 1).pow(2) as f32
        })
        .collect()
}

/// Simplify linear sections so the timeline stays editable. Use an
/// explicit stack for long takes and cap interpolation error in degrees.
fn key_indices(pitch: &[f32]) -> Vec<usize> {
    let mut keys = vec![0];
    // Bound the work even for pathological, constantly oscillating input.
    let mut ranges: Vec<_> = (0..pitch.len() - 1)
        .step_by(512)
        .map(|a| (a, (a + 512).min(pitch.len() - 1)))
        .rev()
        .collect();
    while let Some((a, b)) = ranges.pop() {
        let mut max = 0.12;
        let mut split = None;
        for i in a + 1..b {
            let linear = pitch[a] + (pitch[b] - pitch[a]) * (i - a) as f32 / (b - a) as f32;
            let error = (pitch[i] - linear).abs();
            if error > max {
                max = error;
                split = Some(i);
            }
        }
        if let Some(i) = split {
            ranges.push((i, b));
            ranges.push((a, i));
        } else {
            keys.push(b);
        }
    }
    keys
}

/// Return an ordinary editable camera path. Only apply it after analysis
/// succeeds, so cancellation or an unrelated scene cannot erase an edit.
pub fn board(
    c: &Clip,
    edit: &Edit,
    target: f32,
    mut progress: impl FnMut(usize) -> bool,
) -> Result<Edit> {
    edit.validate(c.frames)?;
    ensure!(
        (0.6..=0.8).contains(&target),
        "Board position must be between 0.60 and 0.80"
    );
    ensure!(
        c.rig.projection == 0. && edit.tracking.is_none() && edit.keys.is_empty(),
        "Use a dual-lens clip without existing keyframes or subject tracking"
    );
    let mut out = edit.clone();
    if edit.level == 3 {
        out.smooth_pov();
    } else {
        out.pov();
    }
    let mut view = Edit::new(c.frames);
    view.camera = out.camera;
    view.curvature = out.curvature;
    view.action_lens = out.action_lens;
    view.bank = out.bank;
    view.level = out.level;
    view.flow = false;
    let stride = (c.fps / 15.).round().max(1.) as usize;
    let mut d = Decoder::open(c, out.start, false, false, false, stride)?;
    let mut points = vec![];
    let mut prior = None;
    for f in (out.start..out.end).step_by(stride) {
        ensure!(progress(f - out.start), "Board analysis canceled");
        d.advance(f)?;
        let pixels = d.frame.render(&c.rig, f, &view, None, (W, H));
        let detected = tip(&pixels, prior);
        prior = detected;
        points.push(detected.map(|p| tilt(&out, p.y, target)));
    }
    let seen = points.iter().flatten().count();
    ensure!(
        seen >= 3 && seen * 2 >= points.len(),
        "No consistent dark board found against snow. Try a shorter trim or manual Rider POV."
    );
    ensure!(progress(out.end - out.start), "Board analysis canceled");
    let pitch = path(&points, c.fps as f32 / stride as f32);
    out.easing = 1;
    for i in key_indices(&pitch) {
        let mut camera = out.camera;
        camera[1] += pitch[i];
        out.keys.push((out.start + i * stride, camera));
    }
    if out.keys.last().unwrap().0 != out.end - 1 {
        out.keys.push((out.end - 1, out.keys.last().unwrap().1));
    }
    out.validate(c.frames)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_flat_frames_and_thin_marks() {
        let mut frame = vec![170; W * H * 4];
        assert!(tip(&frame, None).is_none());
        let fill = |f: &mut [u8], w: usize| {
            for y in 150..H {
                for x in W / 2 - w..W / 2 + w {
                    f[(y * W + x) * 4 + 1] = 35;
                }
            }
        };
        fill(&mut frame, 2);
        assert!(tip(&frame, None).is_none());
        fill(&mut frame, 9);
        let t = tip(&frame, None).unwrap();
        assert_eq!(t.x, 0.5);
        // The cap test accepts a leading edge within the preceding three rows.
        assert!((150.0..=152.).contains(&(t.y * H as f32)));
        let mut e = Edit::new(10);
        e.pov();
        assert!(tilt(&e, t.y, 0.71) > 0.);
        assert!(tilt(&e, 0.74, 0.71) < 0.);
        assert_eq!(tilt(&e, 0.71, 0.71), 0.);
    }

    #[test]
    fn ignore_spikes_anticipate_turns_and_relax_on_loss() {
        let mut obs = vec![Some(0.); 90];
        obs[4] = Some(10.);
        obs[30..42].fill(Some(-9.));
        obs[42..].fill(None);
        let p = path(&obs, 15.);
        assert_eq!(p[4], 0.);
        assert!(p[29] < -0.1 && p[36] < -4.);
        assert_eq!(p[89], 0.);
        assert!(
            p.windows(2)
                .all(|w| (w[1] - w[0]).abs() <= 14. / 15. + 1e-4)
        );
        let keys = key_indices(&p);
        assert!(keys.len() < p.len() / 3);
        for pair in keys.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            for i in a..=b {
                let v = p[a] + (p[b] - p[a]) * (i - a) as f32 / (b - a) as f32;
                assert!((v - p[i]).abs() <= 0.1201);
            }
        }
        assert_eq!(key_indices(&[0.; 1030]), [0, 512, 1024, 1029]);
    }
}
