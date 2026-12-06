# 端到端基准与 EIP-712 决策（M4）

对照 [PLAN.md](../PLAN.md) M4：真实负载（交易签名/编码/解码、合约调用编码、
1k/10k 事件日志解码）的 p50/p95、分配与 EIP-712 决策输入。native 路径通过
`Eth::Rlp` 路由到 `Eth::Native::Rlp`，与 eth.rb `native-rlp-backend` 分支的
opt-in 适配器等价。

## 环境

- 2026-12-06，macOS arm64，Ruby 4.0.6，eth 0.5.18，eth-native 0.1.0.pre
- 原始输出：[e2e-2026-12-06.txt](e2e-2026-12-06.txt)

## 结果摘要（p50 / p95 毫秒，alloc/op）

| 场景 | Ruby | native | 分配 Ruby→native |
| --- | --- | --- | --- |
| tx sign（EIP-1559 全流程） | 0.228 / 0.513 | 0.200 / 0.509 | 111 → 106 |
| tx signed encode | 0.033 / 0.035 | 0.019 / 0.020 | 8.7 → 5.6 |
| tx decode（自 hex） | 0.183 / 0.426 | 0.144 / 0.212 | 64 → 56 |
| contract call encode | 0.006 / 0.007 | 0.002 / 0.002 | 3.3 → 0.5 |
| event log decode x1000 | 66.9 / 71.2 | 1.06 / 1.21 | 31900 → 250 |
| event log decode x10000 | 632 / 698 | 10.8 / 12.8 | 319000 → 2500 |
| eip712 hash（Mail） | 0.085 / 0.096 | — | 35.9 |

## 结论

1. **事件日志解码是最大收益点**：1k 63 倍、10k 59 倍，分配降低三个数量级。
   合约调用编码 3 倍；交易签名整体只快约 12%（secp 签名与 Keccak 占主导），
   但纯 RLP 编码/解码阶段仍快 40–50%。
2. **eth.rb 侧 type/schema 缓存已验证**：`Contract::FunctionInput` 在初始化时
   一次性 `Type.parse`（`@type` 缓存），`encode_call` 复用缓存的 Type 对象，
   参考实现并不存在「每次调用重解析」；native 的增益来自 Rust 侧整包编码与
   编译 Schema 复用，而非消除类型解析。
3. **EIP-712 决策：暂不 native 化。** profiling（Mail 样例）：0.094 ms/call
   （约 10.6k calls/s），Keccak 占 23.1%，Ruby 遍历占 76.9%。遍历确为瓶颈，
   但 EIP-712 的编码格式独立于 RLP/ABI，现有加速无法迁移；新增 EIP-712 native
   模块需独立 schema/遍历器，收益仅在「高吞吐签名型 EIP-712 工作负载」成立。
   按 PLAN「没有收益的路径不 native 化」，0.1.0 不包含 EIP-712 native 模块；
   若后续有真实消费者报告该路径为瓶颈，再按本文件的数据重新评估。

## 复现

```bash
RBENV_VERSION=4.0.6 bundle exec rake compile
RBENV_VERSION=4.0.6 bundle exec ruby benchmark/e2e_benchmark.rb
```
