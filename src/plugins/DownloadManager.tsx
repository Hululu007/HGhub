import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { cancelDownload, deleteActiveDownload, deleteDownload, downloadPercent, exportDownloadToPhotos, listDownloads, pauseDownload, playDownloadedFile, resumeDownload, serveDownloadForSenPlayer, shareDownloadedFile, type DownloadedFile, type DownloadProgress } from "../download";
import { getActiveDownload } from "./client";
import { openInSenPlayer } from "../senplayer";
import { platform } from "../environment";
import { ICheck, IChevR, IChevronDown, IDownload, IPauseF, IPlayF, IRefresh, ISendF, IShare, ITrash, ITrendUp } from "../icons";
import { Notice } from "./BrowsePages";

/** 设置与更多播放选项里的下载管理：列出文稿/Downloads 里的已完成下载。
 * 多集资源按文件夹归类：同一资源的各集都在以资源名命名的文件夹里，
 * 文件夹可折叠；单个资源文件不建文件夹，直接散放在列表里。
 * 点按文件名直接在本机播（AVPlayer 全屏；HLS 拼合的 .ts 本机播不了，
 * 点按会提示改用导出）；每行有导出（存到相册，或走系统分享面存到
 * “文件”）、分享（直接弹系统分享面）、SenPlayer（仅 iOS，弹系统
 * “用…打开”菜单，点 SenPlayer 就把文件交给它播）与删除（点两下确认）。
 * 进行中下载单独成行：进度条 + 百分比，可暂停/开始/删除；每行可
 * 勾选，全选/反选后批量删除（进行中与已完成都能选）。 */
/** Tauri invoke 失败时抛的是字符串本身，不是 Error 实例——直接读
 * e.message 会读不到，只剩兜底的“播放失败”；先把字符串原样报出来，
 * 下次真机报错才能看到到底是哪一步失败。 */
function errText(e: unknown, fallback: string): string {
  if (typeof e === "string" && e) return e;
  if (e instanceof Error && e.message) return e.message;
  return fallback;
}

