# frozen_string_literal: true

$LOAD_PATH.unshift File.expand_path("../lib", __dir__)

require "eth/native"
require_relative "eth/native/shared_differential"

begin
  require "eth"
  REFERENCE_AVAILABLE = true
rescue LoadError
  # The pinned eth reference implementation is a development-only dependency;
  # specs tagged `reference: true` are skipped when it is not installed.
  REFERENCE_AVAILABLE = false
end

RSpec.configure do |config|
  config.disable_monkey_patching!
  config.order = :random
  Kernel.srand config.seed

  config.filter_run_excluding :reference unless REFERENCE_AVAILABLE
end
