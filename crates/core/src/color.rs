//! Colors, and the set of colors taken from the wallpaper.

use std::sync::Arc;

use crate::data::{Bitmap, Pic};
use crate::look::{Corners, GlassTune, Look, Material, clamp_accent, clamp_bg};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    /// 0 is transparent, 1 is solid.
    pub a: f32,
}

impl Color {
    pub const fn rgb(hex: u32) -> Self {
        Self { r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8, a: 1.0 }
    }
    pub const fn alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }
}

pub const WHITE: Color = Color::rgb(0xffffff);
/// Secondary text.
pub const MUTED: Color = WHITE.alpha(0.7);
pub const BLACK: Color = Color::rgb(0x000000);
/// The background of tiles in the main panel, and of small tiles in a card.
pub const TILE: Color = WHITE.alpha(0.085);
pub const TILE2: Color = WHITE.alpha(0.07);
/// These four colors are only used to tell a state.
pub const OK: Color = Color::rgb(0x3fd07c);
pub const WARN: Color = Color::rgb(0xffa22e);
pub const BAD: Color = Color::rgb(0xff6259);
pub const INFO: Color = Color::rgb(0x4aa8ff);

/// The surface colors that follow from the theme and the material. With the default theme `From the wallpaper`, every
/// color is the same to the pixel as before there were themes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    pub light: bool,
    /// The bottom color of the gradient for the pill, the main panel, cards, the Control Center, Start and Alt+Tab.
    pub bottom: Color,
    /// The bottom color of the gradient for the Settings and Task Manager windows.
    pub window_bottom: Color,
    /// The background of right-click menus, the color picker magnifier and floating toolbars.
    pub menu: Color,
    /// The background of the tiles that preview a minimized window.
    pub shot: Color,
    /// The background of the body of the pill/panel in the Notch shape.
    pub notch: Color,
    /// The background of the bar strip in the Notch shape when it does not use the wallpaper.
    pub notch_strip: Color,
    /// Show the blurred `backdrop` picture of the wallpaper on the main panel.
    pub panel_backdrop: bool,
    /// The layer over `backdrop` with more of the theme color (`From the wallpaper, vivid`).
    pub rich_scrim: bool,
    /// The background material that is in effect.
    pub material: Material,
    /// The three values of the Frosted glass material.
    pub glass: GlassTune,
    /// How round the corners of frames are.
    pub corners: Corners,
    /// A thin 1 px outline around the bar, pill, panels, cards and menus.
    pub thin_border: bool,
    /// How strong the colour of the wallpaper is in percent. 100 for themes that do not take their colour from it.
    pub strength: u8,
    /// One colour instead of a gradient from top to bottom.
    pub flat: bool,
    /// `true` when the background the user chose was too light and was made darker to keep the contrast of white text.
    pub darkened: bool,
}

impl Surface {
    /// Exactly the original values, for the default theme `From the wallpaper`.
    pub const WALLPAPER_DEFAULT: Self = Self {
        light: false,
        bottom: BLACK,
        window_bottom: Color::rgb(0x0a0a0a),
        menu: Color::rgb(0x26262a),
        shot: Color::rgb(0x111111),
        notch: BLACK,
        notch_strip: BLACK.alpha(0.525),
        panel_backdrop: true,
        rich_scrim: false,
        material: Material::Wallpaper,
        glass: GlassTune { blur: 60, opacity: 65, tint: 50 },
        corners: Corners::Medium,
        thin_border: false,
        strength: 100,
        flat: false,
        darkened: false,
    };
}

/// The colors of one screen, worked out from the wallpaper of that same screen with the chosen theme on top.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// The accent color (`--ac`).
    pub accent: Color,
    /// The light accent color for the bar (`--acl`): 58% accent mixed with white.
    pub accent_light: Color,
    /// The color of cards at their top edge (`--t1`) and the darkest background (`--t2`).
    pub top: Color,
    pub deep: Color,
    /// The wallpaper made small and blurred, for the background of the main panel.
    pub backdrop: Option<Pic>,
    /// The background of the Notch strip at the top and bottom edge, see [`strip`]. `None` when the wallpaper is one
    /// color or was not read yet.
    pub strip: Option<[Pic; 2]>,
    /// The wallpaper made very small, for the cluster in the left corner. `None` while it was not read yet.
    pub thumb: Option<Pic>,
    /// The surface colors and settings of the current theme.
    pub surface: Surface,
}

