//! User-replaceable expression packs for the Wisland pet.
//!
//! Packs live under `data/pet_packs/` (gitignored local user data) and can be:
//! - A folder of standard images (`.png`, `.jpg`, `.jpeg`, `.webp`, `.bmp`),
//!   automatically sorted and rendered with subtle cursor parallax & elastic squish.
//! - A `.wisp` eye-tracking pack (either `<name>.wisp` or `<name>/*.wisp`) whose
//!   premultiplied BGRA base + eye mask layers track the cursor smoothly.
//!
//! The built-in `"classic"` vector expressions remain the zero-asset default preset.

use std::borrow::Cow;
use std::cell::RefCell;
use std::fs;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F, D2D1_COLOR_F, D2D1_GRADIENT_STOP,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_LAYER_PARAMETERS1,
    ID2D1Bitmap1, ID2D1Brush, ID2D1DeviceContext,
};
use windows::core::Interface;
use wisland_core::shape::RectF;

use crate::compact::TextFormats;
use crate::d2d::make_linear_gradient;
use crate::home_view::PetFace;

// A colon cannot occur in a local Windows folder name. Local packs named
// "侧眸" keep their own identity and remain editable.
pub const BUILTIN_GAZE_ID: &str = "builtin:gaze";
const BUILTIN_GAZE: &[u8] = include_bytes!("../../../assets/pet_packs/gaze/gaze.wisp");

const WISP_MAGIC: &[u8; 8] = b"WISGAZE1";
const WISP_W: usize = 384;
const WISP_H: usize = 210;
const WISP_PLANE: usize = WISP_W * WISP_H * 4;
const WISP_RECORD: usize = WISP_PLANE * 2;
const WISP_HEADER: usize = 16;

/// How a custom expression image fills the compact pill or expanded Home pet card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PetFitMode {
    /// Stretch across the full pill/card for a cute wide-expression look.
    #[default]
    Stretch,
    /// Fill the pill/card proportionally, cropping overflow without empty margins.
    Cover,
    /// Fit completely inside the pill/card with rounded corners.
    Contain,
}

impl PetFitMode {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw
            .unwrap_or("stretch")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "cover" => Self::Cover,
            "contain" => Self::Contain,
            _ => Self::Stretch,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stretch => "stretch",
            Self::Cover => "cover",
            Self::Contain => "contain",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PetPackKind {
    Wisp,
    Images,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PetPackInfo {
    pub id: String,
    pub frame_count: usize,
    pub kind: PetPackKind,
}

enum LoadedPack {
    Wisp {
        bytes: Cow<'static, [u8]>,
        count: usize,
    },
    Images {
        paths: Vec<PathBuf>,
    },
}

impl LoadedPack {
    fn frame_count(&self) -> usize {
        match self {
            Self::Wisp { count, .. } => *count,
            Self::Images { paths } => paths.len(),
        }
    }
}

struct ActivePack {
    generation: u64,
    pack: Option<LoadedPack>,
}

static ACTIVE: RwLock<ActivePack> = RwLock::new(ActivePack {
    generation: 0,
    pack: None,
});

static PACKS_DIRTY: AtomicBool = AtomicBool::new(false);

pub fn mark_dirty() {
    PACKS_DIRTY.store(true, Ordering::Relaxed);
}

pub fn take_dirty() -> bool {
    PACKS_DIRTY.swap(false, Ordering::Relaxed)
}

/// Returns the local user expression packs directory (`<cwd>/data/pet_packs`).
pub fn pet_packs_dir() -> PathBuf {
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("data")
        .join("pet_packs")
}

pub fn is_supported_image_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "bmp"
            )
        })
}

pub fn is_wisp_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wisp"))
}

fn validate_wisp_bytes(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < WISP_HEADER || &bytes[..8] != WISP_MAGIC {
        return None;
    }
    let count = u32::from_le_bytes(bytes[8..12].try_into().ok()?) as usize;
    if count == 0 || count > 256 {
        return None;
    }
    let expected = WISP_HEADER.checked_add(count.checked_mul(WISP_RECORD)?)?;
    (bytes.len() == expected).then_some(count)
}

