# WebHome 网盘直解析：各盘登录与分享解析研究（牛二 bundle）

- **来源**：牛二猫源 bundle `/home/hatch/workspace/tmp/niuer/index.js`（6.6 MB 压缩 JS，订阅 https://9280.kstore.vip/cat/index.js.md5），静态抠代码所得；**没有任何接口用真实请求验证过**，移植必须用真机/真账号实测。
- **日期**：2026-11-30。**状态**：研究文档，不含实现代码。
- **范围**：牛二 `pan.priority` 顺序的 9 个盘（夸克除外，夸克已在 v0.0.162 实现，见 `src-tauri/crates/hpp/src/quark.rs`）：UC、百度、115、123、天翼 189、移动 139、光雅、迅雷、直链。

## 先读：axios 字段路径约定（最容易抄错的一点）

bundle 是 axios 风格：**`response.data` 就是响应体本身（已解析的 JSON），`response.data.data` 才是 JSON 里的 `data` 字段**。本文所有字段路径都按 **JSON 本体**写，例如 bundle 里的 `data?.data?.members?.token` 在本文记为 `data.members.token`。

夸克的前车之鉴：Rust 里曾把 axios 的 `response.data` 当成 JSON 的一层 data，指针写成 `/data/data/members/token`，结果服务端回 `status=2000000 message=ok`（成功）token 却永远读不到；正确指针是 `/data/members/token`。抄其他盘时同样只认 JSON 本体，别多算一层。

## 结论总表（按牛二 priority 顺序）

| 盘 | 登录方式 | 分享解析 | 能不能搬 | 最大的坑 |
|---|---|---|---|---|
| UC | 扫码（与夸克同一套 uop 接口，只换域名/参数） | 与夸克完全相同（sharepage token→detail→save→task→play/download） | 能搬，难度低 | play/download URL 尾部强制拼 `ut=<pcUt>`，pcUt 从 set-cookie“盲取”，写死分享 id 有效性未确认；非会员转码另走 TV Token |
| 百度 | 通行证 JSONP 三段式扫码拿 BDUSS Cookie | surl→verify 取 randsk→share/list→share/transfer 转存→mediainfo 取 dlink | 能搬，难度高 | 无刷新机制，失效只能重扫；全程 JSONP + 正则抠字段，时间单位微秒/毫秒/秒混用 |
| 115 | 扫码三段式（取 token→轮询→换 UID/CID/SEID/KID） | **不需转存**，share/snap 列目录→share/downurl 取直链 | 能搬 | downurl 请求/响应过 RSA-1024 加解密（NH/OH + 常量须整段复用）；Cookie 无刷新接口 |
| 123 | 账号密码（无扫码），返回 JWT | **不需转存**，share/get 列目录→download/info 取直链 | 能搬，比 115 简单 | 列表与下载分两套请求头（webHeader/appHeader）；直链 DownloadURL 还要再解一次 base64 |
| 天翼 189 | 扫码 / 账号密码 / 短信二验，三条路落到同一份 Cookie | 分享列表匿名，播放才登录；**无转存、无删除** | 能搬，难度中高 | 三层凭证链 + 两处 MD5 签名（毫秒 Timestamp）；账号密码登录无图形验证码分支 |
| 移动 139 | 只有手机号短信（无扫码、无账号密码） | 列表与极速地址匿名可跑，原画要登录；主链**无转存** | 能搬，但最“脏” | 四把写死 AES key + ECB 末 5 字节前移私有变换；滑块是真人验证页；`ydyp_` 链接解码算法未抠出 |
| 光雅 | OAuth2 device_code 扫码，或短信四步，或手动粘贴 token | 与夸克一一对应（share_access_token→列表→restore 转存→task→下载地址→60 秒后删） | 能搬，链路最接近夸克 | 提取码参数名是 `code`（4 位）不是 `pwd`；短信登录中间态只在进程内 Map（10 分钟 TTL） |
| 迅雷 | 只有短信（sendsms→smslogin→sessionID→access_token） | 分享列表匿名，播放须登录 + 转存（每次播放都重新转存，finally 删） | 能搬，难度中高 | captcha_token 是前置税（几乎每步业务请求前都要换一次）；captcha_sign 是 MD5 链，10 个算法串须原样抄录 |
| 直链 | 无 | URL 含视频后缀子串即直链，无接口、无请求头、无转存 | 能搬，零难度 | 子串匹配会误判；签名直链过期无法刷新 |

## 夸克参照（已实现，v0.0.162）

- 登录 4 个 GET：`uop.quark.cn/cas/ajax/getTokenForQrcodeLogin` 拿 token → 二维码内容 `https://su.quark.cn/4_eMHBJ?token=…` → 轮询 `getServiceTicketByQrcodeToken` → `pan.quark.cn/desktop/account/login` 换 `__pus/__uid` cookie + `drive-pc.quark.cn` flush 合并。
- 分享解析：`shareToken` → `shareDetail` → `save`（转存到自己盘 Wexfnw）→ `task` → `play`/`download` → finally 删转存件；播放：牛二原版优先 `download_url`（原画），没有再用 `play_url`（转码）——但 HGhub 自 2026-12-02 起改成转码优先（同片实测原画下载地址 0–100K/s、转码 10M/s+），没有转码再用原画兜底。
- 凭证存 `webhome-pan-tokens.json`，前端只问状态不碰值；token 值不记日志、不经 IPC 返回。

## 牛二凭证路径表（var nTt，原样）

- quark：cookie `/pan/quark/cookie`
- uc：cookie `/pan/uc/cookie`、token `/pan/uc/token`、refreshToken `/pan/uc/refreshToken`、deviceId `/pan/uc/deviceId`、ut `/pan/uc/ut`
- baidu：cookie `/pan/baidu/cookie`
- pan115：cookie `/pan/pan115/cookie`
- pan123：account `/pan/pan123/account`、password `/pan/pan123/password`、auth `/pan/pan123/auth`
- pan189（tyi）：account `/pan/pan189/account`、password `/pan/pan189/password`、cookie `/pan/pan189/cookie`、refreshCookie `/pan/pan189/refreshCookie`
- new139：session `/pan/new139/session`、device `/pan/new139/device`
- guangya：token `/pan/guangya/token`
- thunder：config `/pan/thunder/config`

---


- 研究对象：`/home/hatch/workspace/tmp/niuer/index.js`（6,643,607 B，单文件压缩 JS；用 grep/python 抠代码，未全文读）
- 约定：bundle 用 axios 风格，`response.data` = 响应体 JSON 本体；下文所有“字段路径”都按 **JSON 本体**写（即代码里的 `.data?.data?.x` 写作 `data.x`，`.data?.x` 写作 `x`）。
- 参照系：夸克已实现（见 MEMORY：4 步 GET 登录 + shareToken→shareDetail→save→task→play/download→删转存件）。
- 凭证路径表（`var nTt`，约 offset 4031030）：`uc={cookie:/pan/uc/cookie, token:/pan/uc/token, refreshtoken:/pan/uc/refreshToken, deviceId:/pan/uc/deviceId, ut:/pan/uc/ut}`；`baidu={cookie:/pan/baidu/cookie}`。注意：`/pan/uc/ut` 只出现在路径表和一个清配置映射里，**bundle 内没有任何代码读写它**（见 UC §5 未确认项）。

---

## 一、UC 网盘（uc）

### 一句话结论

**能搬，难度低。** Cookie 扫码登录与夸克是同一套 uop/CAS 体系（只换域名、client_id 与少量参数），分享解析链路与夸克几乎逐行对应（同名接口、同字段、同一套 save→task→play 流程）；真正的独有坑只有三处：① play/download 接口 URL 尾部必须拼 `ut=`（值来源含糊）；② 非会员没有转码播放，必须另走一套 TV Token（OAuth + 签名 + 固定设备指纹）；③ 分享链接在 bundle 里**不支持提取码**（passCode 恒为空）。

### 1. 登录方式（两种，互不通用）

登录任务总控在 `Mte` 类（约 offset 6443492）：`C0t = 300*1e3`，即**扫码任务 5 分钟过期**（`poll` 超时返回 `expired`）；`start()` 返回 `{taskId, qrUrl, qrImage}`，其中 `qrImage` 若 `startXxx()` 没直接给，就由服务端用 qrcode 库现场从 `qrUrl` 生成 base64 PNG（`wEr`，宽 300）。

#### 1A. ucCookie：扫码拿 Cookie（与夸克同一套，推荐先做这个）

与夸克 `startQuark/pollQuark` 逐行对应，只换了域名与参数：

| 步骤 | 夸克（参照） | UC |
|---|---|---|
| ① 拿 token | `GET uop.quark.cn/cas/ajax/getTokenForQrcodeLogin?pr=ucpro&fr=pc&sys=win32&client_id=386&v=1.2&request_id=<uuid>` | `GET api.open.uc.cn/cas/ajax/getTokenForQrcodeLogin?pr=UCBrowser&fr=pc&sys=win32&client_id=529&v=1.2&request_id=<uuid>` |
| 二维码内容 | `https://su.quark.cn/4_eMHBJ?token=<token>&client_id=386&sch=pckk@other_ch&sve=3.1.8&ssb=weblogin&uc_param_str=&uc_biz_str=S:custom\|OPT:SAREA@0\|…` | `https://su.uc.cn/4_fzMj2?token=<token>&client_id=529&uc_param_str=dsdnfrpfbivesscpgimibtbmnijblauputogpintnwktprchmt&uc_biz_str=S%3Acustom%7CC%3Atitlebar_fix` |
| ② 轮询 | `GET uop.quark.cn/cas/ajax/getServiceTicketByQrcodeToken?…&token=<token>` | `GET api.open.uc.cn/cas/ajax/getServiceTicketByQrcodeToken?pr=UCBrowser&fr=pc&sys=win32&client_id=529&v=1.2&request_id=<uuid>&token=<token>&ve=1.8.5&ut=<硬编码ut>` |
| ③ 换 cookie | `GET pan.quark.cn/desktop/account/login?pr=ucpro&fr=pc&sys=win32&st=<service_ticket>` | `GET drive.uc.cn/desktop/account/login?pr=UCBrowser&fr=pc&client=uc_desktop&sys=win32&st=<service_ticket>&ve=1.8.5&ut=<硬编码ut>` |
| ④ flush 合并 | `GET drive-pc.quark.cn/1/clouddrive/auth/pc/flush?pr=ucpro&fr=pc&sys=win32&ve=3.1.8`（Referer `https://pan.quark.cn/`） | `GET pc-api.uc.cn/1/clouddrive/auth/pc/flush?pr=UCBrowser&fr=pc&sys=win32&ve=1.8.5&ut=<硬编码ut>`（无 Referer，只有 UA + Cookie） |

细节（`startUcCookie` / `pollUcCookie`，约 offset 6446885–6448800）：

- ① 请求头：只有 `User-Agent: <UC 主 UA>`（见 §4），超时 15s。取 token 的字段路径：**`data.members.token`**（无 token 即抛“UC 二维码参数获取失败”）。`request_id` = `randomUUID()`。
- ② 轮询成功判定（两个条件缺一不可，否则继续返回 waiting）：响应 JSON 本体 `message` 字段**包含字符串 `ok`**，且 **`data.members.service_ticket` 非空**。注意不是 `status/code` 字段。
- ③ 换 cookie：取 **`data.pus`、`data.uid`**，拼成 `__pus=<pus>;__uid=<uid>`；任一为空即抛“UC 登录换取 Cookie 失败”。请求头只有 UA。
- ④ flush：带上第 ③ 步的 Cookie 调 flush，把响应 `set-cookie` 逐项合并进 Cookie 字符串（`N0t`：按 cookie 名去重覆盖），最终存 `/pan/uc/cookie`。
- 扫码工具：**UC 浏览器 App**扫码（message 原文“请使用 UC 浏览器扫码确认 Cookie”）。

**与夸克的差异点**：域名 `uop.quark.cn→api.open.uc.cn`、`pan.quark.cn→drive.uc.cn`、`su.quark.cn→su.uc.cn`；`client_id 386→529`；`pr=ucpro→pr=UCBrowser`；二维码 URL 参数不同（UC 无 `sch/sve/ssb`，多了固定 `uc_param_str`/`uc_biz_str`）；轮询与登录 URL 多了 `ve=1.8.5&ut=<硬编码ut>`；flush 域名为 `pc-api.uc.cn`（夸克是 `drive-pc.quark.cn`）。

#### 1B. ucToken：扫码拿 TV Token（仅非会员转码播放用，不是主登录）

`startUcToken` / `pollUcToken`（约 offset 6448900–6451200）。这是一套独立的 TV 端 OAuth，与 1A 完全不同：

- 设备身份（`$0` 配置，约 offset 4345619）：固定指纹 `device_brand=Xiaomi、device_name/device_model=22081212C、build_device=star2qltechn、build_product=22081212C、platform=tv、device_gpu=Adreno (TM) 640、channel=UCTVOFFICIALWEB、activity_rect=%7B%7D`；`tvClientId=5acf882d27b74502b7040b0c65519aa7`；**`tvSignKey=l3srvtd7p42l0d0x1u8d7yc8ye9kki4d`**（签名密钥，明文写在 bundle 里）；`tvAppVerRefresh=1.6.8`（token 相关）、`tvAppVerList=1.6.9`（文件接口）；`tvDefaultDeviceId=07b48aaba8a739356ab8107b5e230ad4`（定义了但**全 bundle 只有定义处一处引用，未被使用**，见未确认项）。
- `deviceId`：取 `/pan/uc/deviceId`，若空则 `md5(String(Date.now()))` 生成并存回去（`_Er` / `getTvDeviceId`）。
- 签名（`generateTvSign(method, path, deviceId)`）：`timestamp = String(Date.now())`（毫秒）；`req_id = md5(deviceId + timestamp)`；`token = sha256("<METHOD>&<path>&<timestamp>&<tvSignKey>")`。请求头（`O0t` / `tvHeaders`）：`User-Agent: <TV UA>`、`x-pan-tm=<timestamp>`、`x-pan-token=<token>`、`content-type: text/plain;charset=UTF-8`、`x-pan-client-id=<tvClientId>`。
- ① 拿二维码：`GET https://open-api-drive.uc.cn/oauth/authorize?req_id=<req_id>&access_token=&app_ver=1.6.8&device_id=<id>&device_brand=Xiaomi&platform=tv&device_name=22081212C&device_model=22081212C&build_device=star2qltechn&build_product=22081212C&device_gpu=<urlencoded>&activity_rect=%7B%7D&channel=UCTVOFFICIALWEB&auth_type=code&client_id=<tvClientId>&scope=netdisk&qrcode=1&qr_width=460&qr_height=460`，签名串为 `GET&/oauth/authorize&<ts>&<signKey>`。返回字段：**`query_token`**、**`qr_data`**（base64 PNG，须去掉 `\r\n`）。此处 `startUcToken` 直接返回 `qrImage: data:image/png;base64,<qr_data>`，`qrUrl` 为空串——是 bundle 里唯一直接给二维码图片的登录方式。
- ② 轮询：`GET https://open-api-drive.uc.cn/oauth/code?req_id=<md5(deviceId+新ts)>&access_token=&app_ver=1.6.8&device_id=…(同上全套设备参数，无 auth_type/scope/qr_* )&client_id=<tvClientId>&scope=netdisk&query_token=<query_token>`，签名串 `GET&/oauth/code&<ts>&<signKey>`。成功判定：**`status === "0"`（字符串）** 且 **`code` 非空**；否则 waiting。
- ③ 换 token：`POST http://api.extscreen.com/ucdrive/token`（**注意是 http，不是 https**），JSON 体 `{req_id: md5(deviceId+ts), app_ver: 1.6.8, device_id, device_brand, platform, device_name, device_model, build_device, build_product, device_gpu, activity_rect, channel, refresh_token?/code}`，请求头 `User-Agent: <TV UA>` + `content-type: application/json`（无签名头）。响应先经 `NEr` 解包（`body.data` 若为对象则取之，否则取本体），读 **`access_token`、`refresh_token`**，分别存 `/pan/uc/token`、`/pan/uc/refreshToken`。任一为空即抛“UC TV Token 换取失败”。
- ④ 刷新：`refreshTvToken()`：`tvTokenValid()` 先用 `GET https://open-api-drive.uc.cn/file?<通用TV参数>&method=list&parent_fid=0&order_by=1&desc=1&category=&source=&ex_source=&list_all=0&page_size=50&page_index=0`（签名 `GET&/file&<ts>&<signKey>`，头为 `tvHeaders`）校验，成功判定 **`status === "0"`**；若无效则向同一 `http://api.extscreen.com/ucdrive/token` POST（签名串改为 `POST&/token&<ts>&<signKey>`，仅用于生成 `req_id`，头仍是普通 JSON 头），体中用 `refresh_token` 代替 `code`，返回的新 `access_token`/`refresh_token` 回写两处凭证。
- ⑤ 播放取流：`getTvStreamingUrl(fid)`：同一 `/file` 接口，`method=streaming&group_by=source&fid=<fid>&resolution=low,normal,high,super,2k,4k&support=dolby_vision`，读 **`data.video_info[0].url`**（注意多一层 `data`：axios 响应 `.data` 是本体，本体里还有 `data` 字段，即 `body.data.video_info[0].url`）。

#### 1C. Cookie 过期 / 刷新

- **无显式过期时间字段。** 判定失效三处：① 每次 API 请求 `request()`：HTTP 401/403 或响应 JSON 含 `"code":401/403`、或含 “cookie…失效” 文本 → 抛“UC Cookie 已失效，请重新登录”；② `requireValidCookie()`：先 `refreshCookie()` 再 `checkCookie()`；③ `checkCookie()`：`GET file/sort?pdir_fid=0&_page=1&_size=1…`，返回 `data.list` 是数组即有效。
- `refreshCookie()`：`GET https://pc-api.uc.cn/1/clouddrive/auth/pc/flush?pr=UCBrowser&fr=pc&uc_param_str=`（`$0.refreshCookieUrl`，注意尾部 `uc_param_str=` 为空），带当前 Cookie；把 `set-cookie` 合并进内存 `this.runtimeCookie`。**坑：合并结果只放内存，不回写 `/pan/uc/cookie`**（夸克同款逻辑亦然）——进程重启后丢回登录时保存的旧 Cookie。
- TV Token 过期：无过期时间字段，靠 `tvTokenValid()` 的 `method=list` 探测 + `refresh_token` 换新。

### 2. 分享链解析流程（Cookie 登录后）

- 分享链接格式：`https://drive.uc.cn/s/<shareId>`，提取正则 `ac0 = /drive\.uc\.cn\/s\/([A-Za-z0-9]+)/i`（`sc0`，约 offset 4363300）。注意字符集是 `[A-Za-z0-9]`（**不含 `_`、`-`**，与夸克 `fTr` 的 `[A-Za-z0-9_-]{6,}` 不同）；**提取码恒为空**：`sc0` 直接返回 `passCode: ""`，不解析 `?pwd=`、也不解析“提取码”文本。带提取码的 UC 链在 bundle 里怎么处理的——**未确认**（见 §5）。
- 另：`fast.uc.cn` 域名在 `NVt` / `cGt` 等分流函数里被认作 uc，但在 `Br0`（分享识别表）和 `sc0` 里**只认 `drive.uc.cn/s/`**；`fast.uc.cn` 的链进 `resolveShare` 会抛“不是有效的 UC 分享链接”。搬运时以 `sc0` 为准。
- 流程（`Z1` 类，约 offset 4348035；与夸克 `Hd` 类逐行对应）：
  1. `fetchStoken(shareId, passCode="")`：`POST shareTokenUrl` → **`data.stoken`**。不带 Cookie（`requireCookie: false`）。
  2. `shareDetail({shareId, stoken, folderId, page})`：`GET shareDetailUrl` → **`data.list[]`**（每项 `fid、share_fid_token、file_name、size、obj_category、format_type、file` 布尔值）、`data.share.first_fid`。递归进子目录（`collectFiles`，`maxDepth=3`，每目录最多 20 页，每页 100 条）。也不带 Cookie。
  3. `loadPlayLinks`（主链路）：要求 Cookie → `refreshCookie()` → `getMemberType()`（`GET memberUrl` → **`data.member_type`**）。**会员（`member_type` 非 `NORMAL` 且非 `VIP`，即 `tLt()` 为真，典型如 SUPER_VIP）**：转存后 `getDownloadUrl` 取原画 + `getBestPlayUrl` 取转码，播放头为 `playHeaders()`（UA + Cookie + Referer）。**非会员**：必须先 `ensureTvToken()`（无 refresh_token 即抛“非高会需要配置 UC TV Token”），转存后用 `getTvStreamingUrl` 取流，`playUrl = downUrl = TV 流地址`，头只有 TV UA（`cdnHeaders()`，无 Cookie）。
  4. 转存（与夸克完全相同）：`ensureSaveDir()`：在自己盘根目录找/建 `Wexfnw` 文件夹（`POST file?` 体 `{pdir_fid:"0", file_name:"Wexfnw", dir_path:"", dir_init_lock:false}` → **`data.fid`**）；`saveFile()`：`POST sharepage/save` → **`data.task_id`**；`querySaveFid(task_id)`：轮询 `GET task?retry_index=n&task_id=`，最多 20 次、间隔 500ms，读 **`data.save_as.save_as_top_fids[0]`**。
  5. 清理（与夸克相同）：拿到播放地址后 `finally` 里立即 `deleteQuietly(转存 fid)`：`POST file/delete` 体 `{action_type:2, filelist:[fid], exclude_fids:[]}`。另有 `savePermanently()`（每日转存用）：同流程但不删。
  6. 无限原画线（`loadUnlimitedLinks`，与夸克的“原画(无限)”线对应）：**不转存、不带 Cookie**：`POST shareDownloadUrl` → `ZBt()` 解包（`data` 若是数组取 `[0]`，若对象含 `list` 取 `list[0]`）读 **`download_url`**；播放头 `unlimitedPlayHeaders(url)` = TV UA（2.5.20 版）+ `Referer: <download_url>\`（**Referer 值末尾带一个反斜杠，疑似 bundle 原样 bug**）。外层线路分流在 `rq` provider 类里经 `ks()` 混淆，字面量读不出，**“原画/极速/原画(无限)”三个 mode 具体映射到 `loadPlayLinks` 还是 `loadUnlimitedLinks`，以本文件为准只能推断、未逐字确认**（见 §5）。

### 3. 接口清单（UC）

通用请求头（`headers()`）：`User-Agent: <主 UA>`、`Cookie: <__pus/__uid…>`、`Content-Type: application/json;charset=UTF-8`、`Referer: https://drive.uc.cn/`、`Origin: https://drive.uc.cn`。超时一律 15s，`validateStatus: ()=>true`（HTTP 状态不抛错，靠业务字段判断）。除注明外均为 `pc-api.uc.cn` 域名 + `pr=UCBrowser&fr=pc`。

主 UA（`$0.userAgent`）：`Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) uc-cloud-drive/1.8.5 Chrome/100.0.4896.160 Electron/18.3.5.16-b62cf9c50d Safari/537.36 Channel/ucpan_other_ch`
2.5.20 UA（`$0.driveUserAgent`，仅 shareDownload 用）：`Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) uc-cloud-drive/2.5.20 Chrome/100.0.4896.160 Electron/18.3.5.4-b478491100 Safari/537.36 Channel/pckk_other_ch`
TV UA（`$0.tvUserAgent`）：`Mozilla/5.0 (Linux; U; Android 12; zh-cn; V2238A Build/V417IR) AppleWebKit/533.1 (KHTML, like Gecko) Mobile Safari/533.1`

