//! Whole-payload RLP encoding and decoding for Ruby object trees.
//!
//! Semantics mirror the eth.rb 0.5.18 reference implementation (`Eth::Rlp::Encoder`
//! and `Eth::Rlp::Decoder`) byte for byte, including exception categories and
//! stable messages. Trees the reference implementation would route through
//! custom sedes, non-Array enumerables or `Rlp::Data` are rejected with the
//! dedicated `UnsupportedInput` exception so the Ruby compatibility layer can
//! delegate them to the pure-Ruby implementation; no other failure triggers a
//! fallback.

use std::borrow::Cow;

use magnus::{
    value::ReprValue, Error, ExceptionClass, Integer, Module, RArray, RClass, RString, Ruby, Value,
};

/// Maximum tree depth handled natively. Deeper trees are rejected as
/// unsupported so the Ruby fallback can apply its own reference behaviour
/// (including its stack-depth limits) without risking a Rust stack overflow.
const MAX_NATIVE_DEPTH: usize = 256;

const ORD_NIL: &str = "undefined method 'ord' for nil";
const UNPACK_NIL: &str = "undefined method 'unpack' for nil";
const SHORT_AS_SINGLE: &str = "Encoded as short string although single byte was possible";
const ZERO_LEN: &str = "Length starts with zero bytes";
const LONG_STR_SHORT: &str = "Long string prefix used for short string";
const LONG_LIST_SHORT: &str = "Long list prefix used for short list";
const LIST_TOO_SMALL: &str = "List length prefix announced a too small length";
const BIGNUM_SLICE: &str = "bignum too big to convert into 'long'";

/// Largest value a Ruby `long` can hold; String slices beyond it raise.
const LONG_MAX: i64 = i64::MAX / 2 * 2 + 1; // 2^63 - 1 on 64-bit

/// Payloads longer than this become shared substrings instead of copies.
const SHARED_SLICE_THRESHOLD: usize = 256;

// ---------------------------------------------------------------------------
// entry points
// ---------------------------------------------------------------------------

/// Decodes RLP bytes (hex-or-binary, per the reference heuristic) into
/// `String`/`Array` trees, mirroring the reference decoder including its
/// canonical checks, boundary behaviour and stable messages.
pub fn decode_entry(ruby: &Ruby, input: Value) -> Result<Value, Error> {
    let rstr = match RString::from_value(input) {
        Some(s) => s,
        // The Ruby wrapper validates the exact type first; kept defensive.
        None => {
            return Err(decoding_error(
                ruby,
                "Cannot decode rlp string: input must be a String".to_owned(),
            ))
        }
    };
    let data = {
        // Reserve first (this allocation may run GC or compaction), then
        // take a fresh borrow and copy it without any further allocation.
        let len = unsafe { rstr.as_slice() }.len();
        let mut copy = Vec::with_capacity(len);
        copy.extend_from_slice(unsafe { rstr.as_slice() });
        copy
    };

    match decode_item(ruby, rstr, &data, 0, 0) {
        Ok((value, next)) if next == data.len() as u128 => Ok(value),
        Ok((_, next)) => {
            let superfluous = data.len() as i128 - next as i128;
            Err(decoding_error(
                ruby,
                format!("RLP string ends with {superfluous} superfluous bytes"),
            ))
        }
        Err(DecFail::Unsupported) => Err(unsupported_error(ruby)),
        Err(DecFail::Inner(inner)) => Err(decoding_error(
            ruby,
            format!("Cannot decode rlp string: {inner}"),
        )),
    }
}

// ---------------------------------------------------------------------------
// shared helpers
// ---------------------------------------------------------------------------

struct Classes {
    string: RClass,
    array: RClass,
}

impl Classes {
    fn fetch(ruby: &Ruby) -> Result<Self, Error> {
        Ok(Self {
            string: fetch_class(ruby, "String")?,
            array: fetch_class(ruby, "Array")?,
        })
    }
}

fn fetch_class(ruby: &Ruby, name: &str) -> Result<RClass, Error> {
    let value: Value = ruby.class_object().const_get(name)?;
    RClass::from_value(value).ok_or_else(|| {
        Error::new(
            ruby.exception_runtime_error(),
            format!("expected class {name}"),
        )
    })
}

