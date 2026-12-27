# Spec 83: Soul.md と Agent Skills — 人格のファイルと、必要なときに読む手順を分ける

- 状態: **Done**（2026-12-17。P5 = 配布版の普段使いとログで確認。旧版で開く項目と移行の案内のカードは踏んでいない — 末尾の「P5 実機記録」）。以下は経緯 — rev2・未決 0 → P0〜P4 完了（2026-12-12 起票 → 同日、利用者が未決 3 つを推しのとおりに裁定 → 同日 P0 =
  `data_contract.yaml` の `skills_contract`（不変条件 12）ほか → 同日 P1 = コアの Soul → 同日 P2 = コアの Skills → 同日 P3 = 画面 → 2026-12-13 P4 = 台帳（bake が `skills/` を写していなかった穴を同時に直した）。記録は末尾の
  「P0 契約記録」「P1 実装記録」「P2 実装記録」「P3 実装記録」「P4 台帳記録」。**画面（P3）が入るまで、画面は撤去した `"skill"` / `"construct"` を送るので、P1〜P3 は同じ版で出す**。
  査読は開けていない）
- **覆し（2026-12-27）**: [Spec 89](89_skill-multi-file-draft.md) — P3 の AI 下書き（SKILL.md だけ・付属のファイルは作れない）は、付属のファイルもまとめて作る形へ
- 起点: 利用者（2026-12-12）—「SKILL.md と Construct.md の区別が曖昧で、SKILL は最近の Skill の定義とかなり違う。
  一般の Skill の定義に合わせたい。スキルの作成はタイトルバーの役職の隣にスキルのメニューを作り、ダイアログで追加する。
  Construct.md は Muse や OpenClaw に合わせて Soul.md という名前にして、人格を書くのだと分かる名前にしたい」
- 調査だけのターンを 1 回取った（`config_store.rs` の `compose_system_prompt` / `model.rs` の `ConfigFileKind`・
  `AgentRoleDefaults` / `orchestrator/lifecycle.rs` の役職の流し込み / `assist.rs` の `AssistKind` / `bake.rs` /
  画面の `MarkdownEditor.vue`・`RoleDialog.vue`・`TitleBar.vue`・`types.ts` / 実際の村の 15 体のファイル /
  agentskills.io の仕様本文 / OpenClaw と Muse の SOUL.md）。下の「現況」がその結果
- 同日の裁定: Claude Code の拡張のうち受け入れるのは `disable-model-invocation` と `$ARGUMENTS` の 2 つ（D6）

## Goal

1. 個体の人格は **`Soul.md`** に書く。毎ターン全文がシステムプロンプトの安定部に入る（今の Construct.md と SKILL.md の役）
2. スキルは **agentskills.io の Agent Skills の形**（`<name>/SKILL.md` + 任意の付属ファイル）で、村で共有する置き場に置く。
   プロンプトに入るのは名前と説明の目録だけで、本文は使うときに読む
3. スキルを使う経路は 2 つ — モデルが目録を見て読みに行く / 利用者が入力欄の先頭で `/名前` と打つ
4. スキルはタイトルバーの「役職」の隣の「スキル」から、ダイアログで作る・取り込む・直す。個体ごとに使うスキルを選ぶ
5. **移行で振る舞いを変えない。** 既存の村は、更新した直後に各個体へ送る中身が見出し以外変わらない（D2）
6. Claude Code のスキルのフォルダを、そのまま村へ持ち込める（受け入れない欄はエラーにせず「この村では効かない」と出す）

## 現況（実測 2026-12-12）

- `compose_system_prompt` は毎ターン「条例 → あなたについて → 作業フォルダ → 接地 → `## Construct` + Construct.md →
  `## Skill` + SKILL.md」を全文入れ、ここまでを安定部（`stable_len`）にする。その後に顔ぶれと `## Memory`。
  **SKILL.md は「使うときに読む手順」ではなく、2 枚目の常時ファイル**
- 実際の村（15 体）の書き分けは利用者の想定と逆に近い:
  - SKILL.md = 役割・顔ぶれ・人格（例: ザリの冒頭は「# 役割 … # 顔ぶれ」）。859〜24,319 字
  - Construct.md = 運用の規則（例: ザリの冒頭は「## 記憶（Memoria）の使い方」）。無い個体が 4 体
  - 一般の Skill に近いのはウォーレンの SKILL.md（24,319 字・「企業への投資や銘柄について聞かれたとき」の手順）
- 役職の雛形 `AgentRoleDefaults.construct`（`world.json` の欄 `construct`）は、新規作成のときだけ Construct.md へ写される
  （`lifecycle.rs` の 1 箇所）。画面は `RoleDialog.vue` の「Construct.md」の欄
- Spec 63 の AI 下書きは `AssistKind = skill | construct | judge`。`Record::Assist.draft_kind` に `"skill"` / `"construct"` が
  保存済みの会話に残っている。下書きの指示文は「この村の SKILL.md は毎ターン全文が入る」と書いている
- `bake` は Construct.md と SKILL.md を個体の設計のファイルとして写す（`agent_design_files`）
- 画面: `ConfigFileKind = "skill" | "memory" | "construct" | "mcp" | "run"`（`types.ts`）。設定ダイアログの右のエディタが
  タブで切り替える。`/` は入力欄の**外**で押すと入力欄へ移るショートカット（`lib/chatFocus.ts`）。入力欄の中の `/` は今は文字
