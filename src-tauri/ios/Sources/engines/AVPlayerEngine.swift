// AVPlayer 引擎：系统自带，零依赖、零许可证风险。
// 只吃 H.264/HEVC + MP4/HLS；MKV/FLV/WebM/VP9/AV1/DASH/ASS 不支持，
// 那些格式由 Auto 链里的 MDK / KSPlayer / mpv 接手。
// 取流地址就是 Rust media.rs 给的本地回环 session 地址
// （http://127.0.0.1:{port}/hpp/{id}/{index}），上游头/Range/密钥都由
// Rust 代理处理，这里直接播，不拼头、不改地址。

import AVFoundation
import AVKit
import UIKit

/// 用户点 AVPlayerViewController 的 Done 时靠它把“已关闭”传回插件，
/// 这样前端才能把最新进度回写并回落 WebView。
private final class DismissablePlayerViewController: AVPlayerViewController {
  var onDismiss: (() -> Void)?
  private var didFireDismiss = false

  override func viewDidDisappear(_ animated: Bool) {
    super.viewDidDisappear(animated)
    if isBeingDismissed && !didFireDismiss {
      didFireDismiss = true
      onDismiss?()
    }
  }
}

final class AVPlayerEngine: NSObject, NativePlayerEngine {
  var eventHandler: ((NativePlayerEvent) -> Void)?

  private var player: AVPlayer?
  private var playerItem: AVPlayerItem?
  private var controller: DismissablePlayerViewController?
  private var timeObserver: Any?
  private var statusObservation: NSKeyValueObservation?
  private var rate: Double = 1
  private var volume: Double = 1
  private var muted = false
  private var engineName = "avplayer"
  /// 更多面板用的静态配置（open() 里按前端发来的值存）：画面设置、前端
  /// store 里选中的播放内核、硬件加速开关值、有选集/画质与线路/评论面板的源。
  private var pictureMode = "fit"
  private var playbackEngine = "auto"
  private var hardwareAcceleration = true
  private var availablePanels: Set<String> = []
  private var morePanel: NativeMorePanel?
  /// 插件主动关（切内核、卸载清理）时置位：Done 是唯一的用户关闭口子，
  /// .closed 只从 viewDidDisappear 里发；不抑制的话切内核时旧引擎的
  /// dismiss 会误触发 .closed，前端以为用户点了 ×、直接退出该集。
  private var suppressClosed = false
  /// 容器可见性诊断（v0.0.172）：drawHierarchy 快照的平均亮度（0 黑 ~
  /// 1 白，-1 = 还没取到），0.5 秒进度回调里在主线程更新，随 state 一起出。
  private var snapshotBrightnessValue: Double = -1

  /// 诊断（v0.0.173）：key window（present() 里 OrientationPlugin 的
  /// connectedScenes 路子，不用已废弃的 UIApplication.shared.keyWindow）。
  private var keyWindow: UIWindow? {
    UIApplication.shared.connectedScenes
      .compactMap({ ($0 as? UIWindowScene)?.keyWindow }).first
  }

  /// 诊断（v0.0.172）：把容器视图画成一张小图，算平均亮度。视图会画但
  /// 没显示 → 亮度 > 0；视图本身画黑 → ~0。位图格式自己定（RGBA8），
  /// 不依赖渲染器的像素格式；主线程调（进度回调在主队列）。
  private func snapshotBrightness(of view: UIView) -> Double {
    let w = 48, h = 104
    guard
      let ctx = CGContext(
        data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4,
        space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue),
      let data = ctx.data
    else { return -1 }
    UIGraphicsPushContext(ctx)
    view.drawHierarchy(in: CGRect(x: 0, y: 0, width: w, height: h), afterScreenUpdates: false)
    UIGraphicsPopContext()
    let bytes = data.bindMemory(to: UInt8.self, capacity: w * h * 4)
    var sum: Double = 0
    for i in 0..<(w * h) {
      sum += (Double(bytes[i * 4]) + Double(bytes[i * 4 + 1]) + Double(bytes[i * 4 + 2])) / 3.0
    }
    return sum / Double(w * h) / 255.0
  }

