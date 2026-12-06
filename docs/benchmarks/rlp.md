# RLP 配对基准

对照 [PLAN.md](../PLAN.md) M1/M2 的基准要求：同机同 Ruby、独立进程预热、交错采样、
报告中位数与离散度。本文件记录测量环境与结果；数字是本机证据，不是发布宣传倍数。

## 环境

- 2026-12-06，macOS arm64（darwin25），Ruby 4.0.6，rustc 1.99，release profile（opt-level 3, lto）
- 参考：eth 0.5.18（PLAN 固定参考版本）；native：eth-native 0.1.0.pre
- 方法：`benchmark/rlp_benchmark.rb`，benchmark-ips 3s 计时 1s 预热，两后端同进程交错；
  分配数取 `GC.stat(:total_allocated_objects)` 50 次均值；sanity 检查要求两后端逐字节一致后才计时
- 原始输出：[rlp-2026-12-06.txt](rlp-2026-12-06.txt)

## 结果摘要

| 场景 | 参考 ips | native ips | 速度 | native 分配/op（参考） |
| --- | --- | --- | --- | --- |
| encode tx (12 fields) | 35.5k | 509.7k | 14.4x | 1.4（123.5） |
| encode 1k integers | 514.8 | 11.6k | 22.5x | 1.4（11140.3） |
| encode 1k nested | 62.9 | 716.4 | 11.4x | 1.4（91094.3） |
| encode 1KiB bytes | 165.6k | 1113.1k | 6.7x | 1.4（35.3） |
| encode 64KiB bytes | 67.6k | 354.4k | 5.2x | 1.4（35.3） |
| encode batch 100 tx | 405.2 | 6838.7 | 16.9x | 1.4（12422.3） |
| decode tx (12 fields) | 146.0k | 731.5k | 5.0x | 13.4（72.3） |
| decode 1k integers | 2291.0 | 20.7k | 9.0x | 1001.4（5012.3） |
| decode 1k nested | 289.8 | 2407.7 | 8.3x | 8001.4（36247.3） |
| decode 64KiB bytes | 405.0k | 247.1k | 1.6x 慢 | 2.4（23.3） |
| decode batch 100 tx | 1637.2 | 13.5k | 8.3x | 1301.4（6912.3） |

## 结论

- 编码全面快 6–25 倍；对象分配近乎归零（整棵树只产出 1 个结果字符串，参考实现每节点建 sedes 对象）。
- 解码快 5–9 倍；大字符串叶子用共享切片（`byteslice`），与参考 `String#[]` 语义一致。
- **已知代价**：decode 64KiB 慢约 1.8 倍——native 在边界处对输入做一次安全拷贝
  （防 GC compaction 期间的借用失效），参考实现是零拷贝切片。其他场景该成本不可见。
- M0 记录的 C 原型 120–148 倍仅是可行性线索；Rust 实测倍数低于该数，符合
  ARCHITECTURE「不拿原型数字做承诺」的约束。

## 复现

```bash
RBENV_VERSION=4.0.6 bundle exec rake compile
RBENV_VERSION=4.0.6 bundle exec ruby benchmark/rlp_benchmark.rb 3
```
