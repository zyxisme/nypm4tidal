# nypm4tidal 开发与 Agent 指南

用户说明见 [README.md](README.md)，接口与部署见 [API](docs/api-support.md) 和[部署说明](docs/deployment.md)。

## 文档维护与交接（必须按时更新）

- **当轮同步**：构建工具、版本、命令、目录结构、测试入口或长期约束发生变化时，在同一轮修改中更新本文件。每次交接和任务结束前对照实际代码、脚本和验证结果复核一次，不把过期指令留给下次会话。
- **阶段记录**：长任务每完成一个可验收阶段，或连续工作满 30 分钟且有新进展时，更新根目录 `HANDOFF.md`。用户要求交接时立即更新；达到 78–80 轮或约 180K–200K 输入上下文时，按会话交接规则收尾并停止。阶段记录不替代强制交接。
- **交接内容**：注明核对日期，保留目标与验收标准、修改文件与关键符号、实际验证结果、未完成事项与下一条指令、约束与已排雷结论五节。区分通过、跳过、失败和未验证，不记录凭据。机器路径和临时产物只记在本机的 `HANDOFF.md`，不要提交该文件。
- **接手时**：先读完整交接记录和相关代码，再用 `git status --short && git diff --check` 核对现场。已验收的任务不重复执行，不覆盖已有未提交改动。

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

- 目录音质和播放偏好不代表实际音源。列表仅展示已有信息；播放器以浏览器回退后的播放响应或本地下载记录为准，不推测缺失的位深与采样率。音源参数不代表声卡实际输出。浏览器的 `setSinkId` 只选择输出设备，不申请系统独占，也不保证原采样率或逐位无损输出。桌面 Chrome 99 可在获得相应权限后对音频和视频元素分别切换输出；Android Chrome 99 默认未启用该接口。不能用选择默认输出成功来证明已切换非默认设备。
- 客户端偏好与播放状态通过 `/api/settings` 保存到服务端数据目录的 `settings.json`。在线启动和重连以服务端为准，设置保存成功时采用服务端合并结果。前端只把校验通过的 `Settings` 缓存到 localStorage 的 `nypm4tidal.settings.cache.v1`，供离线读取和修改，不缓存播放队列、进度或完整响应。离线偏好不回写、不参与初始化；`nypm4tidal.settings` 和 `nypm4tidal.player` 仍仅用于旧版迁移及清理。`/api` 响应不得由 Service Worker 缓存。写请求使用表单和 `x-nypm4tidal: 1`。
- `cache.rs` 管理 IndexedDB `nypm4tidal` 的 `audio`、`meta`、`lyrics`、`covers`、`tasks`、`images`。下载是用户数据，不设 TTL，不自动淘汰，不随版本更名。`downloads.rs` 管理任务和中断恢复；`/downloads` 应能在离线时读取本地数据。
- schema 升级仅补建缺失的 store，不改写已有下载。新增字段使用 `#[serde(default)]`，在内存中补齐旧记录。保留并发打开合并逻辑和 `versionchange` 关闭行为。音频、元数据和已获取的歌词同事务提交，等待事务完成再提示成功；刷新列表联查音频键，不加载整库音频。
- 单曲、重试、歌单与专辑必须共用当前标签页的下载队列。并发上限由 `Settings.download_concurrency` 控制，默认 3，范围 1～5。调高立即补位，调低等待已有任务自然结束；仅已启动任务写入中断恢复记录。清空时先移除等待任务并终止活动任务，不能让旧批次再次入队。
- 下载进度以音频流实际结束为准，80% 表示等待可选资料，95% 表示本机保存。歌词、专辑资料、封面和歌手图片并行处理，共用 10 秒上限；保留已返回的结果。音频请求按连续 60 秒无活动超时，不限制总时长；主事务等待 30 秒，不能用单次写请求成功代替事务提交。`fixtures` 覆盖可选请求挂起、取消、回滚与重试。
- 播放页只在展开且歌词可见时查找歌词。`Settings.lyric_source_priority` 是四个具体来源的排列，默认 TIDAL、网易云音乐、QQ 音乐、LRCLIB；旧版单选移到首位。按顺序逐个尝试，首个有可解析原文的版本即停止，不按翻译或注音重新打分。离线按同一顺序只查本地。切歌、收起或隐藏要阻止旧请求继续回退。保留成功结果供重开，空结果或失败允许重试。
- `AppCtx.player_expanded` 控制播放页展开，不能改动 `Settings.show_lyrics`。仅全屏播放页媒体控件旁的「词」切换歌词显隐；优先级、翻译和注音在设置页。窄屏显示歌词时保留媒体控件行，纯文字模式也要能开关。
- 下载歌词逐一请求所有具体来源，不请求自动模式；播放偏好只影响播放。每首歌的各版本仍共用一条歌词记录，最佳版本在顶层，其他版本放在 `alternatives`；无来源的旧歌词按 TIDAL 识别。设置页补下只查缺失来源，按首推进。写入前在同一事务复核音频键、元数据键并合并最新歌词，不覆盖已有版本，清空下载要中止补下。不要为统计大小读取整库音频。
- Service Worker 只清理 `nypm4tidal-shell-*` 缓存。未版本化的 JS/WASM 不能设为 immutable。构建时对 HTML、Service Worker、CSS、JS 及 JS 引用的 WASM 使用一致的资源版本，版本计算包含未注入版本的 HTML、CSS 和 Service Worker。安装时核对核心 MIME、HTML/JS 的版本引用和 CSS/WASM 的 SHA-256 完整性；仅当前版本的 WASM 可标记 immutable。核心外壳安装失败不得激活并删除旧版，图标和字体缺失不能阻止核心安装。断网重开需 HTTPS 或本机可信来源，显式从「已下载」播放不受在线优先级开关影响。