fn inspect_wisp_file(path: &Path) -> Option<usize> {
    let meta = fs::metadata(path).ok()?;
    let len = usize::try_from(meta.len()).ok()?;
    if len < WISP_HEADER {
        return None;
    }
    let mut header = [0u8; WISP_HEADER];
    use std::io::Read;
    let mut file = fs::File::open(path).ok()?;
    file.read_exact(&mut header).ok()?;
    if &header[..8] != WISP_MAGIC {
        return None;
    }
    let count = u32::from_le_bytes(header[8..12].try_into().ok()?) as usize;
    if count == 0 || count > 256 {
        return None;
    }
    let expected = WISP_HEADER.checked_add(count.checked_mul(WISP_RECORD)?)?;
    (len == expected).then_some(count)
}

fn natural_key(name: &str) -> Vec<(u8, u64, String)> {
    let mut out = Vec::new();
    let mut chars = name.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_ascii_digit() {
            let mut num = 0u64;
            while let Some(&d) = chars.peek() {
                if let Some(digit) = d.to_digit(10) {
                    num = num.saturating_mul(10).saturating_add(u64::from(digit));
                    chars.next();
                } else {
                    break;
                }
            }
            out.push((0, num, String::new()));
        } else {
            let mut text = String::new();
            while let Some(&ch) = chars.peek() {
                if ch.is_ascii_digit() {
                    break;
                }
                text.extend(ch.to_lowercase());
                chars.next();
            }
            out.push((1, 0, text));
        }
    }
    out
}

fn collect_folder_images(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_supported_image_ext(p))
        .collect();
    paths.sort_by(|a, b| {
        let ka = natural_key(a.file_name().and_then(|s| s.to_str()).unwrap_or_default());
        let kb = natural_key(b.file_name().and_then(|s| s.to_str()).unwrap_or_default());
        ka.cmp(&kb)
    });
    paths
}

fn find_folder_wisp(dir: &Path) -> Option<(PathBuf, usize)> {
    let preferred = dir.join("gaze.wisp");
    if preferred.is_file()
        && let Some(count) = inspect_wisp_file(&preferred)
    {
        return Some((preferred, count));
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return None;
    };
    let mut wisps: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && is_wisp_ext(p))
        .collect();
    wisps.sort();
    for path in wisps {
        if let Some(count) = inspect_wisp_file(&path) {
            return Some((path, count));
        }
    }
    None
}

/// The embedded pack is always available, including on a fresh installation.
pub fn list_packs() -> Vec<PetPackInfo> {
    let mut packs = list_packs_in(&pet_packs_dir());
    if let Some(frame_count) = validate_wisp_bytes(BUILTIN_GAZE) {
        packs.insert(
            0,
            PetPackInfo {
                id: BUILTIN_GAZE_ID.to_owned(),
                frame_count,
                kind: PetPackKind::Wisp,
            },
        );
    }
    packs
}

pub fn list_packs_in(dir: &Path) -> Vec<PetPackInfo> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut packs = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            dirs.push(path);
        } else if path.is_file() && is_wisp_ext(&path) {
            files.push(path);
        }
    }
    for path in dirs {
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.starts_with('.') || name.eq_ignore_ascii_case("classic") {
            continue;
        }
        if let Some((_, count)) = find_folder_wisp(&path) {
            seen.insert(name.to_owned());
            packs.push(PetPackInfo {
                id: name.to_owned(),
                frame_count: count,
                kind: PetPackKind::Wisp,
            });
        } else {
            let images = collect_folder_images(&path);
            if !images.is_empty() {
                seen.insert(name.to_owned());
                packs.push(PetPackInfo {
                    id: name.to_owned(),
                    frame_count: images.len(),
                    kind: PetPackKind::Images,
                });
            }
        }
    }
    for path in files {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem.starts_with('.') || stem.eq_ignore_ascii_case("classic") || seen.contains(stem) {
            continue;
        }
        if let Some(count) = inspect_wisp_file(&path) {
            seen.insert(stem.to_owned());
            packs.push(PetPackInfo {
                id: stem.to_owned(),
                frame_count: count,
                kind: PetPackKind::Wisp,
            });
        }
    }
    packs.sort_by_key(|pack| pack.id.to_lowercase());
    packs
}

