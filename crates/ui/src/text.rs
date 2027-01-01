//! Measuring and shaping text with DirectWrite and the embedded fonts.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::Globalization::{NormalizationC, NormalizeString};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_AXIS_TAG_WEIGHT, DWRITE_FONT_AXIS_VALUE,
    DWRITE_FONT_FAMILY_MODEL_TYPOGRAPHIC, DWRITE_FONT_FEATURE, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, DWRITE_FONT_LINE_GAP_USAGE_DEFAULT,
    DWRITE_GRID_FIT_MODE_DEFAULT, DWRITE_HIT_TEST_METRICS, DWRITE_LINE_METRICS,
    DWRITE_LINE_SPACING, DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_PIXEL_GEOMETRY_FLAT,
    DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_UNICODE_RANGE,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteFactory3, IDWriteFactory5, IDWriteFactory6, IDWriteFontCollection,
    IDWriteFontFamily, IDWriteFontCollection2, IDWriteFontFallback, IDWriteInMemoryFontFileLoader,
    IDWriteRenderingParams, IDWriteTextFormat3, IDWriteTextLayout, IDWriteTextLayout1,
    IDWriteTextLayout2, IDWriteTextLayout4, IDWriteTypography,
};
use windows::core::{HSTRING, Interface, PCWSTR, w};

use crate::node::{Font, TextStyle};

static FIGTREE_TTF: &[u8] = include_bytes!("../assets/figtree.ttf");
static GEIST_TTF: &[u8] = include_bytes!("../assets/geist.ttf");
static HANKEN_VIETNAMESE_TTF: &[u8] = include_bytes!("../assets/hanken-grotesk-vietnamese.ttf");

const FIGTREE_FAMILY: PCWSTR = w!("Figtree");
const GEIST_FAMILY: PCWSTR = w!("Geist");
/// Geist is wider than Figtree. At this share of the size, its letters are as tall and lines take the same room.
const GEIST_SCALE: f32 = 0.973;
/// Only for Vietnamese letters, which Figtree does not have.
const HANKEN_FAMILY: PCWSTR = w!("Hanken Grotesk");
const SEGOE_VAR_FAMILY: PCWSTR = w!("Segoe UI Variable Text");
const SEGOE_UI_FAMILY: PCWSTR = w!("Segoe UI");
const LOCALE_VI: PCWSTR = w!("vi-VN");
const MAX_DW_DIM: f32 = 1_000_000.0;
const SHAPE_CACHE_MAX: usize = 256;
const FORMAT_CACHE_MAX: usize = 128;

/// The letters of everything but code and formulas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Face {
    #[default]
    Figtree,
    Geist,
    /// A family of the system, by its place in [`INSTALLED`].
    Installed(u16),
}

