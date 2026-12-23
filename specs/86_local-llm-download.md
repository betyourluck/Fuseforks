# Spec 86: ローカル LLM をダウンロードしてモデルとして登録する — `llama-server` を子プロセスで起こし、今の互換ワイヤで繋ぐ

- 状態: **Done**（2026-12-22。起票の翌日。P4 は一部だけ実機で見て、利用者「とりあえずはこれでいいだろう」で閉じた — 見ていない項目は「P4 実機記録」に名指しした）。経緯 — **rev3・未決 0 → P3 完了**（2026-12-22。P0 = 末尾の「P0 実測記録」、P1 = 「P1 実装記録」、P2 = 「P2 実装記録」、P3 = 「P3 台帳記録」。契約は `data_contract.yaml` の `local_llm_contract`）（2026-12-21 起票 → 同日 rev2 → 同日 rev3 = 利用者「推奨どおりで P0 へ」で未決 10 を推しのとおりに閉じた。査読の窓は開けていない）
  - rev2 = 検証セッションの草稿との差分 3 点（置き場を `{app_local_data_dir}` へ / サーバーを起動ごとの乱数の鍵で守る /
    サーバーが居ないときの案内を `ErrorPayload` の印で）と、P0 の項目のうち検証で測れた 4 つ（Range 206 / `fs4` +3 /
    配布物のリダイレクト先 / `b13557` の 3 OS の digest）を書き足した。利用者「Spec 86 へ書き足す」
- 起点: 利用者（2026-12-21）—「5ch ブラウザ Ember には Local LLM をダウンロードして使う仕組みがある。Fuseforks も似たように
  Local LLM をダウンロードして、モデルとして登録できる機能が欲しい。ちょっと重そうなのでブランチを作って実現可能性を検証したい」
  → 別セッションで検証（ブランチ `probe/local-llm` `4589ea0`・記録は同ブランチの `probes/local-llm/FINDINGS.md`）→ 利用者「起票して」
- 読んだもの: Ember（kiyohken2000/5ch-browser-template `1e8772e`・MIT）の `crates/core-ai` と `apps/desktop/src-tauri/src/lib.rs` /
  Fuseforks の `Provider::OpenAiCompat`（`llm/client.rs`）・`openai_compat.rs`・`CredentialSource::NotRequired`（`model.rs`）・
  `ModelTemplate`・`template_probe.rs`（Spec 68）・`process.rs`（`command-group`）・`tools/fetch/mod.rs` のリダイレクトの扱い（Spec 78）・
  ホストの端末の棚（`jev_settings.rs` / `image_gen_settings.rs` / `settings_file.rs`）・`PRIVACY.md` の 4 と 5

## Goal

1. モデル登録の画面から、Hugging Face の GGUF ファイルを選んで**この端末へダウンロード**し、
   **そのモデルをテンプレートとして登録**できる。ダウンロードは進捗が見え、取り消せ、終わったら sha256 で確かめる
2. 登録したテンプレートを個体に当てると、アプリが推論サーバー（llama.cpp 公式の `llama-server`）を子プロセスで起こし、
   **今の OpenAI 互換ワイヤで繋ぐ**。ツール呼び出し・トークン予算・打ち切り・接続テスト（Spec 68）は今の機構がそのまま効く
3. ローカルのテンプレートを使うターンは、**モデルへの要求を 1 バイトも外へ送らない**
4. **この機能を使わない村の挙動・依存・外へ送るものは 1 つも変わらない**（ダウンロードもサーバーも、押すまで何も起きない）

## 現況（実測 2026-12-21）

- **ローカルのサーバーへ繋ぐワイヤはもう有る。** `Provider::OpenAiCompat` の doc が「ローカル互換サーバ」を名指しし、
  `CredentialSource::NotRequired` は「ローカル推論サーバなど」のための値。`openai_compat.rs` は llama.cpp / vLLM が
  `max_completion_tokens` を知らない件を既に吸収している。**利用者が自分で起こしたサーバー（llama.cpp / Ollama / LM Studio）は
  今日も `baseUrl` を書けば繋がる** — 足りないのは「モデルを取る」「サーバーを起こして止める」「`baseUrl` を起こしたサーバーへ
  向ける」の 3 つ
- **検証（`probe/local-llm`）で通ったこと**: HF の `resolve` URL から Qwen3-0.6B IQ4_XS（367,804,096 バイト）を 34.6 秒で取り、
  sha256 が HF の tree API の `lfs.oid` と一致 → `llama-server --jinja` を子プロセスで起こし `/health` まで 2.8 秒 →
  **本物の `HttpLlmBackend` + `Provider::OpenAiCompat` で、ツール呼び出し → 結果 → 本文の 1 往復が通った。ワイヤのコードは無改変**
- HF の `resolve` は `us.aws.cdn.hf.co` へリダイレクトする。HF の tree API（`/api/models/<repo>/tree/main`）は各ファイルの
  `size` と `lfs.oid`（= sha256）を返すので、目録に sha256 を手で固定しなくても検証できる
- llama.cpp 公式の配布物（`b13557`）: `win-cpu-x64.zip` 27.7 MB（`llama-server` の起動に要る分は展開で約 54 MB）/
  `win-vulkan-x64.zip` 31.1 MB / `macos-arm64.tar.gz` 17.9 MB / `ubuntu-vulkan-x64.tar.gz` 29.5 MB。
  GitHub の API が各アセットの `digest`（sha256）を返し、取得した zip と一致した。**リリースは 1 日に 10 本以上出る**
- `b13557` の CPU 版 3 つの大きさと digest（GitHub の API の値。Windows の zip は取得物の sha256 とも一致）:

  | アセット | バイト | sha256 |
  |---|---|---|
  | `llama-b13557-bin-win-cpu-x64.zip` | 27,733,200 | `d23529492f0f2118c29ada13f33ce44ef83ea5d5372cd41331b6ff80fff8d753` |
  | `llama-b13557-bin-macos-arm64.tar.gz` | 17,873,999 | `28f0daf270081767a8d38d2a5ce9baf5615251b7e3188ac7491108ac0e9b148d` |
  | `llama-b13557-bin-ubuntu-x64.tar.gz` | 24,802,613 | `2919d4bd9d67cde5151a9a1b97bc309bd6f3580424ea3e600060693fe1acce00` |

- **GitHub の配布物の URL**（`github.com/ggml-org/llama.cpp/releases/download/…`）は 302 で
  **`release-assets.githubusercontent.com`** へ渡り、そこで 200 を返す（D8 の「P0 で測る」はこれで埋まった）
- HF の CDN（`us.aws.cdn.hf.co`）は `Range: bytes=0-99` に **206** と `content-range: bytes 0-99/367804096` を返す。
  途中からの再開は技術的には可能（D4 では持たないまま）
- Fuseforks の lock には `flate2` がある。展開に `zip`（deflate のみ）で +7、`tar` で +2 crate。
  空き容量の `fs4` 1.1.1 を `fuseforks-core` へ足すと一意 crate 259 → 262（+3）。どれも `cargo tree` で数え、測った後に
  `Cargo.toml` と lock を元に戻した
- **速度**（Ryzen 7 PRO 4750U・CPU のみ・Qwen3-0.6B IQ4_XS・裏でビルドが走っていた）: 入力 170.8 トークン/秒・出力 47.7 トークン/秒。
  `fuseforks.log` の 1 周目の入力は 213 件で最小 4,820・中央値 39,096・p90 61,958 トークン →
  **0.6B でも中央値の 1 周目に約 230 秒、4B 級なら桁が 1 つ上がる**。Ember の固定値 8K のコンテキストには村の 1 周目の大半が入らない
