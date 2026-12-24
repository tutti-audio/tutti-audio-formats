//! The mathematical functions of `std`, for builds without it.
//!
//! The unit tests always have the ones of `std`.

/// The functions that `core` does not have.
pub(crate) trait Float {
    fn sin(self) -> Self;
    fn cos(self) -> Self;
    fn sqrt(self) -> Self;
    fn exp(self) -> Self;
    fn exp2(self) -> Self;
    fn atan(self) -> Self;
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

    fn exp(self) -> Self {
        libm::exp(self)
    }

    fn exp2(self) -> Self {
        libm::exp2(self)
    }

    fn atan(self) -> Self {
        libm::atan(self)
    }
}

/// The functions of `f32`.
pub(crate) trait SingleFloat {
    fn cos(self) -> Self;
    fn sqrt(self) -> Self;
    fn exp(self) -> Self;
    fn ln(self) -> Self;
}

impl SingleFloat for f32 {
    fn cos(self) -> Self {
        libm::cosf(self)
    }

    fn sqrt(self) -> Self {
        libm::sqrtf(self)
    }

    fn exp(self) -> Self {
        libm::expf(self)
    }

    fn ln(self) -> Self {
        libm::logf(self)
    }
}
