# frozen_string_literal: true

require "spec_helper"
require "json"
require "set"

RSpec.describe Eth::Native::Rlp, reference: true do
  let(:native) { described_class }
  let(:reference) { Eth::Rlp }
  let(:rlp_tests) { JSON.parse File.read(RlpSpecHelpers::FIXTURE_PATH, encoding: "ascii-8bit") }

  describe ".encode" do
    it "matches the reference byte for byte on official ethereum/tests vectors" do
      rlp_tests.each do |name, test|
        object = fixture_input(test)
        expected_rlp = Eth::Util.remove_hex_prefix test["out"].downcase

        encoded = native.encode object

        expect(encoded).to eq(Eth::Util.hex_to_bin(expected_rlp)), "fixture #{name}"
        expect(encoded).to eq(reference.encode(object)), "fixture #{name}"
        expect(encoded.encoding).to eq(Encoding::BINARY), "fixture #{name}"
      end
    end

    it "round-trips every official vector through the native decoder" do
      rlp_tests.each do |name, test|
        object = fixture_input(test)
        encoded = native.encode object
        decoded = native.decode encoded
        expect(decoded).to eq(reference.decode(encoded)), "fixture #{name}"
      end
    end

    it "handles boundary integers without a fallback" do
      integers = [
        0, 1, 127, 128, 255, 256,
        2**256 - 1, 2**256, 2**256 + 1,
        2**1024, 2**16384 + 12345,
        (2**4096 - 1) * 3,
      ]
      integers.each do |n|
        expect(native.encode(n)).to eq(reference.encode(n)), "integer #{n}"
      end
    end

    it "encodes deep native trees within the depth limit" do
      deep = 1
      Eth::Native::Rlp::MAX_NATIVE_DEPTH.times { deep = [deep] }
      expect(native.encode(deep)).to eq(reference.encode(deep))
    end

    it "falls back to the reference for inputs reserved for Ruby" do
      custom_sedes = Eth::Rlp::Sedes::BigEndianInt.new(4)
      inputs = [
        {},
        { "a" => 1, "b" => [1, 2] },
        Eth::Rlp::Data.new("already-encoded"),
        Class.new(String).new("subclass"),
        -1,
        -2**256,
        nil,
        true,
        false,
        3.14,
        :symbol,
        [1, { "nested" => "hash" }, -2],
        Set.new([1, 2]),
        custom_sedes,
      ]
      inputs.each do |input|
        assert_same_outcome(
          outcome { native.encode(input) },
          outcome { reference.encode(input) },
          input.class.to_s,
        )
      end
    end

    it "falls back to the reference beyond the native depth limit" do
      too_deep = 1
      (Eth::Native::Rlp::MAX_NATIVE_DEPTH + 1).times { too_deep = [too_deep] }
      expect(native.encode(too_deep)).to eq(reference.encode(too_deep))
    end

    it "raises UnsupportedInput without the pure-Ruby fallback" do
      hide_const("Eth::Rlp")
      expect { native.encode(-1) }.to raise_error(
        Eth::Native::Rlp::UnsupportedInput,
        /pure-Ruby RLP implementation/,
      )
      expect { native.encode({}) }.to raise_error(Eth::Native::Rlp::UnsupportedInput)
    end

    it "lets unsupported inputs raise the reference TypeError" do
      # Encoding failures (payload >= 256**8) are unreachable on real inputs;
      # error mapping for unsupported inputs delegates to the reference, so
      # its exact exception class and message surface unchanged.
      expect { native.encode(:unsupported) }.to raise_error(TypeError, /Did not find sedes/)
    end
  end
end
