# frozen_string_literal: true

require_relative "native/version"
require_relative "native/rlp"
require_relative "native/abi"

module Eth
  # Optional Rust native acceleration for eth.rb.
  #
  # Currently accelerates whole-payload RLP encode/decode; ABI acceleration
  # is not implemented yet.
  module Native
    # Native ABI version implemented by the compiled extension.
    NATIVE_ABI_VERSION = 1

    # Minimum and maximum CRuby versions supported by this gem.
    MINIMUM_RUBY_VERSION = "4.0.0"
    MAXIMUM_RUBY_VERSION = "5.0.0"

    # Raised when the compiled extension cannot be loaded or fails self-check.
    class LoadError < StandardError; end

    class << self
      # Checks whether the current Ruby engine and version are supported.
      #
      # @return [Boolean] true when the runtime satisfies the gem requirements.
      def ruby_version_supported?
        return false unless RUBY_ENGINE == "ruby"

        Gem::Requirement.new(">= #{MINIMUM_RUBY_VERSION}", "< #{MAXIMUM_RUBY_VERSION}").satisfied_by?(Gem::Version.new(RUBY_VERSION))
      end

      # Reports whether the native extension is loaded in this process.
      #
      # @return [Boolean] true when the compiled extension passed self-check.
      def available?
        !!@available
      end

      # Reports whether native acceleration is disabled by ETH_NATIVE=0.
      # ETH_NATIVE=1 only expresses intent and never bypasses self-checks.
      #
      # @return [Boolean] true when the adapter is explicitly disabled.
      def disabled?
        ENV["ETH_NATIVE"] == "0"
      end

      # Returns the native ABI version reported by the compiled extension.
      #
      # @return [Integer] the native ABI version.
      # @raise [LoadError] when the native extension is not loaded.
      def native_abi_version
        raise LoadError, "eth-native extension is not loaded" unless available?

        @native_abi_version
      end

      # Loads and verifies the compiled extension exactly once.
      #
      # @return [Boolean] true when the extension passed self-check.
      # @raise [LoadError] when the runtime or native ABI is unsupported.
      def load_extension!
        return @available if defined?(@available) && !@available.nil?

        unless ruby_version_supported?
          raise LoadError, "eth-native requires CRuby >= #{MINIMUM_RUBY_VERSION}, < #{MAXIMUM_RUBY_VERSION}; got #{RUBY_ENGINE} #{RUBY_VERSION}"
        end

        # Source gems compile the extension into the gem extension dir, while
        # binary platform gems ship it under a versioned lib subdirectory that
        # only the adjusted require_paths resolve.
        begin
          require_relative "native/eth_native"
        rescue LoadError
          require "eth/native/eth_native"
        end

        @native_abi_version = ::EthNativeExt.__native_abi_version__
        unless @native_abi_version == NATIVE_ABI_VERSION
          raise LoadError, "eth-native native ABI mismatch: expected #{NATIVE_ABI_VERSION}, got #{@native_abi_version}"
        end

        @available = true
      end
    end
  end
end

Eth::Native.load_extension!
