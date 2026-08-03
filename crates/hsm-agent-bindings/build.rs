//! Build plumbing for the optional Node addon.
//!
//! `napi_build::setup()` emits the linker flags a `.node` addon needs. It runs
//! only under the `node` feature, so an ordinary build of this crate requires
//! no Node toolchain and no napi dependency at all.

fn main() {
    #[cfg(feature = "node")]
    napi_build::setup();
}
