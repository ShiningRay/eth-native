//! Compiled-schema ABI encoding and decoding.
//!
//! Ruby owns the authoritative `Eth::Abi::Type` parsing and compiles each
//! type tree into a descriptor; this module validates the descriptor into an
//! immutable [`Schema`] and performs whole-payload encode/decode in one
//! boundary crossing. Semantics mirror eth.rb 0.5.18 (`Abi.encode/decode`,
//! `Encoder.type`, `Decoder.type`) including exception categories and stable
//! messages. Values the reference would coerce through BigDecimal (decimal
//! float strings, BigDecimal objects) are rejected as unsupported so the
//! Ruby layer can fall back explicitly.

use std::borrow::Cow;

use magnus::r_hash::ForEach;
use magnus::{
    value::ReprValue, wrap, Error, ExceptionClass, Float, Integer, Module, RArray, RHash, RString,
    Ruby, TryConvert, Value,
};

/// Payloads longer than this become shared substrings on decode.
const SHARED_SLICE_THRESHOLD: usize = 256;

/// Largest value a Ruby `long` can hold; index arithmetic beyond it raises
/// a RangeError the reference surfaces raw.
const LONG_MAX: u128 = (i64::MAX / 2 * 2 + 1) as u128;

// ---------------------------------------------------------------------------
// schema
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Schema {
    UInt(u32),
    Int(u32),
    Bool,
    Address,
    Hash(u32),
    BytesN(u32),
    Str,
    Bytes,
    /// `0` marks a dynamic length.
    Array(Box<Schema>, usize),
    Tuple(Vec<(Option<String>, Schema)>),
    /// Packed fixed-point only (`ufixed`/`fixed`XxY): byte size and decimal
    /// count follow the reference `Packed::Encoder` parameter mapping.
    Fixed {
        signed: bool,
        byte_size: usize,
        decimals: u32,
    },
}

impl Schema {
    /// Mirrors `Eth::Abi::Type#size`; `None` marks a dynamic type.
    fn size(&self) -> Option<usize> {
        match self {
            Schema::Array(elem, len) => {
                if *len != 0 {
                    elem.size().map(|s| s * len)
                } else {
                    None
                }
            }
            Schema::Tuple(comps) => {
                let mut total = 0usize;
                for (_, comp) in comps {
                    total += comp.size()?;
                }
                Some(total)
            }
            Schema::Str | Schema::Bytes | Schema::Fixed { .. } => None,
            _ => Some(32),
        }
    }

    fn dynamic(&self) -> bool {
        self.size().is_none()
    }
}

/// Wraps compiled schemas as an immutable Ruby object so callers compile
/// once (e.g. at contract-function init) and reuse the handle.
#[wrap(class = "EthNativeAbiSchema", free_immediately)]
pub struct AbiSchemaWrap {
    schemas: Vec<Schema>,
}

/// Defines the schema wrapper class; called from the extension init.
pub fn init(ruby: &Ruby) -> Result<(), Error> {
    ruby.define_class("EthNativeAbiSchema", ruby.class_object())?;
    Ok(())
}

// ---------------------------------------------------------------------------
// exceptions
// ---------------------------------------------------------------------------

struct AbiErrors {
    unsupported_type: ExceptionClass,
    unsupported_input: ExceptionClass,
    encoding: ExceptionClass,
    decoding: ExceptionClass,
    value_out_of_bounds: ExceptionClass,
}

fn abi_errors(ruby: &Ruby) -> Result<AbiErrors, Error> {
    let eth: magnus::RModule = ruby.class_object().const_get("Eth")?;
    let native: magnus::RModule = eth.const_get("Native")?;
    let abi: magnus::RModule = native.const_get("Abi")?;
    Ok(AbiErrors {
        unsupported_type: exception_class(ruby, &abi, "UnsupportedType")?,
        unsupported_input: exception_class(ruby, &abi, "UnsupportedInput")?,
        encoding: exception_class(ruby, &abi, "EncodingError")?,
        decoding: exception_class(ruby, &abi, "DecodingError")?,
        value_out_of_bounds: exception_class(ruby, &abi, "ValueOutOfBounds")?,
    })
}

fn exception_class(
    ruby: &Ruby,
    module: &magnus::RModule,
    name: &str,
) -> Result<ExceptionClass, Error> {
    let value: Value = module.const_get(name)?;
    ExceptionClass::from_value(value).ok_or_else(|| {
        Error::new(
            ruby.exception_runtime_error(),
            format!("Eth::Native::Abi::{name} is not an exception class"),
        )
    })
}

// ---------------------------------------------------------------------------
// failures
// ---------------------------------------------------------------------------

enum Fail {
    /// Value shapes reserved for the Ruby implementation (BigDecimal et al).
    Unsupported,
    /// A real error; already mapped to the matching Ruby exception class.
    Native(Error),
}

impl From<Error> for Fail {
    fn from(err: Error) -> Self {
        Fail::Native(err)
    }
}

impl Fail {
    fn into_error(self, ruby: &Ruby) -> Error {
        match self {
            Fail::Unsupported => match abi_errors(ruby) {
                Ok(e) => Error::new(
                    e.unsupported_input,
                    "value shape is reserved for the pure-Ruby ABI implementation",
                ),
                Err(err) => err,
            },
            Fail::Native(err) => err,
        }
    }
}

fn encoding_error(ruby: &Ruby, message: impl Into<Cow<'static, str>>) -> Fail {
    match abi_errors(ruby) {
        Ok(e) => Fail::Native(Error::new(e.encoding, message)),
        Err(err) => Fail::Native(err),
    }
}

fn decoding_error(ruby: &Ruby, message: impl Into<Cow<'static, str>>) -> Fail {
    match abi_errors(ruby) {
        Ok(e) => Fail::Native(Error::new(e.decoding, message)),
        Err(err) => Fail::Native(err),
    }
}

fn value_out_of_bounds(ruby: &Ruby, message: impl Into<Cow<'static, str>>) -> Fail {
    match abi_errors(ruby) {
        Ok(e) => Fail::Native(Error::new(e.value_out_of_bounds, message)),
        Err(err) => Fail::Native(err),
    }
}

fn type_error(ruby: &Ruby, message: &'static str) -> Fail {
    Fail::Native(Error::new(ruby.exception_type_error(), message))
}

/// Reference nil-dereference failures for malformed top-level slices, which
/// eth.rb raises as raw `NoMethodError` outside any rescue.
fn nil_method_error(ruby: &Ruby, method: &str) -> Fail {
    Fail::Native(Error::new(
        ruby.exception_no_method_error(),
        format!("undefined method '{method}' for nil"),
    ))
}

/// Message text for `#{arg}` interpolation: exactly Ruby's `to_s`, so
/// exception messages match the reference on every value shape.
fn display(_ruby: &Ruby, value: Value) -> String {
    let s: RString = match value.funcall("to_s", ()) {
        Ok(s) => s,
        Err(_) => return value.inspect(),
    };
    String::from_utf8_lossy(unsafe { s.as_slice() }).into_owned()
}

// ---------------------------------------------------------------------------
// entry points
// ---------------------------------------------------------------------------

/// Compiles a descriptor tree (plain Ruby hashes produced by
/// `Eth::Native::Abi.compile`) into an immutable schema object.
pub fn compile_entry(ruby: &Ruby, descriptors: Value) -> Result<AbiSchemaWrap, Error> {
    let list = match RArray::from_value(descriptors) {
        Some(l) => l,
        None => {
            return Err(Error::new(
                ruby.exception_type_error(),
                "descriptor list must be an Array",
            ))
        }
    };
    let mut schemas = Vec::with_capacity(list.len());
    for i in 0..list.len() {
        let node: Value = list.entry(i as isize)?;
        schemas.push(parse_schema(ruby, node)?);
    }
    Ok(AbiSchemaWrap { schemas })
}

/// Encodes values for a compiled schema list, mirroring `Abi.encode`.
pub fn encode_entry(ruby: &Ruby, schema: &AbiSchemaWrap, values: Value) -> Result<RString, Error> {
    match encode_inner(ruby, &schema.schemas, values) {
        Ok(out) => Ok(out),
        Err(fail) => Err(fail.into_error(ruby)),
    }
}

fn encode_inner(ruby: &Ruby, schemas: &[Schema], values: Value) -> Result<RString, Fail> {
    let args = match RArray::from_value(values) {
        Some(a) => a,
        None => {
            return Err(encoding_error(
                ruby,
                "Types and values must be the same length",
            ));
        }
    };
    if args.len() != schemas.len() {
        return Err(encoding_error(
            ruby,
            "Types and values must be the same length",
        ));
    }

    let head_size: usize = schemas.iter().map(|s| s.size().unwrap_or(32)).sum();
    let mut head = Vec::with_capacity(head_size);
    let mut tail = Vec::new();
    for (i, schema) in schemas.iter().enumerate() {
        let value: Value = args.entry(i as isize)?;
        if schema.dynamic() {
            head.extend_from_slice(&be32((head_size + tail.len()) as u128));
            encode_value(ruby, schema, value, &mut tail)?;
        } else {
            encode_value(ruby, schema, value, &mut head)?;
        }
    }
    head.extend_from_slice(&tail);
    Ok(ruby.str_from_slice(&head))
}

