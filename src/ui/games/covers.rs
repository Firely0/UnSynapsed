//! Store a bounded thumbnail, never an absolute path to the user's picture.
//! Decode only local images chosen in the game editor or saved thumbnails.
use super::*;
use anyhow::{Result, ensure};
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::mpsc,
};

type Digest = [u8; 32];
const MAX_INPUT: u64 = 16 * 1024 * 1024;
const W: u32 = 480;
const H: u32 = 272;
fn digest(bytes: &[u8]) -> Digest {
    let hash = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut d = [0; 32];
    d.copy_from_slice(hash.as_ref());
    d
}
fn path(dir: &Path, id: Digest) -> PathBuf {
    let key: String = id.into_iter().map(|b| format!("{b:02x}")).collect();
    dir.join("game-covers").join(format!("{key}.png"))
}
fn read(p: &Path, max: u64) -> Result<Vec<u8>> {
    ensure!(
        crate::ui::file_browser::local(p) && p.is_file(),
        "Choose a local PNG or JPEG."
    );
    let mut bytes = Vec::new();
    fs::File::open(p)?.take(max + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= max,
        "Choose a smaller image (up to 16 MB)."
    );
    Ok(bytes)
}
fn decode(bytes: &[u8]) -> Result<image::DynamicImage> {
    use image::ImageFormat;
    let format = image::guess_format(bytes)?;
    ensure!(
        matches!(format, ImageFormat::Jpeg | ImageFormat::Png),
        "Choose a PNG or JPEG."
    );
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode()?)
}
fn thumbnail(p: &Path) -> Result<Vec<u8>> {
    let input = decode(&read(p, MAX_INPUT)?)?;
    ensure!(input.width() > 0 && input.height() > 0, "Empty image");
    // Crop before resizing to avoid allocating an enormous intermediate
    // surface on extreme aspect ratios.
    let (w, h) = (input.width(), input.height());
    let (cw, ch) = ((h * W / H).clamp(1, w), (w * H / W).clamp(1, h));
    let thumb = input
        .crop_imm((w - cw) / 2, (h - ch) / 2, cw, ch)
        .resize_exact(W, H, image::imageops::FilterType::Triangle)
        .into_rgba8();
    let mut data = Cursor::new(Vec::new());
    thumb.write_to(&mut data, image::ImageFormat::Png)?;
    Ok(data.into_inner())
}
fn store(dir: &Path, bytes: &[u8]) -> Result<Digest> {
    let id = digest(bytes);
    let destination = path(dir, id);
    let folder = dir.join("game-covers");
    fs::create_dir_all(&folder)?;
    let mut f = tempfile::NamedTempFile::new_in(folder)?;
    f.write_all(bytes)?;
    f.as_file().sync_all()?;
    if let Err(e) = f.persist_noclobber(&destination) {
        ensure!(
            e.error.kind() == std::io::ErrorKind::AlreadyExists
                && read(&destination, 1024 * 1024)? == bytes,
            "Could not save game cover. {}",
            e.error
        );
    }
    Ok(id)
}
fn texture(ctx: &Context, data: &[u8]) -> Result<TextureHandle> {
    let image = decode(data)?;
    ensure!(
        image.width() == W && image.height() == H,
        "Invalid game cover."
    );
    Ok(ctx.load_texture(
        "game cover",
        ColorImage::from_rgba_unmultiplied([W as usize, H as usize], image.to_rgba8().as_raw()),
        TextureOptions::LINEAR,
    ))
}
fn load(ctx: &Context, id: Digest) -> Result<TextureHandle> {
    let data = read(&path(&crate::storage::directory()?, id), 1024 * 1024)?;
    ensure!(digest(&data) == id, "Cover data changed.");
    texture(ctx, &data)
}
#[derive(Default)]
pub(super) struct Cache(BTreeMap<Digest, Option<TextureHandle>>);
impl Cache {
    pub(super) fn get(&mut self, ctx: &Context, id: Digest) -> Option<TextureId> {
        if self.0.len() >= 64 && !self.0.contains_key(&id) {
            self.0.clear();
        }
        self.0
            .entry(id)
            .or_insert_with(|| load(ctx, id).ok())
            .as_ref()
            .map(TextureHandle::id)
    }
}
/// Only visible discovered tiles request images, through one bounded worker
/// at a time. Store cache files remain read-only and no network is involved.
type PreviewKey = (PathBuf, bool);
type PreviewResult = (PreviewKey, Option<ColorImage>);

