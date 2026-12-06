# frozen_string_literal: true

require "spec_helper"

# Seeded differential fuzzing: native vs. the pinned eth.rb reference. Case
# counts are bounded to keep the suite fast; the seed is fixed so failures
# reproduce deterministically.
RSpec.describe Eth::Native::Rlp, reference: true do
  let(:native) { described_class }
  let(:reference) { Eth::Rlp }
  let(:rng) { Random.new(20261206) }

  # Random tree of native-supported types (Integer, binary String, Array).
  def gen_native_tree(rng, depth = 0)
    r = rng.rand(10)
    if depth >= 5 || r < 3
      case rng.rand(4)
      when 0 then rng.rand(2**rng.rand(1..64))
      when 1 then rng.bytes(rng.rand(0..48))
      when 2 then [0, 1, 127, 128, 2**64 - 1, 2**64, 2**256 - 1, 2**256].sample(random: rng)
      else rng.bytes(rng.rand(0..12)).unpack1("H*")
      end
    else
      Array.new(rng.rand(0..7)) { gen_native_tree(rng, depth + 1) }
    end
  end

  # Random tree that may include fallback-only values.
  def gen_any_tree(rng, depth = 0)
    r = rng.rand(12)
    if depth >= 4 || r < 3
      case rng.rand(9)
      when 0..4 then gen_native_tree(rng)
      when 5 then rng.rand(11) - 5
      when 6 then [nil, true, false, 3.14, :sym].sample(random: rng)
      when 7 then { "k#{rng.rand(4)}" => gen_native_tree(rng) }
      else Eth::Rlp::Data.new(rng.bytes(rng.rand(0..8)))
      end
    else
      Array.new(rng.rand(0..5)) { gen_any_tree(rng, depth + 1) }
    end
  end

  describe "encode fuzzing" do
    it "matches the reference on 600 random native trees" do
      600.times do |i|
        tree = gen_native_tree(rng)
        expect(native.encode(tree)).to eq(reference.encode(tree)), "case #{i}: #{tree.inspect[0, 120]}"
      end
    end

    it "matches the reference outcome on 300 random mixed trees" do
      300.times do |i|
        tree = gen_any_tree(rng)
        n = outcome { native.encode(tree) }
        x = outcome { reference.encode(tree) }
        assert_same_outcome(n, x, "case #{i}: #{tree.inspect[0, 120]}")
      end
    end

    it "produces reference-identical output for random huge integers" do
      100.times do |i|
        bits = rng.rand(64..16_384)
        n = rng.rand(2**bits)
        n = 1 if n.zero? # -0 == 0 encodes fine and must not raise
        expect(native.encode(n)).to eq(reference.encode(n)), "case #{i} (#{bits} bits)"
        expect { native.encode(-n) }.to raise_error(TypeError), "case #{i} (#{bits} bits)"
      end
    end
  end

  describe "decode fuzzing" do
    it "matches the reference on 400 random byte strings" do
      400.times do |i|
        length = rng.rand(0..48)
        input = biased_rlp_bytes(rng, length)
        n = outcome { native.decode(input) }
        x = outcome { reference.decode(input) }
        assert_same_outcome(n, x, "case #{i}: #{input.inspect[0, 120]}")
      end
    end

    it "matches the reference on 300 mutated valid encodings" do
      300.times do |i|
        tree = gen_native_tree(rng)
        encoded = reference.encode(tree).dup
        mutated = mutate(rng, encoded)
        n = outcome { native.decode(mutated) }
        x = outcome { reference.decode(mutated) }
        assert_same_outcome(n, x, "case #{i}: #{mutated.inspect[0, 120]}")
      end
    end

    it "matches the reference on 200 random hex-shaped inputs" do
      200.times do |i|
        digits = rng.rand(0..24)
        hex = rng.bytes((digits + 1) / 2).unpack1("H*")[0, digits]
        hex = "0x#{hex}" if rng.rand(3).zero?
        n = outcome { native.decode(hex) }
        x = outcome { reference.decode(hex) }
        assert_same_outcome(n, x, "case #{i}: #{hex.inspect}")
      end
    end

    it "decodes valid encodings of random native trees identically" do
      400.times do |i|
        tree = gen_native_tree(rng)
        encoded = reference.encode(tree)
        expect(native.decode(encoded)).to eq(reference.decode(encoded)), "case #{i}: #{tree.inspect[0, 120]}"
      end
    end
  end

  # Byte strings biased towards RLP prefix bytes, so most cases exercise
  # interesting decoder paths instead of plain single bytes.
  def biased_rlp_bytes(rng, length)
    input = rng.bytes(length)
    return input if length.zero?

    prefixes = [0x00, 0x01, 0x7f, 0x80, 0x81, 0xb7, 0xb8, 0xb9, 0xbf, 0xc0, 0xc1, 0xf7, 0xf8, 0xff]
    input.setbyte(0, prefixes.sample(random: rng))
    3.times do
      pos = rng.rand(length)
      input.setbyte(pos, prefixes.sample(random: rng)) if rng.rand(4).positive?
    end
    input
  end

  def mutate(rng, encoded)
    return encoded if encoded.empty?

    case rng.rand(6)
    when 0 then encoded[0, rng.rand(1..encoded.size)]        # truncate
    when 1 then encoded + rng.bytes(rng.rand(1..4))          # append junk
    when 2 then                                              # flip a bit
      pos = rng.rand(encoded.size)
      copy = encoded.dup
      copy.setbyte(pos, copy.getbyte(pos) ^ (1 << rng.rand(8)))
      copy
    when 3 then                                              # replace a byte
      pos = rng.rand(encoded.size)
      copy = encoded.dup
      copy.setbyte(pos, [0x00, 0x7f, 0x80, 0xff].sample(random: rng))
      copy
    when 4 then encoded.byteslice(1..)                       # drop first byte
    else encoded[0, rng.rand(0..encoded.size)]               # maybe empty
    end
  end
end
