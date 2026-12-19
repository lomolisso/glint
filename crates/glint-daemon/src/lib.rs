//! The daemon: one thread per device or bus, one for cooling, one for effects and one per client.

/// Runs until a signal arrives, then releases every device.
pub fn run() -> anyhow::Result<()> {
    anyhow::bail!("the daemon is not implemented yet")
}

/// Releases devices that a crashed daemon left behind, from their markers.
pub fn release() -> anyhow::Result<()> {
    anyhow::bail!("release is not implemented yet")
}
