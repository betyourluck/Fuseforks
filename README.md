**English** | [日本語](README_jp.md) | [中文](README_zh.md)

# <img src="images/logo.webp" alt="Outcasts Fuseforks Logo" width="28" /> Outcasts Fuseforks

  [![Tauri](https://img.shields.io/badge/Tauri-2.0-orange?style=for-the-badge&logo=tauri&logoColor=white)](https://v2.tauri.app/)
  [![Vue](https://img.shields.io/badge/Vue.js-3.0-4FC08D?style=for-the-badge&logo=vue.js&logoColor=white)](https://vuejs.org)
  [![TypeScript](https://img.shields.io/badge/TypeScript-Strict-3178C6?style=for-the-badge&logo=typescript&logoColor=white)](https://www.typescriptlang.org)
  [![Rust](https://img.shields.io/badge/Rust-Backend-000000?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org)

**Keep a village of AI agents in your hands.**

Outcasts Fuseforks is a desktop application for multi-agent orchestration, where multiple
AI agents coordinate and converse with each other.
Create agents, connect them, and talk to them — the village springs to life.
They delegate, divide work, bundle results, and work on their own when the time comes.
Everything is visible in a single screen across 3 panes.


![Outcasts Fuseforks English Dark](images/fuseforks_02.webp)

Rust (`fuseforks-core`) + Tauri v2 + Vue 3 + Bun. The in-app display name is "Fuseforks."

## What You Can Do

| | |
|---|---|
| 🏘️ **Build a Village** | Create agents and tie them together. **Kizuna** is your control panel. "Test connection" in the model templates checks the key and model name before you assign them ([Spec 68](specs/68_template-connection-test.md)) |
| 🤝 **Delegation and Convergence** | The coordinator asks with `ask` and distributes work to workers in parallel with `plan`, then bundles the results. Optional **plan review** (off by default) lets you edit the plan before it fans out (a schedule option or the status bar switch skips it for unattended runs). A **default verifier** appends a verification verdict to each bundle. The wait for an answer is configurable (default 600 s); circular delegation is rejected instantly instead of waiting. The **Work status** board shows each request as a column, with who is working now ([Spec 88](specs/88_activity-board.md)) |
| ⏰ **Scheduling** | Requests fire at times like "every Thursday at 17:00," "every 10 minutes," or once at a set time. No cron syntax required. Bind schedules to a **goal** to put a token ceiling across firings and a completion check on long-running work. Servants you allow can suggest a goal (it becomes one only after you approve it; **off by default**) |
| 🔎 **Pre-check** | Run a command at firing time and ask **only when its output matches your signal**. Runs that do not match cost no tokens at all. Commands that arrive with a shared village never run until approved |
| ✅ **Acceptance check** | When the request finishes, run a verification command; **if its output does not match your signal, the request is re-issued with the failure attached** (up to an attempt limit — one retry by default). The check itself costs no tokens |
| 🔌 **MCP** | Paste Claude Desktop's `mcp.json` **as-is**. Shared + per-agent. Both stdio and remote (Streamable HTTP). Servers you authorize by signing in through a browser (such as TradingView's MCP) connect with `"auth": "oauth"` — **a browser opens only when you press "Authorize"**; the refresh token goes to the OS credential store and the access token stays in memory. Not available in a container (`--secrets env`) ([Spec 67](specs/67_mcp-oauth.md); what is sent is in [PRIVACY_en.md](PRIVACY_en.md)). **Images a tool returns (such as a camera's view) are shown to the servant's model** — they are sent to that model's provider ([Spec 70](specs/70_mcp-image-results.md)) |
| 🔍 **Grounding** | Gemini's Google Search and URL fetch, Grok's Live Search (web / X), web search on OpenAI, Meta, and Anthropic, and Perplexity's web / finance / people search and URL fetch. **The display distinguishes between searched facts, their sources, and facts that went unfound** |
| 🧠 **Thinking summary** | The model's own summary of its reasoning, collapsed in a **frame separate from the answer**. Sources are verifiable pointers; a summary is an unverifiable claim — they are not mixed |
| 🛠️ **Built-in Tools** | `remember` / `grep` / `fd` / `diff` / `sd` / `yq` / `file` / `rag` / `blackboard` / `run` / `image` / `fetch`. File tools are structurally unable to read outside the work folder (the exceptions are `rag`, which reads declared folders, and `run`, whose enclosure is its allowlist; the status bar can relax approval for unlisted commands to "auto-approve and allow" or "allow without approval" — denied commands never run in any mode; in the approval-required mode an unapproved command stops the turn, and after approving you press "Resume" once per servant). Blackboard notes are written only through `blackboard`, and a servant writes only its own notes |
| 🪧 **Tool Reasons** | When a servant reaches for a tool, **what it is reaching for it for** appears as one line in the conversation. It is **the model's own account**, not an audit record. Click a row to open **the arguments it sent and the text it got back**; runs of tool rows fold into one line (the contents live only in the app's memory — never in the log or the saved conversation) |
| 🗜️ **Tool-result pruning** | Long bodies from MCP tools have paragraphs (or, for JSON, array elements) unrelated to the request dropped before the servant sees them, judged by **Jev**, a judgement-only model. **Off by default** — it needs your own Cloudflare key, and **nothing leaves the machine until one is set**. What stays is verbatim, what was cut is marked, and `omitted` reads the dropped paragraphs back ([Spec 59](specs/59_jev-tool-result-pruning.md); what is sent is spelled out in [PRIVACY_en.md](PRIVACY_en.md)) |
| ⚖️ **Judges** | Don't leave the choice of destination to a servant. **Jev**, a judgement-only model, gives typed answers to questions you wrote, and rules you wrote (plain if-statements) pick the destination — hand to one servant / fan out and bundle / deliver nothing and return the judgement. A judge writes no text and is not someone you talk to. **Nothing leaves the machine without a Jev key and a judge you created** ([Spec 62](specs/62_judge-agents.md); what is sent is spelled out in [PRIVACY_en.md](PRIVACY_en.md)) |
| ✍️ **Drafting with AI** | Write one line about what you want, and an AI asks questions and drafts a servant's Soul.md, a skill (SKILL.md and its bundled files) or a judge's `judge.toml`. You pick the model, and **nothing is ever saved for you**: for a skill you review a diff per file and save the ones you choose; the others go into the editor. Skill and judge drafts that fail the check are sent back to be fixed. **Nothing is sent until you press send** — it goes to the model you picked ([Spec 63](specs/63_ai-draft-assist.md), [Spec 89](specs/89_skill-multi-file-draft.md); what is sent is spelled out in [PRIVACY_en.md](PRIVACY_en.md)) |
| 💡 **Next steps** | Shows 1 to 3 suggestions for what to ask next under the answer from the servant you asked. **Clicking one sends it as is**. The model is told to offer none after thanks or when the request is done. **Off by default** — once you pick a model in the system settings, part of the request and the answer goes to that model's endpoint once per answer ([Spec 90](specs/90_next-step-suggestions.md); what is sent is spelled out in [PRIVACY_en.md](PRIVACY_en.md)) |
| 🎨 **Drawing images** | Servants make images with the built-in tool `image` and can redraw them from that turn's images. You pick one destination for the whole app from OpenAI / Gemini / Meta / xAI, and the key goes to the OS credential store. **No servant is offered it by default**, and generation charges count toward neither the token limit nor the statistics. The original stays in the work folder's `generated_images/` and a copy is attached to the reply ([Spec 76](specs/76_image-generation.md); what is sent is spelled out in [PRIVACY_en.md](PRIVACY_en.md)) |
| 🌐 **Reading web pages** | Servants read a URL as Markdown with the built-in tool `fetch` (main-text extraction, character encoding and robots.txt are handled inside the app; no Docker MCP needed). **No servant is offered it by default** — only servants you check use it. It never reads inside this machine's network (localhost, private addresses), and the site sees this machine's IP address and User-Agent ([Spec 78](specs/78_bundled-web-fetch.md); what is sent is spelled out in [PRIVACY_en.md](PRIVACY_en.md)) |
| 💻 **Local models** | Download a model (GGUF) from Hugging Face in "Register model" and run it on this device. The app fetches and starts llama.cpp's inference server for you, and **requests to the model never leave the device** (tools that read the web and MCP servers still connect out). **It uses the GPU automatically if there is one** — on an 8 GB GPU (RTX 2080 SUPER) a 9B model processed 38,000 input tokens in about 26 seconds. Without a GPU it runs on the CPU, which is slow (about 22 minutes with a 0.6B model on the development machine), so that suits servants with small prompts or material you cannot send out. **Nothing is downloaded until you press the button**, and it is not available without the GUI or in a container ([Spec 86](specs/86_local-llm-download.md) / [Spec 87](specs/87_local-llm-gpu.md); what is sent is spelled out in [PRIVACY_en.md](PRIVACY_en.md)) |
| 🌙 **Tray residency and launch at sign-in** | Turn on three things under System Settings > General > Startup and exit (**all off by default**, and nothing changes while they stay off) — closing hides Fuseforks in the tray while servants, schedules and the door keep running / batch start on launch / launch at sign-in (registered in the Windows Run key, a macOS LaunchAgent or Linux autostart; **turn it off before uninstalling** — the MSI leaves the entry behind). With all three on, signing in alone fires schedules while nobody is watching |
| 🖥️ **Running without the GUI** | The `fuseforks-cli` executable opens a village with the same assembly as the GUI — `check` (only the pre-start check) / `ask` (send one message, answer to stdout) / `serve` (stay up and run schedules and the door). It is the way to run a flow you stabilised in the GUI from cron, CI or a container, and **waits a person would resolve on screen (plan review, a missing key) are named before start and stop it**. Outcomes come back as exit codes, and secrets can also come from environment variables. **Not distributed — build it from source** ([Spec 64](specs/64_headless-host.md); usage in "Running without the GUI" in [DETAIL_en.md](DETAIL_en.md)) |
| 🐳 **Running in a container** | `fuseforks-cli bake` copies a GUI village with its paths rewritten, and `deploy/` holds a Dockerfile, compose files and a Caddyfile to run it in Docker. Settings are always changed in the GUI and rebuilt with `bake --update`, which keeps the container's conversations and `Memory.md`. **A plaintext key in an MCP `headers` stops `bake`** — reference it as `${secret:NAME}`. `bake --env-out` writes the keys the container needs from the credential store into a `.env`. The image is not published ([Spec 65](specs/65_container-deploy.md); steps in [deploy/README.md](deploy/README.md)) |
| 🎚️ **Handoff toggle** | Deny a coordinator the tool that passes the conversation on. **Delegation (ask and receive) and splitting work remain**, so answers come back instead of drifting to the user |
| 🗣️ **Public Square Log** | A village where you can hear others' conversations. You're also free not to listen (as a cost setting) |
| 📎 **Path Completion** | Type `@` to pick a file from the work folder. **Only the path is inserted**, and the rounds a servant spends searching disappear. **`@@` picks a message a servant wrote in this conversation** and hands a copy to the recipient — it reaches servants that cannot see each other's answers |
| 🖼️ **Attachments (image / audio / video / PDF)** | Paste, pick, or drag files onto the input box (up to 5 per utterance, 12 MB in total) and the addressed servant looks at them or listens to them. A past attachment in the chat pane can be re-sent to another servant with "To input". **It reaches the model on that turn only** (so the sliding window never resends it). **Wires that cannot carry a kind warn on paste and refuse to send** |
| 🏛️ **Village Ordinance** | Common rules that appear at the top of every agent's prompt. A normalization layer that unifies constitutional differences between models |
| 🎭 **Persona, skills and roles** | A servant's persona lives in one file, `Soul.md` (its full text goes into every turn; the old `Construct.md` and `SKILL.md` are merged into it on the first start). **Skills use the general Agent Skills format**: create them from "Skills" in the title bar or import a Claude Code skill folder (the files inside a skill folder can be edited there too — [Spec 85](specs/85_skill-file-editing.md)), and choose them per servant — only names and descriptions go into the prompt, and the body is read when used. Typing `/name` at the start of the input box calls one too ([Spec 83](specs/83_soul-and-skills.md)). Roles are templates for servants: pick one at creation and the settings come with it; a colored badge shows in the list and in Kizuna |
| 🗂️ **Groups** | Section the servant list by task. Each heading toggles visibility and batch start; drag a card into another section to move it. Hiding changes only what you see — delegation and handoff ties are unchanged ([Spec 51](specs/51_agent-groups.md)) |
| 📁 **Change work folders together** | When you point the whole village at another project, set every checked servant's work folder in one go. **Running servants pick it up from their next message** |
| 💾 **Conversation Persistence** | Close and reopen to pick up where you left off. Hold multiple conversations, switch between them, and fork from any point. The list shows who spoke and the last messages without opening a conversation, and lets you rename it ([Spec 79](specs/79_session-dialog-two-pane.md)). **You can switch while servants are still working — each answer is written to the conversation that asked**, and a notice with "Open" tells you when one arrives elsewhere ([Spec 75](specs/75_session-bound-roots.md)) |
| 📊 **Stats** | What this village has paid, by conversation × **servant × model** × how each turn ended (a servant that switched models gets one row per model). Units are tokens (the same effective-token weights the budget uses). **Register per-model rates and it also shows an approximate cost (`≈ $`)** ([Spec 41](specs/41_model-pricing.md); rates come from a "fetch" button or by hand — the button also fills in the context length ([Spec 50](specs/50_context-length-fetch.md)). **Models without rates drop out of the total, and the screen says so**). Failed turns are counted too. **"All conversations" shows one month at a time, cut at a closing day, and you can page back to earlier months** (the closing day is set under System Settings > Cost Management; the default is end of month, and "All time" is still available — [Spec 42](specs/42_stats-period.md)). **Recording starts with this version** (earlier conversations cannot be counted). From a request in the conversation pane you can open a bar chart of how that one request passed between servants and which turns and tools spent the time and tokens ([Spec 80](specs/80_causal-timeline.md)) |
| ⚙️ **System Settings** | Your own name and icon, language (日本語 / English / 简体中文. In Japanese and English both the screen and what the core says to the servants switch; in Simplified Chinese only the screen does, and the servants are instructed in English), token limit, confirmation dialogs. **The left menu is the catalog of what can be configured** |

The connection target is OpenAI-compatible / Anthropic / Gemini / xAI / OpenAI / Meta / Perplexity native. **The base URL is flexible**,
so it also connects directly to a server you run yourself, like Ollama or LM Studio.

## Philosophy — A Real Thing Wearing the Shape of a Toy

The intended users of this app are **engineers as a hobby**. We are not targeting
orchestration infrastructure for business — in business there is accounting for labor costs,
so "let AI do it instead of asking people to check" is justified, but for individuals the API cost
catches the eye more than one's own time. That asymmetry cannot be solved from the app side.

Yet **precisely because this is for a hobby, the insides must be real**. A simple group chat tool
is not worth an engineer's hobby time. Early Linux was dismissed as a toy by Solaris users,
but because the internals were real Unix, it was worth taking home — that is the form we pursue.

Therefore, the design has 2 layers with different disciplines:

- **The core (`fuseforks-core` / `data_contract.yaml` / firing rules) is production quality.**
  Freeze the contract before implementation, write tests red-first.
  Zero dependency on GUI (guaranteed mechanically. This crate alone runs headless)
- **The shell (village, characters, 3 panes) is the hobby experience.**
  "Less configuration and easier to understand" is the differentiator; we don't ask users
  to climb the wall of cron syntax or YAML

Doing both half-way is the only failure mode. Don't loosen the contract for cuteness.
Don't add configuration to look businesslike.

## Install

| OS | How |
|---|---|
| Windows | `winget install --id Outcasts.Fuseforks` — update with `winget upgrade --id Outcasts.Fuseforks` |
| macOS | `brew install --cask betyourluck/tap/fuseforks` (Apple Silicon only, signed & notarized; the fully-qualified name is required) |
| Linux / direct | `.msi` / `-setup.exe` / `.dmg` / `.AppImage` / `.deb` / `.rpm` from [Releases](https://github.com/betyourluck/Fuseforks/releases/latest) |

## Build

Requirements: **Rust 1.89+** (edition 2024), **[Bun](https://bun.sh)**, and the Tauri v2
prerequisites for your OS (WebView2 on Windows, WebKitGTK on Linux, Xcode CLT on macOS).

```bash
cd apps/gui-tauri && bun install
```

Run in development (with HMR):

```bash
cd apps/gui-tauri && bun run tauri dev
```

Build the distributable. Installers land in `target/release/bundle/`:

```bash
cd apps/gui-tauri && bun run tauri build
```

Tests and lint:

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cd apps/gui-tauri && bun run test
```

> **`cargo test --workspace` fails while the app is running** — the executable cannot be
> replaced. `cargo test -p fuseforks-core` covers the core and works with the app running.

Pushing a `v*.*` tag runs release builds for 3 operating systems on GitHub Actions
([`.github/workflows/build.yml`](.github/workflows/build.yml)). Ordinary commits do not
trigger it. **The macOS build is Apple Silicon only** — Intel Macs are not a target.

## Tech Stack

**Core (`crates/fuseforks-core`)**

- **Rust** 2024 edition — orchestration, firing rules, tools, and the LLM wire layer
- **Tokio** (I/O and concurrent turns) + **Rayon** (CPU-bound work)
- **redb** — conversation persistence. Pure Rust, no C dependency
- **keyring** — API keys go to the OS credential store, never to a configuration file
- **rmcp** — MCP as a client (connecting external tools) and as a server (receiving requests)
- **Zero GUI dependency** (mechanically enforced). `fuseforks-cli`, which runs without the GUI, only adds the host layer `crates/fuseforks-host` (which knows nothing of Tauri either) on top

**Shell (`apps/gui-tauri`)**

- **Tauri v2** + **Vue 3** + **TypeScript** + **Vite**
- **Tailwind CSS v4** — colors live in one place; light and dark both supported
- **v-network-graph** — Kizuna, the map in the upper center pane (SVG, so nodes are Vue slots)
- **CodeMirror 6** — editing surface for the ordinance, roles, and settings
- **vue-i18n** — Japanese / English / Simplified Chinese
- Tests run on **vitest**; the package manager is **Bun**

## Further Reading

| | |
|---|---|
| [DETAIL_en.md](DETAIL_en.md) | Directory structure, concurrency model, screen layout, tool safety boundaries, LLM wire layer, operation |
| [data_contract.yaml](data_contract.yaml) | The domain contract. **It takes precedence over the implementation** |
| [specs/](specs) | Specifications. Drafted, reviewed, then implemented in phases |
| [failures.md](failures.md) | Traps stepped in (symptom → root cause → prescription → generalization) |
| [PRIVACY_en.md](PRIVACY_en.md) | Privacy policy (**the developer receives nothing**) |

> The two documents above are written in Japanese.

## License

**MPL-2.0** ([LICENSE](LICENSE)). Why this license (2026-08-05):

- **Improvements should flow back** — if you distribute a version in which you
  have **modified files from this distribution**, you must publish the source of
  **those files**. A better Fuseforks comes back to the original village.
- **The obligation stops at the file boundary** — a Larger Work that merely
  includes Fuseforks can be distributed **under your own terms** (§3.3), and
  files you write yourself are outside the scope from the start.
- **Private modifications stay private** — using a modified copy on your own
  machine carries no obligation to publish anything. The obligation triggers
  only on distribution.
- Community co-development is welcome. Pull requests are accepted under MPL-2.0.