- **Ember は推論エンジンをアプリの中にリンクしている**（`llama-cpp-2`。Vulkan / Metal）。同じ形を Fuseforks で試すと +47 crate
  （C++・cmake・libclang）・ビルド 293 秒・開発機の `RUSTFLAGS=+crt-static` と cmake の /MD が食い違ってリンクに失敗する。
  しかも `llama-cpp-2` 0.1.161 の API に**ツール定義の差し込みもツール呼び出しの解析も無い**（Ember 自身もツールを使っていない）
- Ember の取得の検査は**最初の URL のホストだけ**を見て、リダイレクト先を見ていない。空き容量の確認も無い。途中からの再開も無い

## Design

### D1. 形 — `llama-server` を子プロセスで起こし、今の互換ワイヤで繋ぐ

推論エンジンをアプリの中にリンクする形（Ember の形）と、外部ランタイム（Ollama / LM Studio）を前提にする形は採らない。

| | **採る: llama-server を子プロセス** | 採らない: アプリの中にリンク | 採らない: 外部ランタイムに任せる |
|---|---|---|---|
| ワイヤ | 今の `OpenAiCompat` のまま | 新しい `LlmBackend` を書く | 今の `OpenAiCompat` のまま |
| ツール呼び出し | `llama-server --jinja` が持つ | 書式と解析を自前で書く | ランタイムが持つ |
| Rust の依存 | 展開の分だけ（`zip` +7・`tar` +2） | +47（C++） | 0 |
| 3 OS の CI | 変更なし | Vulkan SDK・ninja・長いパスの手当て一式 | 変更なし |
| 落ちたとき | サーバーだけ落ちる（次の呼び出しで起こし直す） | アプリごと落ちる | ランタイムの問題 |
| 代償 | 取ってきた実行ファイルを走らせる（D3）・プロセスとポートの管理（D5） | ビルドの重さ・CPU の命令セット | 利用者が別のアプリを入れる。「アプリの中で完結」にならない |

外部ランタイムは**今日も繋がる**（`baseUrl` を書けばよい）ので、本 Spec はその経路に触らない。

### D2. 置き場 — 端末の棚。村には参照だけ

- モデルとサーバーの実行ファイルは **`{app_local_data_dir}/local_llm/`** に置く（rev2。rev1 は `{app_data_dir}`）。
  `models/<owner>/<name>/<file>.gguf`（P1 で `<owner>__<repo>` から変えた — `_` が両方に使えるので重なりうる）と `runtime/<llama.cpp の版>/`。GB 単位なので村を配るときに付いて回らない（`bake` は写さない）
  - **`{app_data_dir}` にしない理由**: Windows では `%APPDATA%`（Roaming）で、ドメイン環境の移動プロファイルではサインインと
    サインアウトのたびにサーバーと同期される。GB 単位のモデルをそこに置かない。`{app_local_data_dir}` は Windows で
    `%LOCALAPPDATA%`（同期されない）。macOS と Linux では `{app_data_dir}` と同じ場所になる（Tauri の `dirs` の規則。
    P0 で 3 OS の実際のパスを確かめる）。Ember も同期フォルダを避けている（`models_base_dir`）
  - ホストの `HostPaths` は今 `data_dir`（= `{app_data_dir}`）しか持たないので、`local_data_dir` を 1 欄足す。
    GUI は Tauri の `app_local_data_dir()`、CLI は D7 のとおりこの機能を使わないので持たなくてよい
- 入れたモデルの一覧は `{app_local_data_dir}/local_llm/models.json`（repo・ファイル名・sha256・大きさ・取った日時）。
  一覧はファイルと同じ場所に置く（片方だけ別の場所にあると、一覧とファイルが別々に消える形が生まれる）。
  読み書きは `settings_file.rs` の共通部分を使う（Spec 77 の A 群と同じ）
- テンプレートは `ModelTemplate` に **`local_model: Option<LocalModelRef>`**（repo とファイル名）を 1 欄足す。
  `Some` のとき、保存した `baseUrl` と鍵は使わず、起こしたサーバーの URL と鍵をメモリの表から引いて差し込む（D5）。
  `provider` は `OpenAiCompat` に固定し、保存する `credential` は `NotRequired`（画面で選ばせない。鍵は保存しない — D5）
- **保存する `baseUrl` は `http://127.0.0.1:0/v1` のような必ず失敗する値にする** — 欄を知らない旧版（v0.8.4 以前）で村を開くと
  `baseUrl` をそのまま使うので、前回のポートが偶然ほかのプロセスに当たる形を作らない（欄そのものは v0.2.4 以降の
  `UnknownFields` が保持する）
- 別の端末で開いた村で、参照しているモデルがその端末に無いテンプレートは**使えない**と名指しする（D7）

### D3. サーバーの実行ファイルを取る

- 取るのは llama.cpp の GitHub Releases の公式アセット。**版とアセット名と sha256 を OS ごとに Fuseforks のコードへ定数で固定する**
  （最新を追わない — 1 日に 10 本以上出るうえ、取ってきた実行ファイルを走らせる以上、何を走らせるかは
  Fuseforks の版が決める）。版を上げるのはコミット
- **sha256 が定数と一致したときだけ展開し、一致しなければ 1 バイトも展開しない**。これが「取ってきた実行ファイルを走らせる」
  ことの保証の全部なので、契約に凍結する
- 取得はユーザーが最初のモデルを入れるとき（または設定の「サーバーを取得」を押したとき）だけ。起動時には取りに行かない
- 展開は `runtime/<版>/` の中だけに書く（zip / tar の項目名に `..` や絶対パスがあれば全体を断る）
- 3 OS の配布物の中身（macOS の Gatekeeper・Linux の glibc / Vulkan の依存）は P0 で測る

### D4. モデルを取る

- 入力は Hugging Face の repo（`owner/name`）とファイル名（`.gguf`）。tree API で `size` と `lfs.oid` を引き、
  **sha256 はそこから取る**（目録に手で固定しない）。分割 GGUF（`-00001-of-0000N`）は範囲外（未決 4）
- 書き込みは `<file>.gguf.partial` → 終わったら sha256 → 一致したら rename。一致しなければ partial を消して失敗を名指しする
- **リダイレクトは各段でホストを検査する**（`huggingface.co` と `*.hf.co` だけ。Spec 78 と同じく `redirect::Policy::none()` +
  自前のループ）。Ember は最初の URL しか見ていない
- 進捗はイベントで画面へ（一定のバイト数ごと）、取り消しは同じ単位で見る。途中からの再開は持たない（Ember と同じ。未決ではない —
  再開は Range と部分の sha256 が要り、まず要るかを見てから。HF の CDN が Range に 206 を返すことは測った）
- 空き容量を確かめてから始める（足りなければ始めない）。std に空き容量の API が無いので crate を使う（未決 9）
- 削除はごみ箱へ（Fuseforks の規律 = 完全削除の経路を作らない）。GB 単位のファイルがごみ箱に残ることを画面に書く

### D5. サーバーの寿命とポート

- **モデル 1 つにサーバー 1 つ**。同じモデルを使う個体は同じサーバーを共有する
- 起こすのは、そのテンプレートを使う個体が起動したとき（と接続テストを押したとき）。止めるのは、使う個体が 0 になったときと
  アプリの終了時。**アプリの終了時は必ず止める**（`command-group` でプロセスの木ごと — `run` と同じ。孤児を作らない）