const FALLBACK_ACCENT: Color = Color::rgb(0x8ab4ff);
const FALLBACK_TOP: Color = Color::rgb(0x202020);
const FALLBACK_DEEP: Color = Color::rgb(0x101010);

/// Work out the colors from a BGRA wallpaper (premultiplied alpha). A gray or empty picture uses `#8ab4ff` on a dark
/// gray background.
pub fn theme(bgra: &Bitmap, backdrop: Option<Pic>) -> Theme {
    let fallback = || Theme {
        accent: FALLBACK_ACCENT,
        accent_light: mix_white(FALLBACK_ACCENT, 0.58),
        top: FALLBACK_TOP,
        deep: FALLBACK_DEEP,
        backdrop: backdrop.clone(),
        strip: None,
        thumb: None,
        surface: Surface::WALLPAPER_DEFAULT,
    };

    let Some(expected) = (bgra.w as usize).checked_mul(bgra.h as usize).and_then(|n| n.checked_mul(4)) else {
        return fallback();
    };
    if bgra.w == 0 || bgra.h == 0 || bgra.px.len() < expected {
        return fallback();
    }

    // Sample a grid of at most 32×18 and group it into 18 ranges of hue (20° each).
    const BINS: usize = 18;
    let sw = bgra.w.min(32);
    let sh = bgra.h.min(18);
    let mut bins = [(0.0f32, 0.0f32, 0.0f32, 0.0f32); BINS]; // (count, cos, sin, sum of the saturation)
    let mut opaque = 0u32;
    let mut chromatic = 0u32;

    for iy in 0..sh {
        let y = ((iy as u64 * bgra.h as u64 + bgra.h as u64 / 2) / sh as u64).min(bgra.h as u64 - 1) as usize;
        for ix in 0..sw {
            let x = ((ix as u64 * bgra.w as u64 + bgra.w as u64 / 2) / sw as u64).min(bgra.w as u64 - 1) as usize;
            let i = (y * bgra.w as usize + x) * 4;
            let (mut b, mut g, mut r, a) = (bgra.px[i], bgra.px[i + 1], bgra.px[i + 2], bgra.px[i + 3]);
            if a == 0 {
                continue;
            }
            if a < 255 {
                let a16 = u16::from(a);
                r = ((u16::from(r) * 255) / a16).min(255) as u8;
                g = ((u16::from(g) * 255) / a16).min(255) as u8;
                b = ((u16::from(b) * 255) / a16).min(255) as u8;
            }
            opaque += 1;

            let chroma = r.max(g).max(b) - r.min(g).min(b);
            let (h, s, l) = rgb_to_hsl(r, g, b);
            if chroma < 10 || !(0.06..=0.94).contains(&l) {
                continue;
            }
            chromatic += 1;
            let bi = ((h / (360.0 / BINS as f32)) as usize) % BINS;
            let rad = h.to_radians();
            bins[bi].0 += 1.0;
            bins[bi].1 += rad.cos();
            bins[bi].2 += rad.sin();
            bins[bi].3 += s;
        }
    }

    // With less than 5% of clearly colored points it counts as a gray picture.
    if opaque == 0 || chromatic * 20 < opaque {
        return fallback();
    }

    let mut best = 0;
    let mut best_score = -1.0f32;
    for i in 0..BINS {
        let prev = (i + BINS - 1) % BINS;
        let next = (i + 1) % BINS;
        let score = bins[i].0 + 0.5 * bins[prev].0 + 0.5 * bins[next].0;
        if score > best_score {
            best_score = score;
            best = i;
        }
    }

    let prev = (best + BINS - 1) % BINS;
    let next = (best + 1) % BINS;
    let w = bins[best].0 + 0.5 * bins[prev].0 + 0.5 * bins[next].0;
    let sx = bins[best].1 + 0.5 * bins[prev].1 + 0.5 * bins[next].1;
    let sy = bins[best].2 + 0.5 * bins[prev].2 + 0.5 * bins[next].2;
    let s_sum = bins[best].3 + 0.5 * bins[prev].3 + 0.5 * bins[next].3;

    let hue = sy.atan2(sx).to_degrees().rem_euclid(360.0);
    let sat = ((s_sum / w) * 1.45).clamp(0.50, 0.60);
    let accent = hsl_to_color(hue, sat, 0.68);

    Theme {
        accent,
        accent_light: mix_white(accent, 0.58),
        top: hsl_to_color(hue, 0.43, 0.124),
        deep: hsl_to_color(hue, 0.42, 0.061),
        backdrop,
        strip: None,
        thumb: None,
        surface: Surface::WALLPAPER_DEFAULT,
    }
}