impl Face {
    /// The family of the system with this name. `None` when it is not installed.
    pub fn named(name: &str) -> Option<Self> {
        let at = |list: &[(String, &'static FaceData)]| list.iter().position(|f| f.0.eq_ignore_ascii_case(name));
        let known = at(&INSTALLED.read().ok()?);
        let at = match known {
            Some(at) => at,
            None => {
                let data = installed_face(name)?;
                let mut list = INSTALLED.write().ok()?;
                // Another thread may have been faster.
                match at(&list) {
                    Some(at) => at,
                    None => {
                        list.push((name.to_string(), Box::leak(Box::new(data))));
                        list.len() - 1
                    }
                }
            }
        };
        Some(Self::Installed(u16::try_from(at).ok()?))
    }

    pub(crate) fn id(self) -> u32 {
        match self {
            Self::Figtree => 0,
            Self::Geist => 1,
            Self::Installed(at) => 2 + u32::from(at),
        }
    }
}

/// How the edges of small letters are drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Edges {
    /// With the red, green and blue thirds of each pixel, as ClearType does.
    #[default]
    Sharp,
    /// In shades of grey only, as browsers draw on a see-through window.
    Soft,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FormatKey {
    face: Face,
    size_bits: u32,
    weight: u32,
    line_bits: u32,
    wrap: bool,
    with_ellipsis: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct StyleKey {
    face: Face,
    font: Font,
    size_bits: u32,
    weight: u32,
    spacing_bits: u32,
    line_bits: u32,
    lines: u32,
    strikethrough: bool,
}

impl StyleKey {
    fn from_style(style: TextStyle) -> Self {
        Self {
            face: face_of(style.font),
            font: style.font,
            size_bits: style.size.to_bits(),
            weight: style.weight,
            spacing_bits: style.spacing.to_bits(),
            line_bits: style.line.to_bits(),
            lines: style.lines,
            strikethrough: style.strikethrough,
        }
    }
}

struct CachedShape {
    style: StyleKey,
    dw_max_w: f32,
    layout: IDWriteTextLayout,
    width: f32,
    height: f32,
    trimmed: bool,
    lines: u32,
    last_used: u64,
    used_at: Instant,
}

struct TextCache {
    formats: HashMap<FormatKey, IDWriteTextFormat3>,
    shapes: HashMap<String, Vec<CachedShape>>,
    total_shapes: usize,
    tick: u64,
}

impl TextCache {
    fn new() -> Self {
        Self {
            formats: HashMap::new(),
            shapes: HashMap::new(),
            total_shapes: 0,
            tick: 0,
        }
    }

    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    fn find_mut(&mut self, s: &str, style: StyleKey, dw_max_w: f32) -> Option<&mut CachedShape> {
        let tick = self.next_tick();
        let entries = self.shapes.get_mut(s)?;
        // Exactly the same max_w, or one line that was not cut and still fits into the new max_w.
        let idx = entries.iter().position(|e| {
            e.style == style
                && (e.dw_max_w.to_bits() == dw_max_w.to_bits()
                    || (style.lines == 1 && !e.trimmed && e.width <= dw_max_w))
        })?;
        entries[idx].last_used = tick;
        entries[idx].used_at = Instant::now();
        Some(&mut entries[idx])
    }

    fn insert(&mut self, s: &str, entry: CachedShape) {
        if self.total_shapes >= SHAPE_CACHE_MAX {
            self.evict_half();
        }
        let entries = self.shapes.entry(s.to_string()).or_default();
        entries.push(entry);
        self.total_shapes += 1;
    }

    fn evict_half(&mut self) {
        let mut stamps: Vec<u64> = self
            .shapes
            .values()
            .flat_map(|v| v.iter().map(|e| e.last_used))
            .collect();
        if stamps.len() < 2 {
            return;
        }
        let mid = stamps.len() / 2;
        let (_, cutoff, _) = stamps.select_nth_unstable(mid);
        let cutoff = *cutoff;
        let mut kept = 0usize;
        self.shapes.retain(|_, v| {
            v.retain(|e| e.last_used >= cutoff);
            kept += v.len();
            !v.is_empty()
        });
        self.total_shapes = kept;
    }
}

thread_local! {
    static TEXT_CACHE: RefCell<TextCache> = RefCell::new(TextCache::new());
    /// How much the weight of all text on this thread is shifted (-100, 0, +100).
    static WEIGHT_SHIFT: Cell<i32> = const { Cell::new(0) };
    static LETTERS: Cell<(Face, Edges)> = const { Cell::new((Face::Figtree, Edges::Sharp)) };
}

/// Choose the letters of every text on this thread.
pub fn set_letters(face: Face, edges: Edges) {
    LETTERS.with(|l| l.set((face, edges)));
}

pub(crate) fn face() -> Face {
    LETTERS.with(Cell::get).0
}

pub(crate) fn edges() -> Edges {
    LETTERS.with(Cell::get).1
}

pub(crate) fn face_of(font: Font) -> Face {
    if let Font::Of(face) = font { face } else { face() }
}

/// The style a text is really set in, with the weight and the size its letters ask for.
fn resolved(style: TextStyle) -> TextStyle {
    let style = TextStyle { weight: effective_weight(style.weight), ..style };
    if matches!(style.font, Font::Math | Font::Code) { return style; }
    let scale = match face_of(style.font) {
        Face::Figtree => 1.0,
        Face::Geist => GEIST_SCALE,
        face @ Face::Installed(_) => engine().map_or(1.0, |e| e.face(face).scale),
    };
    if scale == 1.0 { return style; }
    TextStyle { size: style.size * scale, line: style.line / scale, ..style }
}

/// Set how much the weight of text is shifted (-100 for Thin, 0 for Normal, +100 for Bold).
pub fn set_weight_shift(delta: i32) {
    WEIGHT_SHIFT.with(|w| w.set(delta));
}

/// Drop the layouts of private text when the editor closes.
pub fn forget_text(text:&str) {
    TEXT_CACHE.with(|c|{
        let mut cache=c.borrow_mut();
        if let Some(entries)=cache.shapes.remove(text){cache.total_shapes-=entries.len();}
    });
}

/// The size on the side of Rust, without the memory inside DirectWrite.
pub fn cache_bytes() -> usize {
    TEXT_CACHE.with_borrow(|c| {
        c.formats.capacity() * size_of::<(FormatKey, IDWriteTextFormat3)>()
            + c.shapes.capacity() * size_of::<(String, Vec<CachedShape>)>()
            + c.shapes.iter().map(|(k, v)| k.capacity() + v.capacity() * size_of::<CachedShape>()).sum::<usize>()
    })
}

pub fn weight_shift() -> i32 {
    WEIGHT_SHIFT.with(Cell::get)
}

/// Shift the weight of the text and keep it between 300 and 800.
pub fn effective_weight(weight: u32) -> u32 {
    let delta = weight_shift();
    if delta == 0 {
        weight
    } else {
        (weight as i32 + delta).clamp(300, 800) as u32
    }
}

/// Drop the text layouts that were not used for `age`, and return how many were dropped. Each one takes about 37 KB.
pub(crate) fn forget_unused(age: Duration) -> usize {
    TEXT_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        let before = cache.total_shapes;
        cache.shapes.retain(|_, v| {
            v.retain(|e| e.used_at.elapsed() < age);
            !v.is_empty()
        });
        cache.total_shapes = cache.shapes.values().map(Vec::len).sum();
        before - cache.total_shapes
    })
}

/// The Unicode range of the Vietnamese `@font-face` in `docs/mockup/index.html`.
const VIETNAMESE_RANGES: &[DWRITE_UNICODE_RANGE] = &[
    DWRITE_UNICODE_RANGE { first: 0x0102, last: 0x0103 },
    DWRITE_UNICODE_RANGE { first: 0x0110, last: 0x0111 },
    DWRITE_UNICODE_RANGE { first: 0x0128, last: 0x0129 },
    DWRITE_UNICODE_RANGE { first: 0x0168, last: 0x0169 },
    DWRITE_UNICODE_RANGE { first: 0x01A0, last: 0x01A1 },
    DWRITE_UNICODE_RANGE { first: 0x01AF, last: 0x01B0 },
    DWRITE_UNICODE_RANGE { first: 0x0300, last: 0x0301 },
    DWRITE_UNICODE_RANGE { first: 0x0303, last: 0x0304 },
    DWRITE_UNICODE_RANGE { first: 0x0308, last: 0x0309 },
    DWRITE_UNICODE_RANGE { first: 0x0323, last: 0x0323 },
    DWRITE_UNICODE_RANGE { first: 0x0329, last: 0x0329 },
    DWRITE_UNICODE_RANGE { first: 0x1EA0, last: 0x1EF9 },
    DWRITE_UNICODE_RANGE { first: 0x20AB, last: 0x20AB },
];

const ALL_UNICODE: &[DWRITE_UNICODE_RANGE] = &[DWRITE_UNICODE_RANGE {
    first: 0x0000,
    last: 0x10_FFFF,
}];

// SAFETY: Its name is kept for good, and the interfaces of a shared DirectWrite factory work from any thread.
unsafe impl Send for FaceData {}
// SAFETY: As above, and nothing in it changes after it was made.
unsafe impl Sync for FaceData {}

struct FaceData {
    family: PCWSTR,
    collection: IDWriteFontCollection,
    fallback: IDWriteFontFallback,
    /// Its natural height and baseline for each em.
    natural_height_em: f32,
    natural_baseline_em: f32,
    /// The share of the size at which lines take the same room as in Figtree.
    scale: f32,
}

/// The families of the system that were asked for, kept for good: few are ever chosen, and layouts point at them.
static INSTALLED: RwLock<Vec<(String, &'static FaceData)>> = RwLock::new(Vec::new());

struct TextEngine {
    factory: IDWriteFactory6,
    _loader: IDWriteInMemoryFontFileLoader,
    figtree: FaceData,
    geist: FaceData,
    vietnamese: IDWriteFontCollection,
    tabular_typography: IDWriteTypography,
    rendering_params: IDWriteRenderingParams,
}

impl TextEngine {
    fn face(&self, face: Face) -> &FaceData {
        match face {
            Face::Figtree => &self.figtree,
            Face::Geist => &self.geist,
            Face::Installed(at) => INSTALLED.read().ok().and_then(|list| Some(list.get(usize::from(at))?.1)).unwrap_or(&self.figtree),
        }
    }
}

// SAFETY: IDWriteFactory6 is made with DWRITE_FACTORY_TYPE_SHARED, and nothing in the TextEngine changes after it was
// set up, so the OnceLock can share it safely between threads.
unsafe impl Send for TextEngine {}
// SAFETY: As above: only reads the thread-safe COM interfaces of DirectWrite at the same time.
unsafe impl Sync for TextEngine {}

static ENGINE: OnceLock<TextEngine> = OnceLock::new();

/// The result of shaping some text, to measure its layout and draw it.
pub struct ShapedText {
    pub layout: IDWriteTextLayout,
    pub width: f32,
    pub height: f32,
    pub trimmed: bool,
    pub lines: u32,
}

fn build_font_collection(
    factory: &IDWriteFactory6,
    loader: &IDWriteInMemoryFontFileLoader,
    bytes: &'static [u8],
) -> windows::core::Result<IDWriteFontCollection2> {
    let base: IDWriteFactory = factory.cast()?;
    // SAFETY: `bytes` lives for the whole process ('static), and ownerObject = None lets DirectWrite look after its own
    // copy.
    let font_file = unsafe {
        loader.CreateInMemoryFontFileReference(
            &base,
            bytes.as_ptr() as *const c_void,
            bytes.len() as u32,
            None,
        )?
    };
    let f5: IDWriteFactory5 = factory.cast()?;
    // SAFETY: Makes a font set from a valid font file that was just loaded.
    unsafe {
        let builder = f5.CreateFontSetBuilder()?;
        builder.AddFontFile(&font_file)?;
        let font_set = builder.CreateFontSet()?;
        factory.CreateFontCollectionFromFontSet(&font_set, DWRITE_FONT_FAMILY_MODEL_TYPOGRAPHIC)
    }
}

/// One set of letters, with what stands in for the signs it does not have. `scale` is its size beside Figtree.
fn make_face(factory: &IDWriteFactory6, collection: IDWriteFontCollection, vietnamese: &IDWriteFontCollection, family: PCWSTR, scale: f32) -> windows::core::Result<FaceData> {
    // SAFETY: The fallback order: Hanken for Vietnamese -> the current font -> Segoe UI Variable / Segoe UI -> the
    // system (emoji, CJK, Arabic).
    let fallback = unsafe {
        let fb = factory.CreateFontFallbackBuilder()?;
        let hanken = [HANKEN_FAMILY.as_ptr()];
        let latin = [family.as_ptr()];
        fb.AddMapping(
            VIETNAMESE_RANGES,
            &hanken,
            vietnamese,
            LOCALE_VI,
            PCWSTR::null(),
            1.0,
        )?;
        fb.AddMapping(
            ALL_UNICODE,
            &latin,
            &collection,
            LOCALE_VI,
            PCWSTR::null(),
            1.0,
        )?;
        let segoe = [SEGOE_VAR_FAMILY.as_ptr(), SEGOE_UI_FAMILY.as_ptr()];
        fb.AddMapping(ALL_UNICODE, &segoe, None, LOCALE_VI, PCWSTR::null(), 1.0)?;
        let sys = factory.GetSystemFontFallback()?;
        fb.AddMappings(&sys)?;
        fb.CreateFontFallback()?
    };

    // SAFETY: Measures the natural height and baseline of the font with a sample layout on a valid factory.
    let (natural_height_em, natural_baseline_em) = unsafe {
        let axes = [DWRITE_FONT_AXIS_VALUE {
            axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT,
            value: 500.0,
        }];
        let probe_fmt = factory.CreateTextFormat(
            family,
            &collection,
            &axes,
            100.0,
            LOCALE_VI,
        )?;
        let sample = [b'H' as u16, b'g' as u16];
        let probe = factory.CreateTextLayout(&sample, &probe_fmt, 1000.0, 1000.0)?;
        let mut lm = [DWRITE_LINE_METRICS::default(); 2];
        let mut count = 0u32;
        if probe.GetLineMetrics(Some(&mut lm), &mut count).is_ok() && count >= 1 && lm[0].height > 0.0
        {
            (lm[0].height / 100.0, lm[0].baseline / 100.0)
        } else {
            (1.30, 1.00)
        }
    };
    Ok(FaceData { family, collection, fallback, natural_height_em, natural_baseline_em, scale })
}

fn init_engine() -> windows::core::Result<TextEngine> {
    // SAFETY: Makes a shared IDWriteFactory6 (safe for several threads).
    let factory: IDWriteFactory6 = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
    let f5: IDWriteFactory5 = factory.cast()?;
    // SAFETY: Makes and registers the InMemoryFontFileLoader, which lives in the OnceLock for good.
    let loader = unsafe {
        let l = f5.CreateInMemoryFontFileLoader()?;
        factory.RegisterFontFileLoader(&l)?;
        l
    };

    let vietnamese_collection: IDWriteFontCollection =
        build_font_collection(&factory, &loader, HANKEN_VIETNAMESE_TTF)?.cast()?;

    // SAFETY: Turns on digits of equal width (`tnum`) for the clock and numbers.
    let tabular_typography = unsafe {
        let typo = factory.CreateTypography()?;
        typo.AddFontFeature(DWRITE_FONT_FEATURE {
            nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
            parameter: 1,
        })?;
        typo
    };

    // SAFETY: Grayscale text settings that make white text on a dark background sharper.
    let rendering_params: IDWriteRenderingParams = unsafe {
        let f3: IDWriteFactory3 = factory.cast()?;
        let p3 = f3.CreateCustomRenderingParams(
            1.8,
            1.0,
            1.0,
            0.0,
            DWRITE_PIXEL_GEOMETRY_FLAT,
            DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC,
            DWRITE_GRID_FIT_MODE_DEFAULT,
        )?;
        p3.cast()?
    };

    let figtree = make_face(&factory, build_font_collection(&factory, &loader, FIGTREE_TTF)?.cast()?, &vietnamese_collection, FIGTREE_FAMILY, 1.0)?;
    let geist = make_face(&factory, build_font_collection(&factory, &loader, GEIST_TTF)?.cast()?, &vietnamese_collection, GEIST_FAMILY, GEIST_SCALE)?;

    Ok(TextEngine {
        factory,
        _loader: loader,
        figtree,
        geist,
        vietnamese: vietnamese_collection,
        tabular_typography,
        rendering_params,
    })
}

/// The widest a family of the system is set beside Figtree, and the smallest it is made to get there.
const INSTALLED_SCALE: (f32, f32) = (0.8, 1.0);

fn system_fonts(factory: &IDWriteFactory6, fresh: bool) -> windows::core::Result<IDWriteFontCollection> {
    // SAFETY: Only asks a valid factory for the fonts of the system.
    unsafe { factory.GetSystemFontCollection(fresh, DWRITE_FONT_FAMILY_MODEL_TYPOGRAPHIC)?.cast() }
}

fn installed_face(name: &str) -> Option<FaceData> {
    let eng = engine().ok()?;
    let fonts = system_fonts(&eng.factory, true).ok()?;
    let family = HSTRING::from(name);
    let (mut at, mut exists) = (0, windows::core::BOOL(0));
    // SAFETY: `family` ends in a zero and lives through the call, and both places to write to are valid.
    unsafe { fonts.FindFamilyName(&family, &mut at, &mut exists).ok()? };
    if !exists.as_bool() { return None; }
    // The family is kept for good, like the face it belongs to.
    let family = PCWSTR(Box::leak(Box::new(family)).as_ptr());
    let width = |family, collection: &IDWriteFontCollection| {
        let sample: Vec<u16> = "Settings and notifications 0123456789".encode_utf16().collect();
        let axes = [DWRITE_FONT_AXIS_VALUE { axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT, value: 600.0 }];
        // SAFETY: Measures one line with a valid factory, family and collection.
        unsafe {
            let format = eng.factory.CreateTextFormat(family, collection, &axes, 100.0, LOCALE_VI)?;
            Ok::<_, windows::core::Error>(metrics(&eng.factory.CreateTextLayout(&sample, &format, MAX_DW_DIM, 1000.0)?.cast()?).width)
        }
    };
    let (own, ours) = (width(family, &fonts).ok()?, width(eng.figtree.family, &eng.figtree.collection).ok()?);
    let scale = (ours / own.max(1.0)).clamp(INSTALLED_SCALE.0, INSTALLED_SCALE.1);
    make_face(&eng.factory, fonts, &eng.vietnamese, family, scale).ok()
}

/// The names of all families of the system that can write words, in the order of the alphabet.
pub fn installed_families() -> Vec<String> {
    let read = || -> windows::core::Result<Vec<String>> {
        let fonts = system_fonts(&engine()?.factory, true)?;
        let mut names = vec![];
        // SAFETY: Only reads the fonts of the collection, each with an index below its count.
        unsafe {
            for i in 0..fonts.GetFontFamilyCount() {
                let Ok(family) = fonts.GetFontFamily(i) else { continue };
                let letters = family
                    .GetFirstMatchingFont(DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)
                    .is_ok_and(|f| !f.IsSymbolFont().as_bool() && ['A', 'g', '0'].iter().all(|&c| f.HasCharacter(c as u32).is_ok_and(|has| has.as_bool())));
                if letters && let Some(name) = family_name(&family) { names.push(name); }
            }
        }
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup();
        Ok(names)
    };
    read().unwrap_or_default()
}

/// The English name of a family, which every version of Windows knows it by.
fn family_name(family: &IDWriteFontFamily) -> Option<String> {
    // SAFETY: Reads one name into a buffer with room for it and for the zero at its end.
    unsafe {
        let names = family.GetFamilyNames().ok()?;
        let (mut at, mut exists) = (0, windows::core::BOOL(0));
        let _ = names.FindLocaleName(w!("en-us"), &mut at, &mut exists);
        if !exists.as_bool() { at = 0; }
        let mut name = vec![0; names.GetStringLength(at).ok()? as usize + 1];
        names.GetString(at, &mut name).ok()?;
        name.pop();
        // A name that starts with @ is the same font, turned for text from top to bottom.
        String::from_utf16(&name).ok().filter(|n| !n.is_empty() && !n.starts_with('@'))
    }
}

pub(crate) fn ensure_ready() -> windows::core::Result<()> {
    let _ = engine()?;
    Ok(())
}

pub(crate) fn rendering_params() -> Option<IDWriteRenderingParams> {
    engine().ok().map(|e| e.rendering_params.clone())
}

pub(crate) fn factory() -> windows::core::Result<IDWriteFactory3> {
    engine()?.factory.cast()
}

fn engine() -> windows::core::Result<&'static TextEngine> {
    if let Some(e) = ENGINE.get() {
        return Ok(e);
    }
    let created = init_engine()?;
    let _ = ENGINE.set(created);
    Ok(ENGINE.get().expect("TextEngine vừa được khởi tạo"))
}

/// Join separate accents with their letters.
pub(crate) fn joined(s: &str) -> String {
    String::from_utf16_lossy(&to_nfc_utf16(s, false))
}

fn to_nfc_utf16(s: &str, single_line: bool) -> Vec<u16> {
    let src: Vec<u16> = if single_line && s.contains(['\n', '\r']) {
        s.chars()
            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
            .collect::<String>()
            .encode_utf16()
            .collect()
    } else {
        s.encode_utf16().collect()
    };
    if src.is_empty() {
        return src;
    }
    // SAFETY: Estimates the size of the output buffer for NFC.
    let est = unsafe { NormalizeString(NormalizationC, &src, None) };
    if est <= 0 {
        return src;
    }
    let mut cap = est as usize + 8;
    for _ in 0..4 {
        let mut dst = vec![0u16; cap];
        // SAFETY: `src` and `dst` are valid UTF-16 slices in local memory.
        let written = unsafe { NormalizeString(NormalizationC, &src, Some(&mut dst)) };
        if written > 0 {
            dst.truncate(written as usize);
            return dst;
        }
        let err = windows::core::Error::from_thread();
        if err.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() {
            cap = (written.unsigned_abs() as usize).max(cap * 2);
            continue;
        }
        break;
    }
    src
}

fn make_format(
    eng: &TextEngine,
    style: TextStyle,
    wrap: bool,
    with_ellipsis: bool,
) -> windows::core::Result<(IDWriteTextFormat3, [DWRITE_FONT_AXIS_VALUE; 1], f32)> {
    let weight = (style.weight as f32).clamp(100.0, 900.0);
    let axes = [DWRITE_FONT_AXIS_VALUE {
        axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT,
        value: weight,
    }];
    let face = eng.face(face_of(style.font));
    let line_h = (style.size * style.line).max(1.0);
    let nat_h = style.size * face.natural_height_em;
    let nat_b = style.size * face.natural_baseline_em;
    let baseline = (nat_b + (line_h - nat_h) * 0.5).clamp(0.0, line_h);

    // SAFETY: Makes a TextFormat3 with the chosen font, the even line height of the CSS and the font fallback.
    let format3 = unsafe {
        let fmt = eng.factory.CreateTextFormat(
            face.family,
            &face.collection,
            &axes,
            style.size.max(1.0),
            LOCALE_VI,
        )?;
        fmt.SetWordWrapping(if wrap {
            DWRITE_WORD_WRAPPING_WRAP
        } else {
            DWRITE_WORD_WRAPPING_NO_WRAP
        })?;
        let spacing = DWRITE_LINE_SPACING {
            method: DWRITE_LINE_SPACING_METHOD_UNIFORM,
            height: line_h,
            baseline,
            leadingBefore: 0.0,
            fontLineGapUsage: DWRITE_FONT_LINE_GAP_USAGE_DEFAULT,
        };
        fmt.SetLineSpacing(&spacing)?;
        if with_ellipsis {
            let ellipsis = eng.factory.CreateEllipsisTrimmingSign(&fmt)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            fmt.SetTrimming(&trimming, &ellipsis)?;
        }
        fmt.SetFontFallback(&eng.face(face_of(style.font)).fallback)?;
        fmt
    };
    Ok((format3, axes, line_h))
}

fn han_locale() -> Option<PCWSTR> {
    Some(match pilune_core::lang::code() {
        "zh-cn" => w!("zh-Hans"),
        "zh-tw" => w!("zh-Hant"),
        "ja" => w!("ja"),
        "ko" => w!("ko"),
        _ => return None,
    })
}

/// Chinese and Japanese share code points but not shapes, and Windows picks the font by locale.
/// Text with kana is Japanese and keeps the default.
fn han_runs(utf16: &[u16]) -> Vec<(usize, usize)> {
    if utf16.iter().any(|c| matches!(c, 0x3040..=0x30ff)) {
        return Vec::new();
    }
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (i, c) in utf16.iter().enumerate() {
        if matches!(c, 0x2e80..=0x9fff | 0xf900..=0xfaff | 0xff00..=0xffef) {
            match runs.last_mut() {
                Some(run) if run.1 == i => run.1 = i + 1,
                _ => runs.push((i, i + 1)),
            }
        }
    }
    runs
}

fn make_layout(
    eng: &TextEngine,
    utf16: &[u16],
    format3: &IDWriteTextFormat3,
    axes: &[DWRITE_FONT_AXIS_VALUE; 1],
    style: TextStyle,
    dw_max_w: f32,
) -> windows::core::Result<IDWriteTextLayout> {
    #[cfg(feature = "measure")]
    let _span = crate::measure::span("DirectWrite");
    // SAFETY: Makes a valid IDWriteTextLayout from the format3 that was set up, with its weight, tnum and letter
    // spacing.
    unsafe {
        let layout = eng
            .factory
            .CreateTextLayout(utf16, format3, dw_max_w, MAX_DW_DIM)?;
        let range = DWRITE_TEXT_RANGE {
            startPosition: 0,
            length: utf16.len() as u32,
        };
        if range.length > 0 {
            let spacing = style.spacing;
            match style.font {
                Font::Math | Font::Code => {
                    let fonts = eng
                        .factory
                        .GetSystemFontCollection(false, DWRITE_FONT_FAMILY_MODEL_TYPOGRAPHIC)?;
                    layout.SetFontCollection(&fonts, range)?;
                    layout.SetFontFamilyName(
                        if style.font == Font::Math {
                            w!("Cambria Math")
                        } else {
                            w!("Consolas")
                        },
                        range,
                    )?;
                }
                Font::Italic => {
                    layout.SetFontStyle(windows::Win32::Graphics::DirectWrite::DWRITE_FONT_STYLE_ITALIC, range)?
                }
                Font::Normal | Font::Of(_) => {}
            }
            // Geist has two shapes of the 1. The wide one is for numbers that stand alone, and looks odd among words.
            let words = || char::decode_utf16(utf16.iter().copied()).any(|c| c.is_ok_and(char::is_alphabetic));
            if face_of(style.font) != Face::Geist || !words() { layout.SetTypography(&eng.tabular_typography, range)?; }
            if style.strikethrough {
                layout.SetStrikethrough(true, range)?;
            }
            if let Ok(layout4) = layout.cast::<IDWriteTextLayout4>() {
                let _ = layout4.SetFontAxisValues(axes, range);
            }
            if let Ok(layout2) = layout.cast::<IDWriteTextLayout2>() {
                layout2.SetFontFallback(&eng.face(face_of(style.font)).fallback)?;
            }
            if let Some(locale) = han_locale() {
                for (start, end) in han_runs(utf16) {
                    layout.SetLocaleName(locale, DWRITE_TEXT_RANGE { startPosition: start as u32, length: (end - start) as u32 })?;
                }
            }
            if spacing.abs() > 1e-4
                && let Ok(layout1) = layout.cast::<IDWriteTextLayout1>()
            {
                layout1.SetCharacterSpacing(0.0, spacing, 0.0, range)?;
            }
        }
        Ok(layout)
    }
}

fn metrics(layout: &IDWriteTextLayout) -> DWRITE_TEXT_METRICS {
    let mut m = DWRITE_TEXT_METRICS::default();
    // SAFETY: `layout` is valid and `m` is a valid place to write to.
    unsafe {
        let _ = layout.GetMetrics(&mut m);
    }
    m
}

fn line_metrics(layout: &IDWriteTextLayout, expected: u32) -> Vec<DWRITE_LINE_METRICS> {
    let mut buf = vec![DWRITE_LINE_METRICS::default(); expected.max(1) as usize];
    let mut actual = 0u32;
    // SAFETY: `layout` is valid. When buf is too small it is allocated again with `actual`.
    unsafe {
        if layout.GetLineMetrics(Some(&mut buf), &mut actual).is_err() && actual > 0 {
            buf.resize(actual as usize, DWRITE_LINE_METRICS::default());
            let _ = layout.GetLineMetrics(Some(&mut buf), &mut actual);
        }
    }
    buf.truncate(actual as usize);
    buf
}

fn snap_utf16_boundary(utf16: &[u16], mut idx: usize) -> usize {
    idx = idx.min(utf16.len());
    // Do not cut between the two halves of a UTF-16 surrogate pair.
    while idx > 0 && utf16.get(idx).is_some_and(|c| (0xDC00..=0xDFFF).contains(c)) {
        idx -= 1;
    }
    idx
}

/// Make the DirectWrite layout of a text with `style` within the width `max_w` (from the cache when it is there).
pub fn shape(s: &str, style: TextStyle, max_w: f32) -> windows::core::Result<ShapedText> {
    let style = resolved(style);
    let dw_max_w = if max_w.is_finite() {
        max_w.clamp(0.0, MAX_DW_DIM)
    } else {
        MAX_DW_DIM
    };
    let skey = StyleKey::from_style(style);

    if let Some(hit) = TEXT_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        cache.find_mut(s, skey, dw_max_w).map(|e| {
            let width = if e.trimmed && max_w.is_finite() {
                max_w.max(0.0)
            } else {
                e.width
            };
            ShapedText {
                layout: e.layout.clone(),
                width,
                height: e.height,
                trimmed: e.trimmed,
                lines: e.lines,
            }
        })
    }) {
        return Ok(hit);
    }

    let shaped = shape_uncached(s, style, max_w, dw_max_w)?;
    TEXT_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        let tick = cache.next_tick();
        cache.insert(
            s,
            CachedShape {
                style: skey,
                dw_max_w,
                layout: shaped.layout.clone(),
                width: shaped.width,
                height: shaped.height,
                trimmed: shaped.trimmed,
                lines: shaped.lines,
                last_used: tick,
                used_at: Instant::now(),
            },
        );
    });
    Ok(shaped)
}

