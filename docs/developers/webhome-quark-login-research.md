# WebHome 夸克扫码登录与分享链解析 —— 研发简报

> 来源：牛二猫源 bundle（`~/workspace/tmp/niuer/index.js`，6.6 MB，已压缩；夸克客户端类 `Hd`、夸克服务商类 `YH`、扫码登录任务管理类 `Mte`、配置中心路由 `K0t`，均已逐段提取并解码核对）。
> 目标：HGhub 宿主自己实现 WebHome 网盘登录与播放，不依赖猫源。已实现的设置页手动贴 token（`hpp/src/webhome_pan.rs`，见 `cat-source.md` §8.6）是过渡方案；本简报是扫码登录版的依据。
> 约束：本文只记录结构与端点名，不含任何凭证值；不复制 bundle 代码，只描述行为。

---

## 1. 总览：两条链路

| 链路 | 入口 | 是否需要登录 |
| --- | --- | --- |
| 扫码登录（本节 §2） | 配置中心 → 夸克 → 扫码登录 | —（这就是登录本身） |
| 分享链解析（§3） | WebHome 页点夸克分享链播放 | 浏览文件列表不需要 cookie；**转存/取播放地址必须有 cookie** |

关键结论先行：

- 扫码登录是 4 个 GET，逻辑很简单，宿主完全可以自己做。
- 播放必须先把分享文件**转存一份到用户自己的夸克盘**（临时目录 `Wexfnw`），再对自己盘里的 fid 取转码/下载地址，取到地址后立即删掉转存件。转存件在用户盘里占空间，但只存几十秒（崩溃残留由每日清理兜底）。
- 原画模式走宿主回环代理（播放器不直接碰 cookie）；极速模式直接播转码地址，附带播放头。

---

## 2. 夸克扫码登录流程（`Mte` 类 + `startQuark` / `pollQuark`）

### 2.1 任务生命周期

- 任务存在内存 `Map` 里（`td`），字段：`id`（UUID）、`provider`、`createdAt`、`requestId`、`token`。
- **有效期 `C0t = 300_000 ms（5 分钟）`**：`poll` 时 `Date.now() - createdAt > 300000` 即过期，删任务并返回过期。
- 页面轮询间隔 **1500 ms**（`setInterval(() => pollLogin(), 1500)`），首次立即 poll 一次。
- 状态值：`waiting`（等扫码）、`success`（终态）、`expired`（终态）、`error`（终态）。响应形状：
  - 等待：`{code:0, status:"waiting", msg:"等待夸克 App 扫码确认"}`
  - 成功：`{code:0, terminal:true, status:"success", msg:"夸克 Cookie 已成功配置"}`
  - 过期：`{code:0, terminal:true, status:"expired", msg:"二维码已过期，请重新生成"}`
  - 任务不存在：`{code:1, terminal:true, status:"error", msg:"登录任务不存在或已结束"}`
- `cancel(taskId)`：删任务，`{code:0, msg:"已取消登录"}`。

### 2.2 第 1 步：取二维码参数

- 方法：`GET`
- URL：`https://uop.quark.cn/cas/ajax/getTokenForQrcodeLogin?pr=ucpro&fr=pc&sys=win32&client_id=386&v=1.2&request_id=<UUID>`
  - `request_id` 是宿主生成的随机 UUID（每次新建任务都换）。
- 请求头：只有 `User-Agent`（见 §2.5）。
- 超时：15 秒。
- 取值：`data.data.members.token`（空即报错“夸克二维码参数获取失败”）。
- 二维码内容（`qrUrl`，直接当二维码的码值用）：
  `https://su.quark.cn/4_eMHBJ?token=<urlencoded token>&client_id=386&sch=pckk@other_ch&sve=3.1.8&ssb=weblogin&uc_param_str=&uc_biz_str=S:custom|OPT:SAREA@0|OPT:IMMERSIVE@1|OPT:BACK_BTN_STYLE@0`
- 二维码图片：bundle 在服务端用 `qrcode` 包生成：`toDataURL(qrUrl, {width:300, margin:1})` → PNG data URL。宿主不需要照搬——前端拿到 `qrUrl` 后自己画码即可（iOS 可用 `CIFilter("CIQRCodeGenerator")`，或 Rust 端用二维码 crate 出 PNG）。
- 提示文案：`请使用夸克 App 扫码确认`——**必须用夸克手机 App 扫码**，不是微信/系统相机。

