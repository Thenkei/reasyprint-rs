//! Paint-time effects of a box: `transform`, `overflow` clipping, group
//! `opacity` and `box-shadow`.
//!
//! None of them changes layout. They are resolved here, as plain geometry in
//! page coordinates, from a fragment's style and the place it landed on a
//! page; `paint.rs` turns the result into PDF groups, and the layout trace
//! reports the same numbers.

use std::rc::Rc;

use crate::layout::{FragKind, Fragment};
use crate::paint::{Radii, Slice, inner_radii, resolve_radii};
use crate::style::{BOTTOM, Color, LEFT, Len, RIGHT, Style, TOP};

/// A 2D affine transform `[a, b, c, d, e, f]`, as in CSS `matrix()`: it maps
/// `(x, y)` to `(a·x + c·y + e, b·x + d·y + f)`. The y axis points down, as
/// everywhere in layout.
pub type Matrix = [f32; 6];

fn translation(tx: f32, ty: f32) -> Matrix {
    [1.0, 0.0, 0.0, 1.0, tx, ty]
}

/// The transform applying `inner` first, then `outer`.
pub fn concat(outer: &Matrix, inner: &Matrix) -> Matrix {
    let (m, n) = (outer, inner);
    [
        m[0] * n[0] + m[2] * n[1],
        m[1] * n[0] + m[3] * n[1],
        m[0] * n[2] + m[2] * n[3],
        m[1] * n[2] + m[3] * n[3],
        m[0] * n[4] + m[2] * n[5] + m[4],
        m[1] * n[4] + m[3] * n[5] + m[5],
    ]
}

pub fn map_point(m: &Matrix, x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

/// Bounding box `(x, y, w, h)` of a transformed rectangle.
pub fn map_rect(m: &Matrix, rect: (f32, f32, f32, f32)) -> (f32, f32, f32, f32) {
    let (x, y, w, h) = rect;
    let corners = [
        map_point(m, x, y),
        map_point(m, x + w, y),
        map_point(m, x + w, y + h),
        map_point(m, x, y + h),
    ];
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (cx, cy) in corners {
        x0 = x0.min(cx);
        y0 = y0.min(cy);
        x1 = x1.max(cx);
        y1 = y1.max(cy);
    }
    (x0, y0, x1 - x0, y1 - y0)
}

/// One function of a `transform` list (CSS Transforms 1, 2D subset).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TransformFn {
    /// Percentages refer to the border box.
    Translate(Len, Len),
    Scale(f32, f32),
    /// Clockwise angle in radians.
    Rotate(f32),
    /// Skew angles along x and y, in radians.
    Skew(f32, f32),
    Matrix(Matrix),
}

impl TransformFn {
    fn matrix(self, w: f32, h: f32) -> Matrix {
        match self {
            TransformFn::Translate(tx, ty) => translation(tx.or_zero(w), ty.or_zero(h)),
            TransformFn::Scale(sx, sy) => [sx, 0.0, 0.0, sy, 0.0, 0.0],
            TransformFn::Rotate(angle) => {
                let (sin, cos) = angle.sin_cos();
                [cos, sin, -sin, cos, 0.0, 0.0]
            }
            TransformFn::Skew(ax, ay) => [1.0, ay.tan(), ax.tan(), 1.0, 0.0, 0.0],
            TransformFn::Matrix(m) => m,
        }
    }
}

/// A `transform` list as stored in a style: shared, so that cloning a style
/// stays cheap.
pub type TransformList = Rc<[TransformFn]>;

/// A `box-shadow` list as stored in a style.
pub type ShadowList = Rc<[Shadow]>;

/// One shadow of a `box-shadow` list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub inset: bool,
    pub dx: f32,
    pub dy: f32,
    pub blur: f32,
    pub spread: f32,
    /// `None` is `currentColor`.
    pub color: Option<Color>,
}

/// The specified value of `overflow-x` or `overflow-y`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverflowAxis {
    Visible,
    /// `hidden`, `scroll` and `auto`: a page cannot scroll, so all three clip.
    Hidden,
    /// `clip`: clips without making the box a scroll container.
    Clip,
}

