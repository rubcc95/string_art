//! Color spaces for the ditherer.
//!
//! The error is always computed and spread in linear light, so the counts
//! follow the light the threads reflect, which is what mixes in the eye. What
//! can be chosen is the [`Selection`]: the space where the nearest palette
//! color is looked for, by squared euclidean distance.

/// Three components of a color, in linear light or in the space of a
/// [`Selection`]. Not necessarily RGB: in OkLab they are `[L, a, b]`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Coords(pub [f32; 3]);

/// 3×3 matrix, by rows.
pub type Mat3 = [[f32; 3]; 3];

impl Coords {
    #[inline]
    pub fn map(self, f: impl FnMut(f32) -> f32) -> Self {
        Self(self.0.map(f))
    }

    #[inline]
    pub fn dot(self, other: impl Into<Self>) -> f32 {
        let (a, b) = (self.0, other.into().0);
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }

    /// `matrix · self`.
    #[inline]
    pub fn transform(self, matrix: &Mat3) -> Self {
        Self(matrix.map(|row| self.dot(row)))
    }

    /// Component-wise clamp.
    #[inline]
    pub fn clamp(self, min: [f32; 3], max: [f32; 3]) -> Self {
        Self([
            self.0[0].clamp(min[0], max[0]),
            self.0[1].clamp(min[1], max[1]),
            self.0[2].clamp(min[2], max[2]),
        ])
    }
}

impl From<[f32; 3]> for Coords {
    #[inline]
    fn from(value: [f32; 3]) -> Self {
        Self(value)
    }
}

macro_rules! component_wise {
    ($($trait:ident $method:ident $op:tt),*) => {$(
        impl core::ops::$trait for Coords {
            type Output = Self;
            #[inline]
            fn $method(self, rhs: Self) -> Self {
                Self([self.0[0] $op rhs.0[0], self.0[1] $op rhs.0[1], self.0[2] $op rhs.0[2]])
            }
        }
        impl core::ops::$trait<[f32; 3]> for Coords {
            type Output = Self;
            #[inline]
            fn $method(self, rhs: [f32; 3]) -> Self {
                core::ops::$trait::$method(self, Self(rhs))
            }
        }
    )*};
}

// `Mul` is the component-wise product (Hadamard), not a dot product.
component_wise!(Add add +, Sub sub -, Mul mul *);

impl core::ops::Mul<f32> for Coords {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: f32) -> Self {
        self.map(|v| v * rhs)
    }
}

/// Scale of a color channel, to bring it to `[0, 1]`.
pub trait Channel: Copy {
    fn to_unit(self) -> f32;
}

impl Channel for u8 {
    #[inline]
    fn to_unit(self) -> f32 {
        f32::from(self) / 255.
    }
}

impl Channel for f32 {
    #[inline]
    fn to_unit(self) -> f32 {
        self
    }
}

/// The channels of `color` scaled to `[0, 1]`. Only the scale changes: they
/// are gamma-encoded sRGB because every [`Color`](string_art_color::Color) is.
#[inline]
pub fn srgb_of<C: string_art_color::Color<Unit: Channel>>(color: &C) -> Coords {
    Coords([
        color.r().to_unit(),
        color.g().to_unit(),
        color.b().to_unit(),
    ])
}

/// Where the nearest palette color is chosen.
pub trait Selection {
    /// Linear RGB to this space.
    fn from_linear(&self, linear: Coords) -> Coords;

    #[inline]
    fn distance_squared(&self, a: Coords, b: Coords) -> f32 {
        let d = a - b;
        d.dot(d)
    }
}

#[inline]
pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
pub fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    }
}

/// Gamma-encoded sRGB: a neutral choice.
#[derive(Clone, Copy, Debug, Default)]
pub struct Srgb;

impl Selection for Srgb {
    #[inline]
    fn from_linear(&self, linear: Coords) -> Coords {
        linear.map(linear_to_srgb)
    }
}

/// [OkLab](https://bottosson.github.io/posts/oklab/): perceptually uniform.
/// Components are `[L, a, b]`. It favors vivid colors a little more than
/// [`Srgb`].
#[derive(Clone, Copy, Debug, Default)]
pub struct OkLab;

// Björn Ottosson's matrices: linear sRGB → LMS and cube-rooted LMS → Lab.
const LMS_FROM_LINEAR: Mat3 = [
    [0.412_221_47, 0.536_332_55, 0.051_445_995],
    [0.211_903_5, 0.680_699_5, 0.107_396_96],
    [0.088_302_46, 0.281_718_85, 0.629_978_7],
];
const LAB_FROM_LMS: Mat3 = [
    [0.210_454_26, 0.793_617_8, -0.004_072_047],
    [1.977_998_5, -2.428_592_2, 0.450_593_7],
    [0.025_904_037, 0.782_771_77, -0.808_675_77],
];
impl Selection for OkLab {
    #[inline]
    fn from_linear(&self, linear: Coords) -> Coords {
        linear
            .transform(&LMS_FROM_LINEAR)
            .map(f32::cbrt)
            .transform(&LAB_FROM_LMS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_matches_the_reference_values() {
        for (linear, lab) in [
            ([1., 1., 1.], [1., 0., 0.]),
            ([1., 0., 0.], [0.628, 0.225, 0.126]),
            ([0., 1., 0.], [0.866, -0.234, 0.179]),
            ([0., 0., 1.], [0.452, -0.032, -0.312]),
        ] {
            let out = OkLab.from_linear(Coords(linear));
            for (a, b) in out.0.iter().zip(lab) {
                assert!((a - b).abs() < 1e-3, "{out:?} {lab:?}");
            }
        }
    }

    #[test]
    fn srgb_roundtrips_through_linear() {
        for v in [0., 0.01, 0.2, 0.5, 1.] {
            assert!((linear_to_srgb(srgb_to_linear(v)) - v).abs() < 1e-5);
        }
    }
}