  /// “更多播放选项”按钮（contentOverlayView 右上角，分辨率角标下面）。
  private let moreButton: UIButton = {
    let button = UIButton(type: .system)
    button.setImage(UIImage(systemName: "ellipsis.circle"), for: .normal)
    button.tintColor = .white
    button.backgroundColor = UIColor(white: 0, alpha: 0.55)
    button.layer.cornerRadius = 22
    button.clipsToBounds = true
    button.translatesAutoresizingMaskIntoConstraints = false
    button.accessibilityLabel = "更多播放选项"
    return button
  }()

  /// “选集”按钮（与更多并排；只有有选集面板的源才给）。
  private let episodesButton: UIButton = {
    let button = UIButton(type: .system)
    button.setImage(UIImage(systemName: "list.bullet"), for: .normal)
    button.tintColor = .white
    button.backgroundColor = UIColor(white: 0, alpha: 0.55)
    button.layer.cornerRadius = 22
    button.clipsToBounds = true
    button.translatesAutoresizingMaskIntoConstraints = false
    button.accessibilityLabel = "选集"
    return button
  }()

  /// 当前视频的原始分辨率（AVPlayerItem.presentationSize）；视频轨
  /// 没加载出来时为 .zero，覆盖层与 state 按 0 处理为不显示。
  var videoSize: CGSize {
    playerItem?.presentationSize ?? .zero
  }

  /// 原生全屏里的分辨率角标（contentOverlayView 右上角下方），未知尺寸时隐藏；
  /// 起播后显示 3 秒自动消失（与 WebView 路一致）。
  private let resolutionLabel: UILabel = {
    let label = UILabel()
    label.font = .systemFont(ofSize: 13, weight: .bold)
    label.textColor = .white
    label.backgroundColor = UIColor(white: 0, alpha: 0.55)
    label.layer.cornerRadius = 11
    label.clipsToBounds = true
    label.textAlignment = .center
    label.translatesAutoresizingMaskIntoConstraints = false
    label.isHidden = true
    return label
  }()

  /// 分辨率角标 3 秒自动消失的定时器；只在角标刚出现时起一次，0.5s 的刷新不续期。
  private var resolutionHideTimer: Timer?

  var currentState: NativePlayerState {
    let position = player.map { $0.currentTime().seconds } ?? 0
    let duration = playerItem.map { $0.duration.seconds } ?? 0
    let size = videoSize
    return NativePlayerState(
      engine: engineName,
      playing: (player?.rate ?? 0) > 0 && player?.error == nil,
      position: position.isFinite ? position : 0,
      duration: duration.isFinite && !duration.isNaN ? duration : 0,
      rate: rate,
      volume: volume,
      muted: muted,
      videoWidth: Int(size.width),
      videoHeight: Int(size.height),
      // 诊断（v0.0.172）：容器可见性——隐藏/透明/尺寸/窗口尺寸现读（便宜，
      // 不经过定时器），快照亮度走进度回调缓存。
      containerHidden: controller?.view.isHidden ?? false,
      containerAlpha: controller.map { Double($0.view.alpha) } ?? 1,
      containerBounds: controller.map { "\(Int($0.view.bounds.width))x\(Int($0.view.bounds.height))" } ?? "",
      windowBounds: controller?.view.window.map { "\(Int($0.bounds.width))x\(Int($0.bounds.height))" } ?? "none",
      snapshotBrightness: snapshotBrightnessValue,
      // 诊断（v0.0.173）：容器所在窗口是不是 key window、有没有被藏。
      windowIsKey: controller.map { $0.view.window != nil && $0.view.window == keyWindow } ?? false,
      windowHidden: controller?.view.window?.isHidden ?? false)
  }

