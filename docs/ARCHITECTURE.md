# 架构方案

## 1. 定位

`eth-native` 是 [eth.rb](https://github.com/q9f/eth.rb) 的可选 Rust 原生扩展，不是第二个 Ethereum SDK。

目标是把 Ruby 层的整包 RLP/ABI 编解码移入 Rust，减少解释执行、临时对象和 GC 压力。调用方仍使用 eth.rb 的密钥、交易、合约和 RPC API。

当前进度：M0–M4 已完成。RLP 编解码与编译 Schema ABI 编解码均已实现并与
eth.rb 0.5.18 参考实现逐字节、错误类别差分一致；fixed/real 家族与 packed
编码显式回退 Ruby；EIP-712 经 profiling 决策不 native 化（见
docs/benchmarks/e2e.md）。加载、自检、双后端 CI 与发布流程见
docs/PLAN.md 与 docs/RELEASE.md。

## 2. 技术决定

| 项目 | 决定 |
| --- | --- |
| gem / 模块 | `eth-native` / `Eth::Native` |
| Ruby | CRuby `>= 4.0, < 5.0`，不兼容 Ruby 3.x |
| Rust 绑定 | Magnus 0.9.x |
| 构建 | `rb_sys` + `rake-compiler`，`cdylib` |
| 许可 | Apache-2.0，与 eth.rb 一致 |
| 安装关系 | 用户显式添加 gem；`eth` 不反向硬依赖本包 |
| 首发范围 | RLP → ABI Schema；EIP-712 另行评估 |
| 不处理 | 私钥、签名、Keccak、secp256k1、scrypt、BLS、RPC |

只支持 CRuby 4.0 是本项目的明确产品边界，不是对 eth.rb Ruby 支持范围的修改。

## 3. 分层与数据流

```text
应用
  │
  ▼
eth.rb：Key / Tx / Contract / RPC
  │
  ▼
兼容层：类型解析、输入规范化、能力探测、错误映射、fallback
  │                    （只处理整包或一批数据）
  ▼
Eth::Native Ruby API
  │
  ▼
Magnus：Ruby VALUE / RString / RArray 边界
  │
  ▼
Rust core：RLP / compiled ABI Schema / bounded decoder
```

- **权威语义留在 Ruby**：`Type.parse`、tuple component name、sedes 选择、异常类和稳定消息。
- **批量计算放在 Rust**：buffer layout、整数转大端、RLP 前缀、ABI head/tail、批量解码。
- **不在边界做字符串 DSL**：RLP 直接接收 Ruby 对象；ABI 接收已编译的强类型描述，不每次传 JSON 再解析。
- **不逐字段调用**：避免 FFI、Ruby 对象转换和分配成本抵消收益。

## 4. 目标 API

已实现的接口：

```ruby
Eth::Native.available? # => true / false
Eth::Native.native_abi_version # => 1
Eth::Native.disabled? # => ETH_NATIVE=0 时为 true

Eth::Native::Rlp.encode(object) # => ASCII-8BIT String
Eth::Native::Rlp.decode(data)   # => String / Array

schema = Eth::Native::Abi.compile(parsed_types)
schema.encode(values)        # => ASCII-8BIT String
schema.decode(data)          # => Array
schema.decode_many(payloads) # => Array<Array>
schema.native?               # => 编译失败（如 fixed/real）时为 false，整体回退 Ruby
```

`Rlp` 模块名与 `Eth::Rlp` 分开，避免加载扩展就 monkey patch 核心库。eth.rb 侧的 opt-in 适配器在后续独立变更中实现。

## 5. 加载和开关

使用方在 Gemfile 同时列出 `eth` 和 `eth-native`，并显式加载：

```ruby
require "eth"
require "eth/native"
```

`require "eth/native"` 只定义 Ruby 能力信息，再加载编译产物。生产接入遵循：

1. 确认 `RUBY_ENGINE == "ruby"` 且 Ruby 为 4.0.x。
2. 校验 gem 版本、native ABI 整数和构建目标。
3. 执行固定自检向量；失败则在加载阶段报清晰错误。
4. `ETH_NATIVE=0` 禁用适配器；`ETH_NATIVE=1` 仅表达启用意愿，不能绕过自检。
5. eth.rb 未安装本包时继续走原实现；不要求核心 gem rescue 所有运行时 native 错误。

**禁止调用失败就静默换 Ruby**：会把 native 的共识/内存错误隐藏成偶发结果差异。只有明确标记为 unsupported 的输入可以在调用前选择 Ruby。

## 6. RLP 设计

### 编码

- 一次递归遍历 `Integer`、`String`、`Array`，直接写入 Rust buffer。
- 非负整数直接转 shortest big-endian bytes，不经过 hex 字符串。
- `Rlp::Data`、自定义 sedes、其他 Enumerable 在 Ruby 侧先筛选并回退。
- 先正确实现 shortest-form、单字节 `< 0x80`、空串/空列表和长长度前缀，再优化 buffer 预分配。

### 解码

- 全程使用 `(offset, length)` 访问输入，不制造每层 substring。
- 检查 shortest-form、长度前缀前导零、截断、列表边界、根对象后的多余字节。
- 恶意长度不得先触发巨额分配；限制输入、嵌套深度和节点数。
- 输出 String/Array 的 encoding、freeze 行为和异常类别与 eth.rb 参考版本一致。

## 7. ABI Schema 设计

Ruby 将 `Eth::Abi::Type` 编译为不可变描述树，例如：

```text
Type {
  kind: UInt(256) | Int(256) | Address | Bool | Bytes(n) | DynamicBytes |
        String | Array(element, length?) | Tuple(components),
  static_size: Option<usize>,
  dynamic: bool
}
```

- Schema 创建时完成校验、static size、组件索引和 offset 预计算。
- Rust 不重新发明 Solidity 类型字符串解析。
- 第一轮覆盖 uint/int/address/bool/bytes/string/array/tuple；packed 和 fixed-point 单独验收。
- 不支持类型必须显式报告，不能按“相近类型”处理。
- Ruby Bignum 到 256-bit 的转换要单独基准，不能假设一定比 hex 快。
- `decode_many` 面向索引器/批量日志，避免每条记录重复跨边界和编译 schema。

## 8. 正确性与安全契约

1. **共识字节等价**：同一有效输入，native 与参考实现逐字节相同。
2. **错误等价**：至少匹配异常类别和已有测试依赖的消息；不得统一变成 `RuntimeError`。
3. **字符串语义等价**：区分 hex 与 binary 的启发式、UTF-8/ASCII-8BIT 输出必须保留。
4. **不静默修复旧语义**：发现 eth.rb 的潜在 bug 时先在核心项目处理，不在 native 偷偷改变行为。
5. **Ruby GC 安全**：Ruby `VALUE` 不放入未注册的 Rust 堆结构；跨越 Ruby 调用前不缓存裸指针。
6. **panic 边界**：Rust 错误经 `magnus::Error` 返回；不得让 panic 穿过 Ruby C ABI。
7. **有界资源**：输入长度、深度、节点数、输出分配都有上限并经过恶意输入测试。
8. **并发**：schema 不可变；不共享可变全局状态；GVL 释放只用于不触碰 Ruby 对象的纯 Rust 区段。
9. **私钥隔离**：本扩展不接收、记录或持久化私钥，不替换既有密码学实现。

## 9. 性能验证

以 eth.rb 固定 commit 为参考，分别测：

- RLP：12 字段交易、1000 项整数、1000 项嵌套结构、大 bytes。
- ABI：标量、静态/动态 tuple、100/1000 元素数组、1KiB/64KiB/1MiB bytes。
- 业务：交易构造/签名/编码/解码、合约调用、1k/10k 条 event log。
- 分配：`GC.stat(:total_allocated_objects)`、GC 次数和 RSS。

同一机器、同一 Ruby、独立进程预热、交错采样，报告中位数与离散度。首轮 C 原型的 120–148 倍只作为可行性线索，不作为 Rust 目标或发布宣传数字。

## 10. 发布边界

- M0–M2：源码 gem，支持 macOS/Linux 的 Ruby 4.0。
- M3–M4：真实负载、fuzz 和 ABI Schema 验证；仍不宣称 Windows。
- M5：预编译 binary gem 与源码 gem 双轨；Windows 先进入 CI 再说支持。
- 0.1.0 之前不进入 eth.rb 核心 gemspec，不改动 eth.rb 默认后端。

相关里程碑与验收条件见 [PLAN.md](PLAN.md)。