fn rlp_exceptions(ruby: &Ruby) -> Result<(ExceptionClass, ExceptionClass, ExceptionClass), Error> {
    let eth: magnus::RModule = ruby.class_object().const_get("Eth")?;
    let native: magnus::RModule = eth.const_get("Native")?;
    let rlp: magnus::RModule = native.const_get("Rlp")?;
    Ok((
        exception_class(ruby, &rlp, "UnsupportedInput")?,
        exception_class(ruby, &rlp, "EncodingError")?,
        exception_class(ruby, &rlp, "DecodingError")?,
    ))
}

fn exception_class(
    ruby: &Ruby,
    rlp: &magnus::RModule,
    name: &str,
) -> Result<ExceptionClass, Error> {
    let value: Value = rlp.const_get(name)?;
    ExceptionClass::from_value(value).ok_or_else(|| {
        Error::new(
            ruby.exception_runtime_error(),
            format!("Eth::Native::Rlp::{name} is not an exception class"),
        )
    })
}

fn unsupported_error(ruby: &Ruby) -> Error {
    match rlp_exceptions(ruby) {
        Ok((unsupported, _, _)) => Error::new(
            unsupported,
            "input is reserved for the pure-Ruby RLP implementation",
        ),
        Err(err) => err,
    }
}

fn decoding_error(ruby: &Ruby, message: String) -> Error {
    match rlp_exceptions(ruby) {
        Ok((_, _, decoding)) => Error::new(decoding, message),
        Err(err) => err,
    }
}

// ---------------------------------------------------------------------------
// encoding
// ---------------------------------------------------------------------------

enum Fail {
    /// Input belongs to the pure-Ruby implementation; the wrapper falls back.
    Unsupported,
    /// A real error; propagated as-is.
    Native(Error),
}

impl From<Error> for Fail {
    fn from(err: Error) -> Self {
        Fail::Native(err)
    }
}

/// Encodes in two passes over the tree: measure the exact encoded size, then
/// write into a pre-sized Ruby string. Every payload byte is copied exactly
/// once and no Ruby allocation happens while a Ruby string buffer is
/// borrowed, so the borrows stay valid even under GC compaction.
pub fn encode_entry(ruby: &Ruby, obj: Value) -> Result<RString, Error> {
    let classes = Classes::fetch(ruby)?;
    let total = match measure_item(&classes, obj, 0) {
        Ok(size) => size,
        Err(Fail::Unsupported) => return Err(unsupported_error(ruby)),
        Err(Fail::Native(err)) => return Err(err),
    };
    let out = ruby.str_buf_new(total);
    match write_item(&classes, out, obj, 0) {
        Ok(()) => Ok(out),
        Err(Fail::Unsupported) => Err(unsupported_error(ruby)),
        Err(Fail::Native(err)) => Err(err),
    }
}

/// Integers (fixnum, bignum and subclasses), matching `Sedes.infer`'s
/// `is_a?(Integer) && obj >= 0` branch. Negatives go back to Ruby so the
/// reference raises its own `TypeError`.
fn measure_item(classes: &Classes, value: Value, depth: usize) -> Result<usize, Fail> {
    if let Some(int) = Integer::from_value(value) {
        return measure_integer(int, value);
    }

    // Exact String instances. `Rlp::Data` and other subclasses fall back to
    // Ruby, where `Binary.valid_type?` rejects them with a `TypeError`.
    if value.class().equal(classes.string)? {
        let s = RString::from_value(value).ok_or(Fail::Unsupported)?;
        // Borrow only; no allocation happens before the borrow is dropped.
        let bytes = unsafe { s.as_slice() };
        return Ok(encoded_string_size(bytes));
    }

    // Exact Array instances. Other enumerables (Hash, Set, custom sedes,
    // ...) fall back to Ruby.
    if value.class().equal(classes.array)? {
        if depth >= MAX_NATIVE_DEPTH {
            return Err(Fail::Unsupported);
        }
        let ary = RArray::from_value(value).ok_or(Fail::Unsupported)?;
        let mut payload = 0usize;
        for i in 0..ary.len() {
            let child: Value = ary.entry(i as isize)?;
            payload += measure_item(classes, child, depth + 1)?;
        }
        return Ok(length_prefix_size(payload) + payload);
    }

    Err(Fail::Unsupported)
}