### 2.3 第 2 步：轮询扫码状态

- 方法：`GET`
- URL：`https://uop.quark.cn/cas/ajax/getServiceTicketByQrcodeToken?pr=ucpro&fr=pc&sys=win32&client_id=386&v=1.2&request_id=<第1步的requestId>&token=<第1步的token>`
- 请求头：`User-Agent`；超时 15 秒；**不论 HTTP 状态都接受**（`validateStatus: () => true`）。
- 判定：`String(data.message).includes("ok")` 为假 → 继续等（返回 waiting）；为真但 `data.data.members.service_ticket` 为空 → 也继续等。
- 注意：这里不是用固定状态码判断，而是看 `message` 文本含不含 `ok`。

### 2.4 第 3 步：换取 Cookie 并落盘

1. `GET https://pan.quark.cn/desktop/account/login?pr=ucpro&fr=pc&sys=win32&st=<service_ticket>`（UA 头，15 秒）
   - 取 `data.data.pus` 与 `data.data.uid`；任一为空即报错“夸克登录换取 Cookie 失败”。
   - 拼出基础 cookie：`__pus=<pus>;__uid=<uid>`。
2. `GET https://drive-pc.quark.cn/1/clouddrive/auth/pc/flush?pr=ucpro&fr=pc&sys=win32&ve=3.1.8`
   - 请求头：`User-Agent` + `Referer: https://pan.quark.cn/` + `Cookie: <第1步拼出的cookie>`；15 秒；不论状态都接受。
   - 取响应头 `set-cookie`，与基础 cookie **按名合并**（同名以新值为准，见 `N0t`）：解析每条 `Set-Cookie` 的第一个 `name=value` 分段，写入有序 Map 再拼回 `name=value; name=value`。
   - 合并后的完整 cookie 即最终要存的值。
3. 存入凭据库（见 §5），删登录任务，返回成功。

### 2.5 公共请求参数

- **User-Agent（全流程统一，夸克 PC 客户端指纹，必须照抄）**：
  `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) quark-cloud-drive/2.5.20 Chrome/100.0.4896.160 Electron/18.3.5.4-b478491100 Safari/537.36 Channel/pckk_other_ch`
- 固定查询参数：`pr=ucpro&fr=pc&sys=win32`，`client_id=386`（仅登录接口）。
- HTTP 客户端（bundle 内 `M0`，axios）：keep-alive agent；**`rejectUnauthorized: false`（不验 TLS 证书）**；DNS 优先 IPv4；默认超时 10 秒，登录/解析调用各写 15 秒。
  - ⚠️ 宿主**不要照抄 `rejectUnauthorized: false`**，先用系统默认证书校验；只有真机实测证明夸克证书链在 iOS 上有问题时再放宽。
- 登录接口的 `validateStatus` 是全接受（不抛错、自己看 body）；解析接口见 §3.5。

### 2.6 Cookie 有效性与刷新（`Hd.checkCookie` / `refreshCookie`）

- **有效性探测**：`GET https://drive-pc.quark.cn/1/clouddrive/file/sort?pr=ucpro&fr=pc&uc_param_str=`，参数 `{pdir_fid:0, _page:1, _size:1, _fetch_total:1, _fetch_sub_dirs:0, _sort:"file_type:asc,updated_at:desc"}`；`data.list` 是数组即有效。
- **刷新**：`GET` 上述 `auth/pc/flush`，带当前 cookie；把响应的 `set-cookie` 合并进当前 cookie（同 `N0t` 逻辑）。注意：**刷新结果只留在内存（`runtimeCookie`），不写回凭据库**——bundle 只在扫码登录成功那一刻写库。宿主实现时建议：刷新后若 cookie 变了就写回，避免每次启动都用旧 cookie。
- **失效判定**：HTTP 401/403，或响应体含 `"code":401` / `"code":403`，或文本同时含 `cookie` 与 `失效` → 报错“夸克 Cookie 已失效，请重新登录”。
- **空间不足判定**：`code === 32003`，或 message 含 `quota` / `空间` / `容量`。
- bundle 在每次取播放地址前都会先 `refreshCookie()`（见 §3.4）。

---

## 3. 分享链解析流程（宿主侧，不走猫源）

### 3.1 入口与 ID 提取

