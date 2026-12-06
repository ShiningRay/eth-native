# 实施计划

## 目标

为 [eth.rb](https://github.com/q9f/eth.rb) 提供独立的可选原生扩展，以 Rust + Magnus 加速整包/批量 RLP、ABI 编解码；后续按真实负载证据决定是否加入 EIP-712。只支持 CRuby 4.0.x，不降低 Ruby 要求换取覆盖面。

## 已定约束

- 仓库：`ShiningRay/eth-native`，公开；gem 名：`eth-native`。
- 运行时：CRuby `>= 4.0, < 5.0`；不支持 JRuby、TruffleRuby 或 Ruby 3.x。
- 绑定：Magnus 0.9.x；构建：`rb_sys` + `rake-compiler`。
- 核心 `eth` 不新增硬依赖；未安装扩展时继续使用纯 Ruby。
- 第一阶段支持 macOS/Linux；Windows 进入 CI 并验证后才声明支持。
- 不以 C 原型微基准承诺 Rust 或端到端倍数。

## 阶段计划

### M0：工程基线（已完成）

- [x] 明确技术选型、可选加载、兼容性和安全边界。
- [x] 创建 Apache-2.0 公开仓库和中文架构/路线文档。
- [x] 建立 gemspec、Cargo、extconf、Rake、RSpec 骨架。
- [x] Rust 扩展仅实现 `native_abi_version`，Ruby 实现加载与自检。
- [x] Ruby 4.0 本机编译、加载、测试和 gem 构建通过。
- [x] 添加仅验证 M0 的 CI，推送 `main`。

验收：最小扩展示例真实可运行；README 不宣称已有 RLP/ABI 加速。

### M1：RLP 编码（已完成）

- [x] 建立 eth.rb 固定参考版本和官方 RLP fixtures。
- [x] Rust 一次边界处理 Integer/String/Array 整棵树。
- [x] 对 `Rlp::Data`、自定义 sedes、其他 Enumerable 回退 Ruby；不做逐字段调用。
- [x] 保留二进制编码、错误类别、稳定消息和长度/深度限制。
- [x] 对官方向量、随机结构、负数、超大整数、深层嵌套做差分。
- [x] 输出基准：小交易、嵌套列表、大 bytes、批量编码、对象分配和 RSS。

验收：全部既有 RLP 向量双后端一致；非法输入不崩溃；有 paired benchmark 证据。

### M2：RLP 解码与接入（已完成）

- [x] 实现 canonical RLP 检查、截断/越界/多余尾字节拒绝。
- [x] 明确 hex 与 binary 输入语义，保留现有输出 encoding。
- [x] 在 eth.rb 的 `Rlp` 层接入显式后端选择；默认 native 策略由版本/自检决定（eth.rb 仓库 `native-rlp-backend` 分支，opt-in 适配器）。
- [x] 加入 decode fuzzer、并发调用、fallback 和故障路径测试。

验收：正确性先于性能；native 内部错误不静默 fallback；无内存安全告警。

### M3：ABI 编译 Schema（已完成）

- [x] Ruby 负责权威 `Type.parse`、组件名和异常语义；Rust 接收编译后的 schema。
- [x] 实现静态/动态标量、数组、嵌套 tuple、整数边界和 head/tail。
- [x] 再实现 packed 和 fixed-point；未支持类型明确回退，不做静默近似（标准编码器仍显式拒绝 fixed/real；packed 路径支持 fixed-point 的 Integer 值，Float/BigDecimal 回退以保留参考的舍入语义）。
- [x] ABI Schema 在 Contract Function 初始化后编译复用（eth.rb 仓库 `native-rlp-backend` 分支的 `encode_call_native`；Event 侧同型）。

验收：官方 ABI/ethers fixtures、随机 tuple/array 和错误路径逐项一致；大数据分配显著降低。

### M4：真实负载与 EIP-712 决策（已完成）

- [x] 建立 tx encode/sign/decode、合约调用、1k/10k event log 的端到端基准（docs/benchmarks/e2e.md）。
- [x] 先验证 eth.rb 侧 type/schema 缓存（`FunctionInput` 初始化时已缓存 Type，参考实现无每次重解析），再判断 EIP-712 是否需要整体 native。
- [x] 只有 profiling 证明 Ruby 遍历仍是瓶颈，才新增 EIP-712 native 模块（遍历占 76.9%，但 EIP-712 格式独立于 RLP/ABI、无真实瓶颈证据，决策：0.1.0 不新增，留档 docs/benchmarks/e2e.md）。

验收：以真实负载 p50/p95、吞吐、分配、RSS 决定范围；没有收益的路径不 native 化。

### M5：发布与分发（已完成——v0.1.0 已于 2026-12-06 经 OIDC 上线 rubygems.org）

- [x] macOS arm64/x86_64、Linux x86_64/aarch64 的 Ruby 4.0 CI。
- [x] 预编译 binary gem 与源码 gem 双轨；Windows 未验证前不发布承诺（源码 gem 已上线；binary 流程见 docs/RELEASE.md，首次执行须人工核对）。
- [x] `Cargo.lock`、cargo audit/deny、gem 校验、发布签名和 Trusted Publishing（release.yml + docs/RELEASE.md）。
- [x] 发布 0.1.0 前完成安装、加载失败、版本不匹配和双后端 CI 矩阵。

## 工程顺序与依赖

M0 → M1 → M2 → M3 → M4 → M5。RLP 编解码验证完成前不并行实现 ABI；ABI 未稳定前不开始 EIP-712。

## 验证基线

- 每次改动：`cargo fmt --check`、`cargo clippy -- -D warnings`、`cargo test`、`bundle exec rspec`。
- M0 额外验证：`bundle exec rake compile`、`gem build`、`gem install` 后独立进程加载。
- 正确性：官方 fixtures + 属性测试 + 差分错误类别/消息 + fuzzer。
- 性能：独立进程预热、交错采样、中位数和离散度；不能拿单次运行或跨机绝对值宣称倍数。
- 端到端：区分纯 Ruby、Rust native、启用/禁用 native 三种运行。

## 风险与停止条件

- 若 native 与 Ruby 语义无法等价：该输入回退；无法安全判定的路径不启用 native。
- 若小对象性能退化或边界成本过高：只保留大对象/批量 API。
- 若 fuzz、线程或平台测试失败：禁止发布，不以删除失败用例换绿。
- 私钥、签名、Keccak/secp256k1/scrypt/BLS 不进入本扩展范围。