/// Measure `(width, height)` quickly from the cache, without cloning the `IDWriteTextLayout`.
pub(crate) fn measure(s: &str, style: TextStyle, max_w: f32) -> windows::core::Result<(f32, f32)> {
    let style = resolved(style);
    let dw_max_w = if max_w.is_finite() {
        max_w.clamp(0.0, MAX_DW_DIM)
    } else {
        MAX_DW_DIM
    };
    let skey = StyleKey::from_style(style);

    if let Some(hit) = TEXT_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        cache.find_mut(s, skey, dw_max_w).map(|e| {
            let width = if e.trimmed && max_w.is_finite() {
                max_w.max(0.0)
            } else {
                e.width
            };
            (width, e.height)
        })
    }) {
        return Ok(hit);
    }

    let shaped = shape_uncached(s, style, max_w, dw_max_w)?;
    let out = (shaped.width, shaped.height);
    TEXT_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        let tick = cache.next_tick();
        cache.insert(
            s,
            CachedShape {
                style: skey,
                dw_max_w,
                layout: shaped.layout,
                width: shaped.width,
                height: shaped.height,
                trimmed: shaped.trimmed,
                lines: shaped.lines,
                last_used: tick,
                used_at: Instant::now(),
            },
        );
    });
    Ok(out)
}