- 外の定義（agentskills.io の仕様本文。2026-12-12 に照合）:
  - `name` は 1〜64 字・小文字の英字と数字とハイフン（本文は「unicode lowercase alphanumeric」と書くが括弧と表は `a-z` `0-9`。
    非 ASCII が通るとは読めない）・先頭と末尾のハイフンと `--` は不可・親フォルダ名と一致
  - `description` は 1〜1024 字・何をするかと、いつ使うか
  - 任意の欄 `license` / `compatibility`（1〜500 字）/ `metadata`（文字列の写像）/ `allowed-tools`（実験段階）
  - 読み込みは 3 段 — 起動時に名前と説明（約 100 トークン）/ 発動したら本文（5,000 トークン・500 行未満を推奨）/
    付属ファイル（`scripts/` `references/` `assets/`）は必要なとき。参照はスキルのフォルダからの相対パスで 1 階層
  - **呼び出し方は仕様に無い**（「エージェントが発動すると決めたら本文を読む」だけ）。`/` での呼び出しと
    `disable-model-invocation` / `$ARGUMENTS` / `` !`command` `` / `context: fork` は Claude Code の拡張
- OpenClaw は SOUL.md（人格・口調・越えない線）と AGENTS.md（運用の規則）を分け、スキルは `skills/<name>/SKILL.md`。
  Meta の Muse（2026-09 公開）は SOUL.md を画面から書き換えられる。形式は公式に文書化されていない（二次情報のみ）

## Design

### D1. `Construct.md` と `SKILL.md`（個体のフォルダ）を `Soul.md` 1 枚に畳む

- `ConfigFileKind` の `Skill` と `Construct` を撤去し、`Soul`（`Soul.md`）を足す。ワイヤの値は `"soul"`
- プロンプトは `## Construct` と `## Skill` の 2 節を `## Soul` の 1 節に置き換える。位置は今の 2 節と同じ（安定部の末尾）
- AGENTS.md のような運用の規則の 3 枚目は足さない。運用の規則は村の条例（全員）か Soul.md（その個体）に書く
  （拡張と収縮の釣り合い。ファイルを増やす理由は、2 枚の書き分けが実際に曖昧だったことと逆向き）
- **履歴の画面のラベルは「人格（Soul.md）」**。名前の由来（Muse / OpenClaw）は台帳にだけ書く

### D2. 移行 — 既存の 2 枚を連結した Soul.md を 1 回だけ作る。旧ファイルは消さない

- 起動時（`bootstrap`）に個体ごとに見る: **`Soul.md` が存在しない**かつ Construct.md か SKILL.md の少なくとも 1 つが
  存在するなら、`Soul.md` = Construct.md の本文 + 空行 + SKILL.md の本文（今のプロンプトと同じ順）を書く。
  判定は**ファイルの有無**で、中身の空かどうかでは見ない（利用者が Soul.md を空にしたのを移行が上書きしない）
- 送る中身は `## Construct` / `## Skill` の 2 つの見出しが `## Soul` の 1 つに変わるだけ。**全個体の入力キャッシュが
  1 回書き直しになる**（条例を書き換えたときと同じ代償）。golden は書き直す
- 旧ファイルは残す。新しい版は読まない。画面にも出さない（DETAIL に「旧ファイルは残してある」と書く）
- **旧版で村を開くと、旧版は旧ファイルを読む** — 人格は旧ファイルのまま残る。ただし新しい版で Soul.md を書き換えた後に
  旧版で開くと、旧版は古い中身で動く（#112 の形。利用者が負う条件）
- 計器: 書いたときだけ `soul migrate: agent=… construct_chars=… skill_chars=… outcome=written` を 1 行、失敗は
  `WARN soul migrate: … outcome=error`（起動は止めない）。何もしなかった個体には行を出さない（P1 で決めた）

### D3. 役職の雛形の欄を `soul` へ。旧い欄 `construct` も読む

- `AgentRoleDefaults.construct` を `soul` へ改名する。画面の欄も「Soul.md」へ
- **`#[serde(alias = "construct")]` は使わない。** v0.2.4 以降の旧版は未知の欄を保持して書き戻す（`UnknownFields`）ので、
  旧版で開いて保存すると `soul`（旧版には未知の欄）と `construct`（旧版の欄）が同じオブジェクトに並ぶ
  （`AgentRoleDefaults` は `unknown: UnknownFields` を持つ — `model.rs:428`）。serde の derive は同じ欄が 2 度来ると
  重複の欄としてエラーにし、alias も同じ欄として数えるはずなので、`world.json` ごと読めなくなる
  （**未実測** — P1 の最初の手で、alias を付けた形が実際に落ちることを赤で確かめてから読み方を決める）。読み方は「`soul` が空でなければ `soul`、
  空なら旧い欄 `construct`」の 1 実装にし、書くのは `soul` だけ（旧い欄は `retired_*` と同じ扱いで書き戻さない）
- 流し込み（`lifecycle.rs`）は `Soul.md` へ書く

### D4. スキルの置き場は村で共有する `{workspace}/skills/<name>/`

- 1 スキル = 1 フォルダ。`SKILL.md` は必須、付属のファイルとフォルダ（`scripts/` `references/` `assets/` ほか）は自由
- 読み込みの検査（agentskills.io の必須の規則だけ）: フロントマターが YAML として読める / `name` が上の規則に合い
  フォルダ名と一致 / `description` が 1〜1024 字。**落ちたスキルは目録に出さず、ダイアログに理由を出す**
  （黙って落とさない）。任意の欄は形を検査しない
- 個体ごとに使うスキルを選ぶ: `AgentSpec.skills: Vec<String>`（名前の列・既定は空）。投影にも写す（Spec 14 P1）。
  設定ダイアログに、ツールのチェックと同じ形で並べる。**引けない名前（消したスキル）は個体に残し、目録に出さない**
  （グループの `group_id` と同じ扱い。次に保存したときに落とさない — スキルを作り直せば戻る）