/// Decodes one payload for a compiled schema list, mirroring `Abi.decode`.
pub fn decode_entry(ruby: &Ruby, schema: &AbiSchemaWrap, data: Value) -> Result<RArray, Error> {
    let input = match RString::from_value(data) {
        Some(s) => s,
        None => {
            return Err(Error::new(
                ruby.exception_type_error(),
                "data must be a String",
            ))
        }
    };
    let bytes = {
        // Reserve first (may run GC), then take a fresh borrow and copy
        // without further allocation, keeping the borrow compaction-safe.
        let len = unsafe { input.as_slice() }.len();
        let mut copy = Vec::with_capacity(len);
        copy.extend_from_slice(unsafe { input.as_slice() });
        copy
    };
    decode_inner(ruby, &schema.schemas, &bytes).map_err(|fail| fail.into_error(ruby))
}

/// Decodes many payloads with the same compiled schema (batch log indexing).
pub fn decode_many_entry(
    ruby: &Ruby,
    schema: &AbiSchemaWrap,
    payloads: Value,
) -> Result<RArray, Error> {
    let list = match RArray::from_value(payloads) {
        Some(l) => l,
        None => {
            return Err(Error::new(
                ruby.exception_type_error(),
                "payloads must be an Array",
            ))
        }
    };
    // Results must be stored in a Ruby array as they are produced: a Rust
    // `Vec` on the heap is invisible to the GC, so intermediate arrays could
    // be collected before the batch is returned (issue #1).
    let results = ruby.ary_new_capa(list.len());
    for i in 0..list.len() {
        let payload: Value = list.entry(i as isize)?;
        results.push(decode_entry(ruby, schema, payload)?)?;
    }
    Ok(results)
}

// ---------------------------------------------------------------------------
// schema parsing
// ---------------------------------------------------------------------------

fn parse_schema(ruby: &Ruby, node: Value) -> Result<Schema, Error> {
    parse_descriptor(ruby, node, false)
}

fn parse_descriptor(ruby: &Ruby, node: Value, packed: bool) -> Result<Schema, Error> {
    let hash = match RHash::from_value(node) {
        Some(h) => h,
        None => {
            return Err(Error::new(
                ruby.exception_type_error(),
                "descriptor must be a Hash",
            ))
        }
    };
    let base: String = hash
        .get("base_type")
        .and_then(|v| String::try_convert(v).ok())
        .ok_or_else(|| Error::new(ruby.exception_type_error(), "descriptor missing base_type"))?;
    let get_bits =
        |key: &str| -> Option<u32> { hash.get(key).and_then(|v| u32::try_convert(v).ok()) };
    let dims: Vec<usize> = match hash.get("dims") {
        Some(v) => match RArray::from_value(v) {
            Some(a) => {
                let mut dims = Vec::with_capacity(a.len());
                for i in 0..a.len() {
                    let d: usize = a.entry(i as isize)?;
                    dims.push(d);
                }
                dims
            }
            None => Vec::new(),
        },
        None => Vec::new(),
    };

    let leaf = match base.as_str() {
        "uint" => Schema::UInt(get_bits("bits").unwrap_or(256)),
        "int" => Schema::Int(get_bits("bits").unwrap_or(256)),
        "bool" => Schema::Bool,
        "address" => Schema::Address,
        "hash" => Schema::Hash(get_bits("bits").unwrap_or(0)),
        "string" => Schema::Str,
        "bytes" => match get_bits("bits") {
            Some(n) if n > 0 => Schema::BytesN(n),
            _ => Schema::Bytes,
        },
        "tuple" => {
            let comps = hash
                .get("comps")
                .and_then(RArray::from_value)
                .ok_or_else(|| {
                    Error::new(
                        ruby.exception_type_error(),
                        "tuple descriptor missing comps",
                    )
                })?;
            let names = hash.get("names").and_then(RArray::from_value);
            let mut schemas = Vec::with_capacity(comps.len());
            for i in 0..comps.len() {
                let child: Value = comps.entry(i as isize)?;
                let name: Option<String> = match names {
                    Some(n) => n.entry::<Option<String>>(i as isize)?,
                    None => None,
                };
                schemas.push((name, parse_descriptor(ruby, child, packed)?));
            }
            Schema::Tuple(schemas)
        }
        // real/ureal/fixed/ufixed: supported in packed encoding only, with
        // the reference Packed::Encoder parameter mapping (byte size from
        // the high part, scaling from the low part). The standard encoder
        // rejects them explicitly, no silent approximation.
        "ufixed" | "ureal" if packed => Schema::Fixed {
            signed: false,
            byte_size: (get_bits("bits").unwrap_or(0) / 8) as usize,
            decimals: get_bits("decimals").unwrap_or(0),
        },
        "fixed" | "real" if packed => Schema::Fixed {
            signed: true,
            byte_size: (get_bits("bits").unwrap_or(0) / 8) as usize,
            decimals: get_bits("decimals").unwrap_or(0),
        },
        other => {
            return match abi_errors(ruby) {
                Ok(e) => Err(Error::new(
                    e.unsupported_type,
                    format!("unsupported ABI base type for native encoding: {other}"),
                )),
                Err(err) => Err(err),
            }
        }
    };

    // Dimensions nest outside-in: the last dimension is the outermost
    // array (`nested_sub` drops it), so wrap in declaration order.
    let mut wrapped = leaf;
    for dim in dims {
        wrapped = Schema::Array(Box::new(wrapped), dim);
    }
    Ok(wrapped)
}

// ---------------------------------------------------------------------------
// shared helpers
// ---------------------------------------------------------------------------

fn ceil32(n: usize) -> usize {
    n.div_ceil(32) * 32
}

fn ceil32_u128(n: u128) -> u128 {
    n.div_ceil(32) * 32
}

/// Large decoded strings become shared substrings (`String#[]` semantics),
/// avoiding a full copy; the parent buffer stays alive via the reference.
fn shared_or_copy(ruby: &Ruby, data: &[u8], len: usize) -> Result<Value, Fail> {
    if len > SHARED_SLICE_THRESHOLD {
        let v: Value = ruby
            .str_from_slice(&data[..len])
            .funcall("byteslice", (0, len))
            .map_err(Fail::Native)?;
        Ok(v)
    } else {
        Ok(ruby.str_from_slice(&data[..len]).as_value())
    }
}

fn be32(n: u128) -> [u8; 32] {
    let mut word = [0u8; 32];
    word[16..].copy_from_slice(&n.to_be_bytes());
    word
}

fn fetch_class(ruby: &Ruby, path: &str) -> Result<magnus::RClass, Fail> {
    // magnus const_get does not split "::" paths; resolve each segment.
    let mut current = ruby.class_object().as_value();
    for segment in path.split("::") {
        current = current
            .funcall("const_get", (segment,))
            .map_err(Fail::Native)?;
    }
    Ok(magnus::RClass::from_value(current).ok_or_else(|| {
        Error::new(
            ruby.exception_runtime_error(),
            format!("expected class {path}"),
        )
    })?)
}

/// Minimal big-endian bytes of a hex-digit string (no leading zeros).
fn be32_from_hex(digits: &str) -> [u8; 32] {
    let mut word = [0u8; 32];
    if digits.is_empty() {
        return word;
    }
    let bytes_len = digits.len().div_ceil(2);
    let padded: Cow<[u8]> = if digits.len() % 2 == 1 {
        let mut p = Vec::with_capacity(digits.len() + 1);
        p.push(b'0');
        p.extend_from_slice(digits.as_bytes());
        Cow::Owned(p)
    } else {
        Cow::Borrowed(digits.as_bytes())
    };
    for (i, pair) in padded.chunks_exact(2).enumerate() {
        word[32 - bytes_len + i] = (nibble(pair[0]) << 4) | nibble(pair[1]);
    }
    word
}

fn nibble(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => 0,
    }
}

/// Whether hex digits (no leading zeros; empty means zero) fit in `bits`
/// bits, i.e. the value is below `2**bits`.
fn hex_fits_bits(digits: &str, bits: usize) -> bool {
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return true;
    }
    let max_nibbles = bits.div_ceil(4);
    if digits.len() < max_nibbles {
        return true;
    }
    if digits.len() > max_nibbles {
        return false;
    }
    // Same nibble count: when `bits` fills whole nibbles every value of
    // this length is below 2**bits; otherwise the leading nibble must be
    // smaller than 2**leading.
    let leading = bits % 4;
    if leading == 0 {
        return true;
    }
    nibble(digits.as_bytes()[0]) < (1u8 << leading)
}

/// Hex digits (no leading zeros; empty means zero) to a decimal string.
fn hex_to_dec(digits: &str) -> String {
    if digits.is_empty() {
        return "0".to_owned();
    }
    let mut dec = vec![0u8]; // little-endian base-10 digits
    for &n in digits.as_bytes() {
        let mut carry = nibble(n) as u32;
        for d in dec.iter_mut() {
            let v = *d as u32 * 16 + carry;
            *d = (v % 10) as u8;
            carry = v / 10;
        }
        while carry > 0 {
            dec.push((carry % 10) as u8);
            carry /= 10;
        }
    }
    dec.iter().rev().map(|d| (b'0' + d) as char).collect()
}

/// Decimal digit string to hex digits (no leading zeros; empty means zero).
fn dec_to_hex(digits: &str) -> String {
    let mut cur = digits.to_owned();
    let mut out = Vec::new();
    const HEX: &[u8] = b"0123456789abcdef";
    while !cur.is_empty() {
        let mut rem = 0u32;
        let mut next = String::with_capacity(cur.len());
        let mut leading = true;
        for d in cur.bytes() {
            let v = rem * 10 + (d - b'0') as u32;
            let q = (v / 16) as u8;
            rem = v % 16;
            let c = b'0' + q;
            if leading && c == b'0' {
                continue;
            }
            leading = false;
            next.push(c as char);
        }
        if next.is_empty() && rem == 0 && !out.is_empty() {
            // consumed entirely
        }
        out.push(HEX[rem as usize]);
        cur = next;
        let _ = leading;
        if cur.is_empty() {
            break;
        }
    }
    while out.len() > 1 && *out.last().unwrap() == b'0' {
        out.pop();
    }
    if out.is_empty() {
        return String::new();
    }
    out.iter().rev().map(|&b| b as char).collect()
}