  func open(
    url: URL, position: Double, rate: Double, volume: Double, muted: Bool, title: String?,
    hardwareAcceleration: Bool,
    pictureMode: String, playbackEngine: String, panels: [String],
    present: @escaping (UIViewController) -> Void,
    completion: @escaping (Result<NativePlayerState, Error>) -> Void
  ) {
    self.rate = rate
    self.volume = volume
    self.muted = muted
    self.pictureMode = pictureMode
    self.playbackEngine = playbackEngine
    self.hardwareAcceleration = hardwareAcceleration
    self.availablePanels = Set(panels)
    self.snapshotBrightnessValue = -1
    // title 在 AVPlayerViewController 上没有展示位，忽略（不影响播放）。
    // AVPlayer 没有硬解开关：永远用 VideoToolbox 硬解 H.264/HEVC，
    // 不支持的格式直接播不了——hardwareAcceleration 在此忽略。
    _ = (title, hardwareAcceleration)

    let asset = AVURLAsset(url: url)
    let item = AVPlayerItem(asset: asset)
    let player = AVPlayer(playerItem: item)
    player.volume = Float(volume)
    player.isMuted = muted
    // defaultRate 只在 iOS 16.0+ 可用；部署目标是 iOS 15.0，15 上跳过
    // 预设倍速即可（setRate 里 playImmediately(atRate:) 的路子不受影响）。
    if #available(iOS 16.0, *) {
      player.defaultRate = Float(rate)
    }
    self.player = player
    self.playerItem = item

    var didComplete = false
    let finish: (Result<NativePlayerState, Error>) -> Void = { [weak self] result in
      guard let self = self, !didComplete else { return }
      didComplete = true
      completion(result)
    }

    // 起播失败（如回环地址不可达 / 媒体损坏）走 error 事件 + open 失败，
    // 前端据此回落下一个引擎或 WebView。
    statusObservation = item.observe(\.status, options: [.new]) { [weak self] item, _ in
      guard let self = self else { return }
      if item.status == .failed {
        let message = item.error?.localizedDescription ?? "AVPlayer 加载失败"
        self.eventHandler?(.error(message))
        finish(.failure(NativePlayerUnavailableError(message: message)))
      }
    }
    NotificationCenter.default.addObserver(
      self, selector: #selector(itemDidEnd),
      name: .AVPlayerItemDidPlayToEndTime, object: item)
    NotificationCenter.default.addObserver(
      self, selector: #selector(itemDidFail(_:)),
      name: .AVPlayerItemFailedToPlayToEndTime, object: item)

    timeObserver = player.addPeriodicTimeObserver(
      forInterval: CMTime(seconds: 0.5, preferredTimescale: 600), queue: .main
    ) { [weak self] time in
      guard let self = self else { return }
      let position = time.seconds
      guard position.isFinite else { return }
      self.updateResolutionLabel()
      // 诊断（v0.0.172）：主线程给容器视图拍一张小快照算亮度，随 state 一起出。
      if let view = self.controller?.view {
        self.snapshotBrightnessValue = self.snapshotBrightness(of: view)
      }
      self.eventHandler?(
        .time(position: position, duration: self.currentState.duration, videoSize: self.videoSize))
    }