- **役職の雛形にも `skills` を入れる**（2026-12-12 裁定。役職 = 人格 + 道具 + 手順の雛形）。新規作成のとき
  `enabled_tools` と同じく流し込まれる。`AgentRoleDefaults` に `skills: Option<Vec<String>>`（`None` = 意見なし）。
  `role_contract` の分類は **17 = 対象外 2 + 入れる 3 + 入れない 12 → 18 = 2 + 4 + 12**（`data_contract.yaml:2299` が正。
  `AgentSpec` が 1 欄増え、それが「入れる」側。テストは `model.rs` の `APPLIED` が 3 → 4）。**`model.rs:399` の doc は
  「11 = 2 + 3 + 6」のまま古い**（Spec 55 と 81 で欄が増えたときに追従していない）ので P1 で同時に直す。
  雛形の名前は存在を検査しない（作成の後にスキルを作る順序を壊さない — `rag_sources` を検査しなかったのと同じ理由）
- 村を配ると付いて回る（`bake` は `skills/` を写す）。`skills/` は作業フォルダの外なので、`file` / `grep` などの
  ツールからは触れない

### D5. 目録と、本文を読む経路

- 目録はプロンプトの安定部の `## Soul` の後に `## Skills` として入る。前置き 1 文（`skill` で本文を読んでから従う）の後に
  1 行 1 スキルで `- name: description`。
  入るのはその個体が選んだスキルのうち、検査に通り `disable-model-invocation` が真でないものだけ。0 件なら節ごと出さない
  （**スキルを 1 つも選んでいない個体のプロンプトは、D1 の移行後と 1 バイトも変わらない**）
- スキルの説明を直すと、そのスキルを選んだ個体の入力キャッシュが 1 回書き直しになる（安定部なので）
- **目録に上限は置かない**（2026-12-12 裁定）。選ぶのは人で、目録は 1 スキル 1 行。説明 1024 字 × 多数で安定部が
  膨らむ形は、設定ダイアログに「目録の字数」を出して見せる（機構では止めない）
- 本文と付属ファイルは同梱ツール **`skill`** で読む（`op: read`・`name`・任意の `path`）。`path` を省くと SKILL.md の本文
  （フロントマターを除く）、指定するとスキルのフォルダからの相対パス。**読めるのはその個体が選んだスキルのフォルダの中だけ**
  （`resolve_in_work_dir` と同じ canonicalize + 前方一致の囲い。`rag` の宣言フォルダと同じ考え方）
- 提示は `rag` と同じく `enabledTools` の外: 選んだスキルが 1 つ以上あるときだけ出る
- `scripts/` は読めても実行はできない。実行は `run` の許可リストと承認を通ったものだけ（スキルを置くだけで実行が
  広がる経路を作らない）
- ツールの結果は履歴に積まれないので、モデルが読んだ本文は 1 ターンで消える（次のターンで要れば読み直す。
  Spec 82 の節に `skill ×1` が残るので、読んだことは次のターンに分かる）

### D6. 利用者が `/名前` で使う

- 入力欄の**先頭**の `/` で補完が開く（`@` のパス補完と同じ部品）。候補は**宛先の個体が選んだ検査済みのスキル**。
  照合は `name` と `description` の両方（日本語の説明で引ける）。入力欄の外の `/` のショートカットはそのまま
- 送るとき、画面はスキルの名前だけをコアへ渡す（IPC の引数 `skill`）。**本文はコアが読み**、宛先が選んでいない名前・
  検査に落ちた名前は送信ごと断る（`@@` の参照と同じ形 — 画面が渡した本文をコアは検証できない）
- `/名前` の後ろの文字列は発話の本文として送られ、本文の `$ARGUMENTS` を置き換える。本文に `$ARGUMENTS` が無ければ
  何も添えない（引数は発話の本文として写しの前に渡っている。P2 で決めた — 起票時は「本文の後ろに添える」）
- 本文の写しは発話に畳み、`@@` の写しと同じく履歴に残る（2026-12-12 裁定。手順の途中で次のターンに忘れない。
  滑る窓 8 往復で落ちる）。**代償は、長いスキルを使うと以後 8 往復ぶん毎ターン払うこと** — モデルが `skill` で読んだ本文
  （1 ターンで消える）と寿命が違うのは意図で、利用者が呼んだ手順は利用者が終わらせるまで効いていてほしいため
- **受け入れる Claude Code の拡張は 2 つ**（2026-12-12 利用者裁定）:

  | 欄・記法 | 扱い | 理由 |
  |---|---|---|
  | `disable-model-invocation: true` | 受け入れる | 目録から外し、`/` でだけ使える。副作用のある手順をモデルに勝手に使わせない |
  | `$ARGUMENTS` | 受け入れる | `/名前 引数` の引数を本文へ差し込む |
  | `` !`command` `` | 受け入れない | 本文を読んだだけでコマンドが走る = `run` の承認を飛び越える。文字のまま渡す |
  | `allowed-tools` | 事前承認として読まない | 仕様でも実験段階。読むとスキルを置くだけで許可が広がる |
  | `context: fork` / `agent` | 受け入れない | 委譲（`ask` / `plan`）が既にある |

  受け入れない欄はエラーにせず、ダイアログに「この村では効かない」と出す

### D7. 画面

