//! Rows of a panel come into focus one after another, starting at the bar, and blur away the same way.
//!
//! A blurred and a sharp copy of the whole content lie over each other. Each shows only through a soft band that travels
//! across the frame, so there is no line where one ends. One goes exactly while the other comes: cards are see-through,
//! and two whole copies over each other would light up. Only the content is blurred and not what is behind it, or the
//! emptiness beside the frame would bleed in as dark stains.
//!
//! Every picture that the compositor has to make first, before it can draw the screen, costs it about as much as the next,
//! however small it is or how far it is blurred. With one for each row, half of the frames came too late. So there is a
//! single one that changes, the copy of the content, and both bands are masks that are drawn right on the screen.

use super::*;
use windows::UI::Composition::{CompositionClip, CompositionEffectFactory};

/// Shorter frames, like the resting pill, change too often to blur.
pub(super) const MIN_H: f32 = 72.0;
const ROW: f32 = 44.0;
const MAX_ROWS: usize = 16;
/// How blurred the copies are, and when each shows: it appears from the first to the second moment and is gone from the
/// third to the fourth. In milliseconds since the band got to a place.
/// One goes exactly while the next comes, so the two always add up to one.
const COPIES_IN: [(f32, [f32; 4]); 2] = [(8.0, [0.0, 50.0, 50.0, IN_MS]), (0.0, [50.0, IN_MS, f32::MAX, f32::MAX])];
const COPIES_OUT: [(f32, [f32; 4]); 2] = [(8.0, [0.0, 36.0, 36.0, OUT_MS]), (0.0, [f32::MIN, f32::MIN, 0.0, 36.0])];
const STEP_MS: f32 = 29.0;
const IN_MS: f32 = 122.0;
/// A tall panel shortens the step so its last row does not lag behind.
const IN_SPREAD_MS: f32 = 202.0;
const OUT_MS: f32 = 76.0;
const OUT_SPREAD_MS: f32 = 76.0;
/// The width of the picture of the shore.
const SHORE_W: f32 = 8.0;

