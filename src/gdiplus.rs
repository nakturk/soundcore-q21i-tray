//! Safe, leak-free RAII wrappers around the Windows GDI+ Flat C API (`gdiplus.dll`).
//!
//! Keeps memory usage minimal by drawing directly into transient 32-bit DIB surfaces
//! without allocating any GPU/Direct3D context.

use windows_sys::Win32::Graphics::Gdi::HDC;
use windows_sys::Win32::Graphics::GdiPlus::{
    FillModeAlternate, FontStyleBold, FontStyleRegular, GdipAddPathArc, GdipClosePathFigure,
    GdipCreateFont, GdipCreateFontFamilyFromName, GdipCreateFromHDC, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipCreateStringFormat, GdipDeleteBrush, GdipDeleteFont,
    GdipDeleteFontFamily, GdipDeleteGraphics, GdipDeletePath, GdipDeletePen,
    GdipDeleteStringFormat, GdipDrawCurve2, GdipDrawEllipse, GdipDrawLine, GdipDrawPath,
    GdipDrawString, GdipFillEllipse, GdipFillPath, GdipFillRectangle, GdipGraphicsClear,
    GdipSetPenEndCap, GdipSetPenStartCap, GdipSetSmoothingMode, GdipSetStringFormatAlign,
    GdipSetStringFormatFlags, GdipSetStringFormatLineAlign, GdipSetStringFormatTrimming,
    GdipSetTextRenderingHint, GdiplusShutdown, GdiplusStartup, GdiplusStartupInput, GpBrush,
    GpFont, GpFontFamily, GpGraphics, GpPath, GpPen, PointF, GpSolidFill, GpStringFormat,
    LineCapRound, RectF, SmoothingModeHighQuality, StringAlignmentCenter, StringAlignmentFar,
    StringAlignmentNear, StringFormatFlagsNoWrap, StringTrimmingEllipsisCharacter,
    TextRenderingHintAntiAliasGridFit, UnitPixel,
};

use crate::config::to_wide_null;
use crate::theme::Argb;

/// Horizontal text alignment options for GDI+ string rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

/// Vertical text alignment options for GDI+ string rendering.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextVAlign {
    Top,
    Middle,
    Bottom,
}

/// Process-lifetime guard that initializes and cleanly shuts down GDI+.
pub struct GdiPlusGuard {
    token: usize,
}

impl GdiPlusGuard {
    /// Initializes the GDI+ subsystem once at process startup.
    pub fn init() -> Result<Self, i32> {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: 0,
            SuppressExternalCodecs: 0,
        };
        let mut token: usize = 0;
        // SAFETY: Standard GDI+ initialization with valid startup input struct.
        let status = unsafe { GdiplusStartup(&mut token, &input, std::ptr::null_mut()) };
        if status == 0 {
            Ok(Self { token })
        } else {
            Err(status)
        }
    }
}

impl Drop for GdiPlusGuard {
    fn drop(&mut self) {
        // SAFETY: Matches the successful `GdiplusStartup` token.
        unsafe {
            GdiplusShutdown(self.token);
        }
    }
}

/// Lightweight canvas wrapping a GDI+ `GpGraphics` bound to a Win32 `HDC`.
pub struct Canvas {
    graphics: *mut GpGraphics,
}

impl Canvas {
    /// Creates an anti-aliased GDI+ canvas targeting `hdc`.
    pub fn from_hdc(hdc: HDC) -> Option<Self> {
        let mut graphics: *mut GpGraphics = std::ptr::null_mut();
        // SAFETY: Valid HDC creates a GDI+ graphics object freed in `Drop`.
        let status = unsafe { GdipCreateFromHDC(hdc, &mut graphics) };
        if status != 0 || graphics.is_null() {
            return None;
        }
        unsafe {
            GdipSetSmoothingMode(graphics, SmoothingModeHighQuality);
            GdipSetTextRenderingHint(graphics, TextRenderingHintAntiAliasGridFit);
        }
        Some(Self { graphics })
    }

