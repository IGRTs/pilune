use super::*;
use pilune_core::color::{LIGHT_INK, WHITE};
use pilune_core::data::{GlassBlock, Pic};
use pilune_core::look::{Brightness, blend_over, contrast_ratio};
use pilune_ui::paint::material_sample;
use std::sync::Arc;

const MATERIALS: [Material; 3] = [Material::Mica, Material::MicaDark, Material::Acrylic];

fn wallpaper(left: Color, right: Color) -> Pic {
    let mut px = Vec::new();
    for y in 0..180 {
        for x in 0..320 {
            let k = ((x as f32 - 80.) / 160. + (y as f32 / 40.).sin() * 0.22).clamp(0., 1.);
            let c = pilune_core::color::mix_color(left, right, k);
            px.extend([c.b, c.g, c.r, 255]);
        }
    }
    Pic(Arc::new(Bitmap { w: 320, h: 180, px }))
}

fn scene(ink: &Ink, wall: &Pic, mode: Brightness, mat: Material) -> App {
    let mut app = make_rich_sample(ink);
    let mut theme = pilune_core::color::theme(&wall.0, None);
    theme.thumb = Some(wall.clone());
    app.themes[0] = theme;
    app.on(1, Msg::Do(0, Action::Settings(Do::SetBrightness(mode))));
    app.on(2, Msg::Do(0, Action::Settings(Do::SetMaterial(mat))));
    app.open = Some(Open { monitor: 0, place: Place::Start, held: true });
    app
}

#[test]
fn material_mica_samples_follow_the_monitor() {
    let ink = Ink::new().unwrap();
    let wall = wallpaper(BLACK, WHITE);
    let sample = |mat, x| {
        let pic = material_sample(&wall, mat, false, 100);
        let node: Node<Action> = pilune_ui::node::space().size(64., 64.)
            .fill(Fill::Mica(pic, [x, 0., 1920., 1080.]));
        paint(&ink, &node, &layout(&ink, &node, 64., 64.), 1.).px[32 * 64 * 4 + 32 * 4]
    };
    let left = sample(Material::Mica, 0.);
    let right = sample(Material::Mica, -1856.);
    assert!(right > left + 15);
    assert!(sample(Material::MicaDark, -1856.) < right);
}

#[test]
fn material_contrast_cache_and_fallback() {
    let ink = Ink::new().unwrap();
    for mode in [Brightness::Dark, Brightness::Light] {
        let fg = if mode == Brightness::Light { LIGHT_INK } else { WHITE };
        for bg in [BLACK, WHITE] {
            let wall = wallpaper(bg, bg);
            for mat in MATERIALS {
                let mut app = scene(&ink, &wall, mode, mat);
                let cx = Cx::new(&app, 0, &ink);
                let frame = frames::pill(&cx, 1920.).remove(0);
                let check = |c| assert!(contrast_ratio(fg, c) >= 4.5, "{mode:?} {mat:?} {c:?}");
                match frame.fill {
                    Fill::Mica(pic, bounds) => {
                        assert_eq!(bounds[0], -frame.rect.x);
                        assert_eq!(pic, material_sample(&wall, mat, mode == Brightness::Light, 100));
                        assert!(pic.0.px.len() <= 64 * 64 * 4);
                        for &[b, g, r, a] in pic.0.px.as_chunks::<4>().0 {
                            assert_eq!(a, 255);
                            check(Color { r, g, b, a: 1. });
                        }
                    }
                    Fill::Glass(tint) if mat == Material::Acrylic => match *tint {
                        Fill::Color(c) => check(blend_over(c, bg)),
                        Fill::Down(v) | Fill::Fade(v) => for (_, c) in v { check(blend_over(c, bg)); },
                        _ => panic!(),
                    },
                    _ => panic!("{mat:?}"),
                }
                for block in [GlassBlock::Transparency, GlassBlock::Saver, GlassBlock::Remote] {
                    app.set_glass_block(Some(block));
                    assert_eq!(app.material(), mat);
                    assert_eq!(app.themes[0].surface.material, Material::Solid);
                    assert!(!app.glass());
                }
                app.set_glass_block(None);
                assert_eq!(app.themes[0].surface.material, mat);
            }
        }
    }
}