/// The strip behind the bar in the Notch shape: the top or bottom edge of the wallpaper, blurred, a little more vivid,
/// and just dark enough so white text is always easy to read, like the menu bar of macOS. The picture is only one pixel
/// high because the strip is blurred from top to bottom.
pub fn strip(b: &Bitmap) -> Option<[Pic; 2]> {
    let (w, h) = (b.w as usize, b.h as usize);
    if w == 0 || h == 0 || b.px.len() < w * h * 4 {
        return None;
    }
    // When the picture is taller than a 16:9 screen, Windows cuts the top and bottom evenly.
    let seen = h.min(w * 9 / 16).max(1);
    let (top, rows) = ((h - seen) / 2, (seen / 12).max(1));
    Some([top, top + seen - rows].map(|from| edge(b, from, rows)))
}

/// One edge of [`strip`]: merges `rows` rows, starting at row `top`.
fn edge(b: &Bitmap, top: usize, rows: usize) -> Pic {
    const N: usize = 60;
    // The lightest the background may be: white text has a contrast of at least 7:1.
    const BRIGHTEST: f32 = 0.10;
    let w = b.w as usize;
    let mut row: Vec<[f32; 3]> = (0..N)
        .map(|i| {
            let (from, to) = (i * w / N, ((i + 1) * w / N).max(i * w / N + 1));
            let mut sum = [0.0; 3];
            for p in (top..top + rows).flat_map(|y| (from..to).map(move |x| (y * w + x) * 4)) {
                (0..3).for_each(|c| sum[c] += f32::from(b.px[p + c]));
            }
            sum.map(|v| v / (rows * (to - from)) as f32 / 255.0)
        })
        .collect();
    // Three averaging passes look almost like a Gaussian blur and leave no vertical stripes.
    const BLUR: isize = 5;
    for _ in 0..3 {
        let near = |i: isize, c| (i - BLUR..=i + BLUR).map(|j| row[j.clamp(0, N as isize - 1) as usize][c]).sum::<f32>();
        row = (0..N as isize).map(|i| [0, 1, 2].map(|c| near(i, c) / (2 * BLUR + 1) as f32)).collect();
    }
    let px = row.into_iter().flat_map(|[blue, green, red]| {
        let gray = 0.114 * blue + 0.587 * green + 0.299 * red;
        let mut v = [blue, green, red].map(|c| (gray + (c - gray) * 1.4).clamp(0.0, 1.0) * 0.82);
        let light = 0.0722 * v[0].powf(2.2) + 0.7152 * v[1].powf(2.2) + 0.2126 * v[2].powf(2.2);
        if light > BRIGHTEST {
            let dim = (BRIGHTEST / light).powf(1.0 / 2.2);
            v = v.map(|c| c * dim);
        }
        let [blue, green, red] = v.map(|c| (c * 255.0).round() as u8);
        [blue, green, red, 255]
    });
    Pic(Arc::new(Bitmap { w: N as u32, h: 1, px: px.collect() }))
}

/// Read `#8ab4ff` or `8ab4ff`.
pub fn hex(s: &str) -> Option<Color> {
    let s = s.trim().trim_start_matches('#');
    (s.len() == 6).then(|| u32::from_str_radix(s, 16).ok()).flatten().map(Color::rgb)
}

