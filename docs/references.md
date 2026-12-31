# 参考源码评审与复用决策

[工作空间](workspace.md) · [架构](architecture.md) · [协作](collaboration.md)

评审范围为五个项目的关键路径及一篇 Gist。下方源码链接锁定实际浅克隆提交。审阅了根许可、相关声明及部分测试，未安装上游依赖或运行整套应用。当前墨衡没有引入这些项目的源码。以下为工程选型建议，发布前仍需按实际分发内容复核。

## 选型与许可

| 上游与版本 | 许可依据 | 可以直接使用的部分 | 墨衡取舍 |
|---|---|---|---|
| QMD efce8a2f0 | [MIT](https://github.com/tobi/qmd/blob/efce8a2f0e4a4e0a7de00757e1dd4c786691d779/LICENSE) | 可单独用 CLI 做检索对照，许可允许复用符合条款的 TS 片段 | 内建 SQLite FTS5，用 Rust 做规范化和定位，避免捆绑第二套索引 |
| DataLad ac190cee1 | [MIT 主许可及第三方清单](https://github.com/datalad/datalad/blob/ac190cee1db19fca3986b52eb813b9ee0c2ee2e8/COPYING) | 已有项目直接读取运行记录，用户可继续使用原工具 | 实现只读导入，不引入执行、重跑和数据下载 |
| Graphiti 6a2a9daa0 | [Apache-2.0](https://github.com/getzep/graphiti/blob/6a2a9daa06ea75c8e6f3aec362aba04273db78a9/LICENSE) | 需要独立图后端时可评估原 Python 包，合规后可复用代码 | 首版用 Rust 和 SQLite 管理时间区间，不要求图服务器和模型 |
| Agora KB 0f1243dff | [Apache-2.0](https://github.com/handochan/agora-kb/blob/0f1243dffa55ff400fb59e98cb729015121efb0a/LICENSE) | 可独立演练整理流程，许可允许按条款改编 | 本地事务队列替代固定目录协议，团队通过显式导出协作 |
| Knowbase abbd7395f | [AGPL-3.0-or-later 声明](https://github.com/v0ropaev/knowbase/blob/abbd7395fd815b20864411f00c012551576eebd0/pyproject.toml)及[正文](https://github.com/v0ropaev/knowbase/blob/abbd7395fd815b20864411f00c012551576eebd0/LICENSE) | 独立评估，暂不复制、翻译或链接实现 | 从墨衡的证据需求独立设计校验规则 |
| LLM Wiki ac46de1ad | [设计文章](https://gist.github.com/karpathy/442a6bf555914893e9891c11519de94f/ac46de1ad27f92b28ac95459c782c07f6b8c964a#file-llm-wiki-md)，快照未见明确开源许可 | 链接原文，讨论理念 | 自行撰写交接格式和提示，不分发原文 |

**发布检查。** [MIT](https://choosealicense.com/licenses/mit/) 复用保留版权和许可声明。按 [Apache 2.0 第 4 节](https://www.apache.org/licenses/LICENSE-2.0) 随附许可、标明修改、保留适用声明并按需传递 NOTICE。两份 Apache 快照未发现独立 NOTICE。DataLad 的 GitRepo 等另列来源，须逐文件确认。模型权重、字体、数据集与传递依赖单独登记。

[AGPL 第 13 节](https://github.com/v0ropaev/knowbase/blob/abbd7395fd815b20864411f00c012551576eebd0/LICENSE) 涉及修改版通过网络与用户交互时提供对应源码的义务，分发及组合另需评估。换语言翻译不会自动消除义务。未发现授权时遵循[无许可说明](https://choosealicense.com/no-permission/)。墨衡当前 Cargo.toml 未声明自身许可，公开发布前由维护者决定，并登记来源版本、改动、分发形式和声明文件。

## 从实现到决策

### QMD · 中文检索的两个独立问题

[store.ts 的 CJK 处理](https://github.com/tobi/qmd/blob/efce8a2f0e4a4e0a7de00757e1dd4c786691d779/src/store.ts#L935-L966) 在连续东亚文字间插入空格，并对短语查询做对应处理。[FTS 表](https://github.com/tobi/qmd/blob/efce8a2f0e4a4e0a7de00757e1dd4c786691d779/src/store.ts#L1090-L1095) 使用 porter unicode61。[同步快路径](https://github.com/tobi/qmd/blob/efce8a2f0e4a4e0a7de00757e1dd4c786691d779/src/store.ts#L2335-L2354) 对元数据变化但哈希相同的文件复用内容。墨衡应将路径状态、内容版本、分词器版本分开，改变规范化规则时仅重建搜索索引。规范化文本不直接用于原文跳转。

**本机小实验。** SQLite 3.55.0 内存库，每组新建单列、content 为空字符串的 FTS5 表。一次事务插入一万行“墨衡支持中文排版与数学公式”拼接 0 到 9999 的逐位中文数字，提交后用双引号短语查询。占用为整库页数乘 4096 字节。逐字组两端都插空格。

| 策略 | 中文 | 中文排版 | 数学公式 | 中文公式（负例） | 库页容量 |
|---|---:|---:|---:|---:|---:|
| 原文 porter unicode61 | 0 | 0 | 0 | 0 | 200 KiB |
| 原文 trigram | 0 | 10000 | 10000 | 0 | 572 KiB |
| 逐字 porter unicode61 | 10000 | 10000 | 10000 | 0 | 604 KiB |

这是分词机制实验，未运行 QMD。高度重复样本不能预测真实磁盘占用或排名。逐字方案优先进入原型，与原文二次核对配合，避免标点被分词器忽略造成误命中。下一轮测试中英混排、两字词、路径、版本号、LaTeX 命令、跨块短语和重复标题。公式源码与代码标识符保留精确通道，普通正文再尝试模糊检索。

### Knowbase · 证据能证明多少

[校验器](https://github.com/v0ropaev/knowbase/blob/abbd7395fd815b20864411f00c012551576eebd0/src/kb/extract/semantic/grounding.py) 对来源和限定名提取 ASCII 标识符，检查候选符号最后一个标识符是否出现。[测试](https://github.com/v0ropaev/knowbase/blob/abbd7395fd815b20864411f00c012551576eebd0/src/kb/eval/semantic_grounding_test.py#L118) 包含虚构符号。该检查可以排除部分捏造，但同名函数和仅在注释出现的名字仍可能通过。墨衡分开记录位置可解析、对象身份匹配、行为已验证三项。给出一份存在的 TTML 只能通过第一项。中文标题用章节路径与上下文摘要，不套用代码标识符规则。

### Graphiti · 迟到的资料

[关系维护](https://github.com/getzep/graphiti/blob/6a2a9daa06ea75c8e6f3aec362aba04273db78a9/graphiti_core/utils/maintenance/edge_operations.py#L790-L858) 对齐时区、跳过不重叠区间，较晚事实可能截断新到的旧关系，同时记录系统处理时间。[测试](https://github.com/getzep/graphiti/blob/6a2a9daa06ea75c8e6f3aec362aba04273db78a9/tests/utils/maintenance/test_edge_operations.py#L135-L210) 单独检查相同事实与来源合并。墨衡对同一工作区、范围和互斥属性使用左闭右开区间。四月录入一月计划，三月已有撤销证据，则计划最多有效至三月。询问二月实际状态和二月系统已知内容应得到不同答案。日期缺失保留未知，分支不同不自动互斥。

### Agora KB · 故障恢复和授权

[领取阶段](https://github.com/handochan/agora-kb/blob/0f1243dffa55ff400fb59e98cb729015121efb0a/src/agora_kb/curator/claim.py) 通过仓库锁、有界 FIFO、写入者和事件键去重、同文件系统移动及清单固定本轮输入。[应用阶段](https://github.com/handochan/agora-kb/blob/0f1243dffa55ff400fb59e98cb729015121efb0a/src/agora_kb/curator/apply.py#L605-L655) 校验附件摘要。墨衡将领取、输入版本与任务状态写入本地事务，模型在事务外运行。提交时复核权限和版本。崩溃后复用已有候选，重试不重复发布。本机锁不能协调两台电脑的发布，跨机靠基础修订与审阅。

### DataLad · 资产关系的证据等级

[记录生成](https://github.com/datalad/datalad/blob/ac190cee1db19fca3986b52eb813b9ee0c2ee2e8/datalad/core/local/run.py#L822-L855) 允许内嵌记录或外置文件 ID。[执行路径](https://github.com/datalad/datalad/blob/ac190cee1db19fca3986b52eb813b9ee0c2ee2e8/datalad/core/local/run.py#L1050-L1140) 保存输入、输出、工作目录、链和退出状态。先识别格式及数据集，再解析相对路径。外置记录缺失则标为不可用，禁止自动下载。声明输出、成功退出、产物内容匹配分开显示。记录 ID 只作查找键。命令参数可能包含秘密，团队默认只导出经批准的输入输出关系。

### LLM Wiki · 保留长期理解

[文章](https://gist.github.com/karpathy/442a6bf555914893e9891c11519de94f/ac46de1ad27f92b28ac95459c782c07f6b8c964a#file-llm-wiki-md) 将原始资料、持续维护的页面、索引和时间日志分工。墨衡把可重建的目录与时间线留在本地，长期保留人采纳的理由。整理者仅对证据变动的页面提出增量修订，不让所有人同步写同一个索引文件。
