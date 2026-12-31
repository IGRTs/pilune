//! The Start portrait is private to this machine. Neither settings nor exports store its path.
use std::{fs::File, io::{self, Read}, path::{Path, PathBuf}};
use pilune_core::{data::Pic, msg::{Emit, Event}, start::Picture, t};
use windows::{Win32::System::Registry::*, core::{HSTRING, w}};
use crate::{files, icons, worker::{self, Worker}};

const CACHE: &str = "start-picture";
const SIDE: u32 = 96;
const LIMIT: u64 = 25 * 1024 * 1024;

fn read(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > limit { return None; }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

fn dimensions(w: u32, h: u32) -> Option<(u32, u32, u32)> {
    if w == 0 || h == 0 || w.max(h) > 16_384 || u64::from(w) * u64::from(h) > 100_000_000 {
        return None;
    }
    let short = w.min(h);
    let side = short.min(SIDE);
    Some((w * side / short, h * side / short, side))
}

pub(crate) fn decode(bytes: &[u8]) -> Option<Pic> {
    use windows::Graphics::Imaging::*;
    let _com = icons::ComGuard::init();
    let decoder = crate::snap::image::decoder(bytes).ok()?;
    if decoder.FrameCount().ok()? != 1 { return None; }
    let (w, h, side) = dimensions(decoder.PixelWidth().ok()?, decoder.PixelHeight().ok()?)?;
    let transform = BitmapTransform::new().ok()?;
    transform.SetScaledWidth(w).ok()?;
    transform.SetScaledHeight(h).ok()?;
    transform.SetInterpolationMode(BitmapInterpolationMode::Fant).ok()?;
    // WIC applies bounds after scaling and EXIF orientation. Only request the
    // central square, never a full-resolution BGRA buffer for the original.
    let swapped = decoder.OrientedPixelWidth().ok()? != decoder.PixelWidth().ok()?;
    let (width, height) = if swapped { (h, w) } else { (w, h) };
    transform.SetBounds(BitmapBounds {
        X: (width - side) / 2, Y: (height - side) / 2, Width: side, Height: side,
    }).ok()?;
    let px = decoder.GetPixelDataTransformedAsync(
        BitmapPixelFormat::Bgra8, BitmapAlphaMode::Premultiplied, &transform,
        ExifOrientationMode::RespectExifOrientation, ColorManagementMode::ColorManageToSRgb,
    ).ok()?.join().ok()?.DetachPixelData().ok()?;
    if px.len() != (side * side * 4) as usize || !px.as_chunks::<4>().0.iter().any(|p| p[3] != 0) {
        return None;
    }
    Some(Pic(std::sync::Arc::new(pilune_core::data::Bitmap { w: side, h: side, px: px.to_vec() })))
}

fn portrait(path: &Path) -> Option<Pic> {
    decode(&read(path, LIMIT)?)
}

fn account() -> Option<Pic> {
    let sid = crate::hooks::pipe::user().ok()?;
    let key = HSTRING::from(format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\AccountPicture\Users\{sid}"));
    for value in [w!("Image96"), w!("Image192"), w!("Image64"), w!("Image48")] {
        let mut buf = [0u16; 1024];
        let mut bytes = size_of_val(&buf) as u32;
        // SAFETY: Read only a bounded string for the current account into our own buffer.
        let result = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, &key, value, RRF_RT_REG_SZ, None,
                Some(buf.as_mut_ptr().cast()), Some(&mut bytes))
        };
        if result.is_err() { continue; }
        let path = PathBuf::from(String::from_utf16(&buf[..buf.iter().position(|&c| c == 0)?]).ok()?);
        if crate::sort::scan::drive_watchable(&path).is_ok() && let Some(pic) = portrait(&path) {
            return Some(pic);
        }
    }
    None
}

pub fn load(local: &Path) -> Event {
    if let Some(bytes) = read(&local.join(CACHE), 128 * 1024) {
        if bytes == b"initials" { return Event::StartPicture(Picture::Initials, None); }
        if bytes != b"windows" && let Some(photo) = icons::decode_wic_bytes(&bytes, SIDE) {
            return Event::StartPicture(Picture::Custom, Some(photo));
        }
    }
    Event::StartPicture(Picture::Windows, account())
}

fn save(local: &Path, source: Picture, path: Option<&Path>) -> io::Result<Event> {
    let (bytes, pic) = match source {
        Picture::Custom => {
            let photo = path.and_then(portrait).ok_or(io::ErrorKind::InvalidData)?;
            (icons::encode_png_wic(&photo.0)?, Some(photo))
        }
        Picture::Initials => (b"initials".to_vec(), None),
        Picture::Windows => (b"windows".to_vec(), account()),
    };
    files::write_atomic(&local.join(CACHE), &bytes)?;
    Ok(Event::StartPicture(source, pic))
}

pub fn change(worker: &Worker, local: &Path, source: Picture, emit: Emit) {
    let local = local.to_owned();
    let worker = worker.clone();
    let apply = move |path: Option<PathBuf>| worker.slow(move || {
        emit(save(&local, source, path.as_deref()).unwrap_or_else(|_| Event::Say(
            t!("Không thể tải hoặc lưu ảnh đại diện", "Could not load or save the profile picture").into()
        )));
    });
    if source == Picture::Custom {
        worker::aside(move || {
            if let Some(path) = crate::walls::pick_file(t!(w!("Chọn ảnh"), w!("Choose picture"))) {
                apply(Some(path));
            }
        });
    } else {
        apply(None);
    }
}

#[test]
fn start_picture_is_bounded_and_does_not_need_the_original() {
    use pilune_core::data::Bitmap;
    use std::fs;
    let dir = std::env::temp_dir().join(format!("pilune-face-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("portrait.png");
    let picture = |w, h| icons::encode_png_wic(&Bitmap { w, h, px: vec![255; (w * h * 4) as usize] }).unwrap();
    fs::write(&file, picture(300, 120)).unwrap();
    save(&dir, Picture::Custom, Some(&file)).unwrap();
    fs::remove_file(&file).unwrap();
    let Event::StartPicture(Picture::Custom, Some(pic)) = load(&dir) else { panic!() };
    assert_eq!((pic.0.w, pic.0.h), (SIDE, SIDE));
    fs::write(&file, b"broken").unwrap();
    assert!(save(&dir, Picture::Custom, Some(&file)).is_err());
    assert!(matches!(load(&dir), Event::StartPicture(Picture::Custom, Some(_))));
    fs::write(&file, picture(9000, 120)).unwrap();
    let photo = portrait(&file).unwrap();
    assert_eq!((photo.0.w, photo.0.h), (SIDE, SIDE));
    assert!(dimensions(9000, 6000).is_some());
    assert!(dimensions(12000, 10000).is_none());
    assert!(dimensions(u32::MAX, 1).is_none());
    assert!(dimensions(0, 20).is_none());
    File::create(&file).unwrap().set_len(LIMIT + 1).unwrap();
    assert!(read(&file, LIMIT).is_none());
    save(&dir, Picture::Initials, None).unwrap();
    assert!(matches!(load(&dir), Event::StartPicture(Picture::Initials, None)));
    fs::remove_file(file).unwrap();
    fs::remove_file(dir.join(CACHE)).unwrap();
    fs::remove_dir(dir).unwrap();
}