/// The horizontal place (DIP) of the caret at the character `char_idx` (counted in `char`).
pub(crate) fn caret_x(s: &str, style: TextStyle, max_w: f32, char_idx: usize) -> f32 {
    caret_xy(s, style, max_w, char_idx).0
}

pub(crate) fn caret_xy(s: &str, style: TextStyle, max_w: f32, char_idx: usize) -> (f32, f32) {
    if s.is_empty() || char_idx == 0 {
        return (0.0, 0.0);
    }
    let Ok(shaped) = shape(s, style, max_w) else {
        return (0.0, 0.0);
    };
    let prefix: String = s.chars().take(char_idx).collect();
    let utf16_pos = to_nfc_utf16(&prefix, style.lines == 1).len() as u32;
    let mut px = 0.0f32;
    let mut py = 0.0f32;
    let mut hm = DWRITE_HIT_TEST_METRICS::default();
    // SAFETY: `shaped.layout` is valid, and the output pointers point to valid local variables.
    let ok = unsafe {
        shaped
            .layout
            .HitTestTextPosition(utf16_pos, false, &mut px, &mut py, &mut hm)
            .is_ok()
    };
    if ok { (px, py) } else { (shaped.width, 0.0) }
}

/// Measure each character of a line: returns `(x, width)` for each `char` in `s`.
pub(crate) fn char_slots(s: &str, style: TextStyle, max_w: f32) -> Vec<(f32, f32)> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::with_capacity(chars.len());
    let mut prev_x = 0.0f32;
    for i in 0..chars.len() {
        let next_x = caret_x(s, style, max_w, i + 1);
        out.push((prev_x, (next_x - prev_x).max(0.0)));
        prev_x = next_x;
    }
    out
}

