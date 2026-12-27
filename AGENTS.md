# nypm4tidal 开发与 Agent 指南

用户说明见 [README.md](README.md)，接口与部署见 [API](docs/api-support.md) 和[部署说明](docs/deployment.md)。

## 项目约束

- 音乐服务只接入 TIDAL。保留 YesPlayMusic v0.4.x 的界面和交互，只有登录、设置可按授权方式小幅调整。不引入没有数据来源的入口或模拟数据。
- Rust 服务端同源提供 `/api/*` 与 Leptos 0.8 CSR/WASM 前端。Linux 发布版是单文件 musl 静态二进制。MV 按需加载随包分发的 Shaka Player；不依赖运行时 Node 服务。
- 目标浏览器为 Chrome 99。注意新 JS 内置方法、WASM 特性及 MediaSource 能力差异。Electron 专属功能不在 Web 版范围内。
- 每个实例共用一个账号。官方 OAuth、设备码与 Hi-Res PKCE 分开管理。区分已登录和可播放；不要提交账号、授权链接、私钥、环境文件或数据目录。测试使用独立目录，禁止读取已有登录数据。

## 代码结构

| 位置 | 职责 |
|---|---|
| `crates/tidal-api` | TIDAL 客户端、会话刷新、接口适配、页面与媒体清单解析 |
| `crates/shared` | 前后端共享 serde 模型；歌单 ID 是字符串，歌曲 ID 是数字 |
| `crates/server` | axum 路由、媒体代理、TLS、SPA fallback 和内嵌前端 |
| `crates/web` | Leptos 页面、播放、歌词、离线下载和静态资源 |
| `xtask` | 前端构建、Chrome 99 兼容检查、musl 打包与测试编排 |
| `scripts` | HTTP、TLS 和浏览器冒烟测试 |

## 数据与缓存

- 客户端偏好与播放状态通过 `/api/settings` 保存到服务端数据目录的 `settings.json`。前端只在迁移旧版时读取和清理 `nypm4tidal.settings`、`nypm4tidal.player`，不再向 localStorage 写入设置。`/api` 响应不得由 Service Worker 缓存。写请求使用表单和 `x-nypm4tidal: 1`。
- `cache.rs` 管理 IndexedDB `nypm4tidal` 的 `audio`、`meta`、`lyrics`、`covers`、`tasks`、`images`。下载是用户数据，不设 TTL，不自动淘汰，不随版本更名。`downloads.rs` 管理任务和中断恢复；`/downloads` 应能在离线时读取本地数据。
- schema 升级仅补建缺失的 store，不改写已有下载。新增字段使用 `#[serde(default)]`，在内存中补齐旧记录。保留并发打开合并逻辑和 `versionchange` 关闭行为。
- Service Worker 只清理 `nypm4tidal-shell-*` 缓存。未版本化的 JS/WASM 不能设为 immutable。构建时对 HTML、Service Worker、JS 引用的 WASM 使用一致的资源版本。

## 构建与校验

工具链见 `rust-toolchain.toml`。`wasm-bindgen-cli` 需与 `Cargo.lock` 一致（0.2.130）。使用 Binaryen 120 和 esbuild 0.25.5；旧版 Binaryen 可能破坏 `__wbindgen_externrefs` 表。Linux 静态版还需 musl 工具链。

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cargo xtask web       # 生成 crates/web/dist，再编译服务端
cargo xtask check     # fmt、原生测试、clippy、WASM 类型检查
cargo run -p nypm4tidal -- --dist-dir crates/web/dist --data-dir ./data
```

`cargo xtask web` 依次执行 WASM release 构建、wasm-bindgen、wasm-opt、externref 表校验、esbuild 降级与 API 扫描，然后复制静态文件并注入版本。开发时使用 `--dist-dir` 可直接读取重新构建的资源。

```bash
rustup target add x86_64-unknown-linux-musl
cargo xtask dist
scripts/smoke.sh
scripts/tls-smoke.sh
```

修改 Rust 逻辑后运行 `cargo xtask check`；更改资源、构建或服务路由后验证静态文件与 API。冒烟脚本通过 `BIN` 指定其他平台产物。加上 `SMOKE_ONLINE=1` 可额外验证真实搜索、首页和发现分类；默认的发布检查不依赖地区性网络响应。

### 浏览器测试

```bash
scripts/fetch-chrome99.sh
npm install --prefix /tmp/e2e ws
NODE_PATH=/tmp/e2e/node_modules CHROME_PATH=/tmp/chrome99/chrome-linux/chrome \
  BASE_URL=http://127.0.0.1:3000 node scripts/chrome99-e2e.js
```

默认检查匿名页面、登录入口、路由、主题和 PWA。使用同一命令时可设置以下环境变量。

- `E2E_MODE=fixtures` 在临时浏览器中拦截 API 请求，验证每日推荐、失效 Mix、音乐库分页、切换账号、混合歌单的位置与重复曲目、收藏和本地静音音频的离线回放。此模式不会修改真实账号。
- `E2E_MODE=settings` 使用实际设置接口验证旧版迁移、偏好恢复与续播，其他接口使用测试数据。请使用空的临时数据目录。默认浏览器冒烟测试也会修改实例的设置和播放队列。
- `E2E_MODE=account` 对专用授权实例检查每日推荐、音乐库和私人 FM 页面。要求账号有可用的私人 Mix。此模式不播放音频，不保存账号截图。

仅在专用测试实例已获播放授权、且具备所测内容的使用权限时启用 `E2E_LOGGED_IN=1`。不要在自动化中填写真实凭据。

## 发布

`.github/workflows/release.yml` 对主分支和 PR 构建前端并运行 `cargo xtask check`。发布时复用同一份前端，构建 Linux musl 和 Windows MSVC 的 x86_64、arm64 产物。四个程序都要通过 HTTP 冒烟测试和版本检查，Linux 另检查静态链接、HTTPS 和 HTTP/2。发布附件包括 `SHA256SUMS.txt`。

1. 更新 `Cargo.toml` 中的 workspace 版本和 `Cargo.lock`。可在 `.github/releases/vX.Y.Z.md` 编写说明，缺省时由 GitHub 生成。升级 wasm-bindgen 或 Binaryen 时同步更新工作流中的下载校验值。
2. 推送与 workspace 匹配的 `vX.Y.Z` 标签，或在 Actions 中手动运行 Release，留空标签时自动使用 workspace 版本。已有标签必须指向当前构建的提交。工作流不会覆盖已发布的版本。
3. 核对 Release 附件、校验值以及 `nypm4tidal --version` 和 `/api/health`。本地版本由 `crates/server/build.rs` 依次从 `NYPMTIDAL_VERSION`、匹配 `v*` 的 Git 标签与 workspace 版本解析。

未经要求不要提交、打标签、推送或发布。

本地 `docs/reference/YesPlayMusic/` 为界面对照资料，不参与构建或提交。