- 分享链正则：`/pan\.quark\.cn\/s\/([A-Za-z0-9]+)/i` → `shareId` 为第 1 组。
- **提取码注意（重要）**：推送站解析用的 `$x0` 只取 `shareId`，`passCode` 恒为空字符串——**带提取码的夸克分享链走这条路会失败**。bundle 里另一处（每日转存用的 `fTr`）才正确提取提取码：
  - 先试 URL 参数：`/(?:\?|&)(?:pwd|passcode)=([A-Za-z0-9_-]+)/i`（与 bundle 的字符类写法等价，匹配 `?pwd=` 或 `&passcode=`）
  - 再试文本：`/(?:提取码|访问码|密码)\s*[:：=]?\s*([A-Za-z0-9_-]{4,8})/i`
  - 宿主实现必须用 `fTr` 的做法（从 URL 的 `?pwd=` 取码），不要抄 `$x0`。
  - 与之对应：宿主现有的 `pan.play` 收到 `password` 时拼 `?pwd=` 的做法（159 修法）与这条提取规则是一致的。

### 3.2 第 1 步：取 stoken（不需要 cookie）

- 方法：`POST`
- URL：`https://drive.quark.cn/1/clouddrive/share/sharepage/token?pr=ucpro&fr=pc`
- 请求头：`User-Agent` + `Content-Type: application/json;charset=UTF-8` + `Referer: https://pan.quark.cn/` + `Origin: https://pan.quark.cn`（见 §3.5 的 `headers()`）。
- Body（JSON）：`{pwd_id: <shareId>, passcode: <提取码，可空字符串>}`
- 取值：`data.stoken`；空即报错（分享已失效/被删）。
- **不需要 cookie**（`requireCookie: false`）。

### 3.3 第 2 步：列分享文件（不需要 cookie）

- 方法：`GET`
- URL：`https://drive.quark.cn/1/clouddrive/share/sharepage/detail?pr=ucpro&fr=pc`
- 参数：`{pwd_id: <shareId>, stoken, pdir_fid: <目录fid，根为 "0">, force: 0, _page, _size: 100, _fetch_banner: 1, _fetch_share: 1, _fetch_total: 1, _sort: "file_type:asc,file_name:asc"}`
- 取值：`data.list`（无 `list` 即报错“夸克分享详情解析失败”）；`data.share.first_fid`（首个目录 fid，用于逐层探）。
- 递归：`collectFiles` 最多 **3 层**（`maxDepth: 3`）、每层最多 **20 页**（`maxPage: 20`）、每页 100 条；目录由 `file === false` 识别（`file === true` 是文件）；已访问目录用 Set 去重。
- 文件映射（`n6e`）：`{fid, shareFidToken: share_fid_token, name: file_name（去 `#`、空格等特殊字符）, size, category: obj_category, formatType: format_type, file, path}`。
- 可播放判定（`dBt`，用于递归收集）：是文件，且 `category === "video"` 或 `"audio"`，或 `format_type === "application/octet-stream"`，或扩展名在 `[.mp4, .mkv, .mov, .ts, .m3u8, .avi, .flv, .iso, .mp3, .flac, .aac, .m4a]` 内；另有一个名字黑名单检查（`b7`，未深挖——疑似过滤样片/预告类名字，宿主可先不实现）。
- 分页终止（`Sv`）：返回条数 < 每页数即停；或已知 `total` 且 `page*size >= total` 即停。

### 3.4 第 3 步：转存 → 取地址 → 删转存件（必须有 cookie）

这是播放的核心，全程在 `loadPlayLinks` / `createPlayLinks` 里：

1. **先 `requireCookie` + `refreshCookie()`**（见 §2.6）。
2. **找/建临时目录** `ensureSaveDir()`：
   - `GET` 文件列表（`file/sort`，`pdir_fid: 0`，逐页找 `file_name === "Wexfnw"` 的目录）→ 有则用它的 `fid`；
   - 没有则 `POST https://drive-pc.quark.cn/1/clouddrive/file?pr=ucpro&fr=pc&uc_param_str=`，Body `{pdir_fid:"0", file_name:"Wexfnw", dir_path:"", dir_init_lock:false}` → 取 `data.fid`。
   - 目录名 `Wexfnw` 是写死的（`nr.saveDirName`）。