impl Theme {
    pub(crate) fn tint_from_icon(&mut self, icon: &Theme) {
        if self.surface.light {
            self.accent = light_accent(mix_color(self.accent, icon.accent, 0.78));
            self.accent_light = self.accent;
            self.top = mix_color(self.top, paper(icon.top, 0.95), 0.75);
            self.deep = mix_color(self.deep, paper(icon.deep, 0.91), 0.72);
            self.surface.bottom = self.deep;
            self.surface.notch = self.top;
            self.surface.notch_strip = self.deep;
            return;
        }
        let top = adjust_chroma(icon.top, 1.65);
        let deep = adjust_chroma(icon.deep, 1.55);
        self.accent = mix_color(self.accent, icon.accent, 0.78);
        self.accent_light = mix_white(self.accent, 0.58);
        self.top = mix_color(self.top, top, 0.75);
        self.deep = mix_color(self.deep, deep, 0.72);
        self.surface.bottom = mix_color(self.surface.bottom, deep, 0.72);
        self.surface.notch = mix_color(self.surface.notch, top, 0.70);
        self.surface.notch_strip = mix_color(self.surface.notch_strip, top, 0.78);
        self.surface.rich_scrim = true;
        // The wallpaper strip has only one row of pixels. FadingBg keeps the detail and fades the colors.
        if let Some(edges) = &mut self.strip {
            for edge in edges {
                let mut px = edge.0.px.clone();
                for p in px.as_chunks_mut::<4>().0 {
                    for (v, tint) in p.iter_mut().zip([top.b, top.g, top.r]) {
                        *v = ((u16::from(*v) * 2 + u16::from(tint) * 3) / 5) as u8;
                    }
                }
                *edge = Pic(Arc::new(Bitmap { w: edge.0.w, h: edge.0.h, px }));
            }
        }
    }

    /// Without a gradient the bar, the pills and what opens from them have one colour from top to bottom.
    pub(crate) fn keep_flat(&mut self) {
        if self.surface.flat {
            let one = mix_color(self.top, self.deep, 0.5);
            (self.top, self.deep, self.surface.bottom) = (one, one, one);
        }
    }