/// `Util#hex_to_bin` semantics: optional prefix, odd-length zero pad,
/// `TypeError` on non-hex digits.
fn hex_to_bin(ruby: &Ruby, bytes: &[u8]) -> Result<Vec<u8>, Fail> {
    let body = if bytes.len() >= 2 && bytes[0] == b'0' && (bytes[1] == b'x' || bytes[1] == b'X') {
        &bytes[2..]
    } else {
        bytes
    };
    if body.iter().any(|&b| !b.is_ascii_hexdigit()) {
        return Err(type_error(ruby, "Non-hexadecimal digit found"));
    }
    let mut out = Vec::with_capacity(body.len().div_ceil(2));
    if body.len() % 2 == 1 {
        out.push((nibble(b'0') << 4) | nibble(body[0]));
    }
    let start = if body.len() % 2 == 1 { 1 } else { 0 };
    let mut i = start;
    while i < body.len() {
        out.push((nibble(body[i]) << 4) | nibble(body[i + 1]));
        i += 2;
    }
    Ok(out)
}

/// Builds a Ruby Integer from hex digits, using fast paths below 128 bits.
fn integer_from_hex(ruby: &Ruby, digits: &str) -> Result<Value, Fail> {
    if digits.is_empty() {
        return Ok(ruby.integer_from_u64(0).as_value());
    }
    if digits.len() <= 32 {
        let word = be32_from_hex(digits);
        let mut n: u128 = 0;
        for &b in &word[16..] {
            n = (n << 8) | b as u128;
        }
        return Ok(ruby.integer_from_u128(n).as_value());
    }
    let hex = format!("0x{digits}");
    let v: Value = ruby
        .class_object()
        .funcall("Integer", (hex,))
        .map_err(Fail::Native)?;
    Ok(v)
}

fn negate32(word: &mut [u8; 32]) {
    let mut carry = 1u16;
    for b in word.iter_mut().rev() {
        let v = (!*b) as u16 + carry;
        *b = v as u8;
        carry = v >> 8;
    }
}

// ---------------------------------------------------------------------------
// encoding
// ---------------------------------------------------------------------------

fn encode_value(ruby: &Ruby, schema: &Schema, value: Value, out: &mut Vec<u8>) -> Result<(), Fail> {
    match schema {
        Schema::Str | Schema::Bytes => encode_dynamic_bytes(ruby, value, out),
        Schema::BytesN(n) => encode_fixed_bytes(ruby, *n as usize, value, out),
        Schema::Address => encode_address(ruby, value, out),
        Schema::Hash(bits) => encode_hash(ruby, *bits, value, out),
        Schema::UInt(bits) => encode_int_like(ruby, *bits, value, out, false),
        Schema::Int(bits) => encode_int_like(ruby, *bits, value, out, true),
        Schema::Bool => {
            if value.equal(ruby.qtrue()).unwrap_or(false) {
                out.extend_from_slice(&[0u8; 31]);
                out.push(1);
                Ok(())
            } else if value.equal(ruby.qfalse()).unwrap_or(false) {
                out.extend_from_slice(&[0u8; 32]);
                Ok(())
            } else {
                Err(encoding_error(
                    ruby,
                    format!("Argument is not bool: {}", display(ruby, value)),
                ))
            }
        }
        Schema::Array(elem, length) => encode_array(ruby, elem, *length, value, out),
        Schema::Tuple(comps) => encode_tuple(ruby, comps, value, out),
        // unreachable: standard compile rejects the fixed family
        Schema::Fixed { .. } => Err(encoding_error(ruby, "Unhandled type: fixed")),
    }
}

/// `handle_hex_string`: `0x` prefix or byte-doubled hex-looking content
/// means hex; everything else is raw bytes.
fn string_payload(ruby: &Ruby, value: Value, sub_type: usize) -> Result<Vec<u8>, Fail> {
    let s = match RString::from_value(value) {
        Some(s) => s,
        None => {
            return Err(encoding_error(
                ruby,
                format!("Expecting String: {}", display(ruby, value)),
            ))
        }
    };
    let bytes = unsafe { s.as_slice() };
    let hex_shaped = bytes.starts_with(b"0x")
        || bytes.starts_with(b"0X")
        || (sub_type > 0
            && bytes.len() == sub_type * 2
            && bytes.iter().all(|&b| b.is_ascii_hexdigit()));
    if hex_shaped {
        hex_to_bin(ruby, bytes)
    } else {
        Ok(bytes.to_vec())
    }
}

fn encode_dynamic_bytes(ruby: &Ruby, value: Value, out: &mut Vec<u8>) -> Result<(), Fail> {
    if !exact_string(ruby, value) {
        return Err(encoding_error(ruby, "Argument must be a String"));
    }
    let payload = string_payload(ruby, value, 0)?;
    out.extend_from_slice(&be32(payload.len() as u128));
    out.extend_from_slice(&payload);
    out.extend(std::iter::repeat_n(
        0u8,
        ceil32(payload.len()) - payload.len(),
    ));
    Ok(())
}

fn encode_fixed_bytes(ruby: &Ruby, n: usize, value: Value, out: &mut Vec<u8>) -> Result<(), Fail> {
    if !exact_string(ruby, value) {
        return Err(encoding_error(
            ruby,
            format!("Expecting String: {}", display(ruby, value)),
        ));
    }
    let payload = string_payload(ruby, value, n)?;
    if payload.len() > n {
        return Err(value_out_of_bounds(
            ruby,
            String::from_utf8_lossy(&payload).into_owned(),
        ));
    }
    out.extend_from_slice(&payload);
    out.extend(std::iter::repeat_n(0u8, 32 - payload.len()));
    Ok(())
}

/// `instance_of?(String)` semantics; subclasses are rejected.
fn exact_string(ruby: &Ruby, value: Value) -> bool {
    match fetch_class(ruby, "String") {
        Ok(cls) => value.class().equal(cls).unwrap_or(false),
        Err(_) => false,
    }
}

fn encode_address(ruby: &Ruby, value: Value, out: &mut Vec<u8>) -> Result<(), Fail> {
    let address_class = fetch_class(ruby, "Eth::Address")?;
    if value.is_kind_of(address_class) {
        let s: RString = value.funcall("to_s", ())?;
        let text = String::from_utf8_lossy(unsafe { s.as_slice() }).into_owned();
        let hex = text.strip_prefix("0x").unwrap_or(&text);
        let bytes = hex_to_bin(ruby, hex.as_bytes())?;
        if bytes.len() != 20 {
            return Err(encoding_error(
                ruby,
                format!("Could not parse address: {text}"),
            ));
        }
        out.extend_from_slice(&[0u8; 12]);
        out.extend_from_slice(&bytes);
        return Ok(());
    }
    if let Some(int) = Integer::from_value(value) {
        // zpad_int: negative or beyond uint256 raises ArgumentError
        let word = uint_word_from_integer(ruby, &int, value)?;
        out.extend_from_slice(&word);
        return Ok(());
    }
    if let Some(s) = RString::from_value(value) {
        let bytes = unsafe { s.as_slice() };
        if bytes.len() == 20 {
            out.extend_from_slice(&[0u8; 12]);
            out.extend_from_slice(bytes);
            return Ok(());
        } else if bytes.len() == 40 {
            let text = String::from_utf8_lossy(bytes.to_vec().as_slice()).into_owned();
            let decoded = hex_to_bin(ruby, bytes)?;
            let _ = text;
            out.extend_from_slice(&[0u8; 12]);
            out.extend_from_slice(&decoded);
            return Ok(());
        } else if bytes.len() == 42 && bytes.starts_with(b"0x") {
            let decoded = hex_to_bin(ruby, bytes)?;
            out.extend_from_slice(&[0u8; 12]);
            out.extend_from_slice(&decoded);
            return Ok(());
        }
    }
    Err(encoding_error(
        ruby,
        format!("Could not parse address: {}", display(ruby, value)),
    ))
}

fn encode_hash(ruby: &Ruby, bits: u32, value: Value, out: &mut Vec<u8>) -> Result<(), Fail> {
    if bits == 0 || bits > 32 {
        return Err(encoding_error(
            ruby,
            format!("Argument too long: {}", display(ruby, value)),
        ));
    }
    if let Some(int) = Integer::from_value(value) {
        let word = uint_word_from_integer(ruby, &int, value)?;
        out.extend_from_slice(&word);
        return Ok(());
    }
    if let Some(s) = RString::from_value(value) {
        let bytes = unsafe { s.as_slice() };
        if bytes.len() == bits as usize {
            out.extend(std::iter::repeat_n(0u8, 32 - bytes.len()));
            out.extend_from_slice(bytes);
            return Ok(());
        } else if bytes.len() == bits as usize * 2 {
            let decoded = hex_to_bin(ruby, bytes)?;
            out.extend(std::iter::repeat_n(0u8, 32 - decoded.len()));
            out.extend_from_slice(&decoded);
            return Ok(());
        }
    }
    Err(encoding_error(
        ruby,
        format!("Could not parse hash: {}", display(ruby, value)),
    ))
}

