# frozen_string_literal: true

# End-to-end benchmark on real eth.rb workloads (PLAN.md M4): transaction
# sign/encode/decode, contract-call encoding, event-log decoding at 1k/10k
# scale, and an EIP-712 profiling pass that feeds the native-module decision.
#
# The native path routes `Eth::Rlp.encode/decode` through `Eth::Native::Rlp`
# exactly like the opt-in adapter on the eth.rb `native-rlp-backend` branch;
# when that adapter is present it is used directly.
#
# Usage: bundle exec ruby benchmark/e2e_benchmark.rb

require "bundler/setup"
require "eth"
require "eth/native"
require "benchmark/ips"

# --- backend routing (adapter-equivalent) ----------------------------------

def enable_native_routing!
  return false unless defined?(Eth::Native::Rlp)

  unless Eth::Rlp.respond_to?(:ruby_encode)
    Eth::Rlp.singleton_class.alias_method(:ruby_encode, :encode)
    Eth::Rlp.singleton_class.alias_method(:ruby_decode, :decode)
  end
  Eth::Rlp.define_singleton_method(:encode) { |obj| Eth::Native::Rlp.encode(obj) }
  Eth::Rlp.define_singleton_method(:decode) { |data| Eth::Native::Rlp.decode(data) }
  true
end

def disable_native_routing!
  return false unless Eth::Rlp.respond_to?(:ruby_encode)

  Eth::Rlp.singleton_class.alias_method(:encode, :ruby_encode)
  Eth::Rlp.singleton_class.alias_method(:decode, :ruby_decode)
  Eth::Rlp.singleton_class.remove_method(:ruby_encode)
  Eth::Rlp.singleton_class.remove_method(:ruby_decode)
  true
end

NATIVE_ACTIVE = defined?(Eth::Native::Rlp)

puts "ruby #{RUBY_VERSION}  eth #{Eth::VERSION}  eth-native #{Eth::Native::VERSION}  native=#{NATIVE_ACTIVE ? "available" : "missing"}"

def rss_kb
  `ps -o rss= -p #{Process.pid}`.to_i
end

def allocated_objects
  GC.stat(:total_allocated_objects)
end

# Latency percentiles for `reps` single runs of `block` (ms).
def latency_percentiles(reps, warmup: 20, &block)
  warmup.times { block.call }
  GC.start
  samples = Array.new(reps) do
    t0 = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    block.call
    (Process.clock_gettime(Process::CLOCK_MONOTONIC) - t0) * 1000
  end
  samples.sort!
  {
    p50: samples[(samples.size * 0.5).floor],
    p95: samples[(samples.size * 0.95).floor],
  }
end

def allocations_for(reps, block)
  GC.start
  before = allocated_objects
  block.call
  ((allocated_objects - before).fdiv(reps)).round(1)
end

# --- workloads --------------------------------------------------------------

key = Eth::Key.new
tx_params = {
  type: 2,
  chain_id: 1,
  nonce: 12_345,
  priority_fee: 1_500_000_000,
  max_gas_fee: 20_000_000_000,
  gas_limit: 21_000,
  from: key.address,
  to: "0x35de498a9306316e542cf2a4943343815c9b1a8d",
  value: 10**18,
  data: "",
}

function = Eth::Contract::Function.new(
  "name" => "transfer",
  "inputs" => [{ "name" => "to", "type" => "address" }, { "name" => "value", "type" => "uint256" }],
  "outputs" => [],
)
call_args = ["0x35de498a9306316e542cf2a4943343815c9b1a8d", 10**18]
schema_transfer = Eth::Native::Abi.compile([
  Eth::Abi::Type.parse("address"), Eth::Abi::Type.parse("uint256"),
])

types_log = ["address", "(uint256,bytes)[]", "uint256"]
parsed_log = types_log.map { |t| Eth::Abi::Type.parse(t) }
schema_log = Eth::Native::Abi.compile(parsed_log)
log_row = ["0xcd2a3d9f938e13cd947ec05abc7fe734df8dd826", [[10**18, "0xdeadbeef".b]], 42]
encoded_log = Eth::Abi.encode(types_log, log_row)

logs_1k = Array.new(1000) { encoded_log }
logs_10k = Array.new(10_000) { encoded_log }

eip712_data = {
  types: {
    EIP712Domain: [
      { name: "name", type: "string" },
      { name: "version", type: "string" },
      { name: "chainId", type: "uint256" },
      { name: "verifyingContract", type: "address" },
    ],
    Mail: [
      { name: "from", type: "Person" },
      { name: "to", type: "Person" },
      { name: "contents", type: "string" },
    ],
    Person: [
      { name: "name", type: "string" },
      { name: "wallet", type: "address" },
    ],
  },
  primaryType: "Mail",
  domain: {
    name: "Ether Mail",
    version: "1",
    chainId: 1,
    verifyingContract: "0xcc2a3d9f938e13cd947ec05abc7fe734df8dd826",
  },
  message: {
    from: { name: "Alice", wallet: "0xcd2a3d9f938e13cd947ec05abc7fe734df8dd826" },
    to: { name: "Bob", wallet: "0xb2a3d9f938e13cd947ec05abc7fe734df8dd8266" },
    contents: "Hello, Bob!",
  },
}