/// Which axes a box clips its content on, from its specified `overflow-x`
/// and `overflow-y`. A scroll container clips both: next to `hidden`, a
/// `visible` computes to `auto` and a `clip` to `hidden` (CSS Overflow 3
/// §3.1). Only `clip` can restrict clipping to one axis.
pub fn clip_axes(axes: [OverflowAxis; 2]) -> (bool, bool) {
    if axes.contains(&OverflowAxis::Hidden) {
        (true, true)
    } else {
        (axes[0] == OverflowAxis::Clip, axes[1] == OverflowAxis::Clip)
    }
}

/// Whether `transform` applies to the fragment. Transformable elements are
/// block-level and atomic inline-level boxes (CSS Transforms 1 §2); table
/// rows and row groups are left out because they are split across pages.
pub fn is_transformed(frag: &Fragment<'_>) -> bool {
    frag.style.transform.is_some() && matches!(frag.kind, FragKind::Box | FragKind::Table { .. })
}

/// Whether the fragment and its descendants are painted as a group, for
/// `transform` or `opacity`.
///
/// The fragments of an inline box are not: they hold its decoration only,
/// its text being their sibling on the line. Inline `opacity` is folded
/// into the colors instead.
pub fn has_group(frag: &Fragment<'_>) -> bool {
    let style = &frag.style;
    if style.opacity >= 1.0 && style.transform.is_none() {
        return false;
    }
    match frag.kind {
        FragKind::Box | FragKind::Table { .. } => true,
        FragKind::RowGroup | FragKind::Row => style.opacity < 1.0,
        _ => false,
    }
}

/// Whether the fragment clips its descendants (`overflow`).
pub fn has_clip(frag: &Fragment<'_>) -> bool {
    matches!(frag.kind, FragKind::Box) && frag.style.clips() != (false, false)
}

/// Whether the fragment clips its descendants above and below. What they
/// hold past its bottom edge is never shown: pagination gives it no room.
pub fn clips_vertically(frag: &Fragment<'_>) -> bool {
    matches!(frag.kind, FragKind::Box) && frag.style.clips().1
}

/// The matrix of a transformed box whose border box is at `(x, y)`, in the
/// coordinate system `(x, y)` is expressed in. Ancestors' transforms are not
/// included.
pub fn transform_matrix(style: &Style, x: f32, y: f32, w: f32, h: f32) -> Option<Matrix> {
    let functions = style.transform.as_ref()?;
    let (ox, oy) = (
        x + style.transform_origin.0.or_zero(w),
        y + style.transform_origin.1.or_zero(h),
    );
    let mut matrix = translation(ox, oy);
    for function in functions.iter() {
        matrix = concat(&matrix, &function.matrix(w, h));
    }
    let matrix = concat(&matrix, &translation(-ox, -oy));
    // A non-finite matrix (overflowing scale, `tan` of a right angle) would
    // corrupt the content stream.
    matrix.iter().all(|v| v.is_finite()).then_some(matrix)
}

/// The area a box clips its content to: its padding box (CSS Overflow 3 §3),
/// or the part of it on this page when the box is split.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clip {
    /// Horizontal bounds; `None` when the x axis is not clipped.
    pub x: Option<(f32, f32)>,
    /// Vertical bounds; `None` when the y axis is not clipped.
    pub y: Option<(f32, f32)>,
    /// Corner radii `(horizontal, vertical)` from the top-left, clockwise.
    /// Zero unless both axes are clipped.
    pub radii: Radii,
}

/// The clip of a box whose slice starts at `(x, y)`.
pub fn content_clip(style: &Style, x: f32, y: f32, w: f32, full_h: f32, slice: &Slice) -> Clip {
    let (clip_x, clip_y) = style.clips();
    let border = slice_border(style, slice);
    let radii = if clip_x && clip_y {
        inner_radii(&resolve_radii(style, w, full_h, slice), border)
    } else {
        [(0.0, 0.0); 4]
    };
    let (x0, x1) = (x + border[LEFT], x + w - border[RIGHT]);
    let (y0, y1) = (y + border[TOP], y + slice.height - border[BOTTOM]);
    Clip {
        x: clip_x.then_some((x0, x1.max(x0))),
        y: clip_y.then_some((y0, y1.max(y0))),
        radii,
    }
}