fn write_item(classes: &Classes, out: RString, value: Value, depth: usize) -> Result<(), Fail> {
    if let Some(int) = Integer::from_value(value) {
        return write_integer(out, int, value);
    }

    if value.class().equal(classes.string)? {
        let s = RString::from_value(value).ok_or(Fail::Unsupported)?;
        // `as_slice` borrows the Ruby string buffer. The write pass performs
        // no Ruby allocation while the borrow is live (the output string is
        // pre-sized; `cat` only writes into it), keeping the borrow stable.
        let bytes = unsafe { s.as_slice() };
        push_string_payload(out, bytes);
        return Ok(());
    }

    if value.class().equal(classes.array)? {
        if depth >= MAX_NATIVE_DEPTH {
            return Err(Fail::Unsupported);
        }
        let ary = RArray::from_value(value).ok_or(Fail::Unsupported)?;
        let mut payload = 0usize;
        for i in 0..ary.len() {
            let child: Value = ary.entry(i as isize)?;
            payload += measure_item(classes, child, depth + 1)?;
        }
        push_length_prefix(out, payload, 0xc0);
        for i in 0..ary.len() {
            let child: Value = ary.entry(i as isize)?;
            write_item(classes, out, child, depth + 1)?;
        }
        return Ok(());
    }

    Err(Fail::Unsupported)
}

fn measure_integer(int: Integer, value: Value) -> Result<usize, Fail> {
    // Fast path: everything that fits in an i64 (all fixnums).
    if let Ok(n) = int.to_i64() {
        if n < 0 {
            return Err(Fail::Unsupported);
        }
        return Ok(encoded_int_value_size(n as u128));
    }
    // Mid path: positive values up to u128.
    if let Ok(n) = int.to_u128() {
        return Ok(encoded_int_value_size(n));
    }
    // Negative bignums that still fit in i128.
    if let Ok(n) = int.to_i128() {
        if n < 0 {
            return Err(Fail::Unsupported);
        }
        return Ok(encoded_int_value_size(n as u128));
    }
    // Large bignums: sign and hex digits via Ruby (cold path). Their
    // payloads always span multiple bytes, so the single-byte rule of the
    // string encoding never applies.
    let negative: bool = value.funcall("<", (0,))?;
    if negative {
        return Err(Fail::Unsupported);
    }
    let hex: String = value.funcall("to_s", (16,))?;
    let len = hex_to_be_len(&hex);
    Ok(length_prefix_size(len) + len)
}

fn write_integer(out: RString, int: Integer, value: Value) -> Result<(), Fail> {
    if let Ok(n) = int.to_i64() {
        if n < 0 {
            return Err(Fail::Unsupported);
        }
        return write_int_payload(out, n as u128);
    }
    if let Ok(n) = int.to_u128() {
        return write_int_payload(out, n);
    }
    if let Ok(n) = int.to_i128() {
        if n < 0 {
            return Err(Fail::Unsupported);
        }
        return write_int_payload(out, n as u128);
    }
    let negative: bool = value.funcall("<", (0,))?;
    if negative {
        return Err(Fail::Unsupported);
    }
    let hex: String = value.funcall("to_s", (16,))?;
    push_string_payload(out, &hex_to_be_bytes(&hex));
    Ok(())
}

fn write_int_payload(out: RString, n: u128) -> Result<(), Fail> {
    if n == 0 {
        push_length_prefix(out, 0, 0x80);
        return Ok(());
    }
    if n < 0x80 {
        out.cat([n as u8]);
        return Ok(());
    }
    let (len, bytes) = be_bytes128(n);
    push_length_prefix(out, len, 0x80);
    out.cat(&bytes[..len]);
    Ok(())
}

/// Minimal big-endian byte length of `n`; `0` encodes as the empty payload.
fn min_be_len(n: u128) -> usize {
    be_bytes128(n).0
}

/// Minimal big-endian bytes, front-aligned with their length.
fn be_bytes128(n: u128) -> (usize, [u8; 16]) {
    let be = n.to_be_bytes();
    if n == 0 {
        return (0, be);
    }
    let first = be.iter().position(|&b| b != 0).expect("nonzero");
    let len = 16 - first;
    let mut out = [0u8; 16];
    out.copy_from_slice(&be);
    out.rotate_left(first);
    (len, out)
}

