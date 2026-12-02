# 02 · 运行时

[← 总览](README.md)

本章定义插件代码的执行环境：能用什么、何时被加载、如何被调用、出错时如何表达。

## 1. 引擎

协议不绑定具体引擎，只规定环境契约。宿主**必须**满足：

- 语言级别：完整支持 **ES2022**（含模块、`async`/`await`、类字段、`BigInt`、可选链）。
- 每个插件运行在**独立的引擎运行时与上下文**中：不与其他插件、不与界面共享任何对象或全局状态。
  内存预算、执行中断与调度必须独立；仅在同一个 runtime 中创建多个 context 不满足要求。
- 上下文之外没有环境能力：没有文件系统、没有原生网络、没有进程、没有到宿主内部接口的通道。
- 能对单个上下文设置内存上限与栈上限，并能从外部中断其执行（防止死循环卡住应用）。

> 实现建议（非规范）：选用解释执行、不依赖 JIT 的可嵌入引擎（QuickJS 一系）。
> 它在五个平台上行为一致，可在 iOS 上使用，并原生支持内存上限与执行中断。
> 在 WebView 的 iframe 或 Worker 中运行插件不满足上述第 2、4 条。

独立调度保证一个插件的同步执行不占用界面线程或阻塞其他插件；可以使用专用线程或等效机制，
不要求每插件一个操作系统进程。本协议隔离脚本级死循环、超额分配与可恢复引擎错误，
不承诺在同进程内隔离原生引擎崩溃、进程被系统终止等故障。

## 2. 全局对象

### 2.1 保证存在

除 ES2022 标准内建对象外，宿主**必须**提供：

| 全局对象 | 说明 |
| --- | --- |
| `console` | `debug` / `log` / `info` / `warn` / `error`，等价于 `hg.log.*` |
| `setTimeout`、`clearTimeout` | 归属于创建它的调用，随该调用结束清理；无 `setInterval` |
| `queueMicrotask` | — |
| `TextEncoder`、`TextDecoder` | 保证 UTF-8；其他字符集需特性 `charset.legacy` |
| `URL`、`URLSearchParams` | WHATWG URL 语义 |
| `atob`、`btoa` | — |
| `AbortController`、`AbortSignal` | — |
| `structuredClone` | 仅支持可传递值 |
| `crypto.getRandomValues`、`crypto.randomUUID` | 密码学安全的随机源 |

### 2.2 保证不存在

`fetch`、`XMLHttpRequest`、`WebSocket`、DOM（`window`、`document`、`navigator`）、
`localStorage` / `sessionStorage` / `indexedDB`、`WebAssembly`、`Worker`、`setInterval`、
Node.js 的 `require` / `process` / `Buffer`。

联网用 `hg.http`，持久化用 `hg.storage`。

## 3. 入口

```js
export const meta = { id: "demo", name: "示例源", version: "1.0.0", protocol: 1 };
export default function (hg) { /* 返回插件对象 */ }
```

- 默认导出是**工厂函数**：接收宿主 API 对象 `hg`（见 [04](04-host-api.md)），
  返回插件对象或解析为插件对象的 Promise。
- 插件对象由若干**能力命名空间**组成，命名空间是否存在即表示是否实现该能力（见 [06](06-capabilities.md)）。
- 工厂**应当**轻量：只做对象构造与读取设置。工厂执行期间仅可使用 [04 §1](04-host-api.md) 指定的模块。
- 工厂的总时间预算为 5 秒，包含 Promise 等待与微任务，超时以 `TIMEOUT` 按加载失败处理。挂起且没有待执行任务的 Promise 仍等待剩余预算；每次 await 不重置总预算。单段同步执行仍受 §7 的 1 秒限制。
- 把 `hg` 作为参数注入（而不是全局变量）的好处是：作者可以在 Node.js 里传入一个假的 `hg`
  对插件做单元测试，无需启动宿主。

WebHome 页面不是插件运行时：它是宿主为声明了 `meta.webhome` 的插件打开的独立 WebView，
页面通过 `window.fm` 桥与宿主交互（见 [04 §14](04-host-api.md)），没有工厂函数、`hg` 对象、
调用预算或插件对象；页面里的数据请求、播放与导航由宿主按绑定插件的身份执行。