- タイトルバー: 「役職」の右に「スキル」。ダイアログは `RoleDialog.vue` と同じ一覧 + 編集の形（`SkillDialog.vue`）。
  できること = 新規作成（`name` と `description` を入れると SKILL.md の雛形を作る）/ SKILL.md の編集（`CodeEditor`）/
  フォルダから取り込む（OS のフォルダ選択 → `skills/<name>/` へ写す。同名があれば断る）/ フォルダを開く（付属ファイルは
  エクスプローラーで扱う — **2026-12-18 に [Spec 85](85_skill-file-editing.md) が覆した**。付属の文字のファイルは
  同じダイアログで一覧・編集・作成・改名・ごみ箱ができる形へ）/ 削除（ごみ箱へ）/ 検査の結果と「この村では効かない欄」の表示 / AI で下書き（Spec 63）
- 設定ダイアログ: 右のエディタのタブは `Soul.md` / `Memory.md` / `mcp.json` / `run.json`。左にスキルのチェック
- 役職ダイアログ: 「Construct.md」の欄を「Soul.md」へ
- 入力欄: D6 の補完と、送った発話のチップ（どのスキルを添えたか）

### D8. AI で下書き（Spec 63）の対象を Soul.md とスキルへ

- `AssistKind` を `soul | skill | judge` にする。**`skill` の意味が変わる**（旧 = 個体の SKILL.md / 新 = スキルの SKILL.md）
- 保存済みの `Record::Assist.draft_kind` の旧い値は統計のラベルにしか使わないので、`"construct"` は `soul` として読む。
  旧い `"skill"` は新しい `skill` として読む（統計の行の名前が変わるだけ）
- スキルの下書きの指示文は、agentskills.io の形（フロントマター + 本文 500 行未満 + `description` に「いつ使うか」）で書かせ、
  保存の前に D4 の検査を通す（落ちたら判断役と同じく 3 回まで直させる）
- 旧版は `Record::Assist` を含む会話を読めない（Spec 63 から変わらない）。新しい値 `soul` は旧版には未知の値

### D9. ヘッドレスとコンテナ

- `bake` は `skills/` を丸ごと写し、個体のフォルダの設計のファイルは `Soul.md` / `mcp.json` / アイコン
- 起動前検査に警告 1 つ: 個体が選んだスキルが無い・検査に落ちている（`SKILL_UNAVAILABLE`）。拒否はしない

## 未決

なし（rev1 の 3 つは 2026-12-12 に利用者が推しのとおりに裁定 — 役職の雛形にスキルを入れる = D4 / `/名前` の本文は
履歴に残す = D6 / 目録に上限を置かない = D5）。

## Tasks

- [x] P0 契約 — `data_contract.yaml` に `skills_contract`（置き場・検査・目録・`skill` ツールの囲い・`/` の経路・受け入れる拡張）と
      `ConfigFileKind` / `prompt_cache`（安定部の節）/ `role_contract`（`soul`・旧い欄の読み方）/ `assist_contract` の書き換え。
      Spec 14 D6・Spec 63 への覆しの行
- [x] P1 コア（Soul）— `ConfigFileKind::Soul`・プロンプトの `## Soul`・移行（D2）と計器・役職の欄（D3）・`bake`。
      golden を書き直す。結合: 旧 2 枚 → Soul.md の連結 / Soul.md がある村では移行しない / 空の Soul.md を上書きしない /
      旧い欄 `construct` と新しい欄 `soul` が並んだ `world.json` を読める
- [x] P2 コア（Skills）— `skills/` の読み込みと検査・`AgentSpec.skills` と投影・役職の雛形の `skills` と流し込み・
      目録・`skill` ツールと囲い・`/` の解決と
      `$ARGUMENTS`・IPC・起動前検査の警告。結合: 選んでいないスキルのフォルダは読めない / `..` で外へ出られない /
      `disable-model-invocation` は目録に出ず `/` では使える / `` !`command` `` は文字のまま / スキルを選ばない個体の
      プロンプトは P1 の後と同じ
- [x] P3 画面 — タイトルバーの「スキル」と `SkillDialog.vue`・設定ダイアログのタブとスキルのチェック・役職ダイアログ・
      入力欄の `/` 補完と発話のチップ・AI で下書き・辞書 3 言語・キーボードショートカットの一覧
- [x] P4 台帳 — DETAIL 3 言語・README 3 言語・PRIVACY 日英（送り先は増えない。確認だけ）・CLAUDE.md。
      grep の網の外: Qiita の記事・ランディングページ・利用者の条例（SKILL.md / Construct.md を名指ししていれば利用者が直す）
- [x] P5 実機 — 既存の村で更新して各個体の答え方が変わらない / ウォーレンの手順をスキルへ切り出して目録から呼ばれる /
      `/名前 引数` / Claude Code のスキルのフォルダを取り込む / 旧版で開いて人格が残る

## Notes

1. 名前の由来: `Soul.md` は OpenClaw の SOUL.md（人格・口調・越えない線）と Meta の Muse の SOUL.md。大文字の `SOUL.md` に
   しないのは、村の他のファイル（`Memory.md` / `Ordinance.md`）と表記を揃えるため。`SKILL.md` は仕様どおり大文字
2. Codex の実読（2026-11-11）でスキルの目録を「保留。取り込むなら村で共有する手順書の置き場という新しい機能として起票する」と
   していた。本 Spec がその起票に当たる。当時の保留の理由（村の SKILL.md は 12 体中 11 体が 2,300 字以下で安定部にあり
   キャッシュが効く）は、移行で Soul.md に残るので今も成り立つ — 本 Spec が効くのはウォーレンのような長い手順を
   切り出したときと、Claude Code のスキルを持ち込むとき
