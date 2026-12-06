# frozen_string_literal: true

# Paired ABI benchmark: the pinned eth.rb reference vs. eth-native compiled
# schemas. Same method as benchmark/rlp_benchmark.rb — same process,
# interleaved sampling, allocation deltas and RSS. Machine-local evidence
# only (see PLAN.md 性能验证).
#
# Usage: bundle exec ruby benchmark/abi_benchmark.rb [seconds]

require "bundler/setup"
require "eth"
require "eth/native"
require "benchmark/ips"

SECONDS = (ARGV[0] || 3).to_f

puts "ruby #{RUBY_VERSION}  eth #{Eth::VERSION}  eth-native #{Eth::Native::VERSION}  native=#{Eth::Native.available?}"

def rss_kb
  `ps -o rss= -p #{Process.pid}`.to_i
end

def allocated_objects
  GC.stat(:total_allocated_objects)
end

types_uint_1k = ["uint256[]"]
args_uint_1k = [Array.new(1000) { |i| i * 7919 % (2**256) }]

types_string_1k = ["string[]"]
args_string_1k = [Array.new(1000) { |i| "payload item #{i} with some text" }]

types_event = ["(address,uint256,(bool,string))[]"]
args_event = [
  Array.new(1000) do |i|
    ["0x" + format("%040x", i), i * 10**18, [i.even?, "log #{i}"]]
  end,
]

types_bytes_64k = ["bytes"]
args_bytes_64k = [Random.new.bytes(65_536)]

types_batch = ["(uint256,bytes32,address,bool)"]
rows_batch_1k = Array.new(1000) do |i|
  [i, "0x" + format("%064x", i), "0x" + format("%040x", i * 7 % (2**160)), i.even?]
end
# 1000 independent log rows: each row is one payload (decode_many target)
args_batch_1k = rows_batch_1k.map { |row| [row] }

enc = ->(t, a) { Eth::Abi.encode(t, a) }
schemas = {
  "uint256[]" => Eth::Native::Abi.compile(types_uint_1k.map { |t| Eth::Abi::Type.parse(t) }),
  "string[]" => Eth::Native::Abi.compile(types_string_1k.map { |t| Eth::Abi::Type.parse(t) }),
  "event[]" => Eth::Native::Abi.compile(types_event.map { |t| Eth::Abi::Type.parse(t) }),
  "bytes" => Eth::Native::Abi.compile(types_bytes_64k.map { |t| Eth::Abi::Type.parse(t) }),
  "batch" => Eth::Native::Abi.compile(types_batch.map { |t| Eth::Abi::Type.parse(t) }),
}

SCENARIOS = {
  "encode uint256[1000]" => {
    reference: -> { Eth::Abi.encode(types_uint_1k, args_uint_1k) },
    native: -> { schemas["uint256[]"].encode(args_uint_1k) },
  },
  "encode string[1000]" => {
    reference: -> { Eth::Abi.encode(types_string_1k, args_string_1k) },
    native: -> { schemas["string[]"].encode(args_string_1k) },
  },
  "encode event-tuple[1000]" => {
    reference: -> { Eth::Abi.encode(types_event, args_event) },
    native: -> { schemas["event[]"].encode(args_event) },
  },
  "encode 64KiB bytes" => {
    reference: -> { Eth::Abi.encode(types_bytes_64k, args_bytes_64k) },
    native: -> { schemas["bytes"].encode(args_bytes_64k) },
  },
  "encode batch 1000 rows" => {
    reference: -> { rows_batch_1k.map { |row| Eth::Abi.encode(types_batch, [row]) } },
    native: -> { rows_batch_1k.map { |row| schemas["batch"].encode([row]) } },
  },
}.freeze

enc_uint_1k = Eth::Abi.encode(types_uint_1k, args_uint_1k)
enc_string_1k = Eth::Abi.encode(types_string_1k, args_string_1k)
enc_event = Eth::Abi.encode(types_event, args_event)
enc_bytes_64k = Eth::Abi.encode(types_bytes_64k, args_bytes_64k)
enc_batch = rows_batch_1k.map { |row| Eth::Abi.encode(types_batch, [row]) }

DECODE_SCENARIOS = {
  "decode uint256[1000]" => {
    reference: -> { Eth::Abi.decode(types_uint_1k, enc_uint_1k) },
    native: -> { schemas["uint256[]"].decode(enc_uint_1k) },
  },
  "decode string[1000]" => {
    reference: -> { Eth::Abi.decode(types_string_1k, enc_string_1k) },
    native: -> { schemas["string[]"].decode(enc_string_1k) },
  },
  "decode event-tuple[1000]" => {
    reference: -> { Eth::Abi.decode(types_event, enc_event) },
    native: -> { schemas["event[]"].decode(enc_event) },
  },
  "decode 64KiB bytes" => {
    reference: -> { Eth::Abi.decode(types_bytes_64k, enc_bytes_64k) },
    native: -> { schemas["bytes"].decode(enc_bytes_64k) },
  },
  "decode_many 1000 rows" => {
    reference: -> { enc_batch.map { |p| Eth::Abi.decode(types_batch, p) } },
    native: -> { schemas["batch"].decode_many(enc_batch) },
  },
}.freeze

# sanity: both backends must agree before anything is timed
(SCENARIOS.to_h.merge(DECODE_SCENARIOS)).each do |name, pair|
  a = pair[:reference].call
  b = pair[:native].call
  raise "backend mismatch in #{name}" unless a == b
end

results = {}
(SCENARIOS.to_h.merge(DECODE_SCENARIOS)).each do |name, pair|
  GC.start

  ips = Benchmark.ips do |m|
    m.time = SECONDS
    m.warmup = 1
    m.report("reference", &pair[:reference])
    m.report("native", &pair[:native])
  end

  stats = {}
  %i[reference native].each do |backend|
    block = pair[backend]
    GC.start
    before_alloc = allocated_objects
    before_rss = rss_kb
    20.times { block.call }
    entry = ips.entries.find { |e| e.label == backend.to_s }
    stats[backend] = {
      ips: entry.stats.central_tendency.to_f,
      stddev_pct: entry.stats.error / entry.stats.central_tendency * 100,
      alloc_per_op: (allocated_objects - before_alloc).fdiv(20),
      rss_delta_kb: rss_kb - before_rss,
    }
  end
  results[name] = stats
end

puts
printf("%-26s %-10s %14s %8s %14s %11s\n", "scenario", "backend", "ips", "±sd%", "alloc/op", "ΔRSS kB")
results.each do |name, stats|
  ref = stats[:reference][:ips]
  stats.each do |backend, s|
    note =
      if backend == :native && ref.positive?
        if s[:ips] >= ref
          format(" (%.1fx faster)", s[:ips] / ref)
        else
          format(" (%.1fx slower)", ref / s[:ips])
        end
      else
        ""
      end
    printf("%-26s %-10s %14.1f %7.1f%% %14.1f %11d%s\n",
      name, backend, s[:ips], s[:stddev_pct], s[:alloc_per_op], s[:rss_delta_kb], note)
  end
end
