/// The type of the channels of a [`Color`], and its scale.
pub trait Channel: Copy {
    /// The value that stands for one: a full channel, or an opaque alpha.
    const MAX: Self;

    /// The channel scaled to `[0, 1]`.
    fn to_unit(self) -> f32;
}

impl Channel for u8 {
    const MAX: Self = u8::MAX;

    #[inline]
    fn to_unit(self) -> f32 {
        f32::from(self) / 255.
    }
}

impl Channel for f32 {
    const MAX: Self = 1.;

    #[inline]
    fn to_unit(self) -> f32 {
        self
    }
}

/// Decodes a channel of gamma-encoded sRGB, in `[0, 1]`, to linear light.
#[inline]
pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// The color of a pixel or a thread.
///
/// The channels are always gamma-encoded sRGB, the usual encoding of image
/// files and color pickers: `0..=255` as `u8`, `0.0..=1.0` as `f32`. Nothing
/// checks it, so a color in linear light has to be encoded first.
///
/// The alpha is straight, not premultiplied: a half transparent pure red is
/// `[1., 0., 0., 0.5]`, not `[0.5, 0., 0., 0.5]`.
pub trait Color {
    type Unit: Channel;

    fn r(&self) -> Self::Unit;
    fn g(&self) -> Self::Unit;
    fn b(&self) -> Self::Unit;

    /// Opacity. The colors without alpha are opaque.
    #[inline]
    fn a(&self) -> Self::Unit {
        Self::Unit::MAX
    }

    #[inline]
    fn rgb(&self) -> [Self::Unit; 3] {
        [self.r(), self.g(), self.b()]
    }
}

impl<C: Color + ?Sized> Color for &C {
    type Unit = C::Unit;

    #[inline]
    fn r(&self) -> C::Unit {
        (**self).r()
    }

    #[inline]
    fn g(&self) -> C::Unit {
        (**self).g()
    }

    #[inline]
    fn b(&self) -> C::Unit {
        (**self).b()
    }

    #[inline]
    fn a(&self) -> C::Unit {
        (**self).a()
    }
}

impl<T: Channel> Color for (T, T, T) {
    type Unit = T;

    #[inline]
    fn r(&self) -> T {
        self.0
    }

    #[inline]
    fn g(&self) -> T {
        self.1
    }

    #[inline]
    fn b(&self) -> T {
        self.2
    }
}

impl<T: Channel> Color for [T; 3] {
    type Unit = T;

    #[inline]
    fn r(&self) -> T {
        self[0]
    }

    #[inline]
    fn g(&self) -> T {
        self[1]
    }

    #[inline]
    fn b(&self) -> T {
        self[2]
    }
}

#[cfg(feature = "image")]
impl<T: Channel> Color for image::Rgb<T> {
    type Unit = T;

    fn r(&self) -> T {
        self.0[0]
    }

    fn g(&self) -> T {
        self.0[1]
    }

    fn b(&self) -> T {
        self.0[2]
    }
}

impl<T: Channel> Color for (T, T, T, T) {
    type Unit = T;

    #[inline]
    fn r(&self) -> T {
        self.0
    }

    #[inline]
    fn g(&self) -> T {
        self.1
    }

    #[inline]
    fn b(&self) -> T {
        self.2
    }

    #[inline]
    fn a(&self) -> T {
        self.3
    }
}

impl<T: Channel> Color for [T; 4] {
    type Unit = T;

    #[inline]
    fn r(&self) -> T {
        self[0]
    }

    #[inline]
    fn g(&self) -> T {
        self[1]
    }

    #[inline]
    fn b(&self) -> T {
        self[2]
    }

    #[inline]
    fn a(&self) -> T {
        self[3]
    }
}

#[cfg(feature = "image")]
impl<T: Channel> Color for image::Rgba<T> {
    type Unit = T;

    #[inline]
    fn r(&self) -> T {
        self.0[0]
    }

    #[inline]
    fn g(&self) -> T {
        self.0[1]
    }

    #[inline]
    fn b(&self) -> T {
        self.0[2]
    }

    #[inline]
    fn a(&self) -> T {
        self.0[3]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(color: impl Color) -> [f32; 4] {
        [color.r(), color.g(), color.b(), color.a()].map(Channel::to_unit)
    }

    #[test]
    fn colors_without_alpha_are_opaque() {
        assert_eq!(unit([255u8, 0, 51]), [1., 0., 0.2, 1.]);
        assert_eq!(unit((1f32, 0., 0.2)), [1., 0., 0.2, 1.]);
        assert_eq!(unit(&[0u8; 3]), [0., 0., 0., 1.]);
    }

    #[test]
    fn the_alpha_is_the_fourth_channel() {
        assert_eq!(unit([255u8, 0, 0, 51]), [1., 0., 0., 0.2]);
        assert_eq!(unit((1f32, 0., 0., 0.2)), [1., 0., 0., 0.2]);
        // Through a reference too, not the opaque default.
        assert_eq!(unit(&[255u8, 0, 0, 51]), [1., 0., 0., 0.2]);
    }

    #[cfg(feature = "image")]
    #[test]
    fn pixels_of_the_image_crate_are_colors() {
        assert_eq!(unit(image::Rgb([255u8, 0, 0])), [1., 0., 0., 1.]);
        assert_eq!(unit(image::Rgba([255u8, 0, 0, 51])), [1., 0., 0., 0.2]);
    }
}
