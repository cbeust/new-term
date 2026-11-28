use std::cell::RefCell;

use vizia::vg;

struct CachedFonts {
    size_bits: u32,
    regular: vg::Font,
    bold: vg::Font,
    italic: vg::Font,
    bold_italic: vg::Font,
    cell_w: f32,
    cell_h: f32,
    baseline: f32,
}

/// Loaded monospace typeface family variants with a size-keyed font & metrics cache.
pub(crate) struct MonoFonts {
    regular: vg::Typeface,
    bold: vg::Typeface,
    italic: vg::Typeface,
    bold_italic: vg::Typeface,
    cache: RefCell<Option<CachedFonts>>,
}

impl MonoFonts {
    pub(crate) fn load() -> Self {
        let mgr = vg::FontMgr::default();
        let regular = find_mono_typeface(&mgr, vg::FontStyle::normal());
        let bold = find_mono_typeface(&mgr, vg::FontStyle::bold());
        let italic = find_mono_typeface(&mgr, vg::FontStyle::italic());
        let bold_italic = find_mono_typeface(&mgr, vg::FontStyle::bold_italic());
        Self {
            regular,
            bold,
            italic,
            bold_italic,
            cache: RefCell::new(None),
        }
    }

    pub(crate) fn fonts_for_size(
        &self,
        size_px: f32,
    ) -> (vg::Font, vg::Font, vg::Font, vg::Font, f32, f32, f32) {
        let size_bits = size_px.to_bits();
        if let Some(cached) = self.cache.borrow().as_ref()
            && cached.size_bits == size_bits
        {
            return (
                cached.regular.clone(),
                cached.bold.clone(),
                cached.italic.clone(),
                cached.bold_italic.clone(),
                cached.cell_w,
                cached.cell_h,
                cached.baseline,
            );
        }

        let regular = vg::Font::from_typeface(&self.regular, size_px);
        let bold = vg::Font::from_typeface(&self.bold, size_px);
        let italic = vg::Font::from_typeface(&self.italic, size_px);
        let bold_italic = vg::Font::from_typeface(&self.bold_italic, size_px);

        let (advance, _) = regular.measure_str("M", None);
        let (_, metrics) = regular.metrics();
        let cell_w = advance.max(1.0);
        let cell_h = (-metrics.ascent + metrics.descent + metrics.leading)
            .ceil()
            .max(1.0);
        let baseline = -metrics.ascent;

        *self.cache.borrow_mut() = Some(CachedFonts {
            size_bits,
            regular: regular.clone(),
            bold: bold.clone(),
            italic: italic.clone(),
            bold_italic: bold_italic.clone(),
            cell_w,
            cell_h,
            baseline,
        });

        (regular, bold, italic, bold_italic, cell_w, cell_h, baseline)
    }
}

fn find_mono_typeface(mgr: &vg::FontMgr, style: vg::FontStyle) -> vg::Typeface {
    let candidates = [
        "Consolas",
        "Cascadia Mono",
        "Cascadia Code",
        "Courier New",
        "DejaVu Sans Mono",
        "Menlo",
        "monospace",
    ];
    find_typeface_from_candidates(mgr, &candidates, style)
}

fn find_typeface_from_candidates(
    mgr: &vg::FontMgr,
    candidates: &[&str],
    style: vg::FontStyle,
) -> vg::Typeface {
    for family in candidates {
        if let Some(tf) = mgr.match_family_style(family, style) {
            return tf;
        }
    }
    mgr.match_family_style("", style)
        .or_else(|| mgr.legacy_make_typeface(None, style))
        .expect("system FontMgr should provide a fallback typeface")
}

struct CachedUiFont {
    size_bits: u32,
    font: vg::Font,
    line_h: f32,
    baseline: f32,
}

/// Loaded proportional sans-serif UI typeface with a size-keyed font & metrics cache.
pub(crate) struct UiFont {
    typeface: vg::Typeface,
    cache: RefCell<Option<CachedUiFont>>,
}

impl UiFont {
    pub(crate) fn load() -> Self {
        let mgr = vg::FontMgr::default();
        let candidates = [
            "Segoe UI",
            "Inter",
            "SF Pro Text",
            "Helvetica Neue",
            "Ubuntu",
            "Cantarell",
            "Liberation Sans",
            "DejaVu Sans",
            "Arial",
            "sans-serif",
        ];
        let typeface = find_typeface_from_candidates(&mgr, &candidates, vg::FontStyle::normal());
        Self {
            typeface,
            cache: RefCell::new(None),
        }
    }

    pub(crate) fn font_for_size(&self, size_px: f32) -> (vg::Font, f32, f32) {
        let size_bits = size_px.to_bits();
        if let Some(cached) = self.cache.borrow().as_ref()
            && cached.size_bits == size_bits
        {
            return (cached.font.clone(), cached.line_h, cached.baseline);
        }

        let font = vg::Font::from_typeface(&self.typeface, size_px);
        let (_, metrics) = font.metrics();
        let line_h = (-metrics.ascent + metrics.descent + metrics.leading)
            .ceil()
            .max(1.0);
        let baseline = -metrics.ascent;

        *self.cache.borrow_mut() = Some(CachedUiFont {
            size_bits,
            font: font.clone(),
            line_h,
            baseline,
        });

        (font, line_h, baseline)
    }
}