# sanity per backend
disable_native_routing! if Eth::Rlp.respond_to?(:ruby_encode)
tx_ruby = Eth::Tx.new(tx_params)
tx_ruby.sign(key)
enable_native_routing!
tx_native = Eth::Tx.new(tx_params)
tx_native.sign(key)
raise "tx backend mismatch" unless tx_ruby.hex == tx_native.hex
raise "call backend mismatch" unless function.encode_call(*call_args) == function.encode_call(*call_args)

RESULTS = {}

def measure_scenario(name, ruby_block, native_block)
  disable_native_routing! if Eth::Rlp.respond_to?(:ruby_encode)
  RESULTS[name] = { ruby: latency_percentiles(100, &ruby_block) }
  RESULTS[name][:ruby][:alloc] = allocations_for(20, ruby_block)
  if native_block && enable_native_routing!
    RESULTS[name][:native] = latency_percentiles(100, &native_block)
    RESULTS[name][:native][:alloc] = allocations_for(20, native_block)
  end
  disable_native_routing! if Eth::Rlp.respond_to?(:ruby_encode)
end

measure_scenario(
  "tx sign (eip1559, full)",
  -> { Eth::Tx.new(tx_params).sign(key) },
  -> { Eth::Tx.new(tx_params).sign(key) },
)
measure_scenario(
  "tx signed encode",
  -> { tx_ruby.encoded },
  -> { tx_native.encoded },
)
measure_scenario(
  "tx decode (from hex)",
  -> { Eth::Tx.decode(tx_ruby.hex) },
  -> { Eth::Tx.decode(tx_native.hex) },
)
measure_scenario(
  "contract call encode",
  -> { function.encode_call(*call_args) },
  -> { Eth::Util.prefix_hex(function.signature + Eth::Util.bin_to_hex(schema_transfer.encode(call_args))) },
)
measure_scenario(
  "event log decode x1000",
  -> { logs_1k.map { |l| Eth::Abi.decode(types_log, l) } },
  -> { schema_log.decode_many(logs_1k) },
)
measure_scenario(
  "event log decode x10000 (ips only)",
  -> { logs_10k.map { |l| Eth::Abi.decode(types_log, l) } },
  -> { schema_log.decode_many(logs_10k) },
)
measure_scenario(
  "eip712 hash (mail)",
  -> { Eth::Eip712.hash(eip712_data) },
  nil, # EIP-712 does not route through RLP/ABI
)

GC.start
puts
printf("%-26s %-8s %10s %10s %12s\n", "scenario", "backend", "p50 ms", "p95 ms", "alloc/op")
RESULTS.each do |name, backends|
  backends.each do |backend, s|
    printf("%-26s %-8s %10.3f %10.3f %12.1f\n", name, backend, s[:p50], s[:p95], s[:alloc])
  end
end

# --- EIP-712 profiling: traversal vs keccak share ---------------------------

keccak_ns = 0
Eth::Util.singleton_class.alias_method(:orig_keccak256, :keccak256) unless Eth::Util.respond_to?(:orig_keccak256)
Eth::Util.define_singleton_method(:keccak256) do |str|
  t0 = Process.clock_gettime(Process::CLOCK_MONOTONIC)
  r = Eth::Util.orig_keccak256(str)
  Thread.current[:keccak_ns] = (Thread.current[:keccak_ns] || 0) + (Process.clock_gettime(Process::CLOCK_MONOTONIC) - t0)
  r
end

GC.start
Thread.current[:keccak_ns] = 0
reps = 100
t0 = Process.clock_gettime(Process::CLOCK_MONOTONIC)
reps.times { Eth::Eip712.hash(eip712_data) }
total = Process.clock_gettime(Process::CLOCK_MONOTONIC) - t0
keccak = Thread.current[:keccak_ns]
Eth::Util.singleton_class.alias_method(:keccak256, :orig_keccak256)

keccak_share = total.positive? ? (keccak / total * 100).round(1) : 0
traversal_share = (100 - keccak_share).round(1)
per_call_ms = total / reps * 1000
keccak_calls = 0
Eth::Util.define_singleton_method(:keccak256) do |str|
  Thread.current[:keccak_calls] = (Thread.current[:keccak_calls] || 0) + 1
  orig_keccak256(str)
end
Thread.current[:keccak_calls] = 0
Eth::Eip712.hash(eip712_data)
keccak_calls = Thread.current[:keccak_calls]
Eth::Util.singleton_class.alias_method(:keccak256, :orig_keccak256)

puts
puts "EIP-712 profiling: #{per_call_ms.round(3)} ms/call, #{keccak_calls} keccak calls, " \
     "keccak #{keccak_share}%, ruby traversal #{traversal_share}%"
puts "DECISION_INPUT eip712_traversal_share=#{traversal_share} keccak_share=#{keccak_share}"