/// Encoded size of a non-negative integer value: values below 0x80 are
/// their own single-byte encoding, `0` is the empty payload (0x80), and
/// everything else gets a length prefix around its minimal bytes.
fn encoded_int_value_size(n: u128) -> usize {
    if n < 0x80 {
        1
    } else {
        let len = min_be_len(n);
        length_prefix_size(len) + len
    }
}

fn encoded_string_size(payload: &[u8]) -> usize {
    if payload.len() == 1 && payload[0] < 0x80 {
        1
    } else {
        length_prefix_size(payload.len()) + payload.len()
    }
}

fn length_prefix_size(length: usize) -> usize {
    if length < 56 {
        1
    } else {
        1 + min_be_len(length as u128)
    }
}

/// Hex digits (no leading zeros, as produced by `Integer#to_s(16)`) to
/// minimal big-endian bytes, padding odd lengths like `Util#int_to_big_endian`.
fn hex_to_be_bytes(hex: &str) -> Vec<u8> {
    let padded: Cow<[u8]> = if hex.len() % 2 == 1 {
        let mut h = Vec::with_capacity(hex.len() + 1);
        h.push(b'0');
        h.extend_from_slice(hex.as_bytes());
        Cow::Owned(h)
    } else {
        Cow::Borrowed(hex.as_bytes())
    };
    padded
        .chunks_exact(2)
        .map(|pair| (nibble(pair[0]) << 4) | nibble(pair[1]))
        .collect()
}

fn hex_to_be_len(hex: &str) -> usize {
    hex.len().div_ceil(2)
}

fn nibble(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => unreachable!("only called with validated hex digits"),
    }
}

fn push_string_payload(out: RString, payload: &[u8]) {
    if payload.len() == 1 && payload[0] < 0x80 {
        out.cat(&payload[..1]);
    } else {
        push_length_prefix(out, payload.len(), 0x80);
        out.cat(payload);
    }
}

fn push_length_prefix(out: RString, length: usize, offset: u8) {
    if length < 56 {
        out.cat([offset + length as u8]);
    } else {
        // On 64-bit platforms `length >= 256**8` is unreachable, matching
        // eth.rb where the `EncodingError` raise is equally unreachable.
        let (len, bytes) = be_bytes128(length as u128);
        debug_assert!(len <= 8, "Length greater than 256**8");
        out.cat([offset + 55 + len as u8]);
        out.cat(&bytes[..len]);
    }
}

// ---------------------------------------------------------------------------
// decoding
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum DecFail {
    /// Deep trees fall back to the reference decoder.
    Unsupported,
    /// A reference-internal failure; wrapped as
    /// "Cannot decode rlp string: {inner}" like eth.rb's rescue.
    Inner(Cow<'static, str>),
}

impl From<Cow<'static, str>> for DecFail {
    fn from(inner: Cow<'static, str>) -> Self {
        DecFail::Inner(inner)
    }
}

impl From<&'static str> for DecFail {
    fn from(inner: &'static str) -> Self {
        DecFail::Inner(Cow::Borrowed(inner))
    }
}

impl From<Error> for DecFail {
    fn from(err: Error) -> Self {
        DecFail::Inner(Cow::Owned(format!("internal error: {err}")))
    }
}

