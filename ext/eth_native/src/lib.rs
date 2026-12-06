use magnus::{Error, Object, Ruby};

/// Native ABI version exported to Ruby.
///
/// The value is compared against `Eth::Native::NATIVE_ABI_VERSION` during
/// extension load so a mismatched binary fails before any accelerated method
/// can be called.
#[magnus::init]
fn init(ruby: &Ruby) -> Result<(), Error> {
    let module = ruby.define_module("EthNativeExt")?;
    module.define_singleton_method(
        "__native_abi_version__",
        magnus::function!(native_abi_version, 0),
    )?;
    Ok(())
}

fn native_abi_version() -> u64 {
    1
}
