[English](README.md) | **日本語** | [中文](README_zh.md)

# <img src="images/logo.webp" alt="Outcasts Fuseforks Logo" width="28" /> Outcasts Fuseforks

  [![Tauri](https://img.shields.io/badge/Tauri-2.0-orange?style=for-the-badge&logo=tauri&logoColor=white)](https://v2.tauri.app/ja/)
  [![Vue](https://img.shields.io/badge/Vue.js-3.0-4FC08D?style=for-the-badge&logo=vue.js&logoColor=white)](https://vuejs.org)
  [![TypeScript](https://img.shields.io/badge/TypeScript-Strict-3178C6?style=for-the-badge&logo=typescript&logoColor=white)](https://www.typescriptlang.org)
  [![Rust](https://img.shields.io/badge/Rust-Backend-000000?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org)

**AI エージェントの村を、手元で飼う。**

Outcasts Fuseforks は、複数の AI エージェントが相互に連携・会話する
マルチエージェント・オーケストレーションのデスクトップアプリです。
エージェントを作り、繋ぎ、話しかけると、村が動き出す —
委譲し、手分けし、束ね、時刻が来れば勝手に働く。
その全部が 3 ペインの 1 画面に見えています。

![Outcasts Fuseforks Japanese Light](images/fuseforks_01.webp)

Rust（`fuseforks-core`）+ Tauri v2 + Vue 3 + Bun。アプリ内の表示名は「Fuseforks」。

## 何ができるか

| | |
|---|---|
| 🏘️ **村を組む** | エージェントを作って絆で結ぶ。**サーヴァントの絆**がそのまま制御盤。モデル登録の「接続テスト」で、割り当てる前に鍵とモデル名が通るかを確かめられる（[Spec 68](specs/68_template-connection-test.md)） |
| 🤝 **委譲と合流** | 進行役が `ask` で訊き、`plan` でワーカーへ並列に手分けして束ねる。**計画の確認**（任意・既定 OFF）を入れると、撒く前に人が計画を編集できる（予定やステータスバーのスイッチで確認を飛ばして無人で回せる）。**既定の検証役**を置くと、束ねの末尾に検証の結論が付く。答えを待つ時間は設定でき（既定 600 秒）、委譲の循環は待たずに即座に拒否される。**作業状況**の盤には依頼が 1 件 1 列で並び、いま誰が動いているかが分かる（[Spec 88](specs/88_activity-board.md)） |
| ⏰ **予定** | 「毎週 木曜 17:00」「10 分ごと」「1 回きり」で依頼が時刻発火する。cron 式は書かせない。予定を**目標**に結び付けると、長く続く仕事に、発火をまたいだトークンの天井と完了の検査が付く。許したサーヴァントは目標の案を出せる（目標になるのは承認した後だけ・**既定はオフ**） |
| 🔎 **前判定** | 発火時にまずコマンドを走らせ、**出力が合図と一致したときだけ**依頼する。一致しない回はトークンを 1 つも使わない。配られた村のコマンドは承認するまで走らない |
| ✅ **後判定** | 依頼が終わったら検収コマンドを走らせ、**出力が合図と一致しなければ失敗の内容つきで出し直す**（回数の上限つき・既定は出し直し 1 回）。判定そのものはトークンを使わない |
| 🔌 **MCP** | Claude Desktop の `mcp.json` を**そのまま貼れる**。共通 + エージェント別。stdio とリモート（Streamable HTTP）の両対応。ブラウザでログインして認可するサーバー（TradingView の MCP など）は `"auth": "oauth"` で繋ぐ — **ブラウザが開くのは「認可する」を押したときだけ**で、リフレッシュトークンは OS の資格情報ストアに、アクセストークンはメモリだけに置く。コンテナ（`--secrets env`）では使えない（[Spec 67](specs/67_mcp-oauth.md)。送るものは [PRIVACY.md](PRIVACY.md)）。**ツールが返した画像（カメラの映像など）はサーヴァントのモデルが見る** — そのモデルの提供事業者へ送られる（[Spec 70](specs/70_mcp-image-results.md)） |
| 🔍 **グラウンディング** | Gemini の Google 検索と URL 取得、Grok の Live Search（web / X）、OpenAI・Meta・Anthropic の web 検索、Perplexity の web・金融・人物検索と URL 取得。**検索した事実と、出典が返らない事実を区別して見せる** |
| 🧠 **思考の要約** | モデルが考えたことの要約を、答えとは**別の枠**に畳んで置く。出典は検証できる指し先、要約は検証できない申告なので混ぜない |
| 🛠️ **同梱ツール** | `remember` / `grep` / `fd` / `diff` / `sd` / `yq` / `file` / `rag` / `blackboard` / `run` / `image` / `fetch`。ファイル系は作業フォルダの外を構造的に読めない（例外は宣言したフォルダを読む `rag` と、囲いが許可リストである `run`。許可リストに無いコマンドの承認は、ステータスバーで「自動承認して許可」「承認せずに許可」へ緩められる — 禁止したコマンドはどのモードでも走らない。承認が必要なモードでは、未承認のコマンドが出たターンはそこで止まり、承認してから個体ごとに 1 回「続けさせる」）。黒板の付箋は `blackboard` でだけ書け、書けるのは自分の付箋だけ |
| 🪧 **ツールの理由** | 道具を使うとき、**何のために使うのか**が 1 行で会話に出る。**モデルの自己申告**であって監査の記録ではない。行を押すと**渡した引数と返ってきた本文**が開き、続いたツール行は 1 行に畳まれる（中身はアプリのメモリにだけ置き、ログにも保存先にも残さない） |
| 🗜️ **ツール結果の圧縮** | MCP のツールが返した長い本文から、依頼に関係の無い段落（JSON なら配列の要素）をサーヴァントへ渡す前に落とす。判定は**判断専用モデル Jev**。**既定は無効**で、利用者が自分の Cloudflare の鍵を入れるまで**外へは 1 バイトも出ない**。残る部分は逐語、落とした場所には印が入り、`omitted` で読み直せる（[Spec 59](specs/59_jev-tool-result-pruning.md)。送るものは [PRIVACY.md](PRIVACY.md) が正） |
| ⚖️ **判断役** | 宛先の選び方をサーヴァント任せにしない。人が書いた問いに**判断専用モデル Jev** が型付きで答え、人が書いた規則（if 文）で行き先が決まる — 1 体へ渡す / 撒いて束ねる / 渡さず判定だけ返す。判断役は文章を書かず、会話の相手でもない。**Jev の鍵が無いか、判断役を作っていなければ外へは 1 バイトも出ない**（[Spec 62](specs/62_judge-agents.md)。送るものは [PRIVACY.md](PRIVACY.md) が正） |
| ✍️ **AI で下書き** | 作りたいものを 1 行書くと、AI が質問しながらサーヴァントの Soul.md・スキル（SKILL.md と付属のファイル）・判断役の `judge.toml` の下書きを作る。モデルは選べて、**勝手に保存しない** — スキルはファイルごとに差分を見て選んだものだけを保存し、ほかはエディタへ流し込む。スキルと判断役の下書きは検査に落ちると直させる。**送るまで外へは出ず**、送り先は選んだモデルの接続先（[Spec 63](specs/63_ai-draft-assist.md)・[Spec 89](specs/89_skill-multi-file-draft.md)。送るものは [PRIVACY.md](PRIVACY.md) が正） |
| 💡 **次の候補** | 頼んだサーヴァントの答えの下に、次の頼み方の候補を 1〜3 個出す。**押すとその文をそのまま送信する**。お礼や用件が済んだ答えには出さないようモデルに判断させる。**既定では使わない** — システム設定でモデルを選ぶと、答えのたびに 1 回、依頼と答えの一部をその接続先へ送る（[Spec 90](specs/90_next-step-suggestions.md)。送るものは [PRIVACY.md](PRIVACY.md) が正） |
| 🎨 **画像を描く** | サーヴァントが同梱ツール `image` で画像を作り、そのターンの画像を参照して描き直せる。送り先は OpenAI / Gemini / Meta / xAI からアプリ全体で 1 つ選び、鍵は OS の資格情報ストアへ。**既定ではどのサーヴァントにも提示されず**、生成の費用はトークン制限にも統計にも入らない。元は作業フォルダの `generated_images/` に残り、写しが返事に付く（[Spec 76](specs/76_image-generation.md)。送るものは [PRIVACY.md](PRIVACY.md) が正） |
| 🌐 **web ページを読む** | サーヴァントが同梱ツール `fetch` で URL のページを Markdown にして読む（本文の取り出し・文字コード・robots.txt をアプリの中で扱い、Docker の MCP が要らない）。**既定ではどのサーヴァントにも提示されず**、チェックした個体だけが使う。この端末と同じネットワークの中（localhost・プライベートアドレス）は読まず、相手のサイトにはこの端末の IP アドレスと User-Agent が残る（[Spec 78](specs/78_bundled-web-fetch.md)。送るものは [PRIVACY.md](PRIVACY.md) が正） |
| 💻 **ローカルモデル** | 「モデル登録」から Hugging Face のモデル（GGUF）をダウンロードし、この端末で動かす。llama.cpp の推論サーバーの取得と起動もアプリが行い、**モデルへの要求は端末の外へ出ない**（web を読むツールや MCP は今までどおり外へつながる）。**GPU があれば自動で使う** — 8 GB の GPU（RTX 2080 SUPER）では、9B が入力 38,000 トークンを約 26 秒で処理した。GPU が無ければ CPU で動くが遅い（開発機の 0.6B で約 22 分）ので、プロンプトの小さい個体や、外へ送れない資料を読む個体向け。**ボタンを押すまで何もダウンロードしない**。GUI なしとコンテナでは動かない（[Spec 86](specs/86_local-llm-download.md) / [Spec 87](specs/87_local-llm-gpu.md)。送るものは [PRIVACY.md](PRIVACY.md)） |
| 🌙 **トレイ常駐と自動起動** | システム設定 ＞ 全般 ＞ 起動と終了 で 3 つを ON にできる（**既定はすべて OFF** で、OFF なら今までと同じ）— 閉じるとトレイに隠れてサーヴァント・予定・扉が動き続ける / 起動したら一括起動 / OS へのサインインで起動（Windows の Run キー・macOS の LaunchAgent・Linux の autostart に登録。**アンインストールの前に OFF** — MSI では登録が残る）。3 つとも ON にすると、サインインするだけで誰も見ていない間に予定が発火する |
| 🖥️ **GUI なしで動かす** | 実行ファイル `fuseforks-cli` が GUI と同じ組み立てで村を開く — `check`（起動前の検査だけ）/ `ask`（1 通送って答えを標準出力へ）/ `serve`（常駐して予定と扉を回す）。GUI で安定させた流れを cron・CI・コンテナから回すための口で、**人が画面で解く待ち（計画の確認・キー未登録）は起動前に名指しして止まる**。終了コードで結末が読め、秘密は環境変数からも読める。**配布はしておらず、ソースからビルドする**（[Spec 64](specs/64_headless-host.md)。使い方は [DETAIL.md](DETAIL.md) の「GUI なしで動かす」） |
| 🐳 **コンテナで回す** | `fuseforks-cli bake` が GUI の村をパスを置き換えて写し、`deploy/` の Dockerfile・compose・Caddyfile で Docker の中で回す。設定を直すのはいつも GUI の側で、`bake --update` で作り直してもコンテナの会話と `Memory.md` は残る。**MCP の `headers` に平文の鍵があると `bake` は止まる** — `${secret:名前}` で参照する。コンテナに渡す鍵は `bake --env-out` で資格情報ストアから `.env` に書き出せる。像は公開していない（[Spec 65](specs/65_container-deploy.md)。手順は [deploy/README_jp.md](deploy/README_jp.md)） |
| 🎚️ **転送の可否** | 進行役には「会話を引き渡す」道具を持たせない設定。**委譲（訊いて答えを受け取る）と手分けは残る**ので、答えが利用者へ逸れずに戻る |
| 🗣️ **広場ログ** | 他人の会話が聞こえる村。聞かない自由もある（コスト設定として） |
| 📎 **パス補完** | 入力欄で `@` を打つと作業フォルダのファイルが候補に出る。**入るのはパスだけ**で、サーヴァントが探す周回が消える。**`@@` はこの会話でサーヴァントが書いた発話を選び**、その写しを宛先へ渡す — 互いの回答が見えないサーヴァントにも届く |
| 🖼️ **添付（画像・音声・動画・PDF）** | 入力欄へ貼り付けるか選ぶかドラッグ&ドロップすると（1 発話に 5 件・合計 12MB まで）、宛先のサーヴァントが見て・聞いて答える。会話ペインの過去の添付は「入力欄へ」で別のサーヴァントへ渡し直せる。**渡るのはそのターンだけ**（滑る窓での再送を避ける）。**運べない接続先へは貼った時点で警告し、送信も断る** |
| 🏛️ **村の条例** | 全員のプロンプト最上段に入る共通規則。モデル間の憲法差を揃える正規化層 |
| 🎭 **人格・スキル・役職** | サーヴァントの人格は `Soul.md` 1 枚に書く（毎ターン全文が入る。旧い `Construct.md` と `SKILL.md` は最初の起動で 1 枚に畳む）。**スキルは一般の Agent Skills の形**で、タイトルバーの「スキル」から作るか、Claude Code のスキルのフォルダを取り込み（フォルダの中のファイルも同じ画面で編集できる — [Spec 85](specs/85_skill-file-editing.md)）、サーヴァントごとに選ぶ — プロンプトに入るのは名前と説明だけで、本文は使うときに読む。入力欄の先頭の `/名前` でも呼べる（[Spec 83](specs/83_soul-and-skills.md)）。役職はサーヴァントの雛形で、選んで作れば設定が入り、一覧と地図に色付きバッジが出る |
| 🗂️ **グループ** | 一覧をタスクごとに区分けする。見出しで表示/非表示と一括起動を切り替え、カードを別の区分けへドラッグすると所属が変わる。隠すのは見え方だけで、委譲や転送の線は変わらない（[Spec 51](specs/51_agent-groups.md)） |
| 📁 **作業フォルダの一括切り替え** | 村ごと別のプロジェクトへ向け直すとき、チェックした全員の作業フォルダを 1 回で変える。**稼働中でも次の発話から効く** |
| 💾 **会話の保存** | 閉じて開き直すと前回の続きから。複数の会話を持ち替え、途中から分岐できる。一覧では開かずに顔ぶれと最後の発話を確かめ、名前を付け直せる（[Spec 79](specs/79_session-dialog-two-pane.md)）。**処理中でも持ち替えられ、答えは依頼した会話へ書かれる**（別の会話に届いたら「開く」つきの知らせが出る — [Spec 75](specs/75_session-bound-roots.md)） |
| 📊 **統計** | この村がいくら払ったかを、会話 × **サーヴァント × モデル** × ターンの終わり方で読む（モデルを切り替えた個体は行が割れる）。単位はトークン（予算と同じ重みの実効トークン）。**モデルごとの単価を登録すると、おおよその金額（`≈ $`）も出ます**（[Spec 41](specs/41_model-pricing.md)。単価は「取得」ボタンか手入力で入れる（「取得」はコンテキスト長も一緒に入れる — [Spec 50](specs/50_context-length-fetch.md)）。**単価が無いモデルは合計から外れ、外れたことが画面に出ます**）。失敗したターンの払いも入る。**「全会話」は締め日で区切った 1 か月ぶんを出し、前の月へ遡れる**（締め日はシステム設定 > コスト管理。既定は月末。「全期間」も選べる — [Spec 42](specs/42_stats-period.md)）。**記録はこの版から**（それより前の会話は数えられない）。会話ペインの依頼からは、その 1 依頼が誰へどう渡り、どのターンとツールで時間とトークンを使ったかを横棒の図で開ける（[Spec 80](specs/80_causal-timeline.md)） |
| ⚙️ **システム設定** | 自分の呼び名とアイコン・言語（日本語 / English / 简体中文。日本語と英語は画面とサーヴァントへの指示の両方が切り替わる。简体中文は画面だけで、指示は英語）・トークン制限・確認ダイアログ。**左メニューが設定できるものの目録** |

接続先は OpenAI 互換 / Anthropic / Gemini / xAI / OpenAI / Meta / Perplexity のネイティブ。**base URL は自由**なので、
Ollama や LM Studio など、自分で立てたローカル LLM の口にもそのまま繋がる。

## 思想 — おもちゃの形をした本物

このアプリの想定ユーザーは**エンジニアのホビー**である。業務のオーケストレーション
基盤は狙わない — 業務には人件費という計算があり「人に確認させるより AI で回す」が
成立するが、個人では自分の時間より API 費のほうが目につく。その非対称は
アプリ側からは動かせない。

ただし、**ホビー向けだからこそ中身は本物にする**。単純なグループ会話ツールなら
エンジニアのホビーにもならない。初期の Linux が Solaris 使いからおもちゃ扱い
されながら、中身が本物の Unix だったから家に持ち帰る価値があった — それと同じ形を
狙う。

だから設計は 2 層で規律が違う:

- **核（`fuseforks-core` / `data_contract.yaml` / 発火規則）は業務品質。**
  契約を凍結してから実装し、テストは赤を見てから緑にする。
  GUI への依存はゼロ（機械的に保証。このクレートだけで headless に動く）
- **殻（村・キャラクター・3 ペイン）はホビーの体験。**
  「設定が少なくて分かりやすい」が差別化軸で、cron 式や YAML の壁を利用者に
  登らせない

両方を中途半端にやるのが唯一の失敗形である。かわいさのために契約を緩めない。
業務の顔をするために設定を増やさない。

## インストール

| OS | 方法 |
|---|---|
| Windows | `winget install --id Outcasts.Fuseforks` — 更新は `winget upgrade --id Outcasts.Fuseforks` |
| macOS | `brew install --cask betyourluck/tap/fuseforks`（Apple Silicon 専用・署名と公証済み。完全修飾名が必須） |
| Linux / 直接 | `.msi` / `-setup.exe` / `.dmg` / `.AppImage` / `.deb` / `.rpm` を [Releases](https://github.com/betyourluck/Fuseforks/releases/latest) から |

## ビルド

必要なもの: **Rust 1.89 以上**（edition 2024）、**[Bun](https://bun.sh)**、
各 OS の Tauri v2 前提（Windows は WebView2、Linux は WebKitGTK、macOS は Xcode CLT）。

```bash
cd apps/gui-tauri && bun install
```

開発用に起動する（HMR あり）:

```bash
cd apps/gui-tauri && bun run tauri dev
```

配布物を作る。インストーラは `target/release/bundle/` に出る:

```bash
cd apps/gui-tauri && bun run tauri build
```

テストと lint:

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cd apps/gui-tauri && bun run test
```

> **アプリを起動したまま `cargo test --workspace` を回すと落ちる** —
> 実行ファイルを置き換えられないため。コアだけなら `cargo test -p fuseforks-core`
> がアプリ稼働中でも通る。

`v*.*` のタグを push すると、3 OS 分のリリースビルドが GitHub Actions で走る
（[`.github/workflows/build.yml`](.github/workflows/build.yml)）。
通常のコミットでは走らない。**macOS のビルドは Apple Silicon 専用**で、
Intel Mac は対象にしない。

## 技術スタック

**核（`crates/fuseforks-core`）**

- **Rust** 2024 edition — オーケストレーション、発火規則、ツール、LLM ワイヤ層
- **Tokio**（I/O と並行ターン）+ **Rayon**（CPU 側）
- **redb** — 会話の永続化。純 Rust・C 依存なし
- **keyring** — API キーは OS の資格情報ストアへ。設定ファイルには保存しない
- **rmcp** — MCP のクライアント（外部ツールを繋ぐ）とサーバー（外から依頼を受ける）
- **GUI への依存はゼロ**（機械的に保証）。GUI なしで動かす `fuseforks-cli` は、この上にホスト層 `crates/fuseforks-host`（これも Tauri を知らない）を重ねただけ

**殻（`apps/gui-tauri`）**

- **Tauri v2** + **Vue 3** + **TypeScript** + **Vite**
- **Tailwind CSS v4** — 配色は 1 箇所に集約。ライト / ダークの両対応
- **v-network-graph** — サーヴァントの絆（中央上段の地図。SVG なのでノードは Vue のスロット）
- **CodeMirror 6** — 条例・役職・設定の編集面
- **vue-i18n** — 日本語 / 英語 / 簡体字中国語
- テストは **vitest**、パッケージマネージャは **Bun**

## もっと詳しく

| | |
|---|---|
| [DETAIL.md](DETAIL.md) | ディレクトリ構造・並行モデル・画面の構成・同梱ツールの安全境界・LLM ワイヤ層・運用 |
| [data_contract.yaml](data_contract.yaml) | ドメイン契約。**実装よりここが正** |
| [specs/](specs) | 仕様。起票 → 査読 → Phase 分割で実装 |
| [failures.md](failures.md) | 踏んだ罠（症状 → 真因 → 処方 → 一般化） |
| [PRIVACY.md](PRIVACY.md) | プライバシーポリシー（**開発者は何も受け取らない**） |

## ライセンス

**MPL-2.0**（[LICENSE](LICENSE)）。選定の意図（2026-08-05）:

- **改良は還流してほしい** — この配布物に含まれるファイルを**書き換えて**
  配る場合は、**そのファイルの**ソース公開が必要です。良くなった Fuseforks は、
  元の村にも還ってくる形にしています
- **義務はファイル単位で止まる** — Fuseforks を部品として組み込んだより大きな
  成果物（MPL の言う Larger Work）は、**あなたの条件で配れます**（§3.3）。
  新しく書き足したファイルは最初から対象外です
- **私的な改変は私的なまま** — 自分のマシンで自分用に改変して使う分には
  公開義務は一切ありません。義務が発火するのは配布のときだけです
- コミュニティでの共同開発を歓迎します。プルリクエストは MPL-2.0 の下で
  受け入れます