- ポートは起こすたびに空きを選び、`127.0.0.1` だけで待ち受ける。URL は**メモリの表**（モデル → URL と鍵）に置き、テンプレートには書かない
- **サーバーは起こすたびに作る乱数の鍵で守る**（rev2。rev1 は鍵なし）。`127.0.0.1` で待ち受けても、同じ端末のほかの
  利用者のプロセスと、ブラウザで開いたページ（DNS rebinding。Spec 25 の MCP の扉で Host と Origin を検査したのと同じ理由）が届く。
  鍵は MCP の扉の合鍵と同じく乱数 32 バイトで、**メモリの表にだけ置き、ディスクにもテンプレートにも資格情報ストアにも保存しない**
  （サーバーの寿命と同じ。起こし直せば変わる）。呼び出しの直前に URL と一緒に差し込む（`Authorization: Bearer`）
  - **鍵をコマンド行に出さない**（プロセスの一覧から読める）。**渡し方は環境変数 `LLAMA_API_KEY`**（P0 で決めた。
    `--api-key-file` も効くが、書いてから消すまでに落ちると残る。P0 実測記録）
- **子プロセスの環境は閉じる**（P0 で足した）。`llama-server` は 167 個の環境変数を引数として読み、`LLAMA_ARG_TOOLS` は
  シェル実行を含む組み込みツールを有効にする。渡すのは Windows の `SystemRoot` / `windir` / `TEMP` / `TMP` と鍵だけ。
  引数は閉じた並び（`--offline` と `--cors-origins localhost` を含む。契約 9）
  - 守れないもの: 同じ利用者として動くプロセスは、ファイルも環境もメモリも読めるので鍵を取れる。鍵が塞ぐのはほかの利用者と
    ブラウザのページだけで、そう契約に書く（保証の範囲を広く書かない）
  - 鍵を付けると、接続テスト（Spec 68）と個体の呼び出しは同じ差し込み口を通る。差し込まない経路が残ると 401 で止まるので、
    P1 のテストで留める
- 起動の待ちは `/health` が 200 を返すまで（上限は P0 で決める）。起動に失敗したら、その個体のターンは接続エラーで止まり、
  理由（実行ファイルが無い・ポート・モデルが壊れている）を名指しする
- サーバーが途中で落ちたら、次の呼び出しで 1 回だけ起こし直す（輪にしない）
- **サーバーが居ない・起こせないときの案内は、ホストが `ErrorPayload` に印を付け、画面が表示の言語で文にする**（rev2）。
  印は `localModel: { model, reason }`（`reason` は閉じた値 = `not_running` / `start_failed` / `missing_runtime` /
  `missing_model`）。画面は「ローカルのモデル {model} のサーバーが起動していません」などを辞書から組み、`missing_*` なら
  モデル登録の「ローカルモデル」の区画へ案内する。形は 2026-11-21 の `ErrorPayload.timeoutSecs` と同じで、
  **言語を知らない LLM の層は文を書かない**（`failures.md` #149）。接続拒否の生のエラー（`error sending request … refused`）だけを
  画面に出すと、利用者はサーバーがアプリの子プロセスだと知らないので直す場所が分からない
- コンテキスト長はテンプレートの `contextLength` を `--ctx-size` に渡す。上限はモデルの訓練長（GGUF の値。起こした後に
  `/props` で読めるかを P0 で測る）。`--parallel` は 1（未決 7）
- サーバーの標準出力・標準エラーは `fuseforks.log` に流さず `local_llm/server.log` へ（llama.cpp は大量に書く）

### D6. 画面

- モデル登録のダイアログに「ローカルモデル」の区画: 入れたモデルの一覧（大きさ・sha256 の先頭）・「ダウンロード」（repo とファイル名、
  推奨のリスト）・進捗と取り消し・ごみ箱へ・「このモデルでテンプレートを作る」
- サーバーの実行ファイルがまだ無ければ、最初のダウンロードの前に「推論サーバー（llama.cpp、約 30 MB）も取得します」と出す
- ローカルのテンプレートは提供元・`baseUrl`・鍵の欄を出さない（D2 で固定）。接続テスト（Spec 68）は押すとサーバーを起こして撃つ
- **速さの目安を画面に書く**（「CPU では 1 周目に数分かかることがあります。小さな村や、一部のサーヴァント向けです」）。
  数字は P0 で測った値から

### D7. GUI なし・コンテナ・村を配ったとき

- `bake` はモデルもサーバーも写さない。起動前検査（`headless_preflight`）は、ローカルのテンプレートを使う個体が居れば
  `LOCAL_MODEL_UNAVAILABLE` を名指しする（ヘッドレスでサーバーを起こす経路は範囲外。必要になったら別の Spec）
- GUI で別の端末へ村を移したとき、モデルが無いテンプレートは画面で「この端末にモデルがありません」と出し、ダウンロードへ案内する

### D8. 外へ送るもの

- **新しい送り先は押したときだけ**: `huggingface.co`（tree API と `resolve`）と CDN の `*.hf.co` / llama.cpp の配布物を取るなら
  `github.com` と、GitHub がリダイレクトする配布物の CDN `release-assets.githubusercontent.com`（2026-12-21 に測った。
  リダイレクトの検査で許すホストはこの 2 つに閉じる）。送るのは GET と通信元の IP・User-Agent
- ローカルのテンプレートを使うターンは、要求を `127.0.0.1` へしか送らない
- **新しい種類の操作**: 取ってきた実行ファイルを端末で起動する（PRIVACY.md の「5. 端末上で実行される操作」に 1 項）
- PRIVACY.md 日英の要旨・4・5 を P3 で書き直す

### D9. 計器

- `local llm download: repo=… file=… bytes=… secs=… outcome=ok|sha_mismatch|cancelled|no_space|host_refused|http_<code>|io`
- `local llm runtime: version=… outcome=ok|sha_mismatch|…`
- `local llm server: model=… event=start|ready|stop|crash port=… ms=…`
- ターンの `turn:` 行は今のまま（`backend=openai-compat`・`model=` で読める）

### D10. 単価と統計

- ローカルのモデルは単価表（Spec 41）に当たらないので、統計の被覆率から外れる。**単価を 0 で埋めるかは未決 8**
  （0 にすると「無料」と読めるが、電気代と時間は払っている）

## 未決 → 決定（rev3・2026-12-21 利用者「推奨どおりで P0 へ」）

10 個とも下の「推し」で決めた。10 は P0 の測定で `--api-key-file` か環境変数のどちらを使うかが決まる（P0 実測記録）。

1. **サーバーの実行ファイルを実行時に取るか、インストーラーに同梱するか。** 推し = 実行時に取る（使わない村の配布物を太らせない。
   同梱すると MSI が 11.4 MB から約 40 MB）
2. **版の固定の仕方。** 推し = OS ごとの版・アセット名・sha256 をコードの定数に（D3）
3. **CPU 版か GPU 版か。** 推し = Windows / Linux は CPU 版から、macOS は arm64 の公式版（Metal 込み）。Vulkan 版は P0 で 3 OS の
   起動を確かめてから選べる形を足すか決める
   → **[Spec 87](87_local-llm-gpu.md) で覆した**（2026-12-22）: Vulkan 版は CPU 用の部品も全部含むので、Windows / Linux は Vulkan 版 1 つにした。
   D6 の推奨（4B）・契約 3・4・9 の引数・「古い版は消さない」もそちらで変わった
4. **モデルの選び方。** 推し = repo とファイル名の自由入力 + 同梱の推奨リスト数件（小さい順。推奨は P0 の速度の実測から）。
   分割 GGUF は範囲外
