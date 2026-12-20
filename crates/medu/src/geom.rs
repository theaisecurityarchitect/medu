//! Lengths, colours and the other small values a document is measured in.
//!
//! All absolute lengths are `f64` points (1/72 inch).

use std::ops::{Add, Mul, Neg, Sub};

use crate::paint::Paint;

/// An absolute length in points.
pub type Abs = f64;

/// Points per unit.
pub const PT_PER_MM: f64 = 72.0 / 25.4;
/// Points per centimetre.
pub const PT_PER_CM: f64 = 72.0 / 2.54;
/// Points per inch.
pub const PT_PER_IN: f64 = 72.0;

/// The largest absolute length a document may name, in points (about 3.5 km).
/// Anything larger is a mistake or an attack on the arithmetic.
pub const MAX_ABS: f64 = 1.0e7;

/// A length made of an absolute part and a part relative to the font size.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Length {
    /// Points.
    pub abs: f64,
    /// Multiples of the font size.
    pub em: f64,
}

impl Length {
    /// The zero length.
    pub const ZERO: Self = Self { abs: 0.0, em: 0.0 };

    /// A length in points.
    pub const fn pt(abs: f64) -> Self {
        Self { abs, em: 0.0 }
    }

    /// A length in multiples of the font size.
    pub const fn em(em: f64) -> Self {
        Self { abs: 0.0, em }
    }

    /// The absolute length at the given font size.
    pub fn at(self, font_size: Abs) -> Abs {
        self.abs + self.em * font_size
    }

    /// Whether both parts are zero.
    pub fn is_zero(self) -> bool {
        self.abs == 0.0 && self.em == 0.0
    }
}

impl Add for Length {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self {
            abs: self.abs + o.abs,
            em: self.em + o.em,
        }
    }
}

impl Sub for Length {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self {
            abs: self.abs - o.abs,
            em: self.em - o.em,
        }
    }
}

impl Neg for Length {
    type Output = Self;
    fn neg(self) -> Self {
        Self {
            abs: -self.abs,
            em: -self.em,
        }
    }
}

impl Mul<f64> for Length {
    type Output = Self;
    fn mul(self, f: f64) -> Self {
        Self {
            abs: self.abs * f,
            em: self.em * f,
        }
    }
}

/// A length with an additional part relative to some base, such as the width
/// of the container.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rel {
    /// Fraction of the base (1.0 is 100%).
    pub ratio: f64,
    /// The fixed part.
    pub length: Length,
}

impl Rel {
    /// Zero.
    pub const ZERO: Self = Self {
        ratio: 0.0,
        length: Length::ZERO,
    };

    /// The whole base.
    pub const FULL: Self = Self {
        ratio: 1.0,
        length: Length::ZERO,
    };

    /// A fixed length in points.
    pub const fn pt(abs: f64) -> Self {
        Self {
            ratio: 0.0,
            length: Length::pt(abs),
        }
    }

    /// A length in multiples of the font size.
    pub const fn em(em: f64) -> Self {
        Self {
            ratio: 0.0,
            length: Length::em(em),
        }
    }

    /// A fraction of the base.
    pub const fn ratio(ratio: f64) -> Self {
        Self {
            ratio,
            length: Length::ZERO,
        }
    }

    /// The absolute length for a font size and a base. An infinite base
    /// contributes nothing: a percentage of "as much as needed" is zero.
    pub fn resolve(self, font_size: Abs, base: Abs) -> Abs {
        let rel = if base.is_finite() && self.ratio != 0.0 {
            self.ratio * base
        } else {
            0.0
        };
        rel + self.length.at(font_size)
    }

    /// Whether all parts are zero.
    pub fn is_zero(self) -> bool {
        self.ratio == 0.0 && self.length.is_zero()
    }
}

/// How a track, a width or a height is sized.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Sizing {
    /// As large as the content needs.
    #[default]
    Auto,
    /// A fixed or relative length.
    Rel(Rel),
    /// A share of the space that is left.
    Fr(f64),
}

/// A spacing amount: a relative length or a share of the remaining space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Spacing {
    /// A fixed or relative length.
    Rel(Rel),
    /// A share of the space that is left.
    Fr(f64),
}

impl Default for Spacing {
    fn default() -> Self {
        Self::Rel(Rel::ZERO)
    }
}