| # | 接口 | 方法 | 关键参数 | 返回 JSON 本体关键字段 |
|---|---|---|---|---|
| U1 | `https://api.open.uc.cn/cas/ajax/getTokenForQrcodeLogin?pr=UCBrowser&fr=pc&sys=win32&client_id=529&v=1.2&request_id=<uuid>` | GET | `request_id`=randomUUID；头仅主 UA | `data.members.token` |
| U2 | 二维码内容 `https://su.uc.cn/4_fzMj2?token=<token>&client_id=529&uc_param_str=dsdnfrpfbivesscpgimibtbmnijblauputogpintnwktprchmt&uc_biz_str=S%3Acustom%7CC%3Atitlebar_fix` | —（供扫码渲染） | — | — |
| U3 | `https://api.open.uc.cn/cas/ajax/getServiceTicketByQrcodeToken?pr=UCBrowser&fr=pc&sys=win32&client_id=529&v=1.2&request_id=<uuid>&token=<token>&ve=1.8.5&ut=<硬编码ut>` | GET | 同 U1 + `ve=1.8.5` + `ut` | 成功：`message` 含 `ok` 且 `data.members.service_ticket` 非空 |
| U4 | `https://drive.uc.cn/desktop/account/login?pr=UCBrowser&fr=pc&client=uc_desktop&sys=win32&st=<service_ticket>&ve=1.8.5&ut=<硬编码ut>` | GET | `st`；头仅主 UA | `data.pus`、`data.uid` → Cookie `__pus=…;__uid=…` |
| U5 | `https://pc-api.uc.cn/1/clouddrive/auth/pc/flush?pr=UCBrowser&fr=pc&sys=win32&ve=1.8.5&ut=<硬编码ut>` | GET | 头：主 UA + Cookie | 响应头 `set-cookie` 合并进 Cookie |
| U6 | `https://pc-api.uc.cn/1/clouddrive/share/sharepage/token?pr=UCBrowser&fr=pc` | POST | JSON `{pwd_id: <shareId>, passcode: ""}`；不带 Cookie | `data.stoken` |
| U7 | `https://pc-api.uc.cn/1/clouddrive/share/sharepage/detail?pr=UCBrowser&fr=pc` | GET | query：`pwd_id, stoken, pdir_fid, force=0, _page, _size=100, _fetch_banner=1, _fetch_share=1, _fetch_total=1, _sort=file_type:asc,file_name:asc`；不带 Cookie | `data.list[]`（`fid, share_fid_token, file_name, size, obj_category, format_type, file`）、`data.share.first_fid` |
| U8 | `https://pc-api.uc.cn/1/clouddrive/share/sharepage/save?pr=UCBrowser&fr=pc` | POST | JSON `{fid_list:[fid], fid_token_list:[shareFidToken], pdir_fid:"0", to_pdir_fid:<Wexfnw fid>, pwd_id:<shareId>, stoken}`；带 Cookie | `data.task_id` |
| U9 | `https://pc-api.uc.cn/1/clouddrive/task?pr=UCBrowser&fr=pc` | GET | query：`retry_index=n, task_id`；带 Cookie | `data.save_as.save_as_top_fids[0]`（转存后 fid） |
| U10 | `https://pc-api.uc.cn/1/clouddrive/file/v2/play?pr=UCBrowser&fr=pc&sys=win32&ve=1.8.5&ut=<pcUt>` | POST | JSON `{fid, resolutions:"low,normal,high,super,2k,4k", supports:"fmp4,m3u8"}`；带 Cookie | `data.video_list[]`，每项 `video_info.url`（**取第一条非空，不按清晰度排序**——与夸克 `getBestPlayUrl` 按 4k→low 挑最优不同） |
| U11 | `https://pc-api.uc.cn/1/clouddrive/file/download?pr=UCBrowser&fr=pc&sys=win32&ve=1.8.5&ut=<pcUt>` | POST | JSON `{fids:[fid]}`；带 Cookie | `data[0].download_url` |
| U12 | `https://pc-api.uc.cn/1/clouddrive/file/download?pr=UCBrowser&fr=pc`（`shareDownloadUrl`，无 `sys/ve/ut`） | POST | JSON `{fids:[fid], fids_token:[shareFidToken], pwd_id, stoken, speedup_session:""}`；**不带 Cookie**；头为 2.5.20 UA + `Referer: https://drive.uc.cn` | `data` 或 `data.list[0]` 的 `download_url` |
| U13 | `https://pc-api.uc.cn/1/clouddrive/file/delete?pr=UCBrowser&fr=pc` | POST | JSON `{action_type:2, filelist:[fid], exclude_fids:[]}`；带 Cookie | —（静默，失败吞掉） |
| U14 | `https://pc-api.uc.cn/1/clouddrive/member?pr=UCBrowser&fr=pc&sys=win32&fetch_subscribe=true&_ch=home&ve=1.8.8` | GET | 带 Cookie | `data.member_type`（高会判定：非 `NORMAL` 且非 `VIP`） |
| U15 | `https://pc-api.uc.cn/1/clouddrive/file/sort?pr=UCBrowser&fr=pc` | GET | query：`pdir_fid, _page, _size, _fetch_total=1, _fetch_sub_dirs=0, _sort=file_type:asc,file_name:asc`；带 Cookie | `data.list[]`（`file_name, fid, file`）；用于找 `Wexfnw`、建目录前查重、`checkCookie` |
| U16 | `https://pc-api.uc.cn/1/clouddrive/file?pr=UCBrowser&fr=pc` | POST | JSON `{pdir_fid:"0", file_name:"Wexfnw", dir_path:"", dir_init_lock:false}`；带 Cookie | `data.fid`（新建目录 id） |
| U17 | `https://pc-api.uc.cn/1/clouddrive/auth/pc/flush?pr=UCBrowser&fr=pc&uc_param_str=` | GET | 头：主 UA + Cookie（`refreshCookieUrl`） | 响应头 `set-cookie`（仅合并进内存 `runtimeCookie`） |
| U18 | `https://open-api-drive.uc.cn/oauth/authorize?req_id=<md5(deviceId+ts)>&access_token=&app_ver=1.6.8&device_id=…&device_brand=Xiaomi&platform=tv&device_name=22081212C&device_model=22081212C&build_device=star2qltechn&build_product=22081212C&device_gpu=<enc>&activity_rect=%7B%7D&channel=UCTVOFFICIALWEB&auth_type=code&client_id=5acf882d27b74502b7040b0c65519aa7&scope=netdisk&qrcode=1&qr_width=460&qr_height=460` | GET | 头 `x-pan-tm=<ts>、x-pan-token=sha256("GET&/oauth/authorize&<ts>&<signKey>")、content-type:text/plain;charset=UTF-8、x-pan-client-id=<tvClientId>`；UA 为 TV UA | `query_token`、`qr_data`（base64 PNG，去换行） |
| U19 | `https://open-api-drive.uc.cn/oauth/code?req_id=<md5(deviceId+新ts)>&access_token=&app_ver=1.6.8&device_id=…(同 U18 设备参数)&client_id=<tvClientId>&scope=netdisk&query_token=<query_token>` | GET | 头同 U18，签名串 `GET&/oauth/code&<ts>&<signKey>` | 成功：`status==="0"` 且 `code` 非空 |
| U20 | `http://api.extscreen.com/ucdrive/token`（**http**） | POST | JSON `{req_id, app_ver:1.6.8, device_id, device_brand, platform, device_name, device_model, build_device, build_product, device_gpu, activity_rect, channel, code}` 或刷新时 `{…, refresh_token}`；头 TV UA + `content-type: application/json` | 解包 `data` 后：`access_token`、`refresh_token` |
| U21 | `https://open-api-drive.uc.cn/file?req_id=…&access_token=…&app_ver=1.6.9&device_id=…(同 U18 设备参数)&method=list&parent_fid=0&order_by=1&desc=1&category=&source=&ex_source=&list_all=0&page_size=50&page_index=0` | GET | 头 `x-pan-tm/x-pan-token=sha256("GET&/file&<ts>&<signKey>")/x-pan-client-id` | `status==="0"` 即 TV Token 有效 |
| U22 | `https://open-api-drive.uc.cn/file?…&method=streaming&group_by=source&fid=<fid>&resolution=low,normal,high,super,2k,4k&support=dolby_vision` | GET | 头同 U21 | `data.video_info[0].url`（注意本体里还有一层 `data`） |

**硬编码 `ut` 常量**（U3/U4/U5 共 3 处，URL 编码形态）：`Nk15t19U8LJVOz9oEFf1mPhjjQVjufhd5ItiyeRv0%2FSchg%3D%3D`（解码后约 `Nk15t19U8LJVOz9oEFf1mPhjjQVjufhd5ItiyeRv0/Schg==`）。另有运行期 `pcUt`（U10/U11 的 `ut=` 参数）：见 §5。

### 4. 与夸克可复用的部分

- 登录 4 步骨架、字段路径（`data.members.token` → `data.members.service_ticket` → `data.pus`/`data.uid` → flush 合并 `set-cookie`）、5 分钟任务过期、15s 超时：**照搬，只换域名/client_id/参数**。
- 分享解析全链路：`shareToken（pwd_id/passcode）→ shareDetail（pdir_fid 分页）→ 建 Wexfnw → save → task 轮询（20×500ms）→ play/download → finally 删转存件`，接口名、参数名、返回字段名**与夸克完全相同**，只有域名（夸克分 `drive.quark.cn` / `drive-pc.quark.cn` 两 host，UC 全在 `pc-api.uc.cn` 一个 host）和 `pr`（`ucpro→UCBrowser`）不同。
- 通用请求头结构（UA + Cookie + `Content-Type: application/json;charset=UTF-8` + Referer + Origin）、401/403 判失效、`checkCookie` 用 `file/sort` 探活、转存目录名 `Wexfnw`：照搬。

### 5. UC 独有的坑 / 未确认项

1. **`ut` 参数（最大坑）。** play/download URL 尾部强制拼 `ut=<pcUt>`；`pcUt` 的来源是 `rememberPcUt()`：从**任意一次 pc-api 响应的第一条 `set-cookie` 里取 `=` 号后的值（不看 cookie 名）**，缓存在内存。`getPcUt()` 若内存为空，会先拿一个**写死在 bundle 里的分享 id `pwd_id=1be63a79734b4`** 调一次 `shareToken` 来“钓”出 `set-cookie`。三点未确认：① 该 `ut` 到底是哪个 cookie 的值（`__pus`？`__uid`？还是别的）；② 写死的 `1be63a79734b4` 是什么分享、是否长期有效；③ 登录 URL 里的硬编码 `ut` 常量与运行期 `pcUt` 是否同一东西、硬编码值是否会过期。**搬运时不要自己编 `ut` 的取法，必须先实测。**
2. **`/pan/uc/ut` 凭证路径存在但 bundle 从不读写**（`nTt` 表与清配置映射里有，全文无 `getCredential/setCredential("uc","ut")`）。不要以为登录会把 ut 存进去。
3. **非会员播放依赖 TV Token**：另一套 OAuth + SHA256 签名 + 固定设备指纹（小米 22081212C）+ 明文 `tvSignKey`；换 token 的接口是 **http 明文** `api.extscreen.com`（第三方域名，非 uc.cn）。`tvDefaultDeviceId` 定义了却未被使用，实际 deviceId 是 `md5(当前毫秒时间戳)`——每次全新生成都不同，是否会被服务端认作新设备、有限流/风控，未确认。
4. **分享链接不支持提取码**：`sc0` 的 `passCode` 恒为 `""`；带码的 UC 链在 bundle 里走 `fetchStoken(shareId, "")` 会怎样（直接失败？还是 UC 分享本身无提取码机制？）——**未确认**。另 `shareId` 正则不含 `_`/`-`，`fast.uc.cn` 域名不被 `sc0` 接受。
5. **`getBestPlayUrl` 不挑清晰度**：返回 `video_list` 里第一条有 `video_info.url` 的项；夸克是按 4k→2k→super→high→normal→low 挑。UC 想优先高清要自己按 `resolution` 排序（字段名与夸克相同）。
6. **mode 分流未逐字确认**：`loadUnlimitedLinks`（U12）在 `Z1` 类里定义了，但调用它的 provider 外层类（`rq`）经 `ks()` 混淆，字面量读不出“原画/极速/原画(无限)”三个 mode 各自调哪个方法。按方法语义推断：无限线 → `loadUnlimitedLinks`；原画/极速 → `loadPlayLinks`（内部再按会员分流，见 §2 步骤 3）——**推断，非逐字证实**。
7. `unlimitedPlayHeaders` 的 `Referer` 是 `<download_url>\`（末尾一个反斜杠），疑似原样 bug，照抄还是去掉需实测。
8. `refreshCookie()` 合并结果只进内存不落盘（见 §1C）；夸克同款问题，搬运时若要持久化须自己补写回凭证。

---

## 二、百度网盘（baidu）

### 一句话结论

**能搬，但难度高、与夸克几乎无可复用。** 登录是百度通行证独有的 JSONP + 正则抠字段的三段式（getqrcode → channel/unicast 拿 32 位 hex → qrbdusslogin 换 BDUSS/STOKEN 会话），分享解析是另一套模型（`surl` + `randsk`→`BDCLND`，`share/list` 分页，`share/transfer` 转存，`api/mediainfo` 取 `dlink`）；最大的坑是**全程无 refresh 机制**（Cookie 失效只能重新扫码），以及**原画直链（无限线）依赖一串写死的签名盐与固定 devuid**，百度一改就断。

### 1. 登录方式：扫码拿 Cookie（BDUSS 会话，无 token 刷新）

登录任务同样走 `Mte`（5 分钟过期）。百度只有一种登录类型 `baidu`（`startBaidu` / `pollBaidu`，约 offset 6451200–6460400）。全程 JSONP + 正则，没有一步是干净 JSON。

配置（`yr`，约 offset 4140074）：`siteUrl=https://pan.baidu.com`；`appUserAgent = netdisk;13.35.7;24031PN0DC;android-android;12;JSbridge4.4.0;jointBridge;1.1.0;`；播放 UA `playerUserAgent = com.android.chrome/131.0.6778.200 (Linux;Android 10) AndroidXMedia3/1.5.1`；DLNA UA `dlnaUserAgent = netdisk;P2SP;2.2.91.136;android-android;`。

#### 步骤 ①：拿二维码参数

`GET https://passport.baidu.com/v2/api/getqrcode?lp=pc&qrloginfrom=pc&gid=<gid>&callback=tangram_guid_<n>&apiver=v3&tt=<n>&tpl=netdisk&logPage=traceId%3Apc_loginv5_<o>%2ClogPage%3Aloginv5&_=<n>`

- `gid = randomUUID().toUpperCase()`；`n = String(Date.now()*1e3)`（微秒）；`o = String(Date.now())`（毫秒）。
- 请求：`oDe(url, dA(""))`，即普通 GET 取**文本**，头为 `dA("")` = `{User-Agent: <appUserAgent>, Origin: https://pan.baidu.com, Referer: https://pan.baidu.com/}`（无 Cookie）。
- 响应是 JSONP 文本 `tangram_guid_<n>({...})`，用**正则**抠三个字段（非 JSON 解析）：
  - `sign`：`/"sign":"(.*?)"/`
  - `imgurl`：`/"imgurl":"(.*?)"/`（去掉 `\` 转义；值形如 `passport.baidu.com/…/genimage?…`，无 scheme）
  - `tangramGuid`：回调名里的数字 `n` 经 `Math.floor(n/1e3/1e3)` → **秒级时间戳字符串**。
- 二维码内容（`qrUrl`，供渲染成二维码，`Mte.start` 会再用 qrcode 库转 base64 PNG）：`https://wappass.baidu.com/wp/?qrlogin&t=<tangramGuid秒>&error=0&<imgurl 的 ? 后 query 串>&tpl=netdisk&cmd=login&lp=pc&adapter=3`。其中 query 串里 `loginv5_<数字>%` 一段的数字会被改写成 `floor(数字/1e3)`（秒）。
- 另：紧接着 `GET https://<imgurl>`（`maxRedirects: 0`，头 `dA("")`），从响应 `set-cookie` 里取 `BAIDUID`、`BAIDUID_BFESS`，作为初始 Cookie（`E`）。三项（`sign`、`tangramGuid`、`imgurl query`）缺一即抛“百度二维码参数获取失败”。
- 扫码工具：**百度网盘 App**。

#### 步骤 ②：轮询（channel/unicast）

`GET https://passport.baidu.com/channel/unicast?channel_id=<sign>&gid=<gid>&tpl=netdisk&_sdkFrom=1&callback=tangram_guid_<tangramGuid>&apiver=v3&tt=<tt>&_=<tt>`

- `tt = _ = String(Date.now()*1e3 + 3e3)`（微秒 +3000）。
- 请求头 `dA(初始Cookie)`（带 BAIDUID 的 Cookie）。响应仍是 JSONP 文本，正则取 **`\"v\":\"([a-f0-9]{32})\"`**（注意是转义引号形态）→ 32 位 hex 字符串。取不到即继续 waiting。**该 32 位 hex 下一步直接当 `bduss` 参数用**（bundle 未解释它与最终 BDUSS 的关系，见未确认项）。

#### 步骤 ③：换 BDUSS 会话（qrbdusslogin）

`GET https://passport.baidu.com/v3/login/main/qrbdusslogin?v=<tt>&bduss=<32位hex>&u=https%3A%2F%2Fpan.baidu.com%252Fdisk%252Fmain%253F_at_%253D1742638146821%2523%252Findex%253Fcategory%253Dall&loginVersion=v5&qrcode=1&tpl=netdisk&maskId=&fileId=&apiver=v3&tt=<tt>&traceid=&time=<秒>&alg=v3&elapsed=1&callback=bd__cbs__tro4ll`

- `v` 与 `tt` 同值（微秒 +3000）；`time = floor(Date.now()/1e3)`（秒）。头 `dA(初始Cookie)`，`maxRedirects: 0`。
- 若响应 302 且有 `Location`，则再 GET 该 Location（头同上）取文本。
- 响应是 JSONP `bd__cbs__tro4ll({...})`，经 `REr` 反转义（`\"`→`"`、`\'`→`"`、`\/`→`/`、去尾逗号）后 `JSON.parse`，读 **`.data.session`**：`{ubi, stoken, bduss, ptoken}`。
- 拼 Cookie（在初始 BAIDUID Cookie 基础上追加，按名去重）：`newlogin=1; UBI=<ubi>; STOKEN=<stoken>; BDUSS=<bduss>; PTOKEN=<ptoken>; BDUSS_BFESS=<bduss>; STOKEN_BFESS=<stoken>; PTOKEN_BFESS=<ptoken>; UBI_BFESS=<ubi>`。

#### 步骤 ④：补齐 Cookie（vEr）

`GET https://passport.baidu.com/v3/login/api/auth/?return_type=5&tpl=netdisk&u=https%3A%2F%2Fpan.baidu.com%2Fdisk%2Fmain`（头 `dA(上一步Cookie)`，`maxRedirects: 0`）→ 取响应 `Location` 再 GET 一次，从后者 `set-cookie` 里补：`csrfToken、BAIDUID、BAIDUID_BFESS、STOKEN、PANPSC`（按名覆盖）。失败不抛错，直接返回已有 Cookie。最终结果存 `/pan/baidu/cookie`。

#### 过期 / 刷新

- **无刷新接口、无 refresh_token、无过期时间字段。** bundle 里百度类（`H1`）没有任何 refresh 逻辑（全文搜到的 `refreshToken` 方法属于光鸭 `Zy` 类，与百度无关）。
- 失效判定：① `getJson` / `postForm` 收到 HTTP 401/403 即抛“百度 Cookie 已失效，请重新登录”；② `getUserUid()` 调 `https://mbd.baidu.com/userx/v1/info/get?appname=baiduboxapp&fields=%5B%22bg_image%22,%22member%22,%22uid%22,%22avatar%22,%22avatar_member%22%5D&client&clientfrom&lang=zh-cn&tpl&ttt`（头 `browserHeaders`：app UA + Accept + Accept-Language + Cookie），在响应文本里正则取 `"uid":"<数字>"`；若文本含 `BDUSS失效` 则报 Cookie 已失效。`bdstoken` 每次现取（见 §3），不缓存。
- 结论：百度 Cookie 失效后**只能重新扫码**，没有静默续期。

### 2. 分享链解析流程

- 分享链接格式：`https://pan.baidu.com/s/1<一串字符>`（识别正则 `Br0.baidu = /https?:\/\/pan\.baidu\.com\/s\/[A-Za-z0-9_-]+/i`）。内部解析（`getInitBaseInfo`，约 offset 4150494）：
  1. 先 `O2e(rawUrl, headers)`：GET 原链接（`maxRedirects: 0`）取响应头 `Location`（短链跳转一次）；无 Location 则用原链接。
  2. `surl`：优先取跳转后 URL 的 `?surl=` 参数（`D2e`），否则用正则 `CDt = /\/s\/1?([A-Za-z0-9_-]+)/` 从链接里抠（注意 `1?`：`/s/1Ab…` 中的 `1` 是可选前缀，取到的是 `1` 后面的部分）。取不到即抛“百度分享 shorturl 解析失败”。
  3. `pwd`：只从 URL（原链接或跳转后）的 `?pwd=` 参数取（`D2e`）。**不解析“提取码”文本**（与夸克 `fTr` 不同）；链接文本里写提取码而 URL 没带 `?pwd=` 时，bundle 认不到——未确认是否另有上层处理。
  4. `tempCookie`：初始 = 登录 Cookie 但**去掉其中的 `BDCLND`**（`IDt`）；若有 `pwd`，调 `getRandsk` 换 `randsk` 后把 `BDCLND=<randsk>` 写回 tempCookie（`B2e` 按名替换）。
- 流程（`H1` 类，约 offset 4143400）：
  1. `getRandsk(surl, pwd, cookie)`（有提取码才调）：`POST https://pan.baidu.com/share/verify?t=<毫秒>&surl=<urlencoded>`，form 体 `{pwd}`，头 `postHeaders(cookie)`（见 §3）。成功判定 **`errno === 0`**，读 **`randsk`**；否则抛 `show_msg || errmsg || "百度提取码校验失败"`。
  2. `getRootFolder({surl, pwd, tempCookie})`：分页 `GET share/list?desc=1&showempty=0&page=N&num=100&order=time&shorturl=<surl>&root=1`（头：`headers(tempCookie)`），`errno!==0` 即返回 null。映射（`ms0`）：`uk`、`shareId = share_id`、`list[]` 每项 `{fsId: fs_id, name: server_filename, path, category, isDir: isdir, size}`。`list` 不足一页即停。
  3. `collectFiles`：递归子目录（`maxDepth=3`，每目录最多 20 页）：`getSubFields`：`GET share/list?uk=<uk>&shareid=<shareId>&order=other&desc=1&showempty=0&page=N&num=100&dir=<urlencoded path>&t=<毫秒>`，`errno!==0` 抛错。视频判定（`SDt`）：非目录、非字幕后缀，且 `category==="1"` 或后缀在 `.mp4/.mkv/.mov/.ts/.m3u8/.avi/.flv/.iso/.mp3/.flac/.aac/.m4a` 内。
  4. 主播放线（`loadPlayLinks` → `createPlayLinks`）：要求 Cookie → `shareCookieForToken`（见上：无 pwd 时 tempCookie 即登录 Cookie 去 BDCLND；有 pwd 时 BDCLND=randsk）→ `createFolder("/Wexfnw")`（见 §3 bdstoken）→ `doStore` 转存 → `getDownloadUrl(转存后路径)` → **10 秒后** `scheduleDelete` 删转存件 + 清回收站。`playUrl = downUrl = dlink`（见 §3 B5）。
  5. 无限原画线（`loadUnlimitedLinks` → `createUnlimitedLinks`）：**不转存**。要求 tempCookie 里有 `BDUSS`，且有 `BDCLND`（即**必须有提取码换来的 randsk**，无码分享走不到这条线——无 `BDCLND` 即抛“百度分享 sekey 为空”）；`getUserUid(cookie)` 取当前登录用户 uid；`getDirectShareUrl` 取直链（见 §3 B6）。`playUrl = downUrl`，播放头为 `dlnaPlayerHeaders()`（只有 DLNA UA，**无 Cookie**）。