5. **ポート。** 推し = 起こすたびに空きを選び、メモリの表で URL を解決する（D5）
6. **サーバーの寿命。** 推し = 使う個体の起動で起こし、0 体で止め、アプリの終了で必ず止める（D5）
7. **`--parallel` とコンテキスト長。** 推し = スロット 1・コンテキスト長はテンプレートの値（KV のメモリはコンテキスト長 × スロット数で増える。
   並列の個体が同じモデルを使うと直列に待つ）
8. **統計の単価を 0 で埋めるか。** 推し = 埋めない（被覆率に「単価なし」として出る今の形のまま）
9. **空き容量の crate。** 推し = `fs4`（`fuseforks-core` で +3 crate を測った）。`sysinfo` は測っていない
10. **鍵の渡し方。** → **P0 で環境変数 `LLAMA_API_KEY` に決めた**（推しから動いた。P0 実測記録）。rev3 時点の推し = `--api-key-file`（`local_llm/run/` に書き、`/health` が 200 を返したら消す）。固定するビルドに無ければ
    環境変数 `LLAMA_ARG_API_KEY`。どちらも無ければ鍵を諦めるかを決め直す（D5。P0 で測る）

## Tasks

### P0 — 測定と契約

- ~~3 OS で公式の配布物を取って展開し、`llama-server --jinja` が起動して `/health` に答えるか~~ → Windows と Linux（Docker）で起動した。
  Linux は `libgomp1` が要る。**macOS は Mach-O を読んだだけで、quarantine と Gatekeeper は未実測**（P0 実測記録）
- ~~GitHub の配布物のリダイレクト先のホスト名（D8）~~ → 測った（`release-assets.githubusercontent.com`。現況）
- ~~`--port 0` / `/props` / 起動の待ちの上限~~ → 測った（`--port 0` は使わない・訓練長は `/v1/models`・上限 120 秒）
- ~~鍵の渡し方（未決 10）~~ → 測った（環境変数 `LLAMA_API_KEY` に決めた・鍵なしは 401・`/health` だけ鍵なしで 200）
- ~~`{app_local_data_dir}` の 3 OS での実際のパス（D2）~~ → ソースで確かめた
- ~~推奨リストの候補（0.6B〜4B 級）で、中央値の入力 39K の 1 周目にかかる時間~~ → 0.6B で約 22 分。1.7B と 4B は 4K だけ測った
- ~~空き容量の crate の依存の増え方（未決 9）/ `zip` と `tar` の増え方を `cargo tree` の一意 crate で~~ →
  測った（`fs4` +3 / `zip` +7 / `tar` +2。現況）。`sysinfo` を比べるなら残る
- ~~`data_contract.yaml` に `local_llm_contract` を凍結~~ → 凍結した（不変条件 17。D2〜D5 と D8 の不変条件。特に「sha256 が一致しなければ展開しない」
  「保存する `baseUrl` は必ず失敗する値」「アプリの終了でサーバーを必ず止める」「鍵はメモリだけでコマンド行に出さない」
  「案内の文は画面が書く（`ErrorPayload` の印）」）。`ErrorPayload` の `localModel` も凍結する

### P1 — コア / ホスト

- ダウンロード（tree API・partial・sha256・リダイレクトの検査・空き容量・取り消し・進捗イベント）
- 実行ファイルの取得と展開（定数の digest・項目名の検査）
- サーバーの管理（モデルごとに 1 つ・ポート・`/health`・プロセスの木ごと止める・落ちたら 1 回だけ起こし直す・ログの置き場）
- `ModelTemplate.local_model` と、呼び出しの直前に URL と鍵を差し込む 1 箇所（クライアントの組み立て）
- `HostPaths.local_data_dir` / `ErrorPayload.localModel`（印だけ。文はコアもホストも書かない）
- 起動前検査の `LOCAL_MODEL_UNAVAILABLE`
- テスト: ループバックの HTTP スタブで tree API・リダイレクト（許すホスト / 断るホスト）・sha256 の不一致・取り消し。
  サーバーの管理は偽の実行ファイル（小さな HTTP サーバー）で起こす・止める・落ちる。偽のサーバーは鍵の無い要求に 401 を返し、
  個体の呼び出しと接続テストの両方が鍵を差し込むことを留める。サーバーが居ないときに `ErrorPayload.localModel` が付くこと

### P2 — 画面

- モデル登録のダイアログの「ローカルモデル」の区画（D6）・IPC・辞書 3 言語
- `ErrorPayload.localModel` を文にする `formatError` の腕（`timeoutSecs` と同じ並び）
- 走査テスト（ローカルのテンプレートで提供元・`baseUrl`・鍵の欄が出ないこと / 速さの目安の文が出ること）

### P3 — 台帳

- DETAIL 3 言語に節・README 3 言語に 1 行・PRIVACY 日英（要旨・4・5）・CLAUDE.md

### P4 — 実機

- 最初のモデルのダウンロードで実行ファイルも取られ、テンプレートを作って個体に当てると答えが返る（ツールを 1 回呼ぶ依頼で）
- 取り消し・sha256 の不一致（ファイルを手で壊す）・空き容量不足の表示
- アプリを閉じると `llama-server` が残らない（タスクマネージャー）/ サーバーを手で殺すと次の呼び出しで起こし直す
- ローカルのテンプレートを使うターンで外へ通信しない（`fuseforks.log` とネットワークの監視）
- 起こしたサーバーへ鍵なしで要求すると 401 になる / プロセスの一覧のコマンド行に鍵が出ない /
  サーバーを手で殺して起こし直しも失敗させると、画面に「ローカルのモデル … のサーバーが起動していません」が出る
- モデルが `%LOCALAPPDATA%` の下に置かれ、`%APPDATA%` の下には一覧も含めて何も置かれない
- macOS と Linux は未確認になる見込み（次のタグの CI と実機で）

## P0 実測記録（2026-12-21〜22）

開発機（Ryzen 7 PRO 4750U・8 コア 16 スレッド・CPU のみ）。llama.cpp `b13557`。使い捨ての Python で撃ち、結果を写してから
スクリプトは捨てた（scratchpad）。契約は `data_contract.yaml` の `local_llm_contract`（不変条件 17）・`ModelTemplate.localModel`・
`ErrorPayload.localModel`・`headless_host_contract` の拒否 `LOCAL_MODEL_UNAVAILABLE`。

### 配布物の中身

