//! Barabashka's mark, drawn in code: a little white ghost with two eyes. For the tray icon and for
//! the corner of our own windows.

/// ARGB colour of the ghost at a point of a 32×32 square; 0 outside.
fn pixel(x: f32, y: f32) -> u32 {
    let in_circle = |cx: f32, cy: f32, r: f32| (x - cx).powi(2) + (y - cy).powi(2) <= r * r;
    let head = in_circle(16.0, 14.0, 12.0);
    let body = (4.0..=28.0).contains(&x) && (14.0..=26.0).contains(&y);
    let hem = [8.0, 16.0, 24.0].iter().any(|&cx| in_circle(cx, 26.0, 4.0));
    if in_circle(11.5, 13.5, 2.6) || in_circle(20.5, 13.5, 2.6) {
        0xFF20_2024
    } else if head || body || hem {
        0xFFF4_F4F6
    } else {
        0
    }
}

/// `size`×`size` ARGB pixels, top row first, smoothed by 4×4 supersampling. `premultiplied` for
/// drawing on a canvas; straight colour for an icon bitmap.
pub fn pixels(size: i32, premultiplied: bool) -> Vec<u32> {
    let step = 32.0 / size.max(1) as f32;
    let mut pixels = vec![0u32; (size * size).max(0) as usize];
    for (i, out) in pixels.iter_mut().enumerate() {
        let (x, y) = ((i as i32 % size) as f32, (i as i32 / size) as f32);
        let (mut covered, mut red, mut green, mut blue) = (0u32, 0u32, 0u32, 0u32);
        for sy in 0..4 {
            for sx in 0..4 {
                let c = pixel((x + (sx as f32 + 0.5) / 4.0) * step, (y + (sy as f32 + 0.5) / 4.0) * step);
                if c != 0 {
                    covered += 1;
                    red += (c >> 16) & 0xFF;
                    green += (c >> 8) & 0xFF;
                    blue += c & 0xFF;
                }
            }
        }
        if covered == 0 {
            continue;
        }
        let alpha = covered * 255 / 16;
        let (r, g, b) = (red / covered, green / covered, blue / covered);
        *out = if premultiplied {
            (alpha << 24) | ((r * alpha / 255) << 16) | ((g * alpha / 255) << 8) | (b * alpha / 255)
        } else {
            (alpha << 24) | (r << 16) | (g << 8) | b
        };
    }
    pixels
}