3. **转存** `saveFile`：
   - 方法：`POST`；URL：`https://drive-pc.quark.cn/1/clouddrive/share/sharepage/save?pr=ucpro&fr=pc`
   - Body：`{fid_list:[<分享文件fid>], fid_token_list:[<shareFidToken>], pdir_fid:"0", to_pdir_fid:<Wexfnw的fid>, pwd_id:<shareId>, stoken}`
   - 取值：`data.task_id`；空即报错“夸克转存失败：没有返回 task_id”。
   - ⚠️ **是的，转存就是把文件复制一份到用户自己的夸克盘里**（`to_pdir_fid` 是用户盘内的目录）。转存件在用户盘里占空间，直到第 5 步删掉。
4. **等转存完成** `querySaveFid(task_id)`：`GET https://drive-pc.quark.cn/1/clouddrive/task?pr=ucpro&fr=pc`，参数 `{retry_index: n, task_id}`，最多 **20 次、每 500 ms**；取 `data.save_as.save_as_top_fids[0]`（转存后文件在用户盘里的 fid）；超时报错“夸克转存任务超时，未获得文件 ID”。
5. **取播放地址** `waitPlayLinksReady(saveFid)`：最多 **6 轮、每轮间隔 600 ms**，每轮并行调下面两项，任一有值即返回：
   - **转码地址** `getBestPlayUrl(fid)`：`POST https://drive-pc.quark.cn/1/clouddrive/file/v2/play?pr=ucpro&fr=pc`，Body `{fid, resolutions:"normal,low,high,super,2k,4k", supports:"fmp4,m3u8"}`；取 `data.video_list[]`，每项 `{resolution, video_info:{url}}`，按 `4k > 2k > super > high > normal > low` 优先取第一个有 `video_info.url` 的，找不到则取任意有 url 的。
   - **下载地址** `getDownloadUrl(fid)`：
     - 先 `GET https://drive-pc.quark.cn/1/clouddrive/member?pr=ucpro&fr=pc&sys=win32&fetch_subscribe=true&fetch_identity=true&_ch=home&ve=3.8.1` 取 `data.member_type`（见 §5）。
     - 若 `member_type !== "SUPER_VIP"`，先试**社交加速下载**（`getSocialDownloadUrl`）：`POST conv/list` 取首个 `conversation_id` → `POST conv/msg/batch_send` 发一条带 `file_list:[{fid, content:"CatVod.mp4", ...}]` 的消息 → `GET conv/info` 取 `new_msg.store_msg_id` → `POST conv/file/acquire_dl_token` 取 `token` → `POST downloadUrl {fids:[fid], speedup_session:"", token}` 取 `data[0].download_url`。任一步失败即回落普通下载。
     - 普通下载：`POST https://drive-pc.quark.cn/1/clouddrive/file/download?pr=ucpro&fr=pc`，Body `{fids:[fid]}` → 取 `data[0].download_url`；空即报错“夸克下载地址为空”。
   - 两项都空 6 轮后返回空，调用方报错“夸克播放地址为空”。
6. **删转存件**（`finally`，无论成功失败都执行）：`POST https://drive-pc.quark.cn/1/clouddrive/file/delete?pr=ucpro&fr=pc`，Body `{action_type:2, filelist:[<saveFid>], exclude_fids:[]}`；失败只记日志不抛错。
7. 返回 `{playUrl, downUrl, headers}`（`headers` 见 §3.6）。整体超时 **35 秒**（`playResolveTimeoutMs: 35000`）；结果有缓存（键 `shareId:fid`，容量 2048 条）与进行中去重（同一键并发只跑一份）。

### 3.5 播放模式：原画走代理，极速走直链

`YH.resolvePlay` 的决策（`mode` 为 `original` 即原画；`speed` 即极速）：

- **原画（`mode === "original"`）且有 `downUrl`** → 走**回环代理**：
  - 生成会话 `{url: downUrl, headers, threads, chunkKB, createdAt}`，`sessionId = randomUUID()`，存内存 Map。
  - 返回给播放器的 URL：`{baseUrl}/proxy/quark/<sessionId>?pst=<base64url(JSON{url,headers,threads,chunkKB,retries,retryDelay,createdAt})>`。`pst` 参数让代理在服务重启后仍能从 URL 本身恢复会话。
  - 返回的 `headers` 为空对象（代理服务端自己加头）；`proxy: true`。
  - 代理拉流是**多线程分片**（`ml`）：分片大小 `max(64, chunkKB) KB`，并发 `max(1, threads)`；线程数/分片大小由会员类型定：`NORMAL`/`VIP` → 32 线程 / 64 KB，`SUPER_VIP` → 16 线程 / 256 KB（`proxyThread` / `proxyChunk`；注意这个方向与直觉相反，照抄即可）。
  - 会话找不到时代理回 404 `{error: "quark proxy session expired"}`，并提示“播放代理已过期，请重新选择影片播放”。