    let controller = DismissablePlayerViewController()
    controller.player = player
    controller.modalPresentationStyle = .fullScreen
    controller.onDismiss = { [weak self] in
      guard let self = self, !self.suppressClosed else { return }
      self.eventHandler?(.closed)
    }
    // 画面设置（WebView 更多播放选项里当前值）：AVPlayer 只有 videoGravity
    // 三档，没有定死 16:9 / 4:3 的口子，面板里也不给这两档。
    controller.videoGravity = Self.videoGravity(for: pictureMode)
    self.controller = controller
    // 分辨率角标放在 AVPlayerViewController 的 contentOverlayView 右上角下方：
    // 顶部系统控制条之下、视频之上；起播显示 3 秒后自动消失。
    // contentOverlayView 是 UIView?，没有时只跳过角标，不影响起播。
    if resolutionLabel.superview == nil, let overlay = controller.contentOverlayView {
      overlay.addSubview(resolutionLabel)
      NSLayoutConstraint.activate([
        resolutionLabel.topAnchor.constraint(
          equalTo: overlay.topAnchor, constant: 72),
        resolutionLabel.trailingAnchor.constraint(
          equalTo: overlay.trailingAnchor, constant: -12),
      ])
    }
    // “更多播放选项”与“选集”按钮（与 WebView 全屏控制栏右上角同一批，
    // 见 NativeMorePanel）：分辨率角标下面；系统控制条之外，
    // contentOverlayView 一直能点。选集只有有选集面板的源才给。
    if moreButton.superview == nil, let overlay = controller.contentOverlayView {
      moreButton.addTarget(self, action: #selector(onMore), for: .touchUpInside)
      overlay.addSubview(moreButton)
      NSLayoutConstraint.activate([
        moreButton.topAnchor.constraint(equalTo: overlay.topAnchor, constant: 106),
        moreButton.trailingAnchor.constraint(equalTo: overlay.trailingAnchor, constant: -12),
        moreButton.widthAnchor.constraint(equalToConstant: 44),
        moreButton.heightAnchor.constraint(equalToConstant: 44),
      ])
      if availablePanels.contains("episodes") {
        episodesButton.addTarget(self, action: #selector(onEpisodes), for: .touchUpInside)
        overlay.addSubview(episodesButton)
        NSLayoutConstraint.activate([
          episodesButton.topAnchor.constraint(equalTo: overlay.topAnchor, constant: 106),
          episodesButton.trailingAnchor.constraint(equalTo: moreButton.leadingAnchor, constant: -8),
          episodesButton.widthAnchor.constraint(equalToConstant: 44),
          episodesButton.heightAnchor.constraint(equalToConstant: 44),
        ])
      }
    }
    resolutionHideTimer?.invalidate()
    resolutionHideTimer = nil
    resolutionLabel.isHidden = true
    updateResolutionLabel()
    present(controller)
    // 守卫（v0.0.172，与 mpv 同款）：present 被 UIKit 丢掉时
    // （presentingViewController 仍为空），AVPlayer 会在没上屏的层上继续
    // 播声音，画面与控制层永远到不了屏幕——直接报失败，让播放链回落，
    // 不留黑屏有声、退不出来的死局。171 真机 AVPlayer 对照就是这么黑的，
    // 只是当时没守卫、日志还写了 opened。
    guard controller.presentingViewController != nil else {
      close(completion: nil)
      finish(.failure(NativePlayerUnavailableError(message: "AVPlayer 原生容器没弹出来（present 被丢掉）")))
      return
    }

    if position > 0 {
      player.seek(
        to: CMTime(seconds: position, preferredTimescale: 600),
        toleranceBefore: .zero, toleranceAfter: .zero)
    }
    player.playImmediately(atRate: Float(rate))
    finish(.success(currentState))
  }

  @objc private func itemDidEnd() {
    eventHandler?(.ended)
  }

  @objc private func itemDidFail(_ notification: Notification) {
    let message =
      (notification.userInfo?[AVPlayerItemFailedToPlayToEndTimeErrorKey] as? Error)?
      .localizedDescription ?? "AVPlayer 播放失败"
    eventHandler?(.error(message))
  }

  /// 刷新覆盖层角标：presentationSize 已知就显示“1920×1080”，否则隐藏。
  /// 每 0.5s 的进度回调里调一次，HLS 切清晰度时也能跟上；起播后显示
  /// 3 秒自动消失（只在角标刚出现时起一次定时器，刷新不续期）。
  private func updateResolutionLabel() {
    let size = videoSize
    guard size.width > 0 && size.height > 0 else {
      resolutionHideTimer?.invalidate()
      resolutionHideTimer = nil
      resolutionLabel.isHidden = true
      return
    }
    resolutionLabel.text = " \(Int(size.width))×\(Int(size.height)) "
    if resolutionLabel.isHidden {
      resolutionLabel.isHidden = false
      resolutionHideTimer?.invalidate()
      resolutionHideTimer = Timer.scheduledTimer(withTimeInterval: 3.0, repeats: false) { [weak self] _ in
        self?.resolutionLabel.isHidden = true
      }
    }
  }

  func play() {
    player?.playImmediately(atRate: Float(rate))
  }

  func pause() {
    player?.pause()
  }

  func seek(to position: Double) {
    player?.seek(
      to: CMTime(seconds: position, preferredTimescale: 600),
      toleranceBefore: .zero, toleranceAfter: .zero)
  }

  func setRate(_ rate: Double) {
    self.rate = rate
    if #available(iOS 16.0, *) {
      player?.defaultRate = Float(rate)
    }
    if player?.rate ?? 0 > 0 {
      player?.playImmediately(atRate: Float(rate))
    }
  }