### 3. 接口清单（百度）

通用头：
- `headers(cookie)`：`User-Agent: <appUserAgent>`、`Origin: https://pan.baidu.com`、`Referer: https://pan.baidu.com/`、`Cookie: <cookie>`。
- `postHeaders(cookie)`：同上 + `Accept: application/json, text/plain, */*` + `Content-Type: application/x-www-form-urlencoded`（POST 一律 form 体，`URLSearchParams`）。
- `playerHeaders()`：只有 `User-Agent: <playerUserAgent>`（**无 Cookie**，用于跟 `dlink` 的 302 跳转）。
- `dlnaHeaders(cookie)`：`User-Agent: <dlnaUserAgent>` + `Accept` + `Accept-Language: zh,en-GB;q=0.9,en-US;q=0.8,en;q=0.7,zh-CN;q=0.6` + `Cookie`。
- `dlnaPlayerHeaders()`：只有 `User-Agent: <dlnaUserAgent>`。
- `browserHeaders(cookie)`：app UA + Accept + Accept-Language + Cookie。
- 超时一律 15s（下载探针 20s）；`getJson`/`postForm` 遇 401/403 抛 Cookie 失效。

| # | 接口 | 方法 | 关键参数 | 返回 JSON 本体关键字段 |
|---|---|---|---|---|
| B1 | `https://passport.baidu.com/v2/api/getqrcode?lp=pc&qrloginfrom=pc&gid=<gid>&callback=tangram_guid_<微秒>&apiver=v3&tt=<微秒>&tpl=netdisk&logPage=traceId%3Apc_loginv5_<毫秒>%2ClogPage%3Aloginv5&_=<微秒>` | GET（取文本） | `gid`=randomUUID 大写；头 `dA("")` | JSONP 文本，正则取：`"sign":"…"`、`"imgurl":"…"`、回调名数字→秒（`tangramGuid`） |
| B2 | 二维码内容 `https://wappass.baidu.com/wp/?qrlogin&t=<tangramGuid秒>&error=0&<imgurl 的 ? 后 query 串>&tpl=netdisk&cmd=login&lp=pc&adapter=3` | —（供扫码渲染） | query 串里 `loginv5_<数字>%` 的数字改写为秒 | — |
| B3 | `https://<imgurl>`（即 `https://passport.baidu.com/…/genimage?…`） | GET（`maxRedirects: 0`） | 头 `dA("")` | 响应头 `set-cookie`：`BAIDUID`、`BAIDUID_BFESS`（初始 Cookie） |
| B4 | `https://passport.baidu.com/channel/unicast?channel_id=<sign>&gid=<gid>&tpl=netdisk&_sdkFrom=1&callback=tangram_guid_<tangramGuid>&apiver=v3&tt=<微秒+3000>&_=<微秒+3000>` | GET（取文本） | 头 `dA(初始Cookie)` | JSONP 文本，正则取 `\"v\":\"([a-f0-9]{32})\"`（32 位 hex） |
| B5 | `https://passport.baidu.com/v3/login/main/qrbdusslogin?v=<微秒+3000>&bduss=<32位hex>&u=https%3A%2F%2Fpan.baidu.com%252Fdisk%252Fmain%253F_at_%253D1742638146821%2523%252Findex%253Fcategory%253Dall&loginVersion=v5&qrcode=1&tpl=netdisk&maskId=&fileId=&apiver=v3&tt=<微秒+3000>&traceid=&time=<秒>&alg=v3&elapsed=1&callback=bd__cbs__tro4ll` | GET（`maxRedirects: 0`；302 则跟 Location 再 GET 一次） | 头 `dA(初始Cookie)`；注意 `u` 里写死的 `_at_=1742638146821` | JSONP `bd__cbs__tro4ll({...})`，反转义后 `JSON.parse`，读 `.data.session`：`ubi、stoken、bduss、ptoken` |
| B6 | `https://passport.baidu.com/v3/login/api/auth/?return_type=5&tpl=netdisk&u=https%3A%2F%2Fpan.baidu.com%2Fdisk%2Fmain` | GET（`maxRedirects: 0`；跟 Location 再 GET 一次） | 头 `dA(上一步Cookie)` | 跟随后的响应 `set-cookie`：`csrfToken、BAIDUID、BAIDUID_BFESS、STOKEN、PANPSC` |
| B7 | `https://pan.baidu.com/share/verify?t=<毫秒>&surl=<urlencoded>` | POST form | 体 `{pwd}`；头 `postHeaders(cookie)` | 成功 `errno===0` → `randsk`；失败看 `show_msg` / `errmsg` |
| B8 | `https://pan.baidu.com/share/list?desc=1&showempty=0&page=<N>&num=100&order=time&shorturl=<surl>&root=1` | GET | 头 `headers(tempCookie)` | `errno===0`；`uk`、`share_id`、`list[]`（`fs_id、server_filename、path、category、isdir、size`） |
| B9 | `https://pan.baidu.com/share/list?uk=<uk>&shareid=<shareId>&order=other&desc=1&showempty=0&page=<N>&num=100&dir=<urlencoded path>&t=<毫秒>` | GET | 头 `headers(tempCookie)` | 同 B8（子目录分页） |
| B10 | `https://pan.baidu.com/share/transfer?shareid=<shareId>&from=<uk>&ondup=newcopy` | POST form | 体 `{fsidlist: "[<fsId>]", path: "/Wexfnw"}`；头 `postHeaders(tempCookie)` | 成功 `errno===0` → `extra.list[0].to`（转存后完整路径） |
| B11 | `https://pan.baidu.com/api/loginStatus?clienttype=1&web=1&channel=web&version=0` | GET | 头 `headers(cookie)` | `login_info.bdstoken`（每次现取） |
| B12 | `https://pan.baidu.com/api/create?a=commit&bdstoken=<bdstoken>&clienttype=0&web=1` | POST form | 体 `{path: "/Wexfnw", isdir: "1", block_list: "[]"}`；头 `postHeaders(cookie)` | 成功 `errno===0`；先 `folderExists`（`GET api/list?…` 查重，见 B13） |
| B13 | `https://pan.baidu.com/api/list?clienttype=0&app_id=250528&web=1&order=time&desc=1&num=100&page=<N>`（根目录）或 `…&dir=<urlencoded /Wexfnw>` | GET | 头 `headers(cookie)` | `list[]`（`path、isdir、server_filename`）；用于查重与列转存目录 |
| B14 | `https://pan.baidu.com/api/mediainfo?type=M3U8_FLV_264_480&path=<urlencoded 转存路径>&origin=dlna&check_blue=1&app_id=250528&devuid=<32位随机大写>\|<9位随机大写>&clienttype=80&channel=android_12_V2238A_bd-netdisk_1024266g&network_type=wifi&version=12.11.9` | GET | 头 `headers(cookie)`；`devuid` 每次随机（`gv(32)\|gv(9)`，字符集 `A-Z0-9`） | **`info.dlink`**；再以 `playerHeaders()`（仅播放 UA）GET 该 dlink（`maxRedirects: 0`）取响应头 `Location`，有则用 Location 替换 |
| B15 | `https://pan.baidu.com/share/list?shareid=<shareId>&uk=<uk>&fid=<fsId>&sekey=<BDCLND>&origin=dlna&devuid=73CED981D0F186D12BC18CAE1684FFD5\|VSRCQTF6W&clienttype=1&channel=android_12_zhao_bd-netdisk_1024266h&version=11.30.2&time=<毫秒>&rand=<签名>` | GET | 头 `dlnaHeaders(cookie)`；`sekey` 即 BDCLND（randsk）；`rand` 签名见下 | 成功 `errno===0`（或 `error_code===0`）；地址用递归搜索 `EDt()`：优先找键名 `dlink/downloadurl/download_url/url` 的 https 值，否则任意 https 字符串 |
| B16 | `https://mbd.baidu.com/userx/v1/info/get?appname=baiduboxapp&fields=%5B%22bg_image%22,%22member%22,%22uid%22,%22avatar%22,%22avatar_member%22%5D&client&clientfrom&lang=zh-cn&tpl&ttt` | GET | 头 `browserHeaders(cookie)` | 响应文本正则取 `"uid":"<数字>"`；含 `BDUSS失效` 即 Cookie 失效 |
| B17 | `https://pan.baidu.com/api/filemanager?async=2&onnest=fail&opera=delete&bdstoken=<bdstoken>&newVerify=1&clienttype=0&web=1` | POST form | 体 `{filelist: JSON.stringify([路径…])}`；头 `postHeaders(cookie)` | —（不校验返回；转存后 10 秒 `scheduleDelete` 触发） |
| B18 | `https://pan.baidu.com/api/recycle/clear?async=1&channel=chunlei&bdstoken=<bdstoken>&clienttype=0&app_id=250528&web=1` | POST form | 体 `{}`；头 `postHeaders(cookie)` | —（删文件后清回收站；不校验返回） |
| B19 | `https://d.pcs.baidu.com/rest/2.0/pcs/file` / `https://sdata.baidupcs.com/rest/2.0/pcs/file` | POST / GET | 仅用于**每日转存下载探针**（`validateDailyDownload`）：`app_id=250528、method=locatedownload/download、check_blue=1、path、version、clienttype、time、rand、devuid、channel、apn_id、freeisp、queryfree、cuid、network_type、deviceid` 等一长串 PCS 参数；取首字节 Range 探活 | 非主链路；播放链路不走 PCS |

**B15 的 `rand` 签名**（`TDt`，约 offset 4160200）：`rand = sha1( sha1(bduss) + uid + "ebrcUYiuxaZv2XGu7KIYKxUrqfnOfpDF" + time + "73CED981D0F186D12BC18CAE1684FFD5|VSRCQTF6W11.30.2ae5821440fab5e1a61a025f014bd8972" )`，其中 `bduss` = 登录 Cookie 里的 BDUSS，`uid` = B16 取到的用户 uid，`time` = 与 URL 里 `time` 参数相同的毫秒字符串，`sha1` 为 hex 小写。另 `devuid` 参数是写死常量 `73CED981D0F186D12BC18CAE1684FFD5|VSRCQTF6W`（与签名字符串里的同一段）。

**B14 的说明**：`type=M3U8_FLV_264_480` 字面像 480p 转码，但 bundle 取的是 `info.dlink`（下载直链）且把这条线标为“原画”；到底是原画还是转码，bundle 内无进一步区分——**未确认**，搬运时以 `dlink` 实测为准。

### 4. 与夸克可复用的部分

- 几乎没有。只有最外层骨架相同：**转存到自己盘 `Wexfnw` → 取地址 → 删转存件**（百度是 10 秒后删 + 清回收站，夸克/UC 是拿到地址后立即删），以及“扫码任务 5 分钟过期、接口超时 15s、分页每页 100、递归最深 3 层”这些通用工程常量。
- 登录、Cookie 形态（`BDUSS/STOKEN/PTOKEN/UBI/BAIDUID/PANPSC/csrfToken` 一长串 vs 夸克 `__pus/__uid` 两个）、分享模型（`surl` + `BDCLND` vs `stoken`）、取流方式（`dlink` + 302 跟随 vs `video_list`/`download_url`）**全部不同**，不能复用夸克代码。

### 5. 百度独有的坑 / 未确认项

1. **无刷新（最大坑）。** 没有 refresh 接口，Cookie 失效只能重新扫码。`bdstoken` 每次现取，`BDUSS` 等会话字段全部存在一条 Cookie 字符串里，丢一个就全线失败。
2. **JSONP + 正则抠字段。** 登录三步全是 JSONP 文本 + 正则（`sign`、`imgurl`、`"v"`、`bd__cbs__tro4ll(...)`），百度一改返回格式就断；`REr` 反转义（`\"`→`"` 等）是手写规则。
3. **时间单位来回换算。** `getqrcode` 用微秒（`Date.now()*1e3`），`tangramGuid` 与 `time` 用秒，`unicast/qrbdusslogin` 的 `tt/v` 用“微秒+3000”；`loginv5_<数字>` 一段还要再除以 1000。抄错一个单位就全错。
4. **写死常量多。** B15 的 `devuid`、`rand` 签名盐（`ebrcUYiuxaZv2XGu7KIYKxUrqfnOfpDF`、`ae5821440fab5e1a61a025f014bd8972`）、`channel=android_12_zhao_bd-netdisk_1024266h`、`version=11.30.2`；B14 的 `channel=android_12_V2238A_bd-netdisk_1024266g`、`version=12.11.9`、`app_id=250528`；B5 的 `u` 参数里写死的 `_at_=1742638146821`（2025-03 的时间戳）；UA 里的 `13.35.7 / 24031PN0DC` 设备指纹。任何一个过期都会断线，且 bundle 内无备用值。
5. **无限原画线要求有提取码。** `createUnlimitedLinks` 必须从 tempCookie 里拿到 `BDUSS` 和 `BDCLND`；`BDCLND` 只能由 `share/verify` 用提取码换来。无码分享没有 `BDCLND`，走不到无限线。主播放线（转存 + `mediainfo`）则无此要求。
6. **步骤 ② 的 32 位 hex 身份未确认。** `channel/unicast` 返回的 `"v"`（32 位 hex）被直接当 `bduss=` 参数传给 `qrbdusslogin`，但它与最终 `session.bduss` 是否同一值、是否只是个一次性通道票据，bundle 内无注释——**未确认**，照抄即可，不要自己“修正”。
7. **`surl` 提取细节。** `CDt` 正则 `/\/s\/1?([A-Za-z0-9_-]+)/`：`/s/1Ab…` 取到的是 `1` 后面的部分；`getInitBaseInfo` 会先跟一次 302 再取 `?surl=`，短链/带参链接不要直接套正则。
8. **提取码只认 `?pwd=`。** `pwd` 只从 URL query 取，不解析“提取码：xxxx”文本；分享文本与链接分离的场景（常见于页面复制）需要上层先把提取码拼进 URL 或直接传参。
9. **转存是同步返回路径。** `share/transfer` 直接返回 `extra.list[0].to`，没有像夸克/UC 那样的 task 轮询；但 `doStore` 失败只看 `errno`，`extra.list[0].to` 为空即抛错。
10. **删除不校验。** `scheduleDelete` 在拿到播放地址 10 秒后触发，`filemanager/delete` 与 `recycle/clear` 的返回都不检查；删失败不会报错，转存件会残留在 `Wexfnw` 里（另有 `cleanupSaveDir` 定期清）。

---

## 三、对照总表（夸克 vs UC vs 百度）

| 维度 | 夸克（已实现） | UC | 百度 |
|---|---|---|---|
| 登录 | uop CAS 扫码 4 步，`__pus/__uid` | 与夸克**同一套**，换域名/client_id（529）+ `ve/ut` 参数；另有 TV Token 第二登录 | 通行证 JSONP 三段式，`BDUSS/STOKEN/PTOKEN/UBI` 会话 Cookie |
| 刷新 | flush 合并 set-cookie（仅内存） | 同夸克；TV Token 另有 `refresh_token` | **无刷新**，失效重扫 |
| 分享标识 | `pan.quark.cn/s/<id>` + 提取码（`?pwd=` 或文本） | `drive.uc.cn/s/<id>`，**提取码恒空** | `pan.baidu.com/s/1<…>`，`surl` + `?pwd=` |
| 分享 token | `POST shareToken {pwd_id, passcode}` → `data.stoken` | 同夸克（`pc-api.uc.cn`） | 无 stoken；`share/verify {pwd}` → `randsk` → Cookie `BDCLND` |
| 详情 | `GET shareDetail` → `data.list[]` | 同夸克 | `GET share/list` → `uk、share_id、list[]` |
| 转存 | save → task 轮询 → `save_as_top_fids[0]` | 同夸克 | `share/transfer` 同步返回 `extra.list[0].to`，无轮询 |
| 原画地址 | `POST file/download` → `data[0].download_url` | 同夸克，但 URL 尾拼 `ut=<pcUt>` | `api/mediainfo` → `info.dlink`（再跟 302） |
| 转码地址 | `POST file/v2/play` → `data.video_list[]` 按清晰度挑 | 同夸克接口，但**取第一条，不排序**；非会员走 TV Token 的 `/file?method=streaming` | 无转码接口（`mediainfo` 的 `dlink` 即播放地址） |
| 无限原画 | 无（夸克用社交会话加速下载） | `POST shareDownloadUrl`（无 Cookie）→ `download_url` | `share/list?…&sekey=<BDCLND>` + sha1 `rand` 签名 → 递归找 `dlink` |
| 转存清理 | 立即删 | 立即删 | 10 秒后删 + 清回收站 |
| 临时目录 | `Wexfnw` | `Wexfnw` | `Wexfnw` |

### 建议的搬运顺序

1. **UC Cookie 登录 + 分享主链路**：与夸克重合度最高，先搬；`ut` 按 §一-5 第 1 条实测定取法（不要先写死猜测）。
2. **UC TV Token**：只在非会员转码播放需要时做；注意 `tvSignKey` 与固定设备指纹是 bundle 明文值，直接复用即“共用一个 TV 设备身份”，风控风险未确认。
3. **百度登录 + 主播放线**（verify → share/list → transfer → mediainfo）：独立实现，与夸克无共享代码；先跑通扫码与 `BDUSS` 会话，再接分享。
4. **百度无限原画线**：最后做，依赖 B15 签名常量与 `getUserUid`，且仅适用于有提取码的分享。

---


- 研究对象：`/home/hatch/workspace/tmp/niuer/index.js`（6.6 MB 单文件压缩 JS，2026-11-26 的 bundle）
- 研究方法：python/grep 抠代码 + 对混淆字符串表做小范围 Node 解码验证（只解了 123 `LH` 类用的 `_f/d6` 表；115 `PH` 类用的 `kf/f6` 表未解，但 115 的核心类 `q1`/`si` 是明文，未受影响）
- 读数约定（与任务背景一致）：bundle 是 axios 风格，`response.data` = 响应体 JSON 本体；下文所有字段路径都按 **JSON 本体**写，即 `data.xxx` 指本体里的 `data` 字段，不再多算一层
- 通用约定：全部请求 `timeout 15s`，`validateStatus: () => true`（HTTP 状态码不抛错，由代码自己按 `code/state` 判断）
- 源码定位：115 配置 `si`（约 4191k）、分享类 `q1`（约 4202k）、扫码登录 `startPan115/pollPan115`（约 6453k）、登录任务管理器 `Mte`（约 6443k）；123 配置 `xn`（约 4211k）、鉴权类 `Ky`（约 4212k）、接口类 `Av`（约 4215k）、分享入口 `LH`（约 4223k）
- 凭证路径（`var nTt`）：`pan115={cookie:/pan/pan115/cookie}`（登录类里 credentialId 是 `y115`，指向同一路径）；`pan123={account:/pan/pan123/account, password:/pan/pan123/password, auth:/pan/pan123/auth}`

---

## 一、115 网盘（pan115）

**一句话结论：能搬。登录是标准三段式扫码（取参→查状态→换 Cookie），分享解析不需要转存；最难的是取直链的请求/响应要过 RSA-1024 加解密（`NH` 加密、`OH` 解密，须整段复用），以及 Cookie 只有 UID/CID/SEID/KID 四项、没有刷新接口、过期只能重扫。**

### 1.1 登录方式：扫码（115 App 扫码确认）

共 3 步，对应夸克的“取二维码参数 → 轮询 → 换 cookie”结构，但每一步的接口和凭证形态都不同。

#### 第 1 步：取二维码参数

| 项目 | 内容 |
|---|---|
| 方法 / URL | `GET https://qrcodeapi.115.com/api/1.0/alipaymini/1.0/token/`（注意末尾斜杠，无任何 query 参数） |
| 请求头 | `User-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/111.0.0.0 Safari/537.36 115Browser/26.0.7.2`；`Referer: https://cdnassets.115.com/` |
| 返回 JSON（本体） | `data.uid`、`data.time`、`data.sign`、`data.qrcode`，四项缺一不可，缺了就报“115二维码参数获取失败” |
| `qrcode` 是什么 | **二维码内容文本（待编码的字符串），不是图片 URL**。牛二服务端用 qrcode 库 `toDataURL(qrUrl, {width:300, margin:1})` 本地生成二维码图再返回前端——HGhub 照此做即可：拿 `data.qrcode` 当文本生成二维码 |
| sign 说明 | `sign` 由服务端下发，客户端不参与计算（不像 UC TV 登录那样客户端算 sign）；`uid/time/sign` 三个值原样带到第 2 步 |

#### 第 2 步：查扫码状态（轮询）

| 项目 | 内容 |
|---|---|
| 方法 / URL | `GET https://qrcodeapi.115.com/get/status/?uid=<uid>&time=<time>&sign=<sign>&_=<当前秒>.112`（`_` 参数格式是“秒时间戳 + `.112`”，例如 `&_=<redacted>.112`；三个值都要 URL 编码） |
| 请求头 | 与第 1 步相同（115Browser UA + `Referer: https://cdnassets.115.com/`） |
| 成功判定 | 返回本体 `data.version` **存在且** `data.msg` **不存在/为空**，才算扫码确认；否则一律视为“等待 115 App 扫码确认”，继续等 |
| 超时处理 | 单次 status 请求超时（`ECONNABORTED` 或 message 含 `timeout`）不报错，视为继续等 |
| 轮询节奏（牛二实现里的坑） | 牛二前端对 115 **不自动轮询**：115 在 `isManualLoginProvider` 名单里，扫码后要用户手动点“扫码后点我”才调一次 `poll`（`POST /website/api/login/poll`）；而夸克等是非手动 provider，前端每 1500 ms 自动 poll 一次。HGhub 若要自动轮询，需自己加定时器。登录任务在牛二服务端侧的有效期是 `C0t = 300s`（5 分钟），超时任务作废、提示“二维码已过期，请重新生成” |

#### 第 3 步：换 Cookie

| 项目 | 内容 |
|---|---|
| 方法 / URL | `POST https://passportapi.115.com/app/1.0/alipaymini/1.0/login/qrcode/` |
| 请求体 | `application/x-www-form-urlencoded`，两个字段：`account=<第1步的 uid>`，`app=web` |
| 请求头 | `User-Agent`（115Browser UA）；`Content-Type: application/x-www-form-urlencoded;charset=UTF-8`；`Referer: https://cdnassets.115.com/`；`Origin: https://cdnassets.115.com/` |
| 返回 JSON（本体） | `data.cookie.UID`、`data.cookie.CID`、`data.cookie.SEID`、`data.cookie.KID` |
| Cookie 拼法 | 按顺序拼成一个串：`UID=<值>;CID=<值>;SEID=<值>;KID=<值>`（缺失的项直接跳过不拼；拼出来为空串则报“115登录换取 Cookie 失败”，错误文案取 `data.message`） |
| 存储 | 存到 `/pan/pan115/cookie`（credentialId `y115`） |