## 4. 可传递值

宿主与插件之间传递的参数与返回值**必须**是可传递值：

- `null`、布尔、有限数字、字符串
- 上述值组成的数组与普通对象（无环、无自定义原型方法）
- `Uint8Array`（可出现在任意层级）

规则：

- 值为 `undefined` 的对象属性在传递时被丢弃。
- `Date`、`Map`、`Set`、类实例、函数、`Symbol`、`BigInt` 不可传递。
- 对象嵌套深度 ≤ 32；单次调用的参数或返回值 ≤ 8 MiB。
- 传递是**按值复制**：任何一方之后修改对象都不影响另一方。

以上限制适用于能力方法的业务参数、业务返回值与持久数据。以下为运行时绑定对象，不走可传递值序列化：
`hg`、`ctx`（含 `AbortSignal`）、`HttpRequest.signal`、`HtmlNode`、错误对象与定时器回调。
它们不得嵌入业务返回值或存储。`void` 方法允许以 `undefined` 完成；数组元素不得为 `undefined`。
大小计算为：将每个 Uint8Array 替换成 null、丢弃 undefined 对象属性后，对紧凑 JSON 的 UTF-8 字节数，
再加全部二进制原始字节数；不能只计算 JS 字符数。这个定义用于预算，不要求桥接采用 JSON 编码。

## 5. 调用模型

### 5.1 方法形状

插件的能力方法与资源变换都是同一形状（卸载钩子 dispose 的例外见 [06 §16](06-capabilities.md)）：

```ts
method(params: object, ctx: CallContext): T | Promise<T>
```

- `params` 恒为单个对象。后续协议版本只会向其中**增加可选字段**，插件**不得**对未知字段报错。
- `ctx` 是本次调用的上下文：

| 字段 | 说明 |
| --- | --- |
| `requestId` | 调用标识，出现在宿主日志中 |
| `deadline` | 动态只读的截止时间（Unix 毫秒）；网页视图暂停调用预算期间为 `null` |
| `signal` | 取消信号：用户离开页面、调用被取代或到达截止时间时触发 |

宿主**必须**为每次调用建立任务作用域。调用内产生的 HTTP、网页视图、定时器及异步宿主操作
默认归属于该作用域，跨 `await` 与定时器回调仍保持归属，不能借同插件的另一次调用续命。
插件可透传 `ctx.signal` 或提供更早的取消信号；显式信号与调用取消取“任一触发即取消”，不能替代调用作用域。

方法完成、失败或被取消时，宿主停止其剩余任务，丢弃迟到结果，拒绝迟到回调继续发起宿主操作。
已经发给上游的写操作与已经完成的原子存储写入不会撤销；宿主不自动重试写操作。

### 5.2 截止时间

| 调用类别 | 默认预算 | 上限 |
| --- | --- | --- |
| 列表、详情、搜索等读取 | 15 秒 | 30 秒 |
| 播放解析（含解析器） | 20 秒 | 60 秒 |
| 登录提交 | 30 秒 | 60 秒 |
| 资源变换（`transformResource`） | 5 秒 | 10 秒 |
| 工厂函数 | 5 秒 | 5 秒（不可调） |

插件可以在 `meta.timeouts`（键为 `read`、`playback`、`login`、`transform`，单位秒）里调整预算，
用于上游偏慢的场景。宿主**必须**把声明值夹在 5 秒与上表的上限之间：放宽可以，突破上限不行。

超时后宿主放弃结果、触发 `signal`，并向界面返回 `TIMEOUT`。正常异步超时不算运行时故障；
同步执行超出预算被强制中断时，触发调用同样返回 TIMEOUT，但运行时须重建并累计故障次数。
排队时间计入调用预算；连续等待多步网络请求不得重置总预算。
网页视图暂停预算的例外见 [04 §12](04-host-api.md)：`ctx.deadline` 在暂停期间为 `null`，恢复后反映更新的截止时间。

### 5.3 并发