/// Find the index of the `char` nearest to the place `x` (DIP) in a text box with one line.
pub(crate) fn char_index_at_x(s: &str, style: TextStyle, max_w: f32, x: f32) -> usize {
    if s.is_empty() || x <= 0.0 {
        return 0;
    }
    let len = s.chars().count();
    let mut prev_x = 0.0f32;
    for i in 0..len {
        let next_x = caret_x(s, style, max_w, i + 1);
        if x < (prev_x + next_x) * 0.5 {
            return i;
        }
        prev_x = next_x;
    }
    len
}

fn cached_format(
    eng: &TextEngine,
    style: TextStyle,
    wrap: bool,
    with_ellipsis: bool,
) -> windows::core::Result<(IDWriteTextFormat3, [DWRITE_FONT_AXIS_VALUE; 1], f32)> {
    let weight = (style.weight as f32).clamp(100.0, 900.0);
    let axes = [DWRITE_FONT_AXIS_VALUE {
        axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT,
        value: weight,
    }];
    let line_h = (style.size * style.line).max(1.0);
    let fkey = FormatKey {
        face: face_of(style.font),
        size_bits: style.size.to_bits(),
        weight: style.weight,
        line_bits: style.line.to_bits(),
        wrap,
        with_ellipsis,
    };
    if let Some(fmt) = TEXT_CACHE.with(|c| c.borrow().formats.get(&fkey).cloned()) {
        return Ok((fmt, axes, line_h));
    }
    let (fmt, axes, line_h) = make_format(eng, style, wrap, with_ellipsis)?;
    TEXT_CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        if cache.formats.len() >= FORMAT_CACHE_MAX {
            cache.formats.clear();
        }
        cache.formats.insert(fkey, fmt.clone());
    });
    Ok((fmt, axes, line_h))
}