fn encode_int_like(
    ruby: &Ruby,
    bits: u32,
    value: Value,
    out: &mut Vec<u8>,
    signed: bool,
) -> Result<(), Fail> {
    // `coerce_number`: Numeric passes; matching strings become Integers;
    // decimal-float strings become BigDecimal (unsupported here).
    let parsed = coerce_numeric_string(ruby, value)?;
    let (negative, hex_digits, original) = parsed;
    let _ = original;

    // 256-bit range first, with the "Number out of range: " prefix the
    // reference uses for `Constant::INT_MAX/INT_MIN`/`UINT_MAX` bounds.
    if signed {
        if negative {
            // value < -2**255 is out of range entirely
            if !hex_fits_bits(&hex_digits, 255) && !is_exact_pow2(&hex_digits, 255) {
                return Err(value_out_of_bounds(
                    ruby,
                    format!(
                        "Number out of range: {}",
                        canonical_number_message(ruby, negative, &hex_digits, value)
                    ),
                ));
            }
        } else if !hex_fits_bits(&hex_digits, 255) {
            return Err(value_out_of_bounds(
                ruby,
                format!(
                    "Number out of range: {}",
                    canonical_number_message(ruby, negative, &hex_digits, value)
                ),
            ));
        }
    } else {
        if negative {
            // `arg < UINT_MIN` uses the prefixed form in the reference
            return Err(value_out_of_bounds(
                ruby,
                format!(
                    "Number out of range: {}",
                    canonical_number_message(ruby, true, &hex_digits, value)
                ),
            ));
        }
        if !hex_fits_bits(&hex_digits, 256) {
            return Err(value_out_of_bounds(
                ruby,
                format!(
                    "Number out of range: {}",
                    canonical_number_message(ruby, false, &hex_digits, value)
                ),
            ));
        }
    }

    // sub-256-bit bound; the reference message is the bare coerced value
    if signed {
        let half = (bits - 1) as usize;
        let fits = if negative {
            hex_fits_bits(&hex_digits, half) || is_exact_pow2(&hex_digits, half)
        } else {
            hex_fits_bits(&hex_digits, half)
        };
        if !fits {
            return Err(value_out_of_bounds(
                ruby,
                canonical_number_message(ruby, negative, &hex_digits, value),
            ));
        }
        let mut word = be32_from_hex(&hex_digits);
        if negative {
            negate32(&mut word);
        }
        out.extend_from_slice(&word);
        return Ok(());
    }

    if bits < 256 && !hex_fits_bits(&hex_digits, bits as usize) {
        return Err(value_out_of_bounds(
            ruby,
            canonical_number_message(ruby, false, &hex_digits, value),
        ));
    }
    let word = be32_from_hex(&hex_digits);
    out.extend_from_slice(&word);
    Ok(())
}

/// `Number out of range: #{arg}` uses the coerced Integer's decimal form.
fn canonical_number_message(
    _ruby: &Ruby,
    negative: bool,
    hex_digits: &str,
    original: Value,
) -> String {
    // Original Ruby Integers render themselves (including the sign);
    // string inputs render the coerced value's canonical decimal.
    if Integer::from_value(original).is_some() {
        return display(_ruby, original);
    }
    let mut dec = hex_to_dec(if hex_digits.is_empty() {
        "0"
    } else {
        hex_digits
    });
    if negative && dec != "0" {
        dec.insert(0, '-');
    }
    dec
}

type ParsedNumber = (bool, String, Value);

/// Mirrors `Encoder#coerce_number` for the cases native encoding supports:
/// Numeric values and integer-shaped strings ("0x"-prefixed hex or plain
/// decimal). Decimal-float strings and other objects are unsupported.
fn coerce_numeric_string(ruby: &Ruby, value: Value) -> Result<ParsedNumber, Fail> {
    if let Some(int) = Integer::from_value(value) {
        // sign + minimal hex digits
        if let Ok(i) = int.to_i64() {
            let negative = i < 0;
            let digits = dec_to_hex(&i.unsigned_abs().to_string());
            return Ok((negative, digits, value));
        }
        let negative: bool = value.funcall("<", (0,)).map_err(Fail::Native)?;
        if let Ok(n) = int.to_u128() {
            let digits = format!("{n:x}");
            return Ok((negative, digits, value));
        }
        if let Ok(i) = int.to_i128() {
            let digits = format!("{:x}", i.unsigned_abs());
            return Ok((negative, digits, value));
        }
        let abs: Value = value.funcall("abs", ()).map_err(Fail::Native)?;
        let hex: RString = abs.funcall("to_s", (16,)).map_err(Fail::Native)?;
        let digits = String::from_utf8_lossy(unsafe { hex.as_slice() })
            .trim_start_matches('0')
            .to_owned();
        return Ok((negative, digits, value));
    }
    if Float::from_value(value).is_some() {
        // The reference accepts Floats (truncation); handled by caller only
        // when the value is finite and fits; otherwise Ruby handles it.
        return Err(Fail::Unsupported);
    }
    if let Some(s) = RString::from_value(value) {
        let text = String::from_utf8_lossy(unsafe { s.as_slice() }).into_owned();
        let (negative, body) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text.as_str()),
        };
        let digits: String = if let Some(hex) = body.strip_prefix("0x") {
            if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Fail::Unsupported);
            }
            hex.trim_start_matches('0').to_owned()
        } else {
            if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
                // decimal-float strings go to BigDecimal in the reference
                return Err(Fail::Unsupported);
            }
            dec_to_hex(body)
        };
        let value_int = integer_from_hex(ruby, &digits)?;
        return Ok((negative, digits, value_int));
    }
    Err(Fail::Unsupported)
}

/// `Util#zpad_int` semantics including its out-of-range ArgumentError.
fn uint_word_from_integer(ruby: &Ruby, int: &Integer, value: Value) -> Result<[u8; 32], Fail> {
    if let Ok(i) = int.to_i64() {
        if i < 0 {
            return Err(Fail::Native(Error::new(
                ruby.exception_arg_error(),
                format!("Integer invalid or out of range: {}", display(ruby, value)),
            )));
        }
        let mut word = [0u8; 32];
        word[24..].copy_from_slice(&i.unsigned_abs().to_be_bytes());
        return Ok(word);
    }
    let negative: bool = value.funcall("<", (0,)).map_err(Fail::Native)?;
    if negative {
        return Err(Fail::Native(Error::new(
            ruby.exception_arg_error(),
            format!("Integer invalid or out of range: {}", display(ruby, value)),
        )));
    }
    if let Ok(n) = int.to_u128() {
        let mut word = [0u8; 32];
        word[16..].copy_from_slice(&n.to_be_bytes());
        return Ok(word);
    }
    let hex: RString = value.funcall("to_s", (16,)).map_err(Fail::Native)?;
    let digits = String::from_utf8_lossy(unsafe { hex.as_slice() })
        .trim_start_matches('0')
        .to_owned();
    if digits.len() > 64 {
        return Err(Fail::Native(Error::new(
            ruby.exception_arg_error(),
            format!("Integer invalid or out of range: {}", display(ruby, value)),
        )));
    }
    Ok(be32_from_hex(&digits))
}

fn encode_array(
    ruby: &Ruby,
    elem: &Schema,
    length: usize,
    value: Value,
    out: &mut Vec<u8>,
) -> Result<(), Fail> {
    let array_class = fetch_class(ruby, "Array")?;
    if !value.is_kind_of(array_class) {
        return Err(encoding_error(ruby, "Expecting Array value"));
    }
    let values = match RArray::from_value(value) {
        Some(a) => a,
        None => return Err(encoding_error(ruby, "Expecting Array value")),
    };

    if length != 0 && values.len() != length {
        return Err(encoding_error(
            ruby,
            format!("Expecting {length} elements: {} provided", values.len()),
        ));
    }

    if length == 0 {
        out.extend_from_slice(&be32(values.len() as u128));
    }

    if elem.dynamic() {
        let mut heads = Vec::new();
        let mut tails = Vec::new();
        let mut offset = values.len() * 32;
        for i in 0..values.len() {
            let item: Value = values.entry(i as isize)?;
            heads.extend_from_slice(&be32(offset as u128));
            let before = tails.len();
            encode_value(ruby, elem, item, &mut tails)?;
            offset += tails.len() - before;
        }
        out.extend_from_slice(&heads);
        out.extend_from_slice(&tails);
    } else {
        for i in 0..values.len() {
            let item: Value = values.entry(i as isize)?;
            encode_value(ruby, elem, item, out)?;
        }
    }
    Ok(())
}