- 同一插件的多次调用在 `await` 点交错执行（单线程事件循环语义）。插件**不得**假设调用是串行的。
- HGhub 默认同一插件同时在途的调用 ≤ 8，排队 ≤ 32；超出时宿主直接返回 `RATE_LIMITED`，不进入插件。
- 宿主**可以**合并参数完全相同的在途只读调用。
- 不同插件之间真正并行，互不阻塞。
- 一个异步调用取消通常不影响同插件其他调用；若同步执行被中断、内存超限或引擎无法继续，
  宿主销毁整个插件运行时：触发调用返回对应错误，同运行时其他在途调用以 `INTERNAL` 结束并记录原因，
  队列中的未执行调用可在重新初始化后继续，但不得重放已进入插件的方法。

### 5.4 无状态约定

插件**随时可能被卸载并重新加载**：

- 模块级变量与闭包中的状态只能当作**缓存**，丢失后必须能重建。
- 需要跨调用保留的数据写入 `hg.storage`。
- 分页状态必须编码在游标里，不得保存在内存中。

## 6. 生命周期

```text
已导入/停用 ──启用──▶ 初始化 ──能力与线路就绪──▶ 就绪
                      │                  │
                      │ 初始化失败/超时    │ 空闲超时 · 应用挂起 · 用户改动设置
                      ▼                  ▼
                   初始化失败          卸载（下次调用再加载）

就绪 ──同步执行中断/内存超限/可恢复引擎错误──▶ 运行时重建 ──连续 3 次──▶ 已停用（提示用户，可手动恢复）
```

- **启用时初始化，空闲后惰性恢复**：导入的元信息检查不执行工厂；首次启用执行以下流程，
  初始化成功后才向界面发布可用能力：
  1. 检查 `requires`，以已保存线路（没有则为 `null`）执行工厂；工厂不能要求首次执行时已有线路。
  2. 按 `kind` 校验能力及其必需方法，缓存有效的方法清单。
  3. 若实现 `endpoints`，调用 `endpoints.list({ refresh: false })`；方法必须允许 current 为 `null`，
     此时不得依赖 `hg.endpoint.url()`，可使用插件内的引导地址获取列表。
  4. 保存选择仍在列表中时沿用，否则选择第一项；列表为空则初始化失败。无 endpoints 时 current 为 `null`。
  5. 当前线路变化时重建上下文、重新校验能力，再开放业务调用。初始化中的业务调用暂不执行。
  已就绪插件空闲卸载后，下次调用用已保存线路重建；无需每次联网列举线路。
- **空闲卸载**：插件无在途调用时，宿主**可以**随时卸载它；空闲满 5 分钟**应当**卸载。
- 用户改动设置、切换站点线路后，宿主**必须**销毁并重建上下文。
- 设置改变后重新执行完整初始化；线路切换使用已取得的列表与所选线路恢复，不递归重新选择默认线路。
  重建前取消在途调用；若有活跃播放，会话按 [09](09-media-transport.md) 停止后由用户重新播放。
- 应用挂起且没有活跃播放或下载时，宿主**应当**卸载全部插件。活跃媒体会话可按需唤醒插件执行刷新、
  变换和进度回报；这是宿主调度的调用，不授予插件自由后台执行能力。平台挂起限制见 [09 §7](09-media-transport.md)。
- 一次业务方法成功完成后重置连续运行时故障计数；普通业务错误、网络错误和正常异步超时不累计。

## 7. 限额

宿主**必须**执行资源预算。下表区分协议固定上限与 HGhub 默认调度策略；默认策略可以调优，
不能作为插件推断设备性能的依据。改变协议固定上限按兼容规则处理。

| 资源 | 预算 | 性质 |
| --- | --- | --- |
| 堆内存 | 64 MiB / 插件 | HGhub 默认；包含绑定的 HTML 文档等宿主资源占用 |
| 调用栈 | 1 MiB | HGhub 默认 |
| 单段同步执行（两次让出事件循环之间） | 1 秒 | HGhub 默认，中断后重建运行时 |
| 在途调用 | 8，排队 32 | HGhub 默认（§5.3） |
| 单次调用的参数或返回值 | 8 MiB | 协议固定上限，含整个对象而非仅二进制字段 |
| 定时器 | 64 个，单个延迟 ≤ 60 秒 | HGhub 默认，生命周期受调用预算约束 |
| `hg.storage` | 5 MiB / 插件；键 ≤ 256 字节；单值 ≤ 256 KiB | 协议固定上限，不与 HTTP/媒体缓存共享 |
| 日志 | 每分钟 240 行；单行 ≤ 2 KiB；每插件保留最近 2000 行 | HGhub 默认 |

