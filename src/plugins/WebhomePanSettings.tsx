import { useEffect, useRef, useState } from "react";
import { IClose, ILink } from "../icons";
import { openPluginLink, pluginCommand, pluginError } from "./client";

// WebHome 网盘配置（夸克先行；只做网盘登录这一块）：状态徽标、手动粘
// 贴 Cookie、扫码登录。Cookie 值只进 IPC、不显示、不记日志、不存本地。
interface PanStatus { provider: "quark"; configured: boolean; login: boolean; state: string; label: string }
interface LoginStart { taskId: string; qrUrl: string; qrImage: string }
interface LoginPoll { status: "waiting" | "success" | "expired" | "error"; terminal: boolean; msg: string }

const POLL_MS = 1500;

export default function WebhomePanSettings() {
  const [status, setStatus] = useState<PanStatus | null>(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [cookie, setCookie] = useState("");
  const [saving, setSaving] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [qrOpen, setQrOpen] = useState(false);

  useEffect(() => {
    let live = true;
    void pluginCommand<PanStatus>("webhome.pan.status").then(s => { if (live) setStatus(s); }).catch(e => { if (live) setError(pluginError(e)); });
    return () => { live = false; };
  }, []);
  const loadStatus = async () => {
    try { setStatus(await pluginCommand<PanStatus>("webhome.pan.status")); }
    catch (e) { setError(pluginError(e)); }
  };
  const saveCookie = async () => {
    const value = cookie.trim();
    if (!value) { setError("请先粘贴夸克 Cookie"); return; }
    setSaving(true); setError(""); setNotice("");
    try {
      await pluginCommand<{ configured: boolean }>("webhome.pan.credential.set", { provider: "quark", field: "cookie", value });
      setCookie(""); setNotice("已保存");
      await loadStatus();
    } catch (e) { setError(pluginError(e)); } finally { setSaving(false); }
  };
  const clearCookie = async () => {
    if (!window.confirm("确定要清除夸克 Cookie 吗？清除后需要重新扫码登录才能用 WebHome 网盘播放。")) return;
    setClearing(true); setError(""); setNotice("");
    try {
      await pluginCommand<{ configured: boolean }>("webhome.pan.credential.clear", { provider: "quark", field: "cookie" });
      setNotice("已清除");
      await loadStatus();
    } catch (e) { setError(pluginError(e)); } finally { setClearing(false); }
  };
  const openRegister = () => { void openPluginLink("https://pan.quark.cn/").catch(e => setError(pluginError(e))); };
  const badgeTone = !status ? "text-mut" : status.login ? "text-mint" : status.configured ? "text-danger" : "text-mut";
  return <>
    <div className="flex items-center gap-3 px-3.5 py-3"><span className="shrink-0 w-8 h-8 rounded-full bg-s3 flex items-center justify-center text-primary"><ILink size={16}/></span><div className="flex-1 min-w-0"><div className="text-[12.5px] text-on">夸克网盘</div><div className="text-[10.5px] text-mut">夸克 Cookie：{status ? (status.configured ? "已配置" : "未配置") : "读取中…"}</div></div><div className="shrink-0 flex">{status && <span className={`rounded-full bg-s3 px-2 py-0.5 text-[11px] ${badgeTone}`}>{status.state}</span>}</div></div>
    <div className="px-3.5 py-3">
      <label className="block text-[12.5px] text-on" htmlFor="webhome-pan-cookie">手动粘贴 Cookie</label>
      <p className="mt-0.5 text-[10.5px] text-mut">从浏览器复制夸克 Cookie 粘贴到这里保存；Cookie 只保存在本机，不会显示出来。</p>
      <div className="mt-2 flex gap-2">
        <input id="webhome-pan-cookie" type="password" autoComplete="off" spellCheck={false} placeholder="粘贴夸克 Cookie" value={cookie} disabled={saving} onChange={e => setCookie(e.target.value)} className="min-w-0 flex-1 rounded-lg bg-s3 px-3 py-2 text-[12.5px] text-on outline-none placeholder:text-mut" />
        <button className="shrink-0 text-primary text-[12.5px]" disabled={saving || !cookie.trim()} onClick={() => void saveCookie()}>{saving ? "保存中…" : "保存"}</button>
      </div>
    </div>
    <div className="flex items-center gap-4 px-3.5 py-3">
      <button className="text-primary text-[12.5px]" disabled={clearing || !status?.configured} onClick={() => void clearCookie()}>{clearing ? "清除中…" : "清除"}</button>
      <button className="text-primary text-[12.5px]" onClick={() => setQrOpen(true)}>扫码登录</button>
      <button className="text-primary text-[12.5px]" onClick={openRegister}>夸克注册</button>
    </div>
    {notice && <p role="status" className="px-3.5 py-3 text-[12.5px]">{notice}</p>}
    {error && <p role="alert" className="hpp-danger px-3.5 py-3 text-[12.5px]">{error}</p>}
    {qrOpen && <QuarkQrDialog onClose={() => setQrOpen(false)} onSuccess={() => void loadStatus()} />}
  </>;
}

// 夸克扫码登录对话框：打开即调 login.start 拿码，每 1500ms 轮询一次
// poll；terminal 为真即停轮询，成功关框并刷新状态，过期给重新生成；
// 关框/卸载时停轮询并调 login.cancel（忽略错误）。
function QuarkQrDialog({ onClose, onSuccess }: { onClose: () => void; onSuccess: () => void }) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const taskIdRef = useRef<string | null>(null);
  const timerRef = useRef<number | null>(null);
  const [qrImage, setQrImage] = useState("");
  const [msg, setMsg] = useState("正在生成二维码…");
  const [pollState, setPollState] = useState<"waiting" | "success" | "expired" | "error">("waiting");
  const [starting, setStarting] = useState(false);
  const stopPolling = () => { if (timerRef.current !== null) { window.clearInterval(timerRef.current); timerRef.current = null; } };
  const cancelTask = () => {
    const taskId = taskIdRef.current;
    taskIdRef.current = null;
    if (taskId) void pluginCommand<boolean>("webhome.pan.login.cancel", { taskId }).catch(() => {});
  };
  const poll = async () => {
    const taskId = taskIdRef.current;
    if (!taskId) return;
    try {
      const r = await pluginCommand<LoginPoll>("webhome.pan.login.poll", { taskId });
      if (!r.terminal) { setMsg(r.msg); return; }
      stopPolling();
      taskIdRef.current = null;
      if (r.status === "success") { onSuccess(); onClose(); return; }
      setPollState(r.status === "expired" ? "expired" : "error");
      setMsg(r.status === "expired" ? "二维码已过期，请重新生成" : r.msg);
    } catch { /* 单次轮询失败不中断，继续等下一次 */ }
  };
  const start = async () => {
    setStarting(true); setPollState("waiting"); setQrImage(""); setMsg("正在生成二维码…");
    try {
      const r = await pluginCommand<LoginStart>("webhome.pan.login.start");
      taskIdRef.current = r.taskId;
      setQrImage(r.qrImage);
      setMsg("请使用夸克 App 扫码确认");
      stopPolling();
      timerRef.current = window.setInterval(() => { void poll(); }, POLL_MS);
    } catch (e) {
      setPollState("error");
      setMsg(pluginError(e));
    } finally { setStarting(false); }
  };
  const handleClose = () => { stopPolling(); cancelTask(); onClose(); };
  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    dialog.showModal();
    void start();
    return () => { stopPolling(); cancelTask(); dialog.close(); };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return <dialog ref={dialogRef} className="hpp-source-picker" aria-labelledby="quark-qr-title" onCancel={handleClose} onClick={e => { if (e.target === e.currentTarget) handleClose(); }}>
    <div className="hpp-picker-heading"><div><h2 id="quark-qr-title">夸克网盘扫码登录</h2><p>请使用夸克 App 扫码确认，二维码 5 分钟内有效</p></div><button aria-label="关闭扫码登录" onClick={handleClose}><IClose size={20}/></button></div>
    <div className="flex flex-col items-center gap-3 py-2">
      {qrImage ? <img src={qrImage} alt="夸克扫码登录二维码" className="h-[240px] w-[240px] rounded-lg bg-white" /> : <div className="flex h-[240px] w-[240px] items-center justify-center rounded-lg bg-s3 text-[12.5px] text-mut">{starting ? "正在生成二维码…" : "二维码生成失败"}</div>}
      <p role="status" className="text-center text-[12.5px] text-mut">{msg}</p>
    </div>
    <footer>
      {(pollState === "expired" || pollState === "error") ? <button className="primary" disabled={starting} onClick={() => void start()}>{starting ? "生成中…" : "重新生成"}</button> : <span />}
      <button onClick={handleClose}>取消</button>
    </footer>
  </dialog>;
}