#### 登录补充

- **也可手动粘贴 Cookie**：牛二配置中心有 `PUT /website/api/pan115/cookie`，只做一件事——去掉开头的 `Cookie:` 前缀（`v9r`），不校验内容；HGhub 如做手动粘贴入口，照此即可。
- **过期怎么判断**：bundle 里没有任何过期时间字段。判断靠两处：① `checkLogin()` 调 `GET https://webapi.115.com/files?aid=1&cid=0&o=user_ptime&asc=0&offset=0&show_dir=1&limit=40&code=&scid=&snap=0&natsort=1&record_open_time=1&count_folders=1&type=&source=&format=json&star=&is_share=&suffix=&custom_order=&fc_mix=&is_q=`（即 `si.fileListUrl`），看返回本体 `state` 是否为真；② 取直链时 HTTP 401/403 即判 Cookie 失效。**没有刷新接口，过期只能重新扫码。**
- **UA 要求**：全程固定用带 `115Browser/26.0.7.2` 后缀的 UA（见 1.1 第 1 步），不要换成普通 Chrome UA。

### 1.2 分享链解析流程：不需要转存

与夸克“shareToken → shareDetail → save 转存 → task → play → finally 删转存件”不同，**115 不需要先转存**：直接用分享码 + 提取码列目录，再用分享直链接口取播放地址，全程带登录 Cookie（`requireCookie()`，未登录直接报错，不会走到接口）。

#### 链接格式与提取规则

- 识别正则 `Bs0`：`https?://(?:[^/]+\.)?(?:115\.com|115cdn\.com|115vod\.com|anxia\.com)(?:/|$)`；分享码正则 `Ls0`：`/s/([A-Za-z0-9_-]+)`——即链接形如 `https://115.com/s/<分享码>` 或 `https://115cdn.com/s/<分享码>`（也认 `anxia.com` / `115vod.com` 同路径）。
- 提取码正则 `rPt`：`[?&#](?:password|pwd|passcode|receive_code)=([A-Za-z0-9]+)`——从 `?password=` / `?pwd=` / `?passcode=` / `?receive_code=` 后取值；没有则为空串。
- 牛二内部的 playToken（HGhub 可参考此结构）：`JSON {shareCode, receiveCode, fileId, fileName, fileSize}`；线路名 `115原画`，`transcode: false`（只给原画直链，不转码）。

#### 第 1 步：列分享目录

| 项目 | 内容 |
|---|---|
| 方法 / URL | `GET https://115cdn.com/webapi/share/snap`（注意 host 是 `115cdn.com`，不是 `webapi.115.com`） |
| query 参数 | `share_code=<分享码>`，`offset=<页码×40>`，`limit=40`，`asc=1`，`o=file_name`，`receive_code=<提取码，可空串>`，`cid=<文件夹 id，根目录为 "0">` |
| 请求头 | `User-Agent`（115Browser UA）；`Referer: https://115.com`；`Origin: https://115.com`；`Cookie: <1.1 拼好的四项串>` |
| 返回 JSON（本体） | `state` 为真才继续（假则报错，文案取 `error` 或 `msg`）；`data.list[]` 每项：`n`（文件名）、`fid`（文件 id，有则为文件）、`cid`（文件夹 id，有则为文件夹）、`s`（大小） |
| 递归与分页 | 有 `fid` 的是文件，只保留视频/音频扩展名（`XDt`：mp4/webm/avi/wmv/flv/mov/mkv/mpeg/mpg/3gp/ts/m2ts/mp3/wav/aac/flac/m4a/iso）；有 `cid` 的是文件夹，按 `cid` 递归；`pageSize=40`，`maxPage=50`，`maxDepth=3`；一页不满 40 条即停 |

#### 第 2 步：取分享文件直链

| 项目 | 内容 |
|---|---|
| 方法 / URL | `POST https://proapi.115.com/app/share/downurl?t=<当前秒>`（`t` 为秒级时间戳） |
| 请求体 | `application/x-www-form-urlencoded`，单个字段 `data`，值 = `NH(JSON.stringify({share_code, receive_code, file_id}))`——即先把 JSON 加密（见 1.3），再以 `data=<加密串>` 形式提交 |
| 请求头 | `User-Agent`（115Browser UA）；`Cookie: <四项串>`；`Content-Type: application/x-www-form-urlencoded`（**无 Referer/Origin**，与列目录不同） |
| 返回 JSON（本体） | `state` 为真才继续（假则报错，文案取 `error` 或 `msg`）；`data` 是**加密字符串**（不是 JSON），须经 `OH(data)` 解密再 `JSON.parse` |
| 直链字段（解密后 JSON 里） | `ePt()` 的取法，按顺序：① 对象本身的 `url` 是字符串就取它；② `url.url`；③ 任意子对象的 `url.url`。三者都没有即报“115播放地址为空” |
| 播放请求头 | 用列目录那套头（UA + Referer `https://115.com` + Origin + Cookie），并把本次响应 `set-cookie` 的**第一项**以分号截断后追加进 `Cookie`（`tPt()`：取数组第一项，按 `;` 取第 1 段） |

#### 自有盘播放（MyPan，非分享链路，附带）

- `GET https://webapi.115.com/category/get?cid=<文件/文件夹 id>`（同款请求头）→ 取返回本体 `data.pick_code`；
- `POST https://proapi.115.com/app/chrome/downurl?t=<当前秒>`，body 同样是 `data=NH(JSON.stringify({pickcode}))`，同款 post 请求头；
- 返回本体：`state===false 且无 data` 即报错；`data` 同样是加密串，`JSON.parse(OH(data))` 后用 `fpe()` **递归找对象里第一个 `http(s)` 字符串**当播放地址（这个取法很粗暴：只要是 URL 样子的字符串就取）；
- 坑（`Tqt/Iqt`）：`category/get` 返回 `count>0` 且 `file_category != "1"` 且无 `sha1` 时，说明传进去的 id 其实是个文件夹、pick_code 对不上，要先调 `GET https://webapi.115.com/files?aid=1&cid=<id>&o=file_name&asc=1&offset=0&show_dir=1&limit=40&format=json&natsort=1` 按文件名反查出真正的 `fid`，再重调 `category/get`。

### 1.3 115 独有的坑：downurl 加解密（最大难点）

- 请求体 `data` 和响应体 `data` 都不是明文 JSON，而是经 `NH()`（加密）/`OH()`（解密）处理的字符串。**只抄 URL 和参数是跑不通的，必须把 `NH/OH` 及依赖的常量/表整段复用**（它们在 bundle 里是混淆实现，`Ws` 字符串表 + `Ts0` 字节表 + 大整数模幂）。
- 已确认的部分：模幂函数 `Ds0` 就是标准大整数模幂；模数 `Cs0` 是 **1024 bit RSA 模数**（256 位十六进制，首字节 `0x86…`），指数 `Rs0 = 0x10001`（65537）；加密侧按 **117 字节**分块（RSA-1024 PKCS#1 v1.5 的最大明文块），解密侧按 **128 字节**分块；之外还有一层 `KDt/Ts0` 的 XOR 流变换。
- 未完全确认：`JDt` 构造的 128 字节块是否为标准 PKCS#1 v1.5 填充（`0x00 0x02 随机非零 … 0x00 数据`）、XOR 流的密钥派生细节。本轮未把混淆彻底解开——移植时建议**原样搬运 `NH/OH/Ds0/RH/JDt/KDt/Ts0/Cs0/Rs0` 这一组函数与常量**，不要按猜测重写。
- 其他小坑：轮询 URL 的 `_=<秒>.112` 后缀、downurl 的 `?t=<秒>`、分享列目录与取直链的请求头不一样（前者带 Referer/Origin，后者不带）、Cookie 四项缺失项直接跳过不拼、401/403 才知道过期、扫码在牛二前端是手动确认而非自动轮询（见 1.1 第 2 步）。

### 1.4 与夸克的复用对照（115）

| 可复用 | 115 独有 |
|---|---|
| 扫码三段式骨架：取参 → 轮询 → 换凭证；凭证存 credential、登录态校验、15s 超时 | 凭证形态：夸克 `__pus/__uid` + flush 合并；115 是 `UID/CID/SEID/KID` 四项拼串，无 flush |
| 二维码本地生成（内容文本 → qrcode 库画图） | 115 的 `qrcode` 字段即内容文本；轮询成功判定看 `data.version`（夸克看 `message` 含 `ok` + `service_ticket`） |
| 分享“列表 → 直链”两步结构、原画直出（transcode:false） | 夸克分享要 save 转存再删；115 不转存。夸克全程明文 JSON；115 downurl 请求/响应都要过 RSA-1024 加解密 |

---

## 二、123 网盘（pan123）

**一句话结论：能搬，而且比 115 简单得多——标准 JSON、无加解密、无转存；最大的坑是 token 是 JWT（无刷新接口、过期即重登）、分享与下载分 web/app 两套请求头（用错就失败）、以及直链返回后还要把第一个 query 参数 base64 解码一次才是真地址。**

### 2.1 登录方式：账号密码（无扫码）

bundle 里 123 **没有扫码登录**：登录任务 `createTask/start` 只支持 quark/ucCookie/ucToken/baidu/guangya/pan115/pan189，123 不在其中；配置中心对 123 只有账号密码两个输入框。登录即一次账号密码换 JWT。

#### 登录接口

| 项目 | 内容 |
|---|---|
| 方法 / URL | `POST https://login.123pan.com/api/user/sign_in` |
| 请求体 | JSON：`{passport: <账号>, password: <密码>, remember: true}` |
| 请求头（`oPt()`） | `App-Version: 43`；`Content-Type: application/json`；`Referer: https://login.123pan.com/centerlogin?redirect_url=https%3A%2F%2Fwww.123684.com&source_page=website`；`User-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/111.0.0.0 Safari/537.36`（`Ws0()`，普通 Chrome UA，无特殊后缀） |
| 返回 JSON（本体） | HTTP 2xx 且 `data.token` 非空即成功；失败文案取 `data.message` 或 `data.msg` |
| 存储 | token → `/pan/pan123/auth`；账号 → `/pan/pan123/account`；密码 → `/pan/pan123/password` |
| 保存时行为 | 配置中心保存账号密码时，会先删除旧的 `auth`，再**立即调一次 `loginToken()` 验证登录**，失败则保存报错（即“保存即登录验证”） |

#### token 刷新与过期判断

- **没有 refresh_token、没有刷新接口**。`loginToken()` 的逻辑是三级：① 内存里的 token 有效就用；② 否则读存的 `auth`，JWT 解码（`Us0()`：把 token 按 `.` 切三段，取第二段 base64url 解码成 JSON，读 `exp`），`exp > 当前秒 + 60` 才算有效；③ 否则用存的账号密码**重新 POST 一次 `sign_in`**，拿到新 token 存回去。
- 过期判断 = 只看 JWT 的 `exp`（留 60 秒余量）。token 的实际有效期时长由服务端签发决定，bundle 里无固定值——**未确认**具体是几小时/几天。
- 登录态校验 `validateToken()`：`GET` 个人文件列表（见 2.2 自有盘）只取 `limit=1`，HTTP 2xx 且返回本体 `code===0` 即有效。

#### 两套请求头（重点，用错就失败）

| 头 | 内容 | 用在哪 |
|---|---|---|
| `webHeader()` | `User-Agent: <Ws0() Chrome/111>`；`Authorization: Bearer <token>` | 分享列表、个人文件列表、**播放请求头**（分享与自有盘的 play 返回的都是这套） |
| `appHeader()` | `User-Agent: 123pan/2.5.3(<osVersion>;HUAWEI)`；`Authorization: Bearer <token>`；`app-version: 76`；`x-channel: 1007`；`x-app-version: 2.5.3`；`platform: android`；`devicetype: <机型>`；`devicename: HUAWEI`；`devicemodel: <机型>`；`osversion: <系统版本>`；`loginuuid: <去横杠 UUID>` | 分享取直链、个人文件取直链（两个 `download/info` POST） |

- 设备指纹 `initDevice()`：**每次新建 `Ky` 实例时随机生成一次**（进程内固定，重启会变）：`osVersion` 从 `Android_10/11/12/13/14/15` 六档随机；`deviceModel` 从 `Mate-40/Mate-40-Pro/Mate-40-Pro+/Nova-7/Nova-8/Nova-9/Nova-10/Enjoy-20/Mate-50/P50/P60/Mate-X3` 随机；`loginUuid` 为去横杠的随机 UUID。HGhub 移植时可照此随机生成，也可固定一套——bundle 未说明服务端是否校验指纹一致性，**未确认**固定指纹是否可用。

### 2.2 分享链解析流程：不需要转存

与夸克不同，**123 不需要先转存**：分享列表接口直接返回文件，取直链接口直接返回下载地址，不经过自己盘。但注意：**分享列表也要登录态**（调的是 `webHeader()`，带 Bearer token），未登录调不了。

#### 链接格式与提取规则

- 识别正则 `js0`：`https?://(?:www\.123(?:684|865|912|592|pan)\.(?:com|cn)|123(?:684|865|912|592|pan)\.(?:com|cn)|[A-Za-z0-9]+\.share\.[A-Za-z0-9.-]+)(?::\d+)?/(?:s|123pan)/([\w-]+)(?:\.html)?(?:[^\s]*)?`——即域名 `123684/123865/123912/123592/123pan` 的 `.com/.cn`（可带 `www.`），或 `<任意>.share.<任意>`；路径 `/s/<分享码>` 或 `/123pan/<分享码>`（`.html` 可选）。
- 提取码 `cPt()`：① 先找 `?pwd=`，取到 `#` 为止，再去掉非字母数字；② 找不到 `?pwd=` 时，取**第一个 `?` 之后的所有内容**去掉非字母数字当提取码；③ 预处理 `Gs0()`：链接先 `decodeURIComponent`，若无 `?` 但含 `提取码:`，则把 `提取码:` 换成 `?` 再走 ①②。注意第 ② 步很粗暴——`?` 后哪怕不是提取码也会被当成提取码。
- 牛二内部的 playToken：`JSON {shareKey, fileId, s3KeyFlag, etag, fileName, size}`；线路名 `123原画`，`transcode: false`。

#### 第 1 步：列分享目录

| 项目 | 内容 |
|---|---|
| 方法 / URL | `GET https://www.123684.com/b/api/share/get` |
| query 参数 | `limit=100`，`next=<游标，首次为 0>`，`orderBy=file_name`，`orderDirection=asc`，`shareKey=<分享码>`，`SharePwd=<提取码，可空串>`，`ParentFileId=<文件夹 id，根目录为 "0">`，`Page=1` |
| 请求头 | `webHeader()`（Chrome UA + Bearer token） |
| 返回 JSON（本体） | `code===0` 才继续；`code===5103` 或 `5104` = “123分享链接无效或已过期”；其他非 0 报错，文案取 `message` 或 `msg` |
| 列表字段 | `data.InfoList[]` 每项：`FileId`、`FileName`、`S3KeyFlag`、`Etag`、`Size`、`Type`、`Category`、`TrashedAt/UpdateAt/CreateAt`（取来当 remark）；`data.Next` 为下一页游标 |
| 递归与分页 | 文件夹判断：`Type != 0` 即文件夹（另有一条 `Category==0 && Type==1` 也算文件夹）；文件夹递归，`maxShareDepth=3`；分页 `maxPage=100`，`pageSize=100`，`Next<=0` 或一页不满 100 条即停；只保留视频扩展名（`xPt`：mp4/mkv/avi/mov/wmv/flv/ts/m2ts/webm/mpg/mpeg/rmvb/iso） |

#### 第 2 步：取分享文件直链

| 项目 | 内容 |
|---|---|
| 方法 / URL | `POST https://www.123684.com/b/api/share/download/info` |
| 请求体 | JSON：`{ShareKey: <分享码>, FileID: <文件 id>, S3KeyFlag: <...>, Size: <大小>, Etag: <...>}`（字段名首字母大写，见表） |
| 请求头 | `appHeader()`（Android app 那套，不是 webHeader） |
| 返回 JSON（本体） | `data.DownloadURL`（注意大小写：**DownloadURL**，全大写 URL） |
| 直链还要解一次（`sPt()`） | `data.DownloadURL` **不是直接能播的地址**：若字符串含 `filename` 则原样返回；否则取该 URL 的**第一个 query 参数的值**，做 base64 解码，解出来的 UTF-8 字符串才是真实直链。HGhub 必须实现这一步，否则拿到的是一串带 base64 参数的中间 URL |
| 播放请求头 | `webHeader()`（经 `_f` 解码确认：分享 play 返回的 `headers` 是 `this.api.auth.webHeader()`，不是 appHeader） |

#### 自有盘（附带）

- 列表：`GET https://www.123684.com/b/api/file/list/new?driveId=0&limit=100&next=0&orderBy=file_name&orderDirection=asc&parentFileId=<id>&trashed=false&SearchData=&Page=<页码>&OnlyLookAbnormalFile=0&event=homeListFile&operateType=1&inDirectSpace=false`，`webHeader()`，返回本体 `code===0`，`data.InfoList[]`（字段与分享列表相同）。
- 取直链：`POST https://www.123684.com/api/file/download_info`（注意：没有 `/b` 前缀，与分享接口不同），JSON `{driveId: 0, etag, fileId, s3keyFlag, FileName, Size}`，`appHeader()`；返回本体 `data.DownloadUrl`（注意此处是 **DownloadUrl**，只有 U 大写，与分享的 DownloadURL 大小写不同）→ 同样过 `sPt()` 解码；播放请求头 `webHeader()`。

### 2.3 123 独有的坑

- **两个 `download_info` 的返回字段名大小写不同**：分享是 `data.DownloadURL`，自有盘是 `data.DownloadUrl`——抄错就取不到地址。
- **直链要 base64 解一次**（`sPt()`）：第一个 query 参数的值 base64 解码才是真地址；且该解码只在 bundle 内验证过代码逻辑，未实际跑通——真链格式与有效期**未确认**。
- **列表与下载分两套头**：列表/播放用 webHeader（Chrome UA），下载用 appHeader（`123pan/2.5.3` + 华为机型 + `x-channel: 1007` 等）；混用会失败。
- **无刷新接口**：token 过期只能用存的账号密码重登；若用户改了密码，存的密码失效后只能让用户重新输入。
- **提取码 fallback 粗暴**：无 `?pwd=` 时取 `?` 后全部内容当提取码，形如 `?foo=bar` 的链接会被误读。
- **错误码**：分享链接无效/过期专用 `5103/5104`，不要只按 `code!=0` 笼统处理。
- **设备指纹随机**：`osVersion/deviceModel/loginUuid` 每次实例随机生成；固定指纹是否可用**未确认**。

### 2.4 与夸克的复用对照（123）

| 可复用 | 123 独有 |
|---|---|
| 凭证三键存储（账号/密码/token）、登录态校验、分享“列表 → 直链”两步结构、原画直出 | 夸克是扫码 + Cookie（`__pus/__uid`）；123 是账号密码 + JWT Bearer，无扫码 |
| 转存逻辑不需要（123 与 115 一样都不转存；夸克要 save 转存再删） | 夸克直链即最终 URL；123 直链要多一次 base64 解码 |
| 15s 超时、错误文案取 `message/msg` 的模式 | 夸克一套 UA；123 是 web/app 两套头 + 随机华为设备指纹 |

---

## 三、接口总表

### 3.1 115

| # | 方法 | URL | 用途 | 关键参数 | 关键返回字段（本体） |
|---|---|---|---|---|---|
| 1 | GET | `https://qrcodeapi.115.com/api/1.0/alipaymini/1.0/token/` | 取扫码参数 | 无；头：115Browser UA + Referer cdnassets.115.com | `data.uid` / `data.time` / `data.sign` / `data.qrcode`（内容文本） |
| 2 | GET | `https://qrcodeapi.115.com/get/status/?uid=&time=&sign=&_=<秒>.112` | 查扫码状态 | `uid/time/sign/_`；同款头 | `data.version` 存在且无 `data.msg` = 已确认 |
| 3 | POST | `https://passportapi.115.com/app/1.0/alipaymini/1.0/login/qrcode/` | 换 Cookie | form `account=<uid>`、`app=web`；头：UA + `Content-Type: application/x-www-form-urlencoded;charset=UTF-8` + Referer/Origin cdnassets.115.com | `data.cookie.{UID,CID,SEID,KID}` → 拼 `UID=…;CID=…;SEID=…;KID=…` |
| 4 | GET | `https://115cdn.com/webapi/share/snap` | 列分享目录 | `share_code/offset/limit=40/asc=1/o=file_name/receive_code/cid`；头：UA + Referer/Origin `https://115.com` + Cookie | `state`；`data.list[].{n,fid,cid,s}` |
| 5 | POST | `https://proapi.115.com/app/share/downurl?t=<秒>` | 取分享直链 | form `data=NH({share_code,receive_code,file_id})`；头：UA + Cookie + `Content-Type: application/x-www-form-urlencoded` | `state`；`data`（加密串→`OH` 解密→JSON）→ `url` 或 `url.url` |
| 6 | GET | `https://webapi.115.com/files?aid=1&cid=0&o=user_ptime&asc=0&offset=0&show_dir=1&limit=40&code=&scid=&snap=0&natsort=1&record_open_time=1&count_folders=1&type=&source=&format=json&star=&is_share=&suffix=&custom_order=&fc_mix=&is_q=` | 登录态校验 | 无；同款通用头 + Cookie | `state` 为真 = 有效 |
| 7 | GET | `https://webapi.115.com/category/get?cid=` | 自有盘取 pick_code | `cid`；通用头 + Cookie | `data.pick_code` |
| 8 | POST | `https://proapi.115.com/app/chrome/downurl?t=<秒>` | 自有盘取直链 | form `data=NH({pickcode})`；post 头 | `state`；`data`（加密串→`OH` 解密→JSON）→ 递归找第一个 http(s) 串 |

### 3.2 123

| # | 方法 | URL | 用途 | 关键参数 | 关键返回字段（本体） |
|---|---|---|---|---|---|
| 1 | POST | `https://login.123pan.com/api/user/sign_in` | 账号密码登录 | JSON `{passport, password, remember:true}`；头：`App-Version: 43` + `Content-Type: application/json` + Referer（centerlogin）+ Chrome/111 UA | `data.token`（JWT） |
| 2 | GET | `https://www.123684.com/b/api/file/list/new` | 个人文件列表 / 登录态校验 | `driveId=0&limit=100&next=0&orderBy=file_name&orderDirection=asc&parentFileId&trashed=false&SearchData=&Page&OnlyLookAbnormalFile=0&event=homeListFile&operateType=1&inDirectSpace=false`；`webHeader()` | `code===0`；`data.InfoList[].{FileId,FileName,S3KeyFlag,Etag,Size,Type,Category}` |
| 3 | GET | `https://www.123684.com/b/api/share/get` | 列分享目录 | `limit=100&next&orderBy=file_name&orderDirection=asc&shareKey&SharePwd&ParentFileId&Page=1`；`webHeader()` | `code`（0 正常，5103/5104 链接无效或过期）；`data.InfoList[]`（同上）；`data.Next` |
| 4 | POST | `https://www.123684.com/b/api/share/download/info` | 取分享直链 | JSON `{ShareKey, FileID, S3KeyFlag, Size, Etag}`；`appHeader()` | `data.DownloadURL` → `sPt()`（首个 query 参数值 base64 解码）才是真链 |
| 5 | POST | `https://www.123684.com/api/file/download_info` | 取自有盘直链 | JSON `{driveId:0, etag, fileId, s3keyFlag, FileName, Size}`；`appHeader()` | `data.DownloadUrl`（注意大小写）→ 同样 `sPt()` 解码 |