fn is_safe_pack_id(pack_id: &str) -> bool {
    !pack_id.is_empty()
        && !pack_id.contains("..")
        && !pack_id.contains('/')
        && !pack_id.contains('\\')
        && !pack_id.contains(':')
}

/// Loads either an embedded preset or a user pack.
/// Returns `(frame_count, generation)`. `frame_count == 0` selects the classic vector preset.
pub fn load_active_pack(pack_id: &str) -> (usize, u64) {
    load_active_pack_from(&pet_packs_dir(), pack_id)
}

pub fn load_active_pack_from(dir: &Path, pack_id: &str) -> (usize, u64) {
    let trimmed = pack_id.trim();
    let loaded = if trimmed == BUILTIN_GAZE_ID {
        load_wisp(Cow::Borrowed(BUILTIN_GAZE))
    } else if trimmed.eq_ignore_ascii_case("classic") || !is_safe_pack_id(trimmed) {
        None
    } else {
        load_local_pack(dir, trimmed)
    };
    let count = loaded.as_ref().map_or(0, LoadedPack::frame_count);
    let mut guard = ACTIVE.write().unwrap_or_else(|e| e.into_inner());
    guard.generation = guard.generation.wrapping_add(1).max(1);
    guard.pack = loaded;
    (count, guard.generation)
}

fn load_wisp(bytes: Cow<'static, [u8]>) -> Option<LoadedPack> {
    let count = validate_wisp_bytes(&bytes)?;
    Some(LoadedPack::Wisp { bytes, count })
}

fn load_local_pack(dir: &Path, id: &str) -> Option<LoadedPack> {
    let folder = dir.join(id);
    let file = if folder.is_dir() {
        if let Some((path, _)) = find_folder_wisp(&folder) {
            path
        } else {
            let paths = collect_folder_images(&folder);
            return (!paths.is_empty()).then_some(LoadedPack::Images { paths });
        }
    } else {
        let path = dir.join(format!("{id}.wisp"));
        inspect_wisp_file(&path)?;
        path
    };
    load_wisp(Cow::Owned(fs::read(file).ok()?))
}

fn wisp_layers(bytes: &[u8], count: usize, index: usize) -> (&[u8], &[u8]) {
    let start = WISP_HEADER + (index % count) * WISP_RECORD;
    bytes[start..start + WISP_RECORD].split_at(WISP_PLANE)
}

fn render_wisp(bytes: &[u8], count: usize, index: usize, gaze: (f32, f32), out: &mut Vec<u8>) {
    let (base, tex) = wisp_layers(bytes, count, index);
    out.clear();
    out.extend_from_slice(base);
    for (i, pixel) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let cover = tex[i * 4 + 3];
        if cover == 0 {
            continue;
        }
        let x = i % WISP_W;
        let y = i / WISP_W;
        let (rx, ry) = if x < 240 { (17.0, 9.0) } else { (7.0, 5.0) };
        let u = (x as f32 - gaze.0 * rx).clamp(0.0, (WISP_W - 1) as f32);
        let v = (y as f32 - gaze.1 * ry).clamp(0.0, (WISP_H - 1) as f32);
        let a = (u as usize).min(WISP_W - 2);
        let b = (v as usize).min(WISP_H - 2);
        let (fx, fy) = (u - a as f32, v - b as f32);
        let k = cover as f32 / 255.0;
        for c in 0..3 {
            let j = (b * WISP_W + a) * 4 + c;
            let row = |p: usize| tex[p] as f32 * (1.0 - fx) + tex[p + 4] as f32 * fx;
            let rgb = row(j) * (1.0 - fy) + row(j + WISP_W * 4) * fy;
            let mix = (1.0 - k) * pixel[c] as f32 + k * rgb;
            pixel[c] = (mix.round() as u8).min(pixel[3]);
        }
    }
}