/// A point.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    /// Distance from the left.
    pub x: Abs,
    /// Distance from the top.
    pub y: Abs,
}

impl Point {
    /// The origin.
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    /// A point from its coordinates.
    pub const fn new(x: Abs, y: Abs) -> Self {
        Self { x, y }
    }
}

impl Add for Point {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y)
    }
}

impl Sub for Point {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y)
    }
}

/// A size.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Size {
    /// Width.
    pub w: Abs,
    /// Height.
    pub h: Abs,
}

impl Size {
    /// The empty size.
    pub const ZERO: Self = Self { w: 0.0, h: 0.0 };

    /// A size from width and height.
    pub const fn new(w: Abs, h: Abs) -> Self {
        Self { w, h }
    }
}

/// A value for each of the four sides.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sides<T> {
    /// Left.
    pub left: T,
    /// Top.
    pub top: T,
    /// Right.
    pub right: T,
    /// Bottom.
    pub bottom: T,
}

impl<T: Clone> Sides<T> {
    /// The same value on all sides.
    pub fn splat(v: T) -> Self {
        Self {
            left: v.clone(),
            top: v.clone(),
            right: v.clone(),
            bottom: v,
        }
    }
}

impl<T> Sides<T> {
    /// Applies a function to every side.
    pub fn map<U>(self, mut f: impl FnMut(T) -> U) -> Sides<U> {
        Sides {
            left: f(self.left),
            top: f(self.top),
            right: f(self.right),
            bottom: f(self.bottom),
        }
    }
}

impl Sides<Rel> {
    /// Resolves relative sides against a size: left and right against the
    /// width, top and bottom against the height.
    pub fn resolve(self, font_size: Abs, base: Size) -> Sides<Abs> {
        Sides {
            left: self.left.resolve(font_size, base.w),
            top: self.top.resolve(font_size, base.h),
            right: self.right.resolve(font_size, base.w),
            bottom: self.bottom.resolve(font_size, base.h),
        }
    }
}

impl Sides<Abs> {
    /// Left plus right.
    pub fn horizontal(&self) -> Abs {
        self.left + self.right
    }

    /// Top plus bottom.
    pub fn vertical(&self) -> Abs {
        self.top + self.bottom
    }
}

/// A value for each of the four corners.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Corners<T> {
    /// Top left.
    pub top_left: T,
    /// Top right.
    pub top_right: T,
    /// Bottom right.
    pub bottom_right: T,
    /// Bottom left.
    pub bottom_left: T,
}

impl<T: Clone> Corners<T> {
    /// The same value on all corners.
    pub fn splat(v: T) -> Self {
        Self {
            top_left: v.clone(),
            top_right: v.clone(),
            bottom_right: v.clone(),
            bottom_left: v,
        }
    }
}

impl<T> Corners<T> {
    /// Applies a function to every corner.
    pub fn map<U>(self, mut f: impl FnMut(T) -> U) -> Corners<U> {
        Corners {
            top_left: f(self.top_left),
            top_right: f(self.top_right),
            bottom_right: f(self.bottom_right),
            bottom_left: f(self.bottom_left),
        }
    }
}

/// Horizontal alignment. `Start` and `End` follow the text direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HAlign {
    /// Where lines begin.
    #[default]
    Start,
    /// Left.
    Left,
    /// Centre.
    Center,
    /// Right.
    Right,
    /// Where lines end.
    End,
}

impl HAlign {
    /// The position as a factor of the free space: 0 left, 0.5 centre, 1 right.
    pub fn factor(self, rtl: bool) -> f64 {
        match self {
            Self::Left => 0.0,
            Self::Center => 0.5,
            Self::Right => 1.0,
            Self::Start => {
                if rtl {
                    1.0
                } else {
                    0.0
                }
            }
            Self::End => {
                if rtl {
                    0.0
                } else {
                    1.0
                }
            }
        }
    }
}

/// Vertical alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VAlign {
    /// Top.
    #[default]
    Top,
    /// Middle.
    Horizon,
    /// Bottom.
    Bottom,
}

impl VAlign {
    /// The position as a factor of the free space.
    pub fn factor(self) -> f64 {
        match self {
            Self::Top => 0.0,
            Self::Horizon => 0.5,
            Self::Bottom => 1.0,
        }
    }
}

