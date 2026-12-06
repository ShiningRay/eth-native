# frozen_string_literal: true

require "spec_helper"

# Packed (non-standard) encoding parity: Eth::Native::Abi.packed_encode vs.
# Eth::Abi.solidity_packed, covering integers, fixed-point (integer values),
# hashes, arrays, tuples and every fallback shape.
RSpec.describe "Eth::Native::Abi.packed_encode", reference: true do
  let(:native) { Eth::Native::Abi }

  def outcome
    yield
  rescue StandardError => e
    e
  end

  def assert_packed_parity(type_strings, args)
    n = outcome { native.packed_encode(type_strings, args) }
    r = outcome { Eth::Abi.solidity_packed(type_strings, args) }
    if n.is_a?(Exception) || r.is_a?(Exception)
      expect(n.class).to eq(r.class), "#{type_strings.inspect} #{args.inspect[0, 40]}: class"
      expect(n.message).to eq(r.message), "#{type_strings.inspect} #{args.inspect[0, 40]}: message"
    else
      expect(n).to eq(r), "#{type_strings.inspect} #{args.inspect[0, 40]}: value"
    end
  end

  it "matches the reference on scalar and dynamic types" do
    cases = [
      [["uint8"], [0]], [["uint8"], [255]], [["uint8"], [256]], [["uint8"], [-1]],
      [["uint256"], [2**256 - 1]], [["uint256"], [2**256]],
      [["int16"], [-2]], [["int8"], [-128]], [["int64"], [-2**63]],
      [["bool"], [true]], [["bool"], [false]], [["bool"], ["x"]],
      [["address"], ["0xcd2a3d9f938e13cd947ec05abc7fe734df8dd826"]],
      [["address"], ["cd2a3d9f938e13cd947ec05abc7fe734df8dd826"]],
      [["address"], [12345]],
      [["bytes4"], ["deadbeef"]], [["bytes4"], ["0xdeadbeef"]],
      [["bytes4"], ["deadbeefff"]],
      [["string"], ["hello"]], [["bytes"], ["\x00\xff".b]],
      [["hash32"], ["cd" * 32]], [["hash32"], ["0x" + "cd" * 31]],
      [["hash32"], ["0x" + "ab" * 32]],
      [["uint32"], [100_000]], [["uint8[]"], [[1, 2, 3]]],
      [["uint8[3]"], [[1, 2, 3]]], [["uint8[2]"], [[1, 2, 3]]],
      [["tuple(uint8,string)"], [[7, "x"]]],
    ]
    cases.each { |t, a| assert_packed_parity(t, a) }
  end

  it "matches the reference on integer fixed-point values" do
    cases = [
      [["ufixed128x128"], [1]], [["fixed64x64"], [-2**62]],
      [["ufixed16x2"], [200]], [["ufixed16x2"], [2**15]],
      [["fixed128x128"], [-(2**127)]],
    ]
    cases.each { |t, a| assert_packed_parity(t, a) }
  end

  it "falls back explicitly for Float and BigDecimal fixed-point values" do
    # The reference computes these through Float/BigDecimal arithmetic whose
    # rounding must apply verbatim; the native path refuses those shapes.
    cases = [
      [["ufixed128x128"], [1.5]],
      [["fixed64x64"], [-1.25]],
      [["ufixed16x2"], [3.14]],
      [["fixed128x128"], [-(2**127) + 0.5]],
    ]
    cases.each { |t, a| assert_packed_parity(t, a) }
  end

  it "falls back explicitly for inline tuples and non-string types" do
    cases = [
      [["(uint8)"], [[1]]],
      [[Eth::Abi::Type.parse("uint8")], [1]],
      [["uint8", Eth::Abi::Type.parse("uint8")], [1, 2]],
    ]
    cases.each { |t, a| assert_packed_parity(t, a) }
  end

  it "preserves the length-mismatch error" do
    assert_packed_parity(["uint8", "uint8"], [1])
    assert_packed_parity(["uint8"], [1, 2])
  end

  it "matches the reference on mixed multi-argument payloads" do
    assert_packed_parity(
      ["address", "uint256", "bytes4", "string", "bool[]"],
      ["0xcd2a3d9f938e13cd947ec05abc7fe734df8dd826", 2**200, "deadbeef", "mixed", [true, false]]
    )
  end
end