## 路由器播放代理

- `luci-app-nypm4tidal/` 是独立的 ImmortalWrt 软件包，`proxy/` 是自带锁文件的 Rust 工作区，不加入主 workspace。使用 packages feed 的 Rust 构建规则；不要固定架构、复制本地 target 或提交构建产物。部署、硬件准备与验收见该目录的 README。
- 默认使用浏览器播放。网页控制密钥只保存在页面内存并与代理地址绑定，禁止写入共享偏好和本地缓存。切换目标应停用旧输出，不让过期轮询覆盖当前曲目；缺少代理配置不能静默改用浏览器。已下载页面的本地播放不走代理。
- `shared::media_url` 返回相对路径，转发要保留服务基路径、原始查询及范围请求；代理只接收单文件，不拼接 DASH。MPD 回连地址与浏览器控制地址用途不同。主仓库校验不覆盖独立 crate，修改代理后在软件包目录执行 `cargo build --locked --manifest-path proxy/Cargo.toml` 和 `python3 tests/smoke.py`，使用默认独立目标目录。修改播放目标时另跑 Chromium 99 的 fixtures 和 settings 模式。模拟检查不等于蓝牙实机验收。

- 发布包仅使用 ImmortalWrt 25.12.3 的树莓派 3B SDK（bcm27xx/bcm2710，aarch64_cortex-a53），通用软件包不能写死架构。复现时把临时目录、Rust 缓存和可选的 `LUCI_DOWNLOAD_DIR` 放在独立数据卷；准备工作流列出的宿主依赖、Python 3.11+ 和 `aarch64-unknown-linux-musl` Rust 目标，运行 `bash scripts/build-luci.sh`。切换 SDK 时同步核对 SDK 的 sha256sums、基础源修订、feeds.buildinfo、三个源码归档摘要、SDK 目标与架构检查、软件源、安装器及文档。使用 SDK 的 Rust 规则与链接器、预装 Rust 目标和工具链库清单，不编译整套运行依赖；仅发布通过元数据、依赖、ELF 及内容检查的本包 APK，不能把同目录的其他包一起上传。

