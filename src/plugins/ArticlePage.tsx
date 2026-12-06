import { createElement, useCallback, useEffect, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent, type ReactNode } from "react";
import type { ArticleDetail, ArticleItem, ArticleSibling, Page } from "./protocol";
import { openPluginLink, pluginError, type InstalledPlugin } from "./client";
import { usePluginRequests } from "./usePluginRequests";
import { BrowseFrame, Notice } from "./BrowsePages";
import { useAssetUrls } from "./MediaCards";
import ContentPlayer from "./ContentPlayer";
import CommentsPanel from "./CommentsPanel";
import MediaInteractions from "./MediaInteractions";
import { useStore, type ComicReadingMode } from "../store";
import { setMobileOrientation } from "../orientation";
import { IBack, IList, INext, ISettings } from "../icons";

export function ArticleList({ plugin, onBack, open, parent, title }: { plugin: InstalledPlugin; onBack: () => void; open: (item: ArticleItem, siblings?: ArticleSibling[], index?: number) => void; parent?: string; title?: string }) {
  const request = usePluginRequests(), [page, setPage] = useState<Page<ArticleItem> | null>(null), [busy, setBusy] = useState(false), [error, setError] = useState("");
  const covers = useAssetUrls(plugin.meta.id, page?.items.flatMap(i => i.cover ? [i.cover] : []) || []); let coverIndex = 0;
  const siblings = page?.items.map(i => ({ id: i.id, title: i.title }));
  const load = async (cursor?: string) => {
    setBusy(true); setError("");
    try {
      const result = await request<Page<ArticleItem>>("call", { id: plugin.meta.id, method: "articles.list", args: { cursor, limit: 40, ...(parent ? { parent } : {}) } });
      setPage(old => ({ ...result, items: cursor && old ? [...old.items, ...result.items.filter(i => !old.items.some(o => o.id === i.id))] : result.items }));
    } catch (e) { setError(pluginError(e)); } finally { setBusy(false); }
  };
  useEffect(() => { void load(); }, []);
  return <BrowseFrame title={title ? `${plugin.meta.name} · ${title}` : `${plugin.meta.name} · 图文`} className="hpp-article-dark" tools={<button onClick={onBack}>返回</button>}><Notice error={error}/>
    {page?.items.map((item, i) => <ArticleCard key={item.id} cover={item.cover ? covers[coverIndex++] : undefined} item={item} open={() => open(item, siblings, i)}/>)}
    {busy && <p role="status">正在读取图文…</p>}{error && <button onClick={() => void load()}>重试图文</button>}{page && !page.items.length && <p>暂无图文</p>}
    {page?.next && <button disabled={busy} onClick={() => void load(page.next || undefined)}>更多图文</button>}
  </BrowseFrame>;
}
function ArticleCard({ cover, item, open }: { cover?: string; item: ArticleItem; open: () => void }) {
  return <button className="hpp-article-card" onClick={open}>{cover && <img src={cover} alt="" loading="lazy"/>}<div><h2>{item.title}</h2><p>{item.summary}</p>{item.author && <small>{item.author.name}</small>}</div></button>;
}
export default function ArticlePage({ plugin, articleId, onBack, openMedia, active, siblings, siblingIndex }: {
  plugin: InstalledPlugin; articleId: string; onBack: () => void; openMedia: (mediaId: string) => void; active: boolean;
  siblings?: ArticleSibling[]; siblingIndex?: number;
}) {
  const request = usePluginRequests(), [detail, setDetail] = useState<ArticleDetail | null>(null), [error, setError] = useState("");
  const [play, setPlay] = useState(false);
  useEffect(() => { void request<ArticleDetail>("call", { id: plugin.meta.id, method: "articles.getDetail", args: { id: articleId } }).then(setDetail).catch(e => setError(pluginError(e))); }, []);
  // 章节菜单：从列表点进来时同级条目由调用方给；从首页/搜索等入口
  // 进来时没有同级列表，按需取一遍章节列表补上。章节 id 是
  // “父id@@章id”三级格式，父 id 就是 @@ 之前那段；没有 @@ 时父 id
  // 就是条目 id 本身（首页点漫画直接进首话的情况）。
  const siblingsRequest = usePluginRequests();
  const [fallbackSiblings, setFallbackSiblings] = useState<ArticleSibling[] | null>(null);
  const [fallbackIndex, setFallbackIndex] = useState<number | undefined>(undefined);
  useEffect(() => {
    if (siblings?.length) return;
    const parent = articleId.split("@@")[0];
    if (!parent) return;
    let live = true;
    void siblingsRequest<Page<ArticleItem>>("call", { id: plugin.meta.id, method: "articles.list", args: { limit: 100, parent } })
      .then(page => {
        if (!live || !page.items.length) return;
        const list = page.items.map(i => ({ id: i.id, title: i.title }));
        // 只认章节式列表：条目 id 含 @@，或包含当前条目本身；
        // 源不支持 parent 时可能回默认列表，那不是章节，不认。
        if (!list.some(s => s.id.includes("@@")) && !list.some(s => s.id === articleId)) return;
        setFallbackSiblings(list);
        const idx = list.findIndex(s => s.id === articleId);
        setFallbackIndex(idx >= 0 ? idx : 0);
      })
      .catch(() => {});
    return () => { live = false; };
  }, [articleId, siblings]);
  const effectiveSiblings = siblings ?? fallbackSiblings ?? undefined;
  const effectiveIndex = siblingIndex ?? fallbackIndex;
  // 纯图文章（漫画/写真）进阅读器：正文只有图片时按图集读。
  const tree = useMemo(() => detail?.contentHtml !== undefined ? parseArticleHtml(detail.contentHtml, !!plugin.meta.allowInsecureHttp) : null, [detail?.contentHtml, plugin.meta.allowInsecureHttp]);
  const imageOnly = !!tree && tree.images.length > 0 && tree.nodes.every(n => typeof n === "string" ? !n.trim() : n.tag === "img");
  if (detail && imageOnly) return <ComicReader plugin={plugin} detail={detail} tree={tree} siblings={effectiveSiblings} siblingIndex={effectiveIndex} onBack={onBack} />;
  return <BrowseFrame title={detail?.title || "图文详情"} className="hpp-article-dark" tools={<button onClick={onBack}>返回</button>}><Notice error={error}/>
    {detail && <article className="hpp-article-detail"><p className="hpp-muted">{plugin.meta.name}{detail.author ? ` · ${detail.author.name}` : ""}{detail.publishedAt !== undefined ? ` · ${new Date(detail.publishedAt).toLocaleDateString()}` : ""}</p>
      {detail.contentHtml !== undefined ? <ArticleHtml plugin={plugin} html={detail.contentHtml}/> : <p className="hpp-article-text">{detail.contentText || detail.summary}</p>}
      {!!detail.streams?.length && (play ? <ContentPlayer plugin={plugin} action="article.prepare" contentId={articleId} active={active}/> : <button onClick={() => setPlay(true)}>播放文内视频</button>)}
      {detail.mediaId && plugin.methods.includes("media.getDetail") && <button onClick={() => openMedia(detail.mediaId!)}>查看关联作品</button>}
      {active && <><MediaInteractions plugin={plugin} detail={detail} kind="article"/><CommentsPanel plugin={plugin} articleId={articleId}/></>}
    </article>}
  </BrowseFrame>;
}

