# nypm4tidal 部署说明

一个实例的所有浏览器共用服务端的 TIDAL 登录。默认只监听本机；若需多账号隔离，请使用独立进程、数据目录和站点来源。**不要把服务直接暴露到公网。** 反向代理需要覆盖整个站点（包括 `/api`），并在允许访问前完成身份验证。

## 1. 运行

```bash
./nypm4tidal --host 127.0.0.1 --port 3000 --data-dir ./data
```

`GET /api/health` 返回服务名、版本和运行状态。该检查不访问上游，不表示账号已经授权。服务启动时会尝试预热匿名目录访问；首次加载需要能连接 TIDAL。

### systemd

将二进制安装到 `/usr/local/bin/nypm4tidal` 后使用以下单元。可选环境文件由管理员单独维护，不提交到源码库。

```ini
[Unit]
Description=nypm4tidal
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/usr/local/bin/nypm4tidal
Environment=NYPMTIDAL_DATA_DIR=/var/lib/nypm4tidal
EnvironmentFile=-/etc/nypm4tidal.env
Restart=on-failure
DynamicUser=true
StateDirectory=nypm4tidal
StateDirectoryMode=0700
UMask=0077

[Install]
WantedBy=multi-user.target
```

### Docker

在 Linux x86_64 上先构建静态版。镜像使用 `scratch`，容器内监听所有接口，示例只发布到宿主机回环地址。

```bash
cargo xtask dist
docker build -t nypm4tidal .
docker run --rm -p 127.0.0.1:3000:3000 -v nypm4tidal-data:/data nypm4tidal
```

## 2. 配置

| 参数 | 环境变量 | 默认值 | 说明 |
|---|---|---|---|
| `--port` | `NYPMTIDAL_PORT` / `PORT` | `3000` | 命令行优先，其次是应用专用变量 |
| `--host` | `NYPMTIDAL_HOST` | `127.0.0.1` | 监听地址 |
| `--data-dir` | `NYPMTIDAL_DATA_DIR` | `./data` | 持久化登录、待完成的授权、客户端设置和播放状态 |
| `--dist-dir` | `NYPMTIDAL_DIST_DIR` | 发布版内嵌 | 开发时从磁盘读取前端 |
| `--tls-cert` | `NYPMTIDAL_TLS_CERT` | 无 | PEM 证书链 |
| `--tls-key` | `NYPMTIDAL_TLS_KEY` | 无 | PEM 私钥，必须与证书同时提供 |

TIDAL 配置通过进程环境变量传入：

- `NYPMTIDAL_COUNTRY_CODE`：匿名目录所用的两位地区代码，默认 `US`。登录后的内容受账号所在地区和权限约束。
- `NYPMTIDAL_CLIENT_ID`、`NYPMTIDAL_CLIENT_SECRET`：在 [TIDAL 开发者平台](https://developer.tidal.com/) 注册的应用配置。未配置 ID 时，官方登录入口提示不可用。
- `NYPMTIDAL_REDIRECT_URI`：官方登录完整回调地址，例如 `https://music.example.com/api/auth/callback`，必须与开发者平台登记的值一致。留空时根据请求的协议和 Host 生成。反向代理部署建议显式设置。
- `NYPMTIDAL_SCOPES`：官方 OAuth 权限，以空格分隔，默认 `collection.read playlists.read search.read user.read`。请按应用获准的权限设置。
- `NYPMTIDAL_LEGACY_CLIENT_ID`、`NYPMTIDAL_LEGACY_CLIENT_SECRET`：设备码登录客户端配置。`NYPMTIDAL_LEGACY_PKCE_CLIENT_ID`、`NYPMTIDAL_LEGACY_PKCE_CLIENT_SECRET`：Hi-Res 登录客户端配置。两者和官方开发者应用是独立的授权方式。
- `RUST_LOG`：日志过滤，默认 `info,reqwest=warn`。

## 3. HTTPS 与反向代理

内置 rustls，支持 ALPN 和 HTTP/2。更新证书后重启进程：

```bash
./nypm4tidal --port 3443 --tls-cert fullchain.pem --tls-key privkey.pem
```

也可以在已有鉴权和 TLS 配置的 Nginx 站点中同源转发。代理应覆盖客户端提供的转发头，不要缓存 `/api` 响应、OAuth 查询参数或带授权信息的媒体地址。

```nginx
location / {
    proxy_pass http://127.0.0.1:3000;
    proxy_set_header Host $http_host;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_buffering off;
}
```

## 4. 数据与升级

- `sessions.json` 和 `pending-logins.json` 包含敏感授权数据。限制目录访问权限，不要将它们放在静态文件目录、版本控制或公开备份中。升级时保留数据目录，替换可执行文件并重启即可。
- 所有客户端共用数据目录中的 `settings.json`，其中包括播放队列和进度。升级后如需导入旧浏览器的偏好，请先用该浏览器从原地址打开新版页面。服务端已有记录时不会再导入。退出账号会保留设置和播放队列。
- 每个浏览器在当前站点的本地存储中缓存偏好，供服务不可达时使用。重连后以服务端为准；清除站点数据会移除这份缓存，也会删除本机下载。
- 离线内容保存在当前来源的 `nypm4tidal` IndexedDB。切换协议、域名或端口后，浏览器不会共享下载。退出服务端账号不会清理本地下载。
- Service Worker 需要 HTTPS 或受信任的本机来源，仅管理应用静态资源，不保存 API 响应。浏览器清理站点数据或存储空间不足仍有可能丢失本地内容。
- 首次访问或升级时，让浏览器联网完成应用外壳安装。代理须原样提供 `/sw.js`、`/` 和带版本参数的 CSS、JS、WASM，保留 `?v=` 查询参数。导航连接失败、超时或收到 5xx 时回退到已安装的外壳；首页转到已下载，直接访问下载分组则保留原链接。401、403、404 不会被替换为离线页面。

### 用命令更新 systemd 服务

适用于上面的 systemd 部署，程序路径为 `/usr/local/bin/nypm4tidal`，健康检查地址为 `http://127.0.0.1:3000/api/health`。在服务器上以 root 执行，需要 Python 3.9 或更高版本、curl 和 runuser。

```bash
# 首次安装更新命令时，在项目根目录执行一次
install -m 0755 scripts/update.py /usr/local/bin/nypm4tidal-update

# 日常使用时按需选择一条
nypm4tidal-update --check    # 查看当前版本和最新正式版
nypm4tidal-update            # 更新至 GitHub 最新正式版
nypm4tidal-update v0.2.0     # 指定版本，可降级
nypm4tidal-update --rollback # 离线切换回上一次成功更新前的版本
```

同版本会跳过重启。更新命令先核对发布包的 SHA256，再替换程序并重启服务。如果重启失败或健康检查未返回目标版本，脚本会恢复原程序并重新启动。首次成功切换后，上一版程序保存在 `/usr/local/bin/.nypm4tidal.previous`。更新和回退都只替换程序，保留服务配置和数据目录，无法回退数据格式变更。