/// Border widths `[top, right, bottom, left]` of one slice of a box: a
/// border is not repeated where a page break cuts the box.
pub fn slice_border(style: &Style, slice: &Slice) -> [f32; 4] {
    [
        if slice.first { style.border(TOP) } else { 0.0 },
        style.border(RIGHT),
        if slice.last {
            style.border(BOTTOM)
        } else {
            0.0
        },
        style.border(LEFT),
    ]
}

/// The shape a shadow is cast from, before blurring.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowShape {
    pub inset: bool,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub radii: Radii,
    /// The CSS blur radius: twice the standard deviation of the Gaussian.
    pub blur: f32,
    pub color: Color,
}

/// Radius of a shadow corner after spreading by `spread` (CSS Backgrounds 3
/// §6.1.1): a sharp corner stays sharp, and the radius grows continuously
/// from there instead of jumping to `spread`.
fn spread_radius(radius: f32, spread: f32) -> f32 {
    if spread <= 0.0 || radius >= spread {
        (radius + spread).max(0.0)
    } else {
        let ratio = radius / spread;
        radius + spread * (1.0 + (ratio - 1.0).powi(3))
    }
}

/// The shadows of a box whose (whole, unsliced) border box is at `(x, y)`,
/// in the order they are specified: the first one is painted on top.
pub fn shadow_shapes(style: &Style, x: f32, y: f32, w: f32, h: f32) -> Vec<ShadowShape> {
    let Some(shadows) = style.box_shadow.as_ref() else {
        return Vec::new();
    };
    let whole = Slice::whole(h);
    let outer = resolve_radii(style, w, h, &whole);
    let border = slice_border(style, &whole);
    let inner = inner_radii(&outer, border);
    shadows
        .iter()
        .map(|shadow| {
            // An inset shadow is cast by the padding edge, inward.
            let (sx, sy, sw, sh, radii, grow) = if shadow.inset {
                (
                    x + border[LEFT],
                    y + border[TOP],
                    w - border[LEFT] - border[RIGHT],
                    h - border[TOP] - border[BOTTOM],
                    inner,
                    -shadow.spread,
                )
            } else {
                (x, y, w, h, outer, shadow.spread)
            };
            let mut radii = radii;
            for radius in &mut radii {
                *radius = if radius.0 > 0.0 && radius.1 > 0.0 {
                    (spread_radius(radius.0, grow), spread_radius(radius.1, grow))
                } else {
                    (0.0, 0.0)
                };
            }
            ShadowShape {
                inset: shadow.inset,
                x: sx + shadow.dx - grow,
                y: sy + shadow.dy - grow,
                w: (sw + 2.0 * grow).max(0.0),
                h: (sh + 2.0 * grow).max(0.0),
                radii,
                blur: shadow.blur,
                color: shadow.color.unwrap_or(style.color),
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Blur
// ---------------------------------------------------------------------------

/// Complementary error function (Abramowitz & Stegun 7.1.26, |error| < 1.5e-7).
fn erfc(x: f32) -> f32 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * z);
    let poly = t
        * (0.254_829_6
            + t * (-0.284_496_74 + t * (1.421_413_7 + t * (-1.453_152_1 + t * 1.061_405_4))));
    let value = poly * (-z * z).exp();
    if x >= 0.0 { value } else { 2.0 - value }
}

/// One step of a blurred shadow: the shadow's shape grown by `offset`
/// (shrunk when negative), filled with `alpha`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlurStep {
    pub offset: f32,
    pub alpha: f32,
}

/// Alpha of one step of a blurred edge: 1.5 levels of an 8-bit channel, too
/// little to show as a band.
const BLUR_ALPHA_STEP: f32 = 1.5 / 255.0;
/// A blurred edge darker than this many steps of `BLUR_ALPHA_STEP` gets
/// larger steps rather than more of them.
const BLUR_STEPS: f32 = 48.0;
/// Nested copies are not packed closer than this on average, in points: a
/// small blur needs few of them.
const MIN_BLUR_STEP: f32 = 0.2;
/// Steps fainter than this are not worth a path.
const MIN_ALPHA: f32 = 1e-4;

/// Approximates the Gaussian blur of a `w`×`h` shape filled with `opacity`
/// as a stack of nested copies of it, from the outermost (faintest) to the
/// innermost.
///
/// PDF has no blur. The coverage of a blurred straight edge is
/// `erfc(d / (σ√2)) / 2` at distance `d` outside the edge, with `σ = blur / 2`
/// (CSS Backgrounds 3 §6.1), and falls from 99.9% to 0.1% within `1.5·blur`
/// on either side. Across that band the shape is drawn again and again,
/// each copy a little smaller and filled with a faint constant alpha: where
/// `k` copies overlap they compose to `1 - (1 - alpha)^k`, and each copy is
/// offset to the distance where the true coverage crosses the level it
/// brings. Nested copies never abut, so no seam shows the way it would
/// between adjacent gradient tiles, and nothing is rasterized: a shadow is
/// a few kilobytes of resolution-independent paths, whatever its size.
///
/// The alpha is the same for every copy of every faint shadow (up to 28%
/// opaque), so that a document full of shadows holds a single graphics
/// state for them; it doubles each time the room left above the composed
/// level halves, which keeps the visible step constant in darker shadows.
///
/// A shape narrower than the band never reaches full coverage; the peak is
/// then the exact value at the centre of a blurred rectangle.
///
/// For an inset shadow the roles are swapped: the shape is the hole, and
/// the steps go from the innermost copy of the hole (faintest surround) to
/// the outermost. A first step at `-∞` stands for "no hole at all": the
/// level a hole narrower than the band keeps at its centre.
pub fn blur_steps(w: f32, h: f32, blur: f32, opacity: f32, inset: bool) -> Vec<BlurStep> {
    if blur <= 0.0 {
        return vec![BlurStep {
            offset: 0.0,
            alpha: opacity,
        }];
    }
    let sigma = blur / 2.0;
    let scale = 1.0 / (sigma * std::f32::consts::SQRT_2);
    let reach = 1.5 * blur;
    let depth = reach.min(w / 2.0).min(h / 2.0).max(0.0);
    // Coverage at the centre of the blurred rectangle.
    let peak = (1.0 - erfc(w / 2.0 * scale)) * (1.0 - erfc(h / 2.0 * scale));
    let coverage = |d: f32| 0.5 * erfc(d * scale);
    let (low, high) = (coverage(reach), coverage(-depth));
    let span = (high - low).max(f32::EPSILON);
    // Share of the peak reached at distance `d` outside the edge: from one
    // at `-depth` down to zero at `reach`.
    let share = |d: f32| ((coverage(d) - low) / span).clamp(0.0, 1.0);
    // The distance at which that share is `target`, by bisection.
    let distance = |target: f32| {
        let (mut inside, mut outside) = (-depth, reach);
        for _ in 0..24 {
            let middle = (inside + outside) / 2.0;
            if share(middle) > target {
                inside = middle;
            } else {
                outside = middle;
            }
        }
        (inside + outside) / 2.0
    };

    // The composed alpha runs from `start`, far from the edge on the faint
    // side, to `end` on the dark side.
    let (start, end) = if inset {
        ((1.0 - peak) * opacity, opacity)
    } else {
        (0.0, peak * opacity)
    };
    let mut steps = Vec::new();
    if start > MIN_ALPHA {
        steps.push(BlurStep {
            offset: f32::NEG_INFINITY,
            alpha: start,
        });
    }
    let range = end - start;
    if range <= MIN_ALPHA || peak <= 0.0 {
        return steps;
    }
    let delta = BLUR_ALPHA_STEP
        .max(range / BLUR_STEPS)
        .max(range * MIN_BLUR_STEP / (reach + depth));
    let mut level = start;
    // Each step raises the level by at least `delta / 2`; the bound only
    // guards against a pathological float.
    while level < end - MIN_ALPHA && steps.len() < 256 {
        let room = 1.0 - level;
        let mut alpha = delta;
        while alpha < 0.5 && alpha * 2.0 * room <= delta {
            alpha *= 2.0;
        }
        let mut next = level + alpha * room;
        if next >= end - delta / 4.0 {
            // The last step lands on the peak.
            alpha = ((end - level) / room).min(1.0);
            next = end;
        }
        // The copy sits where the true coverage is halfway up the step.
        let middle = (level + next) / 2.0;
        let target = if inset {
            (1.0 - middle / opacity) / peak
        } else {
            middle / (peak * opacity)
        };
        steps.push(BlurStep {
            offset: distance(target.clamp(0.0, 1.0)),
            alpha,
        });
        level = next;
    }
    steps
}

/// Corner radii of a shape grown by `offset`: a sharp corner becomes an arc
/// when grown, as the set of points within `offset` of it is.
pub fn offset_radii(radii: &Radii, offset: f32) -> Radii {
    let mut out = *radii;
    for radius in &mut out {
        let (rh, rv) = ((radius.0 + offset).max(0.0), (radius.1 + offset).max(0.0));
        *radius = if rh > 0.0 && rv > 0.0 {
            (rh, rv)
        } else {
            (0.0, 0.0)
        };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn concat_applies_the_inner_transform_first() {
        let scale = [2.0, 0.0, 0.0, 2.0, 0.0, 0.0];
        let shift = translation(10.0, 0.0);
        // Shift, then scale: (1, 1) -> (11, 1) -> (22, 2).
        let (x, y) = map_point(&concat(&scale, &shift), 1.0, 1.0);
        assert!(close(x, 22.0) && close(y, 2.0));
        // Scale, then shift: (1, 1) -> (2, 2) -> (12, 2).
        let (x, y) = map_point(&concat(&shift, &scale), 1.0, 1.0);
        assert!(close(x, 12.0) && close(y, 2.0));
    }

    #[test]
    fn rotation_is_clockwise_with_y_down() {
        let quarter = TransformFn::Rotate(std::f32::consts::FRAC_PI_2).matrix(0.0, 0.0);
        // The x axis turns onto the y axis, which points down the page.
        let (x, y) = map_point(&quarter, 1.0, 0.0);
        assert!(close(x, 0.0) && close(y, 1.0));
    }

    #[test]
    fn map_rect_bounds_the_transformed_quad() {
        let quarter = TransformFn::Rotate(std::f32::consts::FRAC_PI_2).matrix(0.0, 0.0);
        let (x, y, w, h) = map_rect(&quarter, (0.0, 0.0, 40.0, 10.0));
        assert!(close(x, -10.0) && close(y, 0.0) && close(w, 10.0) && close(h, 40.0));
    }

    #[test]
    fn erfc_matches_reference_values() {
        assert!(close(erfc(0.0), 1.0));
        assert!((erfc(1.0) - 0.157_299_2).abs() < 1e-6);
        assert!((erfc(-1.0) - 1.842_700_8).abs() < 1e-6);
        assert!(erfc(4.0) < 1e-7);
    }

    #[test]
    fn spread_keeps_sharp_corners_sharp() {
        assert_eq!(spread_radius(0.0, 10.0), 0.0);
        assert_eq!(spread_radius(20.0, 10.0), 30.0);
        assert_eq!(spread_radius(4.0, -10.0), 0.0);
        // Below the spread distance the radius grows continuously.
        let small = spread_radius(1.0, 10.0);
        assert!(small > 1.0 && small < 11.0);
    }

    /// Alpha composed by the copies covering a point at distance `d` outside the edge.
    fn composed(steps: &[BlurStep], d: f32, inset: bool) -> f32 {
        let mut transparent = 1.0;
        for step in steps {
            // An outer copy grown by `offset` covers `d <= offset`; the
            // surround of an inset hole grown by `offset` covers `d >= offset`.
            let covered = if inset {
                d >= step.offset
            } else {
                d <= step.offset
            };
            if covered {
                transparent *= 1.0 - step.alpha;
            }
        }
        1.0 - transparent
    }

    #[test]
    fn unblurred_shadow_is_one_step() {
        assert_eq!(
            blur_steps(100.0, 50.0, 0.0, 0.4, false),
            vec![BlurStep {
                offset: 0.0,
                alpha: 0.4
            }]
        );
    }

    #[test]
    fn blur_steps_compose_to_the_gaussian_edge() {
        let steps = blur_steps(400.0, 300.0, 8.0, 0.5, false);
        assert!(steps.len() <= 2 * BLUR_STEPS as usize, "{}", steps.len());
        // Offsets shrink from the outermost copy to the innermost.
        assert!(steps.windows(2).all(|pair| pair[0].offset > pair[1].offset));
        // Half coverage on the edge, full inside, none outside the band.
        assert!((composed(&steps, 0.0, false) - 0.25).abs() < 0.03);
        assert!((composed(&steps, -12.0, false) - 0.5).abs() < 1e-3);
        assert_eq!(composed(&steps, 12.5, false), 0.0);
        // One standard deviation out: erfc(1/√2)/2 = 15.9% coverage.
        assert!((composed(&steps, 4.0, false) - 0.5 * 0.1587).abs() < 0.02);
    }

    #[test]
    fn faint_shadows_share_one_alpha() {
        // Whatever the size, blur and color: one graphics state for all.
        let mut alphas: Vec<f32> = [
            blur_steps(400.0, 300.0, 8.0, 0.25, false),
            blur_steps(90.0, 40.0, 20.0, 0.1, false),
            blur_steps(200.0, 200.0, 12.0, 0.2, true),
        ]
        .iter()
        // The last step of each lands on the peak with what is left.
        .flat_map(|steps| steps[..steps.len() - 1].iter().map(|step| step.alpha))
        .collect();
        alphas.dedup();
        assert_eq!(alphas, vec![BLUR_ALPHA_STEP]);
    }

    #[test]
    fn opaque_shadows_keep_small_steps() {
        let steps = blur_steps(400.0, 300.0, 10.0, 1.0, false);
        assert!(steps.len() <= 2 * BLUR_STEPS as usize, "{}", steps.len());
        // No step is visible as a band: each adds at most 1/48 of alpha.
        let mut level = 0.0f32;
        for step in &steps {
            let next = 1.0 - (1.0 - level) * (1.0 - step.alpha);
            assert!(next - level <= 1.0 / BLUR_STEPS + 1e-4, "{level} -> {next}");
            level = next;
        }
        assert!((level - 1.0).abs() < 1e-4, "{level}");
    }

    #[test]
    fn narrow_shapes_never_reach_full_coverage() {
        // A 2pt rule blurred by 20pt: σ = 10, centre coverage erf(0.0707)·1.
        let steps = blur_steps(400.0, 2.0, 20.0, 1.0, false);
        let peak = composed(&steps, -1.0, false);
        assert!((peak - 0.0797).abs() < 0.005, "peak {peak}");
    }

    #[test]
    fn inset_blur_darkens_towards_the_edge() {
        let steps = blur_steps(400.0, 300.0, 8.0, 0.5, true);
        assert!(steps.windows(2).all(|pair| pair[0].offset < pair[1].offset));
        // Deep inside the hole nothing is painted; at its edge half coverage;
        // the surround (clipped away by the padding box) is fully covered.
        assert_eq!(composed(&steps, -12.5, true), 0.0);
        assert!((composed(&steps, 0.0, true) - 0.25).abs() < 0.03);
        assert!((composed(&steps, 12.0, true) - 0.5).abs() < 1e-3);
    }

    #[test]
    fn offset_radii_round_sharp_corners_outward_only() {
        let sharp = [(0.0, 0.0); 4];
        assert_eq!(offset_radii(&sharp, 3.0)[0], (3.0, 3.0));
        assert_eq!(offset_radii(&sharp, -3.0)[0], (0.0, 0.0));
        let round = [(5.0, 5.0); 4];
        assert_eq!(offset_radii(&round, -2.0)[0], (3.0, 3.0));
        assert_eq!(offset_radii(&round, -8.0)[0], (0.0, 0.0));
    }

    #[test]
    fn clip_axes_follow_the_computed_overflow() {
        use OverflowAxis::*;
        assert_eq!(clip_axes([Visible, Visible]), (false, false));
        assert_eq!(clip_axes([Hidden, Visible]), (true, true));
        assert_eq!(clip_axes([Clip, Visible]), (true, false));
        assert_eq!(clip_axes([Visible, Clip]), (false, true));
        assert_eq!(clip_axes([Clip, Hidden]), (true, true));
    }
}
