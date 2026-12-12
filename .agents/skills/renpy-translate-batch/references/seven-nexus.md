# Seven Nexus

- 包 ID 为 `seven-nexus`。本机游戏根目录曾为 `D:\Portable\Game\Seven_Nexus`，执行前确认。序章 `script.rpyc` 在 `game/scripts.rpa`。第 N 章归档为 `game/chN_scripts.rpa`，卷内路径为 `chapter_N/day_M.rpyc` 和 `chapter_N/epilogue.rpyc`。对应译文改扩展名为 `.jsonl`。不同章天数不一，按实际清单的章、天数字排序，最后处理本章尾声。
- 原始队列可能先列多章同一天，再进入下一天。全局去重也会把本章用到的短句登记在其他章。不能按上次结束的编号接着写。选择题与分支连续核对，尤其留意两条路线共用的短句。
- `sb` 可表示说话人 Supreme Being，`Return` 可表示脚本动作。仅在确认对玩家展示时翻译。提取器未必收全特殊界面，已有 `0constants.jsonl`、`screens.jsonl` 和角色资料可供核对。

## 延续已有译法

以前文、角色名单和实际语境为准。Grey 的内心独白常带自嘲，紧张时会结巴。Haelo 温和、认真，有时会照字面理解玩笑。Horne 粗鲁爱奚落人，称 Grey 为“项圈小子”，称 Haelo 为“荧光棒”时沿用旧称。Supreme Being 的判词短而冷淡。Elie 在工作与私下场合的语气有别。

| 原文 | 译法 |
| --- | --- |
| Nexus Being / Nexus State | 交界之灵 / 交界态 |
| Nexus Stone / Nexus Ritual | 交界石 / 交界仪式 |
| Mark of the Trials / choker | 试炼之印 / 颈环 |
| Seven Trials / First Trial / Guardians | 七重试炼 / 第一重试炼 / 守护者 |
| Essence / Gate / Purgatory / Earth | 精气 / 审判之门 / 炼狱 / 人间 |
| Sin / Virtue / Lust / Chastity | 罪恶 / 美德 / 色欲 / 贞洁 |

人物原名以 `translations/seven-nexus/protected-names.json` 为准，包括 Haelon 等别称。遇到同形普通词时查相邻台词和现行校验规则，避免将普通词误作角色，别为通过检查随意修改名单。