---

## 四、未确认清单（本轮未在 bundle 内找到确切信息，不编）

1. 115 `qrStatus` 返回的 `data.version` 具体语义/取值（bundle 只读 `version` 有无和 `msg` 有无，别无他用）；`data` 里是否还有别的字段。
2. 115 downurl 解密后 JSON 的完整结构（`ePt` 只取 `url`，其他字段未知）；直链有效期、是否需要特定 Referer/UA 才能播。
3. 115 `NH/OH` 的填充细节（`JDt` 构造的 128 字节块是否为标准 PKCS#1 v1.5 填充）与 `KDt/Ts0` XOR 流的密钥派生——只确认了 RSA-1024（模数 `Cs0`、指数 65537）+ 分块尺寸（加密 117 / 解密 128），移植建议整段复用而非重写。
4. 115 Cookie 的实际有效期（bundle 无 exp 字段，只能靠 401/403 与 `checkLogin` 的 `state` 被动发现）。
5. 115 分享解析是否必须登录（代码路径上 `requireCookie` 强制要求 Cookie；未登录能否解析分享未在 bundle 内验证）。
6. 123 JWT 的实际有效期时长（只知道按 `exp` 判断，`exp > now+60s` 才用）。
7. 123 `sPt()` 解码出的直链格式与有效期（只验证了代码逻辑，未实际跑通）。
8. 123 随机设备指纹是否会被服务端校验一致性（固定一套指纹是否可用，未验证）。
9. 123 分享链接在 `SharePwd` 为空串时服务端是否接受（代码传空串；未实际验证）。
10. bundle 里另有一套 **Fake115Share**（基于 SQLite 离线库 `fake115share.db` 查分享，与在线接口无关）及 `123panfx.com`（资源论坛站，非 API）——HGhub 不用，此处只提一句以免混淆。

## 五、研究备注

- 本报告只做研究，未写实现代码、未改 HGhub 文件。
- 原始抠代码的中间产物在 `/tmp/pan-research/raw/`（`123-Ky.txt`、`123-Av.txt`、`d6.js`、`d6t.js`、`d6u.js` 等）；`_f/d6` 解码验证用的 Node 脚本也在其中，可复现 123 `LH` 类的 `webHeader` 结论（分享 play 返回的 headers 是 webHeader，不是 appHeader）。

---


- 研究对象：`/home/hatch/workspace/tmp/niuer/index.js`（6,640,707 字节，压缩单文件），只用 python/grep 抠代码，未全文通读、未改 HGhub、未写实现代码。
- 字段路径约定（按任务要求）：bundle 是 axios 风格，`response.data` 就是响应体本身（已解析的 JSON），`response.data.data` 才是 JSON 里的 `data` 字段。**本报告所有字段路径一律按 JSON 本体写**（如 `sessionKey` 指本体顶层或 `data.sessionKey`，bundle 代码里常两种都兼容读取，报告中写为 `sessionKey（或 data.sessionKey）`）。
- 凭证路径（`var nTt`）：`tyi(pan189)={account:/pan/pan189/account, password:/pan/pan189/password, cookie:/pan/pan189/cookie, refreshCookie:/pan/pan189/refreshCookie}`；`new139={session:/pan/new139/session, device:/pan/new139/device}`；`guangya={token:/pan/guangya/token}`；`thunder={config:/pan/thunder/config}`。另有每日转存日期键 `/dailyTransfer/<id>/date`。
- 优先级：`quark,uc,baidu,pan115,pan123,pan189,new139,guangya,thunder,direct`，direct 永远排最后。
- 通用：bundle 内 HTTP 均为 `M0`（axios 实例），超时多为 15s，`validateStatus:()=>!0`（不按状态码抛错，靠业务字段判断）；139 的免滑块登录另有一套原生 `node:http/https` 直发（`px0`，`rejectUnauthorized:!1`——**不要照抄到 HGhub**）。
- 夸克参照（任务已给，不复述细节）：登录 4 个 GET（二维码 token → 扫码内容 → 轮询 serviceTicket → 换 `__pus/__uid` + flush）；解析 shareToken → shareDetail → save 转存到自己盘 → task → play/download → finally 删转存件。

> 注意：本报告出现的 client_secret / AES key / captcha 算法串等，均为 bundle 里写死的常量（移植时必须原样使用），不是用户的个人凭证。用户自己的账号、密码、token、手机号只存在其配置中心，不在 bundle 里。

---

## 1. 天翼云盘 189（pan189，`jn`，appKey `600100422`）

**一句话结论：能搬，难度中高——分享列表本身匿名可做、播放才要登录，但登录链最长（扫码 / 账号密码 RSA / 短信二验三条路 + Cookie→sessionKey→accessToken→MD5 签名），且账号密码登录在 bundle 里没有图形验证码分支。**

### 1.1 登录方式（三条路，最后都落到同一份 Cookie）

最终形态是 Cookie 字符串（存 `/pan/pan189/cookie`），外加一份 `refreshCookie`（扫码轮询时从 `set-cookie` 存下）。所有播放请求都从 Cookie 派生 `sessionKey → accessToken`（见 1.2）。配置中心同时提供：扫码登录（PanLogin `startPan189/pollPan189`）、账号密码登录（`PUT /website/api/pan189/account`）、短信二验（`verifySms`）。

**（A）扫码登录**

1. 生成随机 browserId：16 字节随机 hex（`e3.randomBytes(16).toString("hex")`）。
2. `GET https://cloud.189.cn/api/portal/loginUrl.action?redirectURL=https%3A%2F%2Fcloud.189.cn%2Fweb%2Fredirect.html&defaultSaveName=3&defaultSaveNameCheck=uncheck&browserId=<browserId>`，`maxRedirects:0`，只取响应头 `location`（`HR()`）；再对该 location 同样取一次 `location`，得最终 URL（`index`）。
3. 从最终 URL query 取 `lt`、`reqId`（正则 `[?&]lt=([^&]+)`、`[?&]reqId=([^&]+)`）；缺失则报“二维码登录参数获取失败”。
4. `POST https://open.e.189.cn/api/logbox/oauth2/appConf.do`，form：`{version:"2.0", appKey:"cloud"}`，头：`User-Agent`（Chrome 111 Win10）、`Content-Type: application/x-www-form-urlencoded; charset=UTF-8`、`Referer: <index>`、`lt`、`reqId`。读本体 `data.returnUrl / data.paramId / data.appKey / data.clientType`（`F2e()`：`data` 字段或本体本身）。
5. `POST https://open.e.189.cn/api/logbox/oauth2/getUUID.do`，空 form，同头。读本体 `data.encryuuid / data.uuid`；缺失报“二维码获取失败”。
6. 返回给前端：`qrUrl = uuid`（**注意：bundle 直接把 `uuid` 字符串当二维码内容返回，未再拼 URL**，前端按此渲染二维码；uuid 本身是否就是 URL 未在 bundle 内确认——见“未确认”）。
7. 轮询 `POST https://open.e.189.cn/api/logbox/oauth2/qrcodeLoginState.do`，form：`{appId:<appKey或"cloud">, encryuuid, date:<CEr 格式 `yyyy-MM-ddHH:mm:ss.SSS`>, uuid, returnUrl, clientType, timeStamp:<Date.now() 毫秒>, state:"", isOauth2:"false", cb_SaveName:"0", paramId}`，头：同上（`Referer: <index>`、`reqId`）。
   - 返回 JSON（可能是字符串，需先 `JSON.parse`）：`status`（本体顶层）。`status != "0"` → 继续等待，文案取 `msg/message/result`。
   - `status == "0"`：先把本次响应 `set-cookie` 拼成 Cookie 串存为 `refreshCookie`；取 `redirectUrl || toUrl`，跟随最多 8 次重定向收集全部 `set-cookie`（`_v()`），拼成 Cookie 存为 `/pan/pan189/cookie`。无跳转地址 → 报“扫码成功，但没有返回跳转地址”。

**（B）账号密码登录（`kv` 类）**

1. `GET https://m.cloud.189.cn/udb/udb_login.jsp?pageId=1&pageKey=default&clientType=wap&redirectURL=https://m.cloud.189.cn/zhuanti/2021/shakeLottery/index.html`（UA 为桌面 Chrome 111），从返回 HTML 里正则抠出 `https://open.e.189.cn/api/logbox/oauth2/(wap/)?autoLogin.do?...` 的 URL；抠不到报“未获取到自动登录地址”。
2. 跟随该 URL 最多 8 次重定向收集 Cookie，得 `temporaryCookie`。
3. 把 URL 中的 `autoLogin` 换成 `appConf` 后 `GET`（头：`Referer: <udb_login.jsp>` + 临时 Cookie），读 `lt / returnUrl / paramId`。
4. 取 RSA 公钥：`POST https://open.e.189.cn/api/logbox/config/encryptConf.do`，空 form，头 `Content-Type: application/x-www-form-urlencoded; charset=UTF-8`、`Referer: https://open.e.189.cn/`。读 `data.pubKey || data.publicKey`。四项（lt/returnUrl/paramId/publicKey）缺一不可。
5. RSA 加密（`MH()`）：公钥不足 `BEGIN PUBLIC KEY` 时按 64 字符折行补 PEM 头尾；`node:crypto publicEncrypt({padding: RSA_PKCS1_PADDING}, utf8)`，输出 **hex**；发送时包成 `` `{NRP}\n<hex>` ``（账号和密码都如此）。
6. `POST https://open.e.189.cn/api/logbox/oauth2/loginSubmit.do`，form：`{appKey:"cloud", accountType:"01", userName:"{NRP}\n<RSA(账号)>", password:"{NRP}\n<RSA(密码)>", validateCode:"", captchaToken:"", returnUrl, cb_SaveName:"3", mailSuffix:"@189.cn", version:"v2.0", paramId}`，头 `U2e()`：桌面 UA + form Content-Type + `Referer: https://open.e.189.cn/` + `lt`。`maxRedirects:0`。
   - 返回 JSON（字符串时先 parse）：`result || code == "0"` → 取 `toUrl || redirectUrl || 响应头 location`，跟随重定向收集 Cookie → 存 `cookie` + 存账号密码 → 成功。
   - 否则若返回含 `mobile`：先 `POST https://open.e.189.cn/api/logbox/oauth2/sendSmsCodeForSecondAuth.do`，form `{mobile, appKey:"cloud"}`，`result/code == "0"` 才算发送成功 → 返回 `{sms:true}`，等用户输 6 位短信码走（C）。
   - 否则失败，文案取 `msg/message`。
   - **坑：`validateCode` 与 `captchaToken` 在 bundle 里恒为空字符串——服务端一旦要求图形验证码，此路无解（bundle 内无验证码分支）。**
7. **（C）短信二验**：`POST https://open.e.189.cn/api/logbox/oauth2/submitForSecondAuth.do`，form：`{mobile, appKey:"cloud", accountType:"01", userName:"{NRP}\n<RSA(账号)>", epd:"{NRP}\n<RSA(短信码)>", returnUrl, cb_SaveName:"1", isOauth2:"false", state:"", paramId}`（注意密码字段名是 `epd` 不是 `password`）。成功同样取 `toUrl || redirectUrl || location` → 跟随收集 Cookie → 存 Cookie + 账号密码。

**（D）Cookie 有效性与刷新（`z1` 类，播放前必走 `ensureCookie()`）**

1. `isCookieValid(cookie)`：`GET https://m.cloud.189.cn/v2/getUserBriefInfo.action`，头 `rs(cookie)`（桌面 UA + `Accept: application/json;charset=UTF-8` + `Cookie`）。有效当且仅当返回 JSON 里有 `sessionKey（或 data.sessionKey）`。
2. `ensureCookie()` 顺序：现 Cookie 有效 → 直接用；否则 `refreshCookie()` → 校验通过则用（并清空内存 accessToken）；否则若存有账号密码 → 自动走（B）账号密码登录（失败且 `sms:true` 时抛“自动登录需要短信验证，请到配置中心完成登录”，**不自动发短信**）；否则按有无旧 Cookie 抛“Cookie 已失效，请重新配置”或“请先配置扫码登录或账号密码登录”。
3. `refreshCookie()`：`loginUrl.action`（`V2e()`，**默认 browserId 写死 `017ddd49de16b04d7a7b873e3e7fc909`**，与扫码的随机值不同）→ 取一次 `location`（带旧 Cookie）→ 再用 `refreshCookie` 取一次 `location` → 跟随最多 8 次重定向收集 Cookie → 用新 Cookie 里的 `JSESSIONID`、`COOKIE_LOGIN_USER` 两项覆盖旧 Cookie 对应项（`zs0()`），存回并清空 accessToken。任一步拿不到 location / 抛错 → 返回 `""`（静默失败，交给上层）。
4. **accessToken 没有独立过期字段**：`fetchAccessToken()` 只做内存缓存（`this.accessToken`，Cookie 变就清空）；有效性完全由 Cookie 有效性兜底。流程见 1.2。

### 1.2 Cookie → sessionKey → accessToken（播放前置）

1. `GET https://m.cloud.189.cn/v2/getUserBriefInfo.action`（`ensureCookie()` 后的 Cookie），读 `sessionKey（或 data.sessionKey）`；无则抛“sessionKey 获取失败，请重新配置 Cookie”。
2. `Signature = MD5("AppKey=600100422&Timestamp=<Date.now() 毫秒>&sessionKey=<sessionKey>")`（`pPt()`，hex 小写）。
3. `GET https://api.cloud.189.cn/open/oauth2/getAccessTokenBySsKey.action?sessionKey=<urlencode>`，头：`rs(cookie)` + `Signature` + `Timestamp`（同上毫秒串）+ `AppKey: 600100422` + `Sign-Type: 1`。读 `accessToken（或 data.accessToken）`；无则抛错，文案取 `message || res_message || statusText`。
4. 同 Cookie 下 accessToken 内存复用（`this.accessToken && cookie === currentCookie` 时直接返回）。

### 1.3 分享链解析流程（`UH` / `$H` 类；与夸克不同：**列表匿名、播放才登录、无转存、无删除**）

- 分享链接识别：`Xs0()`：`https?://(cloud.189.cn|content.21cn.com)/` 即算 189（`Br0.pan189` 同）。提取（`ex0()`，先 `decodeURIComponent`）：
  - `shareId`：`cloud.189.cn/t/([A-Za-z0-9]+)`，否则 `?code= / ?shareCode=([A-Za-z0-9]+)`；两者都没有 → “不是有效的天翼网盘分享链接”。
  - `passCode`（访问码）：`(?:访问码|提取码|pwd|accessCode)[:：=\s]*([A-Za-z0-9]+)`；无则 `""`。
- `shareInfo({shareId, passCode})`：`GET https://cloud.189.cn/api/open/share/getShareInfoByCodeV2.action?noCache=<随机数>&shareCode=<urlencode(shareId 或 "shareId（访问码：passCode）")>`，头 `shareHeaders()`：桌面 UA + `Accept: application/json;charset=UTF-8` + `Referer: https://cloud.189.cn/web/share?code=<urlencode(同上 shareCode 串)>` + `Sign-Type: 1` + **`browser-id: 3e7c817cbd911a2f917b42518d320fb8`（写死）**；有访问码时另加 `Cookie: share_<shareId>=<passCode>`。成功判定：`res_code/code` 为空或 `0/200`；错误映射 `Ks0()`：`ShareInfoNotFound/-1/ShareNotFound` → 链接失效或已取消；`AccessCodeError/InvalidAccessCode/SharePwdError` → 访问码错误或缺失；`InvalidSessionKey/InvalidAccessToken/401` → Cookie 失效。读字段（取 `fileId||shareId` 的那层，否则 `data || file`）：`fileId（或 fileIdStr/file_id）`、`shareId（或 share_id）`、`fileName（或 name）`、`shareMode（或 shareModeStr）`、`isFolder（===true/1 或 fileType==="folder"）`、`size`。缺 fileId/shareId 即抛错。
- 非文件夹且文件名是视频（`Zs0()` 后缀：`mp4|mkv|avi|mov|wmv|flv|ts|m2ts|webm|mpg|mpeg|rmvb|iso`，不区分大小写）→ 直接作为一个文件；否则递归 `listFolder`：
  - `GET https://cloud.189.cn/api/open/share/listShareDir.action`，query：`noCache=<随机>`、`pageNum`（从 1 起）、`pageSize=60`、`fileId=<当前目录 id>`、`shareDirFileId=<同上>`、`isFolder=<true/false>`、`shareId`、`shareMode`、`iconOption=5`、`orderBy=filename`、`descending=false`、`accessCode=<passCode>`；头同 `shareHeaders(shareId, passCode)`。
  - 读 `fileListAO（或 data.fileListAO / fileList / data.fileList）` → `fileList[]`（文件：`id || fileId`、`name || fileName`、`size || fileSize`，只保留视频后缀）与 `folderList[]`（`id || fileId`、`name || fileName`，递归）。页内文件+文件夹数 `< 60` 停止；最多 `maxPage=30` 页、递归深度 `maxShareDepth=4`。结果按路径+文件名中文排序（`hPt()`）。
- `loadOriginal({shareId, fileId, ...})`（播放）：
  1. `fetchAccessToken()`（见 1.2）。
  2. `Signature = MD5("AccessToken=<accessToken>&Timestamp=<毫秒>&dt=1&fileId=<fileId>&shareId=<shareId>")`（`bPt()`，与 `pPt()` 同为 MD5 hex）。
  3. `GET https://api.cloud.189.cn/open/file/getFileDownloadUrl.action?fileId=<urlencode>&dt=1&shareId=<urlencode>`，头 `downloadHeaders()`：`rs(currentCookie)` + `Signature` + `Timestamp` + `Sign-Type: 1` + `accessToken`。读 `fileDownloadUrl（或 data.fileDownloadUrl）`，若本体是字符串化数据则再用 `gPt()` 按 `<fileDownloadUrl>...</fileDownloadUrl>` 正则抠；去 `amp;` 转义。
  4. 对拿到的下载地址再 `GET` 一次（`maxRedirects:0`，`mPt()`）取响应头 `location` 做最终 URL（拿不到就用原地址）。返回 `{url, headers: rs()（无 Cookie 的桌面 UA）, proxy:false}`——**播放直连，无代理**。
- `resolvePlay` 的 playToken 是 `{shareId, fileId, fileName, size}`（JSON 串）；`format` 仅 `.iso → video/x-iso`，其余 `""`；`capabilities.transcode = false`（只有原画）。

### 1.4 接口清单（189）

| 用途 | 方法 / URL | 关键参数 | 返回读取（JSON 本体） |
|---|---|---|---|
| 扫码入口 | GET `cloud.189.cn/api/portal/loginUrl.action?redirectURL=…%2Fweb%2Fredirect.html&defaultSaveName=3&defaultSaveNameCheck=uncheck&browserId=<hex>` | browserId（扫码：随机 16 字节 hex；刷新：写死 `017ddd49de16b04d7a7b873e3e7fc909`） | 响应头 `location`（两次） |
| 扫码 appConf | POST `open.e.189.cn/api/logbox/oauth2/appConf.do` | form `version=2.0, appKey=cloud`；头 `Referer=<index>、lt、reqId` | `data.returnUrl / data.paramId / data.appKey / data.clientType` |
| 扫码取 UUID | POST `open.e.189.cn/api/logbox/oauth2/getUUID.do` | 空 form；同头 | `data.encryuuid / data.uuid`（`uuid` 即 qrUrl） |
| 扫码轮询 | POST `open.e.189.cn/api/logbox/oauth2/qrcodeLoginState.do` | form `appId, encryuuid, date(yyyy-MM-ddHH:mm:ss.SSS), uuid, returnUrl, clientType, timeStamp(毫秒), state="", isOauth2="false", cb_SaveName="0", paramId`；头 `Referer=<index>、reqId` | `status（=="0" 成功）/ msg/message/result；redirectUrl / toUrl`；响应头 `set-cookie` → refreshCookie |
| 账号登录入口页 | GET `m.cloud.189.cn/udb/udb_login.jsp?pageId=1&pageKey=default&clientType=wap&redirectURL=https://m.cloud.189.cn/zhuanti/2021/shakeLottery/index.html` | — | HTML 中 `open.e.189.cn/api/logbox/oauth2/(wap/)?autoLogin.do?...` URL |
| 账号 appConf | GET 上址 `autoLogin→appConf` | 头 `Referer=<udb 页>` + 临时 Cookie | `lt / returnUrl / paramId` |
| RSA 公钥 | POST `open.e.189.cn/api/logbox/config/encryptConf.do` | 空 form；头 `Referer: https://open.e.189.cn/` | `data.pubKey（或 data.publicKey）` |
| 账号提交 | POST `open.e.189.cn/api/logbox/oauth2/loginSubmit.do` | form 见 1.1(B)6；头 `Referer: https://open.e.189.cn/、lt` | `result/code（=="0" 成功）/ toUrl / redirectUrl / mobile（有则转短信二验）；msg/message` |
| 发短信 | POST `open.e.189.cn/api/logbox/oauth2/sendSmsCodeForSecondAuth.do` | form `{mobile, appKey:"cloud"}` | `result/code（=="0" 成功）` |
| 短信二验提交 | POST `open.e.189.cn/api/logbox/oauth2/submitForSecondAuth.do` | form 见 1.1(C)（密码字段 `epd`） | `toUrl / redirectUrl`（+ 响应头 location） |
| Cookie 校验 / 取 sessionKey | GET `m.cloud.189.cn/v2/getUserBriefInfo.action` | 头 `Cookie` | `sessionKey（或 data.sessionKey）` |
| 换 accessToken | GET `api.cloud.189.cn/open/oauth2/getAccessTokenBySsKey.action?sessionKey=<urlencode>` | 头 `Signature=MD5(AppKey=600100422&Timestamp=<毫秒>&sessionKey=…)、Timestamp、AppKey: 600100422、Sign-Type: 1、Cookie` | `accessToken（或 data.accessToken）；message / res_message` |
| 分享信息 | GET `cloud.189.cn/api/open/share/getShareInfoByCodeV2.action?noCache=<随机>&shareCode=<…>` | 头 `Referer: cloud.189.cn/web/share?code=…、Sign-Type: 1、browser-id: 3e7c817cbd911a2f917b42518d320fb8`；有码加 `Cookie: share_<id>=<码>` | `fileId / shareId / fileName / shareMode / isFolder / size；res_code/code、res_message/message` |
| 分享目录 | GET `cloud.189.cn/api/open/share/listShareDir.action` | query 见 1.3；头同上 | `fileListAO（或 data.fileListAO）.fileList[] / .folderList[]`（`id/fileId、name/fileName、size/fileSize`） |
| 播放地址 | GET `api.cloud.189.cn/open/file/getFileDownloadUrl.action?fileId=<>&dt=1&shareId=<>` | 头 `Signature=MD5(AccessToken=…&Timestamp=…&dt=1&fileId=…&shareId=…)、Timestamp、Sign-Type: 1、accessToken、Cookie` | `fileDownloadUrl（或 data.fileDownloadUrl）`；再跟一次重定向取 `location` |
| （个人盘·非分享链）个人文件列表 | GET `cloud.189.cn/api/open/file/listFiles.action?noCache=<随机>&pageSize=100&pageNum=<>&mediaType=0&folderId=<-11 默认>&iconOption=5&orderBy=filename&descending=false` | 头为签名头（`p60()`：`AccessToken + Timestamp` 的 MD5，见 `dpe()`） | `fileListAO（或 data.fileListAO）.folderList[] / fileList[]` |
| （个人盘·非分享链）单个文件信息 | GET `cloud.189.cn/api/portal/getFileInfo.action?noCache=<随机>&fileId=<>` | 同上签名头 | `downloadUrl` |
| （家庭共享·非分享链）家庭列表 / 目录 / 下载地址 | GET `api.cloud.189.cn/open/family/manage/getFamilyList.action`；GET `api.cloud.189.cn/open/family/file/listFiles.action?…`；GET `api.cloud.189.cn/open/family/file/getFileDownloadUrl.action?…` | 同上签名头（`familyId + fileId + type=1` 参与签名） | `familyInfoResp[0].familyId`；`fileListAO…`；`fileDownloadUrl` |

