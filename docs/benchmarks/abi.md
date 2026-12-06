# ABI 配对基准

对照 [PLAN.md](../PLAN.md) M3 的验收：官方 fixtures、随机 tuple/array 差分一致（见
`spec/eth/native/abi_fuzz_spec.rb`），大数据分配显著降低。方法与 RLP 基准一致：
同机同 Ruby、同进程交错采样、benchmark-ips 中位数、`GC.stat` 分配均值。

## 环境

- 2026-12-06，macOS arm64（darwin25），Ruby 4.0.6，release profile（opt-level 3, lto）
- 参考：eth 0.5.18；native：eth-native 0.1.0.pre（编译 Schema，编译一次复用）
- 原始输出：[abi-2026-12-06.txt](abi-2026-12-06.txt)

## 结果摘要

| 场景 | 参考 ips | native ips | 速度 | native 分配/op（参考） |
| --- | --- | --- | --- | --- |
| encode uint256[1000] | 442.4 | 3617.1 | 8.2x | 2.9（17202.2） |
| encode string[1000] | 116.1 | 3588.0 | 30.9x | 1002.9（42558.8） |
| encode event-tuple[1000] | 31.3 | 315.3 | 10.1x | 10962.9（198116.8） |
| encode 64KiB bytes | 51168.5 | 113345.9 | 2.2x | 2.9（80.8） |
| encode batch 1000 rows | 22.5 | 523.9 | 23.3x | 7001.9（416252.8） |
| decode uint256[1000] | 548.5 | 6162.8 | 11.2x | 2.9（22075.8） |
| decode string[1000] | 387.1 | 13659.6 | 35.3x | 1002.9（26074.8） |
| decode event-tuple[1000] | 23.9 | 999.9 | 41.9x | 5978.9（452248.8） |
| decode 64KiB bytes | 167171.1 | 116851.0 | 1.4x 慢 | 4.9（66.8） |
| decode_many 1000 rows | 13.3 | 1148.6 | 86.4x | 4034.9（748333.8） |

## 结论

- 编译 Schema 复用后：编码 2.2–31 倍、解码 11–42 倍、批量 `decode_many` 86 倍；
  对象分配降低一到两个数量级（例如 event-tuple 解码 452k → 5.9k allocs/op）。
- 64KiB 单块 bytes 解码慢约 1.4 倍，原因同 RLP：边界处一次安全输入拷贝
  （防 GC compaction 借用失效）。
- string/bytes 大叶子解码走共享切片，与参考 `String#[]` 语义一致。

## 复现

```bash
RBENV_VERSION=4.0.6 bundle exec rake compile
RBENV_VERSION=4.0.6 bundle exec ruby benchmark/abi_benchmark.rb 3
```