fn encode_tuple(
    ruby: &Ruby,
    comps: &[(Option<String>, Schema)],
    value: Value,
    out: &mut Vec<u8>,
) -> Result<(), Fail> {
    let hash_class = fetch_class(ruby, "Hash")?;
    let array_class = fetch_class(ruby, "Array")?;
    let is_hash = value.is_kind_of(hash_class);
    let is_array = value.is_kind_of(array_class);
    if !is_hash && !is_array {
        return Err(encoding_error(
            ruby,
            format!("Expecting Hash or Array: {}", display(ruby, value)),
        ));
    }

    // Hash keys are normalized with `transform_keys(&:to_s)` in the
    // reference; a nil key stays nil (`Hash#[]`/`fetch(nil)` semantics).
    let entries: Option<Vec<(Option<String>, Value)>> = if is_hash {
        let hash = RHash::from_value(value)
            .ok_or_else(|| encoding_error(ruby, "Expecting Hash or Array"))?;
        let mut collected = Vec::with_capacity(hash.len());
        hash.foreach(|k: Value, v: Value| -> Result<ForEach, Error> {
            if k.is_nil() {
                collected.push((None, v));
            } else {
                let key: RString = k.funcall("to_s", ())?;
                collected.push((Some(key.to_string()?), v));
            }
            Ok(ForEach::Continue)
        })?;
        Some(collected)
    } else {
        None
    };

    let value_len = match &entries {
        Some(entries) => entries.len(),
        None => RArray::from_value(value)
            .map(|a| a.len())
            .unwrap_or_default(),
    };
    if comps.len() != value_len {
        return Err(encoding_error(
            ruby,
            format!(
                "Expecting {} elements: {}",
                comps.len(),
                display(ruby, value)
            ),
        ));
    }

    let static_size: usize = comps
        .iter()
        .map(|(_, s)| {
            if s.dynamic() {
                32
            } else {
                ceil32(s.size().unwrap_or(0))
            }
        })
        .sum();

    let mut heads = Vec::new();
    let mut tails = Vec::new();
    let mut dynamic_offset = static_size;
    for (i, (name, comp)) in comps.iter().enumerate() {
        let item: Value = if let Some(entries) = &entries {
            let found = entries
                .iter()
                .find(|(k, _)| k.as_deref() == name.as_deref())
                .map(|(_, v)| *v);
            if comp.dynamic() {
                // `arg[name]` — a missing key encodes nil and fails deeper
                found.unwrap_or_else(|| ruby.qnil().as_value())
            } else {
                // `arg.fetch(name)` — a missing key raises KeyError
                found.ok_or_else(|| {
                    Fail::Native(Error::new(
                        ruby.exception_key_error(),
                        format!("key not found: {}", name.as_deref().unwrap_or("nil")),
                    ))
                })?
            }
        } else {
            let ary = match RArray::from_value(value) {
                Some(a) => a,
                None => return Err(encoding_error(ruby, "Expecting Hash or Array")),
            };
            ary.entry(i as isize)?
        };

        if comp.dynamic() {
            heads.extend_from_slice(&be32(dynamic_offset as u128));
            let mut encoded = Vec::new();
            encode_value(ruby, comp, item, &mut encoded)?;
            dynamic_offset += encoded.len();
            tails.extend_from_slice(&encoded);
        } else {
            encode_value(ruby, comp, item, &mut heads)?;
        }
    }
    out.extend_from_slice(&heads);
    out.extend_from_slice(&tails);
    Ok(())
}

// ---------------------------------------------------------------------------
// packed (solidity_packed) encoding
// ---------------------------------------------------------------------------

/// Compiles a descriptor list for packed encoding; fixed-point family is
/// accepted here (standard compile keeps rejecting it).
pub fn packed_compile_entry(ruby: &Ruby, descriptors: Value) -> Result<AbiSchemaWrap, Error> {
    let list = match RArray::from_value(descriptors) {
        Some(l) => l,
        None => {
            return Err(Error::new(
                ruby.exception_type_error(),
                "descriptor list must be an Array",
            ))
        }
    };
    let mut schemas = Vec::with_capacity(list.len());
    for i in 0..list.len() {
        let node: Value = list.entry(i as isize)?;
        schemas.push(parse_descriptor(ruby, node, true)?);
    }
    Ok(AbiSchemaWrap { schemas })
}

/// Packed encode, mirroring `Abi.solidity_packed`: no length wrapping, no
/// head/tail, arrays concatenate element encodings, integers left-pad
/// without truncation, and `Numeric` values are used as-is (no string
/// coercion).
pub fn packed_encode_entry(
    ruby: &Ruby,
    schema: &AbiSchemaWrap,
    values: Value,
) -> Result<RString, Error> {
    match packed_encode_inner(ruby, &schema.schemas, values) {
        Ok(out) => Ok(out),
        Err(fail) => Err(fail.into_error(ruby)),
    }
}

fn packed_encode_inner(ruby: &Ruby, schemas: &[Schema], values: Value) -> Result<RString, Fail> {
    let args = match RArray::from_value(values) {
        Some(a) => a,
        None => {
            return Err(Fail::Native(Error::new(
                ruby.exception_arg_error(),
                "Types and values must be the same length",
            )));
        }
    };
    if args.len() != schemas.len() {
        // solidity_packed raises ArgumentError (not EncodingError) here
        return Err(Fail::Native(Error::new(
            ruby.exception_arg_error(),
            "Types and values must be the same length",
        )));
    }
    let mut out = Vec::new();
    for (i, schema) in schemas.iter().enumerate() {
        let value: Value = args.entry(i as isize)?;
        packed_encode_value(ruby, schema, value, &mut out)?;
    }
    Ok(ruby.str_from_slice(&out))
}

fn packed_encode_value(
    ruby: &Ruby,
    schema: &Schema,
    value: Value,
    out: &mut Vec<u8>,
) -> Result<(), Fail> {
    match schema {
        Schema::UInt(bits) => packed_uint(ruby, *bits, value, out),
        Schema::Int(bits) => packed_int(ruby, *bits, value, out),
        Schema::Bool => {
            if value.equal(ruby.qtrue()).unwrap_or(false) {
                out.push(1);
                Ok(())
            } else if value.equal(ruby.qfalse()).unwrap_or(false) {
                out.push(0);
                Ok(())
            } else {
                Err(encoding_error(
                    ruby,
                    format!("Argument is not bool: {}", display(ruby, value)),
                ))
            }
        }
        Schema::Address => packed_address(ruby, value, out),
        Schema::Hash(bits) => {
            if *bits == 0 || *bits > 32 {
                return Err(encoding_error(
                    ruby,
                    format!("Argument too long: {}", display(ruby, value)),
                ));
            }
            let s = match RString::from_value(value) {
                Some(s) => s,
                None => {
                    return Err(encoding_error(
                        ruby,
                        format!("Expecting String: {}", display(ruby, value)),
                    ))
                }
            };
            // packed handle_hex_string uses `len === val.size / 2`
            let bytes = unsafe { s.as_slice() };
            let hex_shaped = bytes.starts_with(b"0x")
                || bytes.starts_with(b"0X")
                || (bytes.len() / 2 == (*bits / 8) as usize
                    && bytes.iter().all(|&b| b.is_ascii_hexdigit()));
            if hex_shaped {
                out.extend_from_slice(&hex_to_bin(ruby, bytes)?);
            } else {
                out.extend_from_slice(bytes);
            }
            Ok(())
        }
        Schema::Str | Schema::Bytes => {
            // `string(value)` checks is_a?(String) (subclasses pass)
            let array_class = fetch_class(ruby, "String")?;
            if !value.is_kind_of(array_class) {
                return Err(Fail::Native(Error::new(
                    ruby.exception_arg_error(),
                    "Value must be a string",
                )));
            }
            let s = RString::from_value(value).ok_or(Fail::Unsupported)?;
            out.extend_from_slice(unsafe { s.as_slice() });
            Ok(())
        }
        Schema::BytesN(n) => {
            if !exact_string(ruby, value) {
                return Err(encoding_error(
                    ruby,
                    format!("Expecting String: {}", display(ruby, value)),
                ));
            }
            let s = RString::from_value(value).ok_or(Fail::Unsupported)?;
            let raw = unsafe { s.as_slice() }.to_vec();
            let hex_shaped = raw.starts_with(b"0x")
                || raw.starts_with(b"0X")
                || (raw.len() / 2 == *n as usize && raw.iter().all(|&b| b.is_ascii_hexdigit()));
            let bytes = if hex_shaped {
                hex_to_bin(ruby, &raw)?
            } else {
                raw
            };
            if bytes.len() != *n as usize {
                return Err(Fail::Native(Error::new(
                    ruby.exception_arg_error(),
                    format!("Value must be a string of length {n}"),
                )));
            }
            out.extend_from_slice(&bytes);
            Ok(())
        }
        Schema::Fixed {
            signed,
            byte_size,
            decimals,
        } => packed_fixed(ruby, *signed, *byte_size, *decimals, value, out),
        Schema::Array(elem, 0) => {
            let array_class = fetch_class(ruby, "Array")?;
            if !value.is_kind_of(array_class) {
                // the reference simply calls values.map; unsupported shapes
                // fall back so the reference raises its own errors
                return Err(Fail::Unsupported);
            }
            let ary = match RArray::from_value(value) {
                Some(a) => a,
                None => return Err(Fail::Unsupported),
            };
            for i in 0..ary.len() {
                let item: Value = ary.entry(i as isize)?;
                packed_encode_value(ruby, elem, item, out)?;
            }
            Ok(())
        }
        Schema::Array(elem, length) => {
            let array_class = fetch_class(ruby, "Array")?;
            if !value.is_kind_of(array_class) {
                return Err(Fail::Unsupported);
            }
            let ary = match RArray::from_value(value) {
                Some(a) => a,
                None => return Err(Fail::Unsupported),
            };
            if ary.len() != *length {
                return Err(Fail::Native(Error::new(
                    ruby.exception_arg_error(),
                    "Array size does not match",
                )));
            }
            for i in 0..ary.len() {
                let item: Value = ary.entry(i as isize)?;
                packed_encode_value(ruby, elem, item, out)?;
            }
            Ok(())
        }
        Schema::Tuple(comps) => {
            let array_class = fetch_class(ruby, "Array")?;
            if !value.is_kind_of(array_class) {
                return Err(Fail::Unsupported);
            }
            let ary = match RArray::from_value(value) {
                Some(a) => a,
                None => return Err(Fail::Unsupported),
            };
            if ary.len() != comps.len() {
                return Err(encoding_error(
                    ruby,
                    "Types and values must be the same length",
                ));
            }
            for (i, (_, comp)) in comps.iter().enumerate() {
                let item: Value = ary.entry(i as isize)?;
                packed_encode_value(ruby, comp, item, out)?;
            }
            Ok(())
        }
    }
}