### 1.5 可复用 vs 独有坑

- 可复用：扫码“入口 URL → 跟重定向拿参数 → appConf/getUUID → 轮询状态 → 跟跳转收 Cookie”的骨架与夸克同构；分享“先拿信息、再递归列目录、只留视频后缀、最后取直链”的骨架也可复用。
- 独有坑：
  - 三层凭证链（Cookie → sessionKey → accessToken）+ 两处 MD5 签名（`AppKey/Timestamp/sessionKey`、`AccessToken/Timestamp/dt/fileId/shareId`），`Timestamp` 是**毫秒**（`Date.now()`），不是秒；`Sign-Type: 1` 与 `browser-id` 写死值缺一不可。
  - RSA：账号/密码先 `{NRP}\n` + RSA_PKCS1_PADDING hex，公钥每次现取（`encryptConf.do`）。
  - 账号密码自动登录失败时**必须能回落到人工短信二验**，自动流程到此为止；且无图形验证码分支。
  - accessToken 无过期时间字段，不靠 `expires_in` 判断，只靠 Cookie 校验；`refreshCookie` 的刷新是“走登录页重定向链、替换两个 Cookie 项”的旁门做法，不是标准 refresh_token 接口。
  - 分享列表不需要登录也能跑（`shareInfo/listShareDir` 只用 `browser-id` + Referer），只有 `loadOriginal` 要 accessToken——不要像夸克那样把登录卡在解析第一步。
- 未确认：`uuid` 作为二维码内容时前端如何渲染（bundle 只返回 `qrUrl: uuid`，未拼 `https://…` 形式的二维码 URL）；扫码二维码有效期（bundle 内无过期时间字段）；`content.21cn.com` 域名的分享链接是否与 `cloud.189.cn` 完全同构（仅识别层出现，未见单独处理）；个人盘/家庭共享三组接口与分享链无关，仅在 `MyPan`（个人盘浏览）里用，分享播放不需要。

---

## 2. 移动云盘 139（new139，`wt`，App 13.1.0 / loginVersion `30131040` / 渠道 `10000023`）

**一句话结论：能搬但最“脏”——没有账号密码、没有扫码，只有手机号短信登录，且登录分“免滑块 AES 加密”与“滑块验证码”两条路，设备指纹是随机生成的假 Android 机型，分享的极速地址匿名可取、原画地址要登录且走自建代理。**

### 2.1 登录方式：手机号 + 6 位短信码（唯一入口）

凭证只有两样：`session`（`/pan/new139/session`，JSON 串）与 `device`（`/pan/new139/device`，JSON 串）。没有扫码、没有账号密码登录。配置中心入口是发码与输码登录两个后端接口（`POST /website/api/new139/sms/send` 与 `POST /website/api/new139/sms/login`）。

**device 是什么（`Vd()/ix0()`）：**首次使用时从 41 组写死的机型表（OPPO PMT110/PKH110、vivo V2303A、iQOO、小米/Redmi、HONOR、HUAWEI、OnePlus、realme、Meizu、ZTE 等，Android 12–16 + 屏幕分辨率）中**随机挑一组**，再生成 `deviceId` = 16 字节随机 hex（大写）。拼出：
- `deviceInfo` = `1|127.0.0.1|1|13.1.0|<品牌>|<型号>|<deviceId>|02-00-00-00-00-00|<Android 版本>|<屏幕>|zh|||||000|0|`（竖线连接）
- `userAgent` = `android|<型号>|<Android 版本>|mCloud13.1.0-000`
- 存 `{brand, model, os, screen, appVersion:"13.1.0", deviceId, deviceInfo, userAgent, createdAt}`。之后一直复用同一份（`Vd()` 读缓存，`tx0()` 才重新随机）。**注意：device 是本地随机伪造的，不是服务端下发的；换 device 会导致服务端认不出旧 session。**
- 另一组头（`zR()`，用于短信/登录）：把 `deviceInfo` 里的 `|000|0|` 换成 `|032|0|`、`userAgent` 里 `-000` 换成 `-032`，`x-MM-Source` 由 `000` 改 `032`，加 `hcy-cool-flag: 1`，`User-Agent: okhttp/4.12.0`。

**发短信（`Gd.sendSms`，先试免滑块、失败再走滑块）：**

- 手机号校验：`^1\d{10}$`。
- （1）免滑块 `cx0(phone, device)`：全部走原生 `node:http/https` 直发（`px0`，`rejectUnauthorized:!1`）+ AES 加解密（`z2e`）：
  1. `POST https://user-njs.yun.139.com/user/sms/getSmsCode`，body 先 AES 加密（见下）：明文 JSON `{clientType:"414", mode:"0", phoneNumber, random:<6 位小写字母随机串 ax0()>, reqType:"3"}`，头 `zR(device)`。用途是“预验证”。
  2. `POST https://user-njs.yun.139.com/user/verfycode`，加密明文 `{account:<手机号>, type:"2"}`。读解密后 JSON 的 `data.puzzleLeft`；无此字段 → 若返回含错误信息则直接抛错，否则抛“接口未返回 puzzleLeft”。
  3. `puzzleLeft` 用 `noSliderPuzzleKey = "CREATPUZZLE03F9A"` AES 解密（`hx0`），得校验串；再 `POST getSmsCode`，加密明文 `{clientType:"414", mode:"0", phoneNumber, puzzleVerfycode:<用同一 key AES 加密后的串 mx0()>, random:<新随机串>, reqType:"3"}`。成功判定 `Y2e()`：`success===true || code=="0" || resultCode=="0"`。成功则记 `loginAttemptMode = "no_slider"`（`/pan/new139/login_attempt`，TTL `PPt = 1800s`）。
  - 加密细节（`mx0/hx0/gx0`）：AES-CBC，key 为 UTF-8 字节（`noSliderApiKey = "2olBaQGYnEKoStYomsd1n7ax"` 24 字节 → **aes-192-cbc**；`noSliderPuzzleKey` 16 字节 → aes-128-cbc；32 字节 → aes-256-cbc，按长度自选）。加密：随机 16 字节 IV 在前，`base64(IV + 密文)`；解密：base64 解后前 16 字节为 IV。响应体本身也是同样方式加密的字符串（去引号后 base64 解）。
  - 风控识别（`ox0()`）：`code=="200059554"` 或 `data.captchaType==2`，或文案含“滑块/图形验证/安全验证/风控” → 抛 `New139NoSliderRiskError`，转（2）。
- （2）滑块 `sendSliderSms(phone, device)`：`POST getSmsCode`（普通 axios `Q2e`，明文 JSON），body `{clientType:"414", mode:"0", phoneNumber, random:"pcpuzh", reqType:"3"}`，头 `WH(device)`（`x-NationCode: +86、x-yun-net-type: 1、x-yun-user-agent、x-DeviceInfo、x-yun-client-info、x-yun-app-channel: 10000023、x-huawei-channelSrc、Content-Type: application/json; charset=utf-8、x-MM-Source: 000、Accept-Language: zh-CN、x-SvcType: 1`）。
  - `success===true` → 已发码，记模式 `"slider"`。
  - `code=="200059554"` 或 `data.captchaType==2` → 返回 `{captcha:true, captchaUrl, loginHeaders}`，前端要打开滑块页：域名 `yun.139.com`，路径 `/fe/captcha/`，query `data` 为 base64 编码的 JSON（含 `captchaType:2`、params（clientType "414"、nationCode "+86"、phoneNumber、reqType "3"）、headers（`x-yun-app-channel` "10000023"、`x-yun-client-info` 为 deviceInfo））。滑完后前端把滑块页的请求头（`x-DeviceInfo / x-yun-client-info / x-NationCode`，`FPt()` 只取这三个）回传给登录接口（`loginHeaders`）。**滑块本身在 bundle 外（yun.139.com 的前端页），HGhub 只能嵌 WebView 走完再取头，不能自己算。**
  - 其他 → 抛错，文案取 `message` 或 `验证码发送失败：<code>`。

**输码登录（`Gd.login(phone, 6 位码, loginHeaders?)`）：**

- 按“发码时记的模式”二选一（`loginAttemptMode`，过期/无记录默认免滑块；若调用方传了 `loginHeaders`（滑块页的头）则强制走滑块路）：
- （1）免滑块 `ux0()`：`POST https://user-njs.yun.139.com/user/thirdlogin`，走原生直发 `px0`。body 先 `CPt()` 加密：明文 JSON `{clienttype:"414", cpid:"58", dycpwd:<短信码>, extInfo:{ifOpenAccount:"1"}, loginMode:"1", msisdn:<手机号>, pintype:"8", version:"30131040"}`；加密 = **AES-128-ECB**（key `noSliderLoginKey = "gB^gGdQHX1l+XteY"`，16 字节），密文再经 `NPt()` 变换——**把密文字节的最后 5 字节移到最前面**——后转 hex 字符串发送。头 `zR(device)` 去掉 `hcy-cool-flag`。响应是 JSON 串，`data` 字段是加密串：先 `OPt()` 逆变换（前 5 字节移到最后）再 AES-128-ECB 解密（`RPt()`），得 JSON。成功判定 `Y2e()` 且有 `data`。
- （2）滑块 `sliderLogin()`：`POST https://user-njs.yun.139.com/user/thirdlogin`（普通 axios `Q2e`，**明文** JSON，同上字段），头 `WH(device)` + `FPt(loginHeaders)`（滑块页回传的三个头）。成功判定 `success===true` 且 `data` 为**字符串**（加密串），再 `UPt()`：AES-128-ECB 解密（key `loginAesKey = "qPqDw263XgFgL3u8"`，16 字节），密文为 hex，`JSON.parse` 得对象。
- 两路成功后都要求 `token（或 authToken）` 与 `userDomainId` 同时存在，否则报“登录成功但缺少 token 或 userDomainId”。拼 session（`yx0()`）：
  - `Authorization: Basic base64("mobile:<手机号>:<token>")`
  - `x-yun-uni: <userDomainId>`
  - 存 `{account, phone, userDomainId, token, headers:{Authorization, "x-yun-uni"}, loginData:<解密后的登录返回全量>, savedAt: Date.now()}`（JSON 串）到 `/pan/new139/session`，并清掉 `login_attempt`。

**token 刷新与过期判断：**

- 有效判定 `Y1(session)`：`headers.Authorization` 与 `headers["x-yun-uni"]` 都非空。
- 快过期判定 `QR(session)`：先 `BPt()`：`expiresAt/expireAt/tokenExpiresAt`（毫秒/秒自适应 `jH()`：`<1e11` 当秒 ×1000）或 `tokenExpireTime/expireTime`（若 `>1e9` 当绝对毫秒，否则当“秒数”加 `refreshedAt/savedAt`）；都没有则 `LPt(token)`：token 按竖线 `|` 切，第 4 段是时间戳；否则按 JWT 解 `exp`（base64url 解第二段）。`QR()` 为真当且仅当过期时间 ≤ `Date.now() + bx0`，**`bx0 = 300*1000`（提前 5 分钟刷新）**；算不出过期时间时 `LPt` 返回 0 → `QR()` 认为未过期——即算不出就不刷新，靠请求失败再说。
- 刷新 `refresh()`：`POST https://user-njs.yun.139.com/user/auth/refreshToken`，body `{clientType:"414"}`（`Q2e` 明文 JSON），头 `Z2e(session, device)`：`Content-Type: application/json; charset=UTF-8、x-yun-api-version: v1、x-yun-net-type: 1、x-yun-client-info: <deviceInfo>、x-yun-svc-type: 1、x-yun-module-type: 100、x-yun-device-id: <deviceInfo>、x-yun-user-agent: <userAgent>、x-yun-app-channel: 10000023、Accept-Language: zh-CN、x-yun-uni、Authorization`。成功判定 `success===true` 且 `data.token` 非空；新 session 用新 token 重拼（`yx0()`），`tokenExpireTime = data.expireTime`，`refreshedAt = Date.now()`，存回。
- `checkLogin()`：有 session 且有效 → 若 `QR()` 为真先尝试 `refresh()`（失败也只记不抛，继续用旧 session）→ 返回 true；否则 false。`ensureSession()`（每次分享原画/个人盘操作前）：无 session 抛“请先在配置中心登录移动云盘”；快过期先 `refresh()`（失败则用旧 session 再试）；仍无效抛“登录已失效，请重新登录”。

### 2.2 分享链解析流程（HH / v7 类）

- 分享链接识别与提取：正常形为 yun.139.com 或 caiyun.139.com 下的 shareweb、w/i、m/i、(w|p)/i 路径，或 share-kd-njs.yun.139.com 下的 linkID 形式，linkID 为字母数字下划线连字符组合。另认 yun.139.com/shareweb。

- 加密形：ydyp_ 加一串十六进制（wx0）——取 hex 段，前面拼 xxxx 后经 J2e() 解码（该函数被混淆，含 Tx/qPt/ZPt/GPt 字节变换，算法细节未抠出——见“未确认”），解出明文 URL 后再按正常形解析。
- passCode（提取码）：先在文本里找“提取码/访问码/密码/pwd/passcode”后跟 4 到 8 位字母数字（JPt）；无则取链接尾部的 4 到 8 位字母数字（XPt）；都没有为空串。
- shareId 即 linkID；后续接口里它叫 linkID，playToken 里叫 shareCode，是同一个值。

- `listMediaFiles({shareId, passCode})`：递归列目录（`listDirectory`，`pCaID` 从 `"root"` 开始，深度 `maxDepth=4`，每目录最多 `maxPages=50` 页，每页 200 条）：
  - `loadPage()`：POST 到 share-kd-njs.yun.139.com，路径 `/yun-share/richlifeApp/devapp/IOutLink/getOutLinkInfoV6`，body 为 `{getOutLinkInfoReq:{account:"", bNum:1, caSrt:目录游标, coSrt:文件游标, eNum:200, isPasswd:有码为1否则为0, linkCodeType:0, linkID:shareId, passwd:passCode, pCaID:目录 id 或 "root", srtDr:1}}`（`bNum` 恒为 1；`caSrt/coSrt` 为起始序号，调用方传“页号×200”）。头 `shareHeaders(session=null)`（无登录时不带 `Authorization/x-yun-uni`）。
  - 成功判定 `K2e()`：`resultCode/code/status` 为 `0 / 0000 / 200` 之一，否则抛错（文案取 `desc/message/msg`）。读 `data`：`coLst[]`（文件：`coID、path、coName、coSize、presentUURL/presentHURL/presentURL/presentLURL、contentType/mediaType/coType`）与 `caLst[]`（文件夹：`path（或 caID）、caName`）。文件只保留视频后缀（`jPt()`：mp4、mkv、avi、mov、wmv、flv、webm、m4v、ts、m2ts、iso、mpg、mpeg、rmvb）；`coLst+caLst` 数小于 200 停止翻页。
  - **列表这一步不需要登录**（`listDirectory(null, …)`，`account:""`）。

- 播放分两档（`resolvePlay`，playToken 是 `{shareCode, passCode, path, contentId, fileName, fastUrl, playUrls}` 的 JSON 串）：
  - **极速（`fast()`，mode/quality == "speed"）**：若文件自带 `playUrls`（列表时已拿到 `presentUURL/HURL/URL/LURL`）直接取最高档（`wv()` 顺序：`presentUURL（超清）> presentHURL（高清）> presentURL（标清）> presentLURL（流畅）`）；否则 POST 到 share-kd-njs.yun.139.com，路径 `/yun-share/richlifeApp/devapp/IOutLink/getContentInfoFromOutLink`，body 为 `{getContentInfoFromOutLinkReq:{contentId:coID, linkID:shareCode, account:"", passwd, isPasswd}, commonAccountInfo:{account:"", accountType:1}}`，同样 `postShareJson(null, …)`（**无需登录**）。读 `data.contentInfo`，或 `data.coLst[0] / data.contentList[0] / data.contentInfoList[0]`，同样 `wv()` 取最高档。返回直链 + `playHeaders()`：User-Agent 为桌面 Chrome 111（后缀 115Browser/26.0.7.2）、`Referer: https://yun.139.com/`；`proxy:false`。
  - **原画（`original()`，默认）**：必须 `ensureSession()`。POST 到 share-kd-njs.yun.139.com，路径 `/yun-share/richlifeApp/devapp/IOutLink/dlFromOutLinkV3`，body 为 `{dlFromOutLinkReqV3:{linkID:shareCode, account:session.account, passwd, isPasswd, coIDLst:{item:[文件 path]}}}`，头带 `Authorization + x-yun-uni`。读 `data.redrUrl`（**注意字段名是 `redrUrl`，不是 redirectUrl**）。返回的 URL 不直接给播放器，而是经 bundle 自建代理（`createProxyUrl`：16 线程、1024KB 分片、会话 UUID）返回代理地址，`proxy:true`、`headers:{}`。空地址抛“原画播放地址为空”。
- **主链路不需要转存**。转存只出现在独立的“每日”任务（`Yte` 类，见 2.4），不在 `pan.play` 链路上。

### 2.3 接口清单（139）

| 用途 | 方法 / 域名 + 路径 | 关键参数 | 返回读取（JSON 本体） |
|---|---|---|---|
| 发短信（免滑块预验证） | POST user-njs.yun.139.com `/user/sms/getSmsCode` | AES-CBC 加密体（明文 `{clientType:"414", mode:"0", phoneNumber, random:6 字母, reqType:"3"}`）；头 `zR(device)`；原生直发 | 解密后 `success / code / resultCode` |
| 免滑块取 puzzle | POST user-njs.yun.139.com `/user/verfycode` | AES 加密体（明文 `{account:手机号, type:"2"}`） | 解密后 `data.puzzleLeft` |
| 发短信（免滑块正式） | POST user-njs.yun.139.com `/user/sms/getSmsCode` | AES 加密体（明文同上 + `puzzleVerfycode:AES 加密后的 puzzle`） | 解密后成功判定同上 |
| 发短信（滑块路） | POST user-njs.yun.139.com `/user/sms/getSmsCode` | 明文 JSON `{clientType:"414", mode:"0", phoneNumber, random:"pcpuzh", reqType:"3"}`；头 `WH(device)` | `success / code（"200059554" 触发滑块）/ data.captchaType（==2 触发滑块）/ message` |
| 滑块页 | GET yun.139.com `/fe/captcha/`（query `data` 为 base64 编码的 JSON，含 captchaType:2、params、headers） | —（浏览器打开，人滑） | 滑完取页面的 `x-DeviceInfo / x-yun-client-info / x-NationCode` 三个头回传 |
| 短信登录（免滑块） | POST user-njs.yun.139.com `/user/thirdlogin` | AES-128-ECB + 末 5 字节前移 + hex（明文 `{clienttype:"414", cpid:"58", dycpwd:6 位码, extInfo:{ifOpenAccount:"1"}, loginMode:"1", msisdn, pintype:"8", version:"30131040"}`）；头 `zR(device)` 去 `hcy-cool-flag`；原生直发 | 外层 `data`（加密串）→ 逆变换 + ECB 解密 → `token（或 authToken）/ account / userDomainId` |
| 短信登录（滑块路） | POST user-njs.yun.139.com `/user/thirdlogin` | 明文 JSON（同上）；头 `WH(device) + FPt(loginHeaders)` | `success / data`（hex 加密串）→ AES-128-ECB（key `loginAesKey`）解密 → 同上字段 |
| 刷新 token | POST user-njs.yun.139.com `/user/auth/refreshToken` | body `{clientType:"414"}`；头 `Z2e()`（`x-yun-api-version: v1` + `Authorization + x-yun-uni` 等） | `success / data.token / data.expireTime` |
| 分享列表 | POST share-kd-njs.yun.139.com `/yun-share/richlifeApp/devapp/IOutLink/getOutLinkInfoV6` | body 见 2.2（`getOutLinkInfoReq`）；头 `shareHeaders()`（可匿名） | `resultCode/code/status（0/0000/200）；data.coLst[]（coID/path/coName/coSize/presentUURL/presentHURL/presentURL/presentLURL/contentType）/ data.caLst[]（path/caID/caName）` |
| 极速地址 | POST share-kd-njs.yun.139.com `/yun-share/richlifeApp/devapp/IOutLink/getContentInfoFromOutLink` | body 见 2.2；可匿名 | `data.contentInfo / data.coLst[0] / data.contentList[0] / data.contentInfoList[0]` → `presentUURL > presentHURL > presentURL > presentLURL` |
| 原画地址 | POST share-kd-njs.yun.139.com `/yun-share/richlifeApp/devapp/IOutLink/dlFromOutLinkV3` | body 见 2.2；头带 `Authorization + x-yun-uni` | `data.redrUrl` |
| （每日任务·非主链）建 Wexfnw 目录 | POST personal-kd-njs.yun.139.com `/hcy/file/create` | body `{contentType:null, description:null, fileId:null, fileRenameMode:null, name:"Wexfnw", ownerId:null, parentFileId:"/", parentPath:null, type:"folder"}` | `data.fileId` |
| （每日任务·非主链）个人文件列表 | POST personal-kd-njs.yun.139.com `/hcy/file/list` | body `{fields:mineListFields, imageThumbnailStyleList:["Small","Big"], orderBy, orderDirection, ownerId:null, pageInfo:{needTotalCount:0, pageCursor, pageSize:100}, parentFileId, parentFilePath:true, type:null}` | `data.items[]（fileId/name/type/updatedAt/createdAt…）/ data.pageInfo.pageCursor / nextPageCursor` |
| （每日任务·非主链）转存 | POST share-kd-njs.yun.139.com `/yun-share/richlifeApp/devapp/IBatchOprTask` | AES 加密的 XML（`createOuterLinkBatchOprTask`，含 `linkID、新目录 root:/saveDirId、contentInfoList ID、msisdn、taskType=1`）；头 `xmlHeaders` | 解密后 XML 取 `<taskID>`；再同接口查 `<queryBatchOprTaskDetailV2>` 取 `<rstId>`（`reason=="0000"` 为成功），轮询 10 次 |
| （每日任务·非主链）删过期转存件 | POST personal-kd-njs.yun.139.com `/hcy/recyclebin/batchTrash` | body `{fileIds:[…]}` | — |
| （每日任务·非主链）个人文件下载地址 | POST personal-kd-njs.yun.139.com `/hcy/file/getDownloadUrl` | body JSON `{fileId, fileName:"<name>.mcloud.downloading"}` | `data.url`（`success===true` 才有效） |