| | Windows zip | macOS tar.gz | Linux tar.gz |
|---|---|---|---|
| digest（現況の表） | 一致 | 一致 | 一致 |
| 項目 | 52（すべて通常ファイル・平ら） | 62（通常 43・**シンボリックリンク 18**・先頭 `llama-b13557/`） | 62（通常 51・**シンボリックリンク 10**・先頭 `llama-b13557/`） |
| 展開後 | 72.7 MB | 46.2 MB | 63.4 MB |
| 名前の異常（`..`・絶対・`\`・`:`） | なし | なし | なし |

- **リンクは全部、同じ階層の素のファイル名を指す**（`libllama.so.1 -> libllama.so.1.2.0` など）。Linux の `llama-server` は
  `RUNPATH = $ORIGIN`、macOS は依存が `@rpath/…1.dylib` + `rpath = @loader_path` なので、**リンクを作らずに展開すると起動しない**。
  契約 4 で「同じ階層の素のファイル名で、行き先がアーカイブ内の通常ファイルに届くもの」だけ作る形にした
- Windows の zip は CPU の命令セット別の `ggml-cpu-*.dll` を 15 本持ち、起動時に合うものを読む

### Windows で起こしたサーバー

- **`--port 0` は動く**が、選ばれたポートはログの 1 行「listening on http://localhost:63069」にしか出ない（`127.0.0.1` で
  待ち受けていても表記は `localhost`）。ログの文面に寄りかからず、こちらで空きを選んで渡す（契約 11）
- **鍵**: `--api-key-file` も環境変数も効いた。**環境変数の名前は `LLAMA_API_KEY`**（rev2 に書いた `LLAMA_ARG_API_KEY` ではない —
  ヘルプの `(env: …)` で確かめた）。鍵ファイルは `/health` の 200 の後に消してもサーバーは鍵を覚えている。鍵はログに出ない
  （両方の起動のログを全文検索して 0 件）
- **鍵なし**: `/health` だけ 200、`/v1/models`・`/props`・`/slots`・`/metrics` は 401、誤った鍵も 401。起動の待ちは鍵なしで書ける
- **環境を空にすると起動しない** — Winsock がソケットを作れず「couldn't bind HTTP server socket」で終わる。`SystemRoot` /
  `windir` / `TEMP` / `TMP` を渡せば起動する（`run` の `PASSED_ENV` と同じ形。#98 の家族）
- **引数で読める環境変数が 167 個ある**（ヘルプの `(env: …)` を数えた）。うち `LLAMA_ARG_TOOLS` は**シェル実行・ファイル書き込みを
  含む組み込みツール**を、`LLAMA_ARG_UI_MCP_PROXY` は MCP の中継を、`LLAMA_ARG_HOST` は待ち受けのアドレスを、
  `LLAMA_ARG_MODEL_URL` / `HF_TOKEN` は取得を変える。**利用者の環境を子へ引き継ぐと、こちらの引数の外で振る舞いが変わる**
  → 環境は閉じる（契約 8）。`--offline` も付ける（ネットワークへ出ない）
- **CORS の既定は `*` で、どの Origin にも `Access-Control-Allow-Origin` をそのまま返す**（起動時に llama.cpp 自身が
  「no API key is set and CORS allows all origins」と警告する）。`--cors-origins localhost` を付けると、ほかの Origin は 403・
  事前要求は ACAO なしの 200、Origin を付けないこちらの要求は 200。付ける（契約 9。鍵と二重の守り）
- `/` は 415（この版の配布物は Web UI を配っていない）
- **訓練長**は `/props` には無く、`/v1/models` の `data[0].meta.n_ctx_train`（鍵つき）にある（Qwen3-0.6B = 40,960）。
  `/props` は `default_generation_settings.n_ctx`（いまの `-c`）と `total_slots` を返す
- `--help` に `--tools`（`read_file` / `exec_shell_command` / `write_file` …）・`--ui-mcp-proxy`・`-hf` / `-mu`（取得）・
  `--models-dir`（ルーター）がある。どれも渡さない（契約 9）

### 起動の待ち（`/health` が 200 になるまで）

| モデル | `-c` | 秒 |
|---|---|---|
| Qwen3-0.6B IQ4_XS | 4,096 | 1.2〜1.6 |
| Qwen3-0.6B IQ4_XS（最初の読み込み） | 40,024 | 10.5 |
| Qwen3-1.7B IQ4_XS | 5,120 | 1.3 |
| Qwen3-4B-Instruct-2507 IQ4_XS | 5,120 | 2.2 |
| Qwen3-0.6B（Linux・Docker の bind mount 越し） | 4,096 | 13.8〜15.2 |

最初の読み込み（OS のファイルキャッシュに無い）と遅いディスクを見込んで、上限は 120 秒にした（契約 12）

### 速さ（入力の処理。`/completion` の `timings`・`cache_prompt: false`）

| モデル（IQ4_XS） | 入力 4K | 入力 16K | 入力 38K |
|---|---|---|---|
| Qwen3-0.6B | 167 tok/s（24 秒） | 55 tok/s（4 分 52 秒） | **29 tok/s（22 分）** |
| Qwen3-0.6B `-fa on` | — | 72 tok/s（3 分 43 秒） | — |
| Qwen3-1.7B | 116 tok/s（34 秒） | — | — |
| Qwen3-4B-Instruct-2507 | 45 tok/s（89 秒） | — | — |

- **入力が長いほど遅くなり、検証の「中央値の 39K に約 230 秒」（短い入力の 171 tok/s から割った値）は 6 倍外れていた。**
  村の 1 周目の中央値（39K）は **0.6B でも入力の処理だけで約 22 分**。1.7B と 4B の長い入力は測っていない（1 時間を超える見込みで止めた）
- 出力も入力が長いほど落ちる（0.6B で 10.9 → 1.8 → 1.4 tok/s）
- flash attention を明示すると 16K で +31%。既定（auto）では CPU で有効にならない。引数に足すかは P1 で 3 OS を見てから
- **帰結**: CPU のローカルモデルは「村の個体を置き換える」ものではない。プロンプトの小さい個体（Soul.md・スキル・MCP の少ない個体）か、
  外へ送れない資料を読む個体向けで、D6 の速さの目安の文はこの表から書く。推奨リストは 0.6B / 1.7B / 4B の 3 段で、
  4B は「入力 4K で 1 分半」と書く

### Linux（Docker・`b13557` の `ubuntu-x64`）

- 必要な glibc は 2.34、GLIBCXX は 3.4.30（Ubuntu 22.04 以降・Debian 12 で足りる）
- **最小のコンテナでは起動しない**: Ubuntu 22.04 / 24.04 は `libgomp.so.1` が無い、Debian 12 slim は加えて `libssl.so.3` /
  `libcrypto.so.3` が無い。入れると起動し `/health` まで 14〜15 秒。デスクトップの環境に入っているかは測っていない
  → 起動できなかったときは `server.log` の「error while loading shared libraries: X」から名前を取り、`missing_library` で名指しする
  （契約 14）。deb / rpm の依存に足すのは採らない（使わない人の依存が増える = Goal 4）
- `env -i`（空の環境）で起動した。`LD_LIBRARY_PATH` は要らない（RUNPATH が `$ORIGIN`）

### macOS（Mach-O を読んだだけ。実機では動かしていない）

- 全部の実行ファイルとライブラリが **ad-hoc 署名の arm64**（コード署名はあるが証明書の署名は無い）。最低 OS は **macOS 13.3**
  （`LC_BUILD_VERSION`。SDK 26.5）
- `/usr/lib/librdma.dylib` を参照するが**弱い参照**なので、無い OS でも読み込みは落ちない
- システムの依存は Foundation / Metal / MetalKit / CoreFoundation / Security / libc++ / libSystem / libobjc だけ
- **未実測**: reqwest で書いたファイルに `com.apple.quarantine` が付くか、Gatekeeper が ad-hoc 署名の実行ファイルを止めるか。
  付いても外して通す経路は作らない（契約 17）。P1 で手動の workflow（`verify-*.yml` と同じ形）を足して macOS のランナーで見るか、
  P4 と次のタグの CI で見る

### `{app_local_data_dir}` の場所（Tauri 2.11.5 の `path/desktop.rs` と `dirs` 6.0.0 のソース）

| OS | 場所 | `{app_data_dir}` との関係 |
|---|---|---|
| Windows | `%LOCALAPPDATA%\jp.outcasts.fuseforks`（今は `EBWebView\` だけがある） | 別（Roaming） |
| macOS | `~/Library/Application Support/jp.outcasts.fuseforks` | 同じ |
| Linux | `$XDG_DATA_HOME` か `~/.local/share` の下の `jp.outcasts.fuseforks` | 同じ |

macOS と Linux では `world.json` などの棚と同じフォルダに `local_llm/` ができる。今の棚に同じ名前のものは無い

### P0 で決めたこと（rev3 の決定から動いたもの）

- **未決 10（鍵の渡し方）は環境変数 `LLAMA_API_KEY` にした**（推しは `--api-key-file` だった）。どちらも効いたが、ファイルは書いてから
  消すまでの間にアプリが落ちると鍵が残る。プロセスの環境はファイルと同じく同じ利用者にしか読めない（Linux の `/proc/<pid>/environ` は
  所有者だけ。コマンド行と違う）ので、守れる範囲は同じでディスクに残らない
- `--cors-origins localhost` と `--offline` を引数に、子の環境を閉じることを契約に足した（rev3 の D5 には無かった）
- 未決 3（CPU 版か GPU 版か）は CPU 版で始める。Vulkan 版はこの P0 で測っていない（決定は変えない）

## P1 実装記録（2026-12-22）

コミットは `9fbbb8b`（コア）と、この記録のコミット（ホストと GUI の配線・台帳）。

### コア（`crates/fuseforks-core`）

- `model.rs` — `LocalModelRef { repo, file }` と `ModelTemplate.local_model`（**`None` は書き出さない** = ローカルを使わない
  村の `world.json` はバイト等価）。`LOCAL_MODEL_BASE_URL = "http://127.0.0.1:0/v1"`（必ず失敗する値）
- `llm/local.rs` — `LocalModelHost`（ホストが実装する口）/ `LocalLlmBackend`（**呼び出しのたびに**入口を引き、入口が同じなら
  HTTP バックエンドを使い回す。`chat` / `chat_cancellable` / `chat_once` の 3 つとも同じ口を通る）/ `LocalModelReason`（閉じた 5 値）。
  `LocalEndpoint` の `Debug` は鍵を伏せる
- `HttpLlmBackend::new_direct` — **プロキシを通さない**クライアント。reqwest の既定はシステムのプロキシ設定に従うので、
  `127.0.0.1` へ向かう要求と鍵をプロキシへ送りうる（P1 で気づいて契約 15 に足した）
- `LlmError::LocalModel`（code `LLM_LOCAL_MODEL`・非一過性）/ `ErrorPayload.local_model = { model, reason }`（文は画面）/
  `HttpBackendFactory::with_local_models`（ホストが無い起動では `not_running`）/ 接続テストの判定は `Config` へ写す
- `headless.rs` — 拒否 `LOCAL_MODEL_UNAVAILABLE`（秘密の検査は重ねない）

### ホスト（`crates/fuseforks-host/src/local_llm/`）

- `mod.rs` — `LocalLlmPaths`（`{app_local_data_dir}/local_llm/`）/ 名前の検査 `validate_ref` / `models.json` の一覧 /
  `download_model`（tree API → 取得 → 一覧へ記録。同じ sha256 のファイルが既にあれば取り直さない）/ `trash_model`（ごみ箱）/
  `spawn_reconcile`（個体の状態が変わるたびに、起動中・稼働中の個体が使わないサーバーを止める）
- `fetch.rs` — `HostPolicy`（閉じたホストの表 2 つ + テスト用の `Custom`）/ リダイレクトの各段の検査 / `.partial` → sha256 と大きさ →
  rename / 空き容量（`fs4`）/ 取り消しと 1 MiB ごとの進捗
- `archive.rs` — zip は平ら、tar は先頭の 1 階層を落とす。全項目を検査してから書く（断ったら 1 項目も書かない）。
  リンクは同じ階層の通常ファイルに届くものだけ（Windows では行き先の中身を写す）。合計 256 MiB・512 項目まで
- `runtime.rs` — `b13557` の 3 OS の版・アセット名・大きさ・sha256 の定数 / `install`（取得 → `.extracting/` へ展開 → rename）
- `server.rs` — `LocalServers`（`LocalModelHost` の実装）。環境を閉じて鍵だけを渡す・閉じた引数・空きポートと bind の選び直し
  （3 回）・`/health` の待ち（120 秒）・落ちていたら次の呼び出しで 1 回だけ起こし直す・`server.log` の末尾から
  `missing_library` / bind を読む・Windows はジョブオブジェクトで木ごと止まる（`kill_on_drop`）
- `HostPaths::with_local_data_dir` / `Host.local_llm` / `Host::shutdown_local_llm`
- GUI — `app_local_data_dir()` を渡す / `RunEvent::Exit` で `shutdown_local_llm`

依存はホストに `zip`（展開だけ = `deflate-flate2`）・`tar`・`flate2`・`fs4`・`sha2`・`command-group`・`async-trait`・`trash`。
ホストの一意な crate は 266 → 275（+9。`zip` の `deflate` は圧縮側の zopfli / zlib-rs まで連れてくるので外した）

### Spec から変えたこと

- **モデルの置き場を `models/<owner>__<repo>/` から `models/<owner>/<name>/` へ**（契約 1）— owner と name の両方に `_` が
  使えるので、`__` でつなぐと別の repo が同じフォルダに重なりうる
- **サーバーは最初の呼び出しで起こす**（D5 の「使う個体が起動したとき」ではない）。起動の時点で起こすと、使わずに止める個体の
  ためにも数 GB を読み込む。代償は最初のターンが読み込みを待つこと（P0 実測 1〜15 秒）。止めるのは D5 のとおり、個体の状態が
  変わったときに使われていなければ
- 同じモデルを別のコンテキスト長のテンプレートで使うと起こし直す（`-c` は起動時にしか決められない）
- 鍵は UUID v4 を 2 つ（244 bit。扉の合鍵と同じ源）。契約の「32 バイト」を直した

### テスト

- コア: 結合 `tests/local_model_backend.rs` 4 本（鍵の差し込み・入口の切り替え・`chat_once` も同じ口・印と理由・ホストなしは
  `not_running`・欄を書き出さない）+ 単体 1 本（起動前検査）
- ホスト: 結合 `tests/local_llm.rs` 11 本 + 単体 9 本。偽のサーバーは Python（`tests/support/fake_llama_server.py`。`-I` で起こす）—
  `llama-server` と同じ引数を受け、受け取った環境変数の名前を書き残し、鍵の無い要求に 401 を返し、`/quit` で落ちる
- **変異 7 つのうち 6 つは予測どおり**（環境を閉じない / ホストの検査を外す / sha256 を見ない（2 本）/ zip の名前を見ない /
  bind を読まない / 落ちたのを見ない）。**M7（リンクの行き先が素の名前かの検査を外す）は生き残った** — 外を指す行き先は、
  そのあと「アーカイブ内の通常ファイルに届くか」でも必ず落ちる（行き先の候補は検査済みの素の名前だけ）。二重の網として両方残す
- 最初は「落ちたら起こし直す」を `stop()`（表から外す）で確かめており、**プロセスが外で落ちた経路を通っていなかった**。
  偽のサーバーに `/quit` を足して直した（M6 はその後に回して赤）
- Windows: コアの単体 1,151 本・影響のある結合 10 バイナリ・ホスト 8 バイナリ 135 本・clippy 0。Linux（Docker `rust:1-bookworm`。
  `libdbus-1-dev` を入れて）: ホストの単体 84 本と結合 11 本・コアの結合 4 本（本物のシンボリックリンクと権限 0755 を含む）

### P1 で残したもの（P2 以降）

- 取得の進捗と取り消しを画面へ運ぶ IPC とイベント、推奨リスト、「このモデルでテンプレートを作る」（P2）
- macOS の quarantine と Gatekeeper は未実測のまま（P4 / CI）
- **Unix でアプリが落ちたときはサーバーが残りうる**（Windows のジョブオブジェクトに当たる仕組みが無い。正常な終了の経路では止める）
- 起こしている間（最大 120 秒）は、ほかのモデルの入口を引く呼び出しも待つ（表の Mutex が 1 本）

## P2 実装記録（2026-12-22）

### ホストとコア

- `local_llm/manage.rs` — `LocalModels`。取得を同時に 1 つだけ走らせ、進みと結末を `watch` で持つ。画面を閉じても続く。
  `start`（モデル、または推論サーバーだけ）/ `cancel` / `dismiss` / `view` / `trash` / `shutdown`。始められない理由
  （`busy` / `bad_name` / `unsupported`）も、止まった理由（13 値）も、消せない理由（`in_use`）も閉じた値で返し、文は画面が書く
- IPC 5 本（`get_local_llm` / `start_local_download` / `cancel_local_download` / `dismiss_local_download` /
  `trash_local_model`）とイベント `local-llm://download`
