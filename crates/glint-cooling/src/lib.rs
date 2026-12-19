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

/// A pump on 0, a fan on 1 and a fan that may stop on 2.
#[cfg(test)]
fn test_channels() -> Vec<glint_core::CoolingChannel> {
    use glint_core::data::{CoolingRule, channels};
    use glint_core::types::{Role, Roles};

    let rule = |channel, role, zero_rpm| CoolingRule {
        channel,
        name: format!("channel {channel}"),
        role,
        ask: false,
        min_percent: None,
        zero_rpm,
        evidence: None,
    };
    let rules = [
        rule(0, Role::Pump, false),
        rule(1, Role::Fan, false),
        rule(2, Role::Fan, true),
    ];
    channels(&rules, &[0, 1, 2], &Roles::new())
}
