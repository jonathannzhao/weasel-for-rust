# 编译和测试

## 在 Windows 上编译

装好 [Rust](https://rustup.rs) 和 Visual Studio 2022 生成工具（勾上“使用 C++ 的桌面开发”），然后：

```
rustup target add i686-pc-windows-msvc
cargo build --release -p weasel-server -p weasel-deployer -p weasel-setup
cd crates/weasel-tsf
cargo build --profile tsf --target x86_64-pc-windows-msvc
cargo build --profile tsf --target i686-pc-windows-msvc
```

得到算法服务 `WeaselRsServer.exe`、设定程序 `WeaselRsDeployer.exe`、安装程序 `WeaselRsSetup.exe`，和两份文字服务 `weasel_tsf.dll`。
每一个能打字的程序里都会装进一份文字服务，32 位的程序要 32 位的那一份。

安装包还要词库、小网络和官方的方案，用下面的 `tools/package.sh` 打，那个脚本要在 Linux 上跑。

## 在 Linux 上交叉编译

平常开发用的是这一条：在 Linux 上编出 Windows 程序，用 Wine 跑测试，也能跟官方引擎逐键比。`tools/cross.sh` 开头写着要装什么。

```
export MSVC_LIBS=<放着 x64 和 x86 两个文件夹的地方>
source tools/cross.sh
# 取词库、模型、官方程序和官方源码，都验校验和
bash tools/fetch.sh
cargo test --release --workspace
```

| 命令 | 做什么 |
|---|---|
| `bash tests/parity/typing.sh 1 120` | 模拟一个人随机打字、选字、改字，跟官方 `rime.dll` 逐键比，应是 0 different |
| `bash tests/parity/scenarios.sh` | 先打什么后打什么，该学会的学会没有 |
| `bash tests/parity/fuzz.sh 25 1` | AI 拼音随机乱打 25 秒 |
| `bash tools/fetch.sh older`，再 `DIST=1 bash tests/parity/speed.sh` | 官方两个版本和这里的每键耗时，经过 Wine |
| `bash tools/package.sh` | 打安装包，`work/package` 和发布用的 zip |
| `bash tools/whole.sh` | 在 Wine 里装好官方版，再装我们的，部署、打字、升级、卸载，29 步 |

## 同官方引擎比

主页上说的 156 万个键是随机的输入，候选同官方 `rime.dll` 1.19.0 逐个比。六个拼音和注音方案另外各打 10,795 步，连选字、翻页、改字、上屏一起比。
雾凇拼音拿掉 Lua 脚本以后也比过。都没有一处不同。

官方程序附带的两个插件没有移植，一个运行方案里的 Lua 脚本，一个在打完一个词以后猜下一个词。

有一处是故意不同的。官方从 1.18 起，会把大约九万次上屏都没再用到的词藏起来，这里不藏。想要官方的做法，在 `default.custom.yaml` 里写
`user_dict/discard_aged: true`。

## 量速度

主页上的速度出自这张表。在一台 Windows 11 电脑（i7-12700H）上直接量，没有经过 Wine。用户词典从空的开始，三个引擎按同样的键，
轮流各量三遍。数是引擎处理一个键平均用的微秒，方案是朙月拼音·简化字。

| 打的内容 | 小狼毫 0.17.4（librime 1.13.1） | 小狼毫 0.18.0（librime 1.19.0） | Rust 小狼毫 | 同 0.18.0 比 |
|---|---:|---:|---:|---:|
| 单字 | 80 | 62 | 2.3 | 26 倍 |
| 短词 | 94 | 93 | 2.8 | 33 倍 |
| 句子 | 377 | 298 | 5.4 | 55 倍 |
| 长句 | 1132 | 864 | 10.3 | 84 倍 |
| 只打首字母 | 344 | 235 | 4.5 | 53 倍 |
| 退格改字 | 152 | 140 | 3.6 | 39 倍 |
| 全部按键 | 566 | 440 | 6.4 | 69 倍 |

最慢的一个键，三个引擎依次用了 7.3、5.9 和 0.18 毫秒。

换成一本有 125 万条记录的用户词典，全部按键平均依次是 1852、791 和 6.0 微秒，最慢的一个键依次是 32、9 和不到 0.2 毫秒。那本词典是私人的，不公开。

AI 拼音每个键还要运行神经网络，不能套用这张表的倍数。同一台电脑上打 404 个公开的短语，一共 7658 个键，量三遍，一半的键不到 0.2 毫秒，
100 个键里有 99 个不到 1.6 毫秒，最慢的用了 5.4 毫秒。慢的电脑上没有量过。

自己量的时候，把 `tools/oracle` 编出来的 `oracle.exe` 和三个引擎的 `rime.dll` 拷到 Windows 上，轮流跑
`oracle.exe bench --dll <引擎> --shared <data 文件夹> --user <用户文件夹> --keys tests/keys/bench.tsv --repeat <遍数>`。

## 考选词

`tools/typing-exam` 拿一段文字当题：替人一个键一个键打出来，看第一个候选对不对、要不要翻页，选过一次以后记住没有。

题库没有放进来，因为是从别人的话里取的：公开的日常对话 6 万字取自 LCCC、KdConv 和 Tatoeba，长文章取自 FineWeb 2 中文部分的测试集，
汉字不少于 6000 个的那些。拿自己的文字也能出题，一行一段：

```
# 取给文字注音的词典：雾凇拼音的词库和结巴分词的词表
bash tools/fetch.sh exam
export CARGO_BUILD_TARGET=x86_64-unknown-linux-gnu
cargo run --release -p typing-exam -- bank --dicts models/dicts --out models/exam/public.tsv mine=my_text.txt
```

| 命令 | 做什么 |
|---|---|
| `bash tests/parity/choice.sh 12000` | 朙月拼音、只换词库、AI 拼音，同一套题。主页上“日常对话”那几行 |
| `ENGLISH=<夹着英文的句子出的题> bash tests/parity/versus.sh 2500` | 朙月拼音和AI 拼音，每次都打错一个字母，和夹着英文的句子。主页上“单字母误击”和“中英混输”两行。随包的英文词表就是在 FineWeb 2 这些网页里数的，别拿同一批网页出题，成绩会虚高 |
| `KIND=mixed BUDGETS=5 SEEDS="1 2 3" bash tests/parity/limits.sh 2500 "off=translator/choice/slips/most: 0" "on="` | 每个短语打错一个字母，不猜和猜；前面加 `HABIT=a` 就是每个词 |
| `bash tests/parity/documents.sh make`，再 `bash tests/parity/documents.sh run final --ways none,text` | 前六成给它学，后四成拿来考 |

最后一项一个键一个键地打，每键限 5 毫秒，128 篇要二十分钟左右；后面加 `--at-once yes`，前面加 `BUDGET=1000`，快得多，成绩差不到一个百分点。
长文章放在 `models/exam/raw/long.tune.tsv` 和 `long.final.tsv`，前一份用来定设置，后一份只考一次。一行一篇，前面是一个编号和一个制表符，
文章里的换行写成 `\n`。

## 主页和 README 里的图

主页是 `docs/index.html`，一个文件，不用装别的，用浏览器打开就能看。README 里的两张图是它的截图。

## 从哪里看起

| 目录 | 内容 |
|---|---|
| `crates/rime-core` `rime-dict` `rime-config` `rime-opencc` `rime-userdb-io` `rime-levers` | 引擎，先读 [ENGINE.md](docs/ENGINE.md) |
| `crates/word-choice` | AI 拼音怎样选词、怎样猜错字、怎样从文章里学 |
| `crates/ime-lm` | 小网络的推理，来历见 [MODEL.md](crates/ime-lm/MODEL.md) |
| `crates/weasel-tsf` `weasel-ui` `weasel-ipc` `weasel-server` | 文字服务、候选窗、管道、算法服务 |
| `crates/win7-compat` | Windows 7 SP1 运行时按需分派导入垫片（Windows 10 / 11 零开销直通） |
| `crates/doc-text` | 读 Word、PDF、LaTeX 这些文档里的字 |
| `crates/weasel-deployer` `weasel-setup` | 设置窗口、部署、安装、把官方版的数据迁过来 |
| `schemas/smart_pinyin` | 方案，每个设置的意思写在里面的 README |
| `crates/rime-capi` | 按官方的 C 接口包一层 `rime.dll`，给测试用 |
| `tools/oracle` | 驱动官方引擎，录下它对每个键的反应 |