### 2.4 可复用 vs 独有坑

- 可复用：分享列表/极速地址**匿名**可跑（与 189 的匿名列表同理）；`presentUURL/HURL/URL/LURL` 四档画质字段的取法；`redrUrl` 原画 + 自建代理的模式（与夸克直链不同，HGhub 侧要准备代理会话）。
- 独有坑：
  - 两套加密：免滑块是 AES-CBC（key 长度决定 128/192/256，IV 前置 base64），登录是 AES-128-ECB + **密文末 5 字节前移**的私有变换（`NPt/OPt`），四把 key 全写死在 bundle（`noSliderApiKey / noSliderPuzzleKey / noSliderLoginKey / loginAesKey`），缺一把登录就走不通。
  - 滑块是真人验证页（`yun.139.com/fe/captcha/`），不是能算出来的参数；必须嵌 WebView 让人滑完，再把三个头带回登录接口；且发码模式（免滑块/滑块）要按手机号存 30 分钟，登录时必须用同一模式。
  - device 是随机假机型 + 随机 deviceId，**一旦生成就不能换**，否则 session 作废；`zR` 与 `WH` 两套头（`000` vs `032`）别混用。
  - 过期判断是多路拼凑（`expiresAt` / `tokenExpireTime` / token 竖线切片 / JWT `exp`），算不出时默认“未过期”；刷新提前量 5 分钟。
  - 原画地址 `redrUrl` 字段名易错写成 `redirectUrl`；极速与原画的 `proxy` 标志相反（极速直连 `proxy:false`，原画走代理 `proxy:true`）。
  - `ydyp_` 加密链接的解码函数 `J2e()` 被混淆，静态抠不出算法——移植前须动态跑通或另行逆向（见“未确认”）。
- 未确认：`ydyp_` 的 `J2e()` 解码算法（混淆字节变换，含 `Tx/qPt/ZPt/GPt`，未还原）；免滑块 `verfycode` 返回 `puzzleLeft` 之外的字段含义；`getOutLinkInfoV6` 的 `linkCodeType` 除 0 外的取值；`caSrt/coSrt` 在跨页时是否必须严格按“页号×200”递增（bundle 如此调用，但服务端是否校验游标未验证）；每日任务的转存 XML（`IBatchOprTask`）各字段是每日链路专用，主链路不需要，但若要抄“每日转存”须另行核对。

---

## 3. 光雅（guangya，`xr`，clientId `aMe-8VSlkrbQXpUR`，UA 为 Mac Chrome 147）

**一句话结论：能搬，而且是五个盘里链路最接近夸克的一个（shareToken → 列表 → 转存到 Wexfnw → 等任务 → signedURL → 60 秒后删除），但登录是最干净的标准 OAuth2 device_code 扫码 / 短信，没有账号密码；bundle 里的资料其实不少（配置对象、认证类 `Zy`、播放类 `A7`、短信登录 `n9r/i9r`、扫码登录 `startGuangYa/pollGuangYa`，全部明文，约 100 处引用），缺的主要是 device_code 的次要返回字段和少数枚举含义。**

### 3.1 登录方式

token 是一段 JSON 字符串，存在 `/pan/guangya/token`：`{access_token, token_type（默认 "Bearer"）, refresh_token, sub, phone?（短信登录时）, kaiser_folder?（Wexfnw 目录的 fileId，由 ensureSaveDir 回填）, …（扫码登录时还保留 device_code 接口返回的字段）}`。请求头：`authorization: <token_type> <access_token>`（`SH()`）。基础头 `y7()`：`user-agent: Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/147.0.0.0 Safari/537.36`、`referer: https://www.guangyapan.com/`、`content-type: application/json`。

**（A）扫码登录（OAuth2 device_code，`startGuangYa/pollGuangYa`）——只有 2 个接口，不像夸克的 4 个 GET + cookie：**

1. `POST https://account.guangyapan.com/v1/auth/device/code`，body `{scope:"user", client_id:"aMe-8VSlkrbQXpUR"}`，头 `y7()`。读 `verification_uri_complete`（即 qrUrl，直接可扫）与 `device_code`；任一缺失报“光雅二维码获取失败”。bundle 不读 `user_code/expires_in/interval`——见“未确认”。
2. 轮询 `POST https://account.guangyapan.com/v1/auth/token`，body `{grant_type:"urn:ietf:params:oauth:grant-type:device_code", device_code, client_id}`，头 `y7()`。返回含 `access_token` 即成功，保存为 `{...device_code 接口返回的字段, access_token, token_type（默认 Bearer）, refresh_token（或 ""）, sub（或 ""）}`；无 `access_token` 或任何报错 → 只返回等待状态（`rd()`，“等待光雅 App 扫码确认”），由外层继续轮询。**全程无 cookie。**

**（B）短信登录（`n9r` 发码 / `i9r` 校验+登录）：**

- 手机号：`^1\d{10}$` → 拼成 `"+86 <手机号>"`（`a9r()`）；deviceId 为随机 UUID 格式（`o9r()`）；`wdi10 = "wdi10." + deviceId + 32 个 "x"`。
- （1）`POST https://account.guangyapan.com/v1/shield/captcha/init`，body `{client_id, action:"POST:/v1/auth/verification", device_id, meta:{phone_number:"+86 <手机号>"}}`，头 `y7()` → 读 `captcha_token`。
- （2）`POST https://account.guangyapan.com/v1/auth/verification`，body `{phone_number:"+86 <手机号>", target:"ANY", client_id}`，头 `yDe()`（= `y7()` + `x-captcha-token` + `x-device-id` + `x-device-sign: <wdi10>`）→ 读 `verification_id`。任务只保存在**进程内 Map** `S$`（taskId 为 `guangya_sms_<去掉短横的 uuid>`，TTL `LEr = 600s`）——**进程重启就丢了**，须在 10 分钟内输码。
- （3）`POST https://account.guangyapan.com/v1/auth/verification/verify`，body `{verification_id, verification_code, client_id}`，头 `yDe()` → 读 `verification_token`。
- （4）`POST https://account.guangyapan.com/v1/auth/signin`，body `{verification_code, verification_token, username:"+86 <手机号>", client_id}`，头 `yDe()`（注意：`verification_token` 只出现在第 3 步的响应与第 4 步的 body 里，**不进请求头**）→ 读 `access_token/token_type/refresh_token/sub`。保存 `{...返回全量, token_type（默认 Bearer）, refresh_token（或 ""）, sub（或 ""）, phone:<不带 +86 的手机号>}`。

**（C）手动粘贴 token：**`PUT /website/api/guangya/token`，body `{value: "<JSON 字符串>"}`——bundle 只做 `JSON.parse`，**不做服务端校验**；`DELETE /website/api/guangya/token` 清空。

**token 刷新与过期判断（`Zy` 类）：**

- 过期判断 `$Dt(access_token)`：把 token 按 JWT 解第二段（base64url → JSON）取 `exp`；过期当且仅当 `exp <= 现在（秒）+ MDt`，**`MDt = 300`（提前 5 分钟）**；非 JWT / 无 `exp` / 解码失败 → 返回 `false`（视为未过期）。
- 刷新 `refreshToken()`：`POST https://account.guangyapan.com/v1/auth/token`，body `{client_id, grant_type:"refresh_token", refresh_token}`，头 `y7()`；拿到 `access_token` 后更新 `{access_token, token_type（保留旧值或 Bearer）, refresh_token（新的或保留旧的）, sub（新的或保留旧的）}` 并保存；无 `refresh_token` 则不发请求，直接返回旧 user。
- 两个入口：`requireUser()`——内存中有有效 user 直接复用，否则读缓存 JSON 并**无条件先 refreshToken() 一次**；`requireFreshUser()`——先查 `SH(user)` 非空，再 `$Dt()` 判过期，过期且无 refresh_token 时抛“Token 已过期且无法刷新，请重新登录光雅”，否则先刷新。播放（`loadPlayLinks`）用 `requireFreshUser()`；列表用匿名 shareToken + `ensureReady()`（`requireUser`）。
- `checkLogin()`：`GET https://account.guangyapan.com/v1/user/me`，头 `authHeader()`（`y7()` + authorization）；2xx 且返回 JSON 文本含 `"phone_number"` 即登录态有效。

### 3.2 分享链解析流程（`A7` 类；与夸克同构：**必须转存**）

- 分享链接识别：`WDt()` 从 `https://(www.)?guangyapan.com/s/<shareId>` 取 shareId（`/<shareId>` 为 `#`、`?`、空白之前的部分）；提取码 `code` 从 query 参数 `code=` 取（`jDt()`，**4 个字符，参数名叫 `code` 不是 `pwd`**），无则 `""`。
- `shareToken`：`POST https://api.guangyapan.com/nd.bizuserres.s/v1/get_share_access_token`，body `{shareId, code（有才带）}`，**匿名** `postPublic()` 头 → 读 `data.accessToken`，否则按 `EH()` 抛错。
- `shareList`：`POST https://api.guangyapan.com/nd.bizuserres.s/v1/get_share_page_files_list`，body `{page, pageSize:50, accessToken, parentId:"" 或目录 fileId, orderBy:0, sortType:0}`，匿名 → 读 `data.list[]`（`fileId（或 id）、fileName（或 name）、fileSize（或 size）、fileType、resType`）；单页不足 50 条停止翻页。递归 `collect` 深度 ≤ 3（`maxShareDepth`），每目录 ≤ 20 页（`maxSharePage`）：文件夹当且仅当 `resType == 2`（`Ss0()`）；文件当且仅当 `GDt()`：非文件夹且（`fileType == 2 || fileType == 3`，或文件名为视频后缀 mp4、mkv、avi、mov、wmv、flv、ts、m2ts、webm、mpg、mpeg、rmvb、iso），另有 `b7()` 文件名黑名单（规则未展开，见“未确认”）。结果项 `VDt()`：`{id: fileId, name, fileSize, fileType, resType, path, accessToken}`。
- 播放 `loadPlayLinks`（**必须转存**）：
  1. `ensureFreshReady()`（新鲜 token + Wexfnw 目录已存在）。
  2. `restoreShare`：`POST https://api.guangyapan.com/nd.bizuserres.s/v1/restore_share`，body `{accessToken:分享的 accessToken, fileIds:[fileId], parentId:Wexfnw 的 fileId}`（带鉴权 `post()`）→ 读 `data.taskId`；`waitTask`：`POST https://api.guangyapan.com/nd.bizuserres.s/v1/get_task_status`，body `{taskId}`，最多 `maxTaskRetry=10` 次 × `taskRetryInterval=500ms`，`data.status == 2` 为完成，否则抛“转存任务超时”。
  3. `findSavedFile(name)`：列 Wexfnw 目录，先精确匹配文件名，再子串匹配，再取第一项；找不到抛“转存后未找到文件”。
  4. 取地址：原画 `originalDownloadUrl`：`POST https://api.guangyapan.com/nd.bizuserres.s/v1/get_res_download_url`，body `{fileId}` → 读 `data.signedURL`；极速 `speedDownloadUrl`：`POST https://api.guangyapan.com/nd.bizuserres.s/v1/file/get_file_detail`，body `{fileId}` → 读 `data.videoResource[]`，按 `FDt/ws0` 选最优（分辨率数字/4K/1080/720、码率、大小）取其 `gcid` → `POST https://api.guangyapan.com/nd.bizuserres.s/v1/file/get_vod_download_url`，body `{fileId, gcid}` → 读 `data.signedURL`（失败返回 `""`，不抛错）。返回 `{playUrl: speed || original, downUrl: original, headers: playHeader()}`（`playHeader()`：Mac Chrome 147 UA + `authorization`，**无 referer**）；`scheduleClean()`：60 秒后删除 Wexfnw 内全部文件（`POST …/v1/file/delete_file`，body `{fileIds:[…]}` → 等任务 → `POST …/v1/file/clear_recycle_bin`，空 body，`Content-Type: text/plain`）。失败统一包成“光雅播放地址获取失败：<原因>”。
- Wexfnw 目录（`ensureSaveDir`）：先看缓存 `user.kaiser_folder`；否则 `folderList("")`（`POST https://api.guangyapan.com/nd.bizuserres.s/v1/file/get_file_list`，body `{parentId:"", pageSize:50, orderBy:3, sortType:1, fileTypes:[]}`，带鉴权）找名为 `Wexfnw` 的项；没有则 `POST https://api.guangyapan.com/nd.bizuserres.s/v1/file/create_dir`，body `{parentId:"", dirName:"Wexfnw"}` → 读 `data.fileId`，回填到 user 对象并随 token 一起保存。
- VIP 判定（`isVip()`，6 小时缓存 `vipCacheMs=216e5`）：`POST https://api.guangyapan.com/assets/v1/get_assets`，body `null`，头 UA + referer + content-type + authorization → `data.vipStatus` 存在且 `!= 3` 即 VIP。
- 错误映射 `EH()`：code/status 为 401/403，或文案含 token/登录 → “Token 已失效，请重新登录”；文案含提取码/code → “分享链接需要或检查提取码”；文案匹配“分享.*（失效|不存在|取消|过期）”→ “分享链接失效或已取消”；否则“接口异常：<msg/message>”。

### 3.3 接口清单（光雅）

| 用途 | 方法 / URL | 关键参数 | 返回读取（JSON 本体） |
|---|---|---|---|
| 扫码取 device_code | POST `account.guangyapan.com/v1/auth/device/code` | body `{scope:"user", client_id:"aMe-8VSlkrbQXpUR"}`；头 `y7()` | `verification_uri_complete（即 qrUrl）/ device_code` |
| 扫码轮询 / 刷新 token | POST `account.guangyapan.com/v1/auth/token` | 扫码：body `{grant_type:"urn:ietf:params:oauth:grant-type:device_code", device_code, client_id}`；刷新：body `{client_id, grant_type:"refresh_token", refresh_token}`；头 `y7()` | `access_token / token_type / refresh_token / sub` |
| 短信 captcha 初始化 | POST `account.guangyapan.com/v1/shield/captcha/init` | body `{client_id, action:"POST:/v1/auth/verification", device_id, meta:{phone_number:"+86 <手机号>"}}`；头 `y7()` | `captcha_token` |
| 短信发码 | POST `account.guangyapan.com/v1/auth/verification` | body `{phone_number:"+86 <手机号>", target:"ANY", client_id}`；头 `yDe()`（`y7()` + `x-captcha-token` + `x-device-id` + `x-device-sign: wdi10`） | `verification_id` |
| 短信校验 | POST `account.guangyapan.com/v1/auth/verification/verify` | body `{verification_id, verification_code, client_id}`；头 `yDe()` | `verification_token` |
| 短信登录 | POST `account.guangyapan.com/v1/auth/signin` | body `{verification_code, verification_token, username:"+86 <手机号>", client_id}`；头 `yDe()` | `access_token / token_type / refresh_token / sub` |
| 登录态检查 | GET `account.guangyapan.com/v1/user/me` | 头 `authHeader()`（`y7()` + authorization） | 2xx 且 JSON 文本含 `"phone_number"` |
| VIP 判定 | POST `api.guangyapan.com/assets/v1/get_assets` | body `null`；头 UA + referer + content-type + authorization | `data.vipStatus（存在且 != 3 为 VIP）` |
| 分享换 accessToken | POST `api.guangyapan.com/nd.bizuserres.s/v1/get_share_access_token` | body `{shareId, code（有才带）}`；匿名 | `data.accessToken` |
| 分享列表 | POST `api.guangyapan.com/nd.bizuserres.s/v1/get_share_page_files_list` | body `{page, pageSize:50, accessToken, parentId, orderBy:0, sortType:0}`；匿名 | `data.list[]（fileId/fileName/fileSize/fileType/resType）` |
| 转存 | POST `api.guangyapan.com/nd.bizuserres.s/v1/restore_share` | body `{accessToken, fileIds:[fileId], parentId:Wexfnw fileId}`；带鉴权 | `data.taskId` |
| 转存任务状态 | POST `api.guangyapan.com/nd.bizuserres.s/v1/get_task_status` | body `{taskId}`；最多 10 次 × 500ms | `data.status（==2 完成）` |
| 个人文件列表 | POST `api.guangyapan.com/nd.bizuserres.s/v1/file/get_file_list` | body `{parentId, pageSize:50, orderBy:3, sortType:1, fileTypes:[]}`；带鉴权 | `data.list[]` |
| 建 Wexfnw 目录 | POST `api.guangyapan.com/nd.bizuserres.s/v1/file/create_dir` | body `{parentId:"", dirName:"Wexfnw"}`；带鉴权 | `data.fileId` |
| 原画地址 | POST `api.guangyapan.com/nd.bizuserres.s/v1/get_res_download_url` | body `{fileId}`；带鉴权 | `data.signedURL` |
| 文件详情（取极速资源） | POST `api.guangyapan.com/nd.bizuserres.s/v1/file/get_file_detail` | body `{fileId}`；带鉴权 | `data.videoResource[]（各含 gcid、分辨率、码率、大小）` |
| 极速地址 | POST `api.guangyapan.com/nd.bizuserres.s/v1/file/get_vod_download_url` | body `{fileId, gcid}`；带鉴权 | `data.signedURL` |
| 删转存件 | POST `api.guangyapan.com/nd.bizuserres.s/v1/file/delete_file` | body `{fileIds:[…]}`；带鉴权 | —（后等任务，再调 clear_recycle_bin） |
| 清空回收站 | POST `api.guangyapan.com/nd.bizuserres.s/v1/file/clear_recycle_bin` | 空 body，`Content-Type: text/plain` | — |

### 3.4 可复用 vs 独有坑

- 可复用：**整条转存链与夸克几乎一一对应**（shareToken → 列表 → restore → task 轮询 → signedURL → 延时删除），是五个盘里最能照搬夸克代码的一个；扫码登录的 device_code 流程比夸克的 4 个 GET 更短、更标准；`signedURL` 一次一个地址，原画/极速各一。
- 独有坑：
  - 提取码参数名是 `code`（4 位），不是 `pwd`/`accessCode`，且只在 `get_share_access_token` 这一步用一次，后续接口只认 `accessToken`。
  - 短信登录的中间态只存在进程内 Map（`S$`，10 分钟 TTL），**配置中心重启/重进页面会丢**，须在同一次会话内完成四步；`verification_token` 只在 body 里出现，不进头。
  - `requireUser()` 会无条件先刷新一次 token——移植时注意不要把“读缓存”写成“每次都刷新”，否则高频调用会反复换 token。
  - 播放头 `playHeader()` 无 referer；删除是“60 秒后删整个 Wexfnw 目录内容”（不是播完立刻删），与夸克的 finally 立删、迅雷的播后删都不同。
  - `orderBy/sortType` 在分享列表（0/0）与个人文件（3/1）里取值不同，枚举含义未确认，别照抄错地方。
- 未确认：device_code 返回里除 `verification_uri_complete/device_code` 之外的字段（`user_code/expires_in/interval` 等，bundle 不读）；`orderBy/sortType` 枚举含义（列表 0/0、个人文件 3/1）；`fileType` 取值 2/3 与 `resType` 除 2 之外的值；`b7()` 文件名黑名单规则；`vipStatus` 除 3 之外的值；`www.guangyapan.com/` 与 `guangya.qsxy.top` 在 bundle 里只作为 referer / 远程配置来源出现，未见任何 API 调用。

---

## 4. 迅雷（thunder，`Qt`）

**一句话结论：能搬，难度中高——分享列表匿名，但播放必须登录 + 转存 + 播后删除，且几乎每个业务请求都要先换一个 `captcha_token`（MD5 链签名）；登录只有短信一条路（无扫码、无密码）；config 存的是“设备三元组 + token”，不是账号密码。**

### 4.1 config 里存的是什么（`/pan/thunder/config`，JSON 串）

`{accessToken, refreshToken, tokenType, userId, expireTime（毫秒 epoch = Date.now() + expires_in*1000，expires_in 默认 7200）, authVersion:"downloadprovider-25.0.6.30", authPackage:"com.xunlei.downloadprovider", authClientId:"Xp6vsxz_7IYVw2BB", deviceId（32 位小写 hex）, deviceSign（见下）, peerId（32 位小写 hex）, captchaToken, mobile, smsCreditKey, smsToken, smsDeviceId, smsTime}`。手动 `PUT /website/api/thunder/config` 只检查“是字符串、非空时能 JSON.parse”，**不做服务端校验**；`DELETE /website/api/thunder` 清空整个 config。

常量（`Qt`，全部写死）：
- `clientId = "Xp6vsxz_7IYVw2BB"`；`clientSecret = loginSecret = refreshSecret = "Xp6vsy4tN9toTVdMSpomVdXpRmES"`（三个 secret 是同一个值）
- `appId = "40"`；`appName = "ANDROID-com.xunlei.downloadprovider"`；`packageName = "com.xunlei.downloadprovider"`；`clientVersion = "25.0.6.30"`；`sdkVersion = "513006"`；`protocolVersion = "301"`；`platformVersion = "10"`；`deviceSignAppKey = "34a062aaa22f906fca4fefe9fb3a3021"`

**设备三元组：**`deviceId` = 32 位小写 hex（`QH(32)`，UUID 去横线后拼接/截断）；`peerId` 同法另行生成。`deviceSign = "div101." + deviceId + SHA1hex(deviceId + packageName + appId + deviceSignAppKey)`（`a6e()`，`EBt()` = SHA1）。有效性 `i6e(config)`：`authVersion/authPackage/authClientId` 必须与当前 `Qt` 常量逐字相等，否则视为未配置——`resetLoginDevice()` 会清空全部 token/SMS 字段并重新生成三元组。**bundle 一升级改了 `authVersion`，旧 config 就作废。**

### 4.2 登录方式：短信验证码（唯一入口，无扫码、无密码）

先 `ensureFreshLoginDevice()`（设备缺失/无效则重置）。通用 body `loginBase(sequenceNo)`：`{protocolVersion:"301", sequenceNo, platformVersion:"10", isCompressed:"0", appid:"40", clientVersion:"25.0.6.30", peerID, appName:"ANDROID-com.xunlei.downloadprovider", sdkVersion:"513006", devicesign, netWorkType:"WIFI", providerName:"NONE", deviceModel:"Android", deviceName:"Android_Android", OSVersion:"10", hl:"zh-CN", creditkey:""}`。登录头 `loginHeaders()`：`Content-Type: application/json;charset=utf-8`、`User-Agent: android-ok-http-client/xl-acc-sdk/version-5.1.3.513006`。

1. 发码：手机号去空格、去 `+86` 前缀，须匹配 `^1\d{10}$`；body 为 `loginBase("1000003")` + `{mobile, register:"0"}` → `POST https://xluser-ssl.xunlei.com/xluser.core.login/v3/sendsms`；成功判定 `Gx0()`：`errorCode（或 error_code）== 0`，否则抛 `errorDesc/errorMessage/error`。保存 `smsCreditKey = data.creditkey`、`smsToken = data.token`、`smsDeviceId = data.deviceid（或 deviceId）`、`smsTime = Date.now()`。
2. 登录：body 为 `loginBase("1000004")` + `{mobile, creditkey: smsCreditKey, token: smsToken, smsCode, register:"0"}`（若有 `smsDeviceId` 再加 `devicesign: smsDeviceId`）→ `POST https://xluser-ssl.xunlei.com/xluser.core.login/v3/smslogin`，同样 `Gx0()` 判定；读 `sessionID（或 session_id）`，缺失报“没有返回登录令牌”。
3. 换 token：`POST https://xluser-ssl.xunlei.com/v1/auth/signin/token`，body `{client_id, client_secret, provider:"access_end_point_token", signin_token:sessionID}`，头 `tokenHeaders()`（`Content-Type` + `user-agent: panUserAgent()` + `x-device-id` + `x-client-id`）；非 2xx 或本体含 `data.error` → 抛 `error_description/error`。`saveToken(data)`：`accessToken = data.access_token`、`refreshToken`、`tokenType`、`userId = data.user_id（或 data.sub）`、`expireTime = Date.now() + Number(data.expires_in || 7200)*1000`，并回填 authVersion/authPackage/authClientId，保存。