- **极速（`mode === "speed"`）或无 `downUrl`** → 直接用 `playUrl`（转码地址），附带 `headers`（见 §3.6）；`proxy: false`。
- `format`：文件名含 `.iso` → `"video/x-iso"`，否则空字符串。
- 播放器收到的最终形态（`PG.player` → `panService.play`）：`{parse:0, url, header, format}`。

> 宿主侧注意：HGhub 已有等价能力——`hpp/src/media.rs` 的 `prepare_direct(url, headers)` 会把 URL + 请求头（含 Cookie）存在服务端回环会话里，播放器播回环地址，宿主按 Range 取流。也就是说**宿主不需要照搬 bundle 的多线程分片代理**：原画与极速两种地址都可以直接进 `prepare_direct`（回环取流时按需带上 UA + Cookie + Referer）。只有一点要验证：转码/下载地址本身是不是有时效的签名地址（见 §7 第 2 条）。

### 3.6 各类请求头

- **API 请求头**（`headers()`，除登录接口外的全部 API 调用）：`{User-Agent: <§2.5 的 UA>, Cookie: <当前cookie>, Content-Type: "application/json;charset=UTF-8", Referer: "https://pan.quark.cn/", Origin: "https://pan.quark.cn"}`。
- **播放头**（`playHeaders()`，随播放地址返回）：`{User-Agent: <同上>, Cookie: <当前cookie>, Referer: "https://pan.quark.cn/"}`（无 `Origin`、无 `Content-Type`）。
- 登录接口只带 `User-Agent`（第 1、2 步），第 3 步的 flush 另带 `Referer` + `Cookie`。

---

## 4. 配置中心要抄成什么样（`K0t` 路由 + 页面）

用户给的截图/录像就是这套页面（猫源服务自带的 Fastify 服务，截图里地址 `127.0.0.1:60913`，端口是服务启动时定的，bundle 里无硬编码）。宿主不需要复刻 HTML（那是猫源服务的页面），但要复刻**结构与接口**：

### 4.1 页面结构

- 顶部：`配置中心`，副标题“登录状态已检测 · 本地配置 N 字节”；一个地址 pill（`127.0.0.1:端口`）。
- 四个 Tab：**网盘登录**（默认选中）/ 站源设置 / 综合设置 / 备份数据。
- 网盘登录 Tab：标题 + 副标题“Cookie、TV Token 和短信登录状态” + `刷新状态` 按钮；下方每网盘一张卡（夸克、百度、UC、115、123、189、移动、光鸭、迅雷……）。
- 每张网盘卡：名字 + 右侧状态徽标（如 `已登录 SUPER_VIP` / `未配置` / `已失效`）+ 字段行（`夸克 Cookie` 等）+ 底部按钮组：`保存`（金色）/ `清除`（红色）/ `扫码登录`（蓝色）/ `<网盘>注册`（绿色，外链到官网注册页）。
- 点 `扫码登录` 弹对话框（截图里百度那张）：标题网盘名、状态行（`未配置` / `百度 Cookie`）、二维码图片区、底部 `保存` / `清除` / `扫码登录` / `百度注册`。

### 4.2 页面调的接口（Fastify 路由，`K0t`）