## 构建与校验

工具链见 `rust-toolchain.toml`。`wasm-bindgen-cli` 需与 `Cargo.lock` 一致（0.2.130）。使用 Binaryen 120 和 esbuild 0.25.5；旧版 Binaryen 可能破坏 `__wbindgen_externrefs` 表。Linux 静态版还需 musl 工具链。

先检查 `cargo --version`、`rustc --version`、`rustup target list --installed` 和 `command -v wasm-bindgen wasm-opt esbuild`，缺什么才装什么。使用独立数据卷时，先 `df -hP` 确认目录所在文件系统，确保 `CARGO_HOME`、`RUSTUP_HOME`、依赖缓存、构建产物和临时目录在数据卷上，且 `$CARGO_HOME/bin` 在 `PATH` 中。下例 `DEV_ROOT` 指数据卷上的开发目录，本机取值见交接记录。

```bash
export TMPDIR="${DEV_ROOT:?请先设置数据卷开发目录}/tmp"
mkdir -p "$TMPDIR"
# 仅在缺失时执行：rustup target add wasm32-unknown-unknown
# 仅在缺失时执行：cargo install wasm-bindgen-cli --version 0.2.130 --locked
cargo xtask web       # 生成 crates/web/dist，再编译服务端
cargo xtask check     # fmt、原生测试、clippy、WASM 类型检查
cargo run -p nypm4tidal -- --dist-dir crates/web/dist --data-dir "$(mktemp -d)"
```

`cargo xtask web` 依次执行 WASM release 构建、wasm-bindgen、wasm-opt、externref 表校验、esbuild 降级与 API 扫描，然后复制静态文件并注入版本。开发时使用 `--dist-dir` 可直接读取重新构建的资源。

```bash
rustup target add x86_64-unknown-linux-musl
cargo xtask dist
bash scripts/smoke.sh
bash scripts/tls-smoke.sh
```

修改 Rust 逻辑后运行 `cargo xtask check`；更改资源、构建或服务路由后用 `scripts/smoke.sh` 验证静态资源版本、WASM 缓存头与 API。冒烟脚本通过 `BIN` 指定其他平台产物。加上 `SMOKE_ONLINE=1` 可额外验证真实搜索、首页和发现分类；默认的发布检查不依赖地区性网络响应。

### 浏览器测试

使用已安装的 Chromium 99 和独立测试实例。另开终端时也要设置 `DEV_ROOT`。首次准备浏览器可参考 `scripts/fetch-chrome99.sh`；该脚本目前把下载包写到 `/tmp`，在根分区受限的机器上不要直接运行，压缩包和解压目录都应放在数据卷。

```bash
export TMPDIR="${DEV_ROOT:?请先设置数据卷开发目录}/tmp" OUT_DIR="$DEV_ROOT/e2e-out"
mkdir -p "$TMPDIR"
export NODE_PATH="$DEV_ROOT/e2e/node_modules" CHROME_PATH="$DEV_ROOT/chrome99/chrome-linux/chrome"
node -e 'require("ws")' || npm install --cache "$DEV_ROOT/npm-cache" --prefix "$DEV_ROOT/e2e" ws
BASE_URL=http://127.0.0.1:3000 E2E_MODE=fixtures node scripts/chrome99-e2e.js
```

去掉 `E2E_MODE` 时默认检查匿名页面、登录入口、路由、主题和 PWA。使用同一命令时可设置以下环境变量。