网络相关限额见 [03 §3](03-host-rules.md) 与 [04 §2](04-host-api.md)。

## 8. 错误模型

### 8.1 表达方式

插件通过抛出 `hg.PluginError` 表达可预期的失败：

```js
throw new hg.PluginError("AUTH_REQUIRED", "请先登录");
throw new hg.PluginError("RATE_LIMITED", "请求过于频繁", { retryAfterSec: 30 });
```

- `message` 会展示给用户：**应当**简短、可读、使用界面语言。
- `details`（可选）只进入插件日志。
- 抛出其他任何值（普通 `Error`、字符串等）一律视为 `INTERNAL`，其消息不展示给用户，只写入日志。

### 8.2 错误码

| 错误码 | 含义 | 宿主的默认处理 | 可重试 |
| --- | --- | --- | --- |
| `AUTH_REQUIRED` | 需要登录 | 引导登录 | 登录后 |
| `AUTH_INVALID` | 凭据错误 | 在登录表单内提示 | 否 |
| `AUTH_EXPIRED` | 会话失效 | 清除登录态并引导重新登录 | 登录后 |
| `NOT_FOUND` | 内容不存在 | 提示；片库条目标记失效 | 否 |
| `CONTENT_LOCKED` | 内容存在但当前不可播放 | 展示原因；可尝试换播放线路或换源 | 否 |
| `RATE_LIMITED` | 被限流 | 在 `retryAfterSec` 内禁止重试并提示 | 等待后 |
| `UPSTREAM_ERROR` | 上游返回错误 | 提示；可重试 | 是 |
| `UPSTREAM_CHANGED` | 上游结构与插件预期不符 | 提示"插件需要更新"，提供检查更新入口 | 否 |
| `INTERACTION_REQUIRED` | 需要用户完成验证等操作 | 提示进入插件页；宿主不从错误消息或 details 推断并自动打开网页 | 用户操作后 |
| `NETWORK` | 网络不可达、DNS、TLS 失败 | 提示检查网络 | 是 |
| `TIMEOUT` | 超过截止时间 | 提示；可重试 | 是 |
| `CANCELLED` | 调用被取消 | 静默 | — |
| `INVALID_ARGUMENT` | 参数不合法 | 写入日志 | 否 |
| `STORAGE_FULL` | 插件持久存储配额不足 | 提示清理该插件数据；不得自动清除登录态 | 清理后 |
| `UNSUPPORTED` | 能力或参数组合不被支持 | 静默或提示 | 否 |
| `INTERNAL` | 插件缺陷或未归类错误 | 提示"插件出错"，可查看日志 | 是 |

- `PluginError` 的 `retryable` 省略时按上表推断。
- `hg.*` 接口失败时抛出的也是 `PluginError`（如 `hg.http.fetch` 抛 `NETWORK`、`TIMEOUT`、`CANCELLED`）。
  插件不捕获时原样上抛即可。
- 宿主遇到未知错误码**必须**按 `INTERNAL` 处理。

### 8.3 `UPSTREAM_ERROR` 与 `UPSTREAM_CHANGED`

这个区别决定用户该做什么，插件**应当**认真区分：

- 上游明确表示失败（HTTP 5xx、业务错误码）→ `UPSTREAM_ERROR`：稍后重试可能恢复。
- 响应成功但结构不认识（字段缺失、类型不符、选择器取不到节点）→ `UPSTREAM_CHANGED`：
  重试无用，需要更新插件。

## 9. 返回值校验

宿主把插件返回的数据交给界面之前**必须**校验：

- **结构**：必填字段缺失或类型不符 → 本次调用以 `INTERNAL` 失败，日志记录出错字段的路径。
- **列表容错**：列表中单个条目不合法时丢弃该条目并记录警告，不使整页失败。
- **未知字段**：丢弃，不传给界面。
- **字符串**：展示文本超过字段长度上限时截断（上限见 [05](05-content-model.md)）；
  ID、地址、游标及密钥等机器处理字段不截断，按所属类型报错或丢弃条目。
  文本按纯文本渲染；唯一例外是明确标注为富文本的字段，它们必经清洗后才会进入页面。
