import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { IInfo } from "../icons";
import { pluginError } from "./client";

// 运行日志查看器（v0.0.89 诊断版）：只读显示 App 自己的 debug.log
// 最后 200 行（总量封顶约 50KB），复现闪退后重开 App、点刷新，
// 把最后几行发回来定位崩点。不删文件。搜索过滤 + 复制当前显示
// 的内容（用户 2026-11-29 指出：没搜索没复制，只能靠录像逐帧读）。
export default function DebugLogSettings() {
  const [log, setLog] = useState(""), [busy, setBusy] = useState(false), [error, setError] = useState("");
  const [query, setQuery] = useState(""), [copied, setCopied] = useState("");
  const refresh = async () => {
    setBusy(true); setError(""); setCopied("");
    try { setLog(await invoke<string>("read_debug_log", { lines: 200 })); }
    catch (e) { setError(pluginError(e)); }
    finally { setBusy(false); }
  };
  const lines = log ? log.split("\n") : [];
  const shown = query ? lines.filter((l) => l.toLowerCase().includes(query.toLowerCase())) : lines;
  // 复制当前显示的内容：WKWebView 里 navigator.clipboard 需用户手势
  // （点按即满足），不可用时走 textarea + execCommand 兜底；失败给提示，不静默。
  const copyShown = async () => {
    if (!shown.length) return;
    const text = shown.join("\n");
    const done = () => { setCopied("已复制"); window.setTimeout(() => setCopied(""), 2000); };
    try { await navigator.clipboard.writeText(text); done(); return; } catch { /* 走兜底 */ }
    try {
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.style.position = "fixed"; ta.style.opacity = "0";
      document.body.appendChild(ta);
      ta.select();
      document.execCommand("copy");
      document.body.removeChild(ta);
      done();
    } catch { setCopied("复制失败"); }
  };
  return <>
    <div className="flex items-center gap-3 px-3.5 py-3"><span className="shrink-0 w-8 h-8 rounded-full bg-s3 flex items-center justify-center text-primary"><IInfo size={16}/></span><div className="flex-1 min-w-0"><div className="text-[12.5px] text-on">运行日志</div><div className="text-[10.5px] text-mut">App 自己的调试日志（只读）。复现问题后重开 App，点刷新看最后几行。</div></div><div className="shrink-0 flex"><button className="text-primary text-[12.5px]" disabled={busy} onClick={()=>void refresh()}>{busy?"读取中…":"刷新"}</button></div></div>
    {log&&<div className="flex items-center gap-2 px-3.5 pb-2"><input className="flex-1 min-w-0 rounded-lg bg-s3 px-3 py-2 text-[12.5px] text-on outline-none placeholder:text-mut" type="search" value={query} placeholder="搜索日志，如 pan 解析 / [scroll]" aria-label="搜索运行日志" onChange={(e) => { setQuery(e.target.value); setCopied(""); }} /><button className="shrink-0 text-primary text-[12.5px]" disabled={!shown.length} onClick={()=>void copyShown()}>复制</button>{copied&&<span className="shrink-0 text-[12px] text-mut">{copied}</span>}</div>}
    {query&&log&&<p className="px-3.5 pb-2 text-[11px] text-mut">共 {lines.length} 行，命中 {shown.length} 行</p>}
    {error&&<p role="alert" className="hpp-danger px-3.5 py-3 text-[12.5px]">{error}</p>}
    {log?<pre className="hg-diagnose-report">{shown.join("\n") || "没有命中的行。"}</pre>:!error&&<p className="px-3.5 py-3 text-[12.5px] text-mut">暂无日志。点右上角刷新读取。</p>}
  </>;
}