| 方法与路径 | 作用 | 请求 / 返回 |
| --- | --- | --- |
| `GET /website` | 配置中心 HTML 页 | `text/html; charset=utf-8` |
| `GET /website/api/status` | 全部状态 | `{code:0, data:{providers:{quark:{...}, ...}, showTranscode, autoDanmaku, proxyMode, smartProxyLog, panPriority, providerNames, remoteWex, backup:{webdav}, dbSize}}` |
| `GET /website/api/credentials` | 全部凭据（备份用） | `{code:0, data:{quark:{cookie}, uc:{cookie,token,...}, ...}}`——**返回凭证原文，宿主不要抄这个接口** |
| `POST /website/api/login/start` | 开始扫码 | Body `{provider}` → `{code:0, taskId, status:"waiting", msg, qrUrl, qrImage}` |
| `POST /website/api/login/poll` | 轮询 | Body `{provider, taskId}` → waiting / success / expired / error（§2.1） |
| `POST /website/api/login/cancel` | 取消 | Body `{taskId}` → `{code:0, msg:"已取消登录"}` |
| `PUT /website/api/credential/:provider/:field` | 手动保存字段 | Body `{value}` → `{code:0, msg:"已保存"}` |
| `DELETE /website/api/credential/:provider/:field` | 清除字段 | → `{code:0, msg:"已清除"}` |
| `GET/PUT/DELETE /website/api/sites` | 站源设置 Tab | 站源列表的读/写/重置 |
| 其它 | 各网盘专属（115 cookie、123 账号、189 账号/短信、移动短信、Bili 扫码、光鸭 token/短信、蜗牛验证等） | 与夸克无关，先只做夸克时不用 |

### 4.3 状态徽标的算法（`VEr`，夸克）

返回 `{configured, login, state, label}`（`Zn`）：

- 无 cookie：`{configured:false, login:false, state:"未配置", label:"夸克 Cookie"}`
- 有 cookie 且 `checkCookie()` 通过：`{configured:true, login:true, state:"已登录 <member_type>"（member_type 为空时就是"已登录"）, label:"夸克 Cookie"}`
- 有 cookie 但探测失败：`{configured:true, login:false, state:"已失效", label:"夸克 Cookie"}`

> 截图里徽标写的是 `已登录 EXP_SVIP`——`member_type` 是服务端原样返回的，bundle 里只出现过 `SUPER_VIP` / `VIP` / `NORMAL` 三个值，`EXP_SVIP` 不在 bundle 里。按 `VEr` 的写法，`EXP_SVIP` 只能是会员接口当时返回的值（推测是“过期的 SVIP”），显示时原样拼在“已登录 ”后面。宿主照此实现即可（原样显示，不翻译）。

---

## 5. 宿主须持久化的数据（每网盘一份，夸克先行）

bundle 的凭据路径表（`nTt`，键 → 库内路径）：

- 夸克：`cookie → /pan/quark/cookie`；另有 `/dailyTransfer/quark/date`（每日转存的日期标记）、`/dailyTransfer/quark/clearMarker`（清理标记）。
- 预留其它盘（同表结构，以后加盘时照抄）：UC（cookie / token / refreshtoken / deviceId / ut）、百度（cookie）、115、123、189、移动、光鸭、迅雷等。

宿主侧建议的存储形状（以现有 `webhome-pan-tokens.json` 为底扩展，每网盘一个对象）：

| 字段 | 夸克 | 说明 |
| --- | --- | --- |
| `cookie` | `__pus=…;__uid=…`（+ 合并后的其它名值对） | 唯一必需的登录态；扫码成功时写，手动粘贴时写 |
| `member_type` | `SUPER_VIP` / `VIP` / `NORMAL` / … | 登录后调会员接口取一次并缓存；决定下载走社交加速还是普通、代理线程数/分片大小 |
| `checked_at` | 时间戳 | 上次 `checkCookie()` 探测的时间；状态徽标过期时可提示重新探测 |
| `save_dir_id` | `Wexfnw` 目录的 fid（可选） | 可缓存避免每次找目录；找不到时重新发现/创建 |
| `daily_date` | `YYYYMMDD`（可选） | 每日转存功能的日期标记；只做播放可不实现 |

通用形状（以后加盘）：`{provider, cookie?, token?, refresh_token?, device_id?, member_type?, checked_at?}`。**token 值永不记日志、不经 IPC 返回、不随备份/诊断外发**（与 `cat-source.md` §2.8 的凭证规则一致）。

另外注意：bundle 还有一个**每日转存**后台任务（`ytt`，每天一次：从远端/本地地址池挑一条夸克分享链，用 `fTr` 解析，`savePermanently` 永久转存一个视频到 `Wexfnw`，记日期标记；另有 `cleanupRootDirectories` 清理根目录下 `["0000temp","tvtemp","Aowu","temptv","moyu","Quarktemp"]` 这些历史临时目录，`cleanupExpiredDailyFiles` 删 `Wexfnw` 里超过 24 小时的视频）。这与“配置中心 + 播放”无关，**第一版不做**；但 `Wexfnw` 目录名与 24 小时清理逻辑是播放链的附带品，实现播放时应一并带上（播放用的转存件删不掉时由它兜底）。

