import WebhomePanSettings from "./WebhomePanSettings";
import { IBack, ILink } from "../icons";
import { isMobile } from "../environment";

// WebHome 网盘二级菜单：设置主菜单里只留一行入口，点进来才是 9 个盘
// 的完整配置（扫码登录、手动粘贴 Cookie、账号/短信登录）。页壳照抄
// ApplicationSettings 的头部样式，返回走 app.pop() 回设置主菜单。
export default function WebhomePanPage({ onBack }: { onBack: () => void }) {
  return <div className={"absolute inset-0 bg-bg flex flex-col legacy-settings refined-page"+(isMobile?" refined-mobile":"")}>
    <div className="shrink-0 relative overflow-hidden bg-s1" style={{paddingTop:"var(--sat, 0px)"}}>
      <div className="absolute inset-0 pointer-events-none" style={{background:"radial-gradient(90% 120% at 100% 0%, var(--p-pc) 0%, transparent 60%)",opacity:.32}}/>
      <div className="relative px-3 pt-2 pb-4"><button onClick={onBack} aria-label="返回" className="w-10 h-10 rounded-full flex items-center justify-center text-on hover:bg-s3 pressable"><IBack size={20}/></button>
        <div className="px-2 mt-1"><div className="flex items-center gap-2"><span className="w-9 h-9 rounded-(--r-sm) bg-pc text-on-pc flex items-center justify-center"><ILink size={20}/></span><h1 className="text-[24px] font-bold tracking-wide text-on">WebHome 网盘</h1></div><p className="text-[11px] text-mut mt-1">扫码登录与 Cookie 配置 · 仅保存在本机</p></div>
      </div>
    </div>
    <div className="flex-1 min-h-0 scroll-y px-4 pt-1 pb-10"><div className="rounded-(--r-md) bg-s2 divide-y divide-s3"><WebhomePanSettings/></div></div>
  </div>;
}