fn byte_at(data: &[u8], i: u128) -> Option<u8> {
    if i < data.len() as u128 {
        Some(data[i as usize])
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Str,
    List,
}

/// Mirrors `Decoder#consume_length_prefix`, including its nil-byte semantics.
fn consume_prefix(data: &[u8], start: u128) -> Result<(Kind, u128, u128), DecFail> {
    let b0 = byte_at(data, start).ok_or(ORD_NIL)?;

    if b0 < 0x80 {
        return Ok((Kind::Str, 1, start));
    }
    if b0 < 0xb8 {
        let length = (b0 - 0x80) as u128;
        if length == 1 {
            let b1 = byte_at(data, start + 1).ok_or(ORD_NIL)?;
            if b1 < 0x80 {
                return Err(SHORT_AS_SINGLE.into());
            }
        }
        return Ok((Kind::Str, length, start + 1));
    }
    if b0 < 0xc0 {
        let ll = (b0 - 183) as u128; // b0 - 0x80 - 56 + 1
        enforce_no_zero_bytes(data, start)?;
        let length = length_from_prefix(data, start + 1, ll)?;
        if length < 56 {
            return Err(LONG_STR_SHORT.into());
        }
        return Ok((Kind::Str, length, start + 1 + ll));
    }
    if b0 < 0xf8 {
        return Ok((Kind::List, (b0 - 0xc0) as u128, start + 1));
    }

    let ll = (b0 - 247) as u128; // b0 - 0xc0 - 56 + 1
    enforce_no_zero_bytes(data, start)?;
    let length = length_from_prefix(data, start + 1, ll)?;
    if length < 56 {
        return Err(LONG_LIST_SHORT.into());
    }
    Ok((Kind::List, length, start + 1 + ll))
}

/// Only the first length byte is checked, exactly like
/// `Decoder#enforce_no_zero_bytes` (a missing byte compares unequal to 0x00).
fn enforce_no_zero_bytes(data: &[u8], start: u128) -> Result<(), DecFail> {
    if byte_at(data, start + 1) == Some(0) {
        Err(ZERO_LEN.into())
    } else {
        Ok(())
    }
}

/// Big-endian length from the prefix bytes. Truncated prefixes decode from
/// the bytes available (`Util#big_endian_to_int` of an empty slice is 0);
/// a slice starting past the end is nil in Ruby, which surfaces as the
/// wrapped `unpack` NoMethodError.
fn length_from_prefix(data: &[u8], from: u128, ll: u128) -> Result<u128, DecFail> {
    if from > data.len() as u128 {
        return Err(UNPACK_NIL.into());
    }
    let begin = from as usize;
    let end = (from + ll).min(data.len() as u128) as usize;
    let mut value: u128 = 0;
    for &b in &data[begin..end] {
        value = (value << 8) | b as u128;
    }
    Ok(value)
}

/// Mirrors `Decoder#consume_item`/`consume_payload`. Truncated payloads yield
/// the bytes available and advance the cursor by the claimed length, matching
/// Ruby slicing; overshooting cursors always trip a boundary check later, so
/// such values never reach the caller.
fn decode_item(
    ruby: &Ruby,
    input: RString,
    data: &[u8],
    start: u128,
    depth: usize,
) -> Result<(Value, u128), DecFail> {
    let (kind, length, payload_start) = consume_prefix(data, start)?;

    match kind {
        Kind::Str => {
            // Ruby slices the payload with `rlp[start...(start + length)]`;
            // an end beyond `long` raises a RangeError that the decoder's
            // rescue wraps into a DecodingError. Replicate that threshold
            // instead of quietly truncating.
            let end = payload_start.saturating_add(length);
            if end > LONG_MAX as u128 {
                return Err(BIGNUM_SLICE.into());
            }
            let begin = payload_start.min(data.len() as u128) as usize;
            let end = end.min(data.len() as u128) as usize;
            let value = if end - begin > SHARED_SLICE_THRESHOLD {
                // Large payloads become shared substrings (`rb_str_subseq`
                // semantics of `String#[]`), avoiding a full copy; Ruby keeps
                // the parent buffer alive through the shared reference.
                input.funcall("byteslice", (begin, end - begin))?
            } else {
                ruby.str_from_slice(&data[begin..end]).as_value()
            };
            Ok((value, payload_start + length))
        }
        Kind::List => {
            if depth >= MAX_NATIVE_DEPTH {
                return Err(DecFail::Unsupported);
            }
            let capacity = if length <= data.len() as u128 {
                length as usize
            } else {
                4
            };
            let items = ruby.ary_new_capa(capacity);
            let payload_end = payload_start + length;
            let mut next = payload_start;
            while next < payload_end {
                let (item, after) = decode_item(ruby, input, data, next, depth + 1)?;
                items.push(item)?;
                next = after;
            }
            if next > payload_end {
                return Err(LIST_TOO_SMALL.into());
            }
            Ok((items.as_value(), next))
        }
    }
}

// ---------------------------------------------------------------------------
// pure unit tests (no Ruby runtime involved)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn be_bytes128_matches_reference_shapes() {
        assert_eq!(min_be_len(0), 0);
        let (len, bytes) = be_bytes128(1);
        assert_eq!((len, &bytes[..len]), (1, &[0x01][..]));
        let (len, bytes) = be_bytes128(0x80);
        assert_eq!((len, &bytes[..len]), (1, &[0x80][..]));
        let (len, bytes) = be_bytes128(1024);
        assert_eq!((len, &bytes[..len]), (2, &[0x04, 0x00][..]));
        let (len, bytes) = be_bytes128(u128::MAX);
        assert_eq!((len, &bytes[..len]), (16, &[0xff; 16][..]));
    }

    #[test]
    fn encoded_sizes_match_reference_shapes() {
        assert_eq!(encoded_string_size(b""), 1);
        assert_eq!(encoded_string_size(b"\x00"), 1);
        assert_eq!(encoded_string_size(b"\x7f"), 1);
        assert_eq!(encoded_string_size(b"\x80"), 2);
        assert_eq!(encoded_string_size(b"dog"), 4);
        assert_eq!(encoded_string_size(&[b'x'; 55]), 56);
        assert_eq!(encoded_string_size(&[b'x'; 56]), 58);
        assert_eq!(encoded_int_value_size(0), 1);
        assert_eq!(encoded_int_value_size(1), 1);
        assert_eq!(encoded_int_value_size(127), 1);
        assert_eq!(encoded_int_value_size(128), 2);
        assert_eq!(encoded_int_value_size(255), 2);
        assert_eq!(encoded_int_value_size(256), 3);
        assert_eq!(length_prefix_size(55), 1);
        assert_eq!(length_prefix_size(56), 2);
        assert_eq!(length_prefix_size(u64::MAX as usize), 9);
    }

    #[test]
    fn hex_to_be_bytes_pads_odd_lengths() {
        assert_eq!(hex_to_be_bytes("0"), vec![0x00]);
        assert_eq!(hex_to_be_bytes("1"), vec![0x01]);
        assert_eq!(hex_to_be_bytes("1234"), vec![0x12, 0x34]);
        assert_eq!(hex_to_be_bytes("123"), vec![0x01, 0x23]);
    }

    fn prefix(data: &[u8]) -> (Kind, u128, u128) {
        consume_prefix(data, 0).unwrap()
    }

    fn prefix_err(data: &[u8]) -> Cow<'static, str> {
        match consume_prefix(data, 0) {
            Err(DecFail::Inner(msg)) => msg,
            other => panic!("expected inner error, got {other:?}"),
        }
    }

    #[test]
    fn prefix_ranges() {
        assert_eq!(prefix(b"\x00"), (Kind::Str, 1, 0));
        assert_eq!(prefix(b"\x7f"), (Kind::Str, 1, 0));
        assert_eq!(prefix(b"\x80\x01"), (Kind::Str, 0, 1));
        assert_eq!(prefix(b"\x81\x80"), (Kind::Str, 1, 1));
        assert_eq!(prefix(b"\xb7\x37"), (Kind::Str, 55, 1));
        assert_eq!(prefix(b"\xb8\x38"), (Kind::Str, 56, 2));
        assert_eq!(
            prefix(b"\xbf\xff\xff\xff\xff\xff\xff\xff\xff"),
            (Kind::Str, u128::from(u64::MAX), 9),
        );
        assert_eq!(prefix(b"\xc0"), (Kind::List, 0, 1));
        assert_eq!(prefix(b"\xf7\x37"), (Kind::List, 55, 1));
        assert_eq!(prefix(b"\xf8\x38"), (Kind::List, 56, 2));
    }

    #[test]
    fn prefix_canonical_errors() {
        assert_eq!(prefix_err(b"\x81\x00"), SHORT_AS_SINGLE);
        assert_eq!(prefix_err(b"\xb8\x05"), LONG_STR_SHORT);
        assert_eq!(prefix_err(b"\xf8\x05"), LONG_LIST_SHORT);
        assert_eq!(prefix_err(b"\xb8\x00\x61\x62\x63\x64"), ZERO_LEN);
        assert_eq!(prefix_err(b"\xf8\x00\x61\x62\x63\x64"), ZERO_LEN);
        assert_eq!(prefix_err(b"\x81"), ORD_NIL);
    }

    #[test]
    fn prefix_truncated_length_decodes_from_available_bytes() {
        // Ruby: rlp[1...2] of "\xb8\x01" is "" -> length 0 -> "Long string
        // prefix used for short string".
        assert_eq!(prefix_err(b"\xb8\x01"), LONG_STR_SHORT);
        // Ruby: rlp[1...3] of "\xb9\x02\x38" is "\x02\x38" -> 0x238 (>= 56).
        assert_eq!(prefix(b"\xb9\x02\x38"), (Kind::Str, 0x238, 3));
    }
}
