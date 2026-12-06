//! Simple edits: crop, straighten and brightness. The file itself is never
//! changed: an edit is kept in the library and in the photo's sidecar (as
//! Lightroom's own crop and exposure settings, so Lightroom and other PCs
//! see it), and the pictures shown are made from the original with it.

use serde::{Deserialize, Serialize};

/// An edit, measured on the picture as it's shown (turned upright).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Edit {
    /// Two opposite corners of the crop, as fractions of the picture: left,
    /// top, right, bottom. The crop is turned by `angle` about their middle
    /// (Lightroom's way), so with an angle they are its own top left and
    /// bottom right corners, not a box around it.
    pub crop: Option<[f32; 4]>,
    /// Straightening, in degrees: the picture is turned clockwise by this
    /// much (the crop counterclockwise). Only with a crop.
    pub angle: f32,
    /// Brightness, in stops.
    pub exposure: f32,
}

impl Edit {
    /// Changes nothing.
    pub fn is_neutral(&self) -> bool {
        self.crop.is_none() && self.exposure.abs() < 0.005
    }

    /// Tidies what was asked for: a crop at least a little of the picture,
    /// within sensible limits.
    pub fn clean(mut self) -> Edit {
        self.exposure = finite(self.exposure).clamp(-5.0, 5.0);
        self.angle = finite(self.angle).clamp(-45.0, 45.0);
        self.crop = self.crop.filter(|c| {
            c.iter().all(|v| v.is_finite())
                && (c[2] - c[0]).abs() > 0.01
                && (c[3] - c[1]).abs() > 0.01
                && !(self.angle.abs() < 0.01
                    && c[0] <= 0.0
                    && c[1] <= 0.0
                    && c[2] >= 1.0
                    && c[3] >= 1.0)
        });
        if self.crop.is_none() {
            self.angle = 0.0;
        }
        self
    }

    /// Short and the same for the same edit: tells renditions apart.
    pub fn key(&self) -> String {
        let text = format!(
            "{:?}|{:.2}|{:.2}",
            self.crop.map(|c| c.map(|v| (v * 10000.0).round() as i32)),
            self.angle,
            self.exposure
        );
        format!("{:016x}", xxhash_rust::xxh3::xxh3_64(text.as_bytes()))
    }

    /// How big a `width` × `height` picture is once edited.
    pub fn size(&self, width: u32, height: u32) -> (u32, u32) {
        match self.rect(width as f32, height as f32) {
            Some(r) => (
                (r.w.abs().round() as u32).max(1),
                (r.h.abs().round() as u32).max(1),
            ),
            None => (width, height),
        }
    }

    /// The crop on a `width` × `height` picture, in pixels.
    fn rect(&self, width: f32, height: f32) -> Option<Rect> {
        let [l, t, r, b] = self.crop?;
        let (sin, cos) = (-self.angle.to_radians()).sin_cos();
        let (u, v) = ((cos, sin), (-sin, cos));
        let d = ((r - l) * width, (b - t) * height);
        Some(Rect {
            centre: ((l + r) / 2.0 * width, (t + b) / 2.0 * height),
            w: d.0 * u.0 + d.1 * u.1,
            h: d.0 * v.0 + d.1 * v.1,
            angle: self.angle,
        })
    }

    /// The same crop, from a rectangle on a `width` × `height` picture.
    fn from_rect(rect: Rect, width: f32, height: f32, exposure: f32) -> Edit {
        let (sin, cos) = (-rect.angle.to_radians()).sin_cos();
        let (u, v) = ((cos, sin), (-sin, cos));
        let half = (
            (rect.w * u.0 + rect.h * v.0) / 2.0,
            (rect.w * u.1 + rect.h * v.1) / 2.0,
        );
        Edit {
            crop: Some([
                (rect.centre.0 - half.0) / width,
                (rect.centre.1 - half.1) / height,
                (rect.centre.0 + half.0) / width,
                (rect.centre.1 + half.1) / height,
            ]),
            angle: rect.angle,
            exposure,
        }
    }

    /// The edit as measured on the file's pixels as stored, before its
    /// EXIF `orientation` turns them upright: how Lightroom keeps a crop.
    /// `width` × `height` is the upright picture's size.
    pub fn to_stored(&self, orientation: u16, width: u32, height: u32) -> Edit {
        self.reframe(inverse(orientation), (width as f32, height as f32))
    }