---

## 6. 实现位置建议：Rust（hpp crate）

**推荐：Rust 侧实现，复用现有 `wreq` 客户端与 `prepare_direct` 回环取流；不要放 Node 边车。**

理由：

1. **回环取流已现成**：`hpp/src/media.rs` 的 `prepare_direct(url, headers)` 已解决“播放器不能带 cookie”这个问题——URL 与请求头（含 Cookie）存在服务端会话里，播放器播回环地址，宿主按 Range 取流（`media.rs` 的取流路径已处理 Range 转发与跨源去凭据）。bundle 的多线程分片代理（`ml`）是猫源 Node 服务没有媒体会话层才需要的，宿主不需要重做。
2. **凭据不出 Rust**：cookie 只在 Rust 内流转（登录 → 存 `webhome-pan-tokens.json` → 解析时取 → 进 `prepare_direct` 的 headers），不进 JS、不进前端。放 Node 边车则 cookie 要过一层 JS 运行时与边车 HTTP，增加面。
3. **登录本身很简单**：4 个 GET + 一次 set-cookie 合并（`N0t`，约 10 行），没有必须用 JS 的理由；二维码图片前端自己画（`qrUrl` → iOS `CIQRCodeGenerator` 或 Rust 二维码 crate 出 PNG）。
4. **与猫源解耦**：Node 边车是猫源插件的运行时；WebHome 网盘登录是宿主自己的能力，放边车会让宿主凭据依赖插件运行时的启停（边车挂了登录就没了），也与用户“移除 WebHome 与猫源共享 token”的决定相悖。
5. **已有落点**：`hpp/src/webhome_pan.rs` 已有 token 存储与 `config_overrides`（过渡方案）；扫码版在其上加：`quark_login.rs`（start/poll/cancel + `checkCookie` + `refreshCookie` + `member_type`）与 `quark_resolve.rs`（§3 的 share → stoken → detail → save → task → play/download），IPC 走现有 `hpp_manage`（`webhome.pan.*` action），前端沿用 `WebhomePanSettings.tsx` 的“WebHome 网盘”区加扫码对话框。
6. **前端轮询**：照抄页面做法——`start` 拿 `taskId` + `qrUrl` + `qrImage`（宿主是二维码图片或直接给 `qrUrl` 让前端画），每 1500 ms 调一次 `poll`，`terminal` 为真即停；5 分钟过期由服务端 `poll` 判定，前端只管展示。

唯一 Rust 侧要补的东西：

- 一个新的 `prepare` 入口：`prepare_direct` 现在要求 `plugin_id`（查插件 meta 与 Network）。WebHome 解析没有插件，需要一个宿主自有的调用路径（例如合成一个 `webhome` 宿主插件 id，或把 `prepare_direct` 拆出不依赖插件 meta 的版本）。这是实现时必须先定的一点。
- QR 图片：若坚持服务端出图，Rust 侧可用二维码 crate；更简单的是前端画码（推荐）。
- 定时刷新：bundle 在每次取播放地址前 `refreshCookie()`；宿主照做，并在刷新后 cookie 变化时写回存储（bundle 没写回，宿主应补上）。

---

## 7. 不能只凭 bundle 验证的事（须真机确认）