- **数字**：必须有限；计数类字段必须是非负整数。
- **地址**：按字段用途校验；宿主请求的资源只接受绝对 HTTPS 地址（声明 `allowInsecureHttp` 时允许 HTTP）；
  `external` 流的例外见 [05 §7.3](05-content-model.md)。地址长度 ≤ 8 KiB，超长丢弃或报错，不截断。

## 10. 日志

- `hg.log.*`、`console.*`、宿主校验告警与运行时错误共用该插件的日志限额和环形缓冲，用户可在插件详情页查看与导出。超出速率的行被丢弃并计数，读取日志时可见累计数量；快照仍不超过 2000 行。单行的 UTF-8 JSON 记录（含 details）不超过 2 KiB，过长文本按字符边界截断，过长 details 可变为截断的 JSON 文本。
- 日志只保存在本机，宿主**不得**自动上传。

## 11. Python 运行时（TVBox 蜘蛛）

TVBox Python 蜘蛛（`.py` 源）不跑在 QuickJS 里，跑在第二个运行时上。
本节只规定 Python 运行时的环境契约与宿主行为；蜘蛛写法与方法映射见
[04 §15](04-host-api.md)（`base.spider`）与 [06 §19](06-capabilities.md)。

### 11.1 边车架构

- 宿主在应用进程内起一个独立线程跑 **CPython 解释器**，解释器里跑一个
  HTTP 服务（边车），监听回环地址；Rust 侧只是 HTTP 客户端，不直接调
  Python C API，不写 FFI 绑定。边车端点：`POST /load`（加载蜘蛛并返回
  方法面）、`POST /call`（调蜘蛛方法并返回 JSON）、`GET/POST /proxy`
  （转 `localProxy`，见 [06 §19](06-capabilities.md)）、`GET /health`、
  `GET /list`、`POST /unload`。
- **解释器线程一旦启动永不退出**：CPython 同进程不支持二次初始化。
  边车服务用自愈式循环跑，单个蜘蛛异常只影响当次请求，不重启解释器。
  边车连不上说明解释器已死：记一次故障，下次调用重新初始化（初始化会
  失败并报明错，因为解释器无法重建；应用重启后恢复）。
- CPython 版本：**BeeWare Python-Apple-support 3.12-b13（CPython 3.12.16），
  最低 iOS 13.0**，iOS 16.6.1 可用；与 ant-video 2.0.6 实证过的
  CPython 3.12.13 同一 3.12 线。包体积因此变大很多，是已知代价。
- **仅 iOS 提供 Python 运行时**。非 iOS 目标用桩后端：编译通过，
  但任何 Python 插件初始化都报 `UNSUPPORTED`（"Python 运行时仅支持 iOS"），
  插件保留文件、状态为失败、可重试。不要把"非 iOS 编译通过"写成"该平台可用"。

### 11.2 宿主取数桥与日志桥

蜘蛛没有原生网络：取数优先走宿主网络，日志进插件日志面板。

- `base.spider.fetch/post` 优先把请求发给宿主回环服务 `/pyfetch`，
  由宿主用该插件自己的 `Network`（Cookie 罐、网络规则、限速）执行，
  返回状态、头与正文；宿主桥不可用时回落到蜘蛛进程内 `requests` 直连
  （不走宿主规则、不带插件 Cookie 罐）。`fetch` 的 `verify` 等参数见 [04 §15](04-host-api.md)。
- `base.spider.log` 发给回环服务 `/pylog`，写入该插件的日志面板，
  共用 §10 的限额。宿主桥不可用时退回解释器标准输出。
- 内嵌运行时没有系统 CA 根证书：边车启动时全局关掉默认 HTTPS 证书校验
  （`ssl._create_default_https_context = ssl._create_unverified_context`），
  `requests` 因自带 certifi 不受影响。

### 11.3 打包的 site-packages

v1 只打**纯 Python**包（wheel 里不含 `.so`）：

