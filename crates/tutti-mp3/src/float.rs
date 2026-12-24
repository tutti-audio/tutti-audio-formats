//! The mathematical functions of `std`, for builds without it.
//!
//! The unit tests always have the ones of `std`.

/// The functions that `core` does not have.
pub(crate) trait Float {
    fn sin(self) -> Self;
    fn cos(self) -> Self;
    fn sqrt(self) -> Self;
    fn powf(self, exponent: Self) -> Self;
}

impl Float for f64 {
    fn sin(self) -> Self {
        libm::sin(self)
    }

    fn cos(self) -> Self {
        libm::cos(self)
    }

    fn sqrt(self) -> Self {
        libm::sqrt(self)
    }

    fn powf(self, exponent: Self) -> Self {
        libm::pow(self, exponent)
    }
}

/// The functions of `f32`.
pub(crate) trait SingleFloat: Sized {
    fn sin_cos(self) -> (Self, Self);
    fn sqrt(self) -> Self;
    fn powi(self, exponent: i32) -> Self;
}

impl SingleFloat for f32 {
    fn sin_cos(self) -> (Self, Self) {
        libm::sincosf(self)
    }

    fn sqrt(self) -> Self {
        libm::sqrtf(self)
    }

    fn powi(self, exponent: i32) -> Self {
        libm::powf(self, exponent as f32)
    }
}
