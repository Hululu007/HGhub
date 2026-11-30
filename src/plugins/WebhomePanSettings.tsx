import { useEffect, useRef, useState } from "react";
import { IClose, ILink } from "../icons";
import { openPluginLink, pluginCommand, pluginError } from "./client";

// WebHome 网盘配置：状态徽标、手动粘贴 Cookie、扫码登录。Cookie 值只
// 进 IPC、不显示、不记日志、不存本地。
// 已接的盘（夸克、UC）走后端；未接的盘按牛二优先级列出来，显示“待接”。
interface PanStatus { provider: string; configured: boolean; login: boolean; state: string; label: string }
interface PanStatusList { providers: PanStatus[] }
interface LoginStart { taskId: string; qrUrl: string; qrImage: string }
interface LoginPoll { status: "waiting" | "success" | "expired" | "error"; terminal: boolean; msg: string }

const POLL_MS = 1500;

interface PanProviderMeta {
  id: string;
  name: string;
  cookieLabel: string;
  appName: string;
  registerUrl: string;
  implemented: boolean;
  /** 无扫码、账号密码登录的盘（123）：卡片改成账号密码输入 + 登录按钮。 */
  accountLogin?: boolean;
  /** 手机号短信登录的盘（139、光雅）：卡片里加手机号 + 验证码登录。 */
  smsLogin?: boolean;
  /** 是否有扫码登录（默认 true；123、139 没有扫码，只用账号/短信卡片）。 */
  qrLogin?: boolean;
}

// 牛二 pan.priority 顺序：quark,uc,baidu,pan115,pan123,pan189,new139,guangya,thunder,direct。
// 直链无登录，不列卡片。
const PROVIDERS: PanProviderMeta[] = [
  { id: "quark", name: "夸克网盘", cookieLabel: "夸克 Cookie", appName: "夸克 App", registerUrl: "https://pan.quark.cn/", implemented: true },
  { id: "uc", name: "UC 网盘", cookieLabel: "UC Cookie", appName: "UC 浏览器 App", registerUrl: "https://drive.uc.cn/", implemented: true },
  { id: "baidu", name: "百度网盘", cookieLabel: "百度 Cookie", appName: "百度网盘 App", registerUrl: "https://pan.baidu.com/", implemented: true },
  { id: "pan115", name: "115 网盘", cookieLabel: "115 Cookie", appName: "115 App", registerUrl: "https://115.com/", implemented: true },
  { id: "pan123", name: "123 网盘", cookieLabel: "123 账号", appName: "123 网盘 App", registerUrl: "https://www.123pan.com/", implemented: true, accountLogin: true, qrLogin: false },
  { id: "pan189", name: "天翼云盘", cookieLabel: "天翼 Cookie", appName: "天翼云盘 App", registerUrl: "https://cloud.189.cn/", implemented: true, accountLogin: true, qrLogin: true },
  { id: "pan139", name: "移动云盘", cookieLabel: "移动云盘", appName: "移动云盘 App", registerUrl: "https://yun.139.com/", implemented: true, smsLogin: true, qrLogin: false },
  { id: "guangya", name: "光雅网盘", cookieLabel: "光雅 Token", appName: "光雅 App", registerUrl: "https://www.guangyapan.com/", implemented: true, smsLogin: true, qrLogin: true },
  { id: "thunder", name: "迅雷网盘", cookieLabel: "迅雷配置", appName: "迅雷 App", registerUrl: "https://pan.xunlei.com/", implemented: true, smsLogin: true, qrLogin: false },
];

