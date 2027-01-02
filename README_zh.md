[English](README.md) | [日本語](README_jp.md) | **中文**

> 界面与本文的中文由 AI 翻译，作者本人不读中文。发现不自然或错误的译文，欢迎通过 Issue / PR 指正。

# <img src="images/logo.webp" alt="Outcasts Fuseforks Logo" width="28" /> Outcasts Fuseforks

  [![Tauri](https://img.shields.io/badge/Tauri-2.0-orange?style=for-the-badge&logo=tauri&logoColor=white)](https://v2.tauri.app/)
  [![Vue](https://img.shields.io/badge/Vue.js-3.0-4FC08D?style=for-the-badge&logo=vue.js&logoColor=white)](https://vuejs.org)
  [![TypeScript](https://img.shields.io/badge/TypeScript-Strict-3178C6?style=for-the-badge&logo=typescript&logoColor=white)](https://www.typescriptlang.org)
  [![Rust](https://img.shields.io/badge/Rust-Backend-000000?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org)

**亲手在本地饲养一个 AI 智能体村落。**

Outcasts Fuseforks 是一款让多个 AI 智能体相互协作、对话的
多智能体编排桌面应用。
创建智能体、连接它们、与它们对话，村落便会开始运转——
委派、分工、汇总，时机一到便会自动工作。
这一切都呈现在一个三栏的单一界面中。

![Outcasts Fuseforks Japanese Light](images/fuseforks_02.webp)

Rust（`fuseforks-core`）+ Tauri v2 + Vue 3 + Bun。应用内的显示名称为「Fuseforks」。

## 能做什么

| | |
|---|---|
| 🏘️ **组建村庄** | 创建智能体并用羁绊连接。**仆从的羁绊**本身就是控制面板。模型模板的“连接测试”可在分配之前确认密钥和模型名是否可用（[Spec 68](specs/68_template-connection-test.md)） |
| 🤝 **委派与合并** | 主持者通过 `ask` 询问、`plan` 并行分派给工作者并进行汇总。加入**计划确认**（可选・默认 OFF）后，可以在发出前让人编辑计划（可通过日程选项或状态栏开关跳过确认，实现无人值守运行）。设置**默认验证者**后，汇总结果末尾会附上验证结论。等待答复的时间可以设置（默认 600 秒），委派的循环会立即被拒绝，无需等待。**工作状况**看板以每个请求一列显示当前谁在工作（[Spec 88](specs/88_activity-board.md)） |
| ⏰ **日程** | 通过「每周四 17:00」「每 10 分钟」「仅一次」让请求按时间触发。不写 cron 表达式。把日程绑定到**目标**，就能为长期工作设置跨触发的令牌上限和完成检查。获得允许的仆从可以提议目标（只有在您批准后才会成为目标，**默认关闭**） |
| 🔎 **前置判定** | 触发时先运行命令，**仅当输出与信号一致时才**发起请求。不一致的次数不消耗任何 token。分发给村庄的命令未经批准不会运行 |
| ✅ **后置判定** | 请求完成后运行验收命令，**输出与信号不一致时会附上失败内容重新发出请求**（有次数上限・默认重发 1 次）。判定本身不消耗 token |
| 🔌 **MCP** | 可以直接**粘贴** Claude Desktop 的 `mcp.json`。公共 + 按智能体区分。支持 stdio 与远程（Streamable HTTP）。需要在浏览器中登录授权的服务器（如 TradingView 的 MCP）用 `"auth": "oauth"` 连接 — **只有按下“授权”时才打开浏览器**，刷新令牌保存在 OS 凭据存储中，访问令牌只在内存中。容器（`--secrets env`）中不可用（[Spec 67](specs/67_mcp-oauth.md)。发送的内容以 [PRIVACY.md](PRIVACY.md) 为准）。**工具返回的图像（如相机画面）会交给仆从的模型查看** — 图像会发送给该模型的提供商（[Spec 70](specs/70_mcp-image-results.md)）|
| 🔍 **接地（Grounding）** | Gemini 的 Google 搜索与 URL 抓取、Grok 的 Live Search（web / X）、OpenAI、Meta 与 Anthropic 的 web 搜索，以及 Perplexity 的 web・金融・人物搜索与 URL 抓取。**明确区分显示搜索到的事实与未返回来源的事实** |
| 🧠 **思考摘要** | 将模型思考内容的摘要折叠到与答案**不同的框**中。来源是可验证的指向，摘要是不可验证的申报，因此不混在一起 |
| 🛠️ **自带工具** | `remember` / `grep` / `fd` / `diff` / `sd` / `yq` / `file` / `rag` / `blackboard` / `run` / `image` / `fetch`。文件类工具无法结构化地读取工作文件夹之外的内容（例外是读取已声明文件夹的 `rag`，以及围栏为允许列表的 `run`；允许列表之外的命令的批准可在状态栏放宽为“自动批准并允许”或“不批准直接允许”——被禁止的命令在任何模式下都不会运行；在“需要批准”的模式下，出现未批准的命令时回合就此停止，批准后每个个体按一次“继续”）。黑板便签只能通过 `blackboard` 写入，且只能写自己的便签 |
| 🪧 **工具的用途** | 使用工具时，**出于何种目的使用**会以一行显示在对话中。是**模型的自报**，不是审计记录。点击该行可展开**传入的参数和返回的正文**，连续的工具行会折叠成一行（内容只保存在应用的内存中，不写入日志或已保存的对话） |
| 🗜️ **工具结果的压缩** | 从 MCP 工具返回的长正文中，在交给仆从之前删去与委托无关的段落（JSON 则为数组的元素）。判定交由**只作判断的模型 Jev**。**默认为禁用**，在用户填入自己的 Cloudflare 密钥之前**不会有任何一个字节送到外部**。保留的部分为逐字原文，删去之处会留下记号，并可用 `omitted` 重新读取（[Spec 59](specs/59_jev-tool-result-pruning.md)。发送的内容以 [PRIVACY.md](PRIVACY.md) 为准） |
| ⚖️ **判断者** | 不把“交给谁”的选择交给仆从。**只作判断的模型 Jev** 以带类型的答案回答用户写的问题，再由用户写的规则（if 语句）决定去向 — 交给 1 个仆从 / 分发并汇总 / 不转交只返回判定。判断者不写文章，也不是对话对象。**没有 Jev 密钥或没有创建判断者时，不会有任何一个字节送到外部**（[Spec 62](specs/62_judge-agents.md)。发送的内容以 [PRIVACY.md](PRIVACY.md) 为准） |
| ✍️ **用 AI 起草** | 写一行想做的事，AI 会边提问边起草仆从的 Soul.md、技能（SKILL.md 与附属文件）或判断者的 `judge.toml`。模型可选，**不会自动保存**：技能可逐个文件查看差异，只保存选中的文件，其他则填入编辑器。技能与判断者的草稿未通过检查时会要求修正。**按下发送之前不会有任何一个字节送到外部**，发送对象是所选模型的连接端（[Spec 63](specs/63_ai-draft-assist.md)・[Spec 89](specs/89_skill-multi-file-draft.md)。发送的内容以 [PRIVACY.md](PRIVACY.md) 为准） |
| 💡 **后续建议** | 在您委托的仆从的回答下方，显示 1 到 3 条接下来可以提出的请求。**点击后会原样发送**。对于致谢或已办完的回答，会让模型判断不给出建议。**默认不使用** — 在系统设置中选择模型后，每次回答会将请求和回答的一部分发送到该模型的连接端一次（[Spec 90](specs/90_next-step-suggestions.md)。发送的内容以 [PRIVACY.md](PRIVACY.md) 为准） |
| 🎨 **生成图像** | 仆从用内置工具 `image` 生成图像，并可参考本回合的图像重画。发送目标从 OpenAI / Gemini / Meta / xAI 中为整个应用选择 1 个，密钥保存在操作系统的凭据存储中。**默认不提供给任何仆从**，生成费用不计入令牌上限，也不计入统计。原图保留在工作文件夹的 `generated_images/`，副本附在回复上（[Spec 76](specs/76_image-generation.md)。发送的内容以 [PRIVACY.md](PRIVACY.md) 为准） |
| 🌐 **读取网页** | 仆从用内置工具 `fetch` 把 URL 的页面转为 Markdown 阅读（正文提取、字符编码和 robots.txt 都在应用内部处理，不需要 Docker 的 MCP）。**默认不提供给任何仆从**，只有勾选的个体才会使用。不读取本机所在网络的内部（localhost・私有地址），对方网站会留下本机的 IP 地址和 User-Agent（[Spec 78](specs/78_bundled-web-fetch.md)。发送的内容以 [PRIVACY.md](PRIVACY.md) 为准） |
| 💻 **本地模型** | 从“注册模型”下载 Hugging Face 上的模型（GGUF），在此设备上运行。llama.cpp 推理服务器的获取与启动也由应用完成，**对模型的请求不会离开此设备**（读取网页的工具和 MCP 仍会照常连接外部）。**有 GPU 时自动使用** — 在 8 GB 的 GPU（RTX 2080 SUPER）上，9B 模型约 26 秒处理完 38,000 个输入 token。没有 GPU 时用 CPU 运行，但很慢（开发机上的 0.6B 约需 22 分钟），适合提示词较短的仆从，或需要阅读不能外发资料的仆从。**按下按钮之前不会下载任何东西**。无需 GUI 的运行和容器中不能使用（[Spec 86](specs/86_local-llm-download.md) / [Spec 87](specs/87_local-llm-gpu.md)，发送的内容见 [PRIVACY_en.md](PRIVACY_en.md)） |
| 🌙 **托盘常驻与自动启动** | 在 系统设置 ＞ 全般 ＞ 起動と終了 中可开启 3 项（**默认全部关闭**，关闭时与以往相同）— 关闭后隐藏到托盘，Servant・计划・入口继续运行 / 启动时批量启动 / 登录 OS 时启动（注册到 Windows 的 Run 键・macOS 的 LaunchAgent・Linux 的 autostart。**卸载前请关闭** — MSI 会残留注册）。3 项全部开启时，仅登录就会在无人查看时触发计划 |
| 🖥️ **无需 GUI 运行** | 可执行文件 `fuseforks-cli` 用与 GUI 相同的组装打开村庄 — `check`（只做启动前检查）/ `ask`（发送 1 条消息，回答写到标准输出）/ `serve`（常驻并运行计划与大门）。用于把在 GUI 中稳定下来的流程交给 cron・CI・容器运行，**需要人在画面上解决的等待（计划确认・未登记密钥）会在启动前点名并停止**。结果以退出码返回，密钥也可从环境变量读取。**不分发，请从源码构建**（[Spec 64](specs/64_headless-host.md)。用法见 [DETAIL_zh.md](DETAIL_zh.md) 的“无需 GUI 运行”） |
| 🐳 **在容器中运行** | `fuseforks-cli bake` 把 GUI 的村庄改写路径后复制，用 `deploy/` 中的 Dockerfile・compose・Caddyfile 在 Docker 中运行。设置始终在 GUI 一侧修改，用 `bake --update` 重建时容器的会话与 `Memory.md` 会保留。**MCP 的 `headers` 中有明文密钥时 `bake` 会停止** — 请用 `${secret:NAME}` 引用。容器需要的密钥可用 `bake --env-out` 从凭据存储写出到 `.env`。镜像不公开（[Spec 65](specs/65_container-deploy.md)。步骤见 [deploy/README.md](deploy/README.md)） |
| 🎚️ **转移的可行性** | 对主持者设定为不持有「移交对话」的工具。**委派（询问并接收答复）与分派仍保留**，因此答复不会偏离而返回给用户 |
| 🗣️ **广场日志** | 能听到他人对话的村庄。也有不听的自由（作为成本设置） |
| 📎 **路径补全** | 在输入栏输入 `@` 时，工作文件夹中的文件会作为候选项出现。**进入的只有路径**，消除了仆从寻找的循环。**`@@` 选取仆从在本次对话中写下的发言**，并将其副本交给收件方 — 即使是看不到彼此回答的仆从也能收到 |
| 🖼️ **附件（图像・音频・视频・PDF）** | 粘贴到输入栏、选择或拖放到输入栏后（每次发言最多 5 个、合计 12MB），目标仆从会看・听并答复。聊天面板中过去的附件可用「To input」重新发给其他仆从。**仅在该回合传递**（避免在滑动窗口中重发）。**对无法传递的连接端在粘贴时发出警告，并拒绝发送** |
| 🏛️ **村庄条例** | 进入所有人提示词最顶部的通用规则。用于统一模型间宪法差异的正规化层 |
| 🎭 **人格・技能・职位** | 仆从的人格写在 `Soul.md` 1 个文件里（每个回合全文进入；旧的 `Construct.md` 与 `SKILL.md` 在首次启动时合并为 1 个）。**技能采用通用的 Agent Skills 形式**：在标题栏的“技能”中新建，或导入 Claude Code 的技能文件夹（文件夹里的文件也能在同一界面编辑 — [Spec 85](specs/85_skill-file-editing.md)），并按仆从选择 — 进入提示词的只有名称与说明，正文在使用时读取。在输入栏开头输入 `/名称` 也能调用（[Spec 83](specs/83_soul-and-skills.md)）。职位是仆从的雏形，选择创建后即载入设置，在列表和地图上显示彩色徽章 |
| 🗂️ **分组** | 按任务将列表分区。在分区标题上切换显示/隐藏与一键启动，把卡片拖到其他分区即可改变所属。隐藏只影响显示，委托与转交的连线不变（[Spec 51](specs/51_agent-groups.md)） |
| 📁 **工作文件夹的批量切换** | 将整个村庄转向另一项目时，可一次更改所有被勾选者的工作文件夹。**即使运行中也从下一次发言起生效** |
| 💾 **对话的保存** | 关闭后重新打开可从上次继续。可切换多个对话，并能从中间分支。在列表中无需打开即可查看参与的仆从和最近的消息，并可重命名（[Spec 79](specs/79_session-dialog-two-pane.md)）。**处理中也可以切换，回答写入发出请求的对话**（回答到达其他对话时会出现带“打开”的通知 — [Spec 75](specs/75_session-bound-roots.md)） |
| 📊 **统计** | 该村庄支付了多少，按 对话 × **仆从 × 模型** × 回合的结束方式来读取（切换模型的个体其行会分裂）。单位是 token（与预算相同权重的有效 token）。**注册每个模型的单价后，也会显示出大致的金额（`≈ $`）**（[Spec 41](specs/41_model-pricing.md)。单价通过「获取」按钮或手动输入（「获取」也会一并填入上下文长度 — [Spec 50](specs/50_context-length-fetch.md)）。**没有单价的模型会从合计中排除，并会在画面上显示被排除**）。失败的回合也会计入支付。**「全部对话」显示以结算日为界的一个月数据，并可追溯到上个月**（结算日位于系统设置 &gt; 成本管理。默认是月末。「全期间」也可选择 — [Spec 42](specs/42_stats-period.md)）。**记录从此版本开始**（更早的对话无法计数）。可从会话面板的请求打开横条图，查看该请求如何在仆从之间传递，以及哪些回合与工具花费了时间与 token（[Spec 80](specs/80_causal-timeline.md)） |
| ⚙️ **系统设置** | 自己的称呼与图标・语言（日本語 / English / 简体中文。日语与英语会同时切换界面和发给仆从的指示；简体中文只切换界面，发给仆从的指示为英文）・token 限制・确认对话框。**左侧菜单是可供设置项目的清单** |

连接端是 OpenAI 兼容 / Anthropic / Gemini / xAI / OpenAI / Meta / Perplexity 的原生方式。**base URL 是自由的**，因此
也能直接连接到自己搭建的 Ollama、LM Studio 等本地 LLM 的接口。

## 思想 — 玩具外表下的真实

本应用的默认用户是**工程师的业余爱好**。我们不追求业务编排基础
设施 — 业务计算中有人工成本，能够成立“与其让人确认不如让 AI 运转”，
但个人眼中 API 费用的显眼程度超过了自己的时间。这种不对称性
无法从应用侧改变。

然而，**正因为是面向业余爱好，内部才必须是真实的**。如果只是简单的群聊工具，
甚至无法吸引工程师的兴趣。早期的 Linux 虽被 Solaris 用户视为玩具，
但其内核是真正的 Unix，因此才具备带回家使用的价值 — 我们追求的正是这种形态。

因此，设计分为两层且纪律不同：

- **核心（`fuseforks-core` / `data_contract.yaml` / 触发规则）具备业务品质。**
  冻结契约后再进行实现，测试遵循先看红后变绿。
  对 GUI 的依赖为零（机械化保证。仅靠此 Crate 即可无头运行）
- **外壳（村庄・角色・三窗格）是业余爱好的体验。**
  “配置少且易懂”是差异化轴心，绝不让用户去攀爬 cron 表达式或 YAML 的壁垒

两边都半途而废是唯一的失败形态。绝不为了可爱而放松契约。
绝不为了摆出业务面孔而增加配置。

## 安装

| 操作系统 | 方式 |
|---|---|
| Windows | `winget install --id Outcasts.Fuseforks` — 更新使用 `winget upgrade --id Outcasts.Fuseforks` |
| macOS | `brew install --cask betyourluck/tap/fuseforks`（仅限 Apple Silicon，已签名与公证。必须使用完整限定名） |
| Linux / 直接安装 | 从 [Releases](https://github.com/betyourluck/Fuseforks/releases/latest) 获取 `.msi` / `-setup.exe` / `.dmg` / `.AppImage` / `.deb` / `.rpm` |

## 构建

所需条件：**Rust 1.89 以上**（edition 2024）、**[Bun](https://bun.sh)**、
并满足各操作系统的 Tauri v2 前置要求（Windows 需要 WebView2，Linux 需要 WebKitGTK，macOS 需要 Xcode CLT）。

```bash
cd apps/gui-tauri && bun install
```

以开发模式启动（支持 HMR）：

```bash
cd apps/gui-tauri && bun run tauri dev
```

构建发布版本。安装程序将输出到 `target/release/bundle/`：

```bash
cd apps/gui-tauri && bun run tauri build
```

测试与代码检查：

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cd apps/gui-tauri && bun run test
```

> **应用保持运行时执行 `cargo test --workspace` 会失败** —
> 因为无法替换可执行文件。仅测试核心时，即使应用正在运行，`cargo test -p fuseforks-core`
> 也可以通过。

推送 `v*.*` 标签后，GitHub Actions 会运行面向 3 种操作系统的发布构建
（[`.github/workflows/build.yml`](.github/workflows/build.yml)）。
普通提交不会触发构建。**macOS 构建仅面向 Apple Silicon**，
不支持 Intel Mac。

## 技术栈

**核心（`crates/fuseforks-core`）**

- **Rust** 2024 edition — 编排、触发规则、工具、LLM wire 层
- **Tokio**（I/O 与并发轮次）+ **Rayon**（CPU 侧）
- **redb** — 持久化会话。纯 Rust 实现，不依赖 C
- **keyring** — 将 API 密钥保存到操作系统的凭据存储中，不保存于配置文件
- **rmcp** — MCP 客户端（连接外部工具）与服务器（接收外部请求）
- **完全不依赖 GUI**（机制保证）。无需 GUI 运行的 `fuseforks-cli` 只是在其上叠加了宿主层 `crates/fuseforks-host`（同样不依赖 Tauri）

**外壳（`apps/gui-tauri`）**

- **Tauri v2** + **Vue 3** + **TypeScript** + **Vite**
- **Tailwind CSS v4** — 配色集中在一个位置，支持浅色 / 深色模式
- **v-network-graph** — 代理之间的连接（中央上方的地图。由于使用 SVG，节点采用 Vue 插槽）
- **CodeMirror 6** — 用于编辑条例、职位和设置
- **vue-i18n** — 日语 / 英语 / 简体中文
- 测试使用 **vitest**，包管理器使用 **Bun**

> 上方提到的两份文档是以日语编写的。

## 进阶阅读

| | |
|---|---|
| [DETAIL_en.md](DETAIL_en.md) | 目录结构、并发模型、画面布局、工具安全边界、LLM 通信层、运行 |
| [data_contract.yaml](data_contract.yaml) | 领域契约。**优先于实现** |
| [specs/](specs) | 规格说明。经过起草、评审后按阶段实现 |
| [failures.md](failures.md) | 踩过的坑（症状 → 根本原因 → 对策 → 总结） |
| [PRIVACY_en.md](PRIVACY_en.md) | 隐私政策（**开发者不会收到任何数据**） |

> 上方的两份文档是以日语编写的。

## 许可证

**MPL-2.0** ([LICENSE](LICENSE)). 为什么选择该许可证（2026-08-05）：

- **改进应当回馈** — 如果您分发修改了**本分发版中文件的**版本，则必须公开**这些文件**的源码。更好的 Fuseforks 将回归最初的村庄。
- **义务止于文件边界** — 仅包含 Fuseforks 的更大作品（Larger Work）可以**根据您自己的条款**进行分发（§3.3），而您自己编写的文件从一开始就不在范围内。
- **私有修改保持私有** — 在自己的机器上使用修改后的副本无需承担任何公开义务。发布义务仅在进行分发时触发。
- 欢迎社区共同开发。在 MPL-2.0 下接受 Pull Request。
