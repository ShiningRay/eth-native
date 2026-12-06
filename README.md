# eth-native

`eth-native` 是 [eth.rb](https://github.com/q9f/eth.rb) 的可选 Rust 原生扩展，目标是以整包/批量方式加速 RLP 与 ABI 编解码。

> **项目状态：M0 工程基线。** 当前仓库只有方案、计划，以及一个真实可编译加载的最小 Rust 扩展。RLP、ABI、EIP-712 尚未实现，README 中没有可发布的性能承诺。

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
- 加载阶段校验引擎、Ruby 版本和 native ABI 版本。

```ruby
require "eth/native"

Eth::Native.available?           # => true
Eth::Native.native_abi_version   # => 1
```

## 本地开发

需要 Ruby 4.0 和 Rust 工具链。

```shell
bundle install
bundle exec rake compile
bundle exec rspec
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