    /// Put the theme and the background material on top of the original colors of this screen. The default theme `From
    /// the wallpaper` gives exactly the original back (0 pixels off).
    pub fn with(&self, look: &Look) -> Theme {
        if look.is_plain_wallpaper() {
            return Theme { surface: Surface::WALLPAPER_DEFAULT, ..self.clone() };
        }
        let mut out = self.clone();
        let mat = look.material;
        let strength = if look.wallpaper_base { look.wallpaper_strength } else { 100 };

        // 1. Work out the top/bottom background colors from the theme and the material.
        let (raw_top, raw_deep) = if look.wallpaper_base {
            let (base_top, base_deep) = (look.top.unwrap_or(self.top), look.deep.unwrap_or(self.deep));
            match mat {
                Material::WallpaperVivid => (boost_chroma(base_top, 1.65, 0.025), boost_chroma(base_deep, 1.65, 0.015)),
                _ => (base_top, base_deep),
            }
        } else if look.oled_pure {
            let base = BLACK;
            match mat {
                Material::WallpaperVivid => (mix_color(base, self.top, 0.22), mix_color(base, self.deep, 0.14)),
                _ => (base, base),
            }
        } else {
            let base_top = look.top.unwrap_or(self.top);
            let base_deep = look.deep.unwrap_or(self.deep);
            match mat {
                // Mix in a little of the wallpaper tone of each screen, but keep the hue of the theme.
                Material::Wallpaper => (mix_color(base_top, self.top, 0.06), mix_color(base_deep, self.deep, 0.06)),
                Material::WallpaperVivid => (
                    mix_color(base_top, boost_chroma(self.top, 1.4, 0.02), 0.24),
                    mix_color(base_deep, boost_chroma(self.deep, 1.4, 0.01), 0.24),
                ),
                _ => (base_top, base_deep),
            }
        };
        let strong = |c| if strength == 100 { c } else { wallpaper_tone(c, strength, look.light) };
        let (raw_top, raw_deep) = (strong(raw_top), strong(raw_deep));

        if look.light {
            let (top, deep, accent) = light_palette(raw_top, raw_deep, look.accent_override.or(look.accent).unwrap_or(self.accent));
            let photo = look.wallpaper_base && matches!(mat, Material::Wallpaper | Material::WallpaperVivid);
            out.top = top;
            out.deep = deep;
            out.accent = accent;
            out.accent_light = accent;
            out.strip = None;
            out.surface = Surface {
                light: true,
                bottom: deep,
                window_bottom: mix_color(deep, WHITE, 0.36),
                menu: mix_color(top, WHITE, 0.45),
                shot: paper(raw_deep, 0.86),
                notch: top,
                notch_strip: deep,
                panel_backdrop: photo,
                rich_scrim: photo,
                material: mat,
                glass: look.glass,
                corners: look.corners,
                thin_border: look.thin_border,
                strength,
                flat: look.flat,
                darkened: false,
            };
            out.keep_flat();
            return out;
        }

        // 2. Keep the background dark enough for white text >= 4.5:1 and secondary text >= 3:1.
        let (top, d_top) = clamp_bg(raw_top);
        let (deep, d_deep) = clamp_bg(raw_deep);
        let darkened = d_top || d_deep;

        // 3. The accent color: `[color] accent` wins over the one of the theme, with a contrast of >= 3:1 on the dark
        //    background.
        let chosen_accent = look.accent_override.or(look.accent);
        let accent = match chosen_accent {
            Some(c) => clamp_accent(c, top, deep),
            None => self.accent,
        };
        let accent_light = mix_white(accent, 0.58);

        // 4. The surface colors that follow.
        let use_wallpaper_photo = look.wallpaper_base && matches!(mat, Material::Wallpaper | Material::WallpaperVivid);
        let surface = if look.wallpaper_base && mat == Material::Wallpaper {
            Surface {
                corners: look.corners,
                thin_border: look.thin_border,
                strength,
                flat: look.flat,
                glass: look.glass,
                material: mat,
                darkened,
                ..Surface::WALLPAPER_DEFAULT
            }
        } else if look.oled_pure && mat != Material::WallpaperVivid {
            Surface {
                light: false,
                bottom: BLACK,
                window_bottom: BLACK,
                menu: Color::rgb(0x141417),
                shot: Color::rgb(0x09090b),
                notch: BLACK,
                notch_strip: BLACK,
                panel_backdrop: false,
                rich_scrim: false,
                material: mat,
                glass: look.glass,
                corners: look.corners,
                thin_border: look.thin_border,
                strength,
                flat: look.flat,
                darkened,
            }
        } else {
            let menu = clamp_bg(lift_surface(top, 0.055)).0;
            let bottom = if look.wallpaper_base && mat == Material::WallpaperVivid {
                mix_color(deep, BLACK, 0.35)
            } else {
                deep
            };
            let window_bottom = if look.wallpaper_base && mat == Material::FrostedGlass {
                Color::rgb(0x0a0a0a)
            } else {
                mix_color(deep, BLACK, 0.18)
            };
            Surface {
                light: false,
                bottom,
                window_bottom,
                menu,
                shot: mix_color(deep, BLACK, 0.25),
                notch: if look.wallpaper_base { BLACK } else { mix_color(deep, BLACK, 0.35) },
                notch_strip: if mat == Material::Solid { deep } else { deep.alpha(0.92) },
                panel_backdrop: use_wallpaper_photo,
                rich_scrim: look.wallpaper_base && mat == Material::WallpaperVivid,
                material: mat,
                glass: look.glass,
                corners: look.corners,
                thin_border: look.thin_border,
                strength,
                flat: look.flat,
                darkened,
            }
        };

        out.top = top;
        out.deep = deep;
        out.accent = accent;
        out.accent_light = accent_light;
        if !use_wallpaper_photo {
            out.strip = None;
        }
        out.surface = surface;
        out.keep_flat();
        out
    }
}

pub const LIGHT_INK: Color = Color::rgb(0x151b25);

pub fn light_palette(top: Color, deep: Color, accent: Color) -> (Color, Color, Color) {
    (paper(top, 0.964), paper(deep, 0.911), light_accent(accent))
}

