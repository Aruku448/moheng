# 墨衡 · Moheng

中文与数学公式混排阅读器原型。需要 Rust 2024 工具链、Linux 图形会话、可用的 wgpu 后端和中文字体。建议安装 Noto CJK。

```bash
cargo run --release -- "$HOME/文档/分析2.md"
cargo test --release
```

滚轮、方向键和 j/k 滚动，PageUp / PageDown 翻页，Home / End 跳转，r 重新读取文件，q 或 Esc 退出。仅阅读，不写回文档。

## 绘制路径

- 自定义 Markdown 子集解析器处理标题、列表、代码、表格、引用和美元符号公式。
- RaTeX 0.1.15 生成公式显示列表。行内公式使用基线上方高度及下方深度参与行高计算。
- fontdb 查找本机字体，ab_glyph 生成字形覆盖率，tiny-skia 生成公式位图。atlas.rs 将两者装入每页 2048 × 2048 的 RGBA8 图集，每页约 16 MiB。宽度或高度超过 2046 像素的位图会缩小后装入。
- scene.rs 生成文档坐标系的矩形、字形、公式实例。batch.rs 上传图集和实例缓冲，WGSL 着色器用六个顶点生成每个矩形。滚动只写入 96 字节的视口和滚动条参数，每帧一次实例化绘制。
- 当前按整篇文档生成实例，GPU 裁剪视口外内容。初次加载、重载、宽度或显示缩放变化时会重建图集和批次。超长文档的加载时间、显存和顶点处理成本仍会增长。

旧版源码和原始程序保留在 baseline/。可用 baseline/moheng 和 target/release/moheng 分别打开相同文件。

尚未实现 Mermaid 图、完整 CommonMark、复杂文字塑形和编辑。极长公式和代码可能超出栏宽。公式缓存按字号与颜色区分，暂未设置全局内存预算。

对照基准使用 CARGO_PROFILE_RELEASE_OPT_LEVEL=1、CARGO_PROFILE_RELEASE_LTO=false、CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16。运行 cargo build --release 即可按 Cargo 默认 release 参数重建。

## 2026-12-25 本机实测

Ryzen 7 5700X3D、RX 7800 XT，1440×960 虚拟 Sway 桌面，kairo 听读文档。新旧版各六轮，每轮交换启动顺序，预热后发送 24 次滚轮输入，间隔 70 ms，额外等待 320 ms。进程 CPU 时钟以单核 100% 计，不含合成器。旧版和新版中位数分别为 12.695% 和 0.319%，显存计数为 62.8 与 78.8 MiB。该测试没有测量真实高刷新率显示器的帧率。