    /// Clears the entire canvas with a solid ARGB color (supports alpha = 0 for transparency).
    pub fn clear(&self, color: Argb) {
        unsafe {
            GdipGraphicsClear(self.graphics, color.0);
        }
    }

    /// Fills a sharp rectangle.
    pub fn fill_rect(&self, x: f32, y: f32, w: f32, h: f32, color: Argb) {
        let mut brush: *mut GpSolidFill = std::ptr::null_mut();
        unsafe {
            if GdipCreateSolidFill(color.0, &mut brush) == 0 && !brush.is_null() {
                GdipFillRectangle(self.graphics, brush as *mut GpBrush, x, y, w, h);
                GdipDeleteBrush(brush as *mut GpBrush);
            }
        }
    }

    /// Fills a rounded rectangle with corner radius `r`.
    pub fn fill_rounded_rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32, color: Argb) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let path = create_rounded_rect_path(x, y, w, h, r);
        if path.is_null() {
            return;
        }
        let mut brush: *mut GpSolidFill = std::ptr::null_mut();
        unsafe {
            if GdipCreateSolidFill(color.0, &mut brush) == 0 && !brush.is_null() {
                GdipFillPath(self.graphics, brush as *mut GpBrush, path);
                GdipDeleteBrush(brush as *mut GpBrush);
            }
            GdipDeletePath(path);
        }
    }

    /// Draws the outline of a rounded rectangle with corner radius `r` and stroke `width`.
    pub fn stroke_rounded_rect(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        color: Argb,
        width: f32,
    ) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let path = create_rounded_rect_path(x, y, w, h, r);
        if path.is_null() {
            return;
        }
        let mut pen: *mut GpPen = std::ptr::null_mut();
        unsafe {
            if GdipCreatePen1(color.0, width, UnitPixel, &mut pen) == 0 && !pen.is_null() {
                GdipDrawPath(self.graphics, pen, path);
                GdipDeletePen(pen);
            }
            GdipDeletePath(path);
        }
    }

    /// Fills an ellipse or circle inside the bounding box `(x, y, w, h)`.
    pub fn fill_ellipse(&self, x: f32, y: f32, w: f32, h: f32, color: Argb) {
        let mut brush: *mut GpSolidFill = std::ptr::null_mut();
        unsafe {
            if GdipCreateSolidFill(color.0, &mut brush) == 0 && !brush.is_null() {
                GdipFillEllipse(self.graphics, brush as *mut GpBrush, x, y, w, h);
                GdipDeleteBrush(brush as *mut GpBrush);
            }
        }
    }

    /// Strokes an ellipse or circle inside `(x, y, w, h)`.
    pub fn stroke_ellipse(&self, x: f32, y: f32, w: f32, h: f32, color: Argb, width: f32) {
        let mut pen: *mut GpPen = std::ptr::null_mut();
        unsafe {
            if GdipCreatePen1(color.0, width, UnitPixel, &mut pen) == 0 && !pen.is_null() {
                GdipDrawEllipse(self.graphics, pen, x, y, w, h);
                GdipDeletePen(pen);
            }
        }
    }

    /// Draws an anti-aliased line segment with rounded end caps.
    pub fn draw_line(&self, x1: f32, y1: f32, x2: f32, y2: f32, color: Argb, width: f32) {
        let mut pen: *mut GpPen = std::ptr::null_mut();
        unsafe {
            if GdipCreatePen1(color.0, width, UnitPixel, &mut pen) == 0 && !pen.is_null() {
                GdipSetPenStartCap(pen, LineCapRound);
                GdipSetPenEndCap(pen, LineCapRound);
                GdipDrawLine(self.graphics, pen, x1, y1, x2, y2);
                GdipDeletePen(pen);
            }
        }
    }

    /// Draws a smooth cardinal spline curve through a slice of `(x, y)` points (used for EQ curve).
    pub fn draw_smooth_curve(&self, points: &[(f32, f32)], color: Argb, width: f32, tension: f32) {
        if points.len() < 2 {
            return;
        }
        let gp_points: Vec<PointF> = points
            .iter()
            .map(|&(x, y)| PointF { X: x, Y: y })
            .collect();
        let mut pen: *mut GpPen = std::ptr::null_mut();
        unsafe {
            if GdipCreatePen1(color.0, width, UnitPixel, &mut pen) == 0 && !pen.is_null() {
                GdipSetPenStartCap(pen, LineCapRound);
                GdipSetPenEndCap(pen, LineCapRound);
                GdipDrawCurve2(
                    self.graphics,
                    pen,
                    gp_points.as_ptr(),
                    gp_points.len() as i32,
                    tension,
                );
                GdipDeletePen(pen);
            }
        }
    }

    /// Draws single-line clipped text with Segoe UI inside the given bounding rectangle.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &self,
        text: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        font_size_px: f32,
        bold: bool,
        color: Argb,
        align: TextAlign,
        valign: TextVAlign,
    ) {
        let family_name = to_wide_null("Segoe UI");
        let text_w: Vec<u16> = text.encode_utf16().collect();
        let mut family: *mut GpFontFamily = std::ptr::null_mut();
        let mut font: *mut GpFont = std::ptr::null_mut();
        let mut fmt: *mut GpStringFormat = std::ptr::null_mut();
        let mut brush: *mut GpSolidFill = std::ptr::null_mut();

        let style = if bold {
            FontStyleBold
        } else {
            FontStyleRegular
        };

        unsafe {
            if GdipCreateFontFamilyFromName(family_name.as_ptr(), std::ptr::null_mut(), &mut family)
                != 0
                || family.is_null()
            {
                return;
            }
            if GdipCreateFont(family, font_size_px, style, UnitPixel, &mut font) == 0
                && !font.is_null()
                && GdipCreateStringFormat(0, 0, &mut fmt) == 0
                && !fmt.is_null()
                && GdipCreateSolidFill(color.0, &mut brush) == 0
                && !brush.is_null()
            {
                let h_align = match align {
                    TextAlign::Left => StringAlignmentNear,
                    TextAlign::Center => StringAlignmentCenter,
                    TextAlign::Right => StringAlignmentFar,
                };
                let v_align = match valign {
                    TextVAlign::Top => StringAlignmentNear,
                    TextVAlign::Middle => StringAlignmentCenter,
                    TextVAlign::Bottom => StringAlignmentFar,
                };
                GdipSetStringFormatAlign(fmt, h_align);
                GdipSetStringFormatLineAlign(fmt, v_align);
                GdipSetStringFormatFlags(fmt, StringFormatFlagsNoWrap);
                GdipSetStringFormatTrimming(fmt, StringTrimmingEllipsisCharacter);

                let rect = RectF {
                    X: x,
                    Y: y,
                    Width: w,
                    Height: h,
                };
                GdipDrawString(
                    self.graphics,
                    text_w.as_ptr(),
                    text_w.len() as i32,
                    font,
                    &rect,
                    fmt,
                    brush as *mut GpBrush,
                );
            }

            if !brush.is_null() {
                GdipDeleteBrush(brush as *mut GpBrush);
            }
            if !fmt.is_null() {
                GdipDeleteStringFormat(fmt);
            }
            if !font.is_null() {
                GdipDeleteFont(font);
            }
            if !family.is_null() {
                GdipDeleteFontFamily(family);
            }
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: Always releases the GDI+ graphics handle created in `from_hdc`.
        unsafe {
            GdipDeleteGraphics(self.graphics);
        }
    }
}

/// Constructs a GDI+ `GpPath` describing a rounded rectangle. Caller must call `GdipDeletePath`.
fn create_rounded_rect_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> *mut GpPath {
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.5);
    let d = r * 2.0;
    let mut path: *mut GpPath = std::ptr::null_mut();
    unsafe {
        if GdipCreatePath(FillModeAlternate, &mut path) != 0 || path.is_null() {
            return std::ptr::null_mut();
        }
        GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
        GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
        GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
        GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
        GdipClosePathFigure(path);
    }
    path
}