- **P1 の穴を 4 つ直した**
  - 一覧を取得の**前**に読んで**後**に書いていた — 数分の取得の間に消したモデルが一覧へ戻る。書く直前に読み直す
  - 提供元・接続先・認証の固定（契約 2）が画面任せだった — `World::upsert_template` の 1 箇所で固定する
    （`ModelTemplate::pin_local_model`）
  - アプリが取得の途中で落ちると、GB 単位の `.partial` がどの画面にも出ないまま残る — 次に取得を始めるときに消す。
    正常な終了では取り消して消す
  - tree API を待つ間は取り消しが効かなかった
- repo にファイルが無い形を `unexpected` から分けた（`file_not_found`）
- `LocalServers::running_now` — サーバーを起こしている間（最大 120 秒）は錠が塞がるので、画面の一覧は待たずに空で答える

### 画面

- モデル登録のダイアログの左下に「ローカルモデル…」、右側に `LocalModelsPane.vue`（速さの目安・進みと取り消し・入れたモデル・
  推奨 3 つ・repo とファイル名の自由入力。ファイルのページの URL を貼ると 2 つの欄へ割る）
- 「テンプレートを作る」は下書きを開くだけで、保存は人が押す。値は `lib/localModels.ts` の `localTemplateDraft` =
  コンテキスト長 16,384・最大出力 4,096・**タイムアウト 1,800 秒**（0.6B でも入力 16K に約 5 分 = 外の接続先の既定 300 秒では
  動いているのに切れる）・**試行 1 回**（頭からやり直しても同じだけ待つ）
