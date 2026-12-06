# 发布流程（M5）

## 前置门槛（已由 CI 保障）

推送与 PR 的 CI（`.github/workflows/ci.yml`）覆盖 PLAN M5 要求：

- 四平台 × 双后端矩阵：`ubuntu-latest`、`macos-latest`、`ubuntu-24.04-arm`、
  `macos-13` × （含 eth 0.5.18 参考 / 不含 eth）；
- `cargo fmt`、`cargo clippy -D warnings`、`cargo test`、`rake compile spec`、
  `gem build`；
- `gem-install` 任务：构建源码 gem、`gem install --local`，并在干净进程里
  校验加载、ABI 版本自检与 `ETH_NATIVE=0` 禁用开关；
- `cargo-audit` / `cargo-deny`（`ext/eth_native/deny.toml`）。

版本不匹配与加载失败的错误契约由 `spec/eth/native/loader_spec.rb` 固定。

## 发布步骤（源码 gem，Trusted Publishing）

1. rubygems.org → gem `eth-native` → Settings → Trusted Publishing：
   添加 GitHub publisher（owner `ShiningRay`，repo `eth-native`，
   workflow `release.yml`，environment `release`）。
2. GitHub 仓库 → Environments → 新建受保护环境 `release`。
3. 更新 `lib/eth/native/version.rb`，提交并打 tag：

   ```shell
   git tag v0.1.0 && git push origin v0.1.0
   ```

4. `release.yml` 校验 tag 与 `Eth::Native::VERSION` 一致，构建源码 gem，
   通过 OIDC 推送（无需 API token）。

## v0.1.0 发布记录

2026-12-06：tag `v0.1.0` 触发 `release.yml`，测试门禁、版本校验、gem 构建
全绿；OIDC 推送经 `configure-rubygems-credentials@v2.2.0`（`owner: 66500`，
pending trusted publisher 首发必填）+ `gem push` 完成，rubygems.org 上线
（API 确认 version 0.1.0，非 yanked）。首发踩坑记录：
`release-gem@v1` 内嵌旧版 configure action 无 owner 输入，必须显式钉
v2.2.0；Bundler 4.x 移除 `bundle install --path`。

## 预编译 binary gem（双轨，已实施）

Windows 未进入 CI，**不发布 Windows 包，不承诺 Windows 支持**（PLAN 约束）。
当前发布的平台矩阵：`x86_64-linux`（macOS 与 aarch64-linux 2026-12-06 起
暂不构建不发布，需要时在 release.yml cross-compile 矩阵加回），针对
CRuby 4.0（与 gemspec `required_ruby_version` 一致；交叉编译基于
rake-compiler-dock 1.12.0 镜像，`RUBY_CC_VERSION` 含 Ruby 4.0.2）。
已知问题：aarch64-linux 交叉构建在 dock 镜像内有一段 cargo rustc 以
`--target aarch64` 编译却用宿主 gcc 链接，宿主 ld 不认
`--fix-cortex-a53-843419`（rustc 对 aarch64 目标默认附加，RUSTFLAGS /
CARGO_TARGET_*_RUSTFLAGS 关不掉）；待上游镜像或 rb-sys 修复后再恢复。

机制：

- `Rakefile` 用 `RbSys::ExtensionTask`（rb_sys 0.9.130）。交叉编译由
  rb-sys-dock 容器内的 `RUBY_TARGET` / `RUBY_CC_VERSION` 环境变量驱动；
  宿主机无需任何配置，本地 `rake compile spec` 走原生路径。任务名必须与
  `ext/eth_native/Cargo.toml` 的 `[package] name`（`eth-native`）一致。
  rb_sys 在任务定义时从工作目录跑 `cargo metadata`，而 manifest 在
  `ext/eth_native/`，故 Rakefile 子类只在 `init` 阶段 chdir 并把
  source_files 绝对化。
- binary gem 不依赖 `rb_sys`（交叉打包时自动移除），安装零编译；
  `.so` 位于版本化子目录，`lib/eth/native.rb` 的 loader 有
  `require "eth/native/eth_native"` 回退。
- CI（`ci.yml` `binary-gem-smoke`）：每次 push 都构建 x86_64-linux 包，
  并在无 Rust 工具链的干净 `ruby:4.0.10-slim` 容器里安装、自检。
- 发布（`release.yml`）：`cross-compile` 矩阵四平台产出 artifact，
  release 任务统一推送；按「版本+平台已发布」精确跳过，因此
  平台包可晚于源码 gem 补发，同版本号不需 bump（`eth-native-0.1.0
  -x86_64-linux.gem` 等直接补 0.1.0）。
- 容器内 `bundle install` 通过仓库 `.bundle/config`
  （`BUNDLE_WITHOUT=reference`）跳过 eth 0.5.18 参考组，避免容器内编译
  rbsecp256k1 需要系统 `libsecp256k1-dev`。

本地构建与验证（等同 CI，用于首次人工核对）：

```shell
# 构建（每个平台一次；首拉镜像约 1–2GB）
bundle exec rb-sys-dock -p x86_64-linux --ruby-versions 4.0 --build
# 干净容器无 Rust 安装 + 自检（复用 CI gem-install 脚本）
docker run --rm -v "$PWD/pkg:/pkg:ro" -v /tmp/selfcheck.rb:/selfcheck.rb:ro \
  --entrypoint sh ruby:4.0.10-slim -c '
    gem install --local /pkg/eth-native-*-x86_64-linux.gem && ruby /selfcheck.rb'
```

首次执行须人工核对每个平台产物通过上述干净环境自检（x86_64-linux
另需在 amd64 宿主或 CI 上真机验证；Apple Silicon 上 x86_64-linux 走
QEMU 模拟，仅作打包验证）。