#[derive(Default)]
pub(super) struct DiscoveryCache {
    pending: Option<mpsc::Receiver<PreviewResult>>,
    textures: BTreeMap<PreviewKey, (u64, Option<TextureHandle>)>,
    clock: u64,
}

// Extract the icon resource without launching the executable. Render against
// two backgrounds to recover transparency for both legacy and alpha icons.
#[cfg(windows)]
fn executable_icon(path: &Path) -> Result<ColorImage> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Graphics::Gdi::*,
        UI::{
            Shell::ExtractIconExW,
            WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx},
        },
    };
    ensure!(
        crate::ui::file_browser::local(path) && path.is_file(),
        "Invalid icon path"
    );
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    const SIDE: usize = 96;
    // SAFETY: all handles are checked and released; the DIB buffer is used
    // only while its bitmap is alive. No executable code is loaded or run.
    unsafe {
        let mut icon = std::ptr::null_mut();
        if ExtractIconExW(name.as_ptr(), 0, &mut icon, std::ptr::null_mut(), 1) == 0
            || icon.is_null()
        {
            anyhow::bail!("No executable icon");
        }
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            DestroyIcon(icon);
            anyhow::bail!("Could not create icon surface");
        }
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = SIDE as i32;
        info.bmiHeader.biHeight = -(SIDE as i32);
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(
            dc,
            &info,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        if bitmap.is_null() || bits.is_null() {
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            DeleteDC(dc);
            DestroyIcon(icon);
            anyhow::bail!("Could not create icon bitmap");
        }
        let old = SelectObject(dc, bitmap);
        let result = if old.is_null() || old as isize == -1 {
            Err(anyhow::anyhow!("Could not select icon bitmap"))
        } else {
            let pixels = std::slice::from_raw_parts_mut(bits.cast::<u8>(), SIDE * SIDE * 4);
            let mut render = |background: u8| -> Result<Vec<u8>> {
                GdiFlush();
                pixels.fill(background);
                ensure!(
                    DrawIconEx(
                        dc,
                        0,
                        0,
                        icon,
                        SIDE as i32,
                        SIDE as i32,
                        0,
                        std::ptr::null_mut(),
                        DI_NORMAL
                    ) != 0,
                    "Could not draw icon"
                );
                GdiFlush();
                Ok(pixels.to_vec())
            };
            let result = (|| {
                let black = render(0)?;
                let white = render(255)?;
                Ok(ColorImage::from_rgba_unmultiplied(
                    [SIDE, SIDE],
                    &icon_rgba(&black, &white),
                ))
            })();
            SelectObject(dc, old);
            result
        };
        DeleteObject(bitmap);
        DeleteDC(dc);
        DestroyIcon(icon);
        result
    }
}

#[cfg(any(windows, test))]
fn icon_rgba(black: &[u8], white: &[u8]) -> Vec<u8> {
    let mut rgba = Vec::with_capacity(black.len());
    for (b, w) in black.chunks_exact(4).zip(white.chunks_exact(4)) {
        let difference = (0..3)
            .map(|i| u32::from(w[i].saturating_sub(b[i])))
            .sum::<u32>()
            / 3;
        let alpha = 255 - difference;
        for i in [2, 1, 0] {
            rgba.push(
                (u32::from(b[i]) * 255)
                    .checked_div(alpha)
                    .unwrap_or(0)
                    .min(255) as u8,
            );
        }
        rgba.push(alpha as u8);
    }
    rgba
}

