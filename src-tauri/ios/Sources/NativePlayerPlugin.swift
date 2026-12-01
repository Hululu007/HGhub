// iOS 原生播放器插件：Tauri 移动插件，名字 "native-player"。
// 写法对照本地 Tauri 2.12.5 的官方模板：
//   - 基类 / 事件：tauri-2.12.5/mobile/ios-api/Sources/Tauri/Plugin/Plugin.swift
//    （`open class Plugin`，`trigger(_:data:)`，`manager.viewController`）
//   - 调用约定：tauri-plugin-dialog-2.8.3/ios/Sources/DialogPlugin.swift
//    （`@objc func xxx(_ invoke: Invoke) throws`，`invoke.parseArgs` /
//     `invoke.resolve` / `invoke.reject`，结尾的
//     `@_cdecl("init_plugin_...") public func initNativePlayerPlugin() -> Plugin`）
// Rust 侧见 src-tauri/src/native_player.rs：
//   `tauri::ios_plugin_binding!(init_plugin_native_player)` +
//   `api.register_ios_plugin(init_plugin_native_player)`。
//
// 本机无 Xcode/Swift 工具链：本文件未编译，由 src-tauri/build.rs 在
// macOS 构建时经 SwiftLinker 编成静态库链进 Rust（见
// docs/developers/native-players.md）。

import Tauri
import UIKit

// MARK: - 与 Rust / 前端对齐的模型

/// Rust open_payload 发来的 JSON。注意 Rust 用 snake_case（session_id），
/// 这里用 CodingKeys 映射，字段名本身与前端 NativePlayerOpenOptions 一致。
struct NativePlayerOpenArgs: Decodable {
  var engine: String
  var url: String
  var sessionId: String
  var position: Double
  var rate: Double
  var volume: Double
  var muted: Bool
  var title: String?
  /// mpv 硬件加速（v0.0.146）：true = videotoolbox-copy，false = 软解；
  /// 缺省 true（旧前端没发这个键时默认硬解）。其它引擎忽略。
  var hardwareAcceleration: Bool?
  /// 画面设置（WebView 更多播放选项里当前值，fit/stretch/fill/16:9/4:3）：
  /// 原生打开时直接按它铺画面；缺省 fit。mpv 另支持 16:9 / 4:3 定死比例，
  /// AVPlayer / AetherEngine 只有适应 / 拉伸 / 铺满（videoGravity）。
  var pictureMode: String?
  /// 前端 store 里选中的播放内核（auto 时为 "auto"，与实际打开的 engine
  /// 不同）：原生更多面板里“播放内核”一段默认选它；缺省 auto。
  var playbackEngine: String?
  /// 前端有的面板键（episodes/playback/comments/detail 等，见 Feed 的
  /// panels）：原生更多面板只给有的那几个快捷入口；缺省空。
  var panels: [String]?

  enum CodingKeys: String, CodingKey {
    case engine, url, position, rate, volume, muted, title
    case sessionId = "session_id"
    case hardwareAcceleration = "hardware_acceleration"
    case pictureMode = "picture_mode"
    case playbackEngine = "playback_engine"
    case panels
  }
}

struct NativePlayerSeekArgs: Decodable {
  var position: Double
}

struct NativePlayerRateArgs: Decodable {
  var rate: Double
}

struct NativePlayerVolumeArgs: Decodable {
  var volume: Double
  var muted: Bool
}

