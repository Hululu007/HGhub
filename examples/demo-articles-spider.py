# Python 图文演示蜘蛛：最小可跑的 TVBox 图文源，供红苹果影视 Python 图文支持演示与测试。
#
# 导入方式：插件中心 → 导入与订阅 → 选择插件文件（挑本文件）或粘贴代码。
# 内容全部是写死的演示数据，不接任何真站；封面与漫画图用 picsum.photos
# 占位图服务（仅作图片占位，不是内容来源）。
#
# 三种形态各两条（列表每页 3 条，共 2 页）：
# - 文章式图文（art-*）：详情是图字混排的 HTML（content_html）；
# - 漫画/写真（comic-*）：详情是一串图（images），宿主按顺序排成 <img>；
# - 小说（novel-*）：详情是分段纯文本（content_text）。
# 其中 novel-night 还是一本书（has_children）：点开按 parent 列 5 章，
# 再点章节看正文，演示书→目录→正文三级。
#
# 注意：本源只有图文方法、没有视频方法（detailContent / playerContent），
# 仍可正常初始化——图文对 articleList + articleDetail 与视频对等效。
#
# 兼容说明：继承 base.spider.Spider（宿主在解释器启动时注入）；不依赖
# 任何第三方包（只用标准库），所以即使 site-packages 不全也能加载。
try:
    from base.spider import Spider as BaseSpider
except ImportError:
    # 在宿主之外（例如本地直接跑）没有 base 包时，用空基类兜底，
    # 让文件仍可被 import 与静态扫描。
    class BaseSpider:  # noqa: D101
        pass


def _pic(seed, w=600, h=400):
    return "https://picsum.photos/seed/%s/%d/%d" % (seed, w, h)


_ITEMS = [
    {
        "vod_id": "art-city",
        "vod_name": "城市夜读：灯火里的旧书摊",
        "vod_pic": _pic("art-city"),
        "vod_content": "一篇图字混排的文章：夜市旧书摊的三张照片与一段手记。",
        "vod_class": "文章",
        "content_html": (
            "<p>夜市收摊前，旧书摊的灯还亮着。摊主说，这些书都是从各家阁楼上收来的。</p>"
            "<img src=\"%s\">"
            "<p>翻开一本 1987 年的画册，扉页上有人用钢笔写了一行字：赠阿玲，愿你走得远。</p>"
            "<img src=\"%s\">"
            "<p>书摊不大，但每个路过的人都会慢下来。这大概就是纸书最后的体面。</p>"
        )
        % (_pic("art-city-1"), _pic("art-city-2")),
    },
    {
        "vod_id": "comic-island",
        "vod_name": "演示写真 · 海岛假日",
        "vod_pic": _pic("comic-island"),
        "vod_content": "一章 4 张图的写真集，上下滑动看图。",
        "vod_class": "写真",
        "images": [_pic("comic-island-%d" % i, 800, 1000) for i in range(1, 5)],
    },
    {
        "vod_id": "novel-night",
        "vod_name": "演示小说 · 夜航",
        "vod_pic": _pic("novel-night"),
        "vod_content": "第一章：夜航。纯文字小说，点进书看章节列表，再点章节看正文。",
        "vod_class": "小说",
        # 三级小说演示：这是一本书（has_children），点开列章节，不直接进正文。
        "has_children": True,
        "content_text": (
            "第一章 夜航\n\n"
            "船在午夜过江，江面没有灯，只有水声。\n\n"
            "老周站在船头抽烟，烟头的红点一明一灭，像江上另一盏航标。\n\n"
            "“还有三个小时。”他说，“天亮之前，我们必须靠岸。”\n\n"
            "没有人接话。船舱里的人都睡了，只有机器还在响，一声，又一声。"
        ),
    },
    {
        "vod_id": "art-tea",
        "vod_name": "一盏茶的功夫：手冲入门",
        "vod_pic": _pic("art-tea"),
        "vod_content": "一篇图字混排的文章：手冲咖啡的三个关键步骤。",
        "vod_class": "文章",
        "content_html": (
            "<p>手冲只有三件事：水温、研磨、手法。先把这三件做对，再谈风味。</p>"
            "<img src=\"%s\">"
            "<p>水温 92 度上下，研磨比白砂糖略粗。闷蒸 30 秒，等咖啡粉全部胀开再注水。</p>"
        )
        % _pic("art-tea-1"),
    },
    {
        "vod_id": "comic-cat",
        "vod_name": "演示漫画 · 巷口的猫",
        "vod_pic": _pic("comic-cat"),
        "vod_content": "一章 3 张图的短漫画，上下滑动看图。",
        "vod_class": "漫画",
        "images": [_pic("comic-cat-%d" % i, 800, 1000) for i in range(1, 4)],
    },
    {
        "vod_id": "novel-rain",
        "vod_name": "演示小说 · 雨天书店",
        "vod_pic": _pic("novel-rain"),
        "vod_content": "第一章：雨天书店。纯文字小说，点进章节看正文。",
        "vod_class": "小说",
        "content_text": (
            "第一章 雨天书店\n\n"
            "雨从早上就开始下，书店的门虚掩着，风铃偶尔响一声。\n\n"
            "阿雨把最后一排书理好，抬头看见门口站着一个人，浑身湿透，手里攥着一把断了骨的伞。\n\n"
            "“进来躲躲雨吧。”她说。\n\n"
            "那人点点头，站在门口不敢往里走，怕把水带进店里。"
        ),
    },
]