- ローカルのテンプレートでは接続先・プロトコル・API キーの欄を出さない。この端末にモデルが無ければ名指しし、ダウンロードの欄へ案内する
- `formatError` に `localModel` の腕（理由 5 つ × 3 言語）。閉じる確認に「ダウンロードは取り消されます」の行
- `isTemplateDirty` は `localModel` だけ中身で比べる — 保存のたびに取り直した一覧は別の実体になるので、`!==` のままだと
  保存しても未保存のままになり、接続テストが押せなくなる
- **Hugging Face は存在しない repo にも 401 を返す**（2026-12-22 に確かめた）。同意の要るモデルは tree API が 200、
  `resolve` が 401。どちらも「名前が違うか、同意が必要なモデル」の 1 文にした

### 確かめたこと

- テスト: ホストの結合 6・単体 1、コアの結合 1、画面の単体と走査 23。変異 12（Rust 5・画面 7）はどれも予測したテストだけが赤
- Windows: ホストの全テスト・コアの単体 1,151 本・関係する結合 4 バイナリ・vitest 1,586 本・vue-tsc 0・clippy 0。Linux（Docker）:
  ホストの単体 85 本と結合 17 本・コアの結合 5 本。コアの結合テスト全部は回していない（コアの変更は保存の入口の 1 行だけ）
- **本物の取得元で通した**（使い捨ての example。Windows・CPU）: GitHub から推論サーバー → 展開 5.5 秒 → Hugging Face から
  Qwen3-0.6B 33 秒 → 起動 1.0 秒 → `chat/completions` が 200。P1 のテストはスタブだけで、本物の配布物をこのコードで
  取ったのはこれが初めて
- 画面は IPC だけを偽物にした使い捨てのページで見た（空・入れた後・取得中・失敗・テンプレート・モデルなし。3 言語。ダークだけ）。
  **Tauri の窓での操作は未確認（P4）**

### P2 で残したもの

- ライトテーマの見た目と、Tauri の窓での一連の操作（P4）
- コンテキスト長 16,384 で確保するメモリの量は測っていない（画面には「大きくするほど増える」とだけ書いた）
- 推論サーバーの版を上げた後の、古い版のフォルダ（約 70 MB）は消していない
- 途中で止まった接続（応答が来ないまま切れない）は、取り消すまで待ち続ける

## P3 台帳記録（2026-12-22）

- **PRIVACY 日英**: 要旨の例外を 2 つに（web の取得と、ローカルモデルのダウンロード）/ 2 の表に `local_llm/` / 3 に使い捨ての鍵 /
  4 と 4-1 に行き先 / **4-7 を新設**（送信先の表・送るもの・モデルへの要求は端末の外へ出ない・**ツールと別のエージェントへ渡した答えは
  外へ出る**）/ 5 に「ダウンロードした実行ファイルを起動する」/ 6 に記録しないものと `server.log` / 8 に消し方（ワークスペースの外なので、
  ワークスペースを消しても残る）
- **DETAIL 3 言語**: 節「ローカルモデル」（ワイヤ層の末尾、API キーの置き場の前）・ディレクトリ木・端末の棚（`startup.json` と
  `editor.json` も抜けていたので日英に足した）・GUI なしの拒否の表・`bake` が写さないもの・終了の確認
- **README 3 言語**: 1 行（173 / 173 / 171 行）と、Ollama / LM Studio の文を「自分で立てたサーバー」へ（2 つの使い方を分ける）
- **`server.log` を PRIVACY に書く前に確かめた**（使い捨てのスクリプト。固定した版・契約 9 の引数・ツールつきの
  `/chat/completions`・目印の文字列）: 普通の応答・ツール呼び出し・途中で切れたツール呼び出し・コンテキスト長の超過（400）・鍵の誤り（401）の
  どれでも、依頼文・システムの文・ツールの説明・鍵は載らなかった。**壊れたツール引数を送ると 500 になり、エラーの行に引数の断片が載る**
  （Fuseforks が送る引数は JSON として組み直したものなので、普通は起きない）
- **`server.log` に上限が無かったので 8 MB を足した**（`open_server_log`。起こすときに超えていれば空から。単体 1 本）
- `data_contract` の追従漏れ 2 つ: 契約 13 の「使う個体の起動で起こす」（P1 で最初の呼び出しに変えた）/ 端末の棚の列挙に
  `image_gen.json`（Spec 76）と `local_llm/` が無かった
- **ランディングページは触っていない**（まだ配布物に入っていない機能を名乗らない）。次のタグを公開するときに、「OllamaやLM Studio等の
  ローカルLLM」のカードと FAQ、外向き通信の FAQ へ足す

## P4 実機記録（2026-12-22）

開発ビルド（`app=0.1.0 profile=debug`・Windows・開発機の CPU）。ロボットくん１号（`agent_2`）に Qwen3 0.6B を当てて 2 ターン。

