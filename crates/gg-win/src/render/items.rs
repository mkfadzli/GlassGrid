//! Draws container items: icon (or placeholder), hover and drop marker. Group boxes show names in
//! tooltips; folder boxes also draw them under each icon, like the desktop.
use gg_core::Rect;
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, D2D1_ANTIALIAS_MODE_ALIASED,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{IDWriteTextFormat, DWRITE_MEASURING_MODE_NATURAL};

pub struct ItemView<'a> {
    /// Cell rectangle in window pixels (already scrolled).
    pub cell: Rect,
    pub icon: Option<&'a ID2D1Bitmap1>,
    /// Target missing (deleted file, unplugged drive): drawn faded.
    pub dim: bool,
    pub hover: bool,
    /// Selected (folder boxes): the desktop's translucent blue highlight.
    pub selected: bool,
}

pub struct ItemsFrame<'a> {
    pub views: &'a [ItemView<'a>],
    /// Content area (window px): nothing is drawn outside it.
    pub clip: Rect,
    /// Insertion marker (window px), shown while something is dragged over the container.
    pub marker: Option<Rect>,
    /// Shown when the container is empty.
    pub empty_hint: Option<&'a str>,
    pub scale: f32,
    /// Icon edge (px), centred in each cell.
    pub icon: f32,
    /// The theme's text colour (RGB): hint text, hover and placeholder washes use it, so they
    /// stay visible on light themes.
    pub ink: [f32; 3],
    /// Names drawn under the icons (one per view), or `None` for icon-only cells.
    pub labels: Option<&'a [String]>,
    /// The box has keyboard focus: selection drawn blue; otherwise grey, like the desktop.
    pub active: bool,
    /// Selection rectangle being dragged (window px).
    pub band: Option<Rect>,
}

/// Labelled cells: space above the icon and between icon and name (DIP).
const LABEL_TOP_DIP: f32 = 3.0;
const LABEL_GAP_DIP: f32 = 2.0;

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn rf(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: l,
        top: t,
        right: r,
        bottom: b,
    }
}

fn rect_f(r: Rect) -> D2D_RECT_F {
    rf(r.x as f32, r.y as f32, r.right() as f32, r.bottom() as f32)
}

/// Text in `r`, clipped to it. The clip is an axis-aligned clip around both passes, not
/// `D2D1_DRAW_TEXT_OPTIONS_CLIP`: with the software rasterizer that option cost ~18 MB of private
/// memory for 40 labels (measured), the axis-aligned clip nothing measurable.
fn draw_text(
    dc: &ID2D1DeviceContext,
    s: &str,
    fmt: &IDWriteTextFormat,
    r: D2D_RECT_F,
    alpha: f32,
    ink: [f32; 3],
) -> Result<()> {
    let wide: Vec<u16> = s.encode_utf16().collect();
    // SAFETY: inside BeginDraw; buffers live for the calls; the clip is popped before returning.
    unsafe {
        dc.PushAxisAlignedClip(&r, D2D1_ANTIALIAS_MODE_ALIASED);
        let drawn = draw_text_passes(dc, &wide, fmt, r, alpha, ink);
        dc.PopAxisAlignedClip();
        drawn
    }
}