fn shape_uncached(
    s: &str,
    style: TextStyle,
    max_w: f32,
    dw_max_w: f32,
) -> windows::core::Result<ShapedText> {
    let eng = engine()?;
    let single_line = style.lines == 1;
    let utf16 = to_nfc_utf16(s, single_line);
    let (format3, axes, line_h) = cached_format(eng, style, !single_line, single_line)?;
    let mut layout = make_layout(eng, &utf16, &format3, &axes, style, dw_max_w)?;

    if utf16.is_empty() {
        return Ok(ShapedText {
            layout,
            width: 0.0,
            height: line_h,
            trimmed: false,
            lines: 1,
        });
    }

    let mut m = metrics(&layout);
    let mut trimmed = false;

    if single_line {
        let lines = line_metrics(&layout, m.lineCount);
        trimmed = lines.first().is_some_and(|l| l.isTrimmed.as_bool());
        let width = if trimmed && max_w.is_finite() {
            max_w.max(0.0)
        } else {
            m.width
        };
        return Ok(ShapedText {
            layout,
            width,
            height: line_h,
            trimmed,
            lines: 1,
        });
    }

    // Several lines with a limit: with more than `style.lines`, the end of the last line is cut with an ellipsis.
    if style.lines > 0 && m.lineCount > style.lines {
        trimmed = true;
        let lines = line_metrics(&layout, m.lineCount);
        let limit = style.lines as usize;
        let prefix: usize = lines.iter().take(limit.saturating_sub(1)).map(|l| l.length as usize).sum();
        let hi_raw: usize = lines.iter().take(limit).map(|l| l.length as usize).sum();
        let mut lo = prefix.min(utf16.len());
        let mut hi = hi_raw.min(utf16.len());
        let mut best = lo;

        while lo <= hi {
            // `mid` must not move back with the place of the cut, or the search range would stop getting smaller at an
            // emoji.
            let mid = lo + (hi - lo) / 2;
            let mut trimmed_end = snap_utf16_boundary(&utf16, mid);
            while trimmed_end > prefix && utf16[trimmed_end - 1] == b' ' as u16 {
                trimmed_end -= 1;
            }
            let mut cand = Vec::with_capacity(trimmed_end + 1);
            cand.extend_from_slice(&utf16[..trimmed_end]);
            cand.push(0x2026); // '…'
            let test = make_layout(eng, &cand, &format3, &axes, style, dw_max_w)?;
            let tm = metrics(&test);
            if tm.lineCount <= style.lines && tm.width <= dw_max_w + 0.5 {
                best = trimmed_end;
                lo = mid + 1;
            } else if mid == 0 {
                break;
            } else {
                hi = mid - 1;
            }
        }

        let mut final_buf = Vec::with_capacity(best + 1);
        final_buf.extend_from_slice(&utf16[..best]);
        final_buf.push(0x2026);
        layout = make_layout(eng, &final_buf, &format3, &axes, style, dw_max_w)?;
        m = metrics(&layout);
    }

    let line_count = if style.lines > 0 {
        m.lineCount.clamp(1, style.lines)
    } else {
        m.lineCount.max(1)
    };
    let width = if trimmed && max_w.is_finite() {
        max_w.max(0.0)
    } else {
        m.width
    };
    Ok(ShapedText {
        layout,
        width,
        height: line_count as f32 * line_h,
        trimmed,
        lines: line_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_installed_family_can_be_used() {
        let names = installed_families();
        assert!(names.len() > 20, "{names:?}");
        assert!(names.iter().any(|n| n == "Segoe UI") && !names.iter().any(|n| n == "Wingdings"), "{names:?}");
        let style = TextStyle::exact(14.0, 600);
        let figtree = measure("Settings and sound", style, f32::INFINITY).unwrap();
        let start = Instant::now();
        for name in &names {
            let face = Face::named(name).unwrap_or_else(|| panic!("{name} is listed"));
            let own = measure("Settings and sound", TextStyle { font: Font::Of(face), ..style }, f32::INFINITY).unwrap();
            // No line gets higher, and hardly any gets wider than in the font the app is laid out for.
            assert!((own.1 - figtree.1).abs() < 0.01 && own.0 > 0.0 && own.0 < figtree.0 * 1.5, "{name}: {own:?} beside {figtree:?}");
        }
        println!("{} families in {:?}", names.len(), start.elapsed());
        assert_eq!(Face::named("segoe ui"), Face::named("Segoe UI"));
        assert_eq!(Face::named("No such font at all"), None);
        // The whole app in it, and back again.
        set_letters(Face::named("Segoe UI").unwrap(), Edges::Soft);
        let segoe = measure("Settings and sound", style, f32::INFINITY).unwrap();
        set_letters(Face::Figtree, Edges::Sharp);
        assert!((segoe.0 - figtree.0).abs() > 0.1);
        assert_eq!(measure("Settings and sound", style, f32::INFINITY).unwrap(), figtree);
    }

    #[test]
    fn long_text_with_emoji_is_cut_without_hanging() {
        // Every way a surrogate pair can be off, so the cut falls in the middle of an emoji.
        for pad in 0..6 {
            for text in ["🚀".repeat(80), "tên 🚀 ".repeat(40)] {
                let (send, done) = std::sync::mpsc::channel();
                let text = format!("{}{text}", "a".repeat(pad));
                std::thread::spawn(move || {
                    let t = shape(&text, TextStyle { lines: 2, ..TextStyle::new(12.0, 500) }, 95.0).unwrap();
                    _ = send.send((t.lines, t.trimmed));
                });
                let got = done.recv_timeout(std::time::Duration::from_secs(5));
                assert_eq!(got, Ok((2, true)), "lệch {pad}");
            }
        }
    }

    #[test]
    fn long_title_is_cut_to_fit() {
        let s = "Sửa lỗi đăng nhập khi phiên hết hạn ".repeat(9);
        let t = shape(&s, TextStyle::new(14.5, 600), 440.0).unwrap();
        assert!(t.trimmed);
        assert_eq!(t.lines, 1);
        assert!((t.width - 440.0).abs() < 0.01);
    }

    #[test]
    fn vietnamese_variable_weights_differ() {
        let light = shape("Chào buổi chiều, Hào", TextStyle::new(20.0, 400), 400.0).unwrap();
        let bold = shape("Chào buổi chiều, Hào", TextStyle::new(20.0, 700), 400.0).unwrap();
        assert!(bold.width > light.width);
    }

    #[test]
    fn unused_text_is_forgotten() {
        let st = TextStyle::new(14.0, 500);
        measure("Chữ của một thẻ đã đóng", st, 300.0).unwrap();
        assert_eq!(forget_unused(Duration::from_secs(60)), 0, "vừa dùng thì còn giữ");
        assert_eq!(forget_unused(Duration::ZERO), 1);
        assert_eq!(TEXT_CACHE.with(|c| c.borrow().total_shapes), 0);
    }

    #[test]
    fn cache_is_bounded_and_matches_exact_metrics() {
        let st = TextStyle::new(14.0, 500);
        let first = measure("Đo chữ lặp lại nhiều lần", st, 300.0).unwrap();
        let second = measure("Đo chữ lặp lại nhiều lần", st, 300.0).unwrap();
        assert_eq!(first, second);

        for i in 0..(SHAPE_CACHE_MAX + 120) {
            let s = format!("Mục kiểm thử bộ nhớ đệm số {i}");
            let _ = measure(&s, st, 300.0).unwrap();
        }
        let total = TEXT_CACHE.with(|c| c.borrow().total_shapes);
        assert!(
            total <= SHAPE_CACHE_MAX,
            "bộ nhớ đệm chữ không được vượt quá {SHAPE_CACHE_MAX} mục, thực tế: {total}"
        );
    }

    #[test]
    fn weight_shift_clamps_to_300_800_and_changes_shaped_width() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                set_weight_shift(0);
            }
        }
        let _reset = Reset;

        set_weight_shift(-100);
        assert_eq!(effective_weight(300), 300);
        assert_eq!(effective_weight(400), 300);
        assert_eq!(effective_weight(500), 400);
        assert_eq!(effective_weight(600), 500);
        let thin = shape("Chào buổi chiều, Hào", TextStyle::new(20.0, 500), 400.0).unwrap();

        set_weight_shift(0);
        assert_eq!(effective_weight(500), 500);
        let normal = shape("Chào buổi chiều, Hào", TextStyle::new(20.0, 500), 400.0).unwrap();

        set_weight_shift(100);
        assert_eq!(effective_weight(500), 600);
        assert_eq!(effective_weight(700), 800);
        assert_eq!(effective_weight(800), 800);
        let bold = shape("Chào buổi chiều, Hào", TextStyle::new(20.0, 500), 400.0).unwrap();

        assert!(thin.width < normal.width && normal.width < bold.width);
    }
}

#[test]
fn only_chinese_text_gets_chinese_shapes() {
    let runs = |s: &str| han_runs(&s.encode_utf16().collect::<Vec<_>>());
    assert_eq!(runs("Pilune 设置, 5 小时"), [(7, 9), (13, 15)]);
    assert_eq!(runs("Cài đặt"), []);
    assert_eq!(runs("日本語の直骨"), []);
}
