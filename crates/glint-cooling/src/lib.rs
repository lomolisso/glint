//! Decides how fast fans and pumps run. Any doubt means full speed.
//! Apart from [`source`], no I/O and no clock: time is passed in.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

pub mod controller;
pub mod curve;
pub mod keeper;
pub mod source;