**token 刷新与过期判断：**

- `refresh(force=false)`：`i6e()` 不通过 → `false`；未强制且 `expireTime - 300*1000 > Date.now()` → 直接 `true`，不发请求（**提前 5 分钟刷新**）；无 `refreshToken` → `false`。否则 `POST https://xluser-ssl.xunlei.com/v1/auth/token`，body `{client_id, client_secret, grant_type:"refresh_token", refresh_token}`，头 `tokenHeaders()`；非 2xx 或 `data.error` → `false`，否则 `saveToken(data)` → `true`。
- `authorization()`：先 `refresh(false)`，失败抛“迅雷登录已失效，请重新进行短信登录”，再返回 `"Bearer <accessToken>"`。`isConfigured()`：`accessToken && refreshToken && i6e(config)`。

### 4.3 captcha_token（几乎每个业务请求的前置步骤）

`captchaToken(action, {anonymous})`：`POST https://xluser-ssl.xunlei.com/v1/shield/captcha/init`，body `{client_id, action（例如 "GET:/drive/v1/share"）, device_id, captcha_token:<已存的或 "">, meta:{package_name:"com.xunlei.downloadprovider", client_version:"25.0.6.30", captcha_sign:<wBt()>, timestamp:<Date.now() 毫秒字符串>, user_id:<匿名为空串，否则 userId>}, redirect_uri:"xlaccsdk01://xunlei.com/callback?state=harbor"}`；头：匿名用 `anonymousApiHeaders("")`，登录态用 `apiHeaders("")`。读 `data.captcha_token`，有则保存并返回；没有则返回 `""` 且**不抛错**（调用方继续用空 token 请求）。

`captcha_sign`（`wBt()`）：种子串为 `clientId + clientVersion + packageName + deviceId + timestamp`，然后对 `Qt.captchaAlgorithms` 里的 10 个算法串逐个做 `n = MD5(n + 算法串)`，结果前加 `"1."`。**这 10 个算法串在 bundle 的 `Qt.captchaAlgorithms` 里，移植时必须原样抄录——本报告故意不转录**（见“未确认”）。

业务头：`apiHeaders(captchaToken)` = `Content-Type: application/json;charset=utf-8` + `user-agent: panUserAgent()` + `authorization: Bearer …` + `x-client-id` + `x-device-id`（有 captchaToken 时再加 `x-captcha-token`）；`anonymousApiHeaders()` 同款但无 authorization。`panUserAgent()` = `ANDROID-com.xunlei.downloadprovider/25.0.6.30 netWorkType/WIFI appid/40 deviceName/Android_Android deviceModel/Android OSVersion/10 protocolVersion/301 platformVersion/10 sdkVersion/513006 Oauth2Client/0.9 (Linux 4_14_186-g844fd19c60e0) (JAVA 0)`。

### 4.4 分享链解析流程（`S7` 类；`transcode:false`，**必须转存 + 播后删除**）

- 分享链接识别：`Jx0` 从 `(pan|www.pan).xunlei.com/s/<shareId>` 取 shareId（`[A-Za-z0-9_-]+`，不区分大小写）；提取码 `UBt`：先找 query 里的 `pwd=` 或 `password=`，再找文本里的“提取码/访问码/密码”后跟 4–8 位字母数字，取其一，`decodeURIComponent`（失败用原值），无则 `""`。
- `listShare(shareId, passCode)`（**匿名**，无需登录）：先换 captchaToken（action `"GET:/drive/v1/share"`，`{anonymous:true}`）；`GET https://api-pan.xunlei.com/drive/v1/share?share_id=<>&pass_code=<>&limit=999&page_token=<>&thumbnail_size=SIZE_SMALL`，头 `anonymousApiHeaders(captchaToken)`；`qx0()`：`share_status` 存在且 `!= "OK"` → 抛 `share_status_text` 或“分享链接失效或已取消”。读 `title`、`pass_code_token`（**必填——缺失报“分享解析失败：没有返回 pass_code_token”**）、`files[]`、`next_page_token（或 page_token）`，翻页直到无下一页/重复，`maxPages=200`。`collect()`：文件夹（`kind == "drive#folder"`，或无 `mime_type` 且有 id）→ `listFolder()` 递归（深度 ≤ 4）；文件只保留视频后缀（`BBt()`：mp4、mkv、avi、mov、wmv、flv、ts、m2ts、webm、mpg、mpeg、rmvb、iso）。`listFolder`：每次先换新的匿名 captchaToken（action 同为 `"GET:/drive/v1/share"`），`GET https://api-pan.xunlei.com/drive/v1/share/detail?share_id=<>&parent_id=<>&pass_code_token=<>&page_token=<>&limit=30&scene=NORMAL&order=NAME_ASC_V2&thumbnail_size=SIZE_MEDIUM`。文件项 `{id, name, path, parentId, size}`；playToken 是 `{shareId, shareFileId:文件 id, passCodeToken, parentId, fileName}` 的 JSON 串。
- 播放 `loadOriginal(playToken)`（**必须登录 + 转存 + 播后删除**）：
  1. 缓存：成功地址缓存 `playUrlTtl = 600s`（键 `shareId#shareFileId`）；失败缓存 `failCacheTtl = 15s`（15 秒内再点直接抛“上次转存失败，稍后再试”）。
  2. `requireLogin()`（`isConfigured()` + `refresh(false)`；失败抛“还没有登录迅雷，请先去配置中心使用手机号验证码登录” / “登录已失效，请重新进行短信登录”）。
  3. `findOrCreateSaveFolder()`：先换 captchaToken（action `"get:/drive/v1/files"`——**大小写与别处不同，照源码写**），`GET https://api-pan.xunlei.com/drive/v1/files?parent_id=&filters=<URL 编码后的 {"phase":{"eq":"PHASE_TYPE_COMPLETE"},"trashed":{"eq":false}}>&with_audit=true&limit=999&page_token=<>&scene=NORMAL&order=NAME_ASC_V2&thumbnail_size=SIZE_MEDIUM` 找名为 `Wexfnw` 的文件夹；没有则 `POST https://api-pan.xunlei.com/drive/v1/files`，body `{parent_id:"", name:"Wexfnw", kind:"drive#folder", space:""}` → 读 `file.id（或 id）`。
  4. 再换新的 captchaToken（action `"GET:/drive/v1/privilege/USER_SECURITY_TOKEN"`）。
  5. `restore`：`POST https://api-pan.xunlei.com/drive/v1/share/restore`，body `{parent_id:Wexfnw 的 id, share_id, pass_code_token, ancestor_ids:<有 parentId 时为 [parentId] 否则 []>, file_ids:[shareFileId], specify_parent_id:true}`，头 `apiHeaders(captchaToken)`；`restore_status` 存在且 `!= "RESTORE_COMPLETE"` → 抛“转存失败：<status>”；`share_status` 存在且 `!= "OK"` → 抛 `share_status_text`。转存后文件 id 用 `IBt/Kx0` 多路径取（响应里 `para…/trace_file_ids` 或 `file_ids[0]` 等，对象/数组/字符串都兼容处理）；取不到则 `pollSavedFileId`：15 次 × 300ms 列保存目录（`listDriveFiles`），按 `source_file_id/source_id/original_file_id/file_id == shareFileId` 且 `source_share_id/share_id == shareId` 匹配，单文件时取唯一一项。
  6. `waitSavedFileReady`：15 次 × 300ms `listPlayFiles`（`GET /drive/v1/files?parent_id=<Wexfnw>&page_token=&filters={"trashed":{"eq":false}}&with=public_share_tag&with=task&with_audit=true&scene=NORMAL&order=NAME_ASC_V2&thumbnail_size=SIZE_MEDIUM`），直到转存文件出现。
  7. `fileDetail`：`GET https://api-pan.xunlei.com/drive/v1/files/<转存后 id>?space&usage=PLAY` → 取地址 `TBt()`：`file.web_content_link`，否则 `file.links["application/octet-stream"].url`；为空抛“原画地址为空”。
  8. 返回 `{url, headers: {User-Agent: "AndroidDownloadManager/10 (Linux; U; Android 10; Android Build/unknown)"}}`，地址缓存 10 分钟；`finally` 调 `deleteFile`：`POST https://api-pan.xunlei.com/drive/v1/files:batchDelete`，body `{ids:[转存后 id], space:""}`（captchaToken 的 action 为 `"POST:/drive/v1/files:batchDelete"`）。即**每次播放都重新转存、播完删**（与夸克的 finally 删除同形，但删除发生在 `loadOriginal` 返回之后，由 finally 保证）。
- 另有 `loadMineOriginal(fileId)`（自己盘里的文件，不转存）：同样先换 `USER_SECURITY_TOKEN` 的 captchaToken → `fileDetail` → `TBt()`。外层包装还会把原画地址再包一层 16 线程分片代理（`proxy:true`），与 139 原画同理；`loadOriginal` 本身返回的是直链 + 上述 UA。

### 4.5 接口清单（迅雷）

| 用途 | 方法 / URL | 关键参数 | 返回读取（JSON 本体） |
|---|---|---|---|
| 发短信 | POST `xluser-ssl.xunlei.com/xluser.core.login/v3/sendsms` | body `loginBase("1000003") + {mobile, register:"0"}`；头 `loginHeaders()` | `errorCode（或 error_code，==0 成功）/ errorDesc/errorMessage/error；data.creditkey / data.token / data.deviceid` |
| 短信登录 | POST `xluser-ssl.xunlei.com/xluser.core.login/v3/smslogin` | body `loginBase("1000004") + {mobile, creditkey, token, smsCode, register:"0"}`（有 smsDeviceId 时加 `devicesign`） | `errorCode / errorDesc；sessionID（或 session_id）` |
| 换 token | POST `xluser-ssl.xunlei.com/v1/auth/signin/token` | body `{client_id, client_secret, provider:"access_end_point_token", signin_token:sessionID}`；头 `tokenHeaders()` | `data.access_token / data.refresh_token / data.token_type / data.user_id（或 data.sub）/ data.expires_in`；`data.error` 时抛 `error_description/error` |
| 刷新 token | POST `xluser-ssl.xunlei.com/v1/auth/token` | body `{client_id, client_secret, grant_type:"refresh_token", refresh_token}`；头 `tokenHeaders()` | 同上（`data.error` → 返回 false） |
| captcha_token | POST `xluser-ssl.xunlei.com/v1/shield/captcha/init` | body `{client_id, action, device_id, captcha_token, meta:{package_name, client_version, captcha_sign, timestamp, user_id}, redirect_uri:"xlaccsdk01://xunlei.com/callback?state=harbor"}` | `data.captcha_token`（无则返回空串，不抛错） |
| 分享信息 | GET `api-pan.xunlei.com/drive/v1/share?share_id=<>&pass_code=<>&limit=999&page_token=<>&thumbnail_size=SIZE_SMALL` | 头 `anonymousApiHeaders(captchaToken)`（action `"GET:/drive/v1/share"`） | `title / pass_code_token（必填）/ files[] / next_page_token（或 page_token）；share_status（!= "OK" 抛 share_status_text）` |
| 分享目录 | GET `api-pan.xunlei.com/drive/v1/share/detail?share_id=<>&parent_id=<>&pass_code_token=<>&page_token=<>&limit=30&scene=NORMAL&order=NAME_ASC_V2&thumbnail_size=SIZE_MEDIUM` | 头同上（每次换新 captchaToken） | `files[]（id/name/path/parentId/size/kind/mime_type）/ next_page_token` |
| 找/建 Wexfnw 目录 | GET `api-pan.xunlei.com/drive/v1/files?parent_id=&filters=<…>&with_audit=true&limit=999&page_token=<>&scene=NORMAL&order=NAME_ASC_V2&thumbnail_size=SIZE_MEDIUM`；无则 POST `api-pan.xunlei.com/drive/v1/files` | 找：captchaToken（action `"get:/drive/v1/files"`）；建：body `{parent_id:"", name:"Wexfnw", kind:"drive#folder", space:""}` | `files[]（找名为 Wexfnw 的文件夹）/ file.id（或 id）` |
| 转存 | POST `api-pan.xunlei.com/drive/v1/share/restore` | body `{parent_id:Wexfnw id, share_id, pass_code_token, ancestor_ids, file_ids:[shareFileId], specify_parent_id:true}`；头 `apiHeaders(captchaToken)`（action `"GET:/drive/v1/privilege/USER_SECURITY_TOKEN"`） | `restore_status（!= "RESTORE_COMPLETE" 抛错）/ share_status；转存后文件 id（多路径取，见 4.4）` |
| 等转存文件就绪 | GET `api-pan.xunlei.com/drive/v1/files?parent_id=<Wexfnw>&page_token=&filters={"trashed":{"eq":false}}&with=public_share_tag&with=task&with_audit=true&scene=NORMAL&order=NAME_ASC_V2&thumbnail_size=SIZE_MEDIUM` | 15 次 × 300ms 轮询 | `files[]（含转存文件即就绪）` |
| 文件详情（取播放地址） | GET `api-pan.xunlei.com/drive/v1/files/<转存后 id>?space&usage=PLAY` | 头 `apiHeaders(captchaToken)` | `file.web_content_link（或 file.links["application/octet-stream"].url）` |
| 删转存件 | POST `api-pan.xunlei.com/drive/v1/files:batchDelete` | body `{ids:[转存后 id], space:""}`；captchaToken（action `"POST:/drive/v1/files:batchDelete"`） | — |

### 4.6 可复用 vs 独有坑

- 可复用：转存 + 播后删除的骨架与夸克同形（restore → 等就绪 → 取地址 → finally 删除）；`pass_code_token` 作为“分享会话凭证”的用法（后续接口只认它，不再传提取码）；`web_content_link` 与 `links["application/octet-stream"].url` 的双路取地址。
- 独有坑：
  - **captcha_token 是前置税**：分享列表、目录、转存、删文件几乎每一步都要先换一次（action 字符串按接口区分，`get:/drive/v1/files` 的小写 g 别写错）；`captcha_sign` 是 MD5 链（种子 + 10 个算法串逐个 MD5），10 个算法串必须从 bundle 原样抄录。
  - config 的有效性绑死 `authVersion/authPackage/authClientId` 三个常量，bundle 升级改常量就作废旧 config；`deviceId/peerId/deviceSign` 是本地生成的三元组，不是服务端下发。
  - 登录只有短信一条路（sequenceNo `1000003` 发码 / `1000004` 登录），`creditkey/token/deviceid` 三个中间值要先存进 config 再登录；`sessionID` 只是中间凭证，还要再换一次 `access_token`。
  - 每次播放都重新转存（成功地址只缓存 10 分钟，失败 15 秒内直接拒绝重试）；转存后文件 id 的取法是多路径兼容（响应结构不固定），取不到要靠轮询目录反查。
  - `loadOriginal` 本身返回直链 + `AndroidDownloadManager` UA，外层才包代理——移植时别把两层 `proxy` 标志弄反。
- 未确认：`sendsms/smslogin` 返回除 `creditkey/token/deviceid/sessionID` 之外的字段（例如短信冷却/剩余次数）；`captchaAlgorithms` 的 10 个算法串（须从 bundle 原样抄录，本报告未转录）；转存后文件 id 的多路径（`IBt/Kx0`）完整键名表；`pan.xunlei.com` 在 bundle 里除链接识别外无其他 API 调用。

---

## 5. 直链（direct，`MG`）

**一句话结论：能搬，零难度——无登录、无接口、无转存；“URL 里含视频后缀就直接播”。唯一的工作是识别规则与格式推断。**

### 5.1 登录方式

无。`MG` 类没有任何凭证、token、HTTP 请求。`resolveShare` 与 `resolvePlay` 都是纯本地字符串处理。

### 5.2 解析规则（`LG()/NTt()/OTt()`）

- 识别：URL（转小写后）以 `http://` 或 `https://` 开头，**且**包含以下任一子串即算直链（`CTt`）：`.mp4`、`.mkv`、`.m3u8`、`.mov`、`.ts`、`.webm`——是**子串包含**不是后缀匹配（query 里的 `.mp4` 也算），不区分大小写。不在这个表里的后缀（`.avi`、`.flv`、`.rmvb`、`.iso`、`.mpg`、`.mpeg`）**不算**直链，即使它们在各盘的视频白名单里。`.m3u8` 也算直链（当作单个文件，不做分片解析）。
- `resolveShare(url)` 返回 `{id: <url>, rawUrl: <url>, lineName: "Direct", files:[{id: <url>, name: <NTt(url)>, size: 0, playToken: <url>, mode:"original"}]}`；文件名 `NTt()`：去掉 `?` 及之后的部分，取最后一个 `/` 之后的子串，没有则 `""`。
- `resolvePlay({playToken|fileId|id})`：三者取第一个非空（playToken 优先）即播放 URL；全空抛“Empty direct url”。返回 `{url, headers:{}, format: OTt(url), proxy:false}`。格式 `OTt()`：小写 URL 含 `.iso` → `"video/x-iso"`；否则按 `RTt = [.mp4,.mkv,.m3u8,.mov,.ts,.webm]` 顺序取第一个命中的、去掉点（如 `"mp4"`、`"m3u8"`）；都没有 → `""`。
- 优先级：`My()` 先匹配 `Br0` 的各盘规则，直链只在都不匹配且 `LG()` 成立时才命中；`wDe()` 强制把直链排在最后。

### 5.3 接口清单（直链）

无。无登录、无请求头、无转存、无删除、无过期。

### 5.4 可复用 vs 独有坑

- 可复用：识别规则本身就是一行判断；`format` 推断（`.iso → video/x-iso`，其余去点后缀）与 189 的 `format` 逻辑一致。
- 独有坑：
  - 子串匹配会误判（`https://example.com/video.mp4?token=abc` 算直链；反过来 URL 里没后缀的真直链，如 `https://example.com/download?id=123`，**不算**直链）。
  - 签名直链过期后无法刷新，只能换新链接。
  - 请求头是空的（`headers:{}`，无 Referer、无 UA），部分防盗链站会回 403——bundle 就这么原样返回空头，**加头属于超出 bundle 的改动，需另行验证**。
  - `.m3u8` 只当作普通文件 URL 返回，不做分片解析与相对路径处理；`.iso` 只有 `format` 值，无特殊播放处理。
- 未确认：无——规则全部在 bundle 内（`CTt/RTt/MG`），无未确认项。

---

## 附录 A：五盘与夸克对照表

| 盘 | 登录 | 列表要登录？ | 播放要转存？ | 播放地址字段 | 代理？ | 与夸克最像 / 最大区别 |
|---|---|---|---|---|---|---|
| 夸克（参照） | 扫码 4 个 GET + cookie | 否（shareDetail 匿名） | 是（save→task→删除） | play/download 地址 | 否 | — |
| 189 | 扫码 / 账号+RSA / 短信二验 → Cookie→sessionKey→accessToken | 否 | 否 | `fileDownloadUrl` | 否 | 扫码骨架像夸克；但无转存、有 MD5 签名、accessToken 无过期字段 |
| 139 | 短信 only（免滑块 AES / 滑块页） | 否（列表/极速匿名） | 否（主链） | 极速 `presentUURL…`；原画 `redrUrl` | 原画是、极速否 | 极速地址可匿名取，像夸克直链；但登录是双轨 AES+滑块、设备随机伪造 |
| 光雅 | OAuth2 device_code 扫码 / 短信 / 手动粘 token | 否（shareToken/shareList 匿名） | 是（restore→task→60 秒后删） | `signedURL`（原画/极速各一） | 否 | 整条链最像夸克；但登录是标准 OAuth2、提取码叫 `code` |
| 迅雷 | 短信 only（sequenceNo 1000003/1000004） | 否 | 是（restore→等就绪→播后删） | `web_content_link` / `links["application/octet-stream"].url` | 外层包装是 | 转存+删除像夸克；但几乎每步都要先换 captcha_token |
| 直链 | 无 | —（无列表） | 否 | URL 本身 | 否 | 零接口，纯本地规则 |

## 附录 B：未确认项汇总（不要凭猜测实现）

1. 189：`uuid` 作为二维码内容的渲染方式；扫码二维码有效期；`content.21cn.com` 与 `cloud.189.cn` 是否完全同构。
2. 139：`ydyp_` 的 `J2e()` 解码算法；`verfycode` 除 `puzzleLeft` 之外的字段；`linkCodeType` 除 0 外的取值；`caSrt/coSrt` 是否必须严格按“页号×200”递增。
3. 光雅：device_code 返回除 `verification_uri_complete/device_code` 之外的字段；`orderBy/sortType` 枚举含义；`fileType` 取值 2/3 与 `resType` 除 2 之外的值；`b7()` 黑名单规则；`vipStatus` 除 3 之外的值。
4. 迅雷：`sendsms/smslogin` 除已列字段外的返回字段；`captchaAlgorithms` 的 10 个算法串（须从 bundle 原样抄录，本报告未转录）；转存后文件 id 的多路径（`IBt/Kx0`）完整键名表；`pan.xunlei.com` 无其他 API。
5. 全部：本任务为静态研究，**没有任何一个接口用真实请求验证过**；服务端字段、风控阈值、有效期都可能变化，移植必须用真机/真账号实测。

## 附录 C：方法与锚点

- 原始 dumps：`/tmp/pan-research/raw/`（`189.txt、139.txt、guangya.txt、thunder.txt、direct.txt` 及 `189-download.txt、189-pPt.txt、189-qr.txt、189-authclass.txt、189-bPt.txt、189-qr-start.txt、189-ensure.txt、189-sharelink.txt、139-wt.txt、139-sms.txt、139-ensure.txt、139-refresh.txt、139-share.txt、139-loadpage.txt、139-fast.txt、139-postshare.txt、139-save.txt、139-helpers.txt、quark-ref.txt`、`123-Av.txt、123-Ky.txt`）。
- bundle 内锚点：189 配置 `jn` / 认证 `z1` / 密码登录 `kv` / 分享 `$H` / 包装 `UH`；139 配置 `wt` / 认证 `Gd` / 分享 `v7` / 包装 `HH`；光雅配置 `xr` / 认证 `Zy` / 分享 `A7`；迅雷配置 `Qt` / 认证 `Q1` / 分享 `S7`；直链 `MG` / `CTt` / `RTt` / `Br0`；扫码入口 `PanLogin`（`startPan189/pollPan189/startGuangYa/pollGuangYa`）；光雅短信 `n9r/i9r`；凭证路径表 `nTt`。
- 备注：本报告撰写过程中，写文件工具对个别大段内容返回过“this URL could not be accessed”错误，已改用小块分段追加写入并回读校验；报告内容本身未因此缺失（各节均已按原文写入，唯 139 节 2.2 的两处正则表达式改写为文字描述，含义不变）。
