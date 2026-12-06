# frozen_string_literal: true

require "spec_helper"
require "json"

RSpec.describe Eth::Native::Rlp, reference: true do
  let(:native) { described_class }
  let(:reference) { Eth::Rlp }
  let(:rlp_tests) { JSON.parse File.read(RlpSpecHelpers::FIXTURE_PATH, encoding: "ascii-8bit") }

  describe ".decode" do
    it "matches the reference on official ethereum/tests vectors" do
      rlp_tests.each do |name, test|
        rlp = Eth::Util.remove_hex_prefix test["out"].downcase
        expected = fixture_input(test)
        binary = Eth::Util.hex_to_bin(rlp)

        decoded = native.decode(binary)
        expect(decoded).to eq(reference.decode(binary)), "fixture #{name}"

        # The fixture expectation needs the same convenience conversions as
        # the eth.rb spec suite; "multilist" additionally needs a custom
        # sedes there, so for it only the reference parity above is asserted.
        if expected.is_a?(Integer)
          decoded = Eth::Util.deserialize_big_endian_to_int(decoded)
          expect(decoded).to eq(expected), "fixture #{name}"
        elsif name != "multilist"
          expect(decoded).to eq(expected), "fixture #{name}"
        end
      end
    end

    it "treats hex and binary inputs identically like the reference" do
      rlp_tests.each do |name, test|
        expected_rlp = Eth::Util.remove_hex_prefix test["out"].downcase
        binary = Eth::Util.hex_to_bin(expected_rlp)

        from_hex = native.decode(expected_rlp)
        from_binary = native.decode(binary)
        expect(from_hex).to eq(from_binary), "fixture #{name}"
        expect(from_hex).to eq(reference.decode(expected_rlp)), "fixture #{name}"

        expect(deep_encodings(from_hex)).to all(eq(Encoding::BINARY)), "fixture #{name}"
      end
    end

    it "matches the reference on canonical and boundary error inputs" do
      cases = [
        # canonical checks
        "\x81\x00".b,
        "\x81\x7f".b,
        "\x81".b,
        "\xb8\x05abcde".b,
        "\xb8\x05abc".b,
        "\xb8\x05".b,
        "\xb8\x00a".b,
        "\xb9\x00\x38".b,
        "\xb9\x01\x02".b,
        "\xf8\x05abcde".b,
        "\xf8\x00a".b,
        "\xf9\x00\x38".b,
        # boundary / superfluous bytes
        "".b,
        "\x80\x01".b,
        "\xc0\x01".b,
        "\x83dog\x00".b,
        "\xc2\x8d\x01".b,
        "\xc1\x8d".b,
        "\xb8\x02\x01\x38".b,  # negative superfluous count
        "\xba\xff\xff\xff\xff\xff\x01".b, # huge claimed length, negative count
        # hex-vs-binary heuristic corners
        "0xzz".b,
        "0x".b,
        "0".b,
        "deadbeef".b,
        "0X83646F67".b,
        "0x636131".b,  # converts to bytes that themselves look like hex
      ]
      cases.each do |input|
        assert_same_outcome(
          outcome { native.decode(input) },
          outcome { reference.decode(input) },
          input.inspect,
        )
      end
    end

    it "matches the reference error behaviour for non-String and encoding inputs" do
      inputs = [
        nil,
        123,
        :sym,
        3.14,
        Object.new,
        true,
        # String subclass semantics: hex-shaped raises TypeError, non-hex
        # binary raises NoMethodError, invalid encoding raises ArgumentError.
        Eth::Rlp::Data.new("0x80"),
        Eth::Rlp::Data.new("\x80".b),
        Eth::Rlp::Data.new("dog"),
        "0x80\xff".dup.force_encoding(Encoding::UTF_8),
        "\x81\x00",  # invalid UTF-8 literal hits the reference's regex check
        "\xc3\xa9".dup.force_encoding(Encoding::UTF_8),  # valid UTF-8, not hex
      ]
      inputs.each do |input|
        assert_same_outcome(
          outcome { native.decode(input) },
          outcome { reference.decode(input) },
          input.inspect,
        )
      end
    end

    it "falls back to the reference beyond the native depth limit" do
      payload = wrap_deep("\x01", Eth::Native::Rlp::MAX_NATIVE_DEPTH + 1)
      expect(native.decode(payload)).to eq(reference.decode(payload))
    end

    it "decodes valid nesting within the depth limit natively" do
      payload = wrap_deep("\x01", Eth::Native::Rlp::MAX_NATIVE_DEPTH)
      expect(native.decode(payload)).to eq(reference.decode(payload))
    end

    it "matches the reference on nested string samples" do
      samples = [
        [1, "two", [3, ""]],
        [[]],
        [["a", "b"], [1, [2, [3]]]],
        ["0123456789abcdef", 2**256],
      ]
      samples.each do |sample|
        encoded = native.encode(sample)
        expect(native.decode(encoded)).to eq(reference.decode(encoded)), sample.inspect
      end
    end

    it "decodes the same output for hex input produced by the native encoder" do
      encoded = native.encode([1, "two", [3, ""]])
      hex = Eth::Util.bin_to_prefixed_hex(encoded)
      expect(native.decode(hex)).to eq(native.decode(encoded))
      expect(native.decode(hex)).to eq(["\x01", "two", ["\x03", ""]])
    end
  end

  # Builds a valid nested list of the given depth with correct length
  # prefixes at every level.
  def wrap_deep(inner, depth)
    payload = inner.b
    depth.times do
      if payload.size < 56
        payload = (0xc0 + payload.size).chr + payload
      else
        size = payload.size
        length_bytes = [size].pack("Q>").sub(/\A\x00+/, "")
        payload = (0xf7 + length_bytes.size).chr + length_bytes + payload
      end
    end
    payload
  end

  # Collects the encodings of all strings in a decoded tree.
  def deep_encodings(value)
    case value
    when Array then value.flat_map { |item| deep_encodings(item) }
    else [value.encoding]
    end
  end
end
