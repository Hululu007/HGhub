// HGhub WebHome 页面桥（04 §13）：注入 WebHome 窗口的 window.fm。
// 只做方法转发：数据方法经 Tauri invoke 走宿主分发，导航与视口在页内处理。
// 不依赖页面自身的任何库；页面可通过 window.fm / window.fongmi / window.webhome 调用。
(function () {
  "use strict";
  // Tauri 2 默认不注入 window.__TAURI__（withGlobalTauri 缺省为 false），
  // 但每个 WebView 一定有 window.__TAURI_INTERNALS__（官方 @tauri-apps/api
  // 的 invoke 就是调它）。优先用它，__TAURI__.core 只作后备。
  function getInvoke() {
    var internals = window.__TAURI_INTERNALS__;
    if (internals && typeof internals.invoke === "function") {
      return function (cmd, args) { return internals.invoke(cmd, args); };
    }
    var core = window.__TAURI__ && window.__TAURI__.core;
    if (core && typeof core.invoke === "function") {
      return function (cmd, args) { return core.invoke(cmd, args); };
    }
    return null;
  }
  function invoke(method, payload) {
    var fn = getInvoke();
    if (!fn) {
      return Promise.reject(new Error("WebHome 桥未就绪"));
    }
    // 宿主命令失败时以裸字符串拒绝（Result<Value, String>）；页面按
    // e.message 取报错原因，字符串没有 message，原因会被吞掉，只剩页面
    // 自己的兜底文案。包成 Error 后，页面才能看到真正的失败原因。
    return fn("webhome_call", { method: method, payload: payload || {} }).catch(function (e) {
      if (e instanceof Error) throw e;
      throw new Error(typeof e === "string" ? e : (e && e.message) || "请求失败");
    });
  }
  function closeWindow() {
    var fn = getInvoke();
    if (!fn) return Promise.resolve({ code: 0 });
    return fn("webhome_close", {});
  }
  function post(method, payload) {
    // 导航与视口不经过宿主，在页内直接处理。
    if (method === "navigation.back") {
      if (window.history.length > 1) {
        window.history.back();
        return Promise.resolve({ code: 0 });
      }
      return closeWindow();
    }
    if (method === "navigation.reload") {
      window.location.reload();
      return Promise.resolve({ code: 0 });
    }
    if (method === "ui.getViewport") {
      return Promise.resolve({
        width: window.innerWidth,
        height: window.innerHeight,
        devicePixelRatio: window.devicePixelRatio || 1,
      });
    }
    if (method === "net.request") {
      // v0.0.88：HPP 的 net.request 返回体把响应正文放在 `data`，
      // 页面按 webhtv 约定读 `body`。SDK 是兼容层，在此补上 body
      // 引用——JS 赋值只是引用，不复制字符串，不增加 IPC 体积；
      // `data` 保留不动。bytes 通路不在本次范围，不映射。
      var mapBody = !payload || payload.responseType !== "bytes";
      return invoke(method, payload).then(function (r) {
        if (mapBody && r && typeof r === "object" && r.body === undefined && r.data !== undefined) {
          r.body = r.data;
        }
        return r;
      });
    }
    return invoke(method, payload);
  }
  function fmInvoke(method, payload) {
    return post(method, payload);
  }

  var player = {
    playUrl: function (url, title, options) {
      return post("player.playUrl", Object.assign({}, options || {}, { url: url, title: title }));
    },
    playVod: function (siteKey, vodId, title, pic, options) {
      if (siteKey && typeof siteKey === "object") return post("player.playVod", siteKey);
      return post("player.playVod", Object.assign({}, options || {}, { siteKey: siteKey, vodId: vodId, title: title, pic: pic }));
    },
    playVodInline: function (opt) { return post("player.playVodInline", opt || {}); },
    preloadArtwork: function (pic, wallPic) { return post("player.preloadArtwork", { pic: pic, wallPic: wallPic }); },
    control: function (action, seconds) { return post("player.control", { action: action, seconds: seconds }); },
    status: function () { return post("player.status", {}); },
    play: function (url, title, options) {
      return post("player.playUrl", Object.assign({}, options || {}, { url: url, title: title }));
    },
  };
  var app = {
    search: function (query) { return post("app.search", { query: query }); },
    openVod: function (opt) { return post("app.openVod", opt || {}); },
    openLive: function () { return post("app.openLive", {}); },
    openKeep: function () { return post("app.openKeep", {}); },
    openSetting: function () { return post("app.openSetting", {}); },
    history: function () { return post("app.history", {}); },
    webhomeSources: function () { return post("app.webhomeSources", {}); },
    openWebhome: function (pluginId) { return post("app.openWebhome", { pluginId: pluginId }); },
  };
  var nav = {
    back: function () { return post("navigation.back", {}); },
    reload: function () { return post("navigation.reload", {}); },
  };
  var cache = {
    set: function (k, v, rule) { return post("cache.set", { k: k, v: v, rule: rule || "" }); },
    get: function (k, rule) { return post("cache.get", { k: k, rule: rule || "" }); },
    del: function (k, rule) { return post("cache.del", { k: k, rule: rule || "" }); },
    clear: function (rule) { return post("cache.clear", { rule: rule || "" }); },
  };
  var net = {
    request: function (url, opt) {
      if (url && typeof url === "object") return post("net.request", url);
      return post("net.request", Object.assign({}, opt || {}, { url: url }));
    },
    // v1 不经代理取图：直接返回原地址。
    resourceUrl: function (url) { return url; },
  };
  function fmReq(url, opt) {
    return post("net.request", Object.assign({}, opt || {}, { url: url }));
  }
  function fmConfig() { return post("config.info", {}); }
  fmConfig.info = fmConfig;
  function fmSearch(keyword) { return post("app.search", { query: keyword }); }
  function fmBack() { return post("navigation.back", {}); }
  function fmReload() { return post("navigation.reload", {}); }
  var fmPan = { play: function (payload) { return post("pan.play", payload || {}); } };
  fmPan.check = function (items) { return post("pan.check", { items: items || [] }); };
  var fmUi = {
    setChrome: function (options) { return post("ui.setChrome", options || {}); },
    setToolbar: function (visible) { return post("ui.setToolbar", { visible: visible !== false }); },
    restoreChrome: function () { return post("ui.restoreChrome", {}); },
    getViewport: function () { return post("ui.getViewport", {}); },
  };
  var fmExt = {
    info: function () { return post("ext.info", {}); },
    log: function (message, data) { return post("ext.log", { message: message, data: data }); },
    toast: function (message) { return post("ext.toast", { message: message }); },
  };
  var config = { info: fmConfig };
  var site = { info: function () { return post("site.info", {}); } };
  var device = { info: function () { return post("device.info", {}); } };
  var history = { list: function () { return post("app.history", {}); } };
  function fmHistory() { return post("app.history", {}); }
  fmHistory.list = fmHistory;

  window.fm = {
    invoke: fmInvoke,
    player: player,
    net: net,
    app: app,
    navigation: nav,
    cache: cache,
    config: config,
    site: site,
    device: device,
    history: history,
    req: fmReq,
    res: net.resourceUrl,
    play: player.playUrl,
    open: function (url) {
      if (url && typeof url === "object") return post("app.openExternal", url);
      return post("app.openExternal", { url: url });
    },
    vod: player.playVod,
    vodInline: player.playVodInline,
    search: fmSearch,
    config_info: fmConfig,
    pan: fmPan,
    ui: fmUi,
    ext: fmExt,
    back: fmBack,
    reload: fmReload,
    history_list: fmHistory,
  };
  window.fm.preloadArtwork = player.preloadArtwork;
  window.fm.ctrl = player.control;
  window.fm.stat = player.status;
  window.fm.openVod = app.openVod;
  window.fm.openLive = app.openLive;
  window.fm.openKeep = app.openKeep;
  window.fm.openSetting = app.openSetting;
  window.fm.config = fmConfig;
  window.fm.site = site.info;
  window.fm.device = device.info;
  window.fm.history = fmHistory;
  window.fm.cache = cache;
  window.fongmi = window.fm;
  window.webhome = window.fm;
  window.fongmiClient = { mode: "webhome", isLeanback: false };

  // 小房子：WebHome 窗口的源切换与关闭控件（04 §14、08 §10）。
  // 平时只在右边中部露出一个“‹”；点它展开成白房子按钮；点白房子
  // 按钮弹出源面板（列已装的 WebHome 源，点一个切过去，下面一行
  // “关闭”回主界面）；几秒不用自动收回右边。窗口常驻不销毁，× 由此控件代替。
  var houseTab = document.createElement("button");
  houseTab.id = "hg-webhome-tab";
  houseTab.type = "button";
  houseTab.setAttribute("aria-label", "展开");
  houseTab.textContent = "‹";
  houseTab.style.cssText = "position:fixed!important;right:0!important;top:50%!important;transform:translateY(-50%)!important;z-index:2147483647!important;width:18px!important;min-width:18px!important;height:48px!important;min-height:48px!important;border:none!important;border-radius:8px 0 0 8px!important;background:rgba(0,0,0,.55)!important;color:#fff!important;font-size:18px!important;line-height:1!important;padding:0!important;box-sizing:border-box!important;cursor:pointer!important;";
  var houseBtn = document.createElement("button");
  houseBtn.id = "hg-webhome-btn";
  houseBtn.type = "button";
  houseBtn.setAttribute("aria-label", "源切换");
  // 图标尺寸不能只靠 width/height 属性：那是展示属性，页面里任何一条
  // svg 规则都能覆盖它——Tab S9 新版页上房子缩成小点点就是这么来的。
  // 尺寸改走内联 !important 样式，页面规则盖不掉。
  houseBtn.innerHTML = '<svg viewBox="0 0 24 24" width="22" height="22" fill="#fff" aria-hidden="true" style="width:22px!important;height:22px!important;display:block!important;flex:none!important;"><path d="M12 3 2 12h3v8h6v-6h2v6h6v-8h3L12 3z"/></svg>';
  houseBtn.style.cssText = "position:fixed!important;right:8px!important;top:50%!important;transform:translateY(-50%)!important;z-index:2147483647!important;width:40px!important;min-width:40px!important;height:40px!important;min-height:40px!important;border:none!important;border-radius:50%!important;background:rgba(0,0,0,.55)!important;color:#fff!important;font-size:19px!important;line-height:1!important;display:none;align-items:center!important;justify-content:center!important;padding:0!important;box-sizing:border-box!important;flex:none!important;cursor:pointer!important;";
  var housePanel = document.createElement("div");
  housePanel.id = "hg-webhome-panel";
  housePanel.style.cssText = "position:fixed!important;right:56px!important;top:50%!important;transform:translateY(-50%)!important;z-index:2147483647!important;width:230px!important;max-height:60vh!important;overflow-y:auto!important;border-radius:12px!important;background:rgba(20,20,24,.92)!important;color:#fff!important;box-shadow:0 4px 24px rgba(0,0,0,.4)!important;padding:6px!important;box-sizing:border-box!important;display:none;";
  var houseErr = document.createElement("div");
  houseErr.style.cssText = "display:none;padding:6px 10px;color:#ff8a80;font-size:12px;line-height:1.4;";
  var houseTimer = null;
  var houseRoot = document.body || document.documentElement;
  houseRoot.appendChild(houseTab);
  houseRoot.appendChild(houseBtn);
  houseRoot.appendChild(housePanel);
  function houseCollapse() {
    houseTimer = null;
    housePanel.style.display = "none";
    houseBtn.style.display = "none";
    houseTab.style.display = "";
  }
  function houseArm() {
    if (houseTimer) clearTimeout(houseTimer);
    houseTimer = setTimeout(houseCollapse, 4000);
  }
  function houseShowError(msg) {
    houseErr.textContent = msg;
    houseErr.style.display = "";
  }
  function houseRow(label, opts) {
    var row = document.createElement("button");
    row.type = "button";
    row.textContent = label;
    row.style.cssText = "display:block;width:100%;text-align:left;border:none;background:transparent;color:#fff;font-size:14px;line-height:1.3;padding:10px;border-bottom:1px solid rgba(255,255,255,.08);cursor:pointer;";
    if (opts && opts.disabled) {
      row.disabled = true;
      row.style.opacity = ".45";
      row.style.cursor = "default";
    }
    return row;
  }
  function houseOpenPanel() {
    housePanel.style.display = "block";
    housePanel.innerHTML = "";
    houseErr.style.display = "none";
    houseErr.textContent = "";
    var loading = houseRow("加载中…", { disabled: true });
    housePanel.appendChild(loading);
    housePanel.appendChild(houseErr);
    houseArm();
    post("app.webhomeSources", {}).then(function (sources) {
      housePanel.innerHTML = "";
      (sources || []).forEach(function (s) {
        var row = houseRow(s.name + (s.current ? " · 当前" : ""), { disabled: !s.ready });
        if (!s.current) {
          row.addEventListener("click", function () {
            houseArm();
            post("app.openWebhome", { pluginId: s.id }).catch(function (e) {
              houseShowError(e && e.message ? e.message : "切换失败");
            });
          });
        }
        housePanel.appendChild(row);
      });
      var closeRow = houseRow("关闭");
      closeRow.style.borderBottom = "none";
      closeRow.addEventListener("click", function () { closeWindow(); });
      housePanel.appendChild(closeRow);
      housePanel.appendChild(houseErr);
    }).catch(function (e) {
      houseShowError(e && e.message ? e.message : "加载失败");
    });
  }
  houseTab.addEventListener("click", function () {
    houseTab.style.display = "none";
    houseBtn.style.display = "flex";
    houseArm();
  });
  houseBtn.addEventListener("click", function () {
    if (housePanel.style.display === "block") {
      housePanel.style.display = "none";
      houseArm();
    } else {
      houseOpenPanel();
    }
  });
  // 点面板外面只收起面板，小房子留着，4 秒后自己收回。
  document.addEventListener("click", function (e) {
    if (housePanel.style.display !== "block") return;
    var t = e.target;
    if (housePanel.contains(t) || houseBtn.contains(t)) return;
    housePanel.style.display = "none";
    houseArm();
  }, true);
  // 搜索钮 #aggBtn 图标去重：页面有时把图标写两份（箭头重叠），点一下
  // 才恢复。只留第一份图标元素与第一份文本节点；页面合法切换图标时
  // innerHTML 本就是单份，这里是空操作，不干扰切换。
  // v0.0.93 的去重没修住（0.0.158 仍重叠）：它只在 DOMContentLoaded
  // 时找一次按钮、只在那个元素上挂 observer——按钮是页面异步渲染的，
  // 晚出现、或被 SPA 重新创建时，守卫根本没挂上；文本去重也只看直接
  // 子节点，包在 span/i 里的箭头够不着。所以这里改成在 document 上
  // 观察 + 全子树去重。
  // 形状上报只记一次（按钮被 SPA 换掉后重新记一次）。
  var aggBtnLogged = (typeof WeakSet === "function") ? new WeakSet() : [];
  function aggBtnIsLogged(b) {
    if (aggBtnLogged instanceof WeakSet) return aggBtnLogged.has(b);
    return aggBtnLogged.indexOf(b) !== -1;
  }
  function aggBtnMarkLogged(b) {
    if (aggBtnLogged instanceof WeakSet) aggBtnLogged.add(b);
    else if (aggBtnLogged.indexOf(b) === -1) aggBtnLogged.push(b);
  }
  function aggBtnPseudoContent(b, which) {
    try {
      return window.getComputedStyle ? window.getComputedStyle(b, which).content : "";
    } catch (e) { return ""; }
  }
  function aggBtnIsArrowContent(c) {
    if (!c || c === "none" || c === "normal") return false;
    return /[≫»>⟩›]/.test(c);
  }
  function aggBtnHasDomArrow(b) {
    if (b.querySelector("svg, img")) return true;
    var walker = document.createTreeWalker(b, NodeFilter.SHOW_TEXT, null);
    var n;
    while ((n = walker.nextNode())) {
      if (/[≫»>⟩›]/.test(n.textContent)) return true;
    }
    return false;
  }
  var aggBtnStyle = null;
  function aggBtnHidePseudo(which) {
    if (!aggBtnStyle) {
      aggBtnStyle = document.createElement("style");
      aggBtnStyle.id = "hg-aggbtn-fix";
      (document.head || document.documentElement).appendChild(aggBtnStyle);
    }
    var rule = "#aggBtn::" + which + "{content:none !important;}";
    if (aggBtnStyle.textContent.indexOf(rule) === -1) aggBtnStyle.textContent += rule;
  }
  function normalizeAggBtn() {
    // id 可能重复（SPA 重建时旧按钮未清）：getElementById 只返回第一个，
    // 其余 #aggBtn 也要归一化，否则重影还在。
    var btns = document.querySelectorAll("#aggBtn");
    for (var bi = 0; bi < btns.length; bi++) normalizeOneAggBtn(btns[bi]);
  }
  function normalizeOneAggBtn(b) {
    // 图标只留一份：同种图标元素（svg/img）出现两次就是重叠的根源，
    // 留第一个、删其余；页面合法切换图标时 innerHTML 本就是单份，
    // 这里是空操作，不干扰切换。
    var icons = b.querySelectorAll("svg, img");
    var seenIcon = {};
    for (var i = 0; i < icons.length; i++) {
      var tag = (icons[i].tagName || "").toLowerCase();
      if (seenIcon[tag]) {
        if (icons[i].parentNode) icons[i].parentNode.removeChild(icons[i]);
      } else {
        seenIcon[tag] = true;
      }
    }
    // 文本图标只留一份：全子树走一遍（不只直接子节点），页面把箭头
    // 包在 span/i 里再写两份时也够得着。单个文本节点里箭头写两遍
    // （"≫≫" / ">>"）时，按节点去重够不着——节点只有一个，先把同种
    // 箭头连写压成一个，再走去重。
    var walker = document.createTreeWalker(b, NodeFilter.SHOW_TEXT, null);
    var textNodes = [];
    var tn;
    while ((tn = walker.nextNode())) textNodes.push(tn);
    textNodes.forEach(function (n) {
      var collapsed = n.textContent.replace(/([≫»>⟩›])\1+/g, "$1");
      if (collapsed !== n.textContent) n.textContent = collapsed;
    });
    // 上报一次按钮现状（只记进插件日志面板，供下次还重影时定位形状）：
    // 外层 HTML、伪元素内容、文字阴影——节点去重与单节点压合都够不着
    // 的形状（伪元素箭头、阴影重影）靠这行区分。
    if (!aggBtnIsLogged(b)) {
      aggBtnMarkLogged(b);
      try {
        var cs0 = window.getComputedStyle ? window.getComputedStyle(b) : null;
        var before0 = aggBtnPseudoContent(b, "::before");
        var after0 = aggBtnPseudoContent(b, "::after");
        post("ext.log", { message: "aggBtn shape: html=" + (b.outerHTML || "").slice(0, 250) + " | before=" + before0 + " after=" + after0 + " shadow=" + (cs0 ? cs0.textShadow : "") }).catch(function () {});
      } catch (e) {}
    }
    // 相同文本节点出现两次只留第一份。
    var seenTx = {};
    textNodes.forEach(function (n) {
      var t = n.textContent.trim();
      if (!t) return;
      if (seenTx[t]) {
        if (n.parentNode) n.parentNode.removeChild(n);
      } else {
        seenTx[t] = true;
      }
    });
    // 图标元素与文本箭头混着写时也只留一份：这按钮合法状态只有一个
    // 图标（小圆钮，没有文字标签），有 svg/img 就留它、文本全清。
    if (b.querySelector("svg, img")) {
      var walker2 = document.createTreeWalker(b, NodeFilter.SHOW_TEXT, null);
      var leftovers = [];
      var tn2;
      while ((tn2 = walker2.nextNode())) leftovers.push(tn2);
      leftovers.forEach(function (n) {
        if (n.textContent.trim() && n.parentNode) n.parentNode.removeChild(n);
      });
    }
    // 伪元素箭头：DOM 文本去重够不着，::before/::after 里写了箭头时，
    // 按钮上会多一份 ≫，看着就是重影。只在另有文本/svg 箭头可留时
    // 才隐藏伪元素（避免按钮变空）；::before 与 ::after 都有箭头时
    // 只留 ::before。
    var beforeArrow = aggBtnIsArrowContent(aggBtnPseudoContent(b, "::before"));
    var afterArrow = aggBtnIsArrowContent(aggBtnPseudoContent(b, "::after"));
    var domArrow = aggBtnHasDomArrow(b);
    if (beforeArrow && afterArrow) {
      aggBtnHidePseudo("after");
    } else if (beforeArrow && domArrow) {
      aggBtnHidePseudo("before");
    } else if (afterArrow && domArrow) {
      aggBtnHidePseudo("after");
    }
    // 文字阴影重影：≫ 带了偏移阴影时看着也是双份，直接清掉。
    var cs = window.getComputedStyle ? window.getComputedStyle(b) : null;
    if (cs && cs.textShadow && cs.textShadow !== "none") {
      b.style.textShadow = "none";
    }
  }
  window.__hgWebHome = {
    setToolbar: function (visible) {
      if (visible === false) {
        if (houseTimer) { clearTimeout(houseTimer); houseTimer = null; }
        houseTab.style.display = "none";
        houseBtn.style.display = "none";
        housePanel.style.display = "none";
      } else {
        houseCollapse();
      }
    },
  };
  function setupAggBtnGuard() {
    // #aggBtn 由页面异步渲染：DOMContentLoaded 时可能还不存在，之后
    // 也可能被 SPA 重新创建。只在元素上挂 observer 会漏掉这两种情况
    //（旧元素被换掉后 observer 随之失效），所以在 document 上观察，
    // 按钮出现、被换掉、内容变化时都归一化一次。归一化是幂等的，
    // 重复跑无害；它只碰 #aggBtn 本身，不动页面其他节点。
    normalizeAggBtn();
    if (typeof MutationObserver === "function" && document.documentElement) {
      var ob = new MutationObserver(function () { normalizeAggBtn(); });
      try { ob.observe(document.documentElement, { childList: true, subtree: true }); } catch (e) {}
    }
  }
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", setupAggBtnGuard);
  } else {
    setupAggBtnGuard();
  }

  try {
    if (window.document && window.document.documentElement) window.document.documentElement.classList.add("fm-native");
    if (window.CustomEvent) window.dispatchEvent(new CustomEvent("fmsdk"));
  } catch (e) {}
})();
