# frozen_string_literal: true

require "spec_helper"

RSpec.describe Eth::Native do
  describe ".ruby_version_supported?" do
    it "accepts the current CRuby 4.0 runtime" do
      expect(described_class.ruby_version_supported?).to be true
    end
  end

  describe ".available?" do
    it "loads the compiled extension" do
      expect(described_class.available?).to be true
    end
  end

  describe ".native_abi_version" do
    it "matches the ABI version expected by the Ruby loader" do
      expect(described_class.native_abi_version).to eq(described_class::NATIVE_ABI_VERSION)
    end
  end

  describe ".VERSION" do
    it "matches the gemspec version as a non-prerelease Gem::Version" do
      gemspec = Gem::Specification.load(File.expand_path("../../eth-native.gemspec", __dir__))
      expect(described_class::VERSION).to eq(gemspec.version.to_s)
      expect(Gem::Version.new(described_class::VERSION).prerelease?).to be false
    end
  end
end
