import { invoke, addPluginListener, type PluginListener } from "@tauri-apps/api/core";
import { platform } from "../environment";

// iOS 原生播放器前端封装：React -> Rust native_player_* 命令 ->
// Swift NativePlayerPlugin -> 各原生引擎。WebView / <video> 仍是
// 一条路，v0.0.148 起默认是 auto（原生优先），只在用户选了 WebView
// 时才走内嵌（见 playbackEngine.ts 与 Feed.tsx）。
//
// 注意 invoke 参数名：Tauri `#[tauri::command]` 默认按 camelCase 传参
// （tauri-macros 默认 rename_all="camelCase"），Rust 形参 session_id
// 对应 JS 键 sessionId，这里传的就是 sessionId。不要改成 snake_case，
// v0.0.33 的 downloadId 就是这么错过的。
// 注意回包字段名：Swift 回包的键是驼峰 videoWidth（见
// NativePlayerPlugin.swift 的 NativePlayerState，无 CodingKeys），
// Rust 侧 NativePlayerState 用 rename_all="camelCase" 对齐，前端
// NativePlayerState 接口声明的也是 videoWidth。

export type NativeEngine = "avplayer" | "mpv" | "aether";

export interface NativePlayerOpenOptions {
  engine: NativeEngine;
  url: string;
  sessionId: string;
  position?: number;
  rate?: number;
  volume?: number;
  muted?: boolean;
  title?: string;
  /** mpv 硬件加速（v0.0.146）：true = videotoolbox-copy，false = 软解；其它引擎忽略。 */
  hardwareAcceleration?: boolean;
  /** 画面设置（WebView 更多播放选项里当前值）：原生打开时直接按它铺画面，
   * 面板里改了也按它走；mpv 另支持 16:9 / 4:3 定死比例，AVPlayer /
   * AetherEngine 只有适应 / 拉伸 / 铺满（videoGravity，没有定死比例的口子）。 */
  pictureMode?: string;
  /** 前端 store 里选中的播放内核（auto 时为 "auto"，与实际打开的 engine
   * 不同）：原生更多面板里“播放内核”一段默认选它。 */
  playbackEngine?: string;
  /** 前端有的面板键（episodes/playback/comments/detail 等）：原生更多
   * 面板只给有的那几个快捷入口。 */
  panels?: string[];
}

export interface NativePlayerState {
  engine: string | null;
  playing: boolean;
  position: number;
  duration: number;
  rate: number;
  volume: number;
  muted: boolean;
  /** 当前视频原始分辨率（像素）；0 表示未知。 */
  videoWidth: number;
  videoHeight: number;
  /** mpv 诊断（v0.0.137 起）：最近 30 行 mpv 日志 + 总行数 + 事件循环是否跑起来过；其它引擎为默认。 */
  mpvLogCount: number;
  mpvLogLines: string[];
  mpvEventLoopAlive: boolean;
  /** mpv 诊断（v0.0.139 起）：138 真机日志行数恒为 0，改直接读状态量。idle-active / vo-configured / paused-for-cache + 事件循环累计排空数 + 打开时的返回码与 URL 归属（只记 scheme/host）；其它引擎为默认。 */
  mpvIdleActive: boolean;
  mpvVoConfigured: boolean;
  mpvPausedForCache: boolean;
  mpvEventsDrained: number;
  mpvOpenDiag: string;
  /** mpv 诊断（v0.0.171 起）：渲染帧计数 + 容器是否还在窗口里；其它引擎为默认。 */
  mpvFramesPresented: number;
  mpvRenderNoFrame: number;
  mpvRenderNotReady: number;
  mpvLastRender: number;
  mpvOnScreen: boolean;
  /** 容器可见性诊断（v0.0.172 起）：区分 present 被丢掉 / 容器进了窗口但没显示 / 视图本身画黑；mpv 与 AVPlayer 都填，其它引擎为默认。snapshotBrightness 是 drawHierarchy 快照的平均亮度（0 黑 ~ 1 白，-1 = 还没取到）。 */
  containerHidden: boolean;
  containerAlpha: number;
  containerBounds: string;
  windowBounds: string;
  snapshotBrightness: number;
  /** 窗口诊断（v0.0.173 起）：容器所在窗口是不是 key window、有没有被藏；mpv 与 AVPlayer 都填，其它引擎为默认。presentWindowDiag 是 present 那一刻插件记的窗口状态（只在 open 回包里有）。 */
  windowIsKey: boolean;
  windowHidden: boolean;
  presentWindowDiag: string;
}

export interface NativePlayerTimeEvent {
  engine: string;
  sessionId: string;
  position: number;
  duration: number;
  /** 当前视频原始分辨率（像素）；0 表示未知。 */
  videoWidth: number;
  videoHeight: number;
}

export interface NativePlayerEndEvent {
  engine: string;
  sessionId: string;
  position: number;
}

