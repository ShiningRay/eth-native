# eth-native Rust crate

This crate is compiled into `lib/eth/native/eth_native.{so,bundle,dll}` by
`rb_sys` and `rake-compiler`.

M0 exports exactly one function:

```rust
fn native_abi_version() -> u64 { 1 }
```

The Ruby loader compares the reported value with
`Eth::Native::NATIVE_ABI_VERSION` before marking the extension available.

RLP and ABI modules are intentionally absent until M1 and M3.
