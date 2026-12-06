# frozen_string_literal: true

# Paired RLP benchmark: the pinned eth.rb reference vs. eth-native, run in
# the same process with interleaved sampling. Reports iterations/s with
# benchmark-ips plus allocation deltas and RSS. Per PLAN.md, results are
# machine-local evidence, never published cross-machine multiples.
#
# Usage: bundle exec ruby benchmark/rlp_benchmark.rb [seconds]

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

# --- scenarios -------------------------------------------------------------

# A realistic 12-field EIP-1559-style transaction payload.
tx_fields = [
  5,                    # chain id
  12_345,               # nonce
  1_500_000_000,        # max priority fee
  20_000_000_000,       # max fee
  21_000,               # gas limit
  "\x35\xde\x49\x8a\x93\x06\x31\x6e\x54\x2c\xf2\xa4\x94\x33\x43\x81\x5c\x9b\x1a\x8d".b, # to
  1_000_000_000_000_000_000, # value
  "",                   # data
  [],                   # access list
  27,                   # y parity
  (1..32).to_a.map { |i| i }.pack("C*").b, # r
  (32.downto(1).to_a.map { |i| i }).pack("C*").b, # s
]

integers_1k = Array.new(1000) { |i| i * 7919 % (2**256) }
nested_1k = Array.new(1000) { |i| [i, [i * 2, "item #{i}"], [[i * 3]]] }
bytes_1k = [Random.new.bytes(1024)]
bytes_64k = [Random.new.bytes(65_536)]
batch_100_tx = Array.new(100) { tx_fields }

tx_enc = Eth::Rlp.encode(tx_fields)
integers_1k_enc = Eth::Rlp.encode(integers_1k)
nested_1k_enc = Eth::Rlp.encode(nested_1k)
bytes_64k_enc = Eth::Rlp.encode(bytes_64k)
batch_100_tx_enc = Eth::Rlp.encode(batch_100_tx)

SCENARIOS = {
  "encode tx (12 fields)" => {
    reference: -> { Eth::Rlp.encode(tx_fields) },
    native: -> { Eth::Native::Rlp.encode(tx_fields) },
  },
  "encode 1k integers" => {
    reference: -> { Eth::Rlp.encode(integers_1k) },
    native: -> { Eth::Native::Rlp.encode(integers_1k) },
  },
  "encode 1k nested" => {
    reference: -> { Eth::Rlp.encode(nested_1k) },
    native: -> { Eth::Native::Rlp.encode(nested_1k) },
  },
  "encode 1KiB bytes" => {
    reference: -> { Eth::Rlp.encode(bytes_1k) },
    native: -> { Eth::Native::Rlp.encode(bytes_1k) },
  },
  "encode 64KiB bytes" => {
    reference: -> { Eth::Rlp.encode(bytes_64k) },
    native: -> { Eth::Native::Rlp.encode(bytes_64k) },
  },
  "encode batch 100 tx" => {
    reference: -> { Eth::Rlp.encode(batch_100_tx) },
    native: -> { Eth::Native::Rlp.encode(batch_100_tx) },
  },
  "decode tx (12 fields)" => {
    reference: -> { Eth::Rlp.decode(tx_enc) },
    native: -> { Eth::Native::Rlp.decode(tx_enc) },
  },
  "decode 1k integers" => {
    reference: -> { Eth::Rlp.decode(integers_1k_enc) },
    native: -> { Eth::Native::Rlp.decode(integers_1k_enc) },
  },
  "decode 1k nested" => {
    reference: -> { Eth::Rlp.decode(nested_1k_enc) },
    native: -> { Eth::Native::Rlp.decode(nested_1k_enc) },
  },
  "decode 64KiB bytes" => {
    reference: -> { Eth::Rlp.decode(bytes_64k_enc) },
    native: -> { Eth::Native::Rlp.decode(bytes_64k_enc) },
  },
  "decode batch 100 tx" => {
    reference: -> { Eth::Rlp.decode(batch_100_tx_enc) },
    native: -> { Eth::Native::Rlp.decode(batch_100_tx_enc) },
  },
}.freeze

# sanity: both backends must agree before anything is timed
SCENARIOS.each do |name, pair|
  a = pair[:reference].call
  b = pair[:native].call
  raise "backend mismatch in #{name}" unless a == b
end

results = {}
SCENARIOS.each do |name, pair|
  GC.start

  ips = Benchmark.ips do |m|
    m.time = SECONDS
    m.warmup = 1
    m.report("reference", &pair[:reference])
    m.report("native", &pair[:native])
  end

  # paired allocation/RSS measurement, interleaved per backend
  stats = {}
  %i[reference native].each do |backend|
    block = pair[backend]
    GC.start
    before_alloc = allocated_objects
    before_rss = rss_kb
    50.times { block.call }
    entry = ips.entries.find { |e| e.label == backend.to_s }
    stats[backend] = {
      ips: entry.stats.central_tendency.to_f,
      stddev_pct: entry.stats.error.to_f,
      alloc_per_op: (allocated_objects - before_alloc).fdiv(50),
      rss_delta_kb: rss_kb - before_rss,
    }
  end
  results[name] = stats
end

puts
printf("%-24s %-10s %14s %8s %12s %11s\n", "scenario", "backend", "ips", "±sd%", "alloc/op", "ΔRSS kB")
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
    printf("%-24s %-10s %14.1f %7.1f%% %12.1f %11d%s\n",
      name, backend, s[:ips], s[:stddev_pct], s[:alloc_per_op], s[:rss_delta_kb], note)
  end
end
