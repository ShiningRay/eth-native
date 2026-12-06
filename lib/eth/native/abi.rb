# frozen_string_literal: true

module Eth
  module Native
    # Compiled-schema ABI encode/decode backed by the Rust extension.
    #
    # Ruby owns the authoritative `Eth::Abi::Type` parsing; {compile} turns
    # parsed types into an immutable native schema that encodes and decodes
    # whole payloads with a single boundary crossing. Byte-for-byte and
    # error parity with eth.rb 0.5.18 is established by differential spec.
    #
    # Unsupported base types (real/fixed family for now) compile to a
    # {RubySchema} that explicitly delegates to the reference; no silent
    # approximation happens anywhere.
    module Abi
      # Base class for all eth-native ABI errors.
      class Error < ::StandardError; end

      # Raised at compile time for base types the native encoder does not
      # support yet; the schema then delegates to the pure-Ruby reference.
      class UnsupportedType < Error; end

      # Raised for value shapes reserved for the pure-Ruby implementation
      # (BigDecimal coercions); the whole call falls back explicitly.
      class UnsupportedInput < Error; end

      # Raised when encoding fails. Mirrors `Eth::Abi::EncodingError` with
      # an identical message; remapped when eth.rb is loaded.
      class EncodingError < Error; end

      # Raised when decoding fails. Mirrors `Eth::Abi::DecodingError` with
      # an identical message; remapped when eth.rb is loaded.
      class DecodingError < Error; end

      # Raised when a value is out of bounds for its type. Mirrors
      # `Eth::Abi::ValueOutOfBounds`; remapped when eth.rb is loaded.
      class ValueOutOfBounds < Error; end

      # Raised when eth-native is disabled via ETH_NATIVE=0.
      class DisabledError < Error; end

      module_function

      # Compiles parsed `Eth::Abi::Type` objects (or Solidity type strings)
      # into a reusable schema. Compile once — e.g. at contract function
      # initialization — and reuse the handle for every call.
      #
      # @param parsed_types [Array<Eth::Abi::Type, String>] the ABI types.
      # @return [NativeSchema, RubySchema] a schema with `encode`, `decode`,
      #     `decode_many` and `native?`.
      def compile(parsed_types)
        ensure_usable!
        types = parsed_types.map do |t|
          if defined?(::Eth::Abi::Type) && t.is_a?(::Eth::Abi::Type)
            t
          elsif defined?(::Eth::Abi)
            ::Eth::Abi::Type.parse(t)
          else
            raise UnsupportedType, "compiling type strings requires gem 'eth'"
          end
        end
        descriptors = types.map { |t| type_descriptor(t) }
        native = ::EthNativeExt.__abi_compile__(descriptors)
        NativeSchema.new(native, types)
      rescue UnsupportedType
        RubySchema.new(types)
      end

      # Builds the plain-hash descriptor tree the extension expects.
      def type_descriptor(type)
        descriptor = { "base_type" => type.base_type, "dims" => type.dimensions }
        case type.base_type
        when "uint", "int", "hash"
          descriptor["bits"] = type.sub_type.to_i
        when "bytes"
          descriptor["bits"] = type.sub_type.empty? ? 0 : type.sub_type.to_i
        when "ufixed", "ureal", "fixed", "real"
          # Packed::Encoder maps byte size from the high part and scaling
          # from the low part.
          high, low = type.sub_type.split("x").map(&:to_i)
          descriptor["bits"] = high
          descriptor["decimals"] = low
        when "tuple"
          descriptor["comps"] = type.components.map { |c| type_descriptor(c) }
          descriptor["names"] = type.components.map(&:name)
        end
        descriptor
      end

      def ensure_usable!
        raise DisabledError, "eth-native is disabled (ETH_NATIVE=0)" if ::Eth::Native.disabled?
      end

      # Encodes values in non-standard packed mode (`Eth::Abi.solidity_packed`
      # parity). Type strings are parsed once per call like the reference;
      # shapes the reference handles through its own string matching (inline
      # tuples, Type objects, Float/BigDecimal values) fall back explicitly.
      #
      # @param type_strings [Array<String>] Solidity type strings.
      # @param args [Array] the values, one per type.
      # @return [String] the packed encoding in ASCII-8BIT.
      def packed_encode(type_strings, args)
        ensure_usable!
        unless defined?(::Eth::Abi)
          raise UnsupportedType, "packed encoding requires gem 'eth' for Type.parse"
        end
        unless type_strings.is_a?(Array) && type_strings.all? { |t| t.is_a?(String) } &&
               type_strings.all? { |t| !t.include?("(") || t.start_with?("tuple(") }
          return ::Eth::Abi.solidity_packed(type_strings, args)
        end

        descriptors = type_strings.map { |t| type_descriptor(::Eth::Abi::Type.parse(t)) }
        ::EthNativeExt.__abi_packed_encode__(
          ::EthNativeExt.__abi_packed_compile__(descriptors), args
        )
      rescue Abi::UnsupportedInput
        if defined?(::Eth::Abi)
          ::Eth::Abi.solidity_packed(type_strings, args)
        else
          raise
        end
      rescue Abi::EncodingError => e
        Abi.remap(e, defined?(::Eth::Abi) ? ::Eth::Abi::EncodingError : nil)
      rescue Abi::ValueOutOfBounds => e
        Abi.remap(e, defined?(::Eth::Abi) ? ::Eth::Abi::ValueOutOfBounds : nil)
      end

      # Re-raises native errors as the eth.rb reference classes when eth.rb
      # is loaded, preserving the stable message.
      def remap(error, target)
        target ? raise(target, error.message) : raise(error)
      end

      # Replicates `Abi.decode`'s input handling: `Util#hex?`-shaped input is
      # unpacked (with encoding validation like the RLP path); non-String
      # data raises the raw NoMethodError the reference produces when it
      # dereferences `data[pos, 32]`.
      def normalize_decode_data!(data)
        unless data.is_a?(String)
          receiver = data.nil? || data.equal?(true) || data.equal?(false) ? data.inspect : "an instance of #{data.class}"
          raise NoMethodError, "undefined method '[]' for #{receiver}"
        end
        if data.encoding != Encoding::BINARY && !data.valid_encoding?
          raise ArgumentError, "invalid byte sequence in #{data.encoding.name}"
        end

        hex = data.start_with?("0x", "0X") ? data.byteslice(2..) : data
        if hex.match?(/\A[0-9a-fA-F]*\z/)
          raise TypeError, "Value must be an instance of String" unless data.instance_of?(String)

          hex = "0#{hex}" if hex.size.odd?
          [hex].pack("H*")
        else
          data
        end
      end

      # Schema handle whose encode/decode cross the Rust boundary.
      class NativeSchema
        def initialize(native, types)
          @native = native
          @types = types
        end

        # @return [Boolean] true; the schema runs natively.
        def native?
          true
        end

        # Encodes values (wrapped like `Eth::Abi.encode` wraps its args).
        #
        # @param args [Array] the values, one per schema type.
        # @return [String] the ABI-encoded payload in ASCII-8BIT.
        def encode(args)
          args = [args] unless args.instance_of?(Array)
          ::EthNativeExt.__abi_encode__(@native, args)
        rescue Abi::UnsupportedInput => e
          fallback(:encode, args, e)
        rescue Abi::EncodingError => e
          Abi.remap(e, defined?(::Eth::Abi) ? ::Eth::Abi::EncodingError : nil)
        rescue Abi::ValueOutOfBounds => e
          Abi.remap(e, defined?(::Eth::Abi) ? ::Eth::Abi::ValueOutOfBounds : nil)
        end

        # Decodes a payload (hex or binary, per the reference heuristic).
        #
        # @param data [String] the ABI-encoded payload.
        # @return [Array] the decoded values.
        def decode(data)
          data = Abi.normalize_decode_data!(data)
          ::EthNativeExt.__abi_decode__(@native, data)
        rescue Abi::UnsupportedInput => e
          fallback(:decode, data, e)
        rescue Abi::DecodingError => e
          Abi.remap(e, defined?(::Eth::Abi) ? ::Eth::Abi::DecodingError : nil)
        end

        # Decodes many payloads with the same compiled schema.
        #
        # @param payloads [Array<String>] ABI-encoded payloads.
        # @return [Array<Array>] one result array per payload.
        def decode_many(payloads)
          normalized = payloads.map { |p| Abi.normalize_decode_data!(p) }
          ::EthNativeExt.__abi_decode_many__(@native, normalized)
        rescue Abi::UnsupportedInput => e
          fallback(:decode_many, payloads, e)
        rescue Abi::DecodingError => e
          Abi.remap(e, defined?(::Eth::Abi) ? ::Eth::Abi::DecodingError : nil)
        end

        private

        # Explicit fallback for unsupported value shapes; native-internal
        # failures never reach this path. Calls the reference directly so a
        # routing adapter in eth.rb cannot re-enter this module.
        def fallback(method, arg, unsupported)
          if defined?(::Eth::Abi)
            case method
            when :encode then ::Eth::Abi.encode(@types, arg)
            when :decode then ::Eth::Abi.decode(@types, arg)
            else
              payloads = arg.map { |p| Abi.normalize_decode_data!(p) }
              payloads.map { |p| ::Eth::Abi.decode(@types, p) }
            end
          else
            raise Abi::UnsupportedInput,
              "#{unsupported.message}; the pure-Ruby fallback requires gem 'eth'"
          end
        end
      end

      # Schema for base types the native encoder does not support yet.
      # Everything is delegated to the pure-Ruby reference.
      class RubySchema
        def initialize(types)
          @types = types
        end

        # @return [Boolean] false; the schema runs in Ruby.
        def native?
          false
        end

        def encode(args)
          require_reference!
          ::Eth::Abi.encode(@types, args)
        end

        def decode(data)
          require_reference!
          ::Eth::Abi.decode(@types, data)
        end

        def decode_many(payloads)
          payloads.map { |p| decode(p) }
        end

        private

        def require_reference!
          raise UnsupportedType,
            "unsupported ABI types require gem 'eth' for the pure-Ruby path" unless defined?(::Eth::Abi)
        end
      end
    end
  end
end