/// An alignment on both axes; each may be left open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Align {
    /// Horizontal part.
    pub h: Option<HAlign>,
    /// Vertical part.
    pub v: Option<VAlign>,
}

/// One of the four directions content can run in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dir {
    /// Left to right.
    #[default]
    Ltr,
    /// Right to left.
    Rtl,
    /// Top to bottom.
    Ttb,
    /// Bottom to top.
    Btt,
}

impl Dir {
    /// Whether the direction is horizontal.
    pub fn is_horizontal(self) -> bool {
        matches!(self, Self::Ltr | Self::Rtl)
    }

    /// Whether the direction runs towards larger coordinates.
    pub fn is_positive(self) -> bool {
        matches!(self, Self::Ltr | Self::Ttb)
    }
}

/// An angle in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Angle(pub f64);

impl Angle {
    /// The angle in radians.
    pub fn rad(self) -> f64 {
        self.0.to_radians()
    }
}

/// A 2D affine transformation: `x' = sx*x + kx*y + tx`, `y' = ky*x + sy*y + ty`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    /// Horizontal scale.
    pub sx: f64,
    /// Vertical skew.
    pub ky: f64,
    /// Horizontal skew.
    pub kx: f64,
    /// Vertical scale.
    pub sy: f64,
    /// Horizontal shift.
    pub tx: f64,
    /// Vertical shift.
    pub ty: f64,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    /// Changes nothing.
    pub const IDENTITY: Self = Self {
        sx: 1.0,
        ky: 0.0,
        kx: 0.0,
        sy: 1.0,
        tx: 0.0,
        ty: 0.0,
    };

    /// A shift.
    pub fn translate(tx: f64, ty: f64) -> Self {
        Self {
            tx,
            ty,
            ..Self::IDENTITY
        }
    }

    /// A scale about the origin.
    pub fn scale(sx: f64, sy: f64) -> Self {
        Self {
            sx,
            sy,
            ..Self::IDENTITY
        }
    }

    /// A rotation about the origin. Positive angles turn clockwise on the page.
    pub fn rotate(angle: Angle) -> Self {
        let (sin, cos) = angle.rad().sin_cos();
        Self {
            sx: cos,
            ky: sin,
            kx: -sin,
            sy: cos,
            tx: 0.0,
            ty: 0.0,
        }
    }

    /// A skew about the origin.
    pub fn skew(ax: Angle, ay: Angle) -> Self {
        Self {
            sx: 1.0,
            ky: ay.rad().tan(),
            kx: ax.rad().tan(),
            sy: 1.0,
            tx: 0.0,
            ty: 0.0,
        }
    }

    /// The transformation that applies `inner` first and `self` afterwards.
    pub fn pre_concat(self, inner: Self) -> Self {
        Self {
            sx: self.sx * inner.sx + self.kx * inner.ky,
            ky: self.ky * inner.sx + self.sy * inner.ky,
            kx: self.sx * inner.kx + self.kx * inner.sy,
            sy: self.ky * inner.kx + self.sy * inner.sy,
            tx: self.sx * inner.tx + self.kx * inner.ty + self.tx,
            ty: self.ky * inner.tx + self.sy * inner.ty + self.ty,
        }
    }

    /// Applies the transformation to a point.
    pub fn apply(self, p: Point) -> Point {
        Point::new(
            self.sx * p.x + self.kx * p.y + self.tx,
            self.ky * p.x + self.sy * p.y + self.ty,
        )
    }

    /// The transformation that undoes this one, if there is one.
    pub fn invert(self) -> Option<Self> {
        let det = self.sx * self.sy - self.kx * self.ky;
        if !det.is_finite() || det.abs() < 1.0e-12 {
            return None;
        }
        let (a, b, c, d) = (self.sy / det, -self.ky / det, -self.kx / det, self.sx / det);
        Some(Self {
            sx: a,
            ky: b,
            kx: c,
            sy: d,
            tx: -(a * self.tx + c * self.ty),
            ty: -(b * self.tx + d * self.ty),
        })
    }

    /// Whether content under this transformation can be drawn: no part is
    /// out of all proportion, and the content keeps an area.
    pub fn is_drawable(self) -> bool {
        [self.sx, self.ky, self.kx, self.sy]
            .iter()
            .all(|v| v.is_finite() && v.abs() < 1.0e6)
            && [self.tx, self.ty]
                .iter()
                .all(|v| v.is_finite() && v.abs() < 1.0e9)
            && (self.sx * self.sy - self.kx * self.ky).abs() > 1.0e-9
    }

    /// Whether this is the identity.
    pub fn is_identity(self) -> bool {
        self == Self::IDENTITY
    }
}