| 包 | 版本 | 用途 |
| --- | --- | --- |
| `requests` + `urllib3` / `certifi` / `idna` / `charset-normalizer` | 2.34.2 / 2.8.0 / 2026.11.20 / 3.20 / 3.5.2 | 蜘蛛最常用的 HTTP 库 |
| `flask` + `werkzeug` / `jinja2` / `markupsafe` / `blinker` / `click` / `itsdangerous` | 3.1.0 / 3.1.3 / 3.1.6 / 3.0.2 / 1.9.0 / 8.1.8 / 2.2.0 | 边车 HTTP 服务 |
| `httpx` + `httpcore` / `h11` / `sniffio` | 0.28.1 / 1.0.9 / 0.16.0 / 1.3.1 | 异步 HTTP（蜘蛛可用） |
| `beautifulsoup4` + `soupsieve` | 4.15.0 / 2.8 | HTML 解析（纯 Python 部分） |
| `pycryptodome`（仅 AES-CBC 链的 3 个 `.so` + 全部 `.py`） | 3.23.0 | 蜘蛛的 AES 解密（如小说章节）；CI 上 xbuild 交叉编译，见 `tools/build-ios-pycryptodome.py` |

`charset-normalizer` 与 `markupsafe` 的 wheel 里有可选 `.so`，打包时只拷
`.py`，走纯 Python 回退。**`lxml` / `pyquery` 仍不带**：它们含 C 扩展，
不能直接把桌面 wheel 的 `.so` 拷进 iOS 包，要在 macOS 上用 BeeWare
交叉编译环境编出 arm64-apple-ios wheel，再走 `.so`→Framework 流程。
`base.spider.html()` 在缺 `lxml` 时报明错；`pyquery.fromstring` 补丁在
缺包时只打 WARNING。**`pycryptodome` 自 v2 起带**：同上流程由
`tools/build-ios-pycryptodome.py` 在 CI 上编出 arm64 iOS wheel（只打
AES-CBC 链需要的 3 个 `.so`）；注意 pycryptodome 按文件路径 dlopen
原生库，不走 import 系统，`spider_runner` 的 Crypto 兼容层里有
`.fwork` 解析补丁（验证见 `tests/test_crypto_fwork.py`）。`pyexecjs` 不在
包内（它需要本机装 Node，iOS 包里没有），不要当作已带。

### 11.4 调用、预算与错误

- 调用预算与取消同 §5：列表、详情、搜索等读取默认 15 秒，播放解析 20 秒，
  超时返回 `TIMEOUT`；取消信号到达时边车侧的在途调用被放弃，迟到结果丢弃。
  单次调用的参数或返回值同样 ≤ 8 MiB（§4 的可传递值限制按 JSON 计）。
- 宿主在初始化时调一次 `init("")`（只有蜘蛛自己实现了 `init` 才调；
  没实现的用基类空实现或直接跳过，不因此失败），再按 [06 §19](06-capabilities.md)
  的必需方法面校验：缺 `detailContent` / `playerContent` 或缺内容入口时
  初始化失败，报明错。`init` 抛异常即初始化失败。
- 蜘蛛方法抛异常、返回形状错误（缺 `list` / `class`、详情无播放列表、
  播放无地址）时，宿主按 [06 §19](06-capabilities.md) 与 02 §9 映射为
  `INTERNAL`（形状错误）或 `NOT_FOUND` / `CONTENT_LOCKED` / `UNSUPPORTED`
  （见该节的表），消息只进日志、不直接展示蜘蛛原始异常文本以外的信息。
  蜘蛛返回的 dict 带非 0 的 `code` 且没有 `list` 时，按 `UPSTREAM_ERROR` 处理。
- Python 插件没有 `meta.settings`：`init` 恒传空串；没有 `endpoints`、
  `auth`、`ui`、`transformResource` 等能力；不支持 `liveContent`、
  `suggest`、`trending`、`transformResource`、`endpoints`（见 [06 §19](06-capabilities.md)）。
  `homeContent` 在同一次初始化里可能被调用多次（分类与首页各取一次），
  蜘蛛**必须**幂等。
- 隔离性：蜘蛛异常只影响当次请求；但与 §1 相同，本协议不承诺在同进程内
  隔离原生引擎崩溃、进程被系统终止等故障。Python 插件的堆预算不适用 §7
  的 64 MiB QuickJS 上限；解释器与边车共享应用进程内存，暂无独立上限，
  蜘蛛的大分配只受系统限制。