/// 与 Rust NativePlayerState 对齐的模型。注意：本 struct 无 CodingKeys，
/// 编码后键名就是 Swift 属性名（videoWidth/videoHeight 驼峰）；Rust 侧
/// 用 serde rename_all="camelCase" 对齐，不要改成 snake_case，否则
/// Rust 解回包时报 missing field `video_width`。
struct NativePlayerState: Encodable {
  var engine: String?
  var playing: Bool
  var position: Double
  var duration: Double
  var rate: Double
  var volume: Double
  var muted: Bool
  /// 当前视频原始分辨率（像素）；0 表示未知。
  var videoWidth: Int
  var videoHeight: Int
  /// mpv 诊断（v0.0.137 起）：.log 事件到不了前端，改走 state 命令。
  /// 最近 30 行 mpv 日志 + 总行数 + 事件循环是否跑起来过；其它引擎恒为默认。
  var mpvLogCount: Int = 0
  var mpvLogLines: [String] = []
  var mpvEventLoopAlive: Bool = false
  /// mpv 诊断（v0.0.139 起）：138 真机 mpv 日志行数恒为 0，靠日志行定位
  /// 到此为止，改直接读 mpv 状态量。idle-active / vo-configured /
  /// paused-for-cache 三个 mpv 属性 + 事件循环累计排空数 + 打开时的
  /// initialize/loadfile 返回码与 URL scheme/host（只记 host，不记
  /// path/query）；其它引擎恒为默认。
  var mpvIdleActive: Bool = false
  var mpvVoConfigured: Bool = false
  var mpvPausedForCache: Bool = false
  var mpvEventsDrained: Int = 0
  var mpvOpenDiag: String = ""
  /// mpv 诊断（v0.0.171）：渲染帧计数 + 容器是否还在窗口里；其它引擎恒为默认。
  var mpvFramesPresented: Int = 0
  var mpvRenderNoFrame: Int = 0
  var mpvRenderNotReady: Int = 0
  var mpvLastRender: Int32 = -999
  var mpvOnScreen: Bool = false
  /// 容器可见性诊断（v0.0.172）：区分“present 被丢掉 / 容器进了窗口但没
  /// 显示 / 视图本身画黑”。mpv 与 AVPlayer 都填；其它引擎恒为默认。
  /// snapshotBrightness 是 drawHierarchy 快照的平均亮度（0 黑 ~ 1 白，
  /// -1 = 还没取到）；视图会画但没显示 → 亮度 > 0，视图本身画黑 → ~0。
  /// drawHierarchy 抓不到 GL 内容时 mpv 的视频区会偏黑，读数以覆盖层为准。
  var containerHidden: Bool = false
  var containerAlpha: Double = 1
  var containerBounds: String = ""
  var windowBounds: String = ""
  var snapshotBrightness: Double = -1
  /// 窗口诊断（v0.0.173）：容器所在窗口是不是 key window、有没有被藏；
  /// mpv 与 AVPlayer 都填；其它引擎恒为默认。presentWindowDiag 是
  /// present 那一刻插件记的窗口状态（只在 open 回包里有，轮询的 state
  /// 里是空串——轮询看每秒的 windowIsKey/windowHidden）。
  var windowIsKey: Bool = false
  var windowHidden: Bool = false
  var presentWindowDiag: String = ""
}

// MARK: - 引擎事件（经 trigger 发回前端，见前端 nativePlayer.ts）

struct NativePlayerTimeEvent: Encodable {
  var engine: String
  var sessionId: String
  var position: Double
  var duration: Double
  /// 当前视频原始分辨率（像素）；0 表示未知。
  var videoWidth: Int
  var videoHeight: Int
}

struct NativePlayerEndEvent: Encodable {
  var engine: String
  var sessionId: String
  var position: Double
}

struct NativePlayerErrorEvent: Encodable {
  var engine: String
  var sessionId: String
  var message: String
}

struct NativePlayerClosedEvent: Encodable {
  var engine: String
  var sessionId: String
  var position: Double
}

/// mpv 自己的日志行（诊断用，见 MPVEngine 的 requestLogMessages）：
/// message 是 "前缀: 内容"，前端写进运行日志，不触发播放失败。
struct NativePlayerLogEvent: Encodable {
  var engine: String
  var sessionId: String
  var message: String
}

