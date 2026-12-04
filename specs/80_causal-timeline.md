# Spec 80: 1 依頼の因果のタイムライン — 誰が誰に頼み、どこで時間とトークンを使ったか

- 状態: **Draft rev1**（2026-12-04 起票）
- 起点: 利用者が持ち込んだ Gemini の提案 6 件（2026-12-04）を Neo が実装と台帳に当てて判定し、推した 2 件のうちの 1 つ。
  提案の文面は「`sessions.redb` の `Turn` レコードと `hop`・ツール所要時間から横棒のタイムラインで描ける」だったが、
  **今あるデータでは描けない**（下の「現況」）。利用者「起票して」
- 調査だけのターンを 1 回取った（`session_store.rs` の `TurnRecord` / `orchestrator/mod.rs` の `Envelope`・`deliver` /
  `delegation.rs` の `deliver_and_wait` / `runtime.rs` の利用者の発話と外部依頼 / `turn.rs` の `settle_turn`・`tool:` 行 /
  `fuseforks.log` の `turn:` と `tool:` 行）。下の「現況」がその結果

## Goal

1. 1 つの依頼（利用者の発話・予定の発火・MCP の扉からの依頼）が、村の中で**どの個体へどう渡り**（委譲 / 波 / 転送 / 判断役）、
   **各ターンがいつ始まって何秒・何周・何トークン・およそいくらで終わったか**を、1 枚の横棒の図で読める
2. 各ターンの中で**どのツールが何秒かかったか**が、同じ図の上に区間として出る。`ask` の区間がそのまま子のターンを覆うので、
   待ちの時間が目で読める
3. 図の材料は**ターンが終わったときに `sessions.redb` へ書いた記録だけ**。再起動の後も描ける。外部のサーバーも計測の依存も足さない
4. 本文・引数・ツールの出力は 1 字も保存しない（`tool_call_detail_contract` の「運ぶのは可、残すのは不可」と #71 の線を動かさない）
5. **旧版の Fuseforks で同じ村を開いても壊れない**（保存の形は加算だけ。`Record` に新しい種別を足さない）
6. 図を開かない利用者には、プロンプト・モデルへ渡るもの・会話の表示のどれも 1 バイトも変わらない

## 現況（実測 2026-12-04）

### 保存されているもの

- `Record::Turn(TurnRecord)` はターン 1 本につき 1 件（Spec 39。5 出口すべて）。欄は
  `agentId` / `tsMs`（**開始**の時刻）/ `hop` / `rounds` / `waves` / `stop` / トークン 6 つ / `model` / `backend` / `elapsedMs`
- **親が無い。** 誰から頼まれたか（依頼主のターン）も、どの依頼から始まった因果か（根）も持たない。`hop` は深さであって系譜ではない
  — 2 体が同時に `hop=1` のターンを走らせると、どちらがどの依頼の子か結び付けられない
- **ツールの時間が無い。** 1 本ごとの実行時間は `fuseforks.log` の `tool:` 行の `elapsed_ms=`（2026-11-11）にしかない。
  ツール呼び出しの記録（Spec 57 の `ToolCallStore`）と波の記録（Spec 08 の `PlanWaveStore`）は**メモリだけ**で再起動で消える
- 発話 `AgentMessage` は `id`（UUID v4。`AgentMessage::new` が振る）・`from` / `to`・`hop`・`tsMs` を持つ。
  **ターンは必ず 1 通の受信から始まる**ので、受信の `id` はそのターンの識別子に使える（新しい採番が要らない）

### 運ばれているもの

- 受信箱に入る 1 通 = `Envelope`。因果について運ぶのは `cancel`（Spec 10）/ `budget`（Spec 11・同じ Arc）/
  `participants`（Spec 28）/ `waiting`（Spec 44・待ちの連鎖）/ `auto_approve_plans`（Spec 53）/ `session`（Spec 75）。
  **「この因果の根はどれか」と「直前のターンはどれか」は運んでいない**
- `Envelope` を組む場所は **3 つ**: `deliver`（`mod.rs`。転送・予定・承認の続行・波の束ねの配送）/
  `deliver_and_wait` の中の literal（`delegation.rs`。`ask` / `plan` / 判断役の中継）/ 利用者の発話（`runtime.rs` の
  `Envelope::plain`）。外部依頼（`ask_external`）は `deliver_and_wait` を通る
