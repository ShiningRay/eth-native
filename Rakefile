# frozen_string_literal: true

require "bundler/gem_tasks"
require "rb_sys/extensiontask"
require "rspec/core/rake_task"

GEMSPEC = Gem::Specification.load("eth-native.gemspec")

# rb_sys resolves the crate with `cargo metadata` run from the working
# directory, but the manifest lives in ext/, so resolve it from there while
# the task is defined.
RUST_EXT_DIR = File.expand_path("ext/eth_native", __dir__)

# rb_sys runs `cargo metadata` from the current directory during #init, but
# expands its source file globs during #define; chdir only around init and
# absolutize the list so both phases resolve the same files from the repo root.
class EthNativeExtensionTask < RbSys::ExtensionTask
  def init(name = nil, gem_spec = nil)
    Dir.chdir(RUST_EXT_DIR) { super }
  end

  def source_files
    super.map { |f| File.expand_path(f) }
  end
end

# Cross-compilation (binary platform gems: x86_64-linux, aarch64-linux,
# x86_64-darwin, arm64-darwin; Windows is intentionally excluded, see PLAN)
# is driven by RUBY_TARGET / RUBY_CC_VERSION inside rb-sys-dock containers:
# rb_sys enables it whenever RUBY_TARGET is set, so no host configuration is
# needed here. The task must match the [package] name in
# ext/eth_native/Cargo.toml, not the lib name.
class EthNativeExtensionTask < RbSys::ExtensionTask
  def init(name = nil, gem_spec = nil)
    Dir.chdir(RUST_EXT_DIR) { super }
  end

  def source_files
    super.map { |f| File.expand_path(f) }
  end
end

EthNativeExtensionTask.new("eth-native", GEMSPEC) do |ext|
  ext.lib_dir = "lib/eth/native"
end

RSpec::Core::RakeTask.new(:spec)
task spec: :compile

task default: %i[compile spec]