struct BitmapCache {
    owner: usize,
    generation: u64,
    frame: usize,
    q_look: (i16, i16),
    is_wisp: bool,
    bitmap: ID2D1Bitmap1,
    pixels: Vec<u8>,
}

thread_local! {
    static CACHE: RefCell<Option<BitmapCache>> = const { RefCell::new(None) };
}

pub(crate) fn clear_for(owner: usize) {
    CACHE.with_borrow_mut(|slot| {
        if slot.as_ref().is_some_and(|c| c.owner == owner) {
            *slot = None;
        }
    });
}

fn quantize_look(look: (f32, f32)) -> (i16, i16) {
    (
        (look.0.clamp(-1.0, 1.0) * 120.0).round() as i16,
        (look.1.clamp(-1.0, 1.0) * 120.0).round() as i16,
    )
}

fn resolve_bitmap(
    ctx: &ID2D1DeviceContext,
    frame: usize,
    look: (f32, f32),
) -> Option<(ID2D1Bitmap1, bool)> {
    let owner = ctx.as_raw() as usize;
    let q_look = quantize_look(look);
    let guard = ACTIVE.read().unwrap_or_else(|e| e.into_inner());
    let generation = guard.generation;
    let pack = guard.pack.as_ref()?;
    match pack {
        LoadedPack::Wisp { bytes, count } => {
            let frame = frame % *count;
            CACHE.with_borrow_mut(|slot| {
                if let Some(cache) = slot
                    .as_mut()
                    .filter(|c| c.owner == owner && c.generation == generation && c.is_wisp)
                {
                    if cache.frame != frame || cache.q_look != q_look {
                        render_wisp(bytes, *count, frame, look, &mut cache.pixels);
                        unsafe {
                            cache
                                .bitmap
                                .CopyFromMemory(
                                    None,
                                    cache.pixels.as_ptr().cast(),
                                    (WISP_W * 4) as u32,
                                )
                                .ok()?;
                        }
                        cache.frame = frame;
                        cache.q_look = q_look;
                    }
                    return Some((cache.bitmap.clone(), true));
                }
                let mut pixels = Vec::with_capacity(WISP_PLANE);
                render_wisp(bytes, *count, frame, look, &mut pixels);
                let bitmap =
                    crate::brand::bitmap_from_pbgra(ctx, WISP_W as u32, WISP_H as u32, &pixels)?;
                *slot = Some(BitmapCache {
                    owner,
                    generation,
                    frame,
                    q_look,
                    is_wisp: true,
                    bitmap: bitmap.clone(),
                    pixels,
                });
                Some((bitmap, true))
            })
        }
        LoadedPack::Images { paths } => {
            if paths.is_empty() {
                return None;
            }
            let frame = frame % paths.len();
            CACHE.with_borrow_mut(|slot| {
                if let Some(cache) = slot.as_ref().filter(|c| {
                    c.owner == owner && c.generation == generation && !c.is_wisp && c.frame == frame
                }) {
                    return Some((cache.bitmap.clone(), false));
                }
                let raw = fs::read(&paths[frame]).ok()?;
                let (bitmap, _) = crate::home_images::with_wic(|factory| {
                    crate::brand::load_image(ctx, factory, &raw, 1024)
                })?;
                *slot = Some(BitmapCache {
                    owner,
                    generation,
                    frame,
                    q_look: (0, 0),
                    is_wisp: false,
                    bitmap: bitmap.clone(),
                    pixels: Vec::new(),
                });
                Some((bitmap, false))
            })
        }
    }
}

fn to_d2d_rect(r: RectF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.x + r.w,
        bottom: r.y + r.h,
    }
}