fn surfaces(ink: &Ink, app: &App) -> Vec<Frame<Action>> {
    let cx = Cx::new(app, 0, ink);
    let mut all = frames::bar(&cx, 1920.).0;
    all.extend(frames::pill(&cx, 1920.));
    all.extend(frames::pop(&cx, &Place::Card(Card::Control(ControlPage::Main)), 1920.,
        RectF { x: 1700., y: 10., w: 120., h: 34. }));
    all
}

#[test]
fn material_gallery() {
    use pilune_ui::node::{space, stack};
    if std::env::var_os("PILUNE_MATERIALS").is_none() { return; }
    let ink = Ink::new().unwrap();
    for (name, left, right) in [("snow", 0xffffff, 0xaccff9), ("night", 0x000000, 0x392561), ("sunset", 0x1467ec, 0xff864e)] {
        let wall = wallpaper(Color::rgb(left), Color::rgb(right));
        for mode in [Brightness::Dark, Brightness::Light] {
            for mat in MATERIALS {
                let app = scene(&ink, &wall, mode, mat);
                let base: Node<Action> = space().size(1920., 1080.).fill(Fill::Pic(wall.clone()));
                let mut sheet = paint(&ink, &base, &layout(&ink, &base, 1920., 1080.), 1.);
                for frame in surfaces(&ink, &app) {
                    let r = frame.rect;
                    let mut layers = vec![];
                    if matches!(frame.fill, Fill::Glass(_)) {
                        let sample = material_sample(&wall, mat, mode == Brightness::Light, 100);
                        layers.push(space().size(r.w, r.h).fill(Fill::Mica(sample, [-r.x, -r.y, 1920., 1080.])));
                    }
                    layers.push(space().size(r.w, r.h).fill(frame.fill));
                    layers.push(frame.content);
                    let n = stack(layers).size(r.w, r.h).radius(frame.radius[2]);
                    let bmp = paint(&ink, &n, &layout(&ink, &n, r.w, r.h), 1.);
                    blit_over(&mut sheet, &bmp, r.x.round() as i32, r.y.round() as i32);
                }
                save_out(&format!("{mat:?}-{mode:?}-{name}"), &sheet);
            }
        }
    }
}

#[test]
fn material_hidden_desktop_probe() {
    if std::env::var_os("PILUNE_MATERIALS").is_none() { return; }
    use pilune_ui::{Ui, Win};
    use windows::Win32::Graphics::{Dwm::DwmFlush, Dxgi::*};
    use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, SetThreadDesktop};
    use windows::core::{Interface, w};
    // SAFETY: Only this test thread uses the private desktop. Never switch the input desktop.
    unsafe {
        let desk = CreateDesktopW(w!("PiluneMaterials"), None, None, Default::default(), 0x1ff, None).unwrap();
        SetThreadDesktop(desk).unwrap();
    }
    let ui = Ui::new().unwrap();
    ui.reduced_motion(true);
    let win = Win::<Action>::new(&ui, false, |_| {}).unwrap();
    win.origin(0, 0, 1.);
    let wall = wallpaper(Color::rgb(0x1467ec), Color::rgb(0xff864e));
    // SAFETY: DXGI returns owned interfaces. Query only this process on each adapter.
    let adapters = unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().unwrap();
        (0..).map_while(|i| factory.EnumAdapters1(i).ok()).filter_map(|a| a.cast::<IDXGIAdapter3>().ok()).collect::<Vec<_>>()
    };
    assert!(!adapters.is_empty());
    let measure = |mat| {
        let app = scene(ui.ink(), &wall, Brightness::Dark, mat);
        ui.set_glass_kind(false, mat == Material::Acrylic);
        win.set(surfaces(ui.ink(), &app));
        win.visible(true);
        assert!(!ui.glass_failed());
        // SAFETY: Synchronize this test window before taking a single reading.
        unsafe { DwmFlush().unwrap(); }
        let gpu = [DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL].map(|group| {
            adapters.iter().map(|a| {
                let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                // SAFETY: The query writes to a valid structure for the duration of the call.
                unsafe { a.QueryVideoMemoryInfo(0, group, &mut info).unwrap(); }
                info.CurrentUsage
            }).sum::<u64>()
        });
        (pilune_platform::snap::process_memory_bytes().0, gpu)
    };
    measure(Material::Solid);
    for mat in MATERIALS {
        let before = measure(Material::Solid);
        let after = measure(mat);
        eprintln!("{mat:?} private bytes, GPU [local, nonlocal]: {before:?} -> {after:?}");
    }
    win.visible(false);
}