// Modern ICNS files contain PNG resources. Select a bounded PNG payload
// without loading a bundle or relying on system image services.
#[cfg(any(test, target_os = "macos"))]
fn icns_png(bytes: &[u8]) -> Option<&[u8]> {
    if !bytes.starts_with(b"icns") {
        return None;
    }
    let length = u32::from_be_bytes(bytes.get(4..8)?.try_into().ok()?) as usize;
    if length != bytes.len() {
        return None;
    }
    let mut offset = 8;
    let mut best = None;
    while offset < length {
        let header = bytes.get(offset..offset.checked_add(8)?)?;
        let size = u32::from_be_bytes(header[4..].try_into().ok()?) as usize;
        if size < 8 {
            return None;
        }
        let end = offset.checked_add(size)?;
        let payload = bytes.get(offset + 8..end)?;
        if payload.starts_with(b"\x89PNG\r\n\x1a\n")
            && best.is_none_or(|old: &[u8]| payload.len() > old.len())
        {
            best = Some(payload);
        }
        offset = end;
    }
    best
}

fn decode_icon(path: &Path) -> Result<image::DynamicImage> {
    let bytes = read(path, MAX_INPUT)?;
    #[cfg(target_os = "macos")]
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("icns"))
    {
        return decode(icns_png(&bytes).ok_or_else(|| anyhow::anyhow!("No PNG icon resource"))?);
    }
    decode(&bytes)
}

fn preview_image(path: &Path, icon: bool) -> Result<ColorImage> {
    #[cfg(windows)]
    if icon
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return executable_icon(path);
    }
    let image = if icon {
        decode_icon(path)?.resize_exact(96, 96, image::imageops::FilterType::Triangle)
    } else {
        decode(&thumbnail(path)?)?
    }
    .into_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    ))
}

impl DiscoveryCache {
    pub(super) fn get(&mut self, ctx: &Context, path: &Path, icon: bool) -> Option<TextureId> {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok((key, image)) => {
                    self.pending = None;
                    if self.textures.len() >= 128
                        && let Some(oldest) = self
                            .textures
                            .iter()
                            .min_by_key(|(_, (age, _))| *age)
                            .map(|(key, _)| key.clone())
                    {
                        self.textures.remove(&oldest);
                    }
                    let texture = image.map(|image| {
                        ctx.load_texture("discovered game", image, TextureOptions::LINEAR)
                    });
                    self.textures.insert(key, (self.clock, texture));
                }
                Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
        let key = (path.to_owned(), icon);
        self.clock = self.clock.wrapping_add(1);
        if let Some((age, texture)) = self.textures.get_mut(&key) {
            *age = self.clock;
            return texture.as_ref().map(TextureHandle::id);
        }
        if self.pending.is_none() && !unsynapsed_engine::TEST_SUPPORT {
            let (tx, rx) = mpsc::sync_channel(1);
            let wake = ctx.clone();
            let requested = key.clone();
            if std::thread::Builder::new()
                .name("game-preview".into())
                .spawn(move || {
                    let image = preview_image(&requested.0, requested.1).ok();
                    let _ = tx.send((requested, image));
                    wake.request_repaint();
                })
                .is_ok()
            {
                self.pending = Some(rx);
            } else {
                self.textures.insert(key, (self.clock, None));
            }
        }
        None
    }
}

