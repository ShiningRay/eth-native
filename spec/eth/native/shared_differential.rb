# frozen_string_literal: true

# Shared helpers for the RLP differential specs.
module RlpSpecHelpers
  FIXTURE_PATH = File.expand_path("../../fixtures/ethereum/tests/RLPTests/rlptest.json", __dir__)

  # Parses a fixture entry exactly like eth.rb's spec suite: strings that
  # contain a `#` marker are big integers.
  def fixture_input(test)
    object = test["in"]
    object = object.delete("#").to_i if object.is_a?(String) && object.include?("#")
    object
  end

  # Compares two outcomes (values or exceptions). Exceptions are compared by
  # class and message, never identity, since backtraces necessarily differ.
  def assert_same_outcome(native, reference, label)
    if native.is_a?(Exception) || reference.is_a?(Exception)
      expect(native.class).to eq(reference.class), "#{label}: class #{native.class} != #{reference.class}"
      expect(native.message).to eq(reference.message), "#{label}: message mismatch"
    else
      expect(native).to eq(reference), "#{label}: value mismatch"
    end
  end

  def outcome
    yield
  rescue StandardError => e
    e
  end
end

RSpec.configure do |config|
  config.include RlpSpecHelpers
end