/// Packed `uint(N, value)`: 256-bit bounds then left-pad to N bytes with
/// `Util#lpad` semantics (no truncation when longer).
fn packed_uint(ruby: &Ruby, bits: u32, value: Value, out: &mut Vec<u8>) -> Result<(), Fail> {
    let parsed = packed_numeric(ruby, value)?;
    let (negative, hex_digits) = match parsed {
        None => return Err(Fail::Unsupported),
        Some(p) => p,
    };
    if negative {
        return Err(value_out_of_bounds(
            ruby,
            format!(
                "Number out of range: {}",
                canonical_number_message(ruby, true, &hex_digits, value)
            ),
        ));
    }
    if !hex_fits_bits(&hex_digits, 256) {
        return Err(value_out_of_bounds(
            ruby,
            format!(
                "Number out of range: {}",
                canonical_number_message(ruby, false, &hex_digits, value)
            ),
        ));
    }
    let byte_len = (bits / 8) as usize;
    let word = be32_from_hex(&hex_digits);
    let minimal_len = 32 - word.iter().take_while(|&&b| b == 0).count();
    // `lpad` keeps longer values untouched
    if minimal_len > byte_len {
        out.extend_from_slice(&word[32 - minimal_len..]);
    } else {
        out.extend(std::iter::repeat_n(0u8, byte_len - minimal_len));
        out.extend_from_slice(&word[32 - minimal_len..]);
    }
    Ok(())
}

/// Packed `int(N, value)`: INT_MAX/INT_MIN bounds then two's complement
/// within N bytes (no truncation when longer).
fn packed_int(ruby: &Ruby, bits: u32, value: Value, out: &mut Vec<u8>) -> Result<(), Fail> {
    let parsed = packed_numeric(ruby, value)?;
    let (negative, hex_digits) = match parsed {
        None => return Err(Fail::Unsupported),
        Some(p) => p,
    };
    if negative {
        // magnitude <= 2**255 required by the INT_MAX/INT_MIN bound
        if !hex_fits_bits(&hex_digits, 255) && !is_exact_pow2(&hex_digits, 255) {
            return Err(value_out_of_bounds(
                ruby,
                format!(
                    "Number out of range: {}",
                    canonical_number_message(ruby, true, &hex_digits, value)
                ),
            ));
        }
    } else if !hex_fits_bits(&hex_digits, 255) {
        return Err(value_out_of_bounds(
            ruby,
            format!(
                "Number out of range: {}",
                canonical_number_message(ruby, false, &hex_digits, value)
            ),
        ));
    }

    let byte_len = (bits / 8) as usize;
    let real_bits = bits as usize;
    let mut word = be32_from_hex(&hex_digits);
    if negative {
        // two's complement within 256 bits, then reduce modulo 2**real_bits
        // by keeping the low `real_bits` bits (value was within bounds, so
        // this reproduces `value.to_i % 2 ** real_size`)
        negate32(&mut word);
        mask_bits(&mut word, real_bits);
    } else {
        mask_bits(&mut word, real_bits);
    }
    let minimal_len = 32 - word.iter().take_while(|&&b| b == 0).count();
    if minimal_len > byte_len {
        out.extend_from_slice(&word[32 - minimal_len..]);
    } else {
        out.extend(std::iter::repeat_n(0u8, byte_len - minimal_len));
        out.extend_from_slice(&word[32 - minimal_len..]);
    }
    Ok(())
}

/// Keeps the low `bits` bits of a 32-byte big-endian word.
fn mask_bits(word: &mut [u8; 32], bits: usize) {
    let keep_bytes = bits / 8;
    let rem = bits % 8;
    for b in word.iter_mut().take(32 - keep_bytes) {
        *b = 0;
    }
    if rem > 0 && keep_bytes < 32 {
        let idx = 32 - keep_bytes - 1;
        word[idx] &= (1u8 << rem) - 1;
    }
}

/// Packed numeric: Integer/Float only (the reference does not coerce
/// strings here); BigDecimal shapes fall back to Ruby.
fn packed_numeric(ruby: &Ruby, value: Value) -> Result<Option<(bool, String)>, Fail> {
    if let Some(int) = Integer::from_value(value) {
        if let Ok(i) = int.to_i64() {
            let digits = dec_to_hex(&i.unsigned_abs().to_string());
            return Ok(Some((i < 0, digits)));
        }
        let negative: bool = value.funcall("<", (0,)).map_err(Fail::Native)?;
        if let Ok(n) = int.to_u128() {
            return Ok(Some((negative, format!("{n:x}"))));
        }
        if let Ok(i) = int.to_i128() {
            return Ok(Some((negative, format!("{:x}", i.unsigned_abs()))));
        }
        let abs: Value = value.funcall("abs", ()).map_err(Fail::Native)?;
        let hex: RString = abs.funcall("to_s", (16,)).map_err(Fail::Native)?;
        let digits = String::from_utf8_lossy(unsafe { hex.as_slice() })
            .trim_start_matches('0')
            .to_owned();
        return Ok(Some((negative, digits)));
    }
    if let Some(f) = Float::from_value(value) {
        let v = f.to_f64();
        if !v.is_finite() {
            return Ok(None);
        }
        // Ruby: Integer#to_i truncates toward zero; keep the same behaviour
        let t = v.trunc();
        if t.abs() < 1e30 {
            let i = t as i128;
            let digits = format!("{:x}", i.unsigned_abs());
            return Ok(Some((i < 0, digits)));
        }
        return Ok(None);
    }
    let _ = ruby;
    Ok(None)
}

/// Packed fixed-point: bounds against `2**decimals` on the unscaled value
/// (the reference quirk), scaling by `10**decimals`, then uint/int of the
/// scaled value with its own bounds.
fn packed_fixed(
    ruby: &Ruby,
    signed: bool,
    byte_size: usize,
    decimals: u32,
    value: Value,
    out: &mut Vec<u8>,
) -> Result<(), Fail> {
    // Bounds are checked on the unscaled value: 0 <= value < 2**decimals
    // (unsigned) or -2**(decimals-1) <= value < 2**(decimals-1) (signed).
    let int_part_bound = decimals as usize; // 2**decimals
    let (negative, int_digits) = decimal_parts(ruby, value)?;
    let int_hex = dec_to_hex(&int_digits);
    let int_part = int_hex.trim_start_matches('0');

    // Bounds compare the integer part against 2**decimals in hex.
    if signed {
        let half = decimals.saturating_sub(1) as usize;
        // negatives may be exactly -2**(decimals-1)
        let ok = hex_fits_bits(int_part, half) || (negative && is_exact_pow2(int_part, half));
        if !ok {
            return Err(value_out_of_bounds(ruby, display(ruby, value)));
        }
    } else if negative || !hex_fits_bits(int_part, int_part_bound) {
        return Err(value_out_of_bounds(ruby, display(ruby, value)));
    }

    // Integer values scale exactly (value * 10**decimals); Float/BigDecimal
    // shapes fall back so the reference's own arithmetic and rounding apply
    // verbatim.
    let scaled_dec = mul_dec(&int_digits, &format!("1{}", "0".repeat(decimals as usize)));
    let sdigits = dec_to_hex(&scaled_dec);
    let sneg = negative;

    if signed {
        // int(scaled, byte_size): INT_MAX/INT_MIN bound on the scaled
        // value, then two's complement modulo 2**(byte_size * 8)
        if sneg {
            if !hex_fits_bits(&sdigits, 255) && !is_exact_pow2(&sdigits, 255) {
                return Err(value_out_of_bounds(
                    ruby,
                    format!("Number out of range: -{}", hex_to_dec(&sdigits)),
                ));
            }
        } else if !hex_fits_bits(&sdigits, 255) {
            return Err(value_out_of_bounds(
                ruby,
                format!("Number out of range: {}", hex_to_dec(&sdigits)),
            ));
        }
        let mut word = be32_from_hex(&sdigits);
        if sneg {
            negate32(&mut word);
        }
        mask_bits(&mut word, byte_size * 8);
        emit_packed_word(ruby, &word, byte_size, out)
    } else {
        // uint(scaled, byte_size): 256-bit bound, left-pad without masking
        if !hex_fits_bits(&sdigits, 256) {
            return Err(value_out_of_bounds(
                ruby,
                format!("Number out of range: {}", hex_to_dec(&sdigits)),
            ));
        }
        emit_packed_word(ruby, &be32_from_hex(&sdigits), byte_size, out)
    }
}

/// Decimal string multiplication (both operands are decimal digit strings).
fn mul_dec(a: &str, b: &str) -> String {
    let a: Vec<u8> = a.bytes().map(|c| c - b'0').collect();
    let b: Vec<u8> = b.bytes().map(|c| c - b'0').collect();
    let mut result = vec![0u8; a.len() + b.len()];
    for i in 0..a.len() {
        let da = a[a.len() - 1 - i] as u32;
        let mut carry = 0u32;
        for j in 0..b.len() {
            let db = b[b.len() - 1 - j] as u32;
            let v = result[i + j] as u32 + da * db + carry;
            result[i + j] = (v % 10) as u8;
            carry = v / 10;
        }
        let mut idx = i + b.len();
        while carry > 0 {
            let v = result[idx] as u32 + carry;
            result[idx] = (v % 10) as u8;
            carry = v / 10;
            if idx == result.len() - 1 {
                break;
            }
            idx += 1;
        }
    }
    let s: String = result
        .iter()
        .rev()
        .skip_while(|&&d| d == 0)
        .map(|&d| (b'0' + d) as char)
        .collect();
    if s.is_empty() {
        "0".to_owned()
    } else {
        s
    }
}