/// 原生更多面板里需要前端办的事（见前端 nativePlayer.ts 的
/// NativePlayerActionEvent）：action 取值见那里的注释；value 缺省为空。
struct NativePlayerActionEvent: Encodable {
  var engine: String
  var sessionId: String
  var action: String
  var value: String?
}

enum NativePlayerEvent {
  case time(position: Double, duration: Double, videoSize: CGSize)
  case ended
  case error(String)
  case closed
  case log(String)
  case action(String, String?)
}

// MARK: - 统一引擎协议：四个引擎都实现它，插件只认这个接口

protocol NativePlayerEngine: AnyObject {
  var eventHandler: ((NativePlayerEvent) -> Void)? { get set }
  var currentState: NativePlayerState { get }
  /// 当前视频原始分辨率；未知时为 .zero（前端与覆盖层按 0 处理为不显示）。
  var videoSize: CGSize { get }
  func open(
    url: URL, position: Double, rate: Double, volume: Double, muted: Bool, title: String?,
    hardwareAcceleration: Bool,
    pictureMode: String, playbackEngine: String, panels: [String],
    present: @escaping (UIViewController) -> Void,
    completion: @escaping (Result<NativePlayerState, Error>) -> Void
  )
  func play()
  func pause()
  func seek(to position: Double)
  func setRate(_ rate: Double)
  func setVolume(_ volume: Double, muted: Bool)
  /// 拆播放器、dismiss 容器；completion 在 dismiss 动画跑完后跑（容器
  /// 已不在时直接跑）。插件切内核时靠它先拆旧引擎再开新引擎，present
  /// 才不会撞上 dismiss 转场。注意：协议方法不能写默认值（Swift 不允许），
  /// 所以经协议类型调时必须传参（传 nil 即不等待）；各引擎自己的实现
  /// 保留 = nil，引擎内部仍可直接 close()。
  func close(completion: (() -> Void)?)
}

struct NativePlayerUnavailableError: LocalizedError {
  var message: String
  var errorDescription: String? { message }
}

// MARK: - 插件本体

class NativePlayerPlugin: Plugin {
  private var engine: (any NativePlayerEngine)?
  private var engineName: String?
  private var sessionId: String?
  private var lastPosition: Double = 0
  private var lastDuration: Double = 0
  /// present 被丢掉时（v0.0.171）：present 那一刻 presenter 的状态，
  /// open 失败是这条时附在报错后面，前端日志里能看到为什么丢掉。
  private var lastPresentDiag = ""

  private func makeEngine(_ name: String) -> (any NativePlayerEngine)? {
    switch name {
    case "avplayer": return AVPlayerEngine()
    case "mdk": return MDKEngine()
    case "ksplayer": return KSPlayerEngine()
    case "mpv": return MPVEngine()
    case "aether": return AetherPlayerEngine()
    default: return nil
    }
  }

