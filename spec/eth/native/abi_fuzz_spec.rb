# frozen_string_literal: true

require "spec_helper"

# Seeded differential fuzzing over random ABI schemas and values, native vs.
# the pinned eth.rb reference. Fixed seed so failures reproduce.
RSpec.describe Eth::Native::Abi, reference: true do
  let(:rng) { Random.new(20261207) }

  BASE_TYPES = %w[
    uint8 uint32 uint64 uint128 uint256 int8 int64 int256 bool address
    bytes1 bytes4 bytes16 bytes32 hash32 string bytes
  ].freeze

  def gen_type(rng, depth = 0)
    r = rng.rand(10)
    if depth >= 3 || r < 6
      BASE_TYPES.sample(random: rng)
    elsif r < 8
      elem = gen_type(rng, depth + 1)
      rng.rand(3).zero? ? "#{elem}[]" : "#{elem}[#{rng.rand(1..4)}]"
    else
      comps = Array.new(rng.rand(1..4)) { gen_type(rng, depth + 1) }
      "(#{comps.join(',')})"
    end
  end

  def gen_value(rng, type_string)
    case type_string
    when /^uint(\d+)/
      bits = Regexp.last_match(1).to_i
      rng.rand(0...(2**bits))
    when /^int(\d+)/
      bits = Regexp.last_match(1).to_i
      rng.rand(-(2**(bits - 1))...(2**(bits - 1)))
    when "bool" then [true, false].sample(random: rng)
    when "address" then "0x" + rng.bytes(20).unpack1("H*")
    when /^bytes(\d+)?$/, /^hash(\d+)?$/
      n = Regexp.last_match(1)&.to_i || rng.rand(1..32)
      rng.bytes(n)
    when "string"
      case rng.rand(3)
      when 0 then rng.bytes(rng.rand(0..40))
      when 1 then "text #{rng.rand(100)}"
      else rng.bytes(rng.rand(0..20)).unpack1("H*")
      end
    when "bytes" then rng.bytes(rng.rand(0..48))
    when /^(.+)\[\]$/
      Array.new(rng.rand(0..5)) { gen_value(rng, Regexp.last_match(1)) }
    when /^(.+)\[(\d+)\]$/
      Array.new(Regexp.last_match(2).to_i) { gen_value(rng, Regexp.last_match(1)) }
    when /^\(.+\)$/
      type = Eth::Abi::Type.parse(type_string)
      type.components.map { |c| gen_value(rng, c.to_s) }
    else
      raise "unhandled fuzz type #{type_string}"
    end
  end

  it "matches the reference on 300 random schemas round-trip" do
    300.times do |i|
      types = Array.new(rng.rand(1..4)) { gen_type(rng) }
      parsed = types.map { |t| Eth::Abi::Type.parse(t) }
      schema = described_class.compile(parsed)
      next unless schema.native?

      args = types.map { |t| gen_value(rng, t) }

      native = (schema.encode(args) rescue $!)
      reference = (Eth::Abi.encode(types, args) rescue $!)
      if native.is_a?(Exception) || reference.is_a?(Exception)
        expect(native.class).to eq(reference.class), "case #{i} (#{types.inspect}) args=#{args.inspect[0, 200]}: class"
        expect(native.message).to eq(reference.message), "case #{i} (#{types.inspect}) args=#{args.inspect[0, 200]}: message"
      else
        expect(native).to eq(reference), "case #{i} (#{types.inspect}): encode"
        n_decoded = (schema.decode(native) rescue $!)
        r_decoded = (Eth::Abi.decode(types, reference) rescue $!)
        if n_decoded.is_a?(Exception) || r_decoded.is_a?(Exception)
          expect(n_decoded.class).to eq(r_decoded.class), "case #{i} (#{types.inspect}): decode class"
          expect(n_decoded.message).to eq(r_decoded.message), "case #{i} (#{types.inspect}): decode message"
        else
          expect(n_decoded).to eq(r_decoded), "case #{i} (#{types.inspect}): decode"
        end
      end
    end
  end

  it "matches the reference decoding 300 corrupted payloads" do
    300.times do |i|
      types = Array.new(rng.rand(1..3)) { gen_type(rng) }
      parsed = types.map { |t| Eth::Abi::Type.parse(t) }
      schema = described_class.compile(parsed)
      next unless schema.native?

      args = types.map { |t| gen_value(rng, t) }
      encoded = (Eth::Abi.encode(types, args) rescue nil)
      next if encoded.nil? || encoded.empty?

      payload = encoded.dup
      case rng.rand(3)
      when 0 then payload = payload[0, rng.rand(0..payload.size)]
      when 1
        pos = rng.rand(payload.size)
        payload.setbyte(pos, payload.getbyte(pos) ^ (1 << rng.rand(8)))
      else
        payload = payload + rng.bytes(rng.rand(1..8))
      end

      native = (schema.decode(payload) rescue $!)
      reference = (Eth::Abi.decode(types, payload) rescue $!)
      label = "case #{i} (#{types.inspect}) payload=#{payload.unpack1("H*")[0, 80]}"
      if native.is_a?(Exception) || reference.is_a?(Exception)
        expect(native.class).to eq(reference.class), "#{label}: class"
        expect(native.message).to eq(reference.message), "#{label}: message"
      else
        expect(native).to eq(reference), "#{label}: decode"
      end
    end
  end
end