_PAGE_SIZE = 3

# 三级小说演示：《夜航》是一本书（has_children），点开按 parent 列章节；
# 章节 id 用 "书id@@章id@@章名" 的拼法，与真实小说源的章节引用一致。
_NOVEL_NIGHT_CHAPTERS = [
    {
        "vod_id": "novel-night@@c1@@第一章 夜航",
        "vod_name": "第一章 夜航",
        "vod_content": "船在午夜过江。",
        "content_text": "第一章 夜航\n\n船在午夜过江，江面没有灯，只有水声。",
    },
    {
        "vod_id": "novel-night@@c2@@第二章 烟头",
        "vod_name": "第二章 烟头",
        "vod_content": "老周站在船头抽烟。",
        "content_text": "第二章 烟头\n\n老周站在船头抽烟，烟头的红点一明一灭。",
    },
    {
        "vod_id": "novel-night@@c3@@第三章 靠岸",
        "vod_name": "第三章 靠岸",
        "vod_content": "天亮之前，必须靠岸。",
        "content_text": "第三章 靠岸\n\n“还有三个小时。”他说，“天亮之前，我们必须靠岸。”",
    },
    {
        "vod_id": "novel-night@@c4@@第四章 机声",
        "vod_name": "第四章 机声",
        "vod_content": "船舱里的人都睡了。",
        "content_text": "第四章 机声\n\n没有人接话。船舱里的人都睡了，只有机器还在响。",
    },
    {
        "vod_id": "novel-night@@c5@@第五章 天亮",
        "vod_name": "第五章 天亮",
        "vod_content": "一声，又一声。",
        "content_text": "第五章 天亮\n\n机器还在响，一声，又一声。天快亮了。",
    },
]


class Spider(BaseSpider):
    def getName(self):
        return "Python 图文演示源"

    def getDependence(self):
        return []

    def init(self, extend=""):
        pass

    def articleList(self, pg, parent=""):
        if parent:
            # 子列表：只认演示书 novel-night，其他 parent 返回空页。
            chapters = _NOVEL_NIGHT_CHAPTERS if parent == "novel-night" else []
            page = int(pg)
            pagecount = max(1, (len(chapters) + _PAGE_SIZE - 1) // _PAGE_SIZE)
            start = (page - 1) * _PAGE_SIZE
            items = chapters[start : start + _PAGE_SIZE] if 1 <= page <= pagecount else []
            return {
                "list": items,
                "page": page,
                "pagecount": pagecount,
                "limit": _PAGE_SIZE,
                "total": len(chapters),
            }
        page = int(pg)
        pagecount = (len(_ITEMS) + _PAGE_SIZE - 1) // _PAGE_SIZE
        start = (page - 1) * _PAGE_SIZE
        items = _ITEMS[start : start + _PAGE_SIZE] if 1 <= page <= pagecount else []
        return {
            "list": items,
            "page": page,
            "pagecount": pagecount,
            "limit": _PAGE_SIZE,
            "total": len(_ITEMS),
        }

    def articleDetail(self, ids):
        wanted = ids[0] if ids else ""
        for item in _ITEMS + _NOVEL_NIGHT_CHAPTERS:
            if item["vod_id"] == wanted:
                return {"list": [item]}
        return {"list": []}

    def destroy(self):
        pass
