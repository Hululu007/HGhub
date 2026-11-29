// 原生播放的“更多播放选项”面板（与 WebView 更多播放选项同款内容，
// 原生 UIKit 实现）：播着原生时前端的 Sheet 盖在 WebView 里、被原生
// 模态盖住看不见，所以这里在原生容器里另建一个。
// mpv / AetherEngine 走 MPVControlOverlay 里的更多按钮，AVPlayer 走
// contentOverlayView 里的更多按钮，共用这一个面板类。
// 面板里能自己办的（倍速、音量、画面设置、退出）直接调引擎；需要前端
// 办的（切内核、硬件加速开关、SenPlayer、下载、打开前端面板）走
// requestAction 发 "native-player-action" 事件，前端在 Feed 里接住办。
// 收藏、画中画不在面板里：收藏改了原生侧看不见反馈，画中画原生 mpv /
// Aether 没有现成路子（AVPlayer 自带系统画中画按钮）。

import UIKit

/// 建面板时一次给定的静态配置（打开原生时前端发来的值）；倍速 / 音量 /
// 静音读打开面板那一刻的最新状态，不用这里的快照。
struct NativeMorePanelConfig {
  var engineName: String
  var playbackEngine: String
  var pictureMode: String
  var hardwareAcceleration: Bool
  var supportsFixedAspect: Bool
  var availablePanels: Set<String>
}

final class NativeMorePanel: UIView {
  weak var engine: (any NativePlayerControlTarget)?
  /// 面板彻底消失后调（覆盖层据此把对它的引用清掉，下次点“更多”能再建）。
  var onDidDismiss: (() -> Void)?
  private let config: NativeMorePanelConfig
  private var rate: Double
  private var volume: Double
  private var muted: Bool
  private var pictureMode: String

  private let dimView = UIView()
  private let cardView = UIView()
  private let scrollView = UIScrollView()
  private let stackView = UIStackView()

  init(
    config: NativeMorePanelConfig, engine: (any NativePlayerControlTarget)?,
    rate: Double, volume: Double, muted: Bool
  ) {
    self.config = config
    self.engine = engine
    self.rate = rate
    self.volume = volume
    self.muted = muted
    self.pictureMode = config.pictureMode
    super.init(frame: .zero)
    setupViews()
  }

  required init?(coder: NSCoder) {
    return nil
  }

  // MARK: - 布局

