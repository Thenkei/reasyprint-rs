//! Painting fragments onto PDF page surfaces.

use std::rc::Rc;

use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point, Size, Transform};
use krilla::num::NormalizedF32;
use krilla::paint::{Fill, FillRule, LineCap, Stroke, StrokeDash};
use krilla::surface::Surface;
use krilla::text::{GlyphId, KrillaGlyph};
use krilla_svg::{SurfaceExt, SvgSettings};

use crate::effects::{self, ShadowShape};
use crate::layout::{FragKind, Fragment, TextRun};
use crate::resources::{ImageData, Resources};
use crate::style::*;
use crate::tagging::{Layer, Tagger};

const KAPPA: f32 = 0.552_284_8;
const MAX_BACKGROUND_TILES: usize = 4096;
/// Stand-in for infinity on the axis a clip leaves free: beyond any page
/// (14400pt at most) and within the range every PDF consumer handles.
const UNBOUNDED: f32 = 16_000.0;

/// Which part of a box a paint call covers when the box spans several pages.
#[derive(Clone, Copy, Debug)]
pub struct Slice {
    /// Offset of the slice's top from the box's top.
    pub offset: f32,
    pub height: f32,
    pub first: bool,
    pub last: bool,
}

impl Slice {
    pub fn whole(height: f32) -> Slice {
        Slice {
            offset: 0.0,
            height,
            first: true,
            last: true,
        }
    }
}

fn fill(color: Color, opacity: f32) -> Fill {
    Fill {
        paint: rgb::Color::new(color.r, color.g, color.b).into(),
        opacity: NormalizedF32::new((color.a * opacity).clamp(0.0, 1.0))
            .unwrap_or(NormalizedF32::ONE),
        rule: FillRule::NonZero,
    }
}

/// Corner radii `(horizontal, vertical)` for top-left, top-right, bottom-right, bottom-left.
pub(crate) type Radii = [(f32, f32); 4];

pub(crate) fn resolve_radii(style: &Style, w: f32, h: f32, slice: &Slice) -> Radii {
    let mut radii = [(0.0f32, 0.0f32); 4];
    for (corner, (rh, rv)) in style.border_radius.iter().enumerate() {
        radii[corner] = (rh.or_zero(w).max(0.0), rv.or_zero(h).max(0.0));
    }
    // A box cut by a page break has square corners at the cut.
    if !slice.first {
        radii[0] = (0.0, 0.0);
        radii[1] = (0.0, 0.0);
    }
    if !slice.last {
        radii[2] = (0.0, 0.0);
        radii[3] = (0.0, 0.0);
    }
    // Scale down overlapping radii, as CSS Backgrounds requires.
    let mut factor = 1.0f32;
    let sides = [
        (radii[0].0 + radii[1].0, w),
        (radii[3].0 + radii[2].0, w),
        (radii[0].1 + radii[3].1, h),
        (radii[1].1 + radii[2].1, h),
    ];
    for (sum, side) in sides {
        if sum > side && sum > 0.0 {
            factor = factor.min(side / sum);
        }
    }
    if factor < 1.0 {
        for r in &mut radii {
            r.0 *= factor;
            r.1 *= factor;
        }
    }
    radii
}

fn has_radius(radii: &Radii) -> bool {
    radii.iter().any(|r| r.0 > 0.0 && r.1 > 0.0)
}

/// Appends a rounded rectangle as a closed subpath.
fn rounded_rect(pb: &mut PathBuilder, x: f32, y: f32, w: f32, h: f32, radii: &Radii) {
    let [tl, tr, br, bl] = *radii;
    pb.move_to(x + tl.0, y);
    pb.line_to(x + w - tr.0, y);
    if tr.0 > 0.0 && tr.1 > 0.0 {
        pb.cubic_to(
            x + w - tr.0 * (1.0 - KAPPA),
            y,
            x + w,
            y + tr.1 * (1.0 - KAPPA),
            x + w,
            y + tr.1,
        );
    }
    pb.line_to(x + w, y + h - br.1);
    if br.0 > 0.0 && br.1 > 0.0 {
        pb.cubic_to(
            x + w,
            y + h - br.1 * (1.0 - KAPPA),
            x + w - br.0 * (1.0 - KAPPA),
            y + h,
            x + w - br.0,
            y + h,
        );
    }
    pb.line_to(x + bl.0, y + h);
    if bl.0 > 0.0 && bl.1 > 0.0 {
        pb.cubic_to(
            x + bl.0 * (1.0 - KAPPA),
            y + h,
            x,
            y + h - bl.1 * (1.0 - KAPPA),
            x,
            y + h - bl.1,
        );
    }
    pb.line_to(x, y + tl.1);
    if tl.0 > 0.0 && tl.1 > 0.0 {
        pb.cubic_to(
            x,
            y + tl.1 * (1.0 - KAPPA),
            x + tl.0 * (1.0 - KAPPA),
            y,
            x + tl.0,
            y,
        );
    }
    pb.close();
}