fn paper(base: Color, level: f32) -> Color {
    let (h, s, _) = rgb_to_hsl(base.r, base.g, base.b);
    hsl_to_color(h, (s * 0.62).min(0.48), level)
}

fn light_accent(base: Color) -> Color {
    let (h, s, _) = rgb_to_hsl(base.r, base.g, base.b);
    let mut c = hsl_to_color(h, (s * 1.18).min(0.9), 0.36);
    while crate::look::luminance(c) > 0.10 {
        c = mix_color(c, BLACK, 0.08);
    }
    c
}

/// Mix two solid colors evenly: `w = 0` keeps `a`, `w = 1` becomes `b`.
pub fn mix_color(a: Color, b: Color, w: f32) -> Color {
    let w = w.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (f32::from(x) * (1.0 - w) + f32::from(y) * w).round().clamp(0.0, 255.0) as u8;
    Color { r: mix(a.r, b.r), g: mix(a.g, b.g), b: mix(a.b, b.b), a: 1.0 }
}

/// Adjust the saturation for frosted glass or the vivid material.
pub fn adjust_chroma(c: Color, factor: f32) -> Color {
    let (h, s, l) = rgb_to_hsl(c.r, c.g, c.b);
    hsl_to_color(h, (s * factor).clamp(0.0, 0.92), l).alpha(c.a)
}

fn boost_chroma(c: Color, sat_mul: f32, light_add: f32) -> Color {
    let (h, s, l) = rgb_to_hsl(c.r, c.g, c.b);
    hsl_to_color(h, (s * sat_mul).clamp(0.0, 0.85), (l + light_add).clamp(0.0, 0.4))
}

/// A colour of the wallpaper at `strength` percent: 0 has no colour left, 100 keeps it, 200 is rich and a bit brighter.
fn wallpaper_tone(c: Color, strength: u8, light: bool) -> Color {
    let f = f32::from(strength) / 100.0;
    if light {
        adjust_chroma(c, f)
    } else if f <= 1.0 {
        mix_color(BLACK, c, f)
    } else {
        let (h, s, l) = rgb_to_hsl(c.r, c.g, c.b);
        hsl_to_color(h, (s * (1.0 + 0.8 * (f - 1.0))).min(0.85), (l * (1.0 + 0.7 * (f - 1.0))).min(0.4))
    }
}

fn lift_surface(c: Color, delta_l: f32) -> Color {
    let (h, s, l) = rgb_to_hsl(c.r, c.g, c.b);
    hsl_to_color(h, s, (l + delta_l).clamp(0.0, 0.45))
}

fn mix_white(c: Color, weight: f32) -> Color {
    let mix = |v: u8| (v as f32 * weight + 255.0 * (1.0 - weight)).round().clamp(0.0, 255.0) as u8;
    Color { r: mix(c.r), g: mix(c.g), b: mix(c.b), a: 1.0 }
}