pub(super) struct Sweep {
    strips: ContainerVisual,
    /// What the shore is made of. It is not in the tree itself.
    shore: SpriteVisual,
    /// Holds the content while its copy is shown. A clip on the content would cut the copy too.
    hold: Option<ContainerVisual>,
    until: Instant,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Way {
    In,
    Out,
}

/// Rows and the time between two of them, or `None` when the frame is too short.
fn rows(h: f32, way: Way) -> Option<(usize, f32)> {
    (h >= MIN_H).then(|| {
        let n = ((h / ROW).round() as usize).clamp(2, MAX_ROWS);
        let step = match way {
            Way::In => STEP_MS.min(IN_SPREAD_MS / (n - 1) as f32),
            Way::Out => OUT_SPREAD_MS / (n - 1) as f32,
        };
        (n, step)
    })
}

/// Blurs `Copy`, and shows it through `Shore`.
pub(super) fn factory(comp: &Compositor) -> windows::core::Result<CompositionEffectFactory> {
    use windows::Win32::Graphics::Direct2D::CLSID_D2D1AlphaMask;
    let source = |name| CompositionEffectSourceParameter::Create(name)?.cast::<IGraphicsEffectSource>();
    let blur: IGraphicsEffect = GlassEffect {
        effect_id: CLSID_D2D1GaussianBlur,
        name: Mutex::new(HSTRING::from("Blur")),
        blur_amount: 0.0,
        source: AgileReference::new(&source(h!("Copy"))?)?,
        second: None,
    }
    .into();
    let seen: IGraphicsEffect = AlphaMask {
        name: Mutex::new(HSTRING::from("Seen")),
        sources: [AgileReference::new(&blur.cast()?)?, AgileReference::new(&source(h!("Shore"))?)?],
        id: CLSID_D2D1AlphaMask,
    }
    .into();
    let animated: windows::Foundation::Collections::IIterable<HSTRING> = vec![HSTRING::from("Blur.BlurAmount")].into();
    comp.CreateEffectFactoryWithProperties(&seen, &animated)
}

pub(super) fn scalar(comp: &Compositor, ms: f32, keys: &[(f32, f32)]) -> windows::core::Result<windows::UI::Composition::ScalarKeyFrameAnimation> {
    let anim = comp.CreateScalarKeyFrameAnimation()?;
    anim.SetDuration(windows::Foundation::TimeSpan { duration: (ms * 10_000.0) as i64 })?;
    let linear = comp.CreateLinearEasingFunction()?;
    for &(at, value) in keys {
        anim.InsertKeyFrameWithEasingFunction((at / ms).clamp(0.0, 1.0), value, &linear)?;
    }
    Ok(anim)
}

/// Its first source, only as much as its second one covers.
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct AlphaMask {
    name: Mutex<HSTRING>,
    sources: [AgileReference<IGraphicsEffectSource>; 2],
    id: GUID,
}

impl IGraphicsEffectSource_Impl for AlphaMask_Impl {}

impl IGraphicsEffect_Impl for AlphaMask_Impl {
    fn Name(&self) -> windows::core::Result<HSTRING> {
        Ok(self.name.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    fn SetName(&self, name: &HSTRING) -> windows::core::Result<()> {
        *self.name.lock().unwrap_or_else(|e| e.into_inner()) = name.clone();
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for AlphaMask_Impl {
    fn GetEffectId(&self) -> windows::core::Result<GUID> {
        Ok(self.id)
    }

    fn GetNamedPropertyMapping(&self, _: &PCWSTR, _: *mut u32, _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING) -> windows::core::Result<()> {
        Err(E_INVALIDARG.into())
    }

    fn GetPropertyCount(&self) -> windows::core::Result<u32> {
        Ok(0)
    }

    fn GetProperty(&self, _: u32) -> windows::core::Result<IPropertyValue> {
        Err(E_INVALIDARG.into())
    }

    fn GetSource(&self, index: u32) -> windows::core::Result<IGraphicsEffectSource> {
        self.sources.get(index as usize).ok_or(E_INVALIDARG)?.resolve()
    }

    fn GetSourceCount(&self) -> windows::core::Result<u32> {
        Ok(self.sources.len() as u32)
    }
}

/// Shows what `surface` holds, pixel for pixel.
fn plain(comp: &Compositor, surface: &windows::UI::Composition::CompositionVisualSurface) -> windows::core::Result<windows::UI::Composition::CompositionSurfaceBrush> {
    let brush = comp.CreateSurfaceBrushWithSurface(surface)?;
    brush.SetStretch(windows::UI::Composition::CompositionStretch::None)?;
    brush.SetHorizontalAlignmentRatio(0.0)?;
    brush.SetVerticalAlignmentRatio(0.0)?;
    Ok(brush)
}

/// Holds `strips` exactly over `view` while it grows.
fn follow(comp: &Compositor, strips: &ContainerVisual, view: &ContainerVisual) -> windows::core::Result<()> {
    strips.SetCenterPoint(view.CenterPoint()?)?;
    for (property, same) in [(h!("Offset"), h!("view.Offset")), (h!("Scale"), h!("view.Scale"))] {
        let expr = comp.CreateExpressionAnimationWithExpression(same)?;
        expr.SetReferenceParameter(h!("view"), view)?;
        strips.StartAnimation(property, &expr)?;
    }
    Ok(())
}

/// A mask that shows from the first to the second of `times` and hides from the third to the fourth. Its line starts at the
/// moment 0 and ends at `ms`.
fn band(comp: &Compositor, times: [f32; 4], ms: f32) -> windows::core::Result<windows::UI::Composition::CompositionLinearGradientBrush> {
    let brush = comp.CreateLinearGradientBrush()?;
    brush.SetMappingMode(CompositionMappingMode::Absolute)?;
    // Soft at both ends, as a straight ramp still shows where it begins.
    let ramp = |a: f32, b: f32, up: bool| (0..=4).map(move |i| {
        let t = i as f32 / 4.0;
        let smooth = t * t * (3.0 - 2.0 * t);
        (a + (b - a) * t, if up { smooth } else { 1.0 - smooth })
    });
    let [a, b, c, d] = times;
    let come = (a > f32::MIN).then(|| ramp(a, b, true));
    let go = (c < f32::MAX).then(|| ramp(c, d, false));
    for (at, seen) in come.into_iter().flatten().chain(go.into_iter().flatten()) {
        let color = to_ui_color(pilune_core::color::WHITE.alpha(seen));
        brush.ColorStops()?.Append(&comp.CreateColorGradientStopWithOffsetAndColor((at / ms).clamp(0.0, 1.0), color)?)?;
    }
    Ok(brush)
}

/// Nothing right at the edge beside the bar, and everything from `far` on.
fn shore(comp: &Compositor, far: f32, h: f32, up: bool) -> windows::core::Result<windows::UI::Composition::CompositionLinearGradientBrush> {
    let brush = comp.CreateLinearGradientBrush()?;
    brush.SetMappingMode(CompositionMappingMode::Absolute)?;
    brush.SetStartPoint(Vector2 { x: 0.0, y: if up { h } else { 0.0 } })?;
    brush.SetEndPoint(Vector2 { x: 0.0, y: if up { h - far } else { far } })?;
    for i in 0..=4 {
        let t = i as f32 / 4.0;
        let color = to_ui_color(pilune_core::color::WHITE.alpha(t * t * (3.0 - 2.0 * t)));
        brush.ColorStops()?.Append(&comp.CreateColorGradientStopWithOffsetAndColor(t, color)?)?;
    }
    Ok(brush)
}

/// What `of` shows, as a picture that other brushes can use. It has to live as long as that.
fn picture(comp: &Compositor, of: &Visual, (w, h): (f32, f32)) -> windows::core::Result<windows::UI::Composition::CompositionVisualSurface> {
    let surface = comp.CreateVisualSurface()?;
    surface.SetSourceVisual(of)?;
    surface.SetSourceSize(Vector2 { x: w, y: h })?;
    Ok(surface)
}

/// Put `view` into a container with `clip`, in its old place and right under `strips`.
fn hold(
    comp: &Compositor,
    shell: &ContainerVisual,
    view: &ContainerVisual,
    strips: &ContainerVisual,
    (w, h): (f32, f32),
    clip: &windows::UI::Composition::InsetClip,
) -> windows::core::Result<ContainerVisual> {
    let hold = comp.CreateContainerVisual()?;
    hold.SetSize(Vector2 { x: w, y: h })?;
    hold.SetClip(clip)?;
    let kids = shell.Children()?;
    kids.InsertAbove(strips, view)?;
    kids.InsertBelow(&hold, strips)?;
    kids.Remove(view)?;
    hold.Children()?.InsertAtTop(view)?;
    Ok(hold)
}

impl Sweep {
    /// `size` is the content in pixels. The strips go right above `view`; `up` starts at the bottom edge.
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        ui: &Ui,
        shell: &ContainerVisual,
        view: &ContainerVisual,
        size: (f32, f32),
        scale: f32,
        up: bool,
        way: Way,
        lit: bool,
    ) -> Option<Self> {
        // Light also takes the short pill, as one row.
        let (n, step) = rows(size.1 / scale, way).or(lit.then_some((1, 0.0)))?;
        Self::melt(ui, shell, view, size, scale, up, way, step * (n - 1) as f32).ok()
    }

    /// Copies of `view` from blurred to sharp behind travelling bands. `spread` is how long a band takes to cross.
    #[allow(clippy::too_many_arguments)]
    fn melt(
        ui: &Ui,
        shell: &ContainerVisual,
        view: &ContainerVisual,
        (w, h): (f32, f32),
        scale: f32,
        up: bool,
        way: Way,
        spread: f32,
    ) -> windows::core::Result<Self> {
        let comp = ui.compositor();
        let strips = comp.CreateContainerVisual()?;
        strips.SetSize(Vector2 { x: w, y: h })?;
        follow(comp, &strips, view)?;
        let (copies, ms) = match way {
            Way::In => (COPIES_IN, IN_MS),
            Way::Out => (COPIES_OUT, OUT_MS),
        };
        let total = spread + ms;
        let speed = h / spread.max(1.0);
        let copy = picture(comp, &view.cast()?, (w, h))?;
        // It is the same all the way across, so a narrow picture does.
        let beach = comp.CreateSpriteVisual()?;
        beach.SetSize(Vector2 { x: SHORE_W, y: h })?;
        // Sharp at the bottom, blurred over it.
        for (blur, times) in copies.into_iter().rev() {
            let source: CompositionBrush = if blur > 0.0 {
                // The glow of something near the bar would stop in a line at the edge of the frame, where the water begins.
                beach.SetBrush(&shore(comp, 2.0 * blur * scale, h, up)?)?;
                let seen = comp.CreateSurfaceBrushWithSurface(&picture(comp, &beach.cast()?, (SHORE_W, h))?)?;
                seen.SetStretch(windows::UI::Composition::CompositionStretch::Fill)?;
                let brush = ui.sweep_factory()?.CreateBrush()?;
                brush.SetSourceParameter(h!("Copy"), &plain(comp, &copy)?)?;
                brush.SetSourceParameter(h!("Shore"), &seen)?;
                brush.Properties()?.InsertScalar(h!("Blur.BlurAmount"), blur * scale)?;
                brush.cast()?
            } else {
                plain(comp, &copy)?.cast()?
            };
            let band = band(comp, times, ms)?;
            // The band starts right before the edge at the bar, and has passed the other one at the end.
            let turned = |y: f32| if up { h - y } else { y };
            for (prop, behind) in [(h!("StartPoint"), 0.0), (h!("EndPoint"), ms)] {
                let at = |t: f32| Vector2 { x: 0.0, y: turned((t - behind) * speed) };
                let anim = comp.CreateVector2KeyFrameAnimation()?;
                anim.SetDuration(crate::layer::ticks_ms(total as u64))?;
                let linear = comp.CreateLinearEasingFunction()?;
                anim.InsertKeyFrameWithEasingFunction(0.0, at(0.0), &linear)?;
                anim.InsertKeyFrameWithEasingFunction(1.0, at(total), &linear)?;
                band.StartAnimation(prop, &anim)?;
            }
            let masked = comp.CreateMaskBrush()?;
            masked.SetSource(&source)?;
            masked.SetMask(&band)?;
            let sprite = comp.CreateSpriteVisual()?;
            sprite.SetSize(Vector2 { x: w, y: h })?;
            sprite.SetBrush(&masked)?;
            strips.Children()?.InsertAtTop(&sprite)?;
        }
        // The content itself is not seen before the end. Hidden, it could not be copied.
        let clip = comp.CreateInsetClip()?;
        clip.SetTopInset(h)?;
        let hold = hold(comp, shell, view, &strips, (w, h), &clip)?;
        Ok(Self { strips, shore: beach, hold: Some(hold), until: Instant::now() + Duration::from_millis(total as u64 + 20) })
    }

    pub fn until(&self) -> Instant {
        self.until
    }

    /// `view` is the content the sweep was started on, when it is still there to be shown whole.
    pub fn close(self, shell: &ContainerVisual, view: Option<&ContainerVisual>) {
        if let Ok(kids) = shell.Children() {
            if let (Some(hold), Some(view)) = (&self.hold, view) {
                let _ = hold.Children().and_then(|held| held.Remove(view));
                let _ = kids.InsertAbove(view, hold);
                let _ = kids.Remove(hold);
                let _ = hold.Close();
            }
            let _ = kids.Remove(&self.strips);
        }
        if let Ok(kids) = self.strips.Children() {
            let _ = kids.RemoveAll();
        }
        let _ = self.strips.Close();
        let _ = self.shore.Close();
        if let Some(view) = view {
            let _ = view.SetClip(None::<&CompositionClip>);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::{col, text};
    use pilune_core::color::WHITE;

    /// What the screen shows from (200, 200), where the test windows are.
    fn screen(w: i32, h: i32) -> Vec<u8> {
        use windows::Win32::Graphics::Gdi::{
            BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
            DeleteObject, GetDC, GetDIBits, ReleaseDC, SRCCOPY, SelectObject,
        };
        // SAFETY: Reads the rectangle of a window of these tests from the screen; every handle is freed below.
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp.into());
            let _ = BitBlt(mem, 0, 0, w, h, Some(screen), 200, 200, SRCCOPY);
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut px = vec![0u8; (w * h * 4) as usize];
            GetDIBits(mem, bmp, 0, h as u32, Some(px.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
            px.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
            SelectObject(mem, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
            let _ = ReleaseDC(None, screen);
            px
        }
    }

    /// Runs the messages of this thread.
    fn pump(until: Instant) {
        use windows::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};
        let mut msg = MSG::default();
        while Instant::now() < until {
            // SAFETY: Runs this thread's own message queue.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Cards are see-through, so a place where two copies of one lie over each other lights up for a moment.
    #[test]
    #[ignore = "Opens a window of its own and reads it from the screen"]
    fn nothing_lights_up_while_it_comes_into_focus() {
        const W: i32 = 300;
        const H: i32 = 520;
        let ui = Ui::new().unwrap();
        let rect = RectF { x: 0.0, y: 0.0, w: W as f32, h: H as f32 };
        let plate = |fill, from, child: Node<()>| Frame {
            id: Key::of("card"), rect, radius: [8.0; 4], fill: Fill::Color(fill), shadow: Shadow::None, background_opacity: 1.0,
            opacity: 1.0, from, into: from.map(|_| rect), content: col([child.size(rect.w, rect.h)]).size(rect.w, rect.h), enter: None, leave: None,
        };
        // Darker than the card, so the desktop is not taken for a part of it.
        let wall = Win::<()>::new(&ui, false, |_| {}).unwrap();
        wall.origin(200, 200, 1.0);
        wall.set(vec![plate(pilune_core::color::BLACK, None, Node::new(Kind::Space))]);
        wall.visible(true);
        pump(Instant::now() + Duration::from_millis(300));
        for lit in [false, true] {
            let win = Win::<()>::new(&ui, false, |_| {}).unwrap();
            win.origin(200, 200, 1.0);
            if lit { win.lights(Key::of("card"), false); }
            win.visible(true);
            let from = Some(RectF { h: 200.0, ..rect });
            win.set(vec![plate(Color::rgb(0x101010), from, Node::new(Kind::Space).bg(WHITE.alpha(0.2)))]);
            {
                let mut st = win.inner.state.borrow_mut();
                let f = &mut st.frames[0];
                assert!(f.sweep_in.is_some(), "the content must come into focus");
                // The light is bright on purpose, so it is not measured.
                let light = f.light.take();
                assert_eq!(light.is_some(), lit);
                if let Some(light) = light { light.close(&f.shell); }
            }
            // The middle of the frame in many places from top to bottom, for so many milliseconds.
            let watch = |ms| {
                let (start, mut seen) = (Instant::now(), Vec::new());
                while start.elapsed() < Duration::from_millis(ms) {
                    pump(Instant::now() + Duration::from_millis(4));
                    let px = screen(W, H);
                    seen.push((start.elapsed().as_millis(), (1..26).map(|i| px[((i * 20 * W + W / 2) * 4) as usize]).collect::<Vec<_>>()));
                }
                seen
            };
            let seen = watch(1100);
            let rest = seen.last().unwrap().1[12];
            assert!(rest > 50, "the card must be there at the end: {rest}");
            let (at, most) = seen.iter().rev().map(|(ms, v)| (*ms, *v.iter().max().unwrap())).max_by_key(|s| s.1).unwrap();
            println!("lit {lit}: rests at {rest}, brightest {most} at {at} ms, {} looks", seen.len());
            assert!(most <= rest + 4, "lit {lit}: {most} at {at} ms is brighter than {rest} at rest");
            // And it only ever gets brighter on the way there.
            for i in 0..seen[0].1.len() {
                for two in seen.windows(2) {
                    assert!(two[1].1[i] + 4 >= two[0].1[i], "lit {lit}: place {i} went dark at {} ms: {} to {}", two[1].0, two[0].1[i], two[1].1[i]);
                }
            }
            // Places where it is there only in part, as an effect that is refused or draws nothing has none.
            let half = |seen: &[(u128, Vec<u8>)]| seen.iter().flat_map(|s| &s.1).filter(|v| (22..rest - 6).contains(v)).count();
            win.set(vec![]);
            let going = watch(250);
            let gone = *going.iter().flat_map(|s| &s.1).max().unwrap();
            println!("lit {lit}: brightest {gone} as it goes, {} and {} places on the way", half(&seen), half(&going));
            assert!(gone <= rest + 4, "lit {lit}: {gone} on the way out is brighter than {rest}");
            assert!(half(&seen) > 10 && half(&going) > 4, "lit {lit}: it must come and go little by little");
            win.visible(false);
        }
    }

    /// The water above a card has its colour, so a glow that is cut at its edge is seen as a line.
    #[test]
    #[ignore = "Opens a window of its own and reads it from the screen"]
    fn the_glow_of_a_title_does_not_stop_in_a_line() {
        const W: i32 = 300;
        const H: i32 = 200;
        let ui = Ui::new().unwrap();
        let rect = RectF { x: 0.0, y: 0.0, w: W as f32, h: H as f32 };
        // Darker than the card, so the desktop is not taken for a part of it.
        let wall = Win::<()>::new(&ui, false, |_| {}).unwrap();
        wall.origin(200, 200, 1.0);
        let black = Fill::Color(pilune_core::color::BLACK);
        wall.set(vec![Frame {
            id: Key::of("wall"), rect, radius: [0.0; 4], fill: black, shadow: Shadow::None, background_opacity: 1.0, opacity: 1.0, from: None,
            into: None, content: col([]).size(rect.w, rect.h), enter: None, leave: None,
        }]);
        wall.visible(true);
        pump(Instant::now() + Duration::from_millis(300));
        let win = Win::<()>::new(&ui, false, |_| {}).unwrap();
        win.origin(200, 200, 1.0);
        let title = Node::new(Kind::Space).size(W as f32, 14.0).bg(WHITE);
        win.set(vec![Frame {
            id: Key::of("card"), rect, radius: [8.0; 4], fill: Fill::Color(Color::rgb(0x101010)), shadow: Shadow::None, background_opacity: 1.0,
            opacity: 1.0, from: Some(rect), into: None, content: col([title]).pad(0.0, 18.0, 0.0, 0.0).size(rect.w, rect.h), enter: None, leave: None,
        }]);
        win.visible(true);
        let (start, mut most, mut lit) = (Instant::now(), 0, 0);
        while start.elapsed() < Duration::from_millis(500) {
            pump(Instant::now() + Duration::from_millis(4));
            let px = screen(W, H);
            let at = |y: i32| px[((y * W + W / 2) * 4) as usize];
            (most, lit) = (most.max(at(1)), lit.max(at(14)));
        }
        println!("lit at most {most} at the edge, {lit} above the title");
        assert!(lit > 0x18, "the title must have a glow: {lit}");
        assert!(most <= 0x13, "the glow reaches the edge: {most}");
    }

    /// Opens a small window for a second and saves what the screen shows, as PILUNE_OUT/<way>-<ms>.png.
    #[test]
    #[ignore = "Saves the blur on screen with PILUNE_OUT set"]
    fn render_sweep() {
        const W: i32 = 300;
        const H: i32 = 320;
        let out = std::path::PathBuf::from(std::env::var_os("PILUNE_OUT").unwrap());
        std::fs::create_dir_all(&out).unwrap();
        let ui = Ui::new().unwrap();
        let shot = |name: String| {
            crate::sample::save_png(&pilune_core::data::Bitmap { w: W as u32, h: H as u32, px: screen(W, H) }, &out.join(name)).unwrap();
        };
        // Two islands and a card that opens under them, and an icon that gets clicked. Alone with PILUNE_LIQUID=1.
        {
            use crate::node::row;
            use pilune_core::color::BLACK;
            let islands = [(6.0, 90.0), (104.0, 150.0), (262.0, 30.0)].map(|(x, w)| RectF { x, y: 10.0, w, h: 30.0 });
            let glass = |a: f32, b: f32| Fill::Glass(Box::new(Fill::Fade(vec![(0.0, BLACK.alpha(a)), (1.0, BLACK.alpha(b))])));
            let frame = |id: Key, rect, r: f32, fill| Frame {
                id, rect, radius: [r; 4], fill, shadow: Shadow::None, background_opacity: 1.0, opacity: 1.0, from: None, into: None,
                content: row([]).size(rect.w, rect.h), enter: None, leave: None,
            };
            // Something bright and uneven behind it all, as a gap or a wrong colour hides on a dark desktop.
            let wall = Win::<()>::new(&ui, false, |_| {}).unwrap();
            wall.origin(200, 200, 1.0);
            let mut paper = frame(Key::of("wall"), RectF { x: 0.0, y: 0.0, w: W as f32, h: H as f32 }, 0.0, Fill::Color(Color::rgb(0xd8e2f0)));
            // It gets brighter downwards, so every pane of glass has something else behind it.
            paper.content = row((0..W as usize / 24 + 1).map(|i| crate::node::col((0..H as usize / 20).map(|j| Node::new(Kind::Space).size(24.0, 20.0)
                .bg(pilune_core::color::mix_color(BLACK, Color::rgb([0xf4f6fa, 0x8fa6c8, 0xe9d9b0, 0x5b6f94][(i + j) % 4]), (j as f32 * 0.25).min(1.0)))).collect::<Vec<_>>())).collect::<Vec<_>>()).size(W as f32, H as f32);
            wall.set(vec![paper]);
            wall.visible(true);
            ui.set_glass_blur(19.6);
            let bar = Win::<()>::new(&ui, false, |_| {}).unwrap();
            bar.origin(200, 200, 1.0);
            let icon = Key::of("icon");
            let mut bars: Vec<_> = islands.iter().enumerate().map(|(i, r)| frame(Key::at("island", i), *r, 15.0, glass(0.62, 0.62))).collect();
            bars[1].content = row([row([Node::new(Kind::Space).size(20.0, 20.0).bg(Color::rgb(0x5cc8ff)).radius(5.0)]).size(30.0, 30.0).center().key(icon, Motion::Slide)]).size(150.0, 30.0).center();
            let joined: Vec<_> = bars.iter().filter_map(|f| liquid::Island::of(f, pilune_core::config::Edge::Top)).collect();
            bar.set(bars);
            bar.visible(true);
            pump(Instant::now() + Duration::from_millis(500));
            shot("liquid-0.png".into());
            let pop = Win::<()>::new(&ui, false, |_| {}).unwrap();
            pop.origin(200, 200, 1.0);
            let card = |x| Frame {
                shadow: Shadow::Large, from: Some(islands[1]), into: Some(islands[1]),
                ..frame(Key::of("card"), RectF { x, y: 48.0, w: 220.0, h: 200.0 }, 24.0, glass(0.62, 1.0))
            };
            pop.under(&[bar.hwnd()]);
            pop.islands(joined, pilune_core::config::Edge::Top);
            for (name, frames) in [("open", vec![card(60.0)]), ("move", vec![card(20.0)]), ("close", vec![])] {
                let start = Instant::now();
                pop.set(frames);
                pop.visible(true);
                bar.hollow(&pop.joined());
                for ms in [20, 40, 60, 80, 100, 130, 160, 200, 250, 320, 420, 800] {
                    pump(start + Duration::from_millis(ms));
                    shot(format!("liquid-{name}-{ms:03}.png"));
                }
            }
            pop.visible(false);
            for (name, how) in [("hop", crate::node::Kick::Hop), ("push", crate::node::Kick::Push)] {
                let start = Instant::now();
                bar.kick(icon, how);
                for ms in [20, 45, 80, 130, 190, 260, 400] {
                    pump(start + Duration::from_millis(ms));
                    shot(format!("icon-{name}-{ms:03}.png"));
                }
            }
            // A foot that hangs down around a big icon, alone, with a card under it, and while it is drawn in.
            let edge = pilune_core::config::Edge::Top;
            let bars = |foot: Option<(i32, f32)>| -> Vec<Frame<()>> {
                islands.iter().enumerate().map(|(i, r)| {
                    let mut f = frame(Key::at("island", i), *r, 15.0, glass(0.62, 0.62));
                    if let Some((at, high)) = foot.filter(|_| i == 1) {
                        let bell = |x: f32| high * (0.5 + 0.5 * (std::f32::consts::PI * ((x - at as f32) / 84.0).clamp(-1.0, 1.0)).cos());
                        f.content.pointer_x = Some((at, high as u32));
                        f.content.swell = Some(Box::new(crate::node::Swell { up: false, foot: (0..=48).map(|n| n as f32 * 150.0 / 48.0).map(|x| (x, bell(x))).collect() }));
                    }
                    f
                }).collect()
            };
            let put = |foot| {
                let f = bars(foot);
                pop.islands(f.iter().filter_map(|f| liquid::Island::of(f, edge)).collect(), edge);
                bar.set(f);
                bar.hollow(&pop.joined());
            };
            for (i, foot) in [(20, 8.0), (75, 8.0), (135, 8.0), (75, 14.0)].into_iter().enumerate() {
                put(Some(foot));
                pump(Instant::now() + Duration::from_millis(60));
                shot(format!("swell-{i}.png"));
            }
            for (name, under) in [("alone", false), ("card", true)] {
                put(Some((75, 8.0)));
                if under {
                    pop.set(vec![Frame { rect: RectF { x: 70.0, y: 50.0, w: 220.0, h: 140.0 }, ..card(70.0) }]);
                    pop.visible(true);
                    bar.hollow(&pop.joined());
                    for ms in [60, 500] {
                        pump(Instant::now() + Duration::from_millis(ms));
                        shot(format!("swell-{name}-open-{ms:03}.png"));
                    }
                }
                let start = Instant::now();
                put(None);
                for ms in [30, 70, 120, 500] {
                    pump(start + Duration::from_millis(ms));
                    shot(format!("swell-{name}-{ms:03}.png"));
                }
            }
            pop.visible(false);
            bar.visible(false);
            wall.visible(false);
            if std::env::var_os("PILUNE_LIQUID").is_some() { return; }
        }
        // A long line that slides, in an outlined pill. Alone with PILUNE_GLIDE=1.
        {
            use crate::node::{Glide, Len, Shape, TextStyle, row, shape, stack};
            let win = Win::<()>::new(&ui, false, |_| {}).unwrap();
            win.origin(200, 200, 1.0);
            let frame = |s: &str, position, playing| {
                let rect = RectF { x: 10.0, y: 10.0, w: 280.0, h: 34.0 };
                let mut line = Node::new(Kind::Text(s.into(), TextStyle::exact(13.0, 600))).color(WHITE).size(230.0, 34.0).key(Key::of("line"), Motion::Roll);
                line.glide = Some(Box::new(Glide { position, length: 2_400, playing }));
                Frame {
                    id: Key::of("pill"), rect, radius: [17.0; 4], fill: Fill::Color(Color::rgb(0x0c0c10)), shadow: Shadow::None,
                    background_opacity: 1.0, opacity: 1.0, from: None, into: None,
                    content: stack([
                        row([line]).pad(24.0, 0.0, 0.0, 0.0),
                        shape(Shape::Rim { width: 1.56, color: Color::rgb(0x5865f2) }, Len::Px(rect.w), Len::Px(rect.h)).radius(17.0),
                    ]),
                    enter: None, leave: None,
                }
            };
            win.set(vec![frame("A short line", 0, true)]);
            win.visible(true);
            pump(Instant::now() + Duration::from_millis(300));
            win.set(vec![frame("A sung line that is just a bit too long for a small pill", 0, true)]);
            let start = Instant::now();
            for ms in [120, 350, 700, 1000, 1300, 1600, 2000, 2500] {
                pump(start + Duration::from_millis(ms));
                shot(format!("glide-{ms:04}.png"));
            }
            win.set(vec![frame("Another line that is much too long for its place in the pill", 1_200, false)]);
            pump(Instant::now() + Duration::from_millis(500));
            shot("glide-paused.png".into());
            win.set(vec![frame("Short again", 0, true)]);
            pump(Instant::now() + Duration::from_millis(500));
            shot("glide-short.png".into());
        }
        if std::env::var_os("PILUNE_GLIDE").is_some() { return; }
        // Only the light under the pointer: PILUNE_HOVER=1.
        if std::env::var_os("PILUNE_HOVER").is_some() {
            let win = Win::<()>::new(&ui, false, |_| {}).unwrap();
            win.origin(200, 200, 1.0);
            let rect = RectF { x: 0.0, y: 0.0, w: W as f32, h: H as f32 };
            let cell = |rgb: u32, w: f32, h: f32| col([crate::node::row([]).size(32.0, 32.0).bg(Color::rgb(rgb)).radius(8.0)])
                .size(w, h).center().radius(15.0).hover(WHITE.alpha(0.06)).glow(Color::rgb(rgb)).button("item", ());
            let cells = [0x6f8cf2, 0xe08a6a, 0x8f83ee].map(|c| cell(c, 78.0, 78.0));
            win.set(vec![Frame {
                id: Key::of("start"), rect, radius: [30.0; 4], fill: Fill::Color(Color::rgb(0x0c0c10)), shadow: Shadow::None,
                background_opacity: 1.0, opacity: 1.0, from: None, into: None,
                content: col([crate::node::row(cells).gap(8.0), cell(0x9ae6a0, 250.0, 58.0)]).gap(12.0).size(rect.w, rect.h).pad(20.0, 24.0, 20.0, 24.0),
                enter: None, leave: None,
            }]);
            win.visible(true);
            pump(Instant::now() + Duration::from_millis(400));
            for (i, (x, y)) in [(40, 45), (90, 90), (130, 50), (235, 90), (60, 140), (230, 150)].into_iter().enumerate() {
                // The real pointer is elsewhere, and Windows would report that it left.
                win.inner.state.borrow_mut().tracking_mouse = true;
                win.inner.handle_mouse_move(x, y);
                pump(Instant::now() + Duration::from_millis(350));
                shot(format!("hover-{i}.png"));
            }
            return;
        }
        // Only the light, for a shorter look: PILUNE_LIT=1.
        let quick = std::env::var_os("PILUNE_LIT").is_some();
        for up in [false, true] {
            let win = Win::<()>::new(&ui, false, |_| {}).unwrap();
            win.origin(200, 200, 1.0);
            win.opens_up(up);
            // The one that opens up leaves no glow on its edges.
            win.lights(Key::of("pill"), !up);
            let way = if up { "up" } else { "down" };
            let frame = |key: &str, h: f32, words: Vec<String>| {
                let rect = RectF { x: 0.0, y: if up { H as f32 - h } else { 0.0 }, w: W as f32, h };
                Frame {
                    id: Key::of("pill"), rect, radius: [h.min(60.0) * 0.5; 4], fill: Fill::Color(Color::rgb(0x0c0c10)), shadow: Shadow::None,
                    background_opacity: 1.0, opacity: 1.0, from: None, into: None,
                    content: col(words.into_iter().map(|s| text(s, 17.0, 600).color(WHITE).h(crate::node::Len::Px(34.0))).collect::<Vec<_>>())
                        .size(rect.w, rect.h).pad(24.0, 0.0, 24.0, 0.0).key(Key::of(key), Motion::Slide),
                    enter: None, leave: None,
                }
            };
            win.set(vec![frame("date", 34.0, vec!["Thu, Dec 31  05:47".into()])]);
            win.visible(true);
            pump(Instant::now() + Duration::from_millis(300));
            win.set(vec![frame("song", 34.0, vec!["Jeux de vagues".into()])]);
            let start = Instant::now();
            for ms in [60, 130, 210, 300, 420, 700, 1100, 1600] {
                pump(start + Duration::from_millis(ms));
                shot(format!("pill-{way}-{ms:04}.png"));
            }
            win.set(vec![frame("start", H as f32, (1..=9).map(|i| format!("Row number {i}")).collect())]);
            let start = Instant::now();
            for ms in [60, 130, 210, 300, 420, 600, 900, 1400] {
                pump(start + Duration::from_millis(ms));
                shot(format!("panel-{way}-{ms:04}.png"));
            }
            assert!(win.inner.state.borrow().frames.iter().all(|f| f.light.is_none()), "the light must be gone");
        }
        for up in [false, true].into_iter().filter(|_| !quick) {
            let win = Win::<()>::new(&ui, false, |_| {}).unwrap();
            win.origin(200, 200, 1.0);
            win.opens_up(up);
            let rect = RectF { x: 0.0, y: 0.0, w: W as f32, h: H as f32 };
            let lines = || (1..=8).map(|i| text(format!("Row number {i}"), 18.0, 600).color(WHITE).h(crate::node::Len::Px(40.0)));
            let frame = || Frame {
                id: Key::of("panel"), rect, radius: [30.0; 4], fill: Fill::Color(Color::rgb(0x16181e)), shadow: Shadow::None,
                background_opacity: 1.0, opacity: 1.0, from: Some(RectF { h: 200.0, ..rect }), into: None,
                content: col(lines().collect::<Vec<_>>()).size(rect.w, rect.h).pad(24.0, 0.0, 24.0, 0.0), enter: None, leave: None,
            };
            win.visible(true);
            pump(Instant::now() + Duration::from_millis(100));
            let way = if up { "up" } else { "down" };
            win.set(vec![frame()]);
            let start = Instant::now();
            for ms in [60, 140, 220, 320, 600] {
                pump(start + Duration::from_millis(ms));
                shot(format!("{way}-in-{ms:03}.png"));
            }
            // Opened again halfway through closing, it must be whole.
            win.set(vec![]);
            pump(Instant::now() + Duration::from_millis(80));
            win.set(vec![frame()]);
            pump(Instant::now() + Duration::from_millis(500));
            shot(format!("{way}-reopened.png"));
            win.set(vec![]);
            let start = Instant::now();
            for ms in [50, 100, 150] {
                pump(start + Duration::from_millis(ms));
                shot(format!("{way}-out-{ms:03}.png"));
            }
            pump(start + Duration::from_millis(300));
            assert!(win.inner.state.borrow().exiting_frames.is_empty());
        }
    }

    #[test]
    fn short_frames_do_not_blur_and_tall_ones_finish_in_time() {
        assert!(rows(34.0, Way::In).is_none());
        for h in [72.0, 320.0, 640.0, 1400.0] {
            let (n, step) = rows(h, Way::In).unwrap();
            assert!((2..=MAX_ROWS).contains(&n));
            assert!(step * (n - 1) as f32 <= IN_SPREAD_MS + 0.01);
            let (n, step) = rows(h, Way::Out).unwrap();
            // A leaving frame is gone after 200 ms.
            assert!(step * (n - 1) as f32 + OUT_MS <= 181.0);
        }
    }
}