/// Radii of the padding edge given the border widths `[top, right, bottom, left]`.
pub(crate) fn inner_radii(radii: &Radii, border: [f32; 4]) -> Radii {
    [
        (
            (radii[0].0 - border[LEFT]).max(0.0),
            (radii[0].1 - border[TOP]).max(0.0),
        ),
        (
            (radii[1].0 - border[RIGHT]).max(0.0),
            (radii[1].1 - border[TOP]).max(0.0),
        ),
        (
            (radii[2].0 - border[RIGHT]).max(0.0),
            (radii[2].1 - border[BOTTOM]).max(0.0),
        ),
        (
            (radii[3].0 - border[LEFT]).max(0.0),
            (radii[3].1 - border[BOTTOM]).max(0.0),
        ),
    ]
}

pub struct Painter<'s, 'd, 'r> {
    pub surface: &'s mut Surface<'d>,
    pub resources: &'r Resources,
    /// Number of surface states pushed by each open [`Painter::enter`] or
    /// [`Painter::clip`], innermost last, and whether it also pushed an
    /// entry on `alphas`.
    groups: Vec<(u8, bool)>,
    /// Tagged PDF only: the product of the enclosing opacities, applied to
    /// each draw call instead of to a group (see [`Painter::fade`]).
    alphas: Vec<f32>,
    /// Tagged PDF: marks every draw call as structure content or artifact.
    pub tags: Option<&'r mut Tagger>,
}

impl<'s, 'd, 'r> Painter<'s, 'd, 'r> {
    pub fn new(
        surface: &'s mut Surface<'d>,
        resources: &'r Resources,
        tags: Option<&'r mut Tagger>,
    ) -> Painter<'s, 'd, 'r> {
        Painter {
            surface,
            resources,
            groups: Vec::new(),
            alphas: Vec::new(),
            tags,
        }
    }
}

