# frozen_string_literal: true

# Loader and self-check contracts (PLAN M5): version mismatch and load
# failure surface as Eth::Native::LoadError before any accelerated method
# can run.
RSpec.describe Eth::Native do
  describe ".ruby_version_supported?" do
    it "accepts the current CRuby 4.0 runtime" do
      expect(described_class.ruby_version_supported?).to be true
    end

    it "states the supported range" do
      expect(described_class::MINIMUM_RUBY_VERSION).to eq("4.0.0")
      expect(described_class::MAXIMUM_RUBY_VERSION).to eq("5.0.0")
    end
  end

  describe ".load_extension!" do
    it "raises LoadError on a native ABI version mismatch" do
      real_version = EthNativeExt.__native_abi_version__
      allow(EthNativeExt).to receive(:__native_abi_version__).and_return(999_999)
      described_class.instance_variable_set(:@available, nil)
      described_class.instance_variable_set(:@native_abi_version, nil)

      expect { described_class.load_extension! }.to raise_error(
        described_class::LoadError,
        /native ABI mismatch: expected #{described_class::NATIVE_ABI_VERSION}, got 999999/,
      )
    ensure
      # restore the real extension state (before rspec-mock teardown)
      described_class.instance_variable_set(:@available, true)
      described_class.instance_variable_set(:@native_abi_version, real_version)
    end

    it "does not re-require the extension once loaded" do
      described_class.instance_variable_set(:@available, nil)
      expect(described_class).not_to receive(:require)
      expect(described_class.load_extension!).to be true
    ensure
      described_class.instance_variable_set(:@available, true)
      described_class.instance_variable_set(:@native_abi_version, EthNativeExt.__native_abi_version__)
    end
  end

  describe ".native_abi_version" do
    it "raises LoadError before the extension is loaded" do
      described_class.instance_variable_set(:@available, nil)
      described_class.instance_variable_set(:@native_abi_version, nil)
      expect { described_class.native_abi_version }.to raise_error(
        described_class::LoadError, /extension is not loaded/
      )
    ensure
      described_class.instance_variable_set(:@available, true)
      described_class.instance_variable_set(:@native_abi_version, EthNativeExt.__native_abi_version__)
    end
  end
end