- 播放进度和播放状态应分别驱动进度条、时间和播放按钮，避免底栏或全屏视图订阅整个播放队列并随进度重建。修改队尾行为时用浏览器的自然结束事件验证自动切歌、停止后画面与控件可用性、系统媒体状态及重播；区分自然结束与手动取消待加载音源。
- 全屏播放页的封面、动态和模糊背景、渐变取色共用本地封面查询。验证歌词重开要同时检查实际可见性、当前行居中和请求次数；有歌词时复用，空结果或失败允许重试。
- `E2E_MODE=fixtures` 在临时浏览器中拦截 API 请求，验证每日推荐、失效 Mix、音乐库分页、切换账号、混合歌单的位置与重复曲目、收藏、目录与实际音质、下载并发补位、去重、跨入口限流、动态调节与清空、下载取消及提交中止后的重试、关闭本地优先时从下载页右键和常规播放、清空普通 HTTP 缓存后断网从首页进入已下载和本地静音音频的离线回放。此模式不会修改真实账号。
- `E2E_MODE=settings` 使用实际设置接口验证旧版迁移、偏好和下载并发上限恢复、服务端合并、异常缓存回退、离线重开、重连覆盖与续播，其他接口使用测试数据。请使用空的临时数据目录。默认浏览器冒烟测试也会修改实例的设置和播放队列。
- `E2E_MODE=account` 对专用授权实例检查每日推荐、音乐库和私人 FM 页面。要求账号有可用的私人 Mix。此模式不播放音频，不保存账号截图。

修改歌词、下载或下拉框时，运行 `fixtures` 和 `settings` 两种模式。除 DOM 状态外，用 `elementFromPoint` 核对窄屏按钮是否被遮挡，尤其是隐藏歌词后重新开启的按钮。歌词只滚动自身容器，下载卡片的播放按钮与封面保持居中。Chromium 99 的 Linux headless 测试已禁用软件光栅器；验证浏览器原生全屏进入和退出需使用有窗口的 Chromium（可用 Xvfb）。

仅在专用测试实例已获播放授权、且具备所测内容的使用权限时启用 `E2E_LOGGED_IN=1`。不要在自动化中填写真实凭据。

## 发布

`.github/workflows/release.yml` 对主分支和 PR 构建前端并运行 `cargo xtask check`。发布时复用同一份前端，构建 Linux musl 和 Windows MSVC 的 x86_64、arm64 产物。四个程序都要通过 HTTP 冒烟测试和版本检查，Linux 另检查静态链接、HTTPS 和 HTTP/2。发布附件还包括一个 LuCI APK、一个双架构 Android 手表 APK 及覆盖六件产物的 `SHA256SUMS.txt`。发布须等待主校验、四平台、代理和手表构建签名任务全部成功。路由器软件源只处理 LuCI 包，禁止按通用 APK 后缀选择。

发布前额外运行 `cargo rustc --locked --release -p web --target wasm32-unknown-unknown -- -D warnings`，检查发布模式下的未使用代码。仅本地默认构建成功不能排除 CI 将警告视为错误。

1. 更新 `Cargo.toml` 中的 workspace 版本，同步 `Cargo.lock` 中所有继承版本的包（v0.2.17 为 `nypm4tidal`、`shared`、`tidal-api`、`web`、`xtask`）。依赖已缓存时可运行 `cargo metadata --offline --format-version 1 >/dev/null`，检查差异不包含无关依赖升级，再运行带 `--locked` 的构建。同时更新 `luci-app-nypm4tidal/Makefile` 的 `PKG_VERSION` 及独立 `proxy/Cargo.toml`、`proxy/Cargo.lock`，不要把代理加入主工作区。手表独立工作区也需同步 `android-watch/native/Cargo.toml`、`Cargo.lock` 和 `android-watch/AndroidManifest.xml` 的版本，版本码按主版本乘一百万、次版本乘一千再加修订号计算。可在 `.github/releases/vX.Y.Z.md` 编写说明，缺省时由 GitHub 生成。升级 wasm-bindgen 或 Binaryen 时同步更新工作流中的下载校验值。
2. 推送与 workspace 匹配的 `vX.Y.Z` 标签，或在 Actions 中手动运行 Release，留空标签时自动使用 workspace 版本。已有标签必须指向当前构建的提交。工作流不会覆盖已发布的版本。
3. 核对 Release 附件、校验值以及 `nypm4tidal --version` 和 `/api/health`。本地版本由 `crates/server/build.rs` 依次从 `NYPMTIDAL_VERSION`、匹配 `v*` 的 Git 标签与 workspace 版本解析。

