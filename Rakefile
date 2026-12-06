# frozen_string_literal: true

require "bundler/gem_tasks"
require "rake/extensiontask"
require "rspec/core/rake_task"

GEMSPEC = Gem::Specification.load("eth-native.gemspec")

Rake::ExtensionTask.new("eth_native", GEMSPEC) do |ext|
  ext.lib_dir = "lib/eth/native"
  ext.ext_dir = "ext/eth_native"
  ext.source_pattern = "*.{rs,toml,lock}"
  ext.cross_compile = false
end

RSpec::Core::RakeTask.new(:spec)
task spec: :compile

task default: %i[compile spec]