    /// The reverse of [`Edit::to_stored`]: `width` × `height` is still the
    /// upright picture's size.
    pub fn from_stored(&self, orientation: u16, width: u32, height: u32) -> Edit {
        let (w, h) = (width as f32, height as f32);
        let stored = if swaps(orientation) { (h, w) } else { (w, h) };
        self.reframe(orientation, stored)
    }

    /// Carries the edit across the change `orientation` makes, from a
    /// picture `size` big.
    fn reframe(&self, orientation: u16, size: (f32, f32)) -> Edit {
        let Some(rect) = self.rect(size.0, size.1) else {
            return *self;
        };
        let to = if swaps(orientation) {
            (size.1, size.0)
        } else {
            size
        };
        let (x, y) = turn(
            orientation,
            (rect.centre.0 / size.0, rect.centre.1 / size.1),
        );
        let (w, h) = if swaps(orientation) {
            (rect.h, rect.w)
        } else {
            (rect.w, rect.h)
        };
        let rect = Rect {
            centre: (x * to.0, y * to.1),
            w,
            h,
            angle: if mirrors(orientation) {
                -rect.angle
            } else {
                rect.angle
            },
        };
        Edit::from_rect(rect, to.0, to.1, self.exposure)
    }
}

fn finite(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

/// A turned rectangle: its middle, its own width and height, and how far
/// it's turned (counterclockwise, degrees).
#[derive(Debug, Clone, Copy)]
struct Rect {
    centre: (f32, f32),
    w: f32,
    h: f32,
    angle: f32,
}

fn swaps(orientation: u16) -> bool {
    (5..=8).contains(&orientation)
}

fn mirrors(orientation: u16) -> bool {
    matches!(orientation, 2 | 4 | 5 | 7)
}

/// The orientation that undoes `orientation`.
fn inverse(orientation: u16) -> u16 {
    match orientation {
        6 => 8,
        8 => 6,
        o => o,
    }
}

/// Where a point (fractions of the picture) of a stored picture ends up
/// once `orientation` has turned it upright.
fn turn(orientation: u16, (x, y): (f32, f32)) -> (f32, f32) {
    match orientation {
        2 => (1.0 - x, y),
        3 => (1.0 - x, 1.0 - y),
        4 => (x, 1.0 - y),
        5 => (y, x),
        6 => (1.0 - y, x),
        7 => (1.0 - y, 1.0 - x),
        8 => (y, 1.0 - x),
        _ => (x, y),
    }
}

/// Applies `edit` to an upright RGB picture.
pub fn apply(rgb: &[u8], width: u32, height: u32, edit: &Edit) -> (Vec<u8>, u32, u32) {
    let (w, h) = (width as f32, height as f32);
    let rect = edit.rect(w, h).unwrap_or(Rect {
        centre: (w / 2.0, h / 2.0),
        w,
        h,
        angle: 0.0,
    });
    let out_w = (rect.w.abs().round() as u32).clamp(1, width.max(1) * 2);
    let out_h = (rect.h.abs().round() as u32).clamp(1, height.max(1) * 2);
    let (sin, cos) = (-rect.angle.to_radians()).sin_cos();
    let (u, v) = ((cos, sin), (-sin, cos));
    let scale = (rect.w.abs() / out_w as f32, rect.h.abs() / out_h as f32);
    let (sx, sy) = (rect.w.signum() * scale.0, rect.h.signum() * scale.1);
    let lut = brighten(edit.exposure);
    let mut out = vec![0u8; out_w as usize * out_h as usize * 3];
    let at = |x: i64, y: i64| -> [f32; 3] {
        let x = x.clamp(0, width as i64 - 1) as usize;
        let y = y.clamp(0, height as i64 - 1) as usize;
        let i = (y * width as usize + x) * 3;
        [rgb[i] as f32, rgb[i + 1] as f32, rgb[i + 2] as f32]
    };
    for (row, line) in out.chunks_mut(out_w as usize * 3).enumerate() {
        let oy = (row as f32 + 0.5) * sy - rect.h / 2.0;
        for col in 0..out_w as usize {
            let ox = (col as f32 + 0.5) * sx - rect.w / 2.0;
            // Pixel centres sit at .5.
            let px = rect.centre.0 + ox * u.0 + oy * v.0 - 0.5;
            let py = rect.centre.1 + ox * u.1 + oy * v.1 - 0.5;
            let (x0, y0) = (px.floor(), py.floor());
            let (fx, fy) = (px - x0, py - y0);
            let (x0, y0) = (x0 as i64, y0 as i64);
            let (a, b, c, d) = (
                at(x0, y0),
                at(x0 + 1, y0),
                at(x0, y0 + 1),
                at(x0 + 1, y0 + 1),
            );
            for k in 0..3 {
                let top = a[k] + (b[k] - a[k]) * fx;
                let bottom = c[k] + (d[k] - c[k]) * fx;
                let value = (top + (bottom - top) * fy).round().clamp(0.0, 255.0) as usize;
                line[col * 3 + k] = lut[value];
            }
        }
    }
    (out, out_w, out_h)
}

/// What each sRGB value becomes `stops` brighter: the light itself is
/// doubled per stop, as a camera would.
fn brighten(stops: f32) -> [u8; 256] {
    let gain = 2f32.powf(stops);
    std::array::from_fn(|i| {
        let c = i as f32 / 255.0;
        let linear = if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        };
        let l = (linear * gain).min(1.0);
        let s = if l <= 0.003_130_8 {
            l * 12.92
        } else {
            1.055 * l.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0).round().clamp(0.0, 255.0) as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    #[test]
    fn neutral_is_nothing() {
        assert!(Edit::default().is_neutral());
        let whole = Edit {
            crop: Some([0.0, 0.0, 1.0, 1.0]),
            ..Edit::default()
        };
        assert!(whole.clean().is_neutral());
        let turned = Edit {
            angle: 3.0,
            ..Edit::default()
        };
        assert_eq!(turned.clean().angle, 0.0, "no angle without a crop");
    }

    #[test]
    fn crops_and_brightens() {
        // 4 × 2: left half black, right half grey.
        let mut rgb = Vec::new();
        for _y in 0..2 {
            for x in 0..4 {
                let v = if x < 2 { 0 } else { 100 };
                rgb.extend([v, v, v]);
            }
        }
        let right = Edit {
            crop: Some([0.5, 0.0, 1.0, 1.0]),
            ..Edit::default()
        };
        let (out, w, h) = apply(&rgb, 4, 2, &right);
        assert_eq!((w, h), (2, 2));
        assert!(out.iter().all(|&v| v == 100));
        let brighter = Edit {
            exposure: 1.0,
            ..right
        };
        let (out, ..) = apply(&rgb, 4, 2, &brighter);
        assert!(out.iter().all(|&v| v > 130 && v < 140), "{out:?}");
        let (out, w, h) = apply(&rgb, 4, 2, &Edit::default());
        assert_eq!((w, h, out), (4, 2, rgb));
    }

    #[test]
    fn straightening_keeps_the_size_asked_for() {
        // A turned crop's corners: its own width and height come back.
        let rect = Rect {
            centre: (300.0, 200.0),
            w: 400.0,
            h: 250.0,
            angle: 10.0,
        };
        let edit = Edit::from_rect(rect, 600.0, 400.0, 0.0);
        let back = edit.rect(600.0, 400.0).unwrap();
        assert!((back.w - 400.0).abs() < 0.01 && (back.h - 250.0).abs() < 0.01);
        let (_, w, h) = apply(&vec![50; 600 * 400 * 3], 600, 400, &edit);
        assert_eq!((w, h), (400, 250));
    }

    #[test]
    fn turned_upright_and_back() {
        let edit = Edit {
            crop: Some([0.1, 0.2, 0.6, 0.9]),
            angle: 5.0,
            exposure: 0.5,
        };
        for orientation in 1..=8 {
            let stored = edit.to_stored(orientation, 600, 400);
            let back = stored.from_stored(orientation, 600, 400);
            assert!(
                close(back.crop.unwrap(), edit.crop.unwrap()),
                "{orientation}: {back:?}"
            );
            assert!((back.angle - edit.angle).abs() < 1e-4);
            assert_eq!(back.exposure, 0.5);
        }
        // A portrait shot held turned right: the upright left edge was
        // the stored picture's bottom.
        let left_half = Edit {
            crop: Some([0.0, 0.0, 0.5, 1.0]),
            ..Edit::default()
        };
        let stored = left_half.to_stored(6, 400, 600);
        assert!(
            close(stored.crop.unwrap(), [0.0, 0.5, 1.0, 1.0]),
            "{stored:?}"
        );
        // Mirrored: the angle turns the other way.
        assert_eq!(edit.to_stored(2, 600, 400).angle, -5.0);
    }

    #[test]
    fn same_edit_same_key() {
        let a = Edit {
            exposure: 0.3,
            ..Edit::default()
        };
        assert_eq!(a.key(), a.key());
        assert_ne!(a.key(), Edit::default().key());
    }
}