  private func present(_ viewController: UIViewController) {
    // 诊断（v0.0.171）：present 那一刻 presenter 是不是正弹着/正收着、
    // 根视图在不在窗口里——重开被丢掉时，看这行就知道撞上了什么。
    // 诊断（v0.0.172）：再加 key window 存不存在、窗口数、根窗口是不是
    // key window、presented 链有多深——容器进了层级但没显示时，看这行
    // 分是窗口问题还是呈现问题。key window 按 OrientationPlugin 的
    // connectedScenes 路子取，不用已废弃的 UIApplication.shared.keyWindow。
    // 修法（v0.0.174）：173 真机钉死容器在被藏的 WebHome 窗口里——
    // manager.viewController 跟着当前活动窗口走，用户在 WebHome 里点播
    // 时它就是 WebHome 的 VC，容器落在 WebHome 窗口、随 WebHome 一起
    // 被藏。改从 key window（WebHome 藏后就是主窗口）的根 VC present；
    // 没 key window 时回落到 manager.viewController（旧行为）。
    let keyWindow = UIApplication.shared.connectedScenes
      .compactMap({ ($0 as? UIWindowScene)?.keyWindow }).first
    let windowCount = UIApplication.shared.connectedScenes
      .compactMap({ $0 as? UIWindowScene }).flatMap({ $0.windows }).count
    let presenter = keyWindow?.rootViewController ?? manager.viewController
    if let root = presenter {
      var chain = 0
      var vc: UIViewController? = root.presentedViewController
      while vc != nil { chain += 1; vc = vc?.presentedViewController }
      lastPresentDiag = "presented=\(root.presentedViewController != nil ? 1 : 0) dismissing=\(root.isBeingDismissed ? 1 : 0) presenting=\(root.isBeingPresented ? 1 : 0) rootWin=\(root.view.window != nil ? 1 : 0) keyWin=\(keyWindow != nil ? 1 : 0) wins=\(windowCount) rootIsKey=\(root.view.window != nil && root.view.window == keyWindow ? 1 : 0) chain=\(chain)"
    } else {
      lastPresentDiag = "root=nil keyWin=\(keyWindow != nil ? 1 : 0) wins=\(windowCount)"
    }
    presenter?.present(viewController, animated: true, completion: nil)
  }

  private func forwardEvent(_ event: NativePlayerEvent) {
    guard let engineName = engineName, let sessionId = sessionId else { return }
    do {
      switch event {
      case .time(let position, let duration, let videoSize):
        lastPosition = position
        lastDuration = duration
        try trigger(
          "native-player-time",
          data: NativePlayerTimeEvent(
            engine: engineName, sessionId: sessionId, position: position, duration: duration,
            videoWidth: Int(videoSize.width), videoHeight: Int(videoSize.height)))
      case .ended:
        lastPosition = engine?.currentState.position ?? lastPosition
        try trigger(
          "native-player-ended",
          data: NativePlayerEndEvent(
            engine: engineName, sessionId: sessionId, position: lastPosition))
        engine = nil
      case .error(let message):
        try trigger(
          "native-player-error",
          data: NativePlayerErrorEvent(
            engine: engineName, sessionId: sessionId, message: message))
        engine = nil
      case .closed:
        lastPosition = engine?.currentState.position ?? lastPosition
        try trigger(
          "native-player-closed",
          data: NativePlayerClosedEvent(
            engine: engineName, sessionId: sessionId, position: lastPosition))
        engine = nil
      case .log(let message):
        // 只转发、不结束播放：mpv 日志不是播放失败。
        try trigger(
          "native-player-log",
          data: NativePlayerLogEvent(
            engine: engineName, sessionId: sessionId, message: message))
      case .action(let action, let value):
        // 只转发、不结束播放：前端接住后办（切内核、开面板、跳 SenPlayer…），
        // 原生容器本身不动，等前端调 open/close 再动。
        try trigger(
          "native-player-action",
          data: NativePlayerActionEvent(
            engine: engineName, sessionId: sessionId, action: action, value: value))
      }
    } catch {
      // 事件发不出去不影响播放本身；播放状态仍可由 state 命令查询。
    }
  }

  private func requireEngine(_ invoke: Invoke) -> (any NativePlayerEngine)? {
    guard let engine = engine else {
      invoke.reject("没有正在播放的原生播放器")
      return nil
    }
    return engine
  }

  private func resolveState(_ invoke: Invoke, from engine: (any NativePlayerEngine)? = nil) {
    if let engine = engine ?? self.engine {
      invoke.resolve(engine.currentState)
    } else {
      invoke.resolve(
        NativePlayerState(
          engine: engineName, playing: false, position: lastPosition, duration: lastDuration,
          rate: 1, volume: 1, muted: false, videoWidth: 0, videoHeight: 0))
    }
  }