  func setVolume(_ volume: Double, muted: Bool) {
    self.volume = volume
    self.muted = muted
    player?.volume = Float(volume)
    player?.isMuted = muted
  }

  /// 画面设置（与 WebView 更多播放选项同一批值）：AVPlayer 只有
  /// videoGravity 三档——适应 .resizeAspect、拉伸 .resize、铺满
  /// .resizeAspectFill；没有定死 16:9 / 4:3 的口子，面板里也不给这两档。
  private static func videoGravity(for mode: String) -> AVLayerVideoGravity {
    switch mode {
    case "stretch": return .resize
    case "fill": return .resizeAspectFill
    default: return .resizeAspect
    }
  }

  func setPictureMode(_ mode: String) {
    pictureMode = mode
    controller?.videoGravity = Self.videoGravity(for: mode)
  }

  /// 更多面板里需要前端办的事：原样发 "native-player-action" 事件，
  /// 前端在 Feed 里接住办（切内核、硬件加速开关、SenPlayer、下载、
  /// 打开前端面板）。
  func requestAction(_ action: String, _ value: String?) {
    eventHandler?(.action(action, value))
  }

  /// 面板里“退出播放”调：与点 Done 同路——dismiss 后 viewDidDisappear
  /// 里发 .closed（suppressClosed 只在插件主动 close 时置位，用户点的
  /// 不抑制）。
  func userClose() {
    controller?.dismiss(animated: true, completion: nil)
  }

  @objc private func onMore() {
    presentMorePanel()
  }

  @objc private func onEpisodes() {
    requestAction("openPanel", "episodes")
  }

  private func presentMorePanel() {
    guard let controller = controller, morePanel == nil else { return }
    let panel = NativeMorePanel(
      config: NativeMorePanelConfig(
        engineName: "avplayer", playbackEngine: playbackEngine, pictureMode: pictureMode,
        hardwareAcceleration: hardwareAcceleration, supportsFixedAspect: false,
        availablePanels: availablePanels),
      engine: self,
      rate: rate, volume: volume, muted: muted)
    panel.onDidDismiss = { [weak self] in self?.morePanel = nil }
    panel.translatesAutoresizingMaskIntoConstraints = false
    controller.view.addSubview(panel)
    NSLayoutConstraint.activate([
      panel.topAnchor.constraint(equalTo: controller.view.topAnchor),
      panel.bottomAnchor.constraint(equalTo: controller.view.bottomAnchor),
      panel.leadingAnchor.constraint(equalTo: controller.view.leadingAnchor),
      panel.trailingAnchor.constraint(equalTo: controller.view.trailingAnchor),
    ])
    morePanel = panel
    panel.show()
  }

  func close(completion: (() -> Void)? = nil) {
    resolutionHideTimer?.invalidate()
    resolutionHideTimer = nil
    if let observer = timeObserver {
      player?.removeTimeObserver(observer)
      timeObserver = nil
    }
    statusObservation?.invalidate()
    statusObservation = nil
    NotificationCenter.default.removeObserver(self)
    player?.pause()
    morePanel?.removeFromSuperview()
    morePanel = nil
    // 插件主动关（切内核、卸载清理）不发 .closed：Done 是唯一的用户关闭
    // 口子，.closed 只从 viewDidDisappear 里发；不抑制的话切内核时旧引擎
    // 的 dismiss 会误触发 .closed，前端以为用户点了 ×、直接退出该集。
    suppressClosed = true
    // 容器已不在时 completion 直接跑：插件切内核时先关旧引擎再开新引擎，
    // 关的那步没容器（打开失败半路）也不能把新引擎的 open 挂住。
    if let controller = controller {
      controller.dismiss(animated: true, completion: completion)
    } else {
      completion?()
    }
    controller = nil
    playerItem = nil
    player = nil
    snapshotBrightnessValue = -1
  }
}

// 方法已满足 NativePlayerControlTarget（play/pause/seek/setRate/
// setVolume/userClose/setPictureMode/requestAction），只声明 conformance，
// 让 NativeMorePanel 能以协议类型持有它。
extension AVPlayerEngine: NativePlayerControlTarget {}