/// A colour in one of the supported colour spaces. Components are 0 to 1
/// unless noted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Color {
    /// sRGB with alpha.
    Rgb(f32, f32, f32, f32),
    /// Grey with alpha.
    Luma(f32, f32),
    /// Device CMYK.
    Cmyk(f32, f32, f32, f32),
}

impl Default for Color {
    fn default() -> Self {
        Self::BLACK
    }
}

impl Color {
    /// Black.
    pub const BLACK: Self = Self::Luma(0.0, 1.0);
    /// White.
    pub const WHITE: Self = Self::Luma(1.0, 1.0);

    /// An opaque sRGB colour from bytes.
    pub fn rgb8(r: u8, g: u8, b: u8) -> Self {
        Self::Rgb(
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
            1.0,
        )
    }

    /// The colour as sRGB with alpha. One for print looks as the profile of
    /// the document says.
    pub fn to_rgba(self) -> [f32; 4] {
        match self {
            Self::Rgb(r, g, b, a) => [r, g, b, a],
            Self::Luma(l, a) => [l, l, l, a],
            Self::Cmyk(c, m, y, k) => {
                let [r, g, b] = crate::press::to_rgb([c, m, y, k]);
                [r, g, b, 1.0]
            }
        }
    }

    /// The opacity.
    pub fn alpha(self) -> f32 {
        match self {
            Self::Rgb(_, _, _, a) | Self::Luma(_, a) => a,
            Self::Cmyk(..) => 1.0,
        }
    }

    /// The same colour with another opacity.
    pub fn with_alpha(self, alpha: f32) -> Self {
        match self {
            Self::Rgb(r, g, b, _) => Self::Rgb(r, g, b, alpha),
            Self::Luma(l, _) => Self::Luma(l, alpha),
            c @ Self::Cmyk(..) => c,
        }
    }

    /// Mixes two colours in sRGB; `t` is the share of `other`.
    pub fn mix(self, other: Self, t: f32) -> Self {
        let a = self.to_rgba();
        let b = other.to_rgba();
        let f = |i: usize| a[i] + (b[i] - a[i]) * t;
        Self::Rgb(f(0), f(1), f(2), f(3))
    }

    /// A lighter colour.
    pub fn lighten(self, t: f32) -> Self {
        self.mix(Self::WHITE.with_alpha(self.alpha()), t)
    }

    /// A darker colour.
    pub fn darken(self, t: f32) -> Self {
        self.mix(Self::BLACK.with_alpha(self.alpha()), t)
    }
}

/// How the end of a stroked line looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineCap {
    /// Cut off at the end point.
    #[default]
    Butt,
    /// A half circle around the end point.
    Round,
    /// A half square around the end point.
    Square,
}

/// How two stroked segments meet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineJoin {
    /// A sharp corner.
    #[default]
    Miter,
    /// A rounded corner.
    Round,
    /// A cut corner.
    Bevel,
}

/// A stroke with all values known.
#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    /// What it is drawn with.
    pub paint: Paint,
    /// The line width in points.
    pub thickness: Abs,
    /// The line ends.
    pub cap: LineCap,
    /// The corners.
    pub join: LineJoin,
    /// Lengths of dashes and gaps, and the offset into the pattern.
    pub dash: Option<(Vec<Abs>, Abs)>,
    /// The limit for sharp corners.
    pub miter_limit: f64,
}

impl Default for Stroke {
    fn default() -> Self {
        Self {
            paint: Paint::default(),
            thickness: 1.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            dash: None,
            miter_limit: 4.0,
        }
    }
}

impl Stroke {
    /// A solid stroke.
    pub fn new(paint: impl Into<Paint>, thickness: Abs) -> Self {
        Self {
            paint: paint.into(),
            thickness,
            ..Self::default()
        }
    }
}