export default function WebhomePanSettings() {
  const [statuses, setStatuses] = useState<Record<string, PanStatus>>({});
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [qrProvider, setQrProvider] = useState<PanProviderMeta | null>(null);

  const loadStatus = async () => {
    try {
      const r = await pluginCommand<PanStatusList>("webhome.pan.status");
      const map: Record<string, PanStatus> = {};
      for (const s of r.providers) map[s.provider] = s;
      setStatuses(map);
    } catch (e) { setError(pluginError(e)); }
  };
  useEffect(() => {
    let live = true;
    void loadStatus().catch(() => { if (live) setError("网盘状态读取失败"); });
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return <>
    {PROVIDERS.map(meta => {
      const status = statuses[meta.id];
      if (!meta.implemented) {
        return <div key={meta.id} className="flex items-center gap-3 px-3.5 py-3">
          <span className="shrink-0 w-8 h-8 rounded-full bg-s3 flex items-center justify-center text-primary"><ILink size={16}/></span>
          <div className="flex-1 min-w-0"><div className="text-[12.5px] text-on">{meta.name}</div><div className="text-[10.5px] text-mut">按牛二优先级排队接入中</div></div>
          <div className="shrink-0 flex"><span className="rounded-full bg-s3 px-2 py-0.5 text-[11px] text-mut">待接</span></div>
        </div>;
      }
      // 只有账号/短信、没有扫码的盘（123、139）用专用卡片；有扫码的盘
      // （夸克、UC、百度、115、189、光雅）都用 PanProviderCard，账号/
      // 短信登录以附加区段的形式放在同一张卡片里。
      const hasQr = meta.qrLogin !== false;
      if (meta.accountLogin && !hasQr) {
        return <PanAccountCard key={meta.id} meta={meta} status={status ?? null} onRefresh={() => void loadStatus()} onError={setError} onNotice={setNotice} />;
      }
      if (meta.smsLogin && !hasQr) {
        return <PanSmsCard key={meta.id} meta={meta} status={status ?? null} onRefresh={() => void loadStatus()} onError={setError} onNotice={setNotice} />;
      }
      return <PanProviderCard key={meta.id} meta={meta} status={status ?? null} onQr={() => setQrProvider(meta)} onRefresh={() => void loadStatus()} onError={setError} onNotice={setNotice} />;
    })}
    {notice && <p role="status" className="px-3.5 py-3 text-[12.5px]">{notice}</p>}
    {error && <p role="alert" className="hpp-danger px-3.5 py-3 text-[12.5px]">{error}</p>}
    {qrProvider && <PanQrDialog meta={qrProvider} onClose={() => setQrProvider(null)} onSuccess={() => void loadStatus()} />}
  </>;
}

// 单个已接盘的卡片：状态行 + 手动粘贴 Cookie + 清除/扫码登录/注册。
function PanProviderCard({ meta, status, onQr, onRefresh, onError, onNotice }: {
  meta: PanProviderMeta;
  status: PanStatus | null;
  onQr: () => void;
  onRefresh: () => void;
  onError: (s: string) => void;
  onNotice: (s: string) => void;
}) {
  const [cookie, setCookie] = useState("");
  const [saving, setSaving] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [account, setAccount] = useState("");
  const [password, setPassword] = useState("");
  const [loggingIn, setLoggingIn] = useState(false);
  const [smsMobile, setSmsMobile] = useState("");
  const [smsCode, setSmsCode] = useState("");
  const [submittingSms, setSubmittingSms] = useState(false);
  // 手机号短信登录（光雅）：先发验证码，再用 6 位码登录。
  const [phone, setPhone] = useState("");
  const [code, setCode] = useState("");
  const [sending, setSending] = useState(false);
  const [sent, setSent] = useState(false);
  const [smsLoggingIn, setSmsLoggingIn] = useState(false);
  const sendSmsCode = async () => {
    if (!/^1\d{10}$/.test(phone.trim())) { onError("手机号格式不正确"); return; }
    setSending(true); onError(""); onNotice("");
    try {
      await pluginCommand<{ sent?: boolean }>("webhome.pan.sms.send", { provider: meta.id, phone: phone.trim() });
      setSent(true); onNotice("验证码已发送，10 分钟内有效");
    } catch (e) { onError(pluginError(e)); } finally { setSending(false); }
  };
  const loginSms = async () => {
    if (!/^1\d{10}$/.test(phone.trim())) { onError("手机号格式不正确"); return; }
    if (code.trim().length !== 6) { onError("短信验证码是 6 位数字"); return; }
    setSmsLoggingIn(true); onError(""); onNotice("");
    try {
      await pluginCommand<{ configured: boolean }>("webhome.pan.sms.login", { provider: meta.id, phone: phone.trim(), code: code.trim() });
      setPhone(""); setCode(""); setSent(false); onNotice("登录成功，已保存");
      onRefresh();
    } catch (e) { onError(pluginError(e)); } finally { setSmsLoggingIn(false); }
  };
  const loginAccount = async () => {
    if (!account.trim() || !password) { onError("账号和密码都不能为空"); return; }
    setLoggingIn(true); onError(""); onNotice("");
    try {
      const r = await pluginCommand<{ configured?: boolean; sms?: boolean; mobile?: string }>("webhome.pan.account.login", { provider: meta.id, account: account.trim(), password });
      if (r.sms) {
        setSmsMobile(r.mobile ?? "");
        onNotice("已发送短信验证码，请输入 6 位验证码");
      } else {
        setAccount(""); setPassword(""); onNotice("登录成功，已保存");
        onRefresh();
      }
    } catch (e) { onError(pluginError(e)); } finally { setLoggingIn(false); }
  };
  const submitSms = async () => {
    if (!smsCode.trim()) { onError("短信验证码不能为空"); return; }
    setSubmittingSms(true); onError(""); onNotice("");
    try {
      await pluginCommand<{ configured: boolean }>("webhome.pan.sms.submit", { provider: meta.id, mobile: smsMobile, code: smsCode.trim() });
      setSmsMobile(""); setSmsCode(""); setAccount(""); setPassword(""); onNotice("登录成功，已保存");
      onRefresh();
    } catch (e) { onError(pluginError(e)); } finally { setSubmittingSms(false); }
  };
  const saveCookie = async () => {
    const value = cookie.trim();
    if (!value) { onError(`请先粘贴${meta.cookieLabel}`); return; }
    setSaving(true); onError(""); onNotice("");
    try {
      await pluginCommand<{ configured: boolean }>("webhome.pan.credential.set", { provider: meta.id, field: "cookie", value });
      setCookie(""); onNotice("已保存");
      onRefresh();
    } catch (e) { onError(pluginError(e)); } finally { setSaving(false); }
  };
  const clearCookie = async () => {
    if (!window.confirm(`确定要清除${meta.cookieLabel}吗？清除后需要重新扫码登录才能用 WebHome 网盘播放。`)) return;
    setClearing(true); onError(""); onNotice("");
    try {
      await pluginCommand<{ configured: boolean }>("webhome.pan.credential.clear", { provider: meta.id, field: "cookie" });
      onNotice("已清除");
      onRefresh();
    } catch (e) { onError(pluginError(e)); } finally { setClearing(false); }
  };
  const openRegister = () => { void openPluginLink(meta.registerUrl).catch(e => onError(pluginError(e))); };
  const badgeTone = !status ? "text-mut" : status.login ? "text-mint" : status.configured ? "text-danger" : "text-mut";
  return <>
    <div className="flex items-center gap-3 px-3.5 py-3"><span className="shrink-0 w-8 h-8 rounded-full bg-s3 flex items-center justify-center text-primary"><ILink size={16}/></span><div className="flex-1 min-w-0"><div className="text-[12.5px] text-on">{meta.name}</div><div className="text-[10.5px] text-mut">{meta.cookieLabel}：{status ? (status.configured ? "已配置" : "未配置") : "读取中…"}</div></div><div className="shrink-0 flex">{status && <span className={`rounded-full bg-s3 px-2 py-0.5 text-[11px] ${badgeTone}`}>{status.state}</span>}</div></div>
    <div className="px-3.5 py-3">
      <label className="block text-[12.5px] text-on" htmlFor={`webhome-pan-cookie-${meta.id}`}>手动粘贴 Cookie</label>
      <p className="mt-0.5 text-[10.5px] text-mut">从浏览器复制{meta.cookieLabel}粘贴到这里保存；Cookie 只保存在本机，不会显示出来。</p>
      <div className="mt-2 flex gap-2">
        <input id={`webhome-pan-cookie-${meta.id}`} type="password" autoComplete="off" spellCheck={false} placeholder={`粘贴${meta.cookieLabel}`} value={cookie} disabled={saving} onChange={e => setCookie(e.target.value)} className="min-w-0 flex-1 rounded-lg bg-s3 px-3 py-2 text-[12.5px] text-on outline-none placeholder:text-mut" />
        <button className="shrink-0 text-primary text-[12.5px]" disabled={saving || !cookie.trim()} onClick={() => void saveCookie()}>{saving ? "保存中…" : "保存"}</button>
      </div>
    </div>
    <div className="flex items-center gap-4 px-3.5 py-3">
      <button className="text-primary text-[12.5px]" disabled={clearing || !status?.configured} onClick={() => void clearCookie()}>{clearing ? "清除中…" : "清除"}</button>
      <button className="text-primary text-[12.5px]" onClick={onQr}>扫码登录</button>
      <button className="text-primary text-[12.5px]" onClick={openRegister}>{meta.name.replace("网盘", "").replace("云盘", "")}注册</button>
    </div>
    {meta.accountLogin && <div className="px-3.5 py-3">
      <label className="block text-[12.5px] text-on" htmlFor={`webhome-pan-account-${meta.id}`}>账号密码登录</label>
      <p className="mt-0.5 text-[10.5px] text-mut">也可以输入{meta.name}账号密码登录；需要短信验证时会先发验证码。</p>
      <div className="mt-2 flex flex-col gap-2">
        <input id={`webhome-pan-account-${meta.id}`} type="text" autoComplete="off" spellCheck={false} placeholder="账号" value={account} disabled={loggingIn} onChange={e => setAccount(e.target.value)} className="min-w-0 flex-1 rounded-lg bg-s3 px-3 py-2 text-[12.5px] text-on outline-none placeholder:text-mut" />
        <div className="flex gap-2">
          <input type="password" autoComplete="off" spellCheck={false} placeholder="密码" value={password} disabled={loggingIn} onChange={e => setPassword(e.target.value)} className="min-w-0 flex-1 rounded-lg bg-s3 px-3 py-2 text-[12.5px] text-on outline-none placeholder:text-mut" />
          <button className="shrink-0 text-primary text-[12.5px]" disabled={loggingIn || !account.trim() || !password} onClick={() => void loginAccount()}>{loggingIn ? "登录中…" : "登录"}</button>
        </div>
        {smsMobile && <div className="flex gap-2">
          <input type="text" inputMode="numeric" autoComplete="off" spellCheck={false} placeholder={`短信验证码（已发往 ${smsMobile}）`} value={smsCode} disabled={submittingSms} onChange={e => setSmsCode(e.target.value)} className="min-w-0 flex-1 rounded-lg bg-s3 px-3 py-2 text-[12.5px] text-on outline-none placeholder:text-mut" />
          <button className="shrink-0 text-primary text-[12.5px]" disabled={submittingSms || !smsCode.trim()} onClick={() => void submitSms()}>{submittingSms ? "验证中…" : "验证"}</button>
        </div>}
      </div>
    </div>}
    {meta.smsLogin && <div className="px-3.5 py-3">
      <label className="block text-[12.5px] text-on" htmlFor={`webhome-pan-phone-${meta.id}`}>手机号短信登录</label>
      <p className="mt-0.5 text-[10.5px] text-mut">输入手机号发验证码登录；验证码须在 10 分钟内输入。</p>
      <div className="mt-2 flex flex-col gap-2">
        <div className="flex gap-2">
          <input id={`webhome-pan-phone-${meta.id}`} type="tel" inputMode="numeric" autoComplete="off" spellCheck={false} placeholder="手机号" value={phone} disabled={sending || smsLoggingIn} onChange={e => setPhone(e.target.value)} className="min-w-0 flex-1 rounded-lg bg-s3 px-3 py-2 text-[12.5px] text-on outline-none placeholder:text-mut" />
          <button className="shrink-0 text-primary text-[12.5px]" disabled={sending || !/^1\d{10}$/.test(phone.trim())} onClick={() => void sendSmsCode()}>{sending ? "发送中…" : sent ? "重新发送" : "发送验证码"}</button>
        </div>
        <div className="flex gap-2">
          <input type="text" inputMode="numeric" autoComplete="off" spellCheck={false} placeholder="6 位短信验证码" value={code} disabled={smsLoggingIn} onChange={e => setCode(e.target.value)} className="min-w-0 flex-1 rounded-lg bg-s3 px-3 py-2 text-[12.5px] text-on outline-none placeholder:text-mut" />
          <button className="shrink-0 text-primary text-[12.5px]" disabled={smsLoggingIn || !sent || code.trim().length !== 6} onClick={() => void loginSms()}>{smsLoggingIn ? "登录中…" : "登录"}</button>
        </div>
      </div>
    </div>}
  </>;
}

// 账号密码登录的盘（123，无扫码）：账号密码输入 + 登录按钮，登录成功
// 才存账号密码与 token；清除同时清掉账号密码与 token。
function PanAccountCard({ meta, status, onRefresh, onError, onNotice }: {
  meta: PanProviderMeta;
  status: PanStatus | null;
  onRefresh: () => void;
  onError: (s: string) => void;
  onNotice: (s: string) => void;
}) {
  const [account, setAccount] = useState("");
  const [password, setPassword] = useState("");
  const [loggingIn, setLoggingIn] = useState(false);
  const [clearing, setClearing] = useState(false);
  const login = async () => {
    if (!account.trim() || !password) { onError("账号和密码都不能为空"); return; }
    setLoggingIn(true); onError(""); onNotice("");
    try {
      await pluginCommand<{ configured: boolean }>("webhome.pan.account.login", { provider: meta.id, account: account.trim(), password });
      setAccount(""); setPassword(""); onNotice("登录成功，已保存");
      onRefresh();
    } catch (e) { onError(pluginError(e)); } finally { setLoggingIn(false); }
  };
  const clearAccount = async () => {
    if (!window.confirm(`确定要清除${meta.cookieLabel}吗？清除后需要重新登录才能用 WebHome 网盘播放。`)) return;
    setClearing(true); onError(""); onNotice("");
    try {
      await pluginCommand<{ configured: boolean }>("webhome.pan.credential.clear", { provider: meta.id, field: "cookie" });
      onNotice("已清除");
      onRefresh();
    } catch (e) { onError(pluginError(e)); } finally { setClearing(false); }
  };
  const openRegister = () => { void openPluginLink(meta.registerUrl).catch(e => onError(pluginError(e))); };
  const badgeTone = !status ? "text-mut" : status.login ? "text-mint" : status.configured ? "text-danger" : "text-mut";
  return <>
    <div className="flex items-center gap-3 px-3.5 py-3"><span className="shrink-0 w-8 h-8 rounded-full bg-s3 flex items-center justify-center text-primary"><ILink size={16}/></span><div className="flex-1 min-w-0"><div className="text-[12.5px] text-on">{meta.name}</div><div className="text-[10.5px] text-mut">{meta.cookieLabel}：{status ? (status.configured ? "已配置" : "未配置") : "读取中…"}</div></div><div className="shrink-0 flex">{status && <span className={`rounded-full bg-s3 px-2 py-0.5 text-[11px] ${badgeTone}`}>{status.state}</span>}</div></div>
    <div className="px-3.5 py-3">
      <label className="block text-[12.5px] text-on" htmlFor={`webhome-pan-account-${meta.id}`}>账号密码登录</label>
      <p className="mt-0.5 text-[10.5px] text-mut">输入{meta.name}账号密码登录，成功后才保存；token 过期时用存的账号密码自动重登。</p>
      <div className="mt-2 flex flex-col gap-2">
        <input id={`webhome-pan-account-${meta.id}`} type="text" autoComplete="off" spellCheck={false} placeholder="账号" value={account} disabled={loggingIn} onChange={e => setAccount(e.target.value)} className="min-w-0 flex-1 rounded-lg bg-s3 px-3 py-2 text-[12.5px] text-on outline-none placeholder:text-mut" />
        <div className="flex gap-2">
          <input type="password" autoComplete="off" spellCheck={false} placeholder="密码" value={password} disabled={loggingIn} onChange={e => setPassword(e.target.value)} className="min-w-0 flex-1 rounded-lg bg-s3 px-3 py-2 text-[12.5px] text-on outline-none placeholder:text-mut" />
          <button className="shrink-0 text-primary text-[12.5px]" disabled={loggingIn || !account.trim() || !password} onClick={() => void login()}>{loggingIn ? "登录中…" : "登录"}</button>
        </div>
      </div>
    </div>
    <div className="flex items-center gap-4 px-3.5 py-3">
      <button className="text-primary text-[12.5px]" disabled={clearing || !status?.configured} onClick={() => void clearAccount()}>{clearing ? "清除中…" : "清除"}</button>
      <button className="text-primary text-[12.5px]" onClick={openRegister}>{meta.name.replace("网盘", "").replace("云盘", "")}注册</button>
    </div>
  </>;
}

// 手机号短信登录卡片（139）：手机号 + 发送验证码 + 6 位码 + 登录。
// 发码先走免滑块 AES，触发风控改走滑块路；滑块路仍触发时后端返回
// captchaUrl，前端只展示链接（滑完收头那一步目前未实现，见 pan139.rs）。
function PanSmsCard({ meta, status, onRefresh, onError, onNotice }: {
  meta: PanProviderMeta;
  status: PanStatus | null;
  onRefresh: () => void;
  onError: (s: string) => void;
  onNotice: (s: string) => void;
}) {
  const [phone, setPhone] = useState("");
  const [code, setCode] = useState("");
  const [sending, setSending] = useState(false);
  const [sent, setSent] = useState(false);
  const [captchaUrl, setCaptchaUrl] = useState("");
  const [loggingIn, setLoggingIn] = useState(false);
  const [clearing, setClearing] = useState(false);
  const sendCode = async () => {
    if (!/^1\d{10}$/.test(phone.trim())) { onError("手机号格式不正确"); return; }
    setSending(true); onError(""); onNotice(""); setCaptchaUrl("");
    try {
      const r = await pluginCommand<{ sent?: boolean; captcha?: boolean; captchaUrl?: string }>("webhome.pan.sms.send", { provider: meta.id, phone: phone.trim() });
      if (r.captcha) {
        setCaptchaUrl(r.captchaUrl ?? "");
        onNotice("触发了滑块验证，请在浏览器里完成滑块后再试（滑块登录暂未接通）");
      } else {
        setSent(true); onNotice("验证码已发送");
      }
    } catch (e) { onError(pluginError(e)); } finally { setSending(false); }
  };
  const login = async () => {
    if (!/^1\d{10}$/.test(phone.trim())) { onError("手机号格式不正确"); return; }
    if (code.trim().length !== 6) { onError("短信验证码是 6 位数字"); return; }
    setLoggingIn(true); onError(""); onNotice("");
    try {
      await pluginCommand<{ configured: boolean }>("webhome.pan.sms.login", { provider: meta.id, phone: phone.trim(), code: code.trim() });
      setPhone(""); setCode(""); setSent(false); onNotice("登录成功，已保存");
      onRefresh();
    } catch (e) { onError(pluginError(e)); } finally { setLoggingIn(false); }
  };
  const clearSession = async () => {
    if (!window.confirm(`确定要清除${meta.cookieLabel}吗？清除后需要重新登录才能用 WebHome 网盘播放。`)) return;
    setClearing(true); onError(""); onNotice("");
    try {
      await pluginCommand<{ configured: boolean }>("webhome.pan.credential.clear", { provider: meta.id, field: "cookie" });
      onNotice("已清除");
      onRefresh();
    } catch (e) { onError(pluginError(e)); } finally { setClearing(false); }
  };
  const openRegister = () => { void openPluginLink(meta.registerUrl).catch(e => onError(pluginError(e))); };
  const openCaptcha = () => { if (captchaUrl) void openPluginLink(captchaUrl).catch(e => onError(pluginError(e))); };
  const badgeTone = !status ? "text-mut" : status.login ? "text-mint" : status.configured ? "text-danger" : "text-mut";
  return <>
    <div className="flex items-center gap-3 px-3.5 py-3"><span className="shrink-0 w-8 h-8 rounded-full bg-s3 flex items-center justify-center text-primary"><ILink size={16}/></span><div className="flex-1 min-w-0"><div className="text-[12.5px] text-on">{meta.name}</div><div className="text-[10.5px] text-mut">{meta.cookieLabel}：{status ? (status.configured ? "已配置" : "未配置") : "读取中…"}</div></div><div className="shrink-0 flex">{status && <span className={`rounded-full bg-s3 px-2 py-0.5 text-[11px] ${badgeTone}`}>{status.state}</span>}</div></div>
    <div className="px-3.5 py-3">
      <label className="block text-[12.5px] text-on" htmlFor={`webhome-pan-phone-${meta.id}`}>手机号短信登录</label>
      <p className="mt-0.5 text-[10.5px] text-mut">输入手机号发验证码登录；设备指纹首次登录时生成，之后一直用同一台（换设备会让登录失效）。</p>
      <div className="mt-2 flex flex-col gap-2">
        <div className="flex gap-2">
          <input id={`webhome-pan-phone-${meta.id}`} type="tel" inputMode="numeric" autoComplete="off" spellCheck={false} placeholder="手机号" value={phone} disabled={sending || loggingIn} onChange={e => setPhone(e.target.value)} className="min-w-0 flex-1 rounded-lg bg-s3 px-3 py-2 text-[12.5px] text-on outline-none placeholder:text-mut" />
          <button className="shrink-0 text-primary text-[12.5px]" disabled={sending || !/^1\d{10}$/.test(phone.trim())} onClick={() => void sendCode()}>{sending ? "发送中…" : sent ? "重新发送" : "发送验证码"}</button>
        </div>
        <div className="flex gap-2">
          <input type="text" inputMode="numeric" autoComplete="off" spellCheck={false} placeholder="6 位短信验证码" value={code} disabled={loggingIn} onChange={e => setCode(e.target.value)} className="min-w-0 flex-1 rounded-lg bg-s3 px-3 py-2 text-[12.5px] text-on outline-none placeholder:text-mut" />
          <button className="shrink-0 text-primary text-[12.5px]" disabled={loggingIn || !sent || code.trim().length !== 6} onClick={() => void login()}>{loggingIn ? "登录中…" : "登录"}</button>
        </div>
        {captchaUrl && <button className="text-left text-primary text-[12.5px]" onClick={openCaptcha}>打开滑块验证页</button>}
      </div>
    </div>
    <div className="flex items-center gap-4 px-3.5 py-3">
      <button className="text-primary text-[12.5px]" disabled={clearing || !status?.configured} onClick={() => void clearSession()}>{clearing ? "清除中…" : "清除"}</button>
      <button className="text-primary text-[12.5px]" onClick={openRegister}>{meta.name.replace("网盘", "").replace("云盘", "")}注册</button>
    </div>
  </>;
}

// 扫码登录对话框：打开即调 login.start 拿码，每 1500ms 轮询一次
// poll；terminal 为真即停轮询，成功关框并刷新状态，过期给重新生成；
// 关框/卸载时停轮询并调 login.cancel（忽略错误）。
function PanQrDialog({ meta, onClose, onSuccess }: { meta: PanProviderMeta; onClose: () => void; onSuccess: () => void }) {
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
    if (taskId) void pluginCommand<boolean>("webhome.pan.login.cancel", { provider: meta.id, taskId }).catch(() => {});
  };
  const poll = async () => {
    const taskId = taskIdRef.current;
    if (!taskId) return;
    try {
      const r = await pluginCommand<LoginPoll>("webhome.pan.login.poll", { provider: meta.id, taskId });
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
      const r = await pluginCommand<LoginStart>("webhome.pan.login.start", { provider: meta.id });
      taskIdRef.current = r.taskId;
      setQrImage(r.qrImage);
      setMsg(`请使用${meta.appName}扫码确认`);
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
  return <dialog ref={dialogRef} className="hpp-source-picker" aria-labelledby="pan-qr-title" onCancel={handleClose} onClick={e => { if (e.target === e.currentTarget) handleClose(); }}>
    <div className="hpp-picker-heading"><div><h2 id="pan-qr-title">{meta.name}扫码登录</h2><p>请使用{meta.appName}扫码确认，二维码 5 分钟内有效</p></div><button aria-label="关闭扫码登录" onClick={handleClose}><IClose size={20}/></button></div>
    <div className="flex flex-col items-center gap-3 py-2">
      {qrImage ? <img src={qrImage} alt={`${meta.name}扫码登录二维码`} className="h-[240px] w-[240px] rounded-lg bg-white" /> : <div className="flex h-[240px] w-[240px] items-center justify-center rounded-lg bg-s3 text-[12.5px] text-mut">{starting ? "正在生成二维码…" : "二维码生成失败"}</div>}
      <p role="status" className="text-center text-[12.5px] text-mut">{msg}</p>
    </div>
    <footer>
      {(pollState === "expired" || pollState === "error") ? <button className="primary" disabled={starting} onClick={() => void start()}>{starting ? "生成中…" : "重新生成"}</button> : <span />}
      <button onClick={handleClose}>取消</button>
    </footer>
  </dialog>;
}