| 項目 | 結果 |
|---|---|
| ダウンロード | `local llm runtime: version=b13557 outcome=ok ms=5029` → `local llm download: … bytes=367804096 secs=33 outcome=ok` |
| 起動と応答 | 最初の発話の直後に `event=start` → 2.7 秒後に `event=ready` → 利用者へ返答。`backend=openai-compat`・`stop=-` |
| 続きのターン | 2 ターン目は `prompt=8697 cached=8521`（前のターンの `prompt` と一致）で、入力の処理は 68 秒 → 2.4 秒 |
| 鍵の無い要求 | `/v1/models` と `/v1/chat/completions` が 401（`/health` だけ 200） |
| コマンド行 | 鍵は出ていない。`--host 127.0.0.1`・`--offline` で、待ち受けも `127.0.0.1` の 1 つだけ・外への接続 0 |
| 置き場 | `%LOCALAPPDATA%` の下だけ。`%APPDATA%` の下にモデルも一覧も無い |
| アプリの終了 | 動いたままアプリを閉じると `event=stop`（13:46:48.809）。直後に見て、`llama-server` のプロセスも待ち受けのポートも、書きかけの `.partial` も無い |

**速さの内訳**（`server.log`）: 「こんにちは」の 1 ターンに 130 秒。入力 8,521 トークンに 68 秒（125 tok/s）、**出力 307 トークンに 62 秒**
（5.0 tok/s）。返答は 93 字なので、出力の大半は画面に出ない思考と読める（中身は見ていない）。P0 と画面の数字は**入力の処理だけ**で、
出力の時間を数えていない。

**0.6B は会話の役に立たない**（利用者 —「小さいのだとほとんどなにを言ってるのかわからない」）。「こんにちは」に、プロンプトの
入退室の節（agent_3 のターンが打ち切られた、という知らせ）をそのまま述べ、「なにを言っているんだ？」にも同じ内容を繰り返した。
入力 8,521 トークンのうち利用者の言葉は 5 字で、残りの文脈と依頼を区別できていない。推奨の一番上に置いている意味は
「動くことを確かめる」までで、使うなら 4B から。4B の答えの質は見ていない。
→ 同日、推奨リストの 0.6B に「動作の確認向け。会話には小さすぎるので、4B 以上を選んでください」を添えた（`RecommendedModel.trialOnly`・辞書 3 言語・
走査 1 本、変異 1 回で赤）。DETAIL 3 言語にも同じことと、答えの生成の時間が表に入っていないことを書いた。

**見ていない項目**: ツールを 1 回呼ぶ依頼 / 接続テスト / 取り消し・sha256 の不一致・空き容量不足の表示（単体と結合テストにはある）/
サーバーを手で殺したときの起こし直し / ライトテーマ / macOS・Linux の実機。

### 次の材料: GPU（→ 同日 [Spec 87](87_local-llm-gpu.md) として起票）

利用者 —「やっぱり GPU で動かすようにはしたい」。CPU では、答えの質が足りる大きさ（4B 以上）が遅すぎて使えない、が動機。

- 配布物は同じ版の `llama-b13557-bin-win-vulkan-x64.zip`（31 MB・sha256 `38233f6c…cd867`）。NVIDIA でも AMD でも動く。CUDA 版は
  本体 240〜408 MB + 部品 391〜426 MB で、NVIDIA だけ
- 開発機の内蔵 GPU では、0.6B・入力 4,000 で 167 tok/s（CPU 版 133）= 約 1.25 倍しか速くない。**独立した GPU は未測定**
- 測る道具は `extra/local-llm-bench/bench.ps1`（git の対象外・単体で動く）。CPU 版と Vulkan 版を同じ引数で 0.6B / 4B・入力 4K / 16K / 38K で
  比べ、GPU に載った層の数も出す。利用者がゲーミング PC で回した（下の表）
- **独立した GPU の実測**（2026-12-22 利用者。Ryzen 7 7700X・32 GB / RTX 2080 SUPER 8 GB（空き 7,429 MiB）・`b13557` の Vulkan 版。
  コンテキスト長は入力 + 1,024。入力は同じ段落の繰り返しなので、答えの質は見ていない）:

  | モデル | 入力 | CPU 入力の処理 / 出力 | Vulkan 入力の処理 / 出力 | GPU に載った層 |
  |---|---|---|---|---|
  | 0.6B | 4,000 | 5.7 秒 / 34.2 tok/s | 12.0 秒 / 142.4 tok/s | 29/29 |
  | 0.6B | 16,000 | 72.6 秒 / 8.4 | 1.9 秒 / 133.1 | 29/29 |
  | 0.6B | 38,000 | 388.1 秒 / 3.1 | 7.0 秒 / 76.4 | 29/29 |
  | 4B | 4,000 | 19.5 秒 / 12.9 | 7.0 秒 / 73.5 | 37/37 |
  | 4B | 16,000 | 193.1 秒 / 5.1 | 6.3 秒 / 58.4 | 37/37 |
  | 4B | 38,000 | 飛ばした（8 分超の見込み） | 31.1 秒 / **4.7** | **29/37** |

  - 4B・入力 16,000 で、入力の処理が約 31 倍、出力が約 11 倍
  - **メモリに載りきらないと出力が崩れる** — 4B・38,000 は 37 層のうち 29 層だけが GPU で、出力は 58 → 4.7 tok/s。入力の処理はまだ速い
  - 入力 4,000 の行だけ遅いのは、その大きさのバッチのシェーダーを初めて作った時間が混ざったため（推定。長い入力のほうが短い時間で
    終わっている。測る前の空回しは 33 トークンで、この準備を済ませられていなかった）
- 決めること: 版の選び方（自動で見分けるか、画面で選ばせるか）/ GPU のメモリに載りきらないとき
  （コンテキスト長を下げるか、会話の記憶 = KV を q8 に量子化して半分にするか。後者は未測定）/ 推奨のモデルを大きくするか

### 準備の判定に鍵を使う（2026-12-23。v0.9.0 の後・次の版から）

契約 12 は「鍵なしの `/health` が 200 を返すまで待つ」だったので、**同じポートを別のプログラムに取られると、相手を自分のサーバーと取り違えた**
（テストを 16 個同時に 48 回まわして 1 回。`failures.md` #166）。`is_our_server` を足し、`/health` の 200 の後に `/v1/models` が
**鍵なしで 401・起動ごとの鍵で 200** になることまで見る。鍵が通ることだけを見る形にしなかったのは、何にでも 200 を返すプログラムが通るため。

- 偽サーバーに 2 つの形（`port-taken` = 別の鍵を求める相手 / `port-taken-open` = 何にでも 200 を返す相手）を足し、直す前に赤を確かめた。
  確認を 1 段ずつ外す変異は、それぞれ片方の形だけで赤
- 本物の `llama-server`（`b13557`・Qwen3 0.6B・Windows の CPU）で 3 回起こし、1.3〜2.1 秒で準備ができて応答も 200

## Notes

1. **Ember の実装は検証の記録（`probe/local-llm` の FINDINGS.md）が正**。本 Spec に写したのは差し込みに効く部分だけ
2. **検証の一時ファイル**（`C:\tl`・`C:\tl2`・`C:\tf`・検証セッションのスクラッチパッドの 368 MB のモデルと llama.cpp の展開物）は
   起票の時点で残っている。P0 で測り直すので使い回さない
3. 速さは本 Spec の外の問題で、機構では解けない。ローカルは「外へ送らない」「提供元の API キーが要らない」ことに価値がある個体
   （秘匿の資料を読む・オフライン）向けで、村全体を置き換えるものではない、と画面と DETAIL に書く
4. **rev2 の出どころ**: 検証セッションも同じ時刻に Spec 86 の草稿を書いていた（二重起票を避けてコミットしていない）。
   草稿のうちこの Spec に無かった 3 点（置き場・鍵・案内）を D2 と D5 へ移した。草稿の鍵は「資格情報ストアに保存」だったが、
   サーバーの寿命と同じでよく、保存すると漏れる場所が 1 つ増えるので、rev2 ではメモリだけにした
