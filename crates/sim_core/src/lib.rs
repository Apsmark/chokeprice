// SPDX-License-Identifier: MPL-2.0
//! Pure deterministic simulation core for Chokeprice.
//!
//! Intentionally contains zero rendering or networking dependencies.

/// Fixed-point scale factor (`1_000 == 1.000` milli-unit).
pub const MILLI_UNIT: i64 = 1_000;

#[cfg(test)]
mod tests {
    use super::MILLI_UNIT;

    #[test]
    fn milli_unit_scale_is_one_thousand() {
        assert_eq!(MILLI_UNIT, 1_000);
    }
}