3. 参考: [agentskills.io specification](https://agentskills.io/specification) /
   [OpenClaw: Agent workspace](https://docs.openclaw.ai/concepts/agent-workspace) /
   [OpenClaw: SOUL](https://docs.openclaw.ai/concepts/soul) /
   [SmartScope: Meta Muse の SOUL.md](https://smartscope.blog/blog/meta-muse-soul-md-personality-file-contents-editing-2026/)

## P0 契約記録（2026-12-12）

- 新設: `skills_contract`（`rag_tool_contract` の後ろ。不変条件 12・退けた形）
- 書き換え: `ConfigFileKind`（`skill` / `construct` を撤去して `soul`）/ `ordinance_contract` の連結順（`## Soul` → `## Skills`。
  空なら節を出さない）/ `AgentSpec` に `skills` / `role_contract` 凍結 2 の表（18 欄 = 2 + 4 + 12・19 行 = 18 欄 + soul・
  `skills` を「入れる」へ）と凍結 4・D6 の文の Construct.md → Soul.md / `AssistTarget.kind` と `AssistResult` の注記 /
  `assist_contract` に 14（Spec 83 改訂。2・8・9 を覆す）/ `container_contract`（`bake` が写すもの）/
  `bilingual_core` の「村の中身」と `user_identity` の文の Construct.md
- 覆しの行: Spec 14 の Status の下・Spec 63 の見出しの下
- 数えて見つけた古い記述: `model.rs:399` の役職の分類の doc（「11 = 2 + 3 + 6」のまま）。契約は既に 17 = 2 + 3 + 12 だった。
  P1 で直す
- 決めずに P1 へ送ったもの: 役職の旧い欄を serde の alias で読んだときに実際に落ちるか（不変条件 3 は「落ちるはず」と書いた。
  P1 の最初の手で赤を確かめる）

## P1 実装記録（2026-12-12）

- **最初の手で alias が落ちることを赤で確かめた** — `soul` に `alias = "construct"` と `UnknownFields` の flatten を持つ形へ
  `{"soul": …, "construct": …}` を読ませると `duplicate field` で拒まれる（予測どおり）。理由の記録としてテストを残した
  （`model.rs` の `an_alias_rejects_the_form_an_old_version_writes_back`）
- 役職の雛形は `#[serde(from = "RawRoleDefaults")]`。読みの形だけが旧い欄 `construct` を持ち、`soul` が空白だけなら旧い欄を採る。
  書くのは `soul` だけ（旧い欄は写さないので書き戻すと消える）
- `ConfigFileKind` は `soul` / `memory` / `mcp` / `run` の 4 つ。旧ファイル名は `config_store.rs` の
  `LEGACY_CONSTRUCT_FILE` / `LEGACY_SKILL_FILE`（移行と `bake` だけが読む）
- 移行は `ConfigStore::migrate_soul`（`SoulMigration::{Written, Skipped}`）を `bootstrap` が world の正規化の直後に
  全個体へ呼ぶ。**計器の文面を契約から変えた** — 何もしなかった個体には行を出さない（毎回の起動で全個体ぶん並ぶため）。
  契約（`skills_contract` 2）と D2 を同じコミットで直した
- プロンプトは `## Soul` の 1 節。golden の固定物は移行が作る形（`制約A\n\n能力B`）に替え、安定境界は 807 → 793
  （見出し 22 字 → 8 字）。最小形の golden は不変
- AI 下書き: `AssistKind` は `soul`（`alias = "construct"` — 1 つの値なので重複は起きない）/ `skill` / `judge`。
  `skill` は P2 まで送る前に `INVALID_ASSIST_REQUEST` で断る。「対になるファイル」を文脈から外した。Soul の指針は旧 Construct の指針に
  「この個体だけの運用の規則」と「特定の場面でだけ使う長い手順はスキルへ」を足した形
- `bake` は `Soul.md` に加えて旧 2 枚も写す（あれば）— 新しい版で一度も開いていない村を CLI から bake すると元に `Soul.md` が無い。
  写しの起動時の移行が同じ規則で作る。Windows パスの警告も 3 枚を見る
- `model.rs` の役職の分類の doc を「17 = 2 + 3 + 12」へ直した（「11 = 2 + 3 + 6」のまま古かった）
- テスト: 新設 `tests/soul_migration.rs` 5 本（連結の順・片方だけ・空の Soul.md を上書きしない・1 回だけ・プロンプト）を
  実装の前に赤で確かめた（4 本が赤。「上書きしない」は移行が無い間は当然緑）/ `model.rs` 単体 2 本 / `bake.rs` に 1 本 /
  `assist_draft.rs` に 1 本（`skill` を断る）・文脈のテストを「保存済みの Soul.md は渡さない」へ / `ipc_contract.rs` に
  `ConfigFileKind` のワイヤ値の凍結。既存の旧名は `orchestrator.rs` / `approval_stops_turn.rs` / `prompt_golden.rs` /
  `config_store.rs` / `world.rs`（UI からの更新で未知の欄が残るテストの入力を `soul` へ）
- 変異 3 回とも予測どおり — 移行が Soul.md の有無を見ない → 2 本 / 旧い欄を優先する → 1 本 / `bake` が旧ファイルを写さない → 1 本。
  復元はハッシュで確認
- 全体: コアとホスト 96 バイナリ・1,707 本 + CLI 29 本 = 1,736 本全緑・clippy 0・`cargo check -p fuseforks` 緑
- 踏んだ形: D: の空きが 38 MB で `link.exe` が 1180 / 1140 / 1108 で落ちた（#132 の形）。`target/debug/incremental`（16 GB）と
  `deps/*.pdb` を消して 39 GB 空け、`CARGO_INCREMENTAL=0` と `-j 4` で回した。1 回目の集計は `head` で切って全体の数を
  読み損ねた（失敗 1 本は行で見えた）ので、2 回目は awk で合計した

## P2 実装記録（2026-12-12）

- **依存を 1 本足した** — `yaml-rust2` 0.13（MIT / Apache-2.0・純 Rust・MSRV 1.85・既定の encoding は切った）。
  `Cargo.lock` の増分は 3（`yaml-rust2` / `hashlink` / `arraydeque`）。前付けは `description: >-` のような複数行の書き方が
  よく使われるので、手書きの部分パーサーにしなかった。読むだけで書かない（`yq` の YAML 編集を棄却した理由は
  「コメントを保ったまま書く」ことの話で、ここには当たらない）
- 純機構 `skills.rs` — 名前の規則（ASCII の小文字英字と数字とハイフン・1〜64 字・先頭と末尾のハイフンと `--` は不可）/
  前付けの割り方（BOM と CRLF を受ける・閉じの `---` が無ければ前付けは無い）/ 検査（理由は `SkillProblem` の閉じた 10 種）/
  目録の 1 行（説明の改行と連続する空白を 1 つの空白へ）/ `$ARGUMENTS` / `/名前` の写しの枠 / 新規作成の雛形
- I/O は `ConfigStore`（一覧・名前で読む・選んだ検査済みのフォルダ・本文の読み書き・作成・取り込み・ごみ箱への削除）。
  **名前がパスに入る前に名前の規則を通す**（`..` も区切りも入らない）。取り込みはシンボリックリンクを辿らない
- `AgentSpec.skills`（常に書く）と投影、役職の雛形の `skills: Option<Vec<String>>`（新規作成で流し込む・存在は検査しない）。
  役職の分類は 18 = 2 + 4 + 12
- 目録はプロンプトの `## Soul` の後。**前置きの 1 文を足した**（`skill` ツールで本文を読んでから従う）— 契約を同じコミットで直した
- `skill` ツール（`tools/skill.rs`）。`rag` と同じく名前表に入れず登録だけして、提示は `spec_for`（選んだ検査済みのスキルが
  あるときだけ・`name` は列挙）。読める範囲は `ToolContext::skill_dirs`（提示と実行の両方でオーケストレーターが解く）。
  囲いは入口の `..` と絶対パスの拒否 + canonicalize の後の前方一致の 2 段。出力の上限は `file read` と同じ 12,000 字
- `/名前` — 送信の入口を 1 本足した（`send_user_message_with_skill`。既存の `send_user_message_full` はそこへ `None` で委ねる —
  呼び出し元 12 箇所を書き換えない）。本文はコアが読み、宛先が選んでいない・検査に落ちた名前は `INVALID_SKILL` で
  **何も書かず発話も投入しない**。写しは `AgentMessage.skill`（`InvokedSkill { name, text }`）に持ち、`attribute_sender` が
  参照の写しの後ろへ `<skill name="…">` の枠で展開する（封筒の構文と枠のタグは寄せる）。**`$ARGUMENTS` が無い本文には
  何も添えない**（引数は発話の本文として渡っている）— 起票時の文面から変えたので、D6 と契約を同じコミットで直した。
  タグの無害化は `defuse_tags(content, tag)` へ一般化して `@@` と共有
- GUI の IPC（Rust 側だけ）: `list_skills` / `read_skill_text` / `write_skill_text`（**この 2 本は 2026-12-18 に Spec 85 で撤去** —
  `SKILL.md` も `read_skill_file` / `write_skill_file` を通る）/ `create_skill` / `delete_skill` /
  `import_skill`（**フォルダの選択は Rust 側で開く** — 画面からパスを受け取ると、画面から任意のフォルダを村へ写せる口になる）/
  `send_user_message` に `skill`。`fuseforks-host` の起動で `SkillTool` を登録
- ヘッドレスの起動前検査に警告 `SKILL_UNAVAILABLE`（起動する個体が選んだスキルが無い・検査に落ちている。材料はホスト層が
  同期の閉包で渡す — `skills::load_from`）
- **P3 へ送ったもの**: AI 下書きのスキル（`AssistKind::Skill` は今も送る前に断る）/ 画面のすべて（型・ダイアログ・設定の
  チェック・`/` の補完）。**画面は撤去した種別をまだ送るので、P1〜P3 は同じ版で出す**
- テスト: 単体 `skills.rs` 10 本 + `headless.rs` 1 本 / 結合 `tests/skills.rs` 6 本（目録・スキルが無い個体・`skill` の囲い・
  `/名前` の展開と写し・断り・役職の流し込み）を実装の前にコンパイルの段の赤で確かめた / `ipc_contract` の `AgentSpec` と
  投影の鍵に `skills`。全体 99 バイナリ・1,752 本全緑・clippy 0（P2 で出た 2 件 = テストの Mutex のガードを await の向こうまで
  持っていた / 送信の IPC の引数が 8 つ — どちらも直した）
- 変異 5 回とも予測どおり — 目録が `disable-model-invocation` も入れる → 1 本 / `/名前` が選んだかを見ない → 1 本 /
  起動前検査が選んだスキルを見ない → 1 本 / **`skill` の囲いの入口の検査だけを外す → 0 本（予測どおり。後段の前方一致が
  止める）** / 2 段とも外す → 1 本。**片方だけの退行は今のテストでは捕まらない**（後段だけを試すにはシンボリックリンクが要り、
  Windows では権限が要る）。復元はハッシュで確認
- 踏んだ形: 全体テストの途中で D: が再び満杯（1.9 MB）になり、リンクが 1201 で落ちた（集計は空 = #132 の形）。
  中間物を消して 33 GB 空け、**`CARGO_PROFILE_DEV_DEBUG=0` / `CARGO_PROFILE_TEST_DEBUG=0` でデバッグ情報を出さずに回した**
  （1 回の全体で 5 GB ほどに収まった）。もう 1 回はテストのリテラルの欄の不足でコンパイルが止まり、`--no-fail-fast` でも
  1 本も走らなかった — **集計が空のときは、まず `^error` の行を見る**

## P3 実装記録（2026-12-12）

- **型**（`types.ts`）: `ConfigFileKind = "soul" | "memory" | "mcp" | "run"` / `AgentSpec.skills` と投影 / `RoleDefaults.soul` と
  `skills: string[] | null` / `AgentMessage.skill`（`InvokedSkill`）/ `AssistKind = "soul" | "skill" | "judge"` /
  `SkillEntry`・`SkillMeta`・`SkillProblem`（コアの serde の形そのまま）。`snapshotToSpec` はスキルを写す（写さないと保存のたびに空へ戻る）
- **規則は `lib/skills.ts` の純関数**: 選べるスキル（検査に通ったもの）/ 選んでいるのに使えない名前 / チェックの切り替え（並びを保つ）/
  目録の字数（コアの 1 行と同じ数え方・`disable-model-invocation` は数えない）/ 理由の辞書の鍵 / 入力欄の先頭の `/` の検出・候補・確定 /
  送信時の切り出し `splitSlash`（**宛先が選んでいる名前のときだけ**スキルとして送り、`/usr/bin` のようなパスで始まる依頼は本文のまま。
  選んでいるが使えない名前もスキルとして送る — コアが理由つきで断り、入力欄が下書きを戻す）
- **画面**: タイトルバーの「役職」の右に「スキル」と `SkillDialog.vue`（一覧・新規作成（名前と説明 → 雛形）・取り込み・SKILL.md の編集と
  保存・フォルダを開く・ごみ箱へ・検査の理由・効かない欄・AI で下書き）/ スキルのチェック `SkillChecklist.vue` を設定ダイアログと役職ダイアログで
  共有（使えない名前は残して「外す」を出す・目録の字数）/ 右のエディタのタブは Soul / Memory / mcp / run（AI 下書きは Soul だけ）/
  役職の欄は「Soul.md の本文（人格）」/ 入力欄の `/` 補完と「スキル name を添えて送ります」の 1 行（送信と同じ切り出しを読む）/
  発話のスキルのチップ（押すと送った本文の写し）/ 状態に `skills`（`refreshAll` で取り直す）/ ショートカット一覧に `/`
- **AI 下書きのスキル（コア）**: `AssistContext::Skill`（スキルの名前・同梱ツールの名前・村の他のスキルの名前と説明）・指針（agentskills.io の形・
  効かない欄）・**判断役と同じ検証の輪**（`skills::parse` で保存の検査 → 落ちたら理由をツール結果で返して最大 3 回）。理由の文は
  `SkillProblem::describe`（モデルが読む経路だけ。画面は辞書）。対象は村にあるスキルだけ（作る前の名前では頼めない）
- 辞書 3 言語（`skills.*`・`titleBar.skills*`・`chat.skill.*`・`chatInput.skillPending`・`roles.defaults.soul/skills`・`agentSettings.skills`・
  `assist.*.soul/skill`・`errors.INVALID_SKILL`・ショートカット）。旧い `assist.*.construct` / `roles.defaults.construct` は消した
- **テスト**: 純関数 13 本 / 走査 `skillsWiring.test.ts` 9 本（理由の鍵が Rust の `SkillProblem` の全種別ぶん 3 言語に在る・チェックの部品の共有・
  取り込みがパスを渡さない・表示と送信が同じ切り出し・タブが 4 つ）/ 既存の走査 4 本を意図した変更に合わせて直した（入口に SkillDialog・
  種別 soul / skill / judge・送信の引数が 1 つ増えた・統計中に塞ぐ入口が 7 つ）/ 結合 `assist_draft.rs` の「スキルの下書きは断る」を
  「検証の輪で 2 回目に通る」と「村に無いスキルは送る前に断る」へ書き換えた。vitest 1,444・vue-tsc 0・build 緑
- 変異 4 回（画面）: 送信の切り出しが選んだ名前を見ない → 1 本 / 投影がスキルを写さない → 3 本 / 中文の理由の鍵を 1 つ消す → **2 本**
  （予測 1 — 既存の「鍵集合が ja と一致」を数え落とした）/ 表示が送信と別のリストを読む → 1 本。復元は退避からのコピーとハッシュで確認
  （**`git checkout --` で戻そうとしたら、未コミットの辞書の変更ごと消すところだった** — 自動モードの判定が止めた。変異の復元は退避から）
- **実機は未確認**（P5）

## P4 台帳記録（2026-12-13）

- **実装の穴を 1 つ直した**（`failures.md` #165）: D9 と `container_contract` は「`bake` は `skills/` を丸ごと写す」と書いていたが、
  bake.rs は写していなかった（P1 の Tasks の bake は Soul.md と旧 2 枚だけ、P2 の Tasks に bake が無かった）。台帳に書く前に実装を
  grep して見つけた。`mirror_tree`（ふつうのファイルを全部写し、写し先にだけあるファイルは消す・リンクは辿らない）と、スキルの SKILL.md の
  Windows のパスの警告（`FREE_TEXT_WINDOWS_PATH`）。結合 `skills_are_mirrored_whole_and_follow_the_source_on_update` を先に赤で確かめ、
  消す側を外す変異で 1 本だけ赤。bake の結合 16 本・clippy 0
- **DETAIL 3 言語**: 木（`skills.rs` / `tools/skill.rs` / `lib/skills.ts` / `SkillDialog.vue`・`SkillChecklist.vue` / タイトルバーの「スキル」/
  `config_store.rs`）・画面の表（スキルのダイアログの行・AI 下書きの入口）・入力欄の先頭の `/`・AI 下書きの節（対象と渡す事実と検証の輪）・
  **新しい節「人格（Soul.md）とスキル」**（移行・旧ファイル・スキルの置き場と検査・選び方・`skill` ツールの囲い・`/名前` と `$ARGUMENTS`・
  受け入れる拡張と受け入れない拡張・`scripts/` は実行しない・bake）・役職の節（入るのは 5 つ）・workspace の木・言語の節・bake の節・長期記憶の節。
  中文版は抄訳なので節は箇条書きに縮めた
- **README 3 言語**: 行は足さず（172 / 172 / 170 のまま）、役職の行を「人格・スキル・役職」へ延ばし、AI 下書きの行の対象を直した。
  `deploy/README` 日英の 3 箇所（自由記述の警告・作り直しの対象）も追従
- **PRIVACY 日英**: 送り先は増えていない。足したのは保存先の表の `skills/<name>/`・4-1 の送るもの（選んだスキルの名前と説明 / 本文と付属
  ファイルは読んだときか `/名前` で添えたとき）・AI 下書きの「対象の設定の一部」の書き換え（Soul.md とスキル。旧い「対になるファイル」は
  もう送らない）。最終更新を 2026-12-13 へ。**`skill` ツールの結果は Jev の圧縮の対象外**（`prunable` は MCP と `fetch` だけ）なので 4-4 は変えない
- コードのコメント 3 箇所（`config_store.rs` の連結順・`AgentCard.vue`・`AgentSettingsDialog.vue`）の Construct.md を Soul.md へ
- **grep の網の外**（このリポジトリでは直せない）: Qiita の記事・ランディングページ・利用者の条例（SKILL.md / Construct.md を名指ししていれば
  利用者が直す）。ランディングページは同梱ツールを列挙しているので、次のタグで `skill` を足すか見る

## 追補: 移行の案内（2026-12-13・利用者要望）

- 起点は利用者 —「Construct.md と SKILL.md がフォルダにある場合は、開いたときに設定ファイルの下に閉じるボタン付きのフロートカードを
  毎回出して、Soul.md の書き方と移行をすすめてほしい。SKILL にしたい部分は Skills へ移し、サーヴァント設定でチェックすれば使える旨も」
- **移行そのものは起動時に済んでいる**（Soul.md に旧 2 枚がつないで入っている）ので、案内するのは整理の仕方 — いつも効く人格だけ残す /
  場面限定の手順はスキルへ移して Soul.md から消す / 左の「スキル」でチェック / 済んだら旧 2 枚を消す
- コア: `ConfigStore::legacy_soul_files` / `Orchestrator::legacy_soul_files`（登録の無い個体は断る）/ IPC `list_legacy_soul_files`。
  中身は読まず、名前を Construct.md → SKILL.md の順で返す
- 画面: `SoulMigrationCard.vue` を設定ダイアログの右の列（`relative`）の、エディタの後ろに置く。浮かぶ位置は保存ボタンの上
  （`bottom-[52px]`。保存ボタンを覆わない）。✕ は部品の中の `dismissed` だけで保存しない — **旧 2 枚を消すまで開くたびに出る**。
  「フォルダを開く」は設定ダイアログの既存の `openFolder` を呼ぶ。辞書 `soulMigration.*` を 3 言語
- テスト: 結合 `legacy_files_are_listed_until_the_user_removes_them`（先に関数が無いことで赤 → 実装で緑）/ 走査
  `soulMigrationWiring.test.ts` 5 本。変異 2 回とも予測どおり（中文の手順の鍵を消す → 2 本。既存の鍵集合の検査も赤 /
  右の列の `relative` を外す → 1 本）。vitest 1,449・vue-tsc 0・build 緑・clippy 0
- **実機は未確認**（P5 で旧 2 枚が残っている村を開いて見る）

## P5 実機記録（2026-12-17）

利用者の報告は「問題なさそう。あまり変わってない。スキルも memoria スキルをしょっちゅう使っている」。項目ごとの内訳は聞いておらず、
下は同じ村の `fuseforks.log`・`world.json`・フォルダの中身から数えたもの（v0.8.1〜v0.8.2 の配布版と開発ビルド）。

| 項目 | 結果 | 根拠 |
|---|---|---|
| 更新しても答え方が変わらない | 利用者の報告 | `soul migrate:` が 13 体ぶん。`agents/*/Soul.md` が 13、旧い `SKILL.md` / `Construct.md` は 0（利用者が消した） |
| スキルが目録から呼ばれる | 観測 | `tool: … name=skill ok=true` が 3 本（FX トレーダー・12-15 と 12-17・`body_chars` 2,701〜2,799）。ウォーレンの手順の切り出しはしていない |
| `/名前 引数` | 観測 | `skill invoke: … name=memoria … arguments=true outcome=ok` が 8 本（ザリ・ミュゼ・イクス宛て。12-13〜12-17） |
| Claude Code のスキルのフォルダを取り込む | 状態だけ | `{workspace}/skills/memoria/` があり 8 体が選んでいる。取り込みの操作そのものの行はログに無い |
| 旧版で開いて人格が残る | 踏んでいない | 旧い 2 枚を消した後なので、この村ではもう確かめられない（v0.8.0 以前は `Soul.md` を読まない） |

- 移行の案内のカードも見ていない（旧い 2 枚が残っている個体が居ない）
- ログの `dropped content blocks: kinds=skill_loaded` 16 本は Perplexity の応答に入る項目の種別で、この Spec のスキルとは別物
  （`pplx tools:` と同じ周に出る。decode が数えて捨てている）
