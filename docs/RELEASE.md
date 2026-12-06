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

## 预编译 binary gem（双轨，待执行）

Windows 未进入 CI，**不发布 Windows 包，不承诺 Windows 支持**（PLAN 约束）。
Linux/macOS 预编译双轨用 rake-compiler-dock 跨平台编译，步骤：

1. 本地 Docker 可用时：
   `rake-compiler-dock` 镜像内对 `x86_64-linux`、`aarch64-linux`、
   `x86_64-darwin`、`arm64-darwin` 各跑一次 `rake gem`（rb_sys 生成
   `lib/eth/native/<平台>/eth_native.so` 并打进 binary gem）。
2. binary gem 版本号按 RubyGems 平台后缀约定（如
   `eth-native-0.1.0-arm64-darwin.gem`）。
3. 上传沿用 tag 触发的 OIDC 流程。

该流程尚未在本仓库执行过；首次执行须人工核对每个平台产物能在干净环境
`gem install` 并通过自检（复用 CI `gem-install` 任务脚本）。
