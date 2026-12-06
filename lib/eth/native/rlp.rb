# frozen_string_literal: true

module Eth
  module Native
    # Whole-payload RLP encode/decode backed by the Rust extension.
    #
    # Byte-for-byte parity with the eth.rb 0.5.18 reference implementation
    # is established by spec against the official ethereum/tests fixtures
    # and differential testing. Inputs the reference implementation routes
    # through custom sedes, non-Array enumerables or `Rlp::Data` are rejected
    # by the native encoder with {UnsupportedInput} and delegated to the
    # pure-Ruby reference; no other failure falls back.
    module Rlp
      # Maximum tree depth handled natively; deeper trees fall back to Ruby.
      MAX_NATIVE_DEPTH = 256

      # Base class for all eth-native RLP errors.
      class Error < ::StandardError; end

      # Raised for inputs reserved for the pure-Ruby implementation.
      class UnsupportedInput < Error; end

      # Raised when encoding fails. Mirrors `Eth::Rlp::EncodingError` with
      # an identical message; remapped when eth.rb is loaded.
      class EncodingError < Error; end

      # Raised when decoding fails. Mirrors `Eth::Rlp::DecodingError` with
      # an identical message; remapped when eth.rb is loaded.
      class DecodingError < Error; end

      # Raised when eth-native is disabled via ETH_NATIVE=0.
      class DisabledError < Error; end

      module_function

      # Encodes a Ruby object tree of Integer, exact String and exact Array
      # nodes in RLP format with a single boundary crossing.
      #
      # @param obj [Object] a tree of Integer, String and Array nodes.
      # @return [String] the RLP-encoded item in ASCII-8BIT.
      # @raise [DisabledError] when eth-native is disabled via ETH_NATIVE=0.
      # @raise [Eth::Rlp::EncodingError, EncodingError] when encoding fails.
      # @raise [TypeError] for inputs the reference implementation rejects,
      #     when the pure-Ruby fallback is loaded.
      def encode(obj)
        ensure_usable!
        ::EthNativeExt.__rlp_encode__(obj)
      rescue UnsupportedInput => e
        fallback(:encode, obj, e)
      rescue EncodingError => e
        remap(e, defined?(::Eth::Rlp) ? ::Eth::Rlp::EncodingError : nil)
      end

      # Decodes an RLP-encoded item, applying the reference string semantics
      # before crossing the boundary: the hex-vs-binary heuristic, its
      # encoding validation, and the exact-type checks of the reference
      # `Util` helpers. Returns binary strings, like the reference decoder.
      #
      # @param data [String] an RLP-encoded item; hex strings are unpacked.
      # @return [Object] the decoded String/Array tree in ASCII-8BIT.
      # @raise [DisabledError] when eth-native is disabled via ETH_NATIVE=0.
      # @raise [NoMethodError] for non-String (or String-subclass, non-hex)
      #     input, like `Util#str_to_bytes` calling `.b` in the reference.
      # @raise [ArgumentError] for non-binary strings with invalid byte
      #     sequences, like the reference's `Util#prefixed?`/`hex?` regexes.
      # @raise [TypeError] for hex strings that are not exact String
      #     instances, like the reference's `Util#hex_to_bin`.
      # @raise [Eth::Rlp::DecodingError, DecodingError] when decoding fails.
      def decode(data)
        ensure_usable!
        ::EthNativeExt.__rlp_decode__(normalize_decode_input!(data))
      rescue UnsupportedInput => e
        fallback(:decode, data, e)
      rescue DecodingError => e
        remap(e, defined?(::Eth::Rlp) ? ::Eth::Rlp::DecodingError : nil)
      end

      # Delegates an input the native encoder marked as unsupported to the
      # pure-Ruby reference implementation, so its exact semantics (custom
      # sedes, other enumerables, `Rlp::Data`, negative integers, ...) are
      # preserved. Native-internal failures never reach this path.
      #
      # Calls the reference encoder/decoder directly instead of
      # `Eth::Rlp.encode/decode`: when eth.rb itself has opted in to the
      # native backend, the routing methods would re-enter this module and
      # recurse.
      def fallback(method, arg, unsupported)
        if defined?(::Eth::Rlp)
          if method == :encode
            ::Eth::Rlp::Encoder.perform(arg)
          else
            ::Eth::Rlp::Decoder.perform(arg)
          end
        else
          raise UnsupportedInput,
            "#{unsupported.message}; the pure-Ruby fallback requires gem 'eth'"
        end
      end

      # Re-raises native errors as the eth.rb reference classes when eth.rb
      # is loaded, preserving the stable message.
      def remap(error, target)
        target ? raise(target, error.message) : raise(error)
      end

      def ensure_usable!
        raise DisabledError, "eth-native is disabled (ETH_NATIVE=0)" if ::Eth::Native.disabled?
      end

      # Replicates `Eth::Rlp::Decoder.perform`'s input handling:
      #
      # 1. Non-String input: `Util#str_to_bytes` calls `.b`, raising
      #    `NoMethodError` outside the decoder's rescue block. String
      #    subclasses have `.b`, so only non-Strings raise.
      # 2. The `hex?` heuristic's regexes raise `ArgumentError` for invalid
      #    byte sequences in non-binary encodings.
      # 3. Hex-shaped input goes through `Util#hex_to_bin`, which requires an
      #    exact `String` (`TypeError` for subclasses) and unpacks odd-length
      #    hex with a leading zero digit.
      # 4. Non-hex input goes back through `Util#str_to_bytes`: `.b` keeps
      #    the bytes, so any String (exact or subclass) passes unchanged
      #    byte-wise.
      #
      # Keeping this in Ruby preserves string semantics exactly and avoids
      # re-running the heuristic over already-converted binary bytes.
      def normalize_decode_input!(data)
        unless data.is_a?(String)
          receiver = data.nil? || data.equal?(true) || data.equal?(false) ? data.inspect : "an instance of #{data.class}"
          raise NoMethodError, "undefined method 'b' for #{receiver}"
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
    end
  end
end