- 新しい根を作る場所は `new_root_budget` の呼び出し元 5 つ（利用者の発話 / 外部依頼 / 予定 / 承認の続行 / 計画の承認）

### 規模（`fuseforks.log` 2026-08-09〜12-04）

- `turn:` 行 2,695 本。`hop=0` が 2,128（79%）、委譲や転送で始まったターンが 567（`hop=1` 494 / `hop=2` 64 / `hop=3` 7 / `hop=4` 2）
- `elapsed_ms=` を持つ `tool:` 行 1,593 本（11-11 以降）
- 根 1 つのターン数は多くても 10 前後（6 体へ撒く波 + 進行役）。1 ターンのツールは中央 4・p90 12（Spec 57 の実測）

## Design

### D1. ターンの識別子は受信した発話の `id`。根と親を封筒で運ぶ

`Envelope` に 1 欄 `cause: Cause` を足す。

```rust
struct Cause {
    /// この因果の根のターン（根の受信の message id）。
    root: String,
    /// この 1 通を送ったターン（その受信の message id）。根では None。
    parent: Option<String>,
    /// 渡り方。
    via: TurnVia,
}

enum TurnVia { Root, Ask, Plan, Handoff, Judge }
```

- **根**（利用者の発話 / 予定 / 外部依頼 / 承認の続行 / 計画の承認）: `root = incoming.id`・`parent = None`・`via = Root`
- **`ask`**: `root` を写し、`parent` = 送ったターンの受信の id、`via = Ask`。**`plan` の波**は `Plan`、**転送**は `Handoff`、
  **判断役の中継**（`deliver_and_wait(from = 呼び出し元)`）は `Judge` — 判断役はターンを持たないので、親は呼び出し元のターン
- 組む場所 3 つで必ず決める（`Option` にしない。欠けた封筒を型で作れないようにする）。送るターンは自分の `Cause` を
  `TurnContext` に持っているので、子の `Cause` は「自分の `root` + 自分の受信の id + 渡り方」で組める
- **新しい採番を作らない理由** — 受信の id は既に UUID v4 で、発話のレコードとして `sessions.redb` にも残っている。
  ターンの記録から「どの発話で始まったか」へ辿れるので、図から会話ペインのその発話へ飛ぶ道も同じ id で引ける

### D2. ターンの記録に 5 欄足す（加算・`#[serde(default)]`）

`TurnRecord` へ:

| 欄 | 型 | 中身 |
|---|---|---|
| `messageId` | `Option<String>` | このターンの受信の id（= ターンの識別子） |
| `rootId` | `Option<String>` | 根のターンの id |
| `parentId` | `Option<String>` | 親のターンの id。根は `None` |
| `via` | `Option<TurnVia>` | 渡り方 |
| `wave` | `Option<u32>` | `via = Plan` のとき、親のターンの中で何番目の波か（1 始まり）。それ以外は `None` |

- **`Option` にするのは旧い記録のため**（Spec 79 D4 と同じ — 非 `Option` + `default` では「記録していない」と
  「値が空」が区別できない）。この版から書く記録は `messageId` / `rootId` / `via` が必ず埋まり、`parentId` は根以外、`wave` は Plan のときだけ埋まる
- 波の番号は `PlanWaveRecord.plan_id` を使わない（メモリの採番で再起動のたびに振り直す）。親のターンの中の序数にする

### D3. ツールの区間は同じ記録の中に持つ。`Record` に種別を足さない

`TurnRecord` へ `tools: Vec<ToolSpan>`（`#[serde(default)]`）:

```rust
struct ToolSpan {
    name: String,       // ツール名（MCP は識別子のまま。ログの name= と同じ）
    round: u32,         // 何周目か
    start_ms: u64,      // ターン開始からの経過
    elapsed_ms: u64,    // 実行時間（`tool:` 行の elapsed_ms= と同じ値）
    ok: bool,
}
```

