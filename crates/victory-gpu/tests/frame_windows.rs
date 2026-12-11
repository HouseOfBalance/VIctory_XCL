// The presenter itself is Windows-only. Exercise its exact timing implementation
// on Linux/macOS as well, without a GPU, game image or vendor SDK.
#[cfg(not(windows))]
#[path = "../src/host/cadence.rs"]
mod cadence;
