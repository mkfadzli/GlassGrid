//! Draws container items: icon (or placeholder), two-line label, hover and drop marker.
use gg_core::Rect;
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{IDWriteTextFormat, DWRITE_MEASURING_MODE_NATURAL};

pub const ICON_DIP: f32 = 48.0;
const ICON_TOP_DIP: f32 = 6.0;
const LABEL_GAP_DIP: f32 = 4.0;

pub struct ItemView<'a> {
    /// Cell rectangle in window pixels (already scrolled).
    pub cell: Rect,
    pub label: &'a str,
    pub icon: Option<&'a ID2D1Bitmap1>,
    /// Target missing (deleted file, unplugged drive): drawn faded.
    pub dim: bool,
    pub hover: bool,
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
}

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

fn draw_text(
    dc: &ID2D1DeviceContext,
    s: &str,
    fmt: &IDWriteTextFormat,
    r: D2D_RECT_F,
    alpha: f32,
) -> Result<()> {
    let wide: Vec<u16> = s.encode_utf16().collect();
    // SAFETY: inside BeginDraw; buffers live for the calls.
    unsafe {
        // A faint shadow keeps labels readable over bright wallpapers.
        let shadow = dc.CreateSolidColorBrush(&color(0.0, 0.0, 0.0, 0.55 * alpha), None)?;
        let fg = dc.CreateSolidColorBrush(&color(1.0, 1.0, 1.0, 0.94 * alpha), None)?;
        let o = 1.0;
        dc.DrawText(
            &wide,
            fmt,
            &rf(r.left + o, r.top + o, r.right + o, r.bottom + o),
            &shadow,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
        dc.DrawText(
            &wide,
            fmt,
            &r,
            &fg,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
    Ok(())
}

/// Draw the item layer. Must be called between BeginDraw and EndDraw.
pub fn draw(
    dc: &ID2D1DeviceContext,
    f: &ItemsFrame,
    label_fmt: &IDWriteTextFormat,
    hint_fmt: &IDWriteTextFormat,
) -> Result<()> {
    let s = f.scale;
    // SAFETY: inside BeginDraw; the clip is pushed and popped within this function.
    unsafe {
        dc.PushAxisAlignedClip(&rect_f(f.clip), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        let drawn = (|| -> Result<()> {
            if let (Some(h), true) = (f.empty_hint, f.views.is_empty()) {
                draw_text(dc, h, hint_fmt, rect_f(f.clip), 0.7)?;
            }
            let hover = dc.CreateSolidColorBrush(&color(1.0, 1.0, 1.0, 0.10), None)?;
            let placeholder = dc.CreateSolidColorBrush(&color(1.0, 1.0, 1.0, 0.14), None)?;
            for v in f.views {
                let c = v.cell;
                if c.bottom() < f.clip.y || c.y > f.clip.bottom() {
                    continue;
                }
                let (l, t, r, b) = (c.x as f32, c.y as f32, c.right() as f32, c.bottom() as f32);
                if v.hover {
                    let p = 2.0 * s;
                    dc.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: rf(l + p, t + p, r - p, b - p),
                            radiusX: 6.0 * s,
                            radiusY: 6.0 * s,
                        },
                        &hover,
                    );
                }
                let icon = (ICON_DIP * s).round();
                let ix = (l + (c.w as f32 - icon) / 2.0).round();
                let iy = (t + ICON_TOP_DIP * s).round();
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
                let label = rf(
                    l + 3.0 * s,
                    iy + icon + LABEL_GAP_DIP * s,
                    r - 3.0 * s,
                    b - 2.0 * s,
                );
                draw_text(dc, v.label, label_fmt, label, alpha)?;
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