const READING_MODES: { id: ComicReadingMode; label: string }[] = [
  { id: "single", label: "单页" },
  { id: "double", label: "双页" },
  { id: "scroll", label: "滚动" },
];

/** 纯图文章（漫画/写真）的阅读器：点屏幕中间唤醒菜单，右上角章节菜单，
 * 底部上一章/下一章与设置；阅读模式单页/双页/滚动，可切横竖屏。 */
function ComicReader({ plugin, detail, tree, siblings, siblingIndex, onBack }: {
  plugin: InstalledPlugin; detail: ArticleDetail; tree: { nodes: RichNode[]; images: string[] };
  siblings?: ArticleSibling[]; siblingIndex?: number; onBack: () => void;
}) {
  const app = useStore();
  const mode = app.comicReadingMode;
  const night = app.comicNightMode;
  const urls = useAssetUrls(plugin.meta.id, tree.images);
  const total = tree.images.length;
  const perPage = mode === "double" ? 2 : 1;
  const stageRef = useRef<HTMLDivElement | null>(null);
  const [pos, setPos] = useState(0);
  const [menu, setMenu] = useState(true);
  const [chapters, setChapters] = useState(false);
  const [settings, setSettings] = useState(false);
  const [landscape, setLandscape] = useState<boolean | null>(null);
  const [orientError, setOrientError] = useState("");
  const hasChapters = !!siblings?.length && siblingIndex !== undefined;
  const goChapter = useCallback((i: number) => {
    if (!siblings || i < 0 || i >= siblings.length) return;
    app.replace({ kind: "article", pluginId: plugin.meta.id, articleId: siblings[i].id, siblings, siblingIndex: i });
  }, [app, plugin.meta.id, siblings]);
  const scrollToImage = useCallback((i: number) => {
    const stage = stageRef.current; if (!stage) return;
    const target = Math.max(0, Math.min(total - 1, i));
    if (mode === "scroll") {
      const img = stage.querySelectorAll("img")[target];
      if (img) img.scrollIntoView({ block: "start" });
      return;
    }
    stage.scrollTo({ left: Math.floor(target / perPage) * stage.clientWidth, behavior: "smooth" });
  }, [mode, perPage, total]);
  // 切模式后回到当前图（双页按所在页对齐）。
  useEffect(() => { scrollToImage(pos); }, [mode]);
  const onStageScroll = () => {
    const stage = stageRef.current; if (!stage) return;
    if (mode === "scroll") {
      const imgs = stage.querySelectorAll("img");
      let cur = 0;
      imgs.forEach((img, i) => { if ((img as HTMLElement).offsetTop <= stage.scrollTop + 80) cur = i; });
      setPos(cur);
      return;
    }
    setPos(Math.min(total - 1, Math.round(stage.scrollLeft / Math.max(1, stage.clientWidth)) * perPage));
  };
  const onStageClick = (e: ReactMouseEvent<HTMLDivElement>) => {
    const stage = stageRef.current; if (!stage) return;
    const r = stage.getBoundingClientRect();
    if (e.clientY < r.top + r.height / 3 || e.clientY > r.top + r.height * 2 / 3) return;
    setMenu(v => { if (v) { setChapters(false); setSettings(false); } return !v; });
  };
  const setOrientation = (next: boolean) => {
    setOrientError("");
    void setMobileOrientation(next).then(() => setLandscape(next)).catch(() => setOrientError("无法切换屏幕方向，请重试"));
  };
  const pages = mode === "scroll" ? [] : Array.from({ length: Math.ceil(total / perPage) }, (_, p) => urls.slice(p * perPage, p * perPage + perPage));
  return <div className={night ? "hpp-reader night" : "hpp-reader"}>
    <div ref={stageRef} className={mode === "scroll" ? "hpp-reader-stage hpp-reader-stage-v" : "hpp-reader-stage hpp-reader-stage-h"} onScroll={onStageScroll} onClick={onStageClick}>
      {mode === "scroll"
        ? <div className="hpp-reader-scroll">{urls.map((u, i) => u ? <img key={i} src={u} alt="" loading="lazy" /> : null)}</div>
        : pages.map((group, p) => <div key={p} className="hpp-reader-page">{group.map((u, j) => u ? <img key={j} src={u} alt="" loading={p === 0 ? "eager" : "lazy"} className={perPage === 2 ? "half" : undefined} /> : null)}</div>)}
    </div>
    {menu && <>
      <div className="hpp-reader-bar hpp-reader-top">
        <button aria-label="返回" onClick={onBack}><IBack size={20} /></button>
        <strong>{detail.title}</strong>
        {hasChapters && <button aria-label="章节" onClick={() => { setSettings(false); setChapters(v => !v); }}><IList size={20} /><span>章节</span></button>}
      </div>
      {chapters && siblings && <div className="hpp-reader-chapters">
        <div className="hpp-reader-panel-head"><h2>章节</h2><button onClick={() => setChapters(false)}>关闭</button></div>
        {siblings.map((s, i) => <button key={s.id} aria-current={i === siblingIndex} onClick={() => goChapter(i)}><span>{i + 1}</span>{s.title}</button>)}
      </div>}
      <div className="hpp-reader-bar hpp-reader-bottom">
        {hasChapters && <button aria-label="上一章" disabled={siblingIndex === 0} onClick={() => goChapter((siblingIndex ?? 0) - 1)}><INext size={20} className="rotate-180" /></button>}
        <span className="hpp-reader-pos">{pos + 1}/{total}</span>
        <input type="range" aria-label="跳转到指定页" min={0} max={total - 1} value={pos} onChange={e => scrollToImage(Number(e.target.value))} />
        {hasChapters && <button aria-label="下一章" disabled={siblingIndex === (siblings?.length ?? 1) - 1} onClick={() => goChapter((siblingIndex ?? 0) + 1)}><INext size={20} /></button>}
        <button aria-label="浏览设置" onClick={() => { setChapters(false); setSettings(v => !v); }}><ISettings size={20} /></button>
      </div>
      {settings && <div className="hpp-reader-settings">
        <div className="hpp-reader-panel-head"><h2>浏览设置</h2><button onClick={() => setSettings(false)}>完成</button></div>
        <div className="hpp-reader-row"><span>阅读模式</span><span className="hpp-reader-seg">{READING_MODES.map(m => <button key={m.id} aria-pressed={mode === m.id} onClick={() => app.setComicReadingMode(m.id)}>{m.label}</button>)}</span></div>
        <div className="hpp-reader-row"><span>夜间模式</span><span className="hpp-reader-seg"><button aria-pressed={night} onClick={() => app.setComicNightMode(true)}>开</button><button aria-pressed={!night} onClick={() => app.setComicNightMode(false)}>关</button></span></div>
        <div className="hpp-reader-row"><span>屏幕方向</span><span className="hpp-reader-seg"><button aria-pressed={landscape === false} onClick={() => setOrientation(false)}>竖屏</button><button aria-pressed={landscape === true} onClick={() => setOrientation(true)}>横屏</button></span></div>
        {orientError && <p className="hpp-reader-error">{orientError}</p>}
      </div>}
    </>}
  </div>;
}

