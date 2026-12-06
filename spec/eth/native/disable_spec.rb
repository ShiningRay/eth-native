# frozen_string_literal: true

require "spec_helper"

# ETH_NATIVE=0 disables the explicit native API; ETH_NATIVE=1 never bypasses
# the load-time self-check (verified in the loader specs).
RSpec.describe "ETH_NATIVE=0" do
  around do |example|
    original = ENV["ETH_NATIVE"]
    ENV["ETH_NATIVE"] = "0"
    example.run
    ENV["ETH_NATIVE"] = original
  end

  it "reports the adapter as disabled" do
    expect(Eth::Native).to be_disabled
    expect(Eth::Native.disabled?).to be(true)
  end

  it "makes Rlp methods raise DisabledError" do
    expect { Eth::Native::Rlp.encode(1) }.to raise_error(
      Eth::Native::Rlp::DisabledError, /disabled/
    )
    expect { Eth::Native::Rlp.decode("\x80".b) }.to raise_error(Eth::Native::Rlp::DisabledError)
  end

  it "leaves the loaded extension itself untouched" do
    expect(Eth::Native.available?).to be(true)
    expect(Eth::Native.native_abi_version).to eq(Eth::Native::NATIVE_ABI_VERSION)
  end
end

RSpec.describe "ETH_NATIVE=1" do
  around do |example|
    original = ENV["ETH_NATIVE"]
    ENV["ETH_NATIVE"] = "1"
    example.run
    ENV["ETH_NATIVE"] = original
  end

  it "keeps the adapter enabled without bypassing self-checks" do
    expect(Eth::Native).not_to be_disabled
    expect(Eth::Native.available?).to be(true)
    expect { Eth::Native::Rlp.encode([1, "x"]) }.not_to raise_error
  end
end