1. **转码接口能不能直接用分享 fid，而不转存**：bundle 永远先转存再对自己盘的 fid 调 `play`。`play` 是否接受分享 fid、是否需要 `stoken`，bundle 里没有这条路。**不要假设可以省掉转存**——省转存能省 quota 与一次任务等待，但须真机实测（同一条分享链，对分享 fid 直接调 `playUrl` 看返回）。
2. **转码/下载地址是否需要 cookie 才能播**：bundle 取到地址后立刻删转存件、却仍能播，说明地址很可能是有时效的签名地址（不依赖 cookie）；但 bundle 仍把 `playHeaders`（含 cookie）随地址返回。宿主实现时：**照常把 UA + Cookie + Referer 交给 `prepare_direct`**；若实测发现不带 cookie 也能播，再考虑去掉（减少凭据暴露面）。另需确认签名地址的有效期（转码地址一般数小时，跨天续播要重新解析）。
3. **扫码登录要夸克手机 App**：流程要求用户手机装夸克 App 且已登录该 App；无 App 或 App 未登录时扫码无反应。另：二维码 5 分钟过期，过期须重新生成。
4. **风控/验证码**：登录与解析接口都是未公开的 PC 客户端接口；非常用 IP、频繁请求、或 UA/参数对不上时可能触发验证码或限流。bundle 里没有验证码处理分支——一旦触发，只能提示用户稍后重试或换网络。真机测试时留意 `getTokenForQrcodeLogin` 与 `shareToken` 的失败文案。
5. **`EXP_SVIP` 会员类型**：截图徽标有，bundle 无。按 `VEr` 原样显示即可；若真机上会员接口返回了没见过的值，不要当成错误。
6. **`flush` 刷新接口的实际效果**：bundle 每次播放前都调一次，但没写它能延长多久有效期。宿主应记录：登录后多久 cookie 失效、刷新后是否续期（可通过 `checkCookie` 定期探测来摸清）。
7. **转存的 quota 与残留**：转存件在用户盘里占空间，正常流程几十秒就删；若 App 在转存后、删除前崩溃，残留文件由 `Wexfnw` 的 24 小时清理兜底（`cleanupExpiredDailyFiles`，只删视频、只删超过 24 小时的）。宿主实现播放时应带上这个清理（启动时顺手清一次），并在设置里给一个“清理转存残留”的可见入口更稳妥。
8. **配置中心页面本身**：`/website` 的 HTML 是猫源服务内置的，宿主没有现成页面可用——“做成和这个一模一样”指的是**结构与交互**（Tab、卡片、徽标、扫码对话框、保存/清除/扫码/注册四按钮），不是把猫源的 HTML 搬过来。宿主用原生设置 UI 实现。
9. **不要照抄的两个点**：`rejectUnauthorized: false`（§2.5）与 `GET /website/api/credentials`（返回全部凭据原文，§4.2）。

---

## 8. 附：端点总表（夸克）

| 用途 | 方法 | URL（`pr=ucpro&fr=pc` 为公共后缀） | 要 cookie |
| --- | --- | --- | --- |
| 取二维码参数 | GET | `uop.quark.cn/cas/ajax/getTokenForQrcodeLogin?sys=win32&client_id=386&v=1.2&request_id=<UUID>` | 否 |
| 轮询扫码 | GET | `uop.quark.cn/cas/ajax/getServiceTicketByQrcodeToken?sys=win32&client_id=386&v=1.2&request_id=<id>&token=<token>` | 否 |
| 换取登录态 | GET | `pan.quark.cn/desktop/account/login?sys=win32&st=<service_ticket>` | 否 |
| 刷新/合并 cookie | GET | `drive-pc.quark.cn/1/clouddrive/auth/pc/flush?sys=win32&ve=3.1.8` | 是 |
| 取 stoken | POST | `drive.quark.cn/1/clouddrive/share/sharepage/token` | 否 |
| 列分享文件 | GET | `drive.quark.cn/1/clouddrive/share/sharepage/detail` | 否 |
| 建临时目录 | POST | `drive-pc.quark.cn/1/clouddrive/file?uc_param_str=` | 是 |
| 列自己盘文件 | GET | `drive-pc.quark.cn/1/clouddrive/file/sort?uc_param_str=` | 是 |
| 转存 | POST | `drive-pc.quark.cn/1/clouddrive/share/sharepage/save` | 是 |
| 查转存任务 | GET | `drive-pc.quark.cn/1/clouddrive/task` | 是 |
| 取转码地址 | POST | `drive-pc.quark.cn/1/clouddrive/file/v2/play` | 是 |
| 取下载地址 | POST | `drive-pc.quark.cn/1/clouddrive/file/download` | 是 |
| 会员类型 | GET | `drive-pc.quark.cn/1/clouddrive/member?sys=win32&fetch_subscribe=true&fetch_identity=true&_ch=home&ve=3.8.1` | 是 |
| 删文件 | POST | `drive-pc.quark.cn/1/clouddrive/file/delete` | 是 |
| 社交加速下载 | POST/GET | `drive-social-api.quark.cn/1/clouddrive/chat/conv/list`、`.../msg/batch_send`、`.../info`、`.../file/acquire_dl_token`（`ve=3.19.0`） | 是 |
