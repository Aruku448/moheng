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
- fontdb 查找本机字体，ab_glyph 和 tiny-skia 在 CPU 上生成字形及公式位图。布局和字形缓存供滚动复用。
- wgpu 将可见页上传为纹理并显示。滚动时仍需 CPU 重绘视口并上传整幅纹理。

尚未实现 Mermaid 图、完整 CommonMark、复杂文字塑形和编辑。极长公式和代码可能超出栏宽。公式缓存按字号与颜色区分，暂未设置全局内存预算。

对照基准使用 CARGO_PROFILE_RELEASE_OPT_LEVEL=1、CARGO_PROFILE_RELEASE_LTO=false、CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16。运行 cargo build --release 即可按 Cargo 默认 release 参数重建。
