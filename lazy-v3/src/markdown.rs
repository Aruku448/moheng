//! Focused Markdown AST parser with inline & display LaTeX math support.

#[derive(Debug, Clone)]
pub struct Document {
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone)]
pub enum Block {
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    Paragraph {
        inlines: Vec<Inline>,
    },
    DisplayMath {
        latex: String,
    },
    CodeBlock {
        lang: String,
        code: String,
    },
    BlockQuote {
        blocks: Vec<Block>,
    },
    ListItem {
        depth: usize,
        marker: String,
        inlines: Vec<Inline>,
    },
    Table {
        headers: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
    HorizontalRule,
}

#[derive(Debug, Clone)]
pub enum Inline {
    Text(String),
    Bold(Vec<Inline>),
    Italic(Vec<Inline>),
    Code(String),
    Math(String),
    Link { text: String, _url: String },
}

pub fn parse_markdown(input: &str) -> Document {
    let lines: Vec<&str> = input.lines().collect();
    let blocks = parse_blocks(&lines);
    Document { blocks }
}

fn parse_blocks(lines: &[&str]) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let raw = lines[i];
        let trimmed = raw.trim();

        // Skip blank lines.
        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block (``` or ~~~).
        if let Some(fence_len) = fence_marker(trimmed) {
            let fence_ch = trimmed.chars().next().unwrap();
            let lang = trimmed[fence_len..].trim().to_string();
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if t.len() >= fence_len
                    && t.chars().all(|c| c == fence_ch)
                    && t.starts_with(&fence_ch.to_string().repeat(fence_len))
                {
                    i += 1;
                    break;
                }
                code_lines.push(lines[i]);
                i += 1;
            }
            blocks.push(Block::CodeBlock {
                lang,
                code: code_lines.join("\n"),
            });
            continue;
        }

        // Display math block: $$ ... $$
        if let Some(after_open) = trimmed.strip_prefix("$$") {
            if let Some(inner) = after_open.strip_suffix("$$") {
                if !inner.trim().is_empty() {
                    blocks.push(Block::DisplayMath {
                        latex: inner.trim().to_string(),
                    });
                    i += 1;
                    continue;
                }
            }
            let mut math_lines = Vec::new();
            if !after_open.trim().is_empty() {
                math_lines.push(after_open.trim().to_string());
            }
            i += 1;
            while i < lines.len() {
                let line = lines[i];
                let t = line.trim();
                if let Some(before_close) = t.strip_suffix("$$") {
                    if !before_close.trim().is_empty() {
                        math_lines.push(before_close.trim().to_string());
                    }
                    i += 1;
                    break;
                }
                if t == "$$" {
                    i += 1;
                    break;
                }
                math_lines.push(line.to_string());
                i += 1;
            }
            blocks.push(Block::DisplayMath {
                latex: math_lines.join("\n").trim().to_string(),
            });
            continue;
        }

        // Display math block: \[ ... \]
        if let Some(after_open) = trimmed.strip_prefix("\\[") {
            if let Some(inner) = after_open.strip_suffix("\\]") {
                blocks.push(Block::DisplayMath {
                    latex: inner.trim().to_string(),
                });
                i += 1;
                continue;
            }
            let mut math_lines = Vec::new();
            if !after_open.trim().is_empty() {
                math_lines.push(after_open.trim().to_string());
            }
            i += 1;
            while i < lines.len() {
                let line = lines[i];
                let t = line.trim();
                if let Some(before_close) = t.strip_suffix("\\]") {
                    if !before_close.trim().is_empty() {
                        math_lines.push(before_close.trim().to_string());
                    }
                    i += 1;
                    break;
                }
                math_lines.push(line.to_string());
                i += 1;
            }
            blocks.push(Block::DisplayMath {
                latex: math_lines.join("\n").trim().to_string(),
            });
            continue;
        }

        // Horizontal rule (---, ***, ___).
        if is_horizontal_rule(trimmed) {
            blocks.push(Block::HorizontalRule);
            i += 1;
            continue;
        }

        // ATX Heading (# .. ######).
        if let Some((level, content)) = parse_heading(trimmed) {
            blocks.push(Block::Heading {
                level,
                inlines: parse_inlines(content),
            });
            i += 1;
            continue;
        }

        // Blockquote (> ...).
        if trimmed.starts_with('>') {
            let mut quote_lines = Vec::new();
            while i < lines.len() {
                let qt = lines[i].trim_start();
                if let Some(rest) = qt.strip_prefix('>') {
                    let rest = rest.strip_prefix(' ').unwrap_or(rest);
                    quote_lines.push(rest);
                    i += 1;
                } else {
                    break;
                }
            }
            let inner_blocks = parse_blocks(&quote_lines);
            blocks.push(Block::BlockQuote {
                blocks: inner_blocks,
            });
            continue;
        }

        // Pipe table (header row + separator row).
        if trimmed.contains('|') && i + 1 < lines.len() && is_table_separator(lines[i + 1].trim()) {
            let headers = split_table_row(trimmed)
                .into_iter()
                .map(|c| parse_inlines(c))
                .collect();
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len() {
                let rt = lines[i].trim();
                if rt.is_empty() || !rt.contains('|') {
                    break;
                }
                rows.push(
                    split_table_row(rt)
                        .into_iter()
                        .map(|c| parse_inlines(c))
                        .collect(),
                );
                i += 1;
            }
            blocks.push(Block::Table { headers, rows });
            continue;
        }

        // List item (unordered or ordered).
        if let Some((depth, marker, content)) = parse_list_item(raw) {
            blocks.push(Block::ListItem {
                depth,
                marker,
                inlines: parse_inlines(content),
            });
            i += 1;
            continue;
        }

        // Paragraph: collect contiguous normal lines.
        let mut para_lines = Vec::new();
        while i < lines.len() {
            let l = lines[i];
            let lt = l.trim();
            if lt.is_empty()
                || fence_marker(lt).is_some()
                || lt.starts_with("$$")
                || lt.starts_with("\\[")
                || is_horizontal_rule(lt)
                || parse_heading(lt).is_some()
                || lt.starts_with('>')
                || parse_list_item(l).is_some()
                || (lt.contains('|')
                    && i + 1 < lines.len()
                    && is_table_separator(lines[i + 1].trim()))
            {
                break;
            }
            para_lines.push(lt);
            i += 1;
        }
        let joined = join_paragraph_lines(&para_lines);
        if !joined.is_empty() {
            blocks.push(Block::Paragraph {
                inlines: parse_inlines(&joined),
            });
        }
    }

    blocks
}

fn join_paragraph_lines(lines: &[&str]) -> String {
    let mut out = String::new();
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            let prev_last = out.chars().last().unwrap_or(' ');
            let next_first = line.chars().next().unwrap_or(' ');
            // Don't insert an artificial ASCII space between two CJK characters.
            let prev_cjk = crate::fonts::is_cjk_char(prev_last);
            let next_cjk = crate::fonts::is_cjk_char(next_first);
            if !(prev_cjk && next_cjk) {
                out.push(' ');
            }
        }
        out.push_str(line);
    }
    out
}

fn fence_marker(trimmed: &str) -> Option<usize> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count >= 3 { Some(count) } else { None }
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let mut ch = None;
    let mut count = 0usize;
    for c in trimmed.chars() {
        if c == ' ' || c == '\t' {
            continue;
        }
        if c == '-' || c == '*' || c == '_' {
            match ch {
                None => ch = Some(c),
                Some(prev) if prev != c => return false,
                _ => {}
            }
            count += 1;
        } else {
            return false;
        }
    }
    count >= 3
}

fn parse_heading(trimmed: &str) -> Option<(u8, &str)> {
    let level = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&level) {
        let rest = &trimmed[level..];
        if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
            return Some((level as u8, rest.trim()));
        }
    }
    None
}

fn parse_list_item(raw: &str) -> Option<(usize, String, &str)> {
    let mut spaces = 0usize;
    for b in raw.bytes() {
        match b {
            b' ' => spaces += 1,
            b'\t' => spaces += 4,
            _ => break,
        }
    }
    let depth = spaces / 2;
    let trimmed = raw.trim_start();

    // Unordered: "- ", "* ", "+ "
    for sym in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(sym) {
            let bullet = match depth {
                0 => "•",
                1 => "◦",
                _ => "▪",
            };
            return Some((depth, bullet.to_string(), rest));
        }
    }

    // Ordered: "1. " or "1) "
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && digits <= 6 {
        let after = &trimmed[digits..];
        if let Some(rest) = after
            .strip_prefix(". ")
            .or_else(|| after.strip_prefix(") "))
        {
            let marker = format!("{}.", &trimmed[..digits]);
            return Some((depth, marker, rest));
        }
    }

    None
}

fn is_table_separator(trimmed: &str) -> bool {
    if !trimmed.contains('|') && !trimmed.contains('-') {
        return false;
    }
    let cells = split_table_row(trimmed);
    if cells.is_empty() {
        return false;
    }
    cells.iter().all(|c| {
        let c = c.trim();
        !c.is_empty() && c.chars().all(|ch| ch == '-' || ch == ':' || ch == ' ') && c.contains('-')
    })
}

fn split_table_row(trimmed: &str) -> Vec<&str> {
    let s = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let s = s.strip_suffix('|').unwrap_or(s);
    s.split('|').map(|c| c.trim()).collect()
}

pub fn parse_inlines(input: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let n = chars.len();
    let mut i = 0;
    let mut buf = String::new();

    let flush = |buf: &mut String, out: &mut Vec<Inline>| {
        if !buf.is_empty() {
            out.push(Inline::Text(std::mem::take(buf)));
        }
    };

    while i < n {
        // Escaped character.
        if chars[i] == '\\' && i + 1 < n {
            // Inline math: \( ... \)
            if chars[i + 1] == '(' {
                if let Some(end) = find_seq(&chars, i + 2, &['\\', ')']) {
                    flush(&mut buf, &mut out);
                    let latex: String = chars[i + 2..end].iter().collect();
                    out.push(Inline::Math(latex.trim().to_string()));
                    i = end + 2;
                    continue;
                }
            }
            if matches!(
                chars[i + 1],
                '$' | '*' | '_' | '`' | '\\' | '[' | ']' | '{' | '}'
            ) {
                buf.push(chars[i + 1]);
                i += 2;
                continue;
            }
        }

        // Inline math: $ ... $ (ignore $$ which is display math or literal).
        if chars[i] == '$' && (i + 1 < n && chars[i + 1] != '$') {
            let mut j = i + 1;
            let mut found = None;
            while j < n {
                if chars[j] == '\\' {
                    j += 2;
                    continue;
                }
                if chars[j] == '$' {
                    found = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(end) = found {
                let inner: String = chars[i + 1..end].iter().collect();
                if !inner.trim().is_empty() {
                    flush(&mut buf, &mut out);
                    out.push(Inline::Math(inner.trim().to_string()));
                    i = end + 1;
                    continue;
                }
            }
        }

        // Inline code: ` ... `
        if chars[i] == '`' {
            let ticks = chars[i..].iter().take_while(|&&c| c == '`').count();
            if let Some(end) = find_ticks(&chars, i + ticks, ticks) {
                flush(&mut buf, &mut out);
                let code: String = chars[i + ticks..end].iter().collect();
                out.push(Inline::Code(code.trim().to_string()));
                i = end + ticks;
                continue;
            }
        }

        // Bold: ** ... ** or __ ... __
        if i + 1 < n
            && ((chars[i] == '*' && chars[i + 1] == '*')
                || (chars[i] == '_' && chars[i + 1] == '_'))
        {
            let delim = chars[i];
            if let Some(end) = find_seq(&chars, i + 2, &[delim, delim]) {
                flush(&mut buf, &mut out);
                let inner: String = chars[i + 2..end].iter().collect();
                out.push(Inline::Bold(parse_inlines(&inner)));
                i = end + 2;
                continue;
            }
        }

        // Italic: * ... *
        if chars[i] == '*' {
            if let Some(end) = find_char(&chars, i + 1, '*') {
                if end > i + 1 {
                    flush(&mut buf, &mut out);
                    let inner: String = chars[i + 1..end].iter().collect();
                    out.push(Inline::Italic(parse_inlines(&inner)));
                    i = end + 1;
                    continue;
                }
            }
        }

        // Link: [text](url)
        if chars[i] == '[' {
            if let Some(close_bracket) = find_char(&chars, i + 1, ']') {
                if close_bracket + 1 < n && chars[close_bracket + 1] == '(' {
                    if let Some(close_paren) = find_char(&chars, close_bracket + 2, ')') {
                        flush(&mut buf, &mut out);
                        let text: String = chars[i + 1..close_bracket].iter().collect();
                        let url: String = chars[close_bracket + 2..close_paren].iter().collect();
                        out.push(Inline::Link { text, _url: url });
                        i = close_paren + 1;
                        continue;
                    }
                }
            }
        }

        buf.push(chars[i]);
        i += 1;
    }

    flush(&mut buf, &mut out);
    out
}