未打标签时，默认本地构建可能从上一标签推导开发版本号。核验正式版本请与发布工作流一致，构建时显式指定与 workspace 匹配的 \`NYPMTIDAL_VERSION\`，并检查程序版本、健康接口及发布附件校验值。

未经要求不要提交、打标签、推送或发布。

本地 `docs/reference/YesPlayMusic/` 为界面对照资料，不参与构建或提交。

### LuCI 签名软件源

- 启用仓库公钥摘要变量后，`.github/workflows/release.yml` 的 `luci-feed` 仅在 Release 成功后调用 `.github/workflows/luci-feed.yml`。首次部署或重试从默认分支手动运行 LuCI feed，始终取最新正式版，勿为重建源覆盖 Release。Pages 是整站替换，先确认没有其他站点。仓库配置、信任迁移和安装边界见 `luci-app-nypm4tidal/README.md`。
- `scripts/setup-luci-feed.sh` 仅供获授权的维护者在本机首次注册，备份留在版本库外。使用长期密钥与绑定的公钥摘要，不能在 CI 每次重建信任。只签已核对校验清单的 APK 副本和单包索引，原始附件及其校验值不变。安装器不得跳过签名验证或覆盖已有的不同信任。
- 修改源、签名、安装或 SDK 后，在独立数据卷的临时目录中准备工具：从项目根执行 `bash scripts/build-luci.sh --apk-tools "$TMPDIR/host"`（目标须不存在），再执行 `APK="$TMPDIR/host/bin/apk" python3 scripts/test-luci-feed.py`，同时用 ShellCheck、actionlint 检查脚本和工作流。更换 SDK 应同步调整安装器和源布局。源自动更新不代表路由器已自动升级。

### Android 手表客户端

- `android-watch/` 是独立原生 Android 工程，应用名 nypm4tidal。以华为 Watch 4 圆屏和表冠为目标，保留触摸备用操作，不使用 WebView、手机伴侣或本机监听端口。默认本机播放，可选路由器输出；控制资料只在内存中使用，从已下载页面播放不走代理。
- `android-watch/native/` 是独立锁文件的 Rust 工作区，通过 JNI 复用 shared、tidal-api 和服务端模块，不并入主 workspace。变更共享接口、依赖或版本后复核手表锁文件、跨架构编译与 Java 字段映射。构建工具、环境变量和真机验收见 `android-watch/README.md` 与 `android-watch/PLAN.md`。
- 在手表目录先运行 `bash build.sh`，再运行 `bash test.sh` 和 `cargo clippy --manifest-path native/Cargo.toml --locked --all-targets -- -D warnings`。主仓库校验不包含本工程。临时签名不能覆盖前一次测试安装，不得为升级擅自清除数据或卸载应用。宿主检查不能代替真机安装、表冠、授权、解码和后台验证。

- `watch` 使用 JDK 17、Android 平台 35、Build Tools 35.0.0、NDK r27d、Python 3.11+ 和双 Rust 目标，普通构建仅用临时签名测试。版本标签与默认分支手动发布时，独立 `sign-watch` 任务接收已对齐未签名包，校验长期证书、版本和结构后方可发布 `nypm4tidal-watch-android.apk`。签名已登记，不要重复运行首次配置或重建密钥，备份和恢复规则见手表文档。

### 最近一次工作

2027-01-02（UTC）：接入手表双架构构建、独立正式签名及六件产物发布校验，版本同步至 0.2.17。主工作区、手表、代理、混合附件软件源及工作流本地检查通过。首次线上构建发现运行器未将 SDK 管理器加入搜索路径，已改为优先复用预装组件，缺少时从 SDK 目录直接调用。手表任务须独立安装 Clippy，不可依赖主校验任务的工具链。真机安装、升级、授权、播放与逐项功能对照仍待验证。