type RichNode = string | { tag: string; children: RichNode[]; href?: string; image?: number; alt?: string };
const allowedTags = new Set(["p", "div", "span", "br", "hr", "h1", "h2", "h3", "h4", "h5", "h6", "strong", "b", "em", "i", "u", "s", "del", "blockquote", "ul", "ol", "li", "pre", "code", "table", "thead", "tbody", "tr", "th", "td", "figure", "figcaption", "a", "img"]);
const discardTags = new Set(["script", "style", "iframe", "form", "input", "textarea", "select", "button", "object", "embed", "svg", "math", "video", "audio", "source", "link", "meta", "base", "template"]);
function articleUrl(raw: string | null, insecure: boolean) {
  if (!raw || /[\u0000-\u0020\u007f]/.test(raw)) return;
  try { const u = new URL(raw); if ((u.protocol === "https:" || insecure && u.protocol === "http:") && !u.username && !u.password) return u.href; } catch { /* Invalid resource stays absent. */ }
}
/** Parse in inert template storage. Rebuild every visible node from an allow-list. */
export function parseArticleHtml(html: string, insecure: boolean) {
  const template = document.createElement("template"); template.innerHTML = html;
  const images: string[] = [];
  const visit = (node: Node, depth: number): RichNode[] => {
    if (depth > 40) return [];
    if (node.nodeType === Node.TEXT_NODE) return [node.textContent || ""];
    if (!(node instanceof Element)) return [];
    const tag = node.localName;
    if (discardTags.has(tag)) return [];
    const children = Array.from(node.childNodes).flatMap(child => visit(child, depth + 1));
    if (!allowedTags.has(tag)) return children;
    if (tag === "img") {
      const url = articleUrl(node.getAttribute("src"), insecure); if (!url) return [];
      const image = images.length; images.push(url);
      return [{ tag, children: [], image, alt: (node.getAttribute("alt") || "").slice(0, 200) }];
    }
    return [{ tag, children, ...(tag === "a" ? { href: articleUrl(node.getAttribute("href"), insecure) } : {}) }];
  };
  return { nodes: Array.from(template.content.childNodes).flatMap(n => visit(n, 0)), images };
}
function ArticleHtml({ plugin, html }: { plugin: InstalledPlugin; html: string }) {
  const tree = useMemo(() => parseArticleHtml(html, !!plugin.meta.allowInsecureHttp), [html, plugin.meta.allowInsecureHttp]);
  const urls = useAssetUrls(plugin.meta.id, tree.images), [error, setError] = useState("");
  const render = (nodes: RichNode[], prefix = ""): ReactNode[] => nodes.map((node, i) => {
    const key = `${prefix}/${i}`;
    if (typeof node === "string") return node;
    if (node.tag === "img") return urls[node.image!] ? <img key={key} src={urls[node.image!]} alt={node.alt} loading="lazy"/> : null;
    if (node.tag === "br" || node.tag === "hr") return createElement(node.tag, { key });
    if (node.tag === "a") return node.href ? <a key={key} href={node.href} onClick={e => { e.preventDefault(); void openPluginLink(node.href!).catch(e => setError(pluginError(e))); }}>{render(node.children, key)}</a> : <span key={key}>{render(node.children, key)}</span>;
    return createElement(node.tag, { key }, render(node.children, key));
  });
  return <><Notice error={error}/><div className="hpp-article-html">{render(tree.nodes)}</div></>;
}
