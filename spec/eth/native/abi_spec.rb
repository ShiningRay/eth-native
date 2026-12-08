# frozen_string_literal: true

require "spec_helper"
require "json"

RSpec.describe Eth::Native::Abi, reference: true do
  let(:abi_tests) do
    JSON.parse File.read(
      File.expand_path("../../fixtures/ethereum/tests/ABITests/basic_abi_tests.json", __dir__),
      encoding: "ascii-8bit",
    )
  end

  def outcome
    yield
  rescue StandardError => e
    e
  end

  def assert_same_outcome(native_result, reference_result, label)
    if native_result.is_a?(Exception) || reference_result.is_a?(Exception)
      expect(native_result.class).to eq(reference_result.class), "#{label}: class mismatch"
      expect(native_result.message).to eq(reference_result.message), "#{label}: message mismatch"
    else
      expect(native_result).to eq(reference_result), "#{label}: value mismatch"
    end
  end

  describe ".compile" do
    it "compiles parsed types into a native schema" do
      schema = described_class.compile([Eth::Abi::Type.parse("uint256"), "string"])
      expect(schema.native?).to be(true)
      expect(schema.encode([1, "x"])).to eq(Eth::Abi.encode(["uint256", "string"], [1, "x"]))
    end

    it "delegates unsupported standard-encoder base types to the reference" do
      # The standard encoder does not support the fixed/real family; the
      # schema compiles to RubySchema and delegates explicitly.
      schema = described_class.compile([Eth::Abi::Type.parse("ufixed128x128")])
      expect(schema.native?).to be(false)
      expect(schema.encode([1.5])).to eq(Eth::Abi.encode(["ufixed128x128"], [1.5]))
    end
  end

  describe "encode/decode parity" do
    it "matches the reference on official ethereum/tests ABI vectors" do
      abi_tests.each do |name, test|
        types = test["types"]
        args = test["args"]
        expected = Eth::Util.hex_to_bin(test["result"])

        schema = described_class.compile(types.map { |t| Eth::Abi::Type.parse(t) })
        encoded = schema.encode(args)
        expect(encoded).to eq(expected), "fixture #{name}"
        expect(encoded).to eq(Eth::Abi.encode(types, args)), "fixture #{name}"

        decoded = schema.decode(encoded)
        expect(decoded).to eq(Eth::Abi.decode(types, encoded)), "fixture #{name}"
      end
    end

    it "round-trips static and dynamic scalars, arrays and nested tuples" do
      cases = [
        ["uint8", [0]],
        ["uint8", [255]],
        ["int8", [-128]],
        ["int256", [2**255 - 1]],
        ["int256", [-2**255]],
        ["bool", [true]],
        ["address", ["0xcd2a3d9f938e13cd947ec05abc7fe734df8dd826"]],
        ["bytes4", ["deadbeef"]],
        ["bytes32", ["0x" + "ab" * 32]],
        ["hash32", ["cd" * 32]],
        ["string", [""]],
        ["string", ["Hello, world!"]],
        ["bytes", [""].first ? ["\x00\xff\x00".b] : []],
        ["uint256[]", [[]]],
        ["uint256[]", [[0, 1, 2**256 - 1]]],
        ["uint32[3]", [[1, 2, 3]]],
        ["string[2]", [["a", "bc"]]],
        ["string[]", [["", "dynamic strings", "0x1234"]]],
        ["(uint256,string)", [[1, "tuple"]]],
        ["(uint256,(bool,string)[],bytes4)[2]", [[[2**100, [[true, "abc"], [false, ""]], "deadbeef"], [0, [], ""]]]],
        ["(string,uint256,bool)[]", [[["a", 1, true], ["b", 2, false]]]],
        ["uint256[][2]", [[[1, 2], [3]]]],
        ["(uint128,address)", [[2**127 - 1, "0xcd2a3d9f938e13cd947ec05abc7fe734df8dd826"]]],
        ["bytes[]", [["\x01".b, "\x02\x03".b]]],
      ]
      cases.each do |type_string, args|
        type = Eth::Abi::Type.parse(type_string)
        schema = described_class.compile([type])
        reference = Eth::Abi.encode([type_string], args)

        encoded = schema.encode(args)
        expect(encoded).to eq(reference), "type #{type_string}"

        decoded = schema.decode(encoded)
        expect(decoded).to eq(Eth::Abi.decode([type_string], encoded)), "type #{type_string} decode"
      end
    end

    it "supports hash encoding from integers and hex" do
      schema = described_class.compile([Eth::Abi::Type.parse("hash32")])
      [2**200, "cd" * 32, "0x" + "ab" * 31].each do |value|
        expect(schema.encode([value])).to eq(Eth::Abi.encode(["hash32"], [value])), value.inspect
      end

      # invalid shapes raise identical errors on both backends
      native = outcome { schema.encode(["0x" + "ab" * 32]) }
      reference = outcome { Eth::Abi.encode(["hash32"], ["0x" + "ab" * 32]) }
      assert_same_outcome(native, reference, "oversized hex hash")
    end

    it "matches tuple component access by hash keys" do
      named = Eth::Abi::Type.parse(
        "(uint256,string)",
        [{ "type" => "uint256", "name" => "value" }, { "type" => "string", "name" => "label" }],
      )
      schema = described_class.compile([named])
      expected = Eth::Abi.encode([named], [{ value: 7, label: "named" }])
      expect(schema.encode([{ "value" => 7, "label" => "named" }])).to eq(expected)

      # missing static key raises KeyError like `Hash#fetch`
      native = outcome { schema.encode([{ "value" => 7 }]) }
      reference = outcome { Eth::Abi.encode([named], [{ "value" => 7 }]) }
      assert_same_outcome(native, reference, "missing key")

      # anonymous tuples fall back to nil component names
      anonymous = Eth::Abi::Type.parse("(uint256,string)")
      anon_schema = described_class.compile([anonymous])
      native = outcome { anon_schema.encode([{ 0 => 7, 1 => "x" }]) }
      reference = outcome { Eth::Abi.encode([anonymous], [{ 0 => 7, 1 => "x" }]) }
      assert_same_outcome(native, reference, "anonymous tuple by hash")
    end

    it "decodes many payloads with one compiled schema" do
      type = Eth::Abi::Type.parse("(uint256,string)")
      schema = described_class.compile([type])
      payloads = [[1, "a"], [2, "b"], [2**200, "long".b]].map { |v| Eth::Abi.encode([type], [v]) }
      results = schema.decode_many(payloads)
      expect(results).to eq(payloads.map { |p| Eth::Abi.decode([type], p) })
    end

    it "keeps decode_many results alive through GC pressure" do
      # Regression for issue #1: intermediate results held only in a Rust
      # Vec were invisible to the GC and could be collected mid-batch.
      type = Eth::Abi::Type.parse("(string,string,uint256[])")
      schema = described_class.compile([type])
      payload = Eth::Abi.encode([type], [["a" * 100, "b" * 100, (1..32).to_a]])
      payloads = Array.new(8) { payload }

      previous_stress = GC.stress
      begin
        GC.stress = true
        results = schema.decode_many(payloads)
      ensure
        GC.stress = previous_stress
      end

      expected = Eth::Abi.decode([type], payload)
      expect(results.length).to eq(payloads.length)
      expect(results).to all(eq(expected))
    end

    it "preserves error categories and messages on encode" do
      schema = described_class.compile([
        Eth::Abi::Type.parse("uint8"), Eth::Abi::Type.parse("int8"),
        Eth::Abi::Type.parse("bool"), Eth::Abi::Type.parse("address"),
        Eth::Abi::Type.parse("string"), Eth::Abi::Type.parse("bytes4"),
        Eth::Abi::Type.parse("uint256[2]"), Eth::Abi::Type.parse("(uint8,string)"),
        Eth::Abi::Type.parse("hash32"),
      ])
      cases = [
        [2**8, 1, true, "0xcd2a3d9f938e13cd947ec05abc7fe734df8dd826", "s", "deadbeef", [1, 2], [1, "x"], "0x" + "ab" * 32],
        [1, 128, true, "0xcd2a3d9f938e13cd947ec05abc7fe734df8dd826", "s", "deadbeef", [1, 2], [1, "x"], "0x" + "ab" * 32],
        [1, 1, "not bool", "0xcd2a3d9f938e13cd947ec05abc7fe734df8dd826", "s", "deadbeef", [1, 2], [1, "x"], "0x" + "ab" * 32],
        [1, 1, true, "0x123", "s", "deadbeef", [1, 2], [1, "x"], "0x" + "ab" * 32],
        [1, 1, true, "0xcd2a3d9f938e13cd947ec05abc7fe734df8dd826", 42, "deadbeef", [1, 2], [1, "x"], "0x" + "ab" * 32],
        [1, 1, true, "0xcd2a3d9f938e13cd947ec05abc7fe734df8dd826", "s", "deadbeeftoolong", [1, 2], [1, "x"], "0x" + "ab" * 32],
        [1, 1, true, "0xcd2a3d9f938e13cd947ec05abc7fe734df8dd826", "s", "deadbeef", [1], [1, "x"], "0x" + "ab" * 32],
        [1, 1, true, "0xcd2a3d9f938e13cd947ec05abc7fe734df8dd826", "s", "deadbeef", [1, 2], "not a tuple", "0x" + "ab" * 32],
        [1, 1, true, "0xcd2a3d9f938e13cd947ec05abc7fe734df8dd826", "s", "deadbeef", [1, 2], [1, "x"], "0x" + "ab" * 31],
      ]
      cases.each_with_index do |args, i|
        native = outcome { schema.encode(args) }
        reference = outcome { Eth::Abi.encode(["uint8", "int8", "bool", "address", "string", "bytes4", "uint256[2]", "(uint8,string)", "hash32"], args) }
        assert_same_outcome(native, reference, "case #{i}")
      end
    end

    it "preserves error categories and messages on decode" do
      schema = described_class.compile([
        Eth::Abi::Type.parse("string"), Eth::Abi::Type.parse("uint256[]"),
        Eth::Abi::Type.parse("(uint8,string)"), Eth::Abi::Type.parse("uint8[2]"),
      ])
      bad_payloads = [
        "\x00".b,                        # truncated head
        "\x20".b + "\x00".b * 31,        # string length beyond payload
        "\x00".b * 31 + "\x01".b + "\xff".b * 32, # dynamic array bad size
      ]
      bad_payloads.each_with_index do |payload, i|
        native = outcome { schema.decode(payload) }
        reference = outcome { Eth::Abi.decode(["string", "uint256[]", "(uint8,string)", "uint8[2]"], payload) }
        assert_same_outcome(native, reference, "payload #{i}")
      end
    end

    it "accepts hex-shaped payloads like the reference" do
      type = Eth::Abi::Type.parse("uint256")
      schema = described_class.compile([type])
      encoded = Eth::Abi.encode([type], [12345])
      hex = Eth::Util.bin_to_prefixed_hex(encoded)
      expect(schema.decode(hex)).to eq(Eth::Abi.decode(["uint256"], hex))
    end
  end
end