fn compute_rects(
    fit: PetFitMode,
    bounds: RectF,
    bmp_size: D2D_SIZE_F,
    press: f32,
    look: (f32, f32),
    is_wisp: bool,
    full_bleed: bool,
) -> (RectF, RectF, Option<RectF>) {
    let bw = bmp_size.width.max(1.0);
    let bh = bmp_size.height.max(1.0);
    let bleed = if full_bleed { 1.0 } else { 0.0 };
    let squash_y = (bounds.h * 0.065).min(6.0) * press;
    let squash_x = (bounds.w * 0.025).min(4.0) * press;

    match fit {
        PetFitMode::Stretch => {
            let clip = RectF {
                x: bounds.x - bleed,
                y: bounds.y - bleed,
                w: bounds.w + bleed * 2.0,
                h: bounds.h + bleed * 2.0,
            };
            let (px, py, over_x, over_y) = if is_wisp {
                (0.0, 0.0, 0.0, 0.0)
            } else {
                let ox = (bounds.w * 0.03).clamp(2.0, 6.0);
                let oy = (bounds.h * 0.05).clamp(1.5, 4.0);
                (look.0 * ox * 0.7, look.1 * oy * 0.7, ox, oy)
            };
            let dest = RectF {
                x: clip.x - squash_x - over_x + px,
                y: clip.y + squash_y - over_y + py,
                w: clip.w + squash_x * 2.0 + over_x * 2.0,
                h: (clip.h - squash_y * 2.0).max(4.0) + over_y * 2.0,
            };
            (clip, dest, None)
        }
        PetFitMode::Cover => {
            let clip = RectF {
                x: bounds.x - bleed,
                y: bounds.y - bleed,
                w: bounds.w + bleed * 2.0,
                h: bounds.h + bleed * 2.0,
            };
            let target_ratio = clip.w / clip.h.max(1.0);
            let src_ratio = bw / bh;
            let (sw, sh) = if src_ratio > target_ratio {
                (bh * target_ratio, bh)
            } else {
                (bw, bw / target_ratio)
            };
            let max_dx = ((bw - sw) * 0.5).max(0.0);
            let max_dy = ((bh - sh) * 0.5).max(0.0);
            let (dx, dy) = if is_wisp {
                (0.0, 0.0)
            } else {
                (look.0 * max_dx * 0.35, look.1 * max_dy * 0.35)
            };
            let src = RectF {
                x: ((bw - sw) * 0.5 - dx).clamp(0.0, bw - sw),
                y: ((bh - sh) * 0.5 - dy).clamp(0.0, bh - sh),
                w: sw,
                h: sh,
            };
            let dest = RectF {
                x: clip.x - squash_x,
                y: clip.y + squash_y,
                w: clip.w + squash_x * 2.0,
                h: (clip.h - squash_y * 2.0).max(4.0),
            };
            (clip, dest, Some(src))
        }
        PetFitMode::Contain => {
            let scale = (bounds.w / bw).min(bounds.h / bh);
            let w = (bw * scale).max(1.0);
            let h = (bh * scale).max(1.0);
            let box_r = RectF {
                x: bounds.x + (bounds.w - w) * 0.5,
                y: bounds.y + (bounds.h - h) * 0.5,
                w,
                h,
            };
            let dest = RectF {
                x: box_r.x - squash_x * 0.5,
                y: box_r.y + squash_y * 0.5,
                w: box_r.w + squash_x,
                h: (box_r.h - squash_y).max(4.0),
            };
            (dest, dest, None)
        }
    }
}

fn feather_stops(edge_frac: f32) -> [D2D1_GRADIENT_STOP; 8] {
    let f = edge_frac.clamp(0.02, 0.45);
    let stop = |position: f32, a: f32| D2D1_GRADIENT_STOP {
        position,
        color: D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a,
        },
    };
    [
        stop(0.0, 0.0),
        stop(f * 0.28, 0.16),
        stop(f * 0.64, 0.66),
        stop(f, 1.0),
        stop(1.0 - f, 1.0),
        stop(1.0 - f * 0.64, 0.66),
        stop(1.0 - f * 0.28, 0.16),
        stop(1.0, 0.0),
    ]
}

