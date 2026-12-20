//! Built-in Wisland Gaze v0.1.7. Each portrait has a premultiplied BGRA base
//! followed by an eye texture whose alpha channel is the fixed eyelid mask.
use crate::home_view::PetFace;
use std::cell::RefCell;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_INTERPOLATION_MODE_LINEAR, ID2D1Bitmap1, ID2D1DeviceContext,
};
use windows::core::Interface;
use wisland_core::shape::PointF;

const W: usize = 384;
const H: usize = 210;
const PLANE: usize = W * H * 4;
const RECORD: usize = PLANE * 2;
pub const GAZE_COUNT: usize = 10;
const PACK: &[u8; 16 + GAZE_COUNT * RECORD] = include_bytes!("../../../assets/gaze.wisp");

fn layers(index: usize) -> (&'static [u8], &'static [u8]) {
    let start = 16 + index % GAZE_COUNT * RECORD;
    PACK[start..start + RECORD].split_at(PLANE)
}

fn render(index: usize, gaze: (f32, f32), out: &mut Vec<u8>) {
    let (base, tex) = layers(index);
    out.clear();
    out.extend_from_slice(base);
    // The large and small eyes have separate travel limits. Never translate hair or lashes.
    for (i, pixel) in out.chunks_exact_mut(4).enumerate() {
        let cover = tex[i * 4 + 3];
        if cover == 0 {
            continue;
        }
        let x = i % W;
        let y = i / W;
        let (rx, ry) = if x < 240 { (17.0, 9.0) } else { (7.0, 5.0) };
        let u = (x as f32 - gaze.0 * rx).clamp(0.0, (W - 1) as f32);
        let v = (y as f32 - gaze.1 * ry).clamp(0.0, (H - 1) as f32);
        let a = (u as usize).min(W - 2);
        let b = (v as usize).min(H - 2);
        let (fx, fy) = (u - a as f32, v - b as f32);
        let k = cover as f32 / 255.0;
        for c in 0..3 {
            let j = (b * W + a) * 4 + c;
            let row = |p: usize| tex[p] as f32 * (1.0 - fx) + tex[p + 4] as f32 * fx;
            let rgb = row(j) * (1.0 - fy) + row(j + W * 4) * fy;
            let mix = (1.0 - k) * pixel[c] as f32 + k * rgb;
            pixel[c] = (mix.round() as u8).min(pixel[3]);
        }
    }
}

// Both views use the same frame. Keep the bitmap on its owning D2D context
// and update its pixels only when the character or gaze changes.
struct Cache {
    owner: usize,
    bitmap: ID2D1Bitmap1,
    frame: usize,
    look: (f32, f32),
    pixels: Vec<u8>,
}

thread_local! {
    static CACHE: RefCell<Option<Cache>> = const { RefCell::new(None) };
}

pub(crate) fn clear_for(owner: usize) {
    CACHE.with_borrow_mut(|slot| {
        if slot.as_ref().is_some_and(|c| c.owner == owner) {
            *slot = None;
        }
    });
}

fn bitmap(ctx: &ID2D1DeviceContext, frame: usize, look: (f32, f32)) -> Option<ID2D1Bitmap1> {
    let owner = ctx.as_raw() as usize;
    CACHE.with_borrow_mut(|slot| {
        if let Some(cache) = slot.as_mut().filter(|c| c.owner == owner) {
            if cache.frame != frame || cache.look != look {
                render(frame, look, &mut cache.pixels);
                // render always fills one complete W x H BGRA plane.
                unsafe {
                    cache
                        .bitmap
                        .CopyFromMemory(None, cache.pixels.as_ptr().cast(), (W * 4) as u32)
                        .ok()?;
                }
                cache.frame = frame;
                cache.look = look;
            }
            return Some(cache.bitmap.clone());
        }
        let mut pixels = Vec::new();
        render(frame, look, &mut pixels);
        let bitmap = crate::brand::bitmap_from_pbgra(ctx, W as u32, H as u32, &pixels)?;
        *slot = Some(Cache {
            owner,
            bitmap: bitmap.clone(),
            frame,
            look,
            pixels,
        });
        Some(bitmap)
    })
}

pub(crate) fn paint(
    ctx: &ID2D1DeviceContext,
    center: PointF,
    face: PetFace,
    scale: f32,
    alpha: f32,
) -> bool {
    let Some(frame) = face.gaze_frame else {
        return false;
    };
    if scale <= 0.0 || alpha <= 0.0 {
        return true;
    }
    let Some(image) = bitmap(ctx, frame, face.look) else {
        return false;
    };
    let half_h = 18.0 * scale * (1.0 - 0.075 * face.press.clamp(0.0, 1.0));
    let half_w = half_h * W as f32 / H as f32;
    let rect = D2D_RECT_F {
        left: center.x - half_w,
        top: center.y - half_h,
        right: center.x + half_w,
        bottom: center.y + half_h,
    };
    unsafe {
        ctx.DrawBitmap(
            &image,
            Some(&rect),
            alpha.clamp(0.0, 1.0),
            D2D1_INTERPOLATION_MODE_LINEAR,
            None,
            None,
        );
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_ten_portraits_move_both_eyes_and_keep_the_rest_fixed() {
        assert_eq!(&PACK[..8], b"WISGAZE1");
        assert_eq!(&PACK[8..12], &(GAZE_COUNT as u32).to_le_bytes());
        let mut left = Vec::new();
        let mut right = Vec::new();
        for frame in 0..GAZE_COUNT {
            let (base, mask) = layers(frame);
            assert!((0..frame).all(|i| layers(i).0 != base));
            render(frame, (-1., 0.), &mut left);
            render(frame, (1., 0.), &mut right);
            let mut moved = [0, 0];
            for i in (0..PLANE).step_by(4) {
                if mask[i + 3] == 0 {
                    assert_eq!(left[i..i + 4], base[i..i + 4]);
                    assert_eq!(right[i..i + 4], base[i..i + 4]);
                } else if left[i..i + 3] != right[i..i + 3] {
                    let large = i / 4 % W < 240;
                    moved[usize::from(large)] += 1;
                    if mask[i + 3] == 255 {
                        let shift = if large { 17 * 4 } else { 7 * 4 };
                        assert_eq!(right[i..i + 3], mask[i - shift..i - shift + 3]);
                    }
                }
            }
            assert!(
                moved.iter().all(|&count| count > 100),
                "frame {frame}: {moved:?}"
            );
        }
    }
}
