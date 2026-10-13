# original vs clone · 克隆评估报告

## 结论
- 原站 URL: https://robinhoodtrenches.com/
- 克隆 URL: http://127.0.0.1:8123/
- 自动推断复杂度: L2
- 复刻模式建议: 视觉复刻 / 内容爆改
- 自动报告边界: 结构、数量、框架、console 可自动比；传入 visual-diff 后可纳入像素差异分。内容残留和法务仍需审计。

## 技术信号
| 项目 | 原站 | 克隆站 |
|---|---|---|
| title | robinhoodtrenches — live fomo.family trader tape | robinhoodtrenches — offline trader tape |
| lang | en | en |
| frameworks | none | none |
| scrollHeight | 5199 | 5525 |
| h1 | none | LIVE TAPE |

## 数量对比
| 指标 | 原站 | 克隆站 | 自动评分 |
|---|---:|---:|---:|
| sections | 0 | 8 | 1/5 |
| links | 828 | 827 | 5/5 |
| images | 0 | 0 | 5/5 |
| video | 0 | 0 | 5/5 |
| canvas | 0 | 0 | 5/5 |
| forms | 0 | 0 | 5/5 |
| buttons | 1 | 13 | 1/5 |
| inputs | 3 | 3 | 5/5 |
| interactive | 832 | 1211 | 3/5 |
| scripts | 2 | 1 | 2/5 |

## 复刻评分
- 源证据: 3/5
- 结构保真: 1/5
- 视觉保真: 2/5
- 动效/交互: 5/5
- 响应式: 4/5
- 功能完整: 4/5
- 内容替换: 需人工看文案残留
- 法务/部署风险: 需人工核查 license / 素材

## Console
- 原站 console errors: 0
- 克隆 console errors: 0
- 原站 page errors: 0
- 克隆 page errors: 0

## 路由覆盖
- 原站路由: 1
- 克隆路由: 1
- 覆盖率: 100%
- 原站 route map: RECON/routes/original-route-map.json
- 克隆 route map: RECON/routes-clone/clone-route-map.json
- 缺失路由: 无
- 额外路由: 无


## 交互覆盖
- 原站可见交互目标: 80
- 克隆可见交互目标: 80
- 原站 canvas 目标: 0
- 克隆 canvas 目标: 0
- 原站 changed actions: 8/8
- 克隆 changed actions: 16/16
- 原站 interaction probe: RECON/interactions/original-interactions.json
- 克隆 interaction probe: RECON/interactions-clone/clone-interactions.json
- 判断: 交互数量信号不一致，需要检查缺失状态或过度实现。


## 截图证据
- 原站侦察: RECON/original-recon.json
- 克隆侦察: RECON/clone-recon.json
- 像素差异: RECON/visual-diff-1440.json
- 像素差异率: 0.2667967571644042
- 原站截图: screenshots/original-1440.png, screenshots/original-768.png, screenshots/original-390.png
- 克隆截图: screenshots/clone-1440.png, screenshots/clone-768.png, screenshots/clone-390.png

## 已知缺口
- 未传入 visual-diff 时，视觉保真需要打开截图人工确认。
- 法务、素材授权、品牌替换完整度需要人工核查。

## Manual interpretation

- The automatic structure score is artificially low because the clone adds semantic `section`, heading, and real `button` elements while the reference uses generic `div`/`span` click targets. The visible module order and table schemas match; see `NOTES.md` for the evidence-backed manual score.
- The 26.68% pixel difference includes continuously changing live rows, explicit offline labels, and a 326px full-page height difference. Side-by-side 1440px inspection shows the same terminal palette, type scale, row density, highlighted fills, and four-section rhythm.
- The clone intentionally contains the original dashboard brand and captured public data only for local reference fidelity. Public deployment remains blocked on permission/rebranding and fixture replacement.