export default function DownloadManager() {
  const [files, setFiles] = useState<DownloadedFile[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [info, setInfo] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [confirmPath, setConfirmPath] = useState<string | null>(null);
  const [exportPath, setExportPath] = useState<string | null>(null);
  // 默认全部展开；点文件夹标题可折叠，记下折叠了哪些。
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  // 批量选择：已完成文件按 path 选；进行中下载按 "active:"+downloadId 选。
  const [selected, setSelected] = useState<Set<string>>(new Set());
  // 进行中下载是否已暂停（本地记，前端发 pause/resume 命令后切换；
  // 下载结束/换了一个下载时复位）。
  const [activePaused, setActivePaused] = useState(false);

  const refresh = useCallback(async () => {
    setLoading(true); setError(""); setInfo(""); setConfirmPath(null); setExportPath(null);
    try { setFiles(await listDownloads()); }
    catch (e) { setError(e instanceof Error ? e.message : "无法读取下载列表"); }
    finally { setLoading(false); }
  }, []);
  useEffect(() => { void refresh(); }, [refresh]);

  // 退出播放后继续下的进行中下载：名字从 `download.ts` 的登记里读，
  // 进度跟 `download-progress` 事件（按进行中下载的 downloadId 过滤）；
  // `hpp.download.active` 事件通知登记变化，下载结束时刷一遍列表，
  // 新文件就出现了，不用手动点刷新。
  const [active, setActive] = useState(() => getActiveDownload());
  const [activeProgress, setActiveProgress] = useState<DownloadProgress | null>(null);
  const prevActiveIdRef = useRef<string | null>(active?.downloadId ?? null);
  useEffect(() => {
    const sync = () => {
      const next = getActiveDownload();
      const was = prevActiveIdRef.current;
      prevActiveIdRef.current = next?.downloadId ?? null;
      setActive(next);
      // 换了一个下载或下载结束时，暂停态复位（不把上一轮的暂停带过来）。
      if (next?.downloadId !== was) setActivePaused(false);
      if (!next) { setActiveProgress(null); if (was) void refresh(); }
    };
    window.addEventListener("hpp.download.active", sync);
    let unlisten: (() => void) | undefined;
    void listen<DownloadProgress>("download-progress", (e) => {
      const cur = getActiveDownload();
      if (cur && e.payload.id === cur.downloadId) setActiveProgress(e.payload);
    }).then((u) => { unlisten = u; });
    return () => { window.removeEventListener("hpp.download.active", sync); unlisten?.(); };
  }, [refresh]);

  const play = async (f: DownloadedFile) => {
    setError(""); setInfo("");
    try { await playDownloadedFile(f); }
    catch (e) { setError(errText(e, "播放失败")); }
  };
  const exportToPhotos = async (f: DownloadedFile) => {
    setBusy(f.path); setError(""); setInfo("");
    try { await exportDownloadToPhotos(f.path); setExportPath(null); setInfo("已保存到相册"); }
    catch (e) { setError(errText(e, "保存到相册失败")); }
    finally { setBusy(null); }
  };
  const exportToFiles = async (f: DownloadedFile) => {
    setBusy(f.path); setError(""); setInfo("");
    try { await shareDownloadedFile(f.path); setExportPath(null); }
    catch (e) { setError(errText(e, "分享失败")); }
    finally { setBusy(null); }
  };
  // 分享：与导出里的“保存到文件”是同一个系统分享面，这里不经选择器、
  // 点图标就直接弹出来（发微信、存到“文件”、用 SenPlayer 打开都从这走）。
  const share = async (f: DownloadedFile) => {
    setBusy(f.path); setError(""); setInfo("");
    try { await shareDownloadedFile(f.path); }
    catch (e) { setError(errText(e, "分享失败")); }
    finally { setBusy(null); }
  };
  // SenPlayer：直接跳过去播。文件先挂到回环服务上（serve_download），
  // 再按在线播放同一条 Scheme 跳 SenPlayer，不弹“用…打开”菜单。
  // 回环取流快，短剧一集几 MB，SenPlayer 几秒内就能取完；文件特别大、
  // 取到一半进程被挂起时仍会断，那时用分享按钮的系统分享面兜底。
  const openSenPlayer = async (f: DownloadedFile) => {
    setBusy(f.path); setError(""); setInfo("");
    try { await openInSenPlayer(await serveDownloadForSenPlayer(f.path), f.name); }
    catch (e) { setError(errText(e, "SenPlayer 打开失败")); }
    finally { setBusy(null); }
  };
  const remove = async (f: DownloadedFile) => {
    if (confirmPath !== f.path) { setConfirmPath(f.path); return; }
    setConfirmPath(null); setBusy(f.path); setError(""); setInfo("");
    try { await deleteDownload(f.path); await refresh(); }
    catch (e) { setError(errText(e, "删除失败")); }
    finally { setBusy(null); }
  };

  // 进行中下载的暂停 / 开始 / 删除（单个文件操作）。
  const pauseActive = async () => {
    setError("");
    try { await pauseDownload(); setActivePaused(true); }
    catch (e) { setError(errText(e, "暂停失败")); }
  };
  const resumeActive = async () => {
    setError("");
    try { await resumeDownload(); setActivePaused(false); }
    catch (e) { setError(errText(e, "继续下载失败")); }
  };
  const deleteActive = async () => {
    setError("");
    try { await deleteActiveDownload(); setActivePaused(false); }
    catch (e) { setError(errText(e, "删除失败")); }
  };

  // 批量选择：全选（进行中 + 全部已完成）、反选、单选；删除所选
  // （进行中走 deleteActiveDownload，已完成逐个 deleteDownload）。
  const allKeys = useMemo(() => {
    const keys = files.map(f => f.path);
    if (active) keys.push(`active:${active.downloadId}`);
    return keys;
  }, [files, active]);
  const toggleSelect = (key: string) => setSelected(prev => {
    const next = new Set(prev);
    if (next.has(key)) next.delete(key); else next.add(key);
    return next;
  });
  const selectAll = () => setSelected(new Set(allKeys));
  const invertSelect = () => setSelected(prev => {
    const next = new Set<string>();
    for (const k of allKeys) if (!prev.has(k)) next.add(k);
    return next;
  });
  const deleteSelected = async () => {
    if (!selected.size) return;
    setError(""); setInfo("");
    const keys = [...selected];
    let failed = 0;
    for (const k of keys) {
      try {
        if (k.startsWith("active:")) await deleteActiveDownload();
        else await deleteDownload(k);
      } catch { failed += 1; }
    }
    setSelected(new Set());
    if (failed) setError(`有 ${failed} 个删除失败`);
    await refresh();
  };

  // 文件夹分组：按 folder 归类，按文件夹里最新文件的修改时间倒序；
  // 没 folder 的是单个资源文件，直接散放。
  const folders = useMemo(() => {
    const map = new Map<string, DownloadedFile[]>();
    for (const f of files) if (f.folder) {
      const list = map.get(f.folder) ?? [];
      list.push(f);
      map.set(f.folder, list);
    }
    return [...map.entries()].map(([name, items]) => ({
      name,
      items,
      total: items.reduce((n, f) => n + f.bytes, 0),
      latest: Math.max(...items.map(f => f.modified ?? 0)),
    })).sort((a, b) => b.latest - a.latest);
  }, [files]);
  const singles = files.filter(f => !f.folder);
  const total = files.reduce((n, f) => n + f.bytes, 0);
  const rowProps = { busy, confirmPath, exportPath, selected, onPlay: play, onExportPhotos: exportToPhotos, onExportFiles: exportToFiles, onShare: share, onSenPlayer: openSenPlayer, onRemove: remove, onToggleExport: (p: string) => setExportPath(exportPath === p ? null : p), onToggleSelect: toggleSelect };
  const activePct = activeProgress ? downloadPercent(activeProgress) : null;

  return <div className="px-3.5 py-3">
    <div className="flex items-center justify-between gap-2">
      <div className="text-[12.5px] text-on">{files.length ? `${files.length} 个 · ${formatSize(total)}` : "暂无下载"}</div>
      <button className="pressable disabled:opacity-50 text-[12px] text-primary flex items-center gap-1" disabled={loading} onClick={() => void refresh()}><IRefresh size={14}/>{loading ? "读取中…" : "刷新"}</button>
    </div>
    {allKeys.length > 0 && <div className="mt-2 flex items-center gap-2 text-[12px]">
      <button className="pressable text-primary" onClick={selectAll}>全选</button>
      <button className="pressable text-primary" onClick={invertSelect}>反选</button>
      <span className="text-mut">{selected.size ? `已选 ${selected.size} 个` : ""}</span>
      {selected.size > 0 && <button className="pressable text-primary ml-auto flex items-center gap-1" onClick={() => void deleteSelected()}><ITrash size={13}/>删除所选</button>}
    </div>}
    {active && <div className="mt-2 py-2.5">
      <div className="flex items-center gap-3">
        <button className="pressable shrink-0 w-6 h-6 rounded-full border border-s3 flex items-center justify-center text-primary" aria-label={selected.has(`active:${active.downloadId}`) ? "取消选择" : "选择该下载"} onClick={() => toggleSelect(`active:${active.downloadId}`)}>{selected.has(`active:${active.downloadId}`) ? <ICheck size={13}/> : null}</button>
        <span className="shrink-0 w-8 h-8 rounded-full bg-s3 flex items-center justify-center text-primary"><IDownload size={15}/></span>
        <div className="flex-1 min-w-0">
          <div className="text-[12.5px] text-on truncate">{active.name}</div>
          <div className="mt-1.5 h-1.5 rounded-full bg-white/20 overflow-hidden">
            <div className="h-full rounded-full bg-primary" style={{ width: activePct != null ? `${activePct}%` : "100%", opacity: activePct != null ? 1 : 0.35 }} />
          </div>
          <div className="mt-1 text-[10.5px] text-mut">{activePaused ? "已暂停" : "下载中"}{activePct != null ? ` ${activePct}%` : ""}{activeProgress ? ` · ${formatSize(activeProgress.downloaded)}` : ""}</div>
        </div>
        {activePaused
          ? <button className="pressable shrink-0 w-8 h-8 rounded-full flex items-center justify-center text-primary" aria-label="继续下载" onClick={() => void resumeActive()}><IPlayF size={15}/></button>
          : <button className="pressable shrink-0 w-8 h-8 rounded-full flex items-center justify-center text-primary" aria-label="暂停下载" onClick={() => void pauseActive()}><IPauseF size={15}/></button>}
        <button className="pressable shrink-0 w-8 h-8 rounded-full flex items-center justify-center text-mut" aria-label="删除该下载" onClick={() => void deleteActive()}><ITrash size={15}/></button>
      </div>
    </div>}
    {error && <div className="mt-2"><Notice error={error}/></div>}
    {info && <p className="mt-2 text-[12px] text-primary">{info}</p>}
    {folders.length > 0 && <div className="mt-2 divide-y divide-s3">
      {folders.map(folder => {
        const open = !collapsed.has(folder.name);
        return <div key={folder.name} className="py-2.5">
          <button className="w-full flex items-center gap-2 text-left pressable" aria-expanded={open} aria-label={`${open ? "折叠" : "展开"}文件夹 ${folder.name}`} onClick={() => setCollapsed(prev => {
            const next = new Set(prev);
            if (open) next.add(folder.name); else next.delete(folder.name);
            return next;
          })}>
            {open ? <IChevronDown size={15} className="text-mut shrink-0" /> : <IChevR size={15} className="text-mut shrink-0" />}
            <span className="flex-1 min-w-0 text-[13px] font-semibold text-on truncate">{folder.name}</span>
            <span className="text-[11px] text-mut shrink-0">{folder.items.length} 集 · {formatSize(folder.total)}</span>
          </button>
          {open && <ul className="mt-1 ml-5 divide-y divide-s3">
            {folder.items.map(f => <FileRow key={f.path} f={f} {...rowProps} />)}
          </ul>}
        </div>;
      })}
    </div>}
    {singles.length > 0 && <ul className="mt-2 divide-y divide-s3">
      {singles.map(f => <FileRow key={f.path} f={f} {...rowProps} />)}
    </ul>}
    {!files.length && !loading && <p className="text-[11px] text-mut mt-2">在播放页点“下载”保存的视频会列在这里：多集资源按资源名收进一个文件夹，单个资源直接列出；点按文件名可直接播放，导出可存到相册或文件，分享按钮直接弹系统分享面。</p>}
  </div>;
}

type RowProps = {
  f: DownloadedFile;
  busy: string | null;
  confirmPath: string | null;
  exportPath: string | null;
  selected: Set<string>;
  onPlay: (f: DownloadedFile) => void;
  onExportPhotos: (f: DownloadedFile) => void;
  onExportFiles: (f: DownloadedFile) => void;
  onShare: (f: DownloadedFile) => void;
  onSenPlayer: (f: DownloadedFile) => void;
  onRemove: (f: DownloadedFile) => void;
  onToggleExport: (path: string) => void;
  onToggleSelect: (key: string) => void;
};

function FileRow({ f, busy, confirmPath, exportPath, selected, onPlay, onExportPhotos, onExportFiles, onShare, onSenPlayer, onRemove, onToggleExport, onToggleSelect }: RowProps) {
  return <li className="py-2.5">
    <div className="flex items-center gap-3">
      <button className="pressable shrink-0 w-6 h-6 rounded-full border border-s3 flex items-center justify-center text-primary" aria-label={selected.has(f.path) ? `取消选择 ${f.name}` : `选择 ${f.name}`} onClick={() => onToggleSelect(f.path)}>{selected.has(f.path) ? <ICheck size={13}/> : null}</button>
      <button className="shrink-0 w-8 h-8 rounded-full bg-s3 flex items-center justify-center text-primary pressable" aria-label={`播放 ${f.name}`} onClick={() => onPlay(f)}><IPlayF size={14}/></button>
      <button className="flex-1 min-w-0 text-left pressable" aria-label={`播放 ${f.name}`} onClick={() => onPlay(f)}>
        <div className="text-[12.5px] text-on truncate">{f.name}</div>
        <div className="text-[10.5px] text-mut">{formatSize(f.bytes)}{f.modified ? ` · ${formatDate(f.modified)}` : ""} · 点按播放</div>
      </button>
      <button className="pressable disabled:opacity-50 shrink-0 w-8 h-8 rounded-full flex items-center justify-center text-primary" aria-label={`导出 ${f.name}`} aria-expanded={exportPath === f.path} disabled={busy === f.path} onClick={() => onToggleExport(f.path)}><ISendF size={15}/></button>
      <button className="pressable disabled:opacity-50 shrink-0 w-8 h-8 rounded-full flex items-center justify-center text-primary" aria-label={`分享 ${f.name}`} disabled={busy === f.path} onClick={() => onShare(f)}><IShare size={15}/></button>
      {platform === "ios" && <button className="pressable disabled:opacity-50 shrink-0 w-8 h-8 rounded-full flex items-center justify-center text-primary" aria-label={`SenPlayer 播放 ${f.name}`} disabled={busy === f.path} onClick={() => onSenPlayer(f)}><ITrendUp size={15}/></button>}
      <button className="pressable disabled:opacity-50 shrink-0 w-8 h-8 rounded-full flex items-center justify-center text-mut" aria-label={`删除 ${f.name}`} disabled={busy === f.path} onClick={() => onRemove(f)}>{confirmPath === f.path ? <span className="text-[11px] text-primary">确认</span> : <ITrash size={15}/>}</button>
    </div>
    {exportPath === f.path && <div className="mt-2 ml-11 flex gap-2">
      <button className="pressable disabled:opacity-50 px-4 py-1.5 rounded-full text-[12.5px] font-semibold" disabled={busy === f.path} onClick={() => onExportPhotos(f)}>保存到相册</button>
      <button className="pressable disabled:opacity-50 px-4 py-1.5 rounded-full text-[12.5px] font-semibold" disabled={busy === f.path} onClick={() => onExportFiles(f)}>保存到文件</button>
    </div>}
  </li>;
}

function formatSize(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  if (bytes >= 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  return `${bytes} B`;
}

function formatDate(modified: number): string {
  const d = new Date(modified * 1000);
  return `${d.getMonth() + 1}/${d.getDate()} ${d.getHours().toString().padStart(2, "0")}:${d.getMinutes().toString().padStart(2, "0")}`;
}
