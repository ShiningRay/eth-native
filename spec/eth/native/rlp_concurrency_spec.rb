# frozen_string_literal: true

require "spec_helper"

# Concurrent native calls, fallbacks and error paths must be safe and
# deterministic; every thread asserts identical results.
RSpec.describe Eth::Native::Rlp do
  let(:native) { described_class }

  it "handles concurrent encode/decode/fallback/error traffic" do
    samples = [
      [1, "two", [3, ""]],
      [0] * 64,
      (1..32).to_a,
      "Lorem ipsum dolor sit amet",
      2**256 + 17,
    ]
    expected_encodings = samples.map { |s| [s, native.encode(s)] }.to_h
    expected_decodings = samples.map { |s| [s, native.decode(expected_encodings[s])] }.to_h

    fallback_input = { "a" => 1, "b" => [2, 3] }
    fallback_expected = Eth::Rlp.encode(fallback_input) if defined?(Eth::Rlp)
    # Without gem 'eth', the loader keeps its own mirrored error classes.
    decoding_error_class = defined?(Eth::Rlp) ? Eth::Rlp::DecodingError : described_class::DecodingError
    error_input = "\x81\x00".b

    errors = Queue.new
    threads = Array.new(8) do |t|
      Thread.new do
        200.times do |i|
          sample = samples[(i + t) % samples.size]
          encoded = native.encode(sample)
          errors << "encode mismatch in thread #{t}" unless encoded == expected_encodings[sample]

          decoded = native.decode(encoded)
          errors << "decode mismatch in thread #{t}" unless decoded == expected_decodings[sample]

          if defined?(Eth::Rlp)
            errors << "fallback mismatch in thread #{t}" unless native.encode(fallback_input) == fallback_expected
          end

          errors << "error path mismatch in thread #{t}" unless outcome { native.decode(error_input) }.is_a?(decoding_error_class)
        end
      rescue StandardError => e
        errors << "unexpected #{e.class}: #{e.message} in thread #{t}"
      end
    end
    threads.each(&:join)

    collected = []
    collected << errors.pop until errors.empty?
    expect(collected).to be_empty, collected.first.to_s
  end
end
