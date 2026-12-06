# eth-native

`eth-native` 是 [eth.rb](https://github.com/q9f/eth.rb) 的可选 Rust 原生扩展，目标是以整包/批量方式加速 RLP 与 ABI 编解码。

> **项目状态：M0–M5 已完成，v0.1.0 已发布 [rubygems.org](https://rubygems.org/gems/eth-native)（2026-12-06，OIDC Trusted Publishing）。** RLP 与 ABI（含 packed 编码与 fixed-point 的 Integer 值）均与 eth.rb 0.5.18 参考实现逐字节、逐错误差分一致（官方向量 + 数千随机差分用例）。Float/BigDecimal 的 fixed-point 值、标准编码器的 fixed/real 家族显式回退 Ruby；EIP-712 经 profiling 决策不 native 化。

## 约束

- CRuby `>= 4.0, < 5.0`；不支持 Ruby 3.x、JRuby、TruffleRuby。
- Rust + [Magnus](https://github.com/matsadler/magnus)，由 `rb_sys` + `rake-compiler` 构建。
- Apache-2.0 许可。
- `eth` 不硬依赖本 gem；未安装时 eth.rb 继续使用纯 Ruby。
- 不接管私钥、签名、Keccak、secp256k1、scrypt、BLS 或 RPC。

## 当前实现

- `Eth::Native.native_abi_version` 由 Rust 扩展提供。
- `Eth::Native.available?` 报告当前进程是否成功加载原生扩展。
- `Eth::Native.ruby_version_supported?` 检查 CRuby 4.0 运行时要求。
- `Eth::Native.disabled?` 报告 `ETH_NATIVE=0` 是否禁用适配器。
- `Eth::Native::Rlp.encode/decode`：整棵树一次边界跨越的 RLP 编解码，
  与参考实现逐字节、错误类别与稳定消息一致。
- `Eth::Native::Abi.compile(parsed_types)` → Schema（`encode`/`decode`/`decode_many`/
  `native?`）：编译一次复用，覆盖 uint/int/address/bool/bytes(N)/hash(N)/string/
  数组/嵌套 tuple；fixed、real 家族编译为 RubySchema 显式回退。

```ruby
require "eth/native"

Eth::Native.available?           # => true
Eth::Native.native_abi_version   # => 1

Eth::Native::Rlp.encode([1, "two", [3]])   # => ASCII-8BIT RLP bytes
Eth::Native::Rlp.decode("\xc3\x01\x83two") # => ["\x01", "two", []]

schema = Eth::Native::Abi.compile([Eth::Abi::Type.parse("uint256"), Eth::Abi::Type.parse("string")])
schema.encode([12345, "hello"])            # => ABI-encoded payload
schema.decode(payload)                     # => [12345, "hello"]
schema.decode_many(payloads)               # => 批量解码
```

语义要点：

- 只原生处理 `Integer`（非负）、精确 `String`、精确 `Array` 组成的树；
  `Rlp::Data`、自定义 sedes、Hash 等其他 Enumerable、负数在加载了
  eth.rb 时自动回退参考实现（抛出与参考一致的异常），未安装 eth.rb 时
  抛 `Eth::Native::Rlp::UnsupportedInput`。
- 解码保留参考的 hex/binary 输入启发式、canonical 检查、截断/越界/多余
  尾字节行为与输出编码（ASCII-8BIT）。
- 原生内部错误不静默回退；只有明确标记为 unsupported 的输入才走 Ruby。
- `ETH_NATIVE=0` 显式禁用 `Eth::Native::Rlp`（抛 `DisabledError`）；
  `ETH_NATIVE=1` 只表达意愿，不能绕过加载自检。
- 深度上限 256 层，超限回退 Ruby。基准与已知代价见
  [docs/benchmarks/rlp.md](docs/benchmarks/rlp.md) 与
  [docs/benchmarks/abi.md](docs/benchmarks/abi.md)。

## 发布

源码 gem 经 GitHub Trusted Publishing 推送（tag `v*` 触发 `release.yml`）；
前置配置与预编译 binary gem 双轨流程见 [docs/RELEASE.md](docs/RELEASE.md)。

## 本地开发

需要 Ruby 4.0 和 Rust 工具链。

```shell
bundle install
bundle exec rake compile
bundle exec rspec           # 含官方向量与随机差分（需 Gemfile 中的 eth 0.5.18）
cargo test                  # 在 ext/eth_native 下
```

`rake compile` 产物位于 `lib/eth/native/eth_native.{so,bundle,dll}`，由 `require "eth/native"` 加载。

## 路线

1. M0：工程基线、加载自检、CI。
2. M1：RLP 编码与差分测试。
3. M2：RLP 解码、fuzz 与 eth.rb 接入。
4. M3：ABI 编译 Schema。
5. M4：真实负载基准与 EIP-712 决策。
6. M5：预编译 binary gem 与发布。

完整方案见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)，里程碑与验收条件见 [docs/PLAN.md](docs/PLAN.md)。
