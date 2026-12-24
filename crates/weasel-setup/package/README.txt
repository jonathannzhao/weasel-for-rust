Rust 小狼毫
===========

用 Rust 重写的小狼毫输入法，可以和官方小狼毫装在同一台电脑上。
源代码和说明在 https://github.com/jonathannzhao/weasel-for-rust

安装
  运行 WeaselRsSetup.exe。
  第一次安装时，官方小狼毫的设定、方案和用户词典会复制一份过来，官方那边的文件不改动。
  以后想把官方那边新学的词再并进来，运行 WeaselRsSetup.exe /migrate 。

方案
  默认是“神经拼音”，它按前文选字，并记住你的选择。按 F4 换别的方案，原来用的都还在。

从文章里学
  右键点语言栏上的图标，选“从文章里学”，把你写过的文章加进来，里面的词和术语以后好打。只认纯文本。

卸载
  开始菜单里的“卸载 Rust 小狼毫”，或 Windows 设置里的“应用”。用户文件夹会保留。

用户文件夹  %APPDATA%\RimeRS
日志        %TEMP%\rime.weasel-rs

许可证
  程序以 GPL-3.0 发布，全文在 LICENSE.txt；引擎、词典、模型和所用程序库的许可证在 licenses 文件夹。
  源代码在上面的网址。这是个人做的项目，和 Rime 官方没有关系。