- **新しい `Record` の種別にしない理由は旧版** — 旧版は知らない種別を読むと会話ごと読めなくなる
  （`unknown variant` で会話が空で始まった実例 = Spec 76 の `jpeg`、Spec 63 の `assist` の注意書き）。
  知らない**欄**は `TurnRecord` の serde が読み飛ばすので、欄に持てば旧版は今までどおり開ける
- 引数・本文・理由は持たない。持つのは名前と時刻と成否だけ（`tool:` 行が既に出しているものの部分集合）
- 1 ターンの上限は 256 本（未決 3）。超えたら先頭から 256 本を残し、`toolsDropped: u32` に残りの数を書く（数えずに切らない = #44）
- 書くのは `settle_turn`（`turn:` 行・`Record::Turn`・統計の 1 実装）。区間を集めるのは `CallRunner` が `tool:` 行を出す
  1 箇所で、同じ `elapsed_ms` を使う（2 箇所で測らない）
- LLM の待ちの区間は持たない — 周の中のツールは直列なので、ターンの中でツールの区間に覆われていない時間がほぼ LLM の待ち。
  図はそこを LLM の色で塗る（推定と書く）

### D4. 読み口は純関数 1 本 + IPC 1 本

- `causal.rs` の `build_timeline(turns: &[TurnRecord], root: &str) -> Timeline`。根から `parentId` を辿って木を組み、
  深さ優先・兄弟は開始の早い順に並べる。親が見つからないターン（親の記録が無い・壊れた）は根の直下に置き、印を付ける
- **根の全ターンは同じ会話にある**（Spec 75 凍結 1 — 因果の書き込みは根の会話へ）。なので 1 会話の `Record::Turn` だけ読めばよい
- IPC `causal_timeline(sessionId, rootId)`。各ターンに実効トークン（`budget.rs`）と `≈ $`（Spec 41。単価の無いモデルは空）を添えて返す
- 根の一覧: IPC `causal_roots(sessionId)` — その会話で `via = Root` のターンの `messageId` と開始時刻、ターン数、合計の実効トークン

### D5. 画面

- 入口は**会話ペインの根の発話**（利用者 / 予定 / 外部依頼）の時刻の隣の小さなアイコン「この依頼の流れ」（未決 2）。
  そのメッセージの id が `rootId` になっている記録があるときだけ出す（旧い発話には出ない）
- ダイアログ（`Teleport` で body へ — 会話ペインは container query のコンテナ = Spec 79 P3 の教訓）。
  縦は D4 の並びでターン 1 本 1 行、字下げは深さ。横は壁時計。各行に
  個体のアバター・名前 / 渡り方の札（委譲 / 波 N / 転送 / 判断役）/ 横棒（ターンの開始から終わり）/
  横棒の中にツールの区間（色はツールの種類ではなく成否と「`ask` / `plan` の待ち」の 2 種）/
  右端に 周回・実効トークン・`≈ $`・終わり方（予算切れ・打ち切り・失敗・承認待ちは色）
- ツールの区間に触れると名前と秒数。**`ask` の区間に触れると子の行が光る**（待ちの相手）
- 配色はトークンだけ（`style.css` の 1 箇所の規律）。座標は自前で計算する（会話ペインの中ではないので `zoom` の制約は無い）

### D6. 計器

- `turn:` 行の末尾に `root=<先頭 8 字> parent=<先頭 8 字 | ->` を足す（`settle_turn` の 1 実装なので記録と食い違わない）。
  ログの grep だけでも因果を辿れるようにする
- 新しい行は足さない

### D7. 旧い記録

- `rootId` の無いターンは図に載らない。根の発話にアイコンも出ないので、旧い会話では入口ごと現れない
- 統計画面（Spec 39）は新しい欄を読まない（集計の結果は 1 バイトも変わらない）

### D8. 外へ出るもの

- 増えない。記録はローカルの `sessions.redb`、IPC はローカル。PRIVACY は改訂しない見込み
- 会話の書き出し（JSONL）には `Record::Turn` が既に出ているので、新しい欄と `tools` も出る（名前と時刻だけ）

## 範囲外

- **飛行中のターンを図に出す**（記録はターンの終わりに書く。走っている最中は会話ペインの入力中のバブルとツール行が担う）
- OpenTelemetry などへの書き出し（外部の依存と送信先が増える）
- 旧い記録をログから遡って埋める（`turn:` 行に親が無いので結べない）
- 図からの操作（打ち切り・やり直し）
- 完遂の軸の集計画面（Notes 2。材料はこの Spec で揃う）

