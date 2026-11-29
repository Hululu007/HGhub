import { invoke } from "@tauri-apps/api/core";
import { probeMediaCapabilities } from "./mediaCapabilities";
import type { PlaybackInfo, PlaybackServer, PluginFailure, PluginMeta, Codec, MediaFormat } from "./protocol";

export interface InstalledPlugin {
  meta: PluginMeta; enabled: boolean; source?: string; status: "ready" | "unloaded" | "failed" | "incompatible" | "disabled";
  methods: string[]; error?: PluginFailure; endpoint: { id: string; label?: string; url: string } | null; revision: string;
  origin?: { kind: string; location: string; manifest?: string; manifestName?: string }; canRestore?: boolean;
}
export interface PreparedMedia {
  version: number;
  requestedAt?: number;
  sessionId: string; url: string; format: "hls" | "progressive"; providerId: string;
  playback: Omit<PlaybackInfo, "streams">;
  choices: { source: PlaybackChoices; resolver?: PlaybackChoices; resolverRoute?: ResolverRoute; external?: ExternalMedia };
}
export interface ExternalMedia { url: string; app?: string | null; mime?: string | null; expiresAt?: number | null }
export interface ResolverRoute {
  host: string; forced: boolean; selectedId?: string; resolvers: { id: string; name: string }[];
}
export interface PlaybackChoices {
  pluginId: string; name?: string; servers: PlaybackServer[]; serverId?: string | null; streamIndex: number;
  streams: { index: number; label?: string; height?: number; bitrate?: number; codec?: Codec; kind?: string; format?: MediaFormat; serverId?: string }[];
}
export type AuthFailure = { id: string; code: "AUTH_REQUIRED" | "AUTH_EXPIRED"; message: string; silent?: boolean };
const authListeners = new Set<(failure: AuthFailure) => void>();
const authSuccessListeners = new Set<(id: string) => void>();
let mediaReady: Promise<unknown> | undefined;
function ensureMediaCapabilities() {
  // All first-use requests share registration; retry a failed IPC on the next action.
  return mediaReady ??= invoke("hpp_manage", { action: "host.media.configure", params: probeMediaCapabilities() }).catch(error => {
    mediaReady = undefined;
    throw error;
  });
}
export function onPluginAuthFailure(listener: (failure: AuthFailure) => void) {
  authListeners.add(listener);
  return () => { authListeners.delete(listener); };
}
export function onPluginAuthSuccess(listener: (id: string) => void) {
  authSuccessListeners.add(listener);
  return () => { authSuccessListeners.delete(listener); };
}
export async function pluginCommand<T>(action: string, params: Record<string, unknown> = {}, options: { notifyAuth?: boolean } = {}): Promise<T> {
  try {
    await ensureMediaCapabilities();
    const result = await invoke<T>("hpp_manage", { action, params });
    if (["updates.startup", "updates.tick", "updates.install"].includes(action) && (result as { changed?: boolean })?.changed) window.dispatchEvent(new Event("hpp.changed"));
    if (["updates.check", "updates.policy.set", "updates.install", "updates.dismiss", "subscriptions.save", "subscriptions.remove"].includes(action)) window.dispatchEvent(new Event("hpp.updates.changed"));
    if (["import", "enable", "retry", "remove", "restore", "distribution.apply", "settings.set", "endpoint.set", "endpoint.list"].includes(action)) window.dispatchEvent(new Event("hpp.changed"));
    const isAuth = action === "form.submit" && (params.target as { kind?: string })?.kind === "auth" || action === "call" && params.method === "auth.submit";
    if (action === 'call' && params.method === 'auth.logout') window.dispatchEvent(new Event('hpp.changed'));
    if (isAuth && typeof params.id === "string" && (result as { status?: string })?.status === "ok") {
      for (const listener of authSuccessListeners) listener(params.id);
    }
    return result;
  }
  catch (error) {
    const failure = error as (Partial<PluginFailure> & { pluginId?: string }) | null;
    if (typeof params.id === "string" && (failure?.code === "AUTH_REQUIRED" || failure?.code === "AUTH_EXPIRED")) {
      for (const listener of authListeners) listener({ id: failure.pluginId || params.id, code: failure.code, message: pluginError(error), silent: options.notifyAuth === false });
    }
    throw error;
  }
}
export function openPluginLink(url: string) { return invoke<void>("open_url", { url }); }
export function pluginError(error: unknown): string {
  if (error && typeof error === "object" && "message" in error) return String(error.message);
  return typeof error === "string" ? error : "插件操作失败";
}
/** 下载中的会话（`download.ts` 的 `downloadMedia` 登记）：退出播放后
 *  下载继续跑，会话不能跟着释放——下载读的就是这个会话的回环地址，
 *  释放了下载就没源了。释放请求先记下来，等下载结束（完成或失败）
 *  再放。同一时间只有一个下载在跑（Rust 侧 DownloadGuard），但按
 *  sessionId 记，免得将来放开并发时串了。协议 09 §6 同一条原则：
 *  取消一个等待者不应中断别的会话仍在用的传输。 */
const activeDownloads = new Map<string, { downloadId: string; name: string }>();
const pendingRelease = new Set<string>();
export function markDownloadActive(sessionId: string, downloadId: string, name: string) {
  activeDownloads.set(sessionId, { downloadId, name });
  window.dispatchEvent(new Event("hpp.download.active"));
}
export function clearDownloadActive(sessionId: string) {
  activeDownloads.delete(sessionId);
  window.dispatchEvent(new Event("hpp.download.active"));
  if (pendingRelease.delete(sessionId)) doReleaseMedia(sessionId);
}
export function getActiveDownload(): { sessionId: string; downloadId: string; name: string } | null {
  for (const [sessionId, v] of activeDownloads) return { sessionId, ...v };
  return null;
}
function doReleaseMedia(sessionId: string) { void pluginCommand("media.release", { sessionId }).then(() => window.dispatchEvent(new Event("hpp.playback.idle"))).catch(() => {}); }
export function releaseMedia(sessionId: string) {
  if (activeDownloads.has(sessionId)) { pendingRelease.add(sessionId); return; }
  doReleaseMedia(sessionId);
}