#[derive(Default)]
pub(super) struct Draft {
    pending: Option<mpsc::Receiver<Result<Vec<u8>>>>,
    ready: Option<(Vec<u8>, TextureHandle)>,
}
impl Draft {
    pub(super) fn choose(&mut self, ctx: &Context, p: PathBuf) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.pending = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(thumbnail(&p));
            ctx.request_repaint();
        });
    }
    pub(super) fn choose_icon(&mut self, ctx: &Context, p: PathBuf) {
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        self.pending = Some(rx);
        std::thread::spawn(move || {
            let result = (|| -> Result<Vec<u8>> {
                let icon = preview_image(&p, true)?;
                let rgba: Vec<_> = icon
                    .pixels
                    .iter()
                    .flat_map(|c| c.to_srgba_unmultiplied())
                    .collect();
                let icon =
                    image::RgbaImage::from_raw(icon.size[0] as u32, icon.size[1] as u32, rgba)
                        .ok_or_else(|| anyhow::anyhow!("Invalid icon"))?;
                let icon =
                    image::imageops::resize(&icon, 144, 144, image::imageops::FilterType::Triangle);
                let mut background =
                    image::RgbaImage::from_pixel(W, H, image::Rgba([35, 35, 35, 255]));
                image::imageops::overlay(
                    &mut background,
                    &icon,
                    i64::from((W - 144) / 2),
                    i64::from((H - 144) / 2),
                );
                let mut data = Cursor::new(Vec::new());
                background.write_to(&mut data, image::ImageFormat::Png)?;
                Ok(data.into_inner())
            })();
            // An unavailable optional icon is not an invalid application.
            let _ = tx.send(result.or_else(|_| Ok(Vec::new())));
            wake.request_repaint();
        });
    }
    pub(super) fn poll(&mut self, ctx: &Context) -> Result<()> {
        if let Some(rx) = &self.pending {
            let bytes = match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return Ok(()),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Err(anyhow::anyhow!("Could not load the image"))
                }
                Ok(data) => data,
            };
            self.pending = None;
            let data = bytes?;
            if data.is_empty() {
                return Ok(());
            }
            let tex = texture(ctx, &data)?;
            self.ready = Some((data, tex));
        }
        Ok(())
    }
    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn preview(&self) -> Option<TextureId> {
        self.ready.as_ref().map(|t| t.1.id())
    }
    pub(super) fn save(&self, rule: &mut Game) -> Result<()> {
        ensure!(!self.pending(), "Wait for the cover to load.");
        if let Some((data, _)) = &self.ready {
            rule.cover = Some(store(&crate::storage::directory()?, data)?);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn icns_payload_is_bounded_and_rejects_invalid_sizes() {
        let mut bytes = b"icns\0\0\0\x18ic07\0\0\0\x10\x89PNG\r\n\x1a\n".to_vec();
        assert_eq!(icns_png(&bytes), Some(b"\x89PNG\r\n\x1a\n".as_slice()));
        bytes[15] = 7;
        assert!(icns_png(&bytes).is_none());
        bytes[15] = 32;
        assert!(icns_png(&bytes).is_none());
    }
    #[test]
    fn executable_icon_transparency_is_recovered() {
        assert_eq!(
            icon_rgba(
                &[0, 0, 0, 0, 10, 20, 30, 0],
                &[255, 255, 255, 0, 10, 20, 30, 0]
            ),
            vec![0, 0, 0, 0, 30, 20, 10, 255]
        );
    }

    #[test]
    fn discovery_previews_keep_bounded_dimensions_and_reject_corrupt_images() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let input = temp.path().join("art.png");
        image::RgbImage::new(517, 300).save(&input)?;
        assert_eq!(preview_image(&input, false)?.size, [W as usize, H as usize]);
        assert_eq!(preview_image(&input, true)?.size, [96, 96]);
        fs::write(&input, b"not an image")?;
        assert!(preview_image(&input, false).is_err());
        Ok(())
    }

    #[test]
    fn local_cover_is_bounded_reusable_and_does_not_replace_changed_files() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        let input = dir.join("art.png");
        image::RgbImage::new(517, 3).save(&input)?;
        let bytes = thumbnail(&input)?;
        let thumb = decode(&bytes)?;
        assert_eq!((thumb.width(), thumb.height()), (W, H));
        let id = store(dir, &bytes)?;
        assert_eq!(store(dir, &bytes)?, id);
        fs::write(path(dir, id), b"unrelated")?;
        assert!(store(dir, &bytes).is_err());
        assert_eq!(fs::read(path(dir, id))?, b"unrelated");
        Ok(())
    }
}