export interface NativePlayerErrorEvent {
  engine: string;
  sessionId: string;
  message: string;
}

export interface NativePlayerClosedEvent {
  engine: string;
  sessionId: string;
  position: number;
}

export interface NativePlayerLogEvent {
  engine: string;
  sessionId: string;
  message: string;
}

/** 原生更多面板里需要前端办的事（原生侧没有这些数据/界面）：Swift 侧
 * 发 "native-player-action" 事件，前端在 Feed 里接住办。action 取值：
 * "engine"（value = webview/avplayer/mpv/aether/auto，切内核；webview
 * 是回落内嵌）、"hardwareAcceleration"（value = "true"/"false"，写 store，
 * 下次原生播放生效）、"senplayer"（跳 SenPlayer）、"download"（下载当前
 * 视频）、"openPanel"（value = episodes/info/detail/playback/comments/
 * downloads，静默关掉原生、打开前端对应面板）。面板里的“退出播放”不走
 * 这里：直接调 engine.userClose()，与点 ×/Done 同路，发 .closed、
 * 前端退出该集。 */
export interface NativePlayerActionEvent {
  engine: string;
  sessionId: string;
  action: string;
  value?: string;
}

/** 只有 iOS 才有原生播放器桥；其它平台 invoke 会直接报“不支持”。 */
export function isNativePlayerAvailable(): boolean {
  return platform === "ios";
}

/** 本地已下载文件正在走原生播放（AVPlayer）：Feed 里注册的
 * native-player-closed / native-player-error 回落逻辑（回到当前
 * 在播的在线流）这时不适用——关掉就是回到下载管理，不回流。
 * DownloadManager 点播前置位，Feed 的关闭/报错回调里读到就清位
 * 并跳过回落。模块级标记即可，两边共用同一个原生播放器。 */
let localPlayback = false;
export function markLocalNativePlayback(): void {
  localPlayback = true;
}
export function isLocalNativePlayback(): boolean {
  return localPlayback;
}
export function clearLocalNativePlayback(): void {
  localPlayback = false;
}

export function openNativePlayer(options: NativePlayerOpenOptions): Promise<NativePlayerState> {
  return invoke<NativePlayerState>("native_player_open", {
    engine: options.engine,
    url: options.url,
    sessionId: options.sessionId,
    position: options.position ?? 0,
    rate: options.rate ?? 1,
    volume: options.volume ?? 1,
    muted: options.muted ?? false,
    title: options.title,
    hardwareAcceleration: options.hardwareAcceleration ?? true,
    pictureMode: options.pictureMode ?? "fit",
    playbackEngine: options.playbackEngine ?? "auto",
    panels: options.panels ?? [],
  });
}

export function closeNativePlayer(): Promise<void> {
  return invoke<void>("native_player_close", {});
}

export function playNativePlayer(): Promise<NativePlayerState> {
  return invoke<NativePlayerState>("native_player_play", {});
}

export function pauseNativePlayer(): Promise<NativePlayerState> {
  return invoke<NativePlayerState>("native_player_pause", {});
}

export function seekNativePlayer(position: number): Promise<NativePlayerState> {
  return invoke<NativePlayerState>("native_player_seek", { position });
}

export function setNativePlayerRate(rate: number): Promise<NativePlayerState> {
  return invoke<NativePlayerState>("native_player_set_rate", { rate });
}

export function setNativePlayerVolume(volume: number, muted: boolean): Promise<NativePlayerState> {
  return invoke<NativePlayerState>("native_player_set_volume", { volume, muted });
}

export function nativePlayerState(): Promise<NativePlayerState> {
  return invoke<NativePlayerState>("native_player_state", {});
}

export function onNativePlayerTime(cb: (event: NativePlayerTimeEvent) => void): Promise<PluginListener> {
  return addPluginListener<NativePlayerTimeEvent>("native-player", "native-player-time", cb);
}

export function onNativePlayerEnded(cb: (event: NativePlayerEndEvent) => void): Promise<PluginListener> {
  return addPluginListener<NativePlayerEndEvent>("native-player", "native-player-ended", cb);
}

export function onNativePlayerError(cb: (event: NativePlayerErrorEvent) => void): Promise<PluginListener> {
  return addPluginListener<NativePlayerErrorEvent>("native-player", "native-player-error", cb);
}

export function onNativePlayerClosed(cb: (event: NativePlayerClosedEvent) => void): Promise<PluginListener> {
  return addPluginListener<NativePlayerClosedEvent>("native-player", "native-player-closed", cb);
}

export function onNativePlayerLog(cb: (event: NativePlayerLogEvent) => void): Promise<PluginListener> {
  return addPluginListener<NativePlayerLogEvent>("native-player", "native-player-log", cb);
}

export function onNativePlayerAction(cb: (event: NativePlayerActionEvent) => void): Promise<PluginListener> {
  return addPluginListener<NativePlayerActionEvent>("native-player", "native-player-action", cb);
}