fn make_feather_brush(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    start: D2D_POINT_2F,
    end: D2D_POINT_2F,
    edge_frac: f32,
) -> Option<ID2D1Brush> {
    let stops = feather_stops(edge_frac);
    let linear = unsafe { make_linear_gradient(formats, ctx, &stops, start, end)? };
    linear.cast().ok()
}

pub(crate) fn paint(
    ctx: &ID2D1DeviceContext,
    formats: &TextFormats,
    bounds: RectF,
    corner_radius: f32,
    face: PetFace,
    alpha: f32,
) -> bool {
    let Some(frame) = face.pack_frame else {
        return false;
    };
    if bounds.w <= 1.0 || bounds.h <= 1.0 || alpha <= 0.0 {
        return true;
    }
    let Some((image, is_wisp)) = resolve_bitmap(ctx, frame, face.look) else {
        return false;
    };
    let bmp_size = unsafe { image.GetSize() };
    let full_bleed = corner_radius <= 0.0;
    let (clip_rect, dest_rect, src_rect) = compute_rects(
        face.fit,
        bounds,
        bmp_size,
        face.press.clamp(0.0, 1.0),
        face.look,
        is_wisp,
        full_bleed,
    );
    let clip_d2d = to_d2d_rect(clip_rect);
    let dest_d2d = to_d2d_rect(dest_rect);
    let src_d2d = src_rect.map(to_d2d_rect);
    let opacity = alpha.clamp(0.0, 1.0);

    // Frameless edge feathering: melts the portrait smoothly into the clean frosted-glass
    // island without any hard rectangular edges, borders, or colored halos.
    let feather_x = !full_bleed || face.fit == PetFitMode::Contain;
    let feather_y = !full_bleed;

    unsafe {
        if feather_x && feather_y {
            let fx = (24.0 / clip_rect.w.max(1.0)).clamp(0.08, 0.20);
            let fy = (20.0 / clip_rect.h.max(1.0)).clamp(0.10, 0.22);
            if let (Some(h_brush), Some(v_brush)) = (
                make_feather_brush(
                    ctx,
                    formats,
                    D2D_POINT_2F {
                        x: clip_rect.x,
                        y: clip_rect.y,
                    },
                    D2D_POINT_2F {
                        x: clip_rect.x + clip_rect.w,
                        y: clip_rect.y,
                    },
                    fx,
                ),
                make_feather_brush(
                    ctx,
                    formats,
                    D2D_POINT_2F {
                        x: clip_rect.x,
                        y: clip_rect.y,
                    },
                    D2D_POINT_2F {
                        x: clip_rect.x,
                        y: clip_rect.y + clip_rect.h,
                    },
                    fy,
                ),
            ) {
                let mut h_params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: clip_d2d,
                    geometricMask: ManuallyDrop::new(None),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    opacityBrush: ManuallyDrop::new(Some(h_brush)),
                    ..Default::default()
                };
                let mut v_params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: clip_d2d,
                    geometricMask: ManuallyDrop::new(None),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    opacityBrush: ManuallyDrop::new(Some(v_brush)),
                    ..Default::default()
                };
                ctx.PushLayer(&h_params, None);
                ctx.PushLayer(&v_params, None);
                ctx.DrawBitmap(
                    &image,
                    Some(&dest_d2d),
                    opacity,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    src_d2d.as_ref().map(|r| r as *const D2D_RECT_F),
                    None,
                );
                ctx.PopLayer();
                ctx.PopLayer();
                ManuallyDrop::drop(&mut v_params.opacityBrush);
                ManuallyDrop::drop(&mut h_params.opacityBrush);
                return true;
            }
        } else if feather_x {
            let fx = (14.0 / clip_rect.w.max(1.0)).clamp(0.08, 0.22);
            if let Some(h_brush) = make_feather_brush(
                ctx,
                formats,
                D2D_POINT_2F {
                    x: clip_rect.x,
                    y: clip_rect.y,
                },
                D2D_POINT_2F {
                    x: clip_rect.x + clip_rect.w,
                    y: clip_rect.y,
                },
                fx,
            ) {
                let mut h_params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: clip_d2d,
                    geometricMask: ManuallyDrop::new(None),
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: 1.0,
                    opacityBrush: ManuallyDrop::new(Some(h_brush)),
                    ..Default::default()
                };
                ctx.PushLayer(&h_params, None);
                ctx.DrawBitmap(
                    &image,
                    Some(&dest_d2d),
                    opacity,
                    D2D1_INTERPOLATION_MODE_LINEAR,
                    src_d2d.as_ref().map(|r| r as *const D2D_RECT_F),
                    None,
                );
                ctx.PopLayer();
                ManuallyDrop::drop(&mut h_params.opacityBrush);
                return true;
            }
        }
        ctx.PushAxisAlignedClip(&clip_d2d, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        ctx.DrawBitmap(
            &image,
            Some(&dest_d2d),
            opacity,
            D2D1_INTERPOLATION_MODE_LINEAR,
            src_d2d.as_ref().map(|r| r as *const D2D_RECT_F),
            None,
        );
        ctx.PopAxisAlignedClip();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_gaze_is_available_without_local_data_and_tracks_the_cursor() {
        let packs = list_packs();
        assert_eq!(packs[0].id, BUILTIN_GAZE_ID);
        assert_eq!(packs[0].frame_count, 10);
        assert!(!is_safe_pack_id(BUILTIN_GAZE_ID));
        let missing = std::env::temp_dir().join(format!("wisland_no_packs_{}", std::process::id()));
        assert_eq!(load_active_pack_from(&missing, BUILTIN_GAZE_ID).0, 10);
        let (mut left, mut right) = (Vec::new(), Vec::new());
        for frame in 0..10 {
            render_wisp(BUILTIN_GAZE, 10, frame, (-1.0, 0.0), &mut left);
            render_wisp(BUILTIN_GAZE, 10, frame, (1.0, 0.0), &mut right);
            assert_eq!(left.len(), WISP_PLANE);
            assert!(left != right, "frame {frame} has no gaze response");
        }
    }

    #[test]
    fn natural_sorting_orders_numbered_images_intuitively() {
        let mut names = ["10.png", "2.png", "1.png", "face_12.png", "face_3.png"];
        names.sort_by_key(|n| natural_key(n));
        assert_eq!(
            names,
            ["1.png", "2.png", "10.png", "face_3.png", "face_12.png"]
        );
    }

    #[test]
    fn list_and_load_image_folder_and_reject_unsafe_ids() {
        let dir =
            std::env::temp_dir().join(format!("wisland_pet_pack_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let pack_dir = dir.join("cute_cats");
        fs::create_dir_all(&pack_dir).unwrap();
        fs::write(pack_dir.join("2.png"), b"fake").unwrap();
        fs::write(pack_dir.join("1.png"), b"fake").unwrap();
        fs::write(pack_dir.join("readme.txt"), b"ignored").unwrap();

        let packs = list_packs_in(&dir);
        assert_eq!(packs.len(), 1);
        assert_eq!(packs[0].id, "cute_cats");
        assert_eq!(packs[0].frame_count, 2);
        assert_eq!(packs[0].kind, PetPackKind::Images);

        let (count, _) = load_active_pack_from(&dir, "cute_cats");
        assert_eq!(count, 2);
        let (classic_count, _) = load_active_pack_from(&dir, "classic");
        assert_eq!(classic_count, 0);
        let (unsafe_count, _) = load_active_pack_from(&dir, "../escape");
        assert_eq!(unsafe_count, 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stretch_fills_full_compact_capsule_bounds() {
        let bounds = RectF {
            x: 10.0,
            y: 0.0,
            w: 150.0,
            h: 34.0,
        };
        let (clip, dest, src) = compute_rects(
            PetFitMode::Stretch,
            bounds,
            D2D_SIZE_F {
                width: 384.0,
                height: 210.0,
            },
            0.0,
            (0.0, 0.0),
            true,
            true,
        );
        assert!(src.is_none());
        assert_eq!(clip.w, 152.0);
        assert_eq!(dest.w, 152.0);
        assert_eq!(dest.h, 36.0);
    }
}
