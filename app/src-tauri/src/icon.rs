//! Tray icons drawn at run time: a rounded square in the state colour with
//! one bar per job slot (up to 4). Busy slots are bright, waiting slots dim.

use tauri::image::Image;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tone {
    Work,
    Game,
    Paused,
    Error,
}

impl Tone {
    fn rgb(self) -> [u8; 3] {
        match self {
            Tone::Work => [46, 160, 67],
            Tone::Game => [210, 153, 34],
            Tone::Paused => [110, 118, 129],
            Tone::Error => [218, 54, 51],
        }
    }
}

const N: u32 = 32;

fn in_rounded(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> bool {
    if x < x0 || x > x1 || y < y0 || y > y1 {
        return false;
    }
    let cx = x.clamp(x0 + r, x1 - r);
    let cy = y.clamp(y0 + r, y1 - r);
    (x - cx).powi(2) + (y - cy).powi(2) <= r * r
}

/// RGBA pixels, 32x32.
pub fn pixels(tone: Tone, slots: usize, busy: usize) -> Vec<u8> {
    let [r, g, b] = tone.rgb();
    let slots = slots.clamp(1, 4);
    let mut px = vec![0u8; (N * N * 4) as usize];
    let bar_h = 4.0;
    let gap = 2.0;
    let total = slots as f32 * bar_h + (slots as f32 - 1.0) * gap;
    let top = (N as f32 - total) / 2.0;
    for y in 0..N {
        for x in 0..N {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let i = ((y * N + x) * 4) as usize;
            if !in_rounded(fx, fy, 1.0, 1.0, 31.0, 31.0, 7.0) {
                continue;
            }
            px[i..i + 4].copy_from_slice(&[r, g, b, 255]);
            for s in 0..slots {
                let y0 = top + s as f32 * (bar_h + gap);
                if in_rounded(fx, fy, 7.0, y0, 25.0, y0 + bar_h, 1.5) {
                    let a = if s < busy { 255 } else { 110 };
                    // white blended over the background
                    let mix = |c: u8| ((c as u32 * (255 - a) + 255 * a) / 255) as u8;
                    px[i..i + 4].copy_from_slice(&[mix(r), mix(g), mix(b), 255]);
                }
            }
        }
    }
    px
}

pub fn image(tone: Tone, slots: usize, busy: usize) -> Image<'static> {
    Image::new_owned(pixels(tone, slots, busy), N, N)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_clear_center_coloured() {
        let p = pixels(Tone::Work, 3, 1);
        assert_eq!(p.len(), 32 * 32 * 4);
        assert_eq!(p[3], 0, "corner is transparent");
        let mid = ((2 * 32 + 16) * 4) as usize;
        assert_eq!(&p[mid..mid + 4], &[46, 160, 67, 255]);
    }

    #[test]
    fn busy_bars_brighter_than_waiting() {
        let busy = pixels(Tone::Game, 2, 2);
        let idle = pixels(Tone::Game, 2, 0);
        assert_ne!(busy, idle);
        let sum = |p: &Vec<u8>| p.iter().map(|&v| v as u64).sum::<u64>();
        assert!(sum(&busy) > sum(&idle));
    }
}