## Tasks

- [ ] **P0 契約** — `data_contract.yaml` の `session_store` の `TurnRecord` に 5 欄 + `tools` / `entities` に `Cause`・`TurnVia`・
      `ToolSpan` / `observability_rule` の `turn:` 行に `root=` `parent=` / 新しい節 `causal_timeline_contract`（D1〜D7 の凍結）
- [ ] **P1 コア** — `Cause` と `TurnVia` / 封筒を組む 3 箇所 / `TurnContext` に自分の `Cause` / `CallRunner` で区間を集める /
      `settle_turn` で書く / `causal.rs` の `build_timeline` / IPC 2 本の Rust 側
  - 単体: `build_timeline`（親の無いターン・兄弟の並び・波の番号・上限を超えた区間）
  - 結合: 利用者 → 進行役が `ask` → 子 / 進行役が `plan` で 2 体 → 束ね / 転送 / 判断役の中継 / 予定の根 / 外部依頼の根 —
    それぞれ記録の `rootId` / `parentId` / `via` が期待どおり
  - 結合: 旧い形の `TurnRecord`（欄なし）を読める / 新しい欄を持つ記録を、欄を知らない型（旧版の写し）で読める
  - 走査: 封筒を組む場所が 3 つで、どれも `Cause` を決めている
  - 変異: 子の `parent` に自分の id を入れる / `via` を常に Root / 区間の `elapsed_ms` を 0 — それぞれ 1 本赤
- [ ] **P2 画面** — IPC の TS 側 / 根の発話のアイコン / `CausalTimelineDialog.vue` / 辞書 3 言語 / 単体と走査
- [ ] **P3 台帳** — DETAIL 3 言語 / README 3 言語は既存の行に 1 句 / CLAUDE.md
- [ ] **P4 実機** — (1) 進行役へ依頼して 2 体へ撒かせ、図で波の 2 行と束ねが読める (2) `ask` の区間が子の行を覆う
      (3) 予定の発火から始まった依頼の図 (4) 再起動の後も同じ図 (5) `turn:` 行の `root=` で同じ因果の行が grep できる
      (6) v0.7.5 で同じ村を開いても会話が読める

## 未決

1. **続きの根を繋ぐか** — 承認の続行（Spec 72）・計画の承認（Spec 43）・束ねの配送・検収の再依頼（Spec 46）は新しい根として
   始まるが、利用者から見れば前の依頼の続き。`Cause` に `continues: Option<String>`（前の根の id）を足して、図の上で
   1 本の流れとして続けて描くか。推し: **繋ぐ**（承認で止まった依頼は、止まる前と続きが別の図に割れると読めない）
2. **入口** — 会話ペインの根の発話だけか、統計画面のターンの一覧からも開けるか。推し: **会話ペインだけ**（統計は集計の画面で、
   1 依頼を見る画面ではない）
3. **区間の上限** — 1 ターン 256 本で足りるか。最大の実測は `max_tool_iterations` 64 × 1 周の並列。推し: **256**

## Notes

1. **Gemini の提案との差** — 提案は「今ある `Turn` レコードと `hop`・ツール所要時間から描ける」としていたが、親と根が無く、
   ツールの時間はログにしか無い。描くには D1〜D3 の 3 つが要る（どれもコアの小さな変更だが、封筒を組む全経路に触る）
2. **完遂の軸への効き** — 評価基盤の「完遂」は今 `reply: to=` / `author=core` / `acceptance:` のログ行を grep して数えている。
   この Spec の後は「`via = Ask | Plan` のターンの `stop`」を記録から数えられ、根ごとに「子のどれかが失敗・予算切れ・打ち切りで
   終わった依頼」を構造で拾える。集計の画面は範囲外（材料だけ揃える）
3. **`hop` は残す** — `hop` は `max_hops` の判定に使う配送の欄で、図のための欄ではない。図の深さは `parentId` から数える
   （転送は hop を 1 増やすが、図の上では同じ親から渡った 1 本として描ける）