  @objc public func open(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(NativePlayerOpenArgs.self)
    guard let url = URL(string: args.url) else {
      invoke.reject("无效的播放地址")
      return
    }
    guard let next = makeEngine(args.engine) else {
      invoke.reject("未知的播放引擎：\(args.engine)")
      return
    }
    DispatchQueue.main.async {
      // 切内核时先把旧引擎的容器拆干净（dismiss 动画跑完）再开新引擎：
      // present 正撞上 dismiss 转场会被 UIKit 直接丢掉，新容器弹不出来。
      // 没旧引擎时直接开。
      let openNext = { [weak self] in
        guard let self = self else { return }
        self.engine = next
        self.engineName = args.engine
        self.sessionId = args.sessionId
        self.lastPosition = args.position
        self.lastDuration = 0
        next.eventHandler = { [weak self] event in self?.forwardEvent(event) }
        next.open(
          url: url, position: args.position, rate: args.rate, volume: args.volume,
          muted: args.muted, title: args.title, hardwareAcceleration: args.hardwareAcceleration ?? true,
          pictureMode: args.pictureMode ?? "fit", playbackEngine: args.playbackEngine ?? "auto",
          panels: args.panels ?? [],
          present: { [weak self] viewController in self?.present(viewController) }
        ) { result in
          switch result {
          case .success(var state):
            // 诊断（v0.0.173）：present 那一刻的窗口状态随 open 回包出，
            // 前端 opened 行写出来；轮询的 state 里这字段是空串。
            state.presentWindowDiag = self.lastPresentDiag
            self.lastPosition = state.position
            self.lastDuration = state.duration
            invoke.resolve(state)
          case .failure(let error):
            self.engine = nil
            var message = error.localizedDescription
            if message.contains("present 被丢掉") {
              message += " [\(self.lastPresentDiag)]"
            }
            invoke.reject(message)
          }
        }
      }
      if let old = self.engine {
        old.close(completion: openNext)
      } else {
        openNext()
      }
    }
  }

  @objc public func close(_ invoke: Invoke) throws {
    DispatchQueue.main.async {
      self.engine?.close(completion: nil)
      self.engine = nil
      invoke.resolve()
    }
  }

  @objc public func play(_ invoke: Invoke) throws {
    guard let engine = requireEngine(invoke) else { return }
    DispatchQueue.main.async {
      engine.play()
      self.resolveState(invoke, from: engine)
    }
  }

  @objc public func pause(_ invoke: Invoke) throws {
    guard let engine = requireEngine(invoke) else { return }
    DispatchQueue.main.async {
      engine.pause()
      self.resolveState(invoke, from: engine)
    }
  }

  @objc public func seek(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(NativePlayerSeekArgs.self)
    guard let engine = requireEngine(invoke) else { return }
    DispatchQueue.main.async {
      engine.seek(to: args.position)
      self.resolveState(invoke, from: engine)
    }
  }

  @objc public func setRate(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(NativePlayerRateArgs.self)
    guard let engine = requireEngine(invoke) else { return }
    DispatchQueue.main.async {
      engine.setRate(args.rate)
      self.resolveState(invoke, from: engine)
    }
  }

  @objc public func setVolume(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(NativePlayerVolumeArgs.self)
    guard let engine = requireEngine(invoke) else { return }
    DispatchQueue.main.async {
      engine.setVolume(args.volume, muted: args.muted)
      self.resolveState(invoke, from: engine)
    }
  }

  @objc public func state(_ invoke: Invoke) throws {
    resolveState(invoke)
  }
}

/// Rust 侧 `tauri::ios_plugin_binding!(init_plugin_native_player)` 找的就是
/// 这个符号；C 符号名改了要同步改 Rust 侧的宏参数。Swift 函数名本身
/// 在包内必须唯一（OrientationPlugin 里的同名函数叫 initOrientationPlugin）。
@_cdecl("init_plugin_native_player")
public func initNativePlayerPlugin() -> Plugin {
  return NativePlayerPlugin()
}
