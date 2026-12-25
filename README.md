# Rust 小狼毫（Weasel for Rust）

[![版本](https://img.shields.io/github/v/release/jonathannzhao/weasel-for-rust?label=%E7%89%88%E6%9C%AC)](https://github.com/jonathannzhao/weasel-for-rust/releases/latest)
[![CI](https://github.com/jonathannzhao/weasel-for-rust/actions/workflows/ci.yml/badge.svg)](https://github.com/jonathannzhao/weasel-for-rust/actions/workflows/ci.yml)
[![许可证 GPL-3.0](https://img.shields.io/badge/%E8%AE%B8%E5%8F%AF%E8%AF%81-GPL--3.0-blue)](LICENSE)

用 Rust 重写的 Windows 开源中文输入法，承袭 Rime 架构与全部输入方案，内核提速 **69 倍**，并内置纯本地上下文神经选词。

Windows 7 SP1 / 10 / 11 (x64) · 纯本地运算 · 零遥测 · 基于 Rime 小狼毫

Weasel for Rust is an open-source Chinese input method (IME) for Windows, a Rust rewrite of Rime's Weasel and librime.

**[主页](https://jonathannzhao.github.io/weasel-for-rust/)** · **[下载](https://github.com/jonathannzhao/weasel-for-rust/releases/latest)**

[![真机候选窗对比：上下文选词、拼写纠错、中英混输、文本学习](docs/images/demo.gif)](https://jonathannzhao.github.io/weasel-for-rust/)

## 四项核心提升，一目了然

[![原生引擎速度快 69 倍；短语一次全对 53.4% 到 78.3%；误击一个字母仍命中 12.9% 到 71.6%；学习文本后前两字出完整术语 0 到 77.6%](docs/images/compare.png)](https://jonathannzhao.github.io/weasel-for-rust/)

Windows 11（i7-12700H）真机实测 · 公开语料评测

| 全键 10 ms 以内 | 纯本地零上传 | 无缝兼容迁移 | 算法驱动提效 |
|---|---|---|---|
| 神经选词方案中位延迟 0.2 ms、P99 仅 1.6 ms、最慢 5.4 ms，输入响应流畅无滞后。 | 模型推理与词频学习全部在本地 CPU 完成，零遥测，密码框与无痕窗口自动暂停学习。 | 首次安装自动迁入原版小狼毫的配置、皮肤与词典，原文件保持只读，可与原版共存。 | 消融评测表明，仅替换词库几乎不提分，准确率跃升来自上下文神经解码与纠错算法。 |

## 特性与算法改进一览

| 特性 | 核心算法与实现改进 | 实测效果 |
|---|---|---|
| **原生引擎提速** | 以增量音节图与前缀自动机缓存取代逐键全串重算；用户词库改用内存映射快照加追加日志；自研线程本地小对象内存池（40 ns → 2 ns）。 | 空词库 **69×**、125 万词库 **131×**；156 万键 0 差异 |
| **上下文神经选词** | 2000 万参数模型（Voltline 2026）经 GPTQ INT8 量化（Frantar et al. 2022）至 30.4 MB（FP32 首选一致 99.29%），配五档手写向量核（AVX-VNNI / AVX-512 VNNI / AVX2 / SSE4.1）、前缀树 KV 缓存与 5 ms 熔断束搜索，只在读音相符的字里选（Tan et al. 2022）。 | 短语首选 **53.4% → 78.3%**，单字翻页降 **75%** |
| **自适应拼写纠错** | 将漏击、多击、错键、颠倒编辑图与语言模型联合打分（Zheng, Li, and Sun 2011），融合键位距离（Zheng et al. 2011）、按键间隔时序（Dhakal et al. 2018）及分层贝叶斯个人误击自适应。 | 单字母误击 **12.9% → 71.6%**；洁净误触发仅 0.09% |
| **中英免切换混输** | 4.9 万英文词表（Penedo et al. 2025）与个人英文词直接参与同一束搜索竞争，未登录英文词由字符三元模型平滑打分。 | 混输短语 **17.5% → 50.4%**，纯中文无回退 |
| **现有文本快速学习** | 读取手边的 Word、PDF、Markdown、LaTeX、TXT、PPT、电子书等文档，通过 6 字 Witten-Bell 回退统计（Witten and Bell 1991）与主题门控动态插值，无需重训模型即可学习个人表述与术语。 | 前两字出术语 **0% → 77.6%**；术语简拼 **95.5%** |

<details>
<summary><b>完整评测数据（7 场景速度明细 / 词库与算法消融 / 128 篇长文评测）</b></summary>

| 引擎单键耗时（朙月拼音·空词库，µs） | 小狼毫 0.17.4 | 小狼毫 0.18.0 | Rust 小狼毫 | 较 0.18.0 提速 |
|---|---:|---:|---:|---:|
| 单字 / 短词 | 80 / 94 | 62 / 93 | **2.3 / 2.8** | 26× / 33× |
| 句子 / 长句 | 377 / 1132 | 298 / 864 | **5.4 / 10.3** | 55× / 84× |
| 首字母简拼 / 退格改字 | 344 / 152 | 235 / 140 | **4.5 / 3.6** | 53× / 39× |
| **全键均值（最慢单键）** | 566 (7.3 ms) | 440 (5.9 ms) | **6.4 (0.18 ms)** | **69×** |
| **125 万个人词库均值（最慢）** | 1852 (32 ms) | 791 (9 ms) | **6.0 (<0.2 ms)** | **131×** |

| 公开语料准确率与消融对照（空词库，每键限时 5 ms） | 朙月拼音 | 仅换万象词库 | AI 拼音方案 | 变化 |
|---|---:|---:|---:|---:|
| 日常对话·词语 / 单字首选命中 | 85.6% / 59.5% | 85.1% / 59.5% | **92.2% / 84.3%** | +6.6 / +24.8 pp |
| 日常对话·短语整句 / 首字母简拼 | 53.4% / 36.5% | 59.1% / 35.8% | **78.3% / 60.6%** | +24.9 / +24.1 pp |
| 日常对话·短语 / 单字翻页率（越低越好） | 18.3% / 9.5% | 16.0% / 9.0% | **6.5% / 2.4%** | -64% / -75% |
| 单字母误击·词语 / 短语首选命中 | 12.9% / 4.4% | — | **71.6% / 65.1%** | +58.7 / +60.7 pp |
| 中英混输·逐词 / 整短语首选命中 | 68.9% / 17.5% | — | **84.7% / 50.4%** | +15.8 / +32.9 pp |
| 128 篇长文学习·术语全拼 / 闲聊回归 | 91.6% / 81.1% | — | **99.9% / 80.8%** | +8.3 / -0.3 pp |

</details>

## 设置窗口

[![设置窗口的外观一页：候选窗的样子、颜色、字号和字体，点一下马上生效](docs/images/settings.png)](docs/images/settings.png)

外观、输入、学习、AI、备份，一共五页。右键点任务栏上的图标，选“设置”打开。鼠标停在哪里，哪里就有说明。

## 安装

1. 在[发布页](https://github.com/jonathannzhao/weasel-for-rust/releases/latest)下载 `weasel-for-rust-0.2.3-x64.zip`，解压。
2. 运行 `WeaselRsSetup.exe`。
3. 按 Win+空格，换到“Rust 小狼毫”。

目前只在一台 Windows 11 电脑上用过。从源码编译见 [INSTALL.md](INSTALL.md)，更新记录见 [CHANGELOG.md](CHANGELOG.md)。

## 已知限制

* 尚未移植官方附带的 Lua 脚本插件（`librime-lua`）与词语联想插件（`librime-predict`）。
* 上下文 AI 拼音方案目前仅支持全拼；双拼、五笔、仓颉等原有方案沿用高速原生引擎。
* 支持 64 位 Windows 7 SP1 / 10 / 11（扫描版 PDF 的文字识别仅限 Windows 10 / 11；目前仅在 Windows 11 实机与 Windows 7 兼容环境验证，欢迎反馈实机问题）；暂未提供 ARM64 版本（已列入后续计划）。

## 问题与反馈

发现毛病请到 [Issues](https://github.com/jonathannzhao/weasel-for-rust/issues) 报告，欢迎提交 [Pull Request](https://github.com/jonathannzhao/weasel-for-rust/pulls)。

## 致谢

本项目并非 Rime 官方发行版，亦与社区其他 `weasel-rs` 项目无关。谨向以下上游开源项目与贡献者致谢：

* [RIME Weasel](https://github.com/rime/weasel)（0.18.0，GPL-3.0）与 [librime](https://github.com/rime/librime)（1.19.0，BSD-3-Clause）— 佛振及全体 Rime 开发者，提供架构设计、交互规范与输入方案生态（RIME Developers 2026）。
* [Voltline/vimeml-tiny-zh-v1](https://huggingface.co/Voltline/vimeml-tiny-zh-v1)（GPL-3.0-or-later）— 提供本地 20M 参数中文语言模型权重（本项目未重新训练，仅做 INT8 量化与本地推理实现）。
* [万象拼音词库](https://github.com/amzxyz/rime-wanxiang-data)（amzxyz，CC BY 4.0）— 提供简体拼音词典数据（去声调适配）（amzxyz 2026）。
* [FineWeb2](https://huggingface.co/datasets/HuggingFaceFW/fineweb-2)（ODC-By 1.0）及 LCCC / KdConv / Tatoeba — 提供英文词频统计与公开评测语料。

## 许可证

本项目整体遵循 **GNU General Public License v3.0 (GPL-3.0)** 发布（与上游 RIME Weasel 保持一致）；其中衍生自 `librime` 的核心引擎模块沿用 **BSD-3-Clause** 许可证。完整许可证原文及第三方版权声明见 [`LICENSE`](LICENSE) 与 [`licenses/`](licenses) 目录。

Copyright © 2026 jonathannzhao. Derived from RIME Weasel & librime (Copyright © RIME Developers).

## 署名

jonathannzhao 提出要求并验收。代码由 AI 模型写成。

* 0.1.0 由 Claude Opus 5.6（claude-opus-5-6）写成，其中两个模块由 Claude Sonnet 5.6（claude-sonnet-5-6）写成，共用约 12 亿 7978 万 token，其中输出约 1010 万。
* 0.2.2 由 Claude Opus 5.6 写成，其中读文档、读 PDF、学习提速、选词提速四部分由 DeepSeek V4.1 Flash（deepseek-v4.1-flash:1017）写成，又用约 4 亿 8500 万 token，其中 DeepSeek 约 3 亿 7200 万。

## 参考文献

amzxyz. 2026. rime-wanxiang-data. https://github.com/amzxyz/rime-wanxiang-data. Accessed: 2026-12-24.

Dhakal, V.; Feit, A. M.; Kristensson, P. O.; and Oulasvirta, A. 2018. Observations on Typing from 136 Million Keystrokes. In *Proceedings of CHI 2018*, 1–12. ACM.

Frantar, E.; Ashkboos, S.; Hoefler, T.; and Alistarh, D. 2022. GPTQ: Accurate Post-Training Quantization for Generative Pre-trained Transformers. arXiv:2210.17323.

Penedo, G.; Kydlíček, H.; Sabolčec, V.; Messmer, B.; Foroutan, N.; Kargaran, A. H.; Raffel, C.; Jaggi, M.; Von Werra, L.; and Wolf, T. 2025. FineWeb2: One Pipeline to Scale Them All – Adapting Pre-Training Data Processing to Every Language. arXiv:2506.20920.

RIME Developers. 2026. Weasel 0.18.0 and librime 1.19.0. https://github.com/rime. Accessed: 2026-12-24.

Tan, M.; Dai, Y.; Tang, D.; Feng, Z.; Huang, G.; Jiang, J.; Li, J.; and Shi, S. 2022. Exploring and Adapting Chinese GPT to Pinyin Input Method. In *Proceedings of ACL 2022*, 1899–1909. Association for Computational Linguistics.

Voltline. 2026. vimeml-tiny-zh-v1. https://huggingface.co/Voltline/vimeml-tiny-zh-v1. Accessed: 2026-12-24.

Witten, I. H.; and Bell, T. C. 1991. The Zero-Frequency Problem: Estimating the Probabilities of Novel Events in Adaptive Text Compression. *IEEE Transactions on Information Theory*, 37(4): 1085–1094.

Zheng, Y.; Li, C.; and Sun, M. 2011. CHIME: An Efficient Error-Tolerant Chinese Pinyin Input Method. In *Proceedings of IJCAI 2011*, 2551–2556. AAAI Press.

Zheng, Y.; Xie, L.; Liu, Z.; Sun, M.; Zhang, Y.; and Ru, L. 2011. Why Press Backspace? Understanding User Input Behaviors in Chinese Pinyin Input Method. In *Proceedings of ACL 2011*, 485–490. Association for Computational Linguistics.
