# nypm4tidal API

下表路径相对于 `/api`。未标注方法的请求为 GET；POST 使用 `application/x-www-form-urlencoded` 和请求头 `x-nypm4tidal: 1`。此标记不是访问凭据，部署者仍需保护整个站点。普通成功响应直接返回 JSON 模型；业务错误使用对应 HTTP 状态和 `{"code":"…","message":"…"}`。未知路径返回 404，需要登录而没有相应授权时返回 401。重定向、媒体和 HLS 不使用 JSON 包装。

## 服务与授权

| 路径 | 参数与用途 |
|---|---|
| `/health` | 运行状态、服务名、版本 |
| `/config` | 地区、官方应用是否配置、支持的登录方式 |
| `/account` | 当前用户、`loggedIn`、`logins`、`canPlay` 等；登录成功不等于具备播放权限 |
| `/auth/login`、`/auth/callback` | 官方应用授权跳转与回调，浏览器完成跳转 |
| `POST /auth/device/start` | 创建设备码授权，返回流程 ID、验证地址、有效期和轮询间隔 |
| `/auth/device/poll` | `id`；按服务端返回的间隔轮询，处理 `pending`、`slowDown`、`denied`、`expired`、`done` |
| `POST /auth/hires/start`、`POST /auth/hires/complete` | 创建 PKCE 授权流程；完成时提交 `id`、`redirectUrl` |
| `POST /auth/logout` | `login` 可为 `official`、`device` 或 `hires`，省略则退出所有方式 |

授权持久化在服务端。不要把回调地址、设备码、令牌或带签名的媒体地址写入日志。多浏览器访问同一实例时共享用户与音乐库。

## 目录、发现和个性化

列表使用 `limit`、`offset` 分页。歌曲、专辑、艺人和视频 ID 为数字；歌单 UUID 和 Mix ID 按字符串处理。不同类型的条目由 `shared::PageItem` 区分。`ItemsPage` 的 `loadedItems` 表示本页实际消耗的源条目数。官方收藏中部分条目可能暂时无法读取详情，即使返回的 `items` 为空，也应按 `offset + loadedItems` 判断是否还有下一页。

| 路径 | 参数与用途 |
|---|---|
| `/search` | `keywords`、`kind=track\|album\|artist\|playlist\|video`，支持分页 |
| `/track`、`/album`、`/artist`、`/video` | `id`，详情 |
| `/tracks` | `ids`，逗号分隔，最多 500 首 |
| `/track/radio`、`/track/mix`、`/artist/radio` | `id`，电台或关联 Mix |
| `/artist/albums`、`/artist/top-tracks`、`/artist/videos`、`/artist/similar` | `id`，专辑可附加 `filter` |
| `/playlist`、`/playlist/items` | `id`，歌单信息和分页内容，保留条目位置 |
| `/mixes`、`/mix`、`/mix/items` | 个人 Mix 列表；后两项传 `id` |
| `/page` | `name` 必须含 `pages/` 前缀，如 `pages/home`、`pages/explore_top_music` |
| `/page/data` | `path` 来自页面模块，支持分页 |
| `/explore/links` | 分类分组，每组包含 `title` 和 `links` |

## 音乐库与歌单

| 路径 | 参数与用途 |
|---|---|
| `/liked/ids` | 各类收藏 ID |
| `/liked`、`/user/playlists` | 分页收藏（传 `kind`）或用户歌单 |
| `POST /like` | `kind`、`id`、`like=true\|false`，类型同搜索 |
| `POST /playlist/create` | `name`，可选 `description`、`trackIds` |
| `POST /playlist/delete` | `id` |
| `POST /playlist/tracks` | `id`、`trackIds`，可选 `toIndex` |
| `POST /playlist/tracks/remove` | `id`、`index`、`trackId`。每次删除一首，使用曲目返回的原始位置和曲目 ID |

歌单详情的 `loadedItems` 包含首屏的歌曲和视频，后续请求从该位置继续。`index` 从 0 开始，包含视频占用的位置。筛选和翻页后仍应传原始位置。添加或删除时，服务端读取当前歌单版本并发起条件写入。删除目标已变化或上游条件检查失败时返回 HTTP 409（`conflict`），请刷新歌单并重新选择。缺少版本信息时返回 HTTP 502，不执行写入。

## 播放相关

- `/lyric?id=…`：歌词，可能没有同步时间或内容。
- `/playback?id=…&quality=high`：`low`、`high`、`lossless`、`hires`。返回 `kind=file` 或 `kind=dash`，以响应中的实际音质和容器信息为准。
- `/video/url?id=…`：视频播放入口。`/video/hls` 与 `/media` 用于浏览器同源读取服务返回的媒体地址，不是通用代理。

模型定义见 [`crates/shared/src/lib.rs`](../crates/shared/src/lib.rs)，路由注册见 [`crates/server/src/main.rs`](../crates/server/src/main.rs)。实际可用性受地区、授权范围、订阅、内容和上游服务影响。