fn find_char(chars: &[char], start: usize, target: char) -> Option<usize> {
    (start..chars.len()).find(|&idx| chars[idx] == target)
}

fn find_seq(chars: &[char], start: usize, seq: &[char]) -> Option<usize> {
    if start + seq.len() > chars.len() {
        return None;
    }
    (start..=chars.len() - seq.len()).find(|&idx| &chars[idx..idx + seq.len()] == seq)
}

fn find_ticks(chars: &[char], start: usize, count: usize) -> Option<usize> {
    let mut i = start;
    while i + count <= chars.len() {
        if chars[i..i + count].iter().all(|&c| c == '`') {
            let after_ok = i + count == chars.len() || chars[i + count] != '`';
            if after_ok {
                return Some(i);
            }
            while i < chars.len() && chars[i] == '`' {
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    None
}

/// Built-in showcase document when launched without a file argument.
pub const DEMO_MARKDOWN: &str = r#"# 墨衡 · Moheng 原生公式阅读器

墨衡是一款基于 **Rust + winit + wgpu** 与 **RaTeX 0.1.15** 构建的原生 Markdown 阅读器。它采用暖白宣纸色底面、中文禁则断行（行头/行尾避头尾）、以及与正文基线严丝合缝对齐的行内数学公式。

> 命令行用法：`moheng path/to/file.md`。支持滚轮、`↑/↓`、`PageUp/PageDown`、`Home/End`、`r` 重新加载与 `Esc` 退出。

## 一、行内公式与中文基线

在中文段落中混排数学符号，例如著名的欧拉恒等式 $e^{i\pi} + 1 = 0$，或者二次方程求根公式 $x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}$，其分数线与字母基线会自然贴合当前行的中文字符高度。再看一个带下标的极限表达式 $\lim_{n \to \infty} \left(1 + \frac{1}{n}\right)^n = e$，标点符号「，。；：！？）》】」也不会孤零零地掉到行首。

## 二、块级公式：分式、积分与矩阵

### 1. 高斯积分与伽马函数

$$
\int_{-\infty}^{+\infty} e^{-x^2}\,dx = \sqrt{\pi}, \qquad \Gamma(z) = \int_0^{\infty} t^{z-1} e^{-t}\,dt
$$

### 2. 连分式与级数

$$
\frac{4}{\pi} = 1 + \frac{1^2}{2 + \frac{3^2}{2 + \frac{5^2}{2 + \ddots}}} = \sum_{n=0}^{\infty} \frac{(-1)^n}{2n + 1}
$$

### 3. 矩阵与特征方程

$$
A = \begin{pmatrix}
\cos\theta & -\sin\theta & 0 \\
\sin\theta & \cos\theta & 0 \\
0 & 0 & 1
\end{pmatrix}, \qquad
\det(A - \lambda I) = 0
$$

### 4. 傅里叶变换与麦克斯韦方程组

$$
\hat{f}(\xi) = \int_{-\infty}^{\infty} f(x)\, e^{-2\pi i x \xi}\, dx
$$

$$
\begin{cases}
\nabla \cdot \mathbf{E} = \dfrac{\rho}{\varepsilon_0} \\
\nabla \times \mathbf{B} = \mu_0 \mathbf{J} + \mu_0 \varepsilon_0 \dfrac{\partial \mathbf{E}}{\partial t}
\end{cases}
$$

## 三、代码与结构化内容

```rust
fn main() {
    let formula = r"\int_0^\infty e^{-x^2} dx = \frac{\sqrt{\pi}}{2}";
    println!("RaTeX typesetting: {formula}");
}
```

| 组件 | 职责 | 技术选型 |
| --- | --- | --- |
| 窗口与事件 | 原生窗口、HiDPI、滚轮与按键 | `winit 0.30` |
| 呈现管线 | 纹理上传与全屏着色器 | `wgpu 24` |
| 公式排版 | TeX 解析、盒模型与显示列表 | `RaTeX 0.1.15` |
| 矢量光栅化 | 纸面、线条、根号与字形合成 | `tiny-skia` + `ab_glyph` |

---

- 中文断行禁则：行头避免 `，。、；：！？）》】」』`，行尾避免 `（《【「『`。
- 布局缓存：窗口宽度与缩放不变时，滚动仅重绘视口可见区域。
- 字体嵌入：RaTeX KaTeX TTF 字体直接内嵌，公式开箱即用。
"#;
