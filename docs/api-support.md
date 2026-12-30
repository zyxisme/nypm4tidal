# nypm4tidal API

下表路径相对于 `/api`。未标注方法的请求为 GET；POST 使用 `application/x-www-form-urlencoded` 和请求头 `x-nypm4tidal: 1`。此标记不是访问凭据，部署者仍需保护整个站点。普通成功响应直接返回 JSON 模型；业务错误使用对应 HTTP 状态和 `{"code":"…","message":"…"}`。未知路径返回 404，需要登录而没有相应授权时返回 401。重定向、媒体和 HLS 不使用 JSON 包装。

登录、待授权记录或退出状态写入失败时，接口返回 HTTP 500（`session_storage_error`）。退出时内存状态仍会清除，但重启可能恢复旧记录；请检查数据目录的可写性和服务端日志。

## 服务与授权

| 路径 | 参数与用途 |
|---|---|
| `/health` | 运行状态、服务名、版本 |
| `/config` | 地区、官方应用是否配置、支持的登录方式 |
| `/settings` | 实例共享的 `settings`、`player` 和 `initialized`，首次读取返回默认值且不写盘 |
| `POST /settings` | 表单字段 `settings`、`player`、`progress` 至少提供一个，字段值为 JSON 字符串 |
| `/account` | 当前用户、`loggedIn`、`logins`、`canPlay` 等；登录成功不等于具备播放权限 |
| `/auth/login`、`/auth/callback` | 官方应用授权跳转与回调，浏览器完成跳转 |
| `POST /auth/device/start` | 创建设备码授权，返回流程 ID、验证地址、有效期和轮询间隔 |
| `/auth/device/poll` | `id`；按服务端返回的间隔轮询，处理 `pending`、`slowDown`、`denied`、`expired`、`done` |
| `POST /auth/hires/start`、`POST /auth/hires/complete` | 创建 PKCE 授权流程；完成时提交 `id`、`redirectUrl` |
| `POST /auth/logout` | `login` 可为 `official`、`device` 或 `hires`，省略则退出所有方式 |

授权持久化在服务端。不要把回调地址、设备码、令牌或带签名的媒体地址写入日志。多浏览器访问同一实例时共享用户与音乐库。

## 客户端设置和播放状态

服务端在数据目录的 `settings.json` 中保存一份实例级记录。读写沿用上述请求标记和响应规则，不需要 TIDAL 登录。具体字段见 [共享模型](../crates/shared/src/preferences.rs)。

- `settings` 只提交改动的字段，如 `{"appearance":"dark","musicQuality":"lossless"}`。不同浏览器的独立修改会合并。
- `appearance` 可选 `auto`、`light`、`dark`、`text-light`（纯文字白底黑字）、`text-dark`（纯文字黑底白字）。
- `lyricSourcePriority` 是 `tidal`、`netease`、`qq`、`lrclib` 的有序数组，默认依次如上，四项各出现一次。旧 `lyricSource` 的具体来源移到第一位，`auto` 使用默认顺序。`showLyrics`、`showLyricsTranslation`、`showLyricsRomaji` 默认均为 `true`，隐藏歌词不改变翻译和注音偏好。
- `player` 替换播放队列快照，包括当前歌曲、队列位置、插队歌曲和播放模式。加载中、正在播放等临时状态不会持久化。
- `progress` 传 `{"id":7,"time":12.5,"duration":180}`，单位为秒。仅更新当前曲目 ID 匹配的进度。前端在播放进度变化约 10 秒、暂停和离开页面时保存进度。
- 普通写入成功返回 `saved: true`；提交 `settings` 时还返回服务端合并后的完整 `settings`，不含播放队列。旧版数据迁移另传 `initialize=true`，仅在尚无记录时写入，返回与读取接口相同的完整状态。
- 浏览器单独缓存校验通过的设置，不缓存接口响应。服务不可达时使用本机设置，恢复连接后先重新读取服务端设置，替换页面和缓存中的偏好。离线修改不参与迁移或回写。
- 下载文件、离线封面、歌词与下载任务仍留在浏览器。服务端不会接收下载文件或同步下载清单。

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

- `/lyric?id=…&source=auto` 使用 TIDAL 曲目 ID。可选 `auto`、`tidal`、`netease`、`qq`、`lrclib`。省略 `source` 时兼容旧客户端，仅查 TIDAL。未知来源返回 HTTP 400。
  - 指定具体来源时只查询该来源。`auto` 按实例设置的优先级串行查询，每个来源最多等待 8 秒；找到有可解析原文的版本即停止，不按附加内容打分。第三方匹配要求歌名和首位歌手名一致（忽略标点、大小写和空格），已知时长时允许 4 秒误差。手动选择时不会混入其他来源。
  - 返回实际来源 `source`、原文 `lrc`、翻译 `tlyric` 和罗马音 `romalrc`。后三项可为 `null`，有内容时使用 `{"lyric":"…"}`。前端按时间戳对齐，允许 100 毫秒差异。无时间戳的文本仅在行数相同时按行匹配。

下载与补下使用同一接口，按具体来源并发请求，不把自动模式当作第五个来源。下载时各来源与其他可选资料共用 10 秒时限，已返回的可用版本随音频和元数据一起提交。补下时逐首检查本地下载，只查询缺失来源，合并前在写事务内重新检查音频键、元数据键和已有歌词；没有来源标记的旧记录按 TIDAL 处理。播放页按设置顺序逐个查找具体来源，优先本地时先查该来源的已下载版本，未命中再请求该来源。无匹配、原文不可用、请求失败或超时则继续，离线只查本地。
- `/playback?id=…&quality=high`：`low`、`high`、`lossless`、`hires`。返回 `kind=file` 或 `kind=dash`，以响应中的实际音质和容器信息为准。`audioQuality` 为返回档位；有数据时 `bitDepth` 表示位深、`sampleRate` 表示采样率（Hz）。
- `/video/url?id=…`：视频播放入口。`/video/hls` 与 `/media` 用于浏览器同源读取服务返回的媒体地址，不是通用代理。

模型定义见 [`crates/shared/src/lib.rs`](../crates/shared/src/lib.rs)，路由注册见 [`crates/server/src/main.rs`](../crates/server/src/main.rs)。实际可用性受地区、授权范围、订阅、内容和上游服务影响。