impl Painter<'_, '_, '_> {
    /// Paints a fragment and all its descendants at the given page position.
    pub fn tree(&mut self, frag: &Fragment<'_>, x: f32, y: f32) {
        let slice = Slice::whole(frag.h);
        let (group, clip) = (effects::has_group(frag), effects::has_clip(frag));
        if group {
            self.enter(frag, x, y);
        }
        self.fragment(frag, x, y, slice);
        if clip {
            self.clip(frag, x, y, slice);
        }
        for child in &frag.children {
            self.tree(child, x + child.x, y + child.y);
        }
        if clip {
            self.leave();
        }
        if group {
            self.leave();
        }
    }

    /// Opens the group holding a box and its descendants: what is painted
    /// until the matching [`Painter::leave`] is transformed by the box's
    /// `transform` and composited as a whole with its `opacity`.
    pub fn enter(&mut self, frag: &Fragment<'_>, x: f32, y: f32) {
        let mut pushed = 0;
        let mut opacity = frag.style.opacity;
        if effects::is_transformed(frag)
            && let Some(m) = effects::transform_matrix(&frag.style, x, y, frag.w, frag.h)
        {
            if (m[0] * m[3] - m[1] * m[2]).abs() > f32::EPSILON {
                self.surface
                    .push_transform(&Transform::from_row(m[0], m[1], m[2], m[3], m[4], m[5]));
                pushed += 1;
            } else {
                // A singular matrix (`scale(0)`) collapses the box: it is
                // not displayed (CSS Transforms 1 §6).
                opacity = 0.0;
            }
        }
        let mut faded = false;
        if opacity < 1.0 {
            if self.tags.is_some() {
                faded = self.fade(opacity);
            } else {
                // An isolated transparency group: overlapping descendants
                // do not show through each other (CSS Color 4 §4.2).
                self.surface.push_opacity(
                    NormalizedF32::new(opacity.clamp(0.0, 1.0)).unwrap_or(NormalizedF32::ZERO),
                );
                pushed += 1;
            }
        }
        self.groups.push((pushed, faded));
    }

    /// Tagged PDF: a transparency group is a form XObject, and the marked
    /// content of a structure tree cannot live inside one. The opacity is
    /// therefore applied to each draw call of the subtree, inside its own
    /// marked-content sequence. Descendants that overlap show through each
    /// other, which a group would prevent: hence the warning.
    fn fade(&mut self, opacity: f32) -> bool {
        if opacity > 0.0 {
            crate::diag::warn(
                "in a tagged PDF, `opacity` is applied to each element of the box \
                 rather than to the box as a group",
            );
        }
        let outer = self.alphas.last().copied().unwrap_or(1.0);
        self.alphas.push(outer * opacity.clamp(0.0, 1.0));
        true
    }

    /// Opens the clip a box's `overflow` applies to its descendants. `(x, y)`
    /// is the top-left of the slice of the box on this page.
    pub fn clip(&mut self, frag: &Fragment<'_>, x: f32, y: f32, slice: Slice) {
        let clip = effects::content_clip(&frag.style, x, y, frag.w, frag.h, &slice);
        let (x0, x1) = clip.x.unwrap_or((-UNBOUNDED, UNBOUNDED));
        let (y0, y1) = clip.y.unwrap_or((-UNBOUNDED, UNBOUNDED));
        let mut pb = PathBuilder::new();
        rounded_rect(&mut pb, x0, y0, x1 - x0, y1 - y0, &clip.radii);
        match pb.finish() {
            Some(path) => self.surface.push_clip_path(&path, &FillRule::NonZero),
            // No area to show the content in.
            None if self.tags.is_some() => {
                let faded = self.fade(0.0);
                self.groups.push((0, faded));
                return;
            }
            None => self.surface.push_opacity(NormalizedF32::ZERO),
        }
        self.groups.push((1, false));
    }

    /// Closes the innermost group opened by [`Painter::enter`] or [`Painter::clip`].
    pub fn leave(&mut self) {
        let (pushed, faded) = self.groups.pop().unwrap_or((0, false));
        for _ in 0..pushed {
            self.surface.pop();
        }
        if faded {
            self.alphas.pop();
        }
    }

    /// Paints one fragment (not its children). `(x, y)` is the top-left of
    /// the slice being painted.
    pub fn fragment(&mut self, frag: &Fragment<'_>, x: f32, y: f32, slice: Slice) {
        if !frag.style.visible {
            return;
        }
        match &frag.kind {
            FragKind::Box | FragKind::Table { .. } | FragKind::RowGroup | FragKind::Row => {
                if frag.style.has_decoration() {
                    self.marked(frag, false, x, y, |p| {
                        p.decoration(&frag.style, x, y, frag.w, frag.h, slice)
                    });
                }
            }
            FragKind::InlineBox { starts, ends } => {
                if frag.style.has_decoration() {
                    self.marked(frag, false, x, y, |p| {
                        p.inline_decoration(&frag.style, x, y, frag.w, frag.h, *starts, *ends)
                    });
                }
            }
            FragKind::Text(run) => self.marked(frag, true, x, y, |p| p.text(run, x, y, frag.w)),
            FragKind::Image(image) => {
                self.marked(frag, true, x, y, |p| p.image(image, x, y, frag.w, frag.h))
            }
            FragKind::Line { .. }
            | FragKind::Placeholder(_)
            | FragKind::RunningAnchor(_)
            | FragKind::Empty => {}
        }
    }

    /// Runs one draw call of `frag` under the tagger, when there is one: in
    /// the marked-content sequence a tagged PDF needs (structure content for
    /// the `content` of a leaf, an artifact for a box decoration), and with
    /// the element named to the validator. Sequences cannot nest, so this
    /// wraps whole draw calls and nothing below them.
    fn marked(
        &mut self,
        frag: &Fragment<'_>,
        content: bool,
        x: f32,
        y: f32,
        draw: impl FnOnce(&mut Self),
    ) {
        let opened = match self.tags.as_deref_mut() {
            Some(tags) => tags.start(self.surface, frag, content, x, y),
            None => false,
        };
        // See `fade`: only ever set with a tagger.
        let alpha = self.alphas.last().copied().filter(|alpha| *alpha < 1.0);
        if let Some(alpha) = alpha {
            self.surface
                .push_opacity(NormalizedF32::new(alpha).unwrap_or(NormalizedF32::ZERO));
        }
        draw(self);
        if alpha.is_some() {
            self.surface.pop();
        }
        if opened && let Some(tags) = self.tags.as_deref() {
            tags.end(self.surface);
        }
    }

    /// Tells the tagger what the following fragments are (see [`Layer`]).
    pub fn layer(&mut self, layer: Layer) {
        if let Some(tags) = self.tags.as_deref_mut() {
            tags.layer(layer);
        }
    }

    fn decoration(&mut self, style: &Style, x: f32, y: f32, w: f32, full_h: f32, slice: Slice) {
        let h = slice.height;
        if w <= 0.0 || h <= 0.0 {
            // Zero-area boxes can still carry a border line.
            if !(style.has_border() && (w > 0.0 || h > 0.0)) {
                return;
            }
        }
        let radii = resolve_radii(style, w, full_h, &slice);
        let border = effects::slice_border(style, &slice);
        // The box's `opacity` is that of the group it is painted in (see
        // `enter`), not of each shape: they are drawn opaque.
        let shadows = if style.box_shadow.is_some() && w > 0.0 && h > 0.0 {
            effects::shadow_shapes(style, x, y - slice.offset, w, full_h)
        } else {
            Vec::new()
        };
        // Outer shadows lie below the box, the first one on top.
        for shadow in shadows.iter().rev().filter(|s| !s.inset) {
            self.outer_shadow(shadow, style, x, y, w, full_h, &slice);
        }

        if style.background_color.is_visible() && w > 0.0 && h > 0.0 {
            let mut pb = PathBuilder::new();
            rounded_rect(&mut pb, x, y, w, h, &radii);
            if let Some(path) = pb.finish() {
                self.surface.set_stroke(None);
                self.surface
                    .set_fill(Some(fill(style.background_color, 1.0)));
                self.surface.draw_path(&path);
            }
        }
        if let Some(url) = &style.background_image {
            self.background_image(style, url, x, y, w, h, full_h, &slice, &radii, border);
        }
        // Inset shadows lie above the background and below the border.
        for shadow in shadows.iter().rev().filter(|s| s.inset) {
            self.inset_shadow(shadow, x, y, w, h, &radii, border);
        }
        self.borders(style, x, y, w, h, &radii, border, 1.0);
    }

    /// Fills the steps of a shadow (see [`effects::blur_steps`]).
    /// `surround` is the rectangle an inset shadow fills around its hole;
    /// an outer shadow fills the shape itself.
    fn shadow_steps(&mut self, shadow: &ShadowShape, surround: Option<(f32, f32, f32, f32)>) {
        self.surface.set_stroke(None);
        let steps = effects::blur_steps(
            shadow.w,
            shadow.h,
            shadow.blur,
            shadow.color.a,
            shadow.inset,
        );
        for step in steps {
            let mut pb = PathBuilder::new();
            if let Some((x, y, w, h)) = surround {
                pb.move_to(x, y);
                pb.line_to(x + w, y);
                pb.line_to(x + w, y + h);
                pb.line_to(x, y + h);
                pb.close();
            }
            let (w, h) = (shadow.w + 2.0 * step.offset, shadow.h + 2.0 * step.offset);
            if w > 0.0 && h > 0.0 {
                rounded_rect(
                    &mut pb,
                    shadow.x - step.offset,
                    shadow.y - step.offset,
                    w,
                    h,
                    &effects::offset_radii(&shadow.radii, step.offset),
                );
            }
            let Some(path) = pb.finish() else { continue };
            let color = Color {
                a: step.alpha,
                ..shadow.color
            };
            let mut f = fill(color, 1.0);
            f.rule = FillRule::EvenOdd;
            self.surface.set_fill(Some(f));
            self.surface.draw_path(&path);
        }
    }

    /// Paints an outer shadow of the box whose slice is at `(x, y)`.
    #[allow(clippy::too_many_arguments)]
    fn outer_shadow(
        &mut self,
        shadow: &ShadowShape,
        style: &Style,
        x: f32,
        y: f32,
        w: f32,
        full_h: f32,
        slice: &Slice,
    ) {
        if !shadow.color.is_visible() || shadow.w <= 0.0 || shadow.h <= 0.0 {
            return;
        }
        let top = y - slice.offset;
        // Everything the shadow or the box can reach.
        let reach = 1.5 * shadow.blur + 1.0;
        let x0 = (shadow.x - reach).min(x - 1.0);
        let x1 = (shadow.x + shadow.w + reach).max(x + w + 1.0);
        let y0 = (shadow.y - reach).min(top - 1.0);
        let y1 = (shadow.y + shadow.h + reach).max(top + full_h + 1.0);
        let square = [(0.0, 0.0); 4];
        let mut pushed = 0;
        // The shadow of a box split across pages is cut where the box is.
        if !(slice.first && slice.last) {
            let band_top = if slice.first { y0 } else { y };
            let band_bottom = if slice.last { y1 } else { y + slice.height };
            let mut pb = PathBuilder::new();
            rounded_rect(
                &mut pb,
                x0,
                band_top,
                x1 - x0,
                band_bottom - band_top,
                &square,
            );
            if let Some(path) = pb.finish() {
                self.surface.push_clip_path(&path, &FillRule::NonZero);
                pushed += 1;
            }
        }
        // A shadow is only drawn outside the border edge (CSS Backgrounds 3
        // §6.1): it does not show through a translucent background.
        let mut pb = PathBuilder::new();
        rounded_rect(&mut pb, x0, y0, x1 - x0, y1 - y0, &square);
        let whole = Slice::whole(full_h);
        let radii = resolve_radii(style, w, full_h, &whole);
        rounded_rect(&mut pb, x, top, w, full_h, &radii);
        if let Some(path) = pb.finish() {
            self.surface.push_clip_path(&path, &FillRule::EvenOdd);
            pushed += 1;
        }
        self.shadow_steps(shadow, None);
        for _ in 0..pushed {
            self.surface.pop();
        }
    }

    /// Paints an inset shadow inside the padding box of the slice at `(x, y)`.
    #[allow(clippy::too_many_arguments)]
    fn inset_shadow(
        &mut self,
        shadow: &ShadowShape,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radii: &Radii,
        border: [f32; 4],
    ) {
        if !shadow.color.is_visible() {
            return;
        }
        let (px, py) = (x + border[LEFT], y + border[TOP]);
        let (pw, ph) = (
            w - border[LEFT] - border[RIGHT],
            h - border[TOP] - border[BOTTOM],
        );
        if pw <= 0.0 || ph <= 0.0 {
            return;
        }
        let mut pb = PathBuilder::new();
        rounded_rect(&mut pb, px, py, pw, ph, &inner_radii(radii, border));
        let Some(path) = pb.finish() else { return };
        self.surface.push_clip_path(&path, &FillRule::NonZero);
        self.shadow_steps(shadow, Some((px - 1.0, py - 1.0, pw + 2.0, ph + 2.0)));
        self.surface.pop();
    }

    #[allow(clippy::too_many_arguments)]
    fn inline_decoration(
        &mut self,
        style: &Style,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        starts: bool,
        ends: bool,
    ) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        // The fragments of an inline box hold no descendants to group: its
        // `opacity` is applied to each shape here and, at layout, to the
        // color of its text.
        if style.box_shadow.is_some() {
            crate::diag::warn("box-shadow on an inline box is not painted");
        }
        let whole = Slice::whole(h);
        let mut radii = resolve_radii(style, w, h, &whole);
        if !starts {
            radii[0] = (0.0, 0.0);
            radii[3] = (0.0, 0.0);
        }
        if !ends {
            radii[1] = (0.0, 0.0);
            radii[2] = (0.0, 0.0);
        }
        if style.background_color.is_visible() {
            let mut pb = PathBuilder::new();
            rounded_rect(&mut pb, x, y, w, h, &radii);
            if let Some(path) = pb.finish() {
                self.surface.set_stroke(None);
                self.surface
                    .set_fill(Some(fill(style.background_color, style.opacity)));
                self.surface.draw_path(&path);
            }
        }
        let border = [
            style.border(TOP),
            if ends { style.border(RIGHT) } else { 0.0 },
            style.border(BOTTOM),
            if starts { style.border(LEFT) } else { 0.0 },
        ];
        self.borders(style, x, y, w, h, &radii, border, style.opacity);
    }

    #[allow(clippy::too_many_arguments)]
    fn background_image(
        &mut self,
        style: &Style,
        url: &Rc<str>,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        full_h: f32,
        slice: &Slice,
        radii: &Radii,
        border: [f32; 4],
    ) {
        let Some(image) = self.resources.image(url) else {
            return;
        };
        // Positioning area: the padding box of the whole (unsliced) box.
        let area_x = x + style.border(LEFT);
        let area_y = y - slice.offset + style.border(TOP);
        let area_w = w - style.border(LEFT) - style.border(RIGHT);
        let area_h = full_h - style.border(TOP) - style.border(BOTTOM);
        if area_w <= 0.0 || area_h <= 0.0 {
            return;
        }
        let (iw, ih) = image.size();
        if iw <= 0.0 || ih <= 0.0 {
            return;
        }
        let ratio = iw / ih;
        let (tile_w, tile_h) = match style.background_size {
            BgSize::Auto => (iw, ih),
            BgSize::Cover => {
                let scale = (area_w / iw).max(area_h / ih);
                (iw * scale, ih * scale)
            }
            BgSize::Contain => {
                let scale = (area_w / iw).min(area_h / ih);
                (iw * scale, ih * scale)
            }
            BgSize::Explicit(bw, bh) => match (bw.resolve(area_w), bh.resolve(area_h)) {
                (Some(bw), Some(bh)) => (bw, bh),
                (Some(bw), None) => (bw, bw / ratio),
                (None, Some(bh)) => (bh * ratio, bh),
                (None, None) => (iw, ih),
            },
        };
        if tile_w <= 0.0 || tile_h <= 0.0 {
            return;
        }
        let (px, py) = style.background_position;
        let origin_x = area_x + px.fraction * (area_w - tile_w) + px.offset;
        let origin_y = area_y + py.fraction * (area_h - tile_h) + py.offset;

        // Clip to the padding box of this slice.
        let clip_radii = inner_radii(radii, border);
        let mut pb = PathBuilder::new();
        rounded_rect(
            &mut pb,
            x + border[LEFT],
            y + border[TOP],
            (w - border[LEFT] - border[RIGHT]).max(0.0),
            (h - border[TOP] - border[BOTTOM]).max(0.0),
            &clip_radii,
        );
        let Some(clip) = pb.finish() else {
            return;
        };
        self.surface.push_clip_path(&clip, &FillRule::NonZero);
        if style.background_repeat {
            let first_x = origin_x - ((origin_x - area_x) / tile_w).ceil() * tile_w;
            let first_y = origin_y - ((origin_y - area_y) / tile_h).ceil() * tile_h;
            let mut tiles = 0usize;
            let mut ty = first_y;
            'rows: while ty < area_y + area_h {
                let mut tx = first_x;
                while tx < area_x + area_w {
                    self.image(&image, tx, ty, tile_w, tile_h);
                    tiles += 1;
                    if tiles >= MAX_BACKGROUND_TILES {
                        crate::diag::warn("background tiling stopped after 4096 tiles");
                        break 'rows;
                    }
                    tx += tile_w;
                }
                ty += tile_h;
            }
        } else {
            self.image(&image, origin_x, origin_y, tile_w, tile_h);
        }
        self.surface.pop();
    }

    #[allow(clippy::too_many_arguments)]
    fn borders(
        &mut self,
        style: &Style,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radii: &Radii,
        border: [f32; 4],
        opacity: f32,
    ) {
        if border.iter().all(|b| *b <= 0.0) {
            return;
        }
        let colors = [
            style.border_color(TOP),
            style.border_color(RIGHT),
            style.border_color(BOTTOM),
            style.border_color(LEFT),
        ];
        let visible: Vec<usize> = (0..4)
            .filter(|&e| border[e] > 0.0 && colors[e].is_visible())
            .collect();
        if visible.is_empty() {
            return;
        }
        let first = style.border_style[visible[0]];
        let one_style = matches!(first, BorderStyle::Solid | BorderStyle::Double)
            && visible.iter().all(|&e| style.border_style[e] == first);
        let uniform_color = visible.iter().all(|&e| colors[e] == colors[visible[0]]);
        // A double border is two lines, each a third of the width, with a
        // third between them (CSS Backgrounds 3 §4.2), at any width.
        let scaled = |k: f32| border.map(|b| b * k);
        self.surface.set_stroke(None);

        if one_style && uniform_color {
            // One ring: outer edge minus padding edge, filled even-odd. A
            // double ring adds the edges of its gap, a third and two thirds
            // of the way in.
            let mut pb = PathBuilder::new();
            rounded_rect(&mut pb, x, y, w, h, radii);
            if first == BorderStyle::Double {
                for k in [1.0 / 3.0, 2.0 / 3.0] {
                    let b = scaled(k);
                    let (gw, gh) = (w - b[LEFT] - b[RIGHT], h - b[TOP] - b[BOTTOM]);
                    if gw > 0.0 && gh > 0.0 {
                        let r = inner_radii(radii, b);
                        rounded_rect(&mut pb, x + b[LEFT], y + b[TOP], gw, gh, &r);
                    }
                }
            }
            let inner_w = w - border[LEFT] - border[RIGHT];
            let inner_h = h - border[TOP] - border[BOTTOM];
            if inner_w > 0.0 && inner_h > 0.0 {
                rounded_rect(
                    &mut pb,
                    x + border[LEFT],
                    y + border[TOP],
                    inner_w,
                    inner_h,
                    &inner_radii(radii, border),
                );
            }
            if let Some(path) = pb.finish() {
                let mut f = fill(colors[visible[0]], opacity);
                f.rule = FillRule::EvenOdd;
                self.surface.set_fill(Some(f));
                self.surface.draw_path(&path);
            }
            return;
        }

        // Mixed colors or styles: one trapezoid (or dashed stroke) per side.
        let clipped = has_radius(radii);
        if clipped {
            let mut pb = PathBuilder::new();
            rounded_rect(&mut pb, x, y, w, h, radii);
            if let Some(path) = pb.finish() {
                self.surface.push_clip_path(&path, &FillRule::NonZero);
            }
        }
        let (x0, y0, x1, y1) = (x, y, x + w, y + h);
        let (ix0, iy0, ix1, iy1) = (
            x + border[LEFT],
            y + border[TOP],
            x1 - border[RIGHT],
            y1 - border[BOTTOM],
        );
        for &edge in &visible {
            let color = colors[edge];
            match style.border_style[edge] {
                BorderStyle::Dashed | BorderStyle::Dotted => {
                    let width = border[edge];
                    let dotted = style.border_style[edge] == BorderStyle::Dotted;
                    let (from, to) = match edge {
                        TOP => ((x0, y0 + width / 2.0), (x1, y0 + width / 2.0)),
                        RIGHT => ((x1 - width / 2.0, y0), (x1 - width / 2.0, y1)),
                        BOTTOM => ((x0, y1 - width / 2.0), (x1, y1 - width / 2.0)),
                        _ => ((x0 + width / 2.0, y0), (x0 + width / 2.0, y1)),
                    };
                    let mut pb = PathBuilder::new();
                    pb.move_to(from.0, from.1);
                    pb.line_to(to.0, to.1);
                    if let Some(path) = pb.finish() {
                        self.surface.set_fill(None);
                        self.surface.set_stroke(Some(Stroke {
                            paint: rgb::Color::new(color.r, color.g, color.b).into(),
                            width,
                            opacity: NormalizedF32::new((color.a * opacity).clamp(0.0, 1.0))
                                .unwrap_or(NormalizedF32::ONE),
                            line_cap: if dotted {
                                LineCap::Round
                            } else {
                                LineCap::Butt
                            },
                            dash: Some(StrokeDash {
                                array: if dotted {
                                    vec![0.0, width * 2.0]
                                } else {
                                    vec![width * 3.0, width * 3.0]
                                },
                                offset: 0.0,
                            }),
                            ..Stroke::default()
                        }));
                        self.surface.draw_path(&path);
                        self.surface.set_stroke(None);
                    }
                }
                other => {
                    // The band between two nested rectangles, mitred at the
                    // corners: the whole side, or the two lines of a double one.
                    let inset = |k: f32| {
                        let b = scaled(k);
                        (x0 + b[LEFT], y0 + b[TOP], x1 - b[RIGHT], y1 - b[BOTTOM])
                    };
                    let bands = if other == BorderStyle::Double {
                        vec![
                            (inset(0.0), inset(1.0 / 3.0)),
                            (inset(2.0 / 3.0), inset(1.0)),
                        ]
                    } else {
                        vec![((x0, y0, x1, y1), (ix0, iy0, ix1, iy1))]
                    };
                    let mut pb = PathBuilder::new();
                    for ((ox0, oy0, ox1, oy1), (jx0, jy0, jx1, jy1)) in bands {
                        let points = match edge {
                            TOP => [(ox0, oy0), (ox1, oy0), (jx1, jy0), (jx0, jy0)],
                            RIGHT => [(ox1, oy0), (ox1, oy1), (jx1, jy1), (jx1, jy0)],
                            BOTTOM => [(ox1, oy1), (ox0, oy1), (jx0, jy1), (jx1, jy1)],
                            _ => [(ox0, oy1), (ox0, oy0), (jx0, jy0), (jx0, jy1)],
                        };
                        pb.move_to(points[0].0, points[0].1);
                        for point in &points[1..] {
                            pb.line_to(point.0, point.1);
                        }
                        pb.close();
                    }
                    if let Some(path) = pb.finish() {
                        self.surface.set_fill(Some(fill(color, opacity)));
                        self.surface.draw_path(&path);
                    }
                }
            }
        }
        if clipped {
            self.surface.pop();
        }
    }

    fn text(&mut self, run: &TextRun, x: f32, y: f32, width: f32) {
        if run.size <= 0.0 || run.glyphs.is_empty() || !run.color.is_visible() {
            return;
        }
        let baseline = y + run.baseline;
        let glyphs: Vec<KrillaGlyph> = run
            .glyphs
            .iter()
            .map(|g| {
                KrillaGlyph::new(
                    GlyphId::new(u32::from(g.id)),
                    g.advance / run.size,
                    g.x_offset / run.size,
                    g.y_offset / run.size,
                    0.0,
                    g.text_start as usize..g.text_end as usize,
                    None,
                )
            })
            .collect();
        self.surface.set_stroke(None);
        self.surface.set_fill(Some(fill(run.color, 1.0)));
        self.surface.draw_glyphs(
            Point::from_xy(x, baseline),
            &glyphs,
            run.font.krilla.clone(),
            &run.text,
            run.size,
            false,
        );
        let mut rule = |offset_em: f32| {
            let thickness = run.font.underline_thickness * run.size;
            let top = baseline - offset_em * run.size - thickness / 2.0;
            let mut pb = PathBuilder::new();
            pb.move_to(x, top);
            pb.line_to(x + width, top);
            pb.line_to(x + width, top + thickness);
            pb.line_to(x, top + thickness);
            pb.close();
            if let Some(path) = pb.finish() {
                self.surface.set_fill(Some(fill(run.color, 1.0)));
                self.surface.draw_path(&path);
            }
        };
        if run.underline {
            rule(run.font.underline_position);
        }
        if run.line_through {
            rule(run.font.strikeout_position);
        }
    }

    fn image(&mut self, image: &ImageData, x: f32, y: f32, w: f32, h: f32) {
        let Some(size) = Size::from_wh(w, h) else {
            return;
        };
        self.surface
            .push_transform(&Transform::from_translate(x, y));
        match image {
            ImageData::Raster { image } => self.surface.draw_image(image.clone(), size),
            ImageData::Svg { tree } => {
                let _ = self.surface.draw_svg(tree, size, SvgSettings::default());
            }
        }
        self.surface.pop();
    }
}