/// Integer values only, as decimal digits: the fixed-point scaling is a
/// decimal multiplication. Float/BigDecimal shapes fall back (the reference
/// computes them via Float/BigDecimal arithmetic whose rounding must apply
/// verbatim).
fn decimal_parts(_ruby: &Ruby, value: Value) -> Result<(bool, String), Fail> {
    if let Some(int) = Integer::from_value(value) {
        if let Ok(i) = int.to_i64() {
            return Ok((i < 0, i.unsigned_abs().to_string()));
        }
        let negative: bool = value.funcall("<", (0,)).map_err(Fail::Native)?;
        let s: RString = value.funcall("to_s", ()).map_err(Fail::Native)?;
        let text = String::from_utf8_lossy(unsafe { s.as_slice() }).into_owned();
        let digits = text
            .strip_prefix('-')
            .unwrap_or(&text)
            .trim_start_matches('0')
            .to_owned();
        return Ok((negative, digits));
    }
    Err(Fail::Unsupported)
}

fn emit_packed_word(
    ruby: &Ruby,
    word: &[u8; 32],
    byte_size: usize,
    out: &mut Vec<u8>,
) -> Result<(), Fail> {
    let minimal_len = 32 - word.iter().take_while(|&&b| b == 0).count();
    let _ = ruby;
    if minimal_len > byte_size {
        out.extend_from_slice(&word[32 - minimal_len..]);
    } else {
        out.extend(std::iter::repeat_n(0u8, byte_size - minimal_len));
        out.extend_from_slice(&word[32 - minimal_len..]);
    }
    Ok(())
}

/// Packed address: the four reference branches padded to 20 bytes.
fn packed_address(ruby: &Ruby, value: Value, out: &mut Vec<u8>) -> Result<(), Fail> {
    let address_class = fetch_class(ruby, "Eth::Address")?;
    if value.is_kind_of(address_class) {
        let s: RString = value.funcall("to_s", ())?;
        let text = String::from_utf8_lossy(unsafe { s.as_slice() }).into_owned();
        let hex = text.strip_prefix("0x").unwrap_or(&text);
        let bytes = hex_to_bin(ruby, hex.as_bytes())?;
        out.extend(std::iter::repeat_n(
            0u8,
            20usize.saturating_sub(bytes.len()),
        ));
        out.extend_from_slice(&bytes);
        return Ok(());
    }
    if let Some(int) = Integer::from_value(value) {
        if int.to_i64().map(|i| i < 0).unwrap_or(true) {
            return Err(Fail::Native(Error::new(
                ruby.exception_arg_error(),
                format!("Integer invalid or out of range: {}", display(ruby, value)),
            )));
        }
        let word = uint_word_from_integer(ruby, &int, value)?;
        out.extend_from_slice(&word[12..]);
        return Ok(());
    }
    if let Some(s) = RString::from_value(value) {
        let bytes = unsafe { s.as_slice() };
        if bytes.len() == 20 {
            out.extend_from_slice(bytes);
            return Ok(());
        } else if bytes.len() == 40 {
            let decoded = hex_to_bin(ruby, bytes)?;
            out.extend_from_slice(&decoded);
            return Ok(());
        } else if bytes.len() == 42 && bytes.starts_with(b"0x") {
            let decoded = hex_to_bin(ruby, &bytes[2..])?;
            out.extend_from_slice(&decoded);
            return Ok(());
        }
    }
    Err(encoding_error(
        ruby,
        format!("Could not parse address: {}", display(ruby, value)),
    ))
}

// ---------------------------------------------------------------------------
// decoding
// ---------------------------------------------------------------------------

/// A decoded payload slice; `Nil` mirrors Ruby slicing past the end.
#[derive(Clone)]
enum Slice<'a> {
    Data(&'a [u8]),
    /// nil slice; carries the first method the reference derefs, so the
    /// raw NoMethodError message matches eth.rb.
    Nil(&'static str),
}

fn decode_inner(ruby: &Ruby, schemas: &[Schema], data: &[u8]) -> Result<RArray, Fail> {
    let n = schemas.len();
    let mut start_positions: Vec<Option<u128>> = vec![None; n + 1];
    start_positions[n] = Some(data.len() as u128);
    let mut outputs: Vec<Option<Slice>> = vec![None; n];
    let mut pos: usize = 0;

    for (i, t) in schemas.iter().enumerate() {
        if t.dynamic() {
            if pos > data.len() {
                // `Util#deserialize_big_endian_to_int(data[pos, 32])` on nil
                return Err(nil_method_error(ruby, "sub"));
            }
            let end = (pos + 32).min(data.len());
            let off = be_word_sat(&data[pos..end]);
            start_positions[i] = Some(off);
            let mut j = i as isize - 1;
            while j >= 0 && start_positions[j as usize].is_none() {
                start_positions[j as usize] = start_positions[i];
                j -= 1;
            }
            pos += 32;
        } else {
            let size = t.size().unwrap_or(32);
            let end = (pos + size).min(data.len());
            outputs[i] = Some(Slice::Data(&data[pos.min(data.len())..end]));
            pos += size;
        }
    }

    let mut j = n as isize - 1;
    while j >= 0 && start_positions[j as usize].is_none() {
        start_positions[j as usize] = start_positions[n];
        j -= 1;
    }
    if pos > data.len() {
        return Err(decoding_error(ruby, "Not enough data for head"));
    }

    for (i, t) in schemas.iter().enumerate() {
        if t.dynamic() {
            let start = start_positions[i].unwrap_or(0);
            let stop = start_positions[i + 1].unwrap_or(0);
            // Ruby slices `data[offset...next_offset]`; an index beyond
            // `long` raises a RangeError before any nil semantics apply.
            if start > LONG_MAX || stop > LONG_MAX {
                return Err(Fail::Native(Error::new(
                    ruby.exception_range_error(),
                    "bignum too big to convert into 'long'",
                )));
            }
            outputs[i] = if start > data.len() as u128 || stop < start {
                Some(Slice::Nil(nil_method_for(t)))
            } else {
                let s = start as usize;
                let e = (stop as usize).min(data.len());
                Some(Slice::Data(&data[s..e]))
            };
        }
    }

    // Keep decoded values in a Ruby array while later fields decode: a Rust
    // `Vec` would not be seen by the GC and its entries could be collected
    // during an allocation in a subsequent field (issue #1).
    let results = ruby.ary_new_capa(n);
    for (i, t) in schemas.iter().enumerate() {
        match outputs[i].as_ref().expect("outputs fully assigned") {
            Slice::Data(bytes) => results.push(decode_value(ruby, t, bytes)?)?,
            Slice::Nil(method) => match nil_output(ruby, t, method)? {
                Some(v) => results.push(v)?,
                None => results.push(ruby.qnil().as_value())?,
            },
        }
    }
    Ok(results)
}

/// The first method the reference decoder calls on a nil slice per branch.
fn nil_method_for(schema: &Schema) -> &'static str {
    match schema {
        Schema::Tuple(_) => "size",
        Schema::Array(_, length) => {
            if *length == 0 {
                "[]" // reads the length word first
            } else {
                "size"
            }
        }
        Schema::UInt(_) | Schema::Int(_) => "sub",
        Schema::Str | Schema::Bytes | Schema::Bool => "[]",
        Schema::Address => "unpack",
        Schema::Hash(_) | Schema::BytesN(_) => "[]",
        Schema::Fixed { .. } => "sub",
    }
}

/// Nil slices on some branches produce non-NoMethodError outcomes.
fn nil_output(ruby: &Ruby, schema: &Schema, method: &'static str) -> Result<Option<Value>, Fail> {
    match schema {
        Schema::Address => Err(Fail::Native(Error::new(
            ruby.exception_type_error(),
            "Value must be an instance of String",
        ))),
        // `data[0, N]` on nil returns nil as the decoded value
        Schema::Hash(_) | Schema::BytesN(_) => Ok(None),
        _ => Err(nil_method_error(ruby, method)),
    }
}

fn be_word_sat(word: &[u8]) -> u128 {
    if word.len() == 32 && word[..16].iter().any(|&b| b != 0) {
        return u128::MAX; // value beyond 128 bits: saturate for comparisons
    }
    let mut n: u128 = 0;
    for &b in word {
        n = (n << 8) | b as u128;
    }
    n
}