fn draw_text_passes(
    dc: &ID2D1DeviceContext,
    wide: &[u16],
    fmt: &IDWriteTextFormat,
    r: D2D_RECT_F,
    alpha: f32,
    ink: [f32; 3],
) -> Result<()> {
    // SAFETY: inside BeginDraw; buffers live for the calls.
    unsafe {
        // A faint shadow keeps light text readable over bright wallpapers (dark text needs none).
        if gg_core::luminance([ink[0], ink[1], ink[2], 1.0]) > 0.5 {
            let shadow = dc.CreateSolidColorBrush(&color(0.0, 0.0, 0.0, 0.55 * alpha), None)?;
            let o = 1.0;
            dc.DrawText(
                wide,
                fmt,
                &rf(r.left + o, r.top + o, r.right + o, r.bottom + o),
                &shadow,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        let fg = dc.CreateSolidColorBrush(&color(ink[0], ink[1], ink[2], 0.94 * alpha), None)?;
        dc.DrawText(
            wide,
            fmt,
            &r,
            &fg,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
    Ok(())
}

/// Draw the item layer. Must be called between BeginDraw and EndDraw.
pub fn draw(
    dc: &ID2D1DeviceContext,
    f: &ItemsFrame,
    hint_fmt: &IDWriteTextFormat,
    label_fmt: &IDWriteTextFormat,
) -> Result<()> {
    let s = f.scale;
    // SAFETY: inside BeginDraw; the clip is pushed and popped within this function.
    unsafe {
        dc.PushAxisAlignedClip(&rect_f(f.clip), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        let drawn = (|| -> Result<()> {
            if let (Some(h), true) = (f.empty_hint, f.views.is_empty()) {
                draw_text(dc, h, hint_fmt, rect_f(f.clip), 0.7, f.ink)?;
            }
            let [ir, ig, ib] = f.ink;
            let hover = dc.CreateSolidColorBrush(&color(ir, ig, ib, 0.10), None)?;
            let placeholder = dc.CreateSolidColorBrush(&color(ir, ig, ib, 0.14), None)?;
            let selected = if f.active {
                dc.CreateSolidColorBrush(&color(0.40, 0.62, 1.0, 0.32), None)?
            } else {
                dc.CreateSolidColorBrush(&color(ir, ig, ib, 0.18), None)?
            };
            for (i, v) in f.views.iter().enumerate() {
                let c = v.cell;
                if c.bottom() < f.clip.y || c.y > f.clip.bottom() {
                    continue;
                }
                let (l, t, r, b) = (c.x as f32, c.y as f32, c.right() as f32, c.bottom() as f32);
                if v.hover || v.selected {
                    let p = 2.0 * s;
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: rf(l + p, t + p, r - p, b - p),
                            radiusX: 6.0 * s,
                            radiusY: 6.0 * s,
                        },
                        if v.selected { &selected } else { &hover },
                    );
                }
                let icon = f.icon;
                let label = f.labels.and_then(|ls| ls.get(i));
                let ix = (l + (c.w as f32 - icon) / 2.0).round();
                let iy = match label {
                    // Labelled cell: icon near the top, name below (like the desktop).
                    Some(_) => (t + LABEL_TOP_DIP * s).round(),
                    None => (t + (c.h as f32 - icon) / 2.0).round(),
                };
                if let Some(name) = label {
                    let top = iy + icon + LABEL_GAP_DIP * s;
                    let alpha = if v.dim { 0.5 } else { 1.0 };
                    draw_text(
                        dc,
                        name,
                        label_fmt,
                        rf(l + 2.0 * s, top, r - 2.0 * s, b - 2.0 * s),
                        alpha,
                        f.ink,
                    )?;
                }
                let dest = rf(ix, iy, ix + icon, iy + icon);
                let alpha = if v.dim { 0.45 } else { 1.0 };
                match v.icon {
                    Some(bmp) => {
                        // Thumbnails can be non-square: fit inside the icon box, centred.
                        let sz = bmp.GetPixelSize();
                        let k = icon / sz.width.max(sz.height).max(1) as f32;
                        let (bw, bh) = (sz.width as f32 * k, sz.height as f32 * k);
                        let (bx, by) = (ix + (icon - bw) / 2.0, iy + (icon - bh) / 2.0);
                        dc.DrawBitmap(
                            bmp,
                            Some(&rf(bx, by, bx + bw, by + bh)),
                            alpha,
                            D2D1_INTERPOLATION_MODE_LINEAR,
                            None,
                            None,
                        );
                    }
                    None => dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: dest,
                            radiusX: 8.0 * s,
                            radiusY: 8.0 * s,
                        },
                        &placeholder,
                    ),
                }
            }
            if let Some(b) = f.band {
                let fill = dc.CreateSolidColorBrush(&color(0.40, 0.62, 1.0, 0.20), None)?;
                let edge = dc.CreateSolidColorBrush(&color(0.40, 0.62, 1.0, 0.85), None)?;
                dc.FillRectangle(&rect_f(b), &fill);
                dc.DrawRectangle(&rect_f(b), &edge, 1.0, None);
            }
            if let Some(m) = f.marker {
                let accent = dc.CreateSolidColorBrush(&color(0.55, 0.78, 1.0, 0.95), None)?;
                dc.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: rect_f(m),
                        radiusX: s,
                        radiusY: s,
                    },
                    &accent,
                );
            }
            Ok(())
        })();
        dc.PopAxisAlignedClip();
        drawn
    }
}
