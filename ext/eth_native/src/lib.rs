mod abi;
mod rlp;

use magnus::{function, Object, Ruby};

/// Native ABI version exported to Ruby.
///
/// The value is compared against `Eth::Native::NATIVE_ABI_VERSION` during
/// extension load so a mismatched binary fails before any accelerated method
/// can be called.
#[magnus::init]
fn init(ruby: &Ruby) -> Result<(), magnus::Error> {
    let module = ruby.define_module("EthNativeExt")?;
    module.define_singleton_method("__native_abi_version__", function!(native_abi_version, 0))?;
    module.define_singleton_method("__rlp_encode__", function!(rlp::encode_entry, 1))?;
    module.define_singleton_method("__rlp_decode__", function!(rlp::decode_entry, 1))?;
    module.define_singleton_method("__abi_compile__", function!(abi::compile_entry, 1))?;
    module.define_singleton_method("__abi_encode__", function!(abi::encode_entry, 2))?;
    module.define_singleton_method("__abi_decode__", function!(abi::decode_entry, 2))?;
    module.define_singleton_method("__abi_decode_many__", function!(abi::decode_many_entry, 2))?;
    module.define_singleton_method(
        "__abi_packed_compile__",
        function!(abi::packed_compile_entry, 1),
    )?;
    module.define_singleton_method(
        "__abi_packed_encode__",
        function!(abi::packed_encode_entry, 2),
    )?;
    abi::init(ruby)?;
    Ok(())
}

fn native_abi_version() -> u64 {
    1
}