  private func setupViews() {
    backgroundColor = .clear
    translatesAutoresizingMaskIntoConstraints = false

    dimView.backgroundColor = UIColor(white: 0, alpha: 0.5)
    dimView.translatesAutoresizingMaskIntoConstraints = false
    dimView.addGestureRecognizer(UITapGestureRecognizer(target: self, action: #selector(onDimTap)))
    addSubview(dimView)

    cardView.backgroundColor = UIColor(white: 0.13, alpha: 0.98)
    cardView.layer.cornerRadius = 20
    cardView.layer.maskedCorners = [.layerMinXMinYCorner, .layerMaxXMinYCorner]
    cardView.translatesAutoresizingMaskIntoConstraints = false
    addSubview(cardView)

    scrollView.translatesAutoresizingMaskIntoConstraints = false
    cardView.addSubview(scrollView)

    stackView.axis = .vertical
    stackView.spacing = 14
    stackView.translatesAutoresizingMaskIntoConstraints = false
    scrollView.addSubview(stackView)

    // 标题行。
    let header = UIView()
    header.translatesAutoresizingMaskIntoConstraints = false
    let titleLabel = UILabel()
    titleLabel.font = .systemFont(ofSize: 17, weight: .bold)
    titleLabel.textColor = .white
    titleLabel.text = "更多播放选项"
    titleLabel.translatesAutoresizingMaskIntoConstraints = false
    header.addSubview(titleLabel)
    let closeButton = UIButton(type: .system)
    closeButton.setImage(UIImage(systemName: "xmark"), for: .normal)
    closeButton.tintColor = .white
    closeButton.translatesAutoresizingMaskIntoConstraints = false
    closeButton.addTarget(self, action: #selector(onClose), for: .touchUpInside)
    closeButton.accessibilityLabel = "关闭面板"
    header.addSubview(closeButton)
    NSLayoutConstraint.activate([
      titleLabel.leadingAnchor.constraint(equalTo: header.leadingAnchor),
      titleLabel.centerYAnchor.constraint(equalTo: header.centerYAnchor),
      closeButton.trailingAnchor.constraint(equalTo: header.trailingAnchor),
      closeButton.centerYAnchor.constraint(equalTo: header.centerYAnchor),
      closeButton.widthAnchor.constraint(equalToConstant: 44),
      closeButton.heightAnchor.constraint(equalToConstant: 44),
    ])
    stackView.addArrangedSubview(header)

    // 播放速度（与 WebView 更多播放选项同一档位）。
    let rates = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0]
    let rateTitles = rates.map { $0 == 1 ? "1× · 正常" : "\($0)×" }
    stackView.addArrangedSubview(segmentRow(
      title: "播放速度",
      options: rateTitles,
      selected: rates.firstIndex(where: { abs($0 - rate) < 0.01 }) ?? 2,
      onChange: { [weak self] index in
        guard let self = self else { return }
        self.rate = rates[index]
        self.engine?.setRate(rates[index])
      }))

    // 音量（滑块改了就取消静音，与 WebView 的音量滑块一致）。
    stackView.addArrangedSubview(sliderRow(
      title: "音量",
      value: Float(muted ? 0 : volume),
      onChange: { [weak self] value in
        guard let self = self else { return }
        self.volume = Double(value)
        self.muted = false
        self.engine?.setVolume(Double(value), muted: false)
      }))

    // 播放内核：默认选前端 store 里那个（auto 时是“自动”，与实际打开的
    // 引擎不同）；WebView 是回落内嵌。切了就关面板，前端接住重开。
    let engines = ["webview", "avplayer", "mpv", "aether", "auto"]
    let engineTitles = ["WebView", "AVPlayer", "mpv", "Aether", "自动"]
    stackView.addArrangedSubview(segmentRow(
      title: "播放内核",
      options: engineTitles,
      selected: engines.firstIndex(of: config.playbackEngine) ?? 4,
      onChange: { [weak self] index in
        self?.dismiss()
        self?.engine?.requestAction("engine", engines[index])
      }))

    // 硬件加速：只写 store，下次原生播放生效（与 WebView 开关同义）。
    stackView.addArrangedSubview(switchRow(
      title: "硬件加速",
      note: "仅 mpv 生效；下次原生播放生效",
      isOn: config.hardwareAcceleration,
      onChange: { [weak self] isOn in
        self?.engine?.requestAction("hardwareAcceleration", isOn ? "true" : "false")
      }))

    // 画面设置：16:9 / 4:3 只有 mpv 能定死比例（video-aspect-override），
    // AVPlayer / AetherEngine 只有 videoGravity 三档，这里就不给。
    let pictureValues = config.supportsFixedAspect
      ? ["fit", "stretch", "fill", "16:9", "4:3"]
      : ["fit", "stretch", "fill"]
    let pictureTitles = config.supportsFixedAspect
      ? ["适应", "拉伸", "铺满", "16:9", "4:3"]
      : ["适应", "拉伸", "铺满"]
    stackView.addArrangedSubview(segmentRow(
      title: "画面设置",
      options: pictureTitles,
      selected: pictureValues.firstIndex(of: pictureMode) ?? 0,
      onChange: { [weak self] index in
        guard let self = self else { return }
        self.pictureMode = pictureValues[index]
        self.engine?.setPictureMode(pictureValues[index])
      }))

    // 动作按钮（与 WebView 更多播放选项里同一批；收藏不在这里，见文件头）。
    stackView.addArrangedSubview(actionButton(title: "SenPlayer 播放", systemName: "play.fill") { [weak self] in
      self?.dismiss()
      self?.engine?.requestAction("senplayer", nil)
    })
    stackView.addArrangedSubview(actionButton(title: "下载", systemName: "arrow.down.to.line") { [weak self] in
      self?.dismiss()
      self?.engine?.requestAction("download", nil)
    })
    if config.availablePanels.contains("episodes") {
      stackView.addArrangedSubview(actionButton(title: "选集", systemName: "list.bullet") { [weak self] in
        self?.dismiss()
        self?.engine?.requestAction("openPanel", "episodes")
      })
    }
    stackView.addArrangedSubview(actionButton(title: "影片信息", systemName: "info.circle") { [weak self] in
      self?.dismiss()
      self?.engine?.requestAction("openPanel", "info")
    })
    if config.availablePanels.contains("detail") {
      stackView.addArrangedSubview(actionButton(title: "作品详情", systemName: "doc.text") { [weak self] in
        self?.dismiss()
        self?.engine?.requestAction("openPanel", "detail")
      })
    }
    if config.availablePanels.contains("playback") {
      stackView.addArrangedSubview(actionButton(title: "画质与线路", systemName: "slider.horizontal.3") { [weak self] in
        self?.dismiss()
        self?.engine?.requestAction("openPanel", "playback")
      })
    }
    if config.availablePanels.contains("comments") {
      stackView.addArrangedSubview(actionButton(title: "评论", systemName: "text.bubble") { [weak self] in
        self?.dismiss()
        self?.engine?.requestAction("openPanel", "comments")
      })
    }
    stackView.addArrangedSubview(actionButton(title: "下载管理", systemName: "arrow.down.circle") { [weak self] in
      self?.dismiss()
      self?.engine?.requestAction("openPanel", "downloads")
    })
    stackView.addArrangedSubview(actionButton(title: "退出播放", systemName: "xmark") { [weak self] in
      // 不额外 dismiss：容器跟着引擎一起拆，面板随容器走。
      self?.engine?.userClose()
    })

    // 卡片高度由内容定（stackView 高 + 上下各 8 间距）；优先级低于
    // 下面 ≤78% 的 required 上限，内容超高时上限胜出、scrollView 滚动。
    // 之前只有 ≤78% 一个上限、没有定高约束，高度解出来是 0，菜单片看不见。
    let cardHeight = cardView.heightAnchor.constraint(equalTo: stackView.heightAnchor, constant: 16)
    cardHeight.priority = .defaultHigh
    NSLayoutConstraint.activate([
      dimView.topAnchor.constraint(equalTo: topAnchor),
      dimView.bottomAnchor.constraint(equalTo: bottomAnchor),
      dimView.leadingAnchor.constraint(equalTo: leadingAnchor),
      dimView.trailingAnchor.constraint(equalTo: trailingAnchor),

      cardView.leadingAnchor.constraint(equalTo: leadingAnchor),
      cardView.trailingAnchor.constraint(equalTo: trailingAnchor),
      cardView.bottomAnchor.constraint(equalTo: bottomAnchor),
      cardView.heightAnchor.constraint(lessThanOrEqualTo: heightAnchor, multiplier: 0.78),
      cardHeight,

      scrollView.topAnchor.constraint(equalTo: cardView.topAnchor, constant: 8),
      scrollView.bottomAnchor.constraint(equalTo: cardView.safeAreaLayoutGuide.bottomAnchor, constant: -8),
      scrollView.leadingAnchor.constraint(equalTo: cardView.leadingAnchor),
      scrollView.trailingAnchor.constraint(equalTo: cardView.trailingAnchor),

      stackView.topAnchor.constraint(equalTo: scrollView.topAnchor),
      stackView.bottomAnchor.constraint(equalTo: scrollView.bottomAnchor),
      stackView.leadingAnchor.constraint(equalTo: scrollView.leadingAnchor, constant: 16),
      stackView.trailingAnchor.constraint(equalTo: scrollView.trailingAnchor, constant: -16),
      stackView.widthAnchor.constraint(equalTo: scrollView.widthAnchor, constant: -32),
    ])
  }

  // MARK: - 行构造

  private func rowLabel(_ text: String) -> UILabel {
    let label = UILabel()
    label.font = .systemFont(ofSize: 15, weight: .semibold)
    label.textColor = .white
    label.text = text
    label.translatesAutoresizingMaskIntoConstraints = false
    return label
  }

  private func noteLabel(_ text: String) -> UILabel {
    let label = UILabel()
    label.font = .systemFont(ofSize: 12)
    label.textColor = UIColor(white: 1, alpha: 0.6)
    label.text = text
    label.numberOfLines = 0
    label.translatesAutoresizingMaskIntoConstraints = false
    return label
  }

  private func segmentRow(
    title: String, options: [String], selected: Int, onChange: @escaping (Int) -> Void
  ) -> UIView {
    let row = UIView()
    row.translatesAutoresizingMaskIntoConstraints = false
    let label = rowLabel(title)
    row.addSubview(label)
    let control = UISegmentedControl(items: options)
    control.selectedSegmentIndex = selected
    control.translatesAutoresizingMaskIntoConstraints = false
    // 分段控件在 Auto Layout 下不给可用固有高度，行会被压到接近 0、
    // 标题只剩顶边一条缝（156 真机）；给它定高 32（系统默认高）。
    control.heightAnchor.constraint(equalToConstant: 32).isActive = true
    control.setTitleTextAttributes([.foregroundColor: UIColor.white], for: .normal)
    control.setTitleTextAttributes([.foregroundColor: UIColor.black], for: .selected)
    control.selectedSegmentTintColor = .white
    control.addAction(UIAction { action in
      guard let control = action.sender as? UISegmentedControl else { return }
      onChange(control.selectedSegmentIndex)
    }, for: .valueChanged)
    row.addSubview(control)
    NSLayoutConstraint.activate([
      label.topAnchor.constraint(equalTo: row.topAnchor),
      label.leadingAnchor.constraint(equalTo: row.leadingAnchor),
      label.trailingAnchor.constraint(equalTo: row.trailingAnchor),
      control.topAnchor.constraint(equalTo: label.bottomAnchor, constant: 6),
      control.leadingAnchor.constraint(equalTo: row.leadingAnchor),
      control.trailingAnchor.constraint(equalTo: row.trailingAnchor),
      control.bottomAnchor.constraint(equalTo: row.bottomAnchor),
    ])
    return row
  }

  private func sliderRow(
    title: String, value: Float, onChange: @escaping (Float) -> Void
  ) -> UIView {
    let row = UIView()
    row.translatesAutoresizingMaskIntoConstraints = false
    let label = rowLabel(title)
    row.addSubview(label)
    let slider = UISlider()
    slider.minimumValue = 0
    slider.maximumValue = 1
    slider.value = value
    slider.minimumTrackTintColor = .white
    slider.maximumTrackTintColor = UIColor(white: 1, alpha: 0.35)
    slider.thumbTintColor = .white
    slider.translatesAutoresizingMaskIntoConstraints = false
    slider.addAction(UIAction { action in
      guard let slider = action.sender as? UISlider else { return }
      onChange(slider.value)
    }, for: .valueChanged)
    row.addSubview(slider)
    NSLayoutConstraint.activate([
      label.topAnchor.constraint(equalTo: row.topAnchor),
      label.leadingAnchor.constraint(equalTo: row.leadingAnchor),
      label.trailingAnchor.constraint(equalTo: row.trailingAnchor),
      slider.topAnchor.constraint(equalTo: label.bottomAnchor, constant: 6),
      slider.leadingAnchor.constraint(equalTo: row.leadingAnchor),
      slider.trailingAnchor.constraint(equalTo: row.trailingAnchor),
      slider.bottomAnchor.constraint(equalTo: row.bottomAnchor),
    ])
    return row
  }

  private func switchRow(
    title: String, note: String, isOn: Bool, onChange: @escaping (Bool) -> Void
  ) -> UIView {
    let row = UIView()
    row.translatesAutoresizingMaskIntoConstraints = false
    let label = rowLabel(title)
    row.addSubview(label)
    let noteView = noteLabel(note)
    row.addSubview(noteView)
    let toggle = UISwitch()
    toggle.isOn = isOn
    toggle.translatesAutoresizingMaskIntoConstraints = false
    toggle.addAction(UIAction { action in
      guard let toggle = action.sender as? UISwitch else { return }
      onChange(toggle.isOn)
    }, for: .valueChanged)
    row.addSubview(toggle)
    NSLayoutConstraint.activate([
      label.topAnchor.constraint(equalTo: row.topAnchor),
      label.leadingAnchor.constraint(equalTo: row.leadingAnchor),
      label.trailingAnchor.constraint(equalTo: toggle.leadingAnchor, constant: -8),
      noteView.topAnchor.constraint(equalTo: label.bottomAnchor, constant: 2),
      noteView.leadingAnchor.constraint(equalTo: row.leadingAnchor),
      noteView.trailingAnchor.constraint(equalTo: toggle.leadingAnchor, constant: -8),
      noteView.bottomAnchor.constraint(equalTo: row.bottomAnchor),
      toggle.topAnchor.constraint(equalTo: row.topAnchor),
      toggle.trailingAnchor.constraint(equalTo: row.trailingAnchor),
      toggle.bottomAnchor.constraint(lessThanOrEqualTo: row.bottomAnchor),
    ])
    return row
  }

  private func actionButton(
    title: String, systemName: String, handler: @escaping () -> Void
  ) -> UIButton {
    let button = UIButton(type: .system)
    var config = UIButton.Configuration.filled()
    config.title = title
    config.image = UIImage(systemName: systemName)
    config.imagePadding = 8
    config.contentInsets = NSDirectionalEdgeInsets(top: 10, leading: 14, bottom: 10, trailing: 14)
    config.baseBackgroundColor = UIColor(white: 1, alpha: 0.08)
    config.baseForegroundColor = .white
    config.cornerStyle = .medium
    button.configuration = config
    button.contentHorizontalAlignment = .left
    button.translatesAutoresizingMaskIntoConstraints = false
    button.addAction(UIAction { _ in handler() }, for: .touchUpInside)
    return button
  }

  // MARK: - 显隐

  /// 加进容器后调：淡入 + 卡片上滑。
  func show() {
    alpha = 0
    cardView.transform = CGAffineTransform(translationX: 0, y: 80)
    UIView.animate(withDuration: 0.25) {
      self.alpha = 1
      self.cardView.transform = .identity
    }
  }

  @objc private func onDimTap() {
    dismiss()
  }

  @objc private func onClose() {
    dismiss()
  }

  func dismiss() {
    UIView.animate(withDuration: 0.2, animations: {
      self.alpha = 0
    }, completion: { _ in
      self.removeFromSuperview()
      self.onDidDismiss?()
    })
  }
}
