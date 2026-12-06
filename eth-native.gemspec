# frozen_string_literal: true

lib = File.expand_path("lib", __dir__)
$LOAD_PATH.unshift lib unless $LOAD_PATH.include? lib

require "eth/native/version"

Gem::Specification.new do |spec|
  spec.name = "eth-native"
  spec.version = Eth::Native::VERSION
  spec.authors = ["ShiningRay"]
  spec.email = ["tsowly@hotmail.com"]

  spec.summary = "Optional Rust native acceleration for eth.rb."
  spec.description = "Optional Rust native extension that accelerates whole-payload RLP and ABI encoding and decoding for eth.rb on CRuby 4.0."
  spec.homepage = "https://github.com/ShiningRay/eth-native"
  spec.license = "Apache-2.0"
  spec.required_ruby_version = ">= 4.0", "< 5.0"

  spec.metadata = {
    "bug_tracker_uri" => "https://github.com/ShiningRay/eth-native/issues",
    "documentation_uri" => "https://github.com/ShiningRay/eth-native/tree/main/docs",
    "source_code_uri" => "https://github.com/ShiningRay/eth-native",
  }.freeze

  spec.files = Dir[
    "LICENSE",
    "README.md",
    "docs/**/*.md",
    "ext/eth_native/{Cargo.lock,Cargo.toml,README.md,extconf.rb,src/**/*.rs}",
    "lib/**/*.rb",
  ].reject { |path| File.directory?(path) }
  spec.require_paths = ["lib"]
  spec.extensions = ["ext/eth_native/extconf.rb"]

  spec.add_dependency "rb_sys", "~> 0.9.130"

  spec.add_development_dependency "rake", "~> 13.2"
  spec.add_development_dependency "rake-compiler", "~> 1.2"
  spec.add_development_dependency "rspec", "~> 3.13"
end