pub(crate) fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let d = mx - mn;
    let l = (mx + mn) * 0.5;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if (mx - r).abs() < f32::EPSILON {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if (mx - g).abs() < f32::EPSILON {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    ((h * 60.0).rem_euclid(360.0), s, l)
}

pub(crate) fn hsl_to_color(h: f32, s: f32, l: f32) -> Color {
    let h = h.rem_euclid(360.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c * 0.5;
    let (r, g, b) = match h as u32 {
        0..60 => (c, x, 0.0),
        60..120 => (x, c, 0.0),
        120..180 => (0.0, c, x),
        180..240 => (0.0, x, c),
        240..300 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let to_u8 = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    Color { r: to_u8(r), g: to_u8(g), b: to_u8(b), a: 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_surface_levels_keep_text_and_secondary_ink_readable() {
        use crate::look::{blend_over, contrast_ratio, load_catalog, PRESETS};
        let raw = theme(&Bitmap { w: 0, h: 0, px: vec![] }, None);
        let presets = PRESETS.iter().map(|p| (p.top, p.deep, p.accent));
        let store = load_catalog().into_iter().map(|e| (Some(e.top), Some(e.deep), Some(e.accent)));
        for (top, deep, accent) in presets.chain(store) {
            for light in [false, true] {
                let ink = if light { LIGHT_INK } else { WHITE };
                let t = raw.with(&Look { top, deep, accent, light, wallpaper_base: top.is_none(), ..Look::default() });
                let s = t.surface;
                for bg in [t.top, t.deep, s.bottom, s.window_bottom, s.menu, s.shot, s.notch, s.notch_strip] {
                    assert!(contrast_ratio(ink, bg) >= 4.5, "{ink:?} on {bg:?}");
                    assert!(contrast_ratio(blend_over(ink.alpha(0.7), bg), bg) >= 3.);
                }
            }
        }
    }

    #[test]
    fn the_notch_strip_keeps_white_text_readable_on_any_wallpaper() {
        for bgr in [[255u8, 255, 255], [175, 195, 160], [0, 0, 255], [20, 20, 20]] {
            let px = [bgr[0], bgr[1], bgr[2], 255].repeat(64 * 36);
            let [strip, _] = strip(&Bitmap { w: 64, h: 36, px }).unwrap();
            assert_eq!((strip.0.w, strip.0.h, strip.0.px.len()), (60, 1, 240));
            for p in strip.0.px.as_chunks::<4>().0 {
                let lin = |v: u8| (f32::from(v) / 255.0).powf(2.2);
                let light = 0.0722 * lin(p[0]) + 0.7152 * lin(p[1]) + 0.2126 * lin(p[2]);
                assert!(1.05 / (light + 0.05) >= 6.9, "{bgr:?} ra {p:?}");
                assert_eq!(p[3], 255);
            }
        }
        assert!(strip(&Bitmap { w: 0, h: 0, px: vec![] }).is_none());
    }

    #[test]
    fn each_edge_takes_its_own_side_of_the_wallpaper() {
        // The upper half is blue, the lower half red.
        let px = [[200u8, 0, 0, 255].repeat(64 * 18), [0, 0, 200, 255].repeat(64 * 18)].concat();
        let [top, bottom] = strip(&Bitmap { w: 64, h: 36, px }).unwrap();
        assert!(top.0.px[0] > top.0.px[2] && bottom.0.px[2] > bottom.0.px[0]);
    }

    #[test]
    fn theme_with_look_preserves_wallpaper_default_and_handles_two_monitors() {
        let px_blue = [210u8, 80, 20, 255].repeat(32 * 18);
        let px_warm = [20u8, 100, 210, 255].repeat(32 * 18);
        let t0 = theme(&Bitmap { w: 32, h: 18, px: px_blue }, None);
        let t1 = theme(&Bitmap { w: 32, h: 18, px: px_warm }, None);
        assert_ne!(t0.top, t1.top);
        assert_ne!(t0.accent, t1.accent);

        // The default theme From the wallpaper keeps 100% of the original colors on every screen.
        let def = Look::default();
        assert_eq!(t0.with(&def), t0);
        assert_eq!(t1.with(&def), t1);

        // Pure black: a #000000 background for OLED screens.
        let mut cfg = crate::config::Config::default();
        cfg.appearance.theme = crate::look::OLED_ID.into();
        let oled = t0.with(&Look::resolve(&cfg, &[]));
        assert_eq!((oled.top, oled.deep, oled.surface.bottom), (BLACK, BLACK, BLACK));
        assert!(!oled.surface.panel_backdrop);

        // `[color] accent` wins over the accent color of the theme.
        cfg.appearance.theme = "deep-tide".into();
        cfg.color.accent = "#ffaa33".into();
        let override_ac = t0.with(&Look::resolve(&cfg, &[]));
        assert_eq!(override_ac.accent, Color::rgb(0xffaa33));
        assert!(!override_ac.surface.darkened);

        // A glaring color gets darker by itself, sets the `darkened` flag, and the accent color still has a contrast of
        // >= 3:1.
        cfg.appearance.background_top = "#ffffff".into();
        let custom = t0.with(&Look::resolve(&cfg, &[]));
        assert!(custom.surface.darkened);
        assert!(crate::look::bg_contrast_ok(custom.top));
        assert!(crate::look::contrast_ratio(custom.accent, custom.top) >= 3.0);
    }
}
