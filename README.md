# nypm4tidal

保留 [YesPlayMusic](https://github.com/qier222/YesPlayMusic) v0.4.x 界面和交互的第三方 TIDAL Web 播放器。Rust 服务端同源提供 `/api` 和 Leptos/WASM 前端。发布版把前端嵌入可执行文件，运行时不需要 Node.js。

## 使用

从 [GitHub Releases](https://github.com/zyxisme/nypm4tidal/releases/latest) 下载与系统和处理器匹配的单文件程序。Linux 和 Windows 均提供 x86_64 和 arm64 版本。可对照同一版本的 `SHA256SUMS.txt` 校验下载。

例如，在 Linux x86_64 上将程序和校验文件放在同一个目录，执行以下命令。

```bash
sha256sum --check --ignore-missing SHA256SUMS.txt
chmod +x nypm4tidal-linux-x86_64
./nypm4tidal-linux-x86_64 --host 127.0.0.1 --port 3000 --data-dir ./data
```

在 Windows 上直接运行下载的 `.exe` 即可。使用 PowerShell 的 `Get-FileHash` 可查看文件的 SHA256。

打开 [本地播放器](http://127.0.0.1:3000)。未登录时可以浏览推荐、排行榜、分类、歌单、艺人、专辑和搜索结果。地区、订阅、曲目授权与浏览器解码能力都会影响可用内容和实际音质。

**每个服务实例共用一个 TIDAL 账号。** 登录、退出和音乐库操作对所有访问者生效。请使用同一账号完成不同方式的授权。只在可信环境中运行，远程访问前先配置 HTTPS 和访问控制。不要分享授权后的跳转地址或数据目录。

| 登录入口 | 使用方式 |
|---|---|
| TIDAL 官方账号登录 | 先在服务端配置开发者应用和回调地址，再跳转至 TIDAL 授权。此登录本身不提供完整播放权限。 |
| 兼容播放登录 | 扫码或按提示在 TIDAL 输入设备码，授权后页面自动更新。 |
| Hi-Res 登录 | 打开授权页，按登录页说明将回调地址粘贴回本地页面完成 PKCE 流程。 |

可在设置中查看登录状态、单独退出某种授权、设置播放与下载音质。部分音乐库、歌词和个性化功能需要兼容播放或 Hi-Res 授权。

**同一实例的浏览器共用一套设置和播放队列。** 服务端在 `--data-dir` 下的 `settings.json` 保存偏好、音量、播放模式、当前歌曲、队列和进度。刷新页面或换设备打开时会读取最新记录，点击播放后继续。已打开的页面不会被其他设备远程切歌。

升级后，如果服务端尚无记录，首次打开的旧客户端会自动导入原有设置和播放状态。已有服务端记录时以服务端为准。断网启动时使用临时默认设置，仍可播放本机已下载的音乐。保存失败会在页面打开期间重试，关闭页面会丢失尚未同步的更改。

## 功能

- 首页、发现、分类和搜索，支持歌曲、专辑、艺人、歌单与 MV。
- 歌单管理、红心歌曲、收藏专辑和视频、关注艺人。每日推荐取自 My Daily Discovery，私人 FM 取自个人 Mix，心动模式使用歌曲电台或 Mix；新账号可能还没有个性化内容。
- 播放队列、随机和循环、快捷键、系统媒体控制、全屏同步歌词、主题切换和 PWA。音频支持文件及 DASH，MV 使用 HLS。
- 在歌曲菜单、播放栏、歌单或专辑页发起下载。「已下载」默认按专辑展示，也可切换到单曲或艺人。点开专辑可按碟号和曲序播放已下载的歌曲，使用「多选」可整张加入队列或删除。支持搜索、排序和重试。
- 下载保存在当前浏览器的 IndexedDB，不会随服务端账号同步。清理站点数据会删除下载。请只保存获准离线使用的内容。

### 离线播放

先联网用 HTTPS 或本机的 `http://localhost`、`http://127.0.0.1` 打开播放器，等页面加载完成并下载歌曲。之后在**同一浏览器、同一地址**重新打开首页或从桌面图标启动，断网时会进入「已下载」。也可以直接收藏 `/downloads`。从「已下载」点播放时使用本机文件，不受「优先播放已下载的歌曲」开关影响。

普通局域网 HTTP 地址（例如 `http://192.168.x.x:3000`）不能注册 Service Worker。页面已打开时可以播放本机下载，但关掉后不能保证断网重开。切换协议、主机名或端口不会带过去原地址的下载，**不要为了排查问题清除站点数据**。

### 纯文字模式

在「设置 → 外观」选择「纯文字 · 白底黑字」或「纯文字 · 黑底白字」。封面、头像、装饰和 MV 画面不再显示，图标按钮改用文字。设备码登录时可打开验证链接并输入代码。要恢复图片，从右上角「菜单 → 设置」切回自动、浅色或深色，原主题色和歌词背景设置会保留。

### 歌词、翻译和日语注音

点播放栏右侧的「词」进入播放页。右上角的「词」控制原文区域，关掉后只看封面和播放控件。「译」和「音」分别控制译文和日语罗马音，可以同时打开。灰色表示这个版本没有可用的对应行，可以直接换源，不会中断播放。没有时间戳的歌词可以滚动阅读。

在播放页或「设置 → 歌词」选择自动、TIDAL、网易云音乐、QQ 音乐或 LRCLIB。默认自动匹配，优先使用带译文和注音的版本，并在下拉框中标明实际来源。手动选源只查指定服务。翻译与注音取决于歌词源提供的内容，部分歌曲只有原文。

打开歌词或下载歌曲时，自动模式会向第三方歌词源发送歌名和歌手名以查找匹配项。只想使用 TIDAL 时，请将歌词源设为 TIDAL。音频仍由 TIDAL 提供。歌词偏好由同一实例共享，下载时保存的歌词留在当前浏览器中。

## 从源码构建

使用仓库指定的 Rust 工具链、wasm-bindgen CLI 0.2.130、Binaryen 120 和 esbuild 0.25.5。构建 Linux 静态版还需 musl 工具链。

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cargo xtask web
cargo run -p nypm4tidal -- --dist-dir crates/web/dist
```

```bash
# Linux x86_64 单文件静态版
rustup target add x86_64-unknown-linux-musl
cargo xtask dist
./target/x86_64-unknown-linux-musl/release/nypm4tidal --version
```

配置项、反向代理、原生 HTTPS 和 Docker 见[部署说明](docs/deployment.md)。另见 [API 说明](docs/api-support.md) 和[开发指南](agent.md)。

## 许可与致谢

本项目使用 [MIT 许可证](LICENSE)，保留 YesPlayMusic 的版权声明、字体和图标。MV 播放使用 [Shaka Player](https://github.com/shaka-project/shaka-player)（Apache-2.0）。本项目非 TIDAL 官方产品，不提供账号、订阅或音乐内容。