fn decode_value(ruby: &Ruby, schema: &Schema, data: &[u8]) -> Result<Value, Fail> {
    match schema {
        Schema::Str | Schema::Bytes => {
            let l = be_word_sat(word_prefix(data));
            let body: &[u8] = if data.len() >= 32 {
                &data[32..]
            } else {
                return Err(nil_method_error(ruby, "size"));
            };
            let expected = ceil32_u128(l);
            if body.len() as u128 != expected {
                return Err(decoding_error(
                    ruby,
                    "Wrong data size for string/bytes object",
                ));
            }
            let len = (l.min(body.len() as u128)) as usize;
            // `Decoder.type` early-returns the binary slice for dynamic
            // string/bytes; the UTF-8 re-tag only exists in the unreachable
            // primitive branch, so parity means plain binary here.
            shared_or_copy(ruby, body, len)
        }
        Schema::BytesN(n_bits) => {
            let len = (*n_bits as usize).min(data.len());
            shared_or_copy(ruby, data, len)
        }
        Schema::Hash(n_bits) => {
            let n = *n_bits as usize;
            if n <= 32 {
                let start = 32 - n;
                let len = n.min(data.len().saturating_sub(start));
                let start = start.min(data.len());
                Ok(ruby.str_from_slice(&data[start..start + len]).as_value())
            } else {
                // Reference indexes with a negative start; replicate the nil
                // or wrapped slice Ruby produces.
                let start = data.len() as isize - (n as isize - 32);
                if start <= 0 {
                    Ok(ruby.qnil().as_value())
                } else {
                    let s = start as usize;
                    let len = n.min(data.len().saturating_sub(s));
                    Ok(ruby.str_from_slice(&data[s..s + len]).as_value())
                }
            }
        }
        Schema::Address => {
            let mut hex = String::with_capacity(42);
            hex.push_str("0x");
            for &b in &data[12..] {
                hex.push(char::from_digit((b >> 4) as u32, 16).unwrap_or('0'));
                hex.push(char::from_digit((b & 0xf) as u32, 16).unwrap_or('0'));
            }
            let s = ruby.str_new(&hex);
            Ok(s.as_value())
        }
        Schema::UInt(_) => {
            let digits = be_word_to_hex(data);
            integer_from_hex(ruby, &digits)
        }
        Schema::Int(bits) => {
            let digits = be_word_to_hex(data);
            let threshold_bits = (*bits - 1) as usize;
            if hex_fits_bits(&digits, threshold_bits) && !is_exact_pow2(&digits, threshold_bits) {
                integer_from_hex(ruby, &digits)
            } else {
                // negative: value = u - 2**256 = -(2**256 - u)
                let u = be32_from_hex(&digits);
                let mut magnitude = [0u8; 32];
                magnitude.copy_from_slice(&u);
                negate32(&mut magnitude); // 2**256 - u
                let mag_digits = word_to_hex(&magnitude);
                let int = integer_from_hex(ruby, &mag_digits)?;
                let neg: Value = int.funcall("-@", ()).map_err(Fail::Native)?;
                Ok(neg)
            }
        }
        Schema::Bool => Ok(if data.last() == Some(&1) {
            ruby.qtrue().as_value()
        } else {
            ruby.qfalse().as_value()
        }),
        Schema::Array(elem, length) => decode_array(ruby, elem, *length, data),
        Schema::Tuple(comps) => decode_tuple(ruby, comps, data),
        // unreachable: packed encoding has no decoder and standard compile
        // rejects the fixed family
        Schema::Fixed { .. } => Err(decoding_error(ruby, "Unknown primitive type: fixed")),
    }
}

/// `arg[0, 32]` semantics: shorter when fewer bytes are available.
fn word_prefix(data: &[u8]) -> &[u8] {
    &data[..data.len().min(32)]
}

fn be_word_to_hex(word: &[u8]) -> String {
    let mut hex = String::with_capacity(word.len() * 2);
    for &b in word {
        hex.push(char::from_digit((b >> 4) as u32, 16).unwrap_or('0'));
        hex.push(char::from_digit((b & 0xf) as u32, 16).unwrap_or('0'));
    }
    hex.trim_start_matches('0').to_owned()
}

fn word_to_hex(word: &[u8; 32]) -> String {
    be_word_to_hex(word)
}

/// Whether hex digits equal exactly `2**k` (value 2^k, bit length k+1).
fn is_exact_pow2(digits: &str, k: usize) -> bool {
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return false;
    }
    let nibbles = (k + 1).div_ceil(4);
    if digits.len() != nibbles {
        return false;
    }
    let shift = k - 4 * (nibbles - 1);
    let expected: u8 = 1u8 << shift;
    nibble(digits.as_bytes()[0]) == expected
        && digits.as_bytes()[1..].iter().all(|&b| nibble(b) == 0)
}

fn decode_array(ruby: &Ruby, elem: &Schema, length: usize, data: &[u8]) -> Result<Value, Fail> {
    if length == 0 {
        // The length word can exceed `usize`; bound checks run in u128
        // before any truncating conversion.
        let l_word = be_word_sat(word_prefix(data));
        let nested_size = elem.size();
        let items = ruby.ary_new_capa(0);
        if elem.dynamic() {
            if (data.len() as u128) < 32u128.saturating_add(32u128.saturating_mul(l_word)) {
                return Err(decoding_error(ruby, "Wrong data size for dynamic array"));
            }
            let l = l_word as usize;
            let mut offsets = Vec::with_capacity(l);
            for i in 0..l {
                let at = 32 + i * 32;
                let off = be_word_sat(word_prefix(&data[at..])) as i128;
                if (off < 32 * l as i128) || off > data.len() as i128 - 64 {
                    return Err(decoding_error(ruby, "Offset out of bounds"));
                }
                offsets.push(off);
            }
            for (index, &off) in offsets.iter().enumerate() {
                let start = 32 + off as usize;
                let stop = if index + 1 < offsets.len() {
                    32 + offsets[index + 1] as usize
                } else {
                    data.len()
                };
                if stop > data.len() || stop < start {
                    return Err(decoding_error(ruby, "Offset out of bounds"));
                }
                items.push(decode_value(ruby, elem, &data[start..stop])?)?;
            }
        } else {
            let size = nested_size.unwrap_or(0);
            if (data.len() as u128) < 32u128.saturating_add((size as u128).saturating_mul(l_word)) {
                return Err(decoding_error(ruby, "Wrong data size for dynamic array"));
            }
            let l = l_word as usize;
            for i in 0..l {
                let at = 32 + size * i;
                items.push(decode_value(
                    ruby,
                    elem,
                    &data[at..(at + size).min(data.len())],
                )?)?;
            }
        }
        return Ok(items.as_value());
    }

    // static array
    let items = ruby.ary_new_capa(0);
    if elem.dynamic() {
        if data.len() < 32 * length {
            return Err(decoding_error(ruby, "Wrong data size for static array"));
        }
        let mut offsets = Vec::with_capacity(length);
        for i in 0..length {
            let off = be_word_sat(word_prefix(&data[i * 32..])) as i128;
            if off < 32 * length as i128 || off > data.len() as i128 - 32 {
                return Err(decoding_error(ruby, "Offset out of bounds"));
            }
            offsets.push(off);
        }
        for (i, &off) in offsets.iter().enumerate() {
            let stop = if i + 1 < offsets.len() {
                offsets[i + 1] as usize
            } else {
                data.len()
            };
            items.push(decode_value(ruby, elem, &data[off as usize..stop])?)?;
        }
    } else {
        let size = elem.size().unwrap_or(0);
        if data.len() < size * length {
            return Err(decoding_error(ruby, "Wrong data size for static array"));
        }
        for i in 0..length {
            let at = size * i;
            items.push(decode_value(
                ruby,
                elem,
                &data[at..(at + size).min(data.len())],
            )?)?;
        }
    }
    Ok(items.as_value())
}

fn decode_tuple(
    ruby: &Ruby,
    comps: &[(Option<String>, Schema)],
    data: &[u8],
) -> Result<Value, Fail> {
    let result = ruby.ary_new_capa(comps.len());

    // head scan
    let mut head_offset: usize = 0;
    let mut dynamic_offsets: Vec<(usize, u128)> = Vec::new();
    for (index, (_, comp)) in comps.iter().enumerate() {
        if comp.dynamic() {
            if head_offset + 32 > data.len() {
                return Err(decoding_error(ruby, "Offset out of bounds"));
            }
            let pointer = be_word_sat(&data[head_offset..head_offset + 32]);
            dynamic_offsets.push((index, pointer));
            head_offset += 32;
        } else {
            let size = comp.size().unwrap_or(0);
            if head_offset + size > data.len() {
                return Err(decoding_error(ruby, "Offset out of bounds"));
            }
            head_offset += size;
        }
    }

    // sorted dynamic ranges with overlap checks
    let mut ranges: Vec<Option<(usize, usize)>> = vec![None; comps.len()];
    {
        let mut sorted = dynamic_offsets.clone();
        sorted.sort_by_key(|&(_, pointer)| pointer);
        for (idx, &(index, pointer)) in sorted.iter().enumerate() {
            if (pointer as usize) < head_offset || pointer > data.len() as u128 {
                return Err(decoding_error(ruby, "Offset out of bounds"));
            }
            let next_pointer = if idx + 1 < sorted.len() {
                sorted[idx + 1].1
            } else {
                data.len() as u128
            };
            if next_pointer < pointer || next_pointer > data.len() as u128 {
                return Err(decoding_error(ruby, "Offset out of bounds"));
            }
            ranges[index] = Some((pointer as usize, next_pointer as usize));
        }
    }

    let mut offset: usize = 0;
    for (index, (name, comp)) in comps.iter().enumerate() {
        let _ = name;
        if comp.dynamic() {
            let (pointer, next_offset) = ranges[index].expect("range computed");
            if pointer > data.len() || next_offset > data.len() || next_offset < pointer {
                return Err(decoding_error(ruby, "Offset out of bounds"));
            }
            result.push(decode_value(ruby, comp, &data[pointer..next_offset])?)?;
            offset += 32;
        } else {
            let size = comp.size().unwrap_or(0);
            if offset + size > data.len() {
                return Err(decoding_error(ruby, "Offset out of bounds"));
            }
            result.push(decode_value(
                ruby,
                comp,
                &data[offset..(offset + size).min(data.len())],
            )?)?;
            offset += size;
        }
    }
    Ok(result.as_value())
}
