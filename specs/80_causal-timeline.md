# Spec 80: 1 依頼の因果のタイムライン — 誰が誰に頼み、どこで時間とトークンを使ったか

- 続報（2026-12-17・[Spec 84](84_mid-turn-steering.md)）: `TurnRecord` に `steered`（そのターンが周の途中で取り込んだ利用者の発話の id の列。`serde(default)`・
  空なら書かない）が足された。取り込んだ発話は自分のターンを持たないので**図の根にならず**、「この依頼の流れ」の入口も付かない。
  取り込まれずに次のターンになった発話は、今までどおり自分が根のターンになる
- 続報（2026-12-26・[Spec 88](88_activity-board.md)）: 図の根（`rootId`）が作業状況の盤の列の単位になり、列の見出しからもこの図が開く。
  盤は「いま誰が動いているか」、図は「どこに時間とトークンを使ったか」。走っている最中のターンは今も図に出ず、盤に出る
- 状態: **Done**（2026-12-04。**起票から Done まで同日**。P4 = 開発ビルドで実機 8 件をすべて確認。記録は「P4 実機記録」）。経緯 — **rev2・未決 0 → P0〜P3 完了**（2026-12-04。利用者が未決 2 つを推しで確定 → 同日 P0 = `data_contract.yaml` に凍結。記録は「P0 契約記録」→
  同日 P1 = コア。記録は「P1 実装記録」。呼び手が渡す形を `Cause` から `Origin` へ変えた → 同日 P2 = 画面。記録は「P2 実装記録」→ 同日 P3 = 台帳。記録は「P3 台帳記録」。
  **実機は未確認**（P4））。
  経緯 — **Draft rev2**（2026-12-04 起票 → 同日、査読 2 系統 23 点を反映。採用 17 / 前提を訂正して採用 1 / 反証 5。表は Notes 4）。
  rev2 で変わった骨格 = **図の根は予算の根と別物**にし、承認の続行・計画の承認・束ね・検収の再依頼は**元の依頼の根を引き継ぐ**
  （rev1 の未決 1 の `continues` は要らなくなった）/ 渡り方を 9 値へ / ツールの区間が**生んだ子の id** を持つ /
  波の番号を封筒で運ぶ / 図の木は輪で止まる
- 起点: 利用者が持ち込んだ Gemini の提案 6 件（2026-12-04）を Neo が実装と台帳に当てて判定し、推した 2 件のうちの 1 つ。
  提案の文面は「`sessions.redb` の `Turn` レコードと `hop`・ツール所要時間から横棒のタイムラインで描ける」だったが、
  **今あるデータでは描けない**（下の「現況」）。利用者「起票して」
- 調査だけのターンを 2 回取った（起票時: `session_store.rs` の `TurnRecord` / `orchestrator/mod.rs` の `Envelope`・`deliver` /
  `delegation.rs` の `deliver_and_wait` / `runtime.rs` / `turn.rs` の `settle_turn`・`tool:` 行 / `fuseforks.log`。rev2: `deliver_and_wait` の
  発話の作り方と記録 / `fanout_and_wait` / `run_dispatched_wave` / `dispatch_plan_wave` / 承認の続行（`settings.rs`）/ 検収の再依頼
  （`schedules.rs`）/ `sessions.redb` の直列化と `fork_session` の写し方（現行と v0.7.5））

## Goal

1. 1 つの依頼（利用者の発話・予定の発火・MCP の扉からの依頼）が、村の中で**どの個体へどう渡り**、**各ターンがいつ始まって
   何秒・何周・何トークン・およそいくらで終わったか**を、1 枚の横棒の図で読める。承認で止まって続けた分、確認窓を経て撒いた波、
   検収で頼み直した分も**同じ 1 枚**に入る
2. 各ターンの中で**どのツールが何秒かかったか**が、同じ図の上に区間として出る。`ask` / `plan` / 判断役の区間は**自分が生んだ子の行**と
   結び付いていて、待ちの時間が目で読める
3. **ターンの事実**（いつ・誰が・誰から・何周・トークン・ツールの区間・終わり方）は、ターンが終わったときに `sessions.redb` へ書いた
   記録だけから組む。再起動の後も描ける。**表示に添えるもの**（表示名とアバター・単価・`≈ $`）は今の村と単価表から引く
   （統計画面 Spec 39 / 41 と同じ。消えた個体は id、単価の無いモデルは空）。外部のサーバーも計測の依存も足さない
4. 本文・引数・ツールの出力は 1 字も保存しない（`tool_call_detail_contract` の「運ぶのは可、残すのは不可」と #71 の線を動かさない）
5. **旧版の Fuseforks で同じ村を開いても壊れない**（保存の形は既存の `Record::Turn` への欄の加算だけ。`Record` に種別を足さない）
6. 図を開かない利用者には、プロンプト・モデルへ渡るもの・会話の表示のどれも 1 バイトも変わらない

## 現況（実測 2026-12-04）

### 保存されているもの

- `Record::Turn(TurnRecord)` はターン 1 本につき 1 件（Spec 39。5 出口すべて）。欄は
  `agentId` / `tsMs`（**開始**の時刻）/ `hop` / `rounds` / `waves`（そのターンで撒いた波の数）/ `stop` / トークン 6 つ / `model` /
  `backend` / `elapsedMs`
- **親が無い。** 誰から頼まれたか（依頼主のターン）も、どの依頼から始まった因果か（根）も持たない。`hop` は深さであって系譜ではない
  — 2 体が同時に `hop=1` のターンを走らせると、どちらがどの依頼の子か結び付けられない
- **ツールの時間が無い。** 1 本ごとの実行時間は `fuseforks.log` の `tool:` 行の `elapsed_ms=`（2026-11-11）にしかない。
  ツール呼び出しの記録（Spec 57 の `ToolCallStore`）と波の記録（Spec 08 の `PlanWaveStore`）は**メモリだけ**で再起動で消える
- 発話 `AgentMessage` は `id`（UUID v4。`AgentMessage::new` が振る）・`from` / `to`・`hop`・`tsMs` を持つ。**封筒 `Envelope` は id を持たない**
- `sessions.redb` のレコードは **`serde_json`**（`append` の `serde_json::to_vec`）。`TurnRecord` は `deny_unknown_fields` を持たない。
  `fork_session` は**レコードのバイト列をそのまま写す**（parse は検証だけ）— 現行も v0.7.5 も同じ。レコードは追記だけで、どの版も既存の
  `Record::Turn` を書き直さない

### 運ばれているもの

- 封筒 `Envelope` が因果について運ぶのは `cancel`（Spec 10）/ `budget`（Spec 11・同じ Arc）/ `participants`（Spec 28）/ `waiting`（Spec 44）/
  `auto_approve_plans`（Spec 53）/ `session`（Spec 75）。**「この因果の根はどれか」と「直前のターンはどれか」は運んでいない**
- 封筒を組む場所は 3 つ: `deliver`（`mod.rs`）/ `deliver_and_wait` の中の literal（`delegation.rs`）/ 利用者の発話（`runtime.rs` の
  `Envelope::plain`）
- **待つ配送はすべて `deliver_and_wait` を通り、1 通ごとに `AgentMessage::new` で新しい発話を作って `shared.record` で記録する**。
  `plan` の波・判断役が複数へ撒く形は `fanout_and_wait` が宛先ごとに `deliver_and_wait` を呼ぶ。呼び手は既に渡り方を
  `via: &'static str` で渡している（`"ask"` / `"verify"` / `"judge"` ほか。今は輪の拒否のログ行にだけ使う）
- **新しい予算の根**（`new_root_budget`）を作る場所は 5 つ: 利用者の発話 / 外部依頼 / 予定の発火 / 承認の続行（`settings.rs`）/
  計画の承認（`dispatch_plan_wave`）。**検収の再依頼は予算の根を作らない**（発火時の財布を写す。Spec 46）
- 続きの経路の状態はメモリにある: 計画の承認は `plan_sessions`（提示時の会話を控える）/ 承認の続行は `approval_stopped`
  （止まった (個体, 会話)）/ 検収は `pending_acceptances`。**再起動で消え、その時点で続きの経路そのものが無くなる**
- 束ねの配送（確認窓の承認の後）は `run_dispatched_wave` が `tokio::spawn` の中で `deliver` する。**どのターンの中でもない**

### 規模（`fuseforks.log` 2026-08-09〜12-04）

- `turn:` 行 2,695 本。`hop=0` が 2,128（79%）、委譲や転送で始まったターンが 567（`hop=1` 494 / `hop=2` 64 / `hop=3` 7 / `hop=4` 2）
- `elapsed_ms=` を持つ `tool:` 行 1,593 本（11-11 以降）
- 周の中のツールは**直列**に走る（`turn.rs` の `for call in &calls`）。1 周に複数本を呼んでも重ならない

## Design

### D1. 図の根は予算の根と別物。封筒に `Cause` を足す

```rust
struct Cause {
    /// 図の根のターン = 根の受信の `AgentMessage.id`。
    root: String,
    /// この 1 通を生んだターン（その受信の `AgentMessage.id`）。根では None。
    parent: Option<String>,
    /// 渡り方。
    via: TurnVia,
    /// `via` が Plan / Verify のとき、生んだターンの中で何番目の波か（1 始まり）。
    plan_wave: Option<u32>,
}

enum TurnVia { Root, Ask, Plan, Verify, Judge, Handoff, Bundle, Resume, Redeliver }
```

- **ターンの識別子は、そのターンを始めた受信の `AgentMessage.id`**（封筒の id ではない — 封筒は id を持たない）。
  待つ配送は 1 通ごとに新しい発話を作って記録するので、**波で 6 体へ撒いても 6 本のターンは別々の id を持ち**、どの id も
  `sessions.redb` の発話のレコードとして残る。新しい採番は作らない
- **図の根（`Cause.root`）と予算の根（`new_root_budget`）は別の概念。** 予算の根は天井と打ち切りの単位で、今の規則のまま 1 つも
  動かさない。図の根は「利用者から見て 1 つの依頼」の単位で、**利用者の発話・予定の発火・外部依頼の 3 つだけ**が新しく作る。
  承認の続行・計画の承認は新しい予算の根を作るが、図の上では元の依頼の続き
- 封筒を組む 3 箇所は `Cause` を**引数で受け取る**（`Option` にしない。欠けた封筒を型で作れないようにする）。
  決めるのは呼び手で、表のとおり:

| 経路 | 呼び手 | `root` | `parent` | `via` |
|---|---|---|---|---|
| 利用者の発話（同報は宛先ごとに別の発話 = 別の根） | `runtime.rs` | 自分の id | なし | Root |
| 予定の発火 | `deliver_scheduled` | 自分の id | なし | Root |
| 外部依頼（MCP の扉） | `ask_external` | 自分の id | なし | Root |
| `ask` | `ask` のハンドラ | 送り手の `root` | 送り手のターン | Ask |
| `plan` の波 | `execute_wave` | 同上 | 同上 | Plan（`plan_wave`） |
| 検証役（Spec 53） | `execute_wave` の束ねの後 | 同上 | 同上 | Verify（`plan_wave`） |
| 判断役の中継（1 体 / 撒く） | `judging.rs` | 呼び出し元の `root` | 呼び出し元のターン | Judge |
| 転送 | `turn.rs` の転送 | 送り手の `root` | 送り手のターン | Handoff |
| 計画の承認で撒く波・検証役 | `run_dispatched_wave` | **提示したターンの** `root` | 提示したターン | Plan / Verify（提示時の `plan_wave`） |
| 計画の承認の後の束ねの配送 | `run_dispatched_wave` | 同上 | 提示したターン | Bundle |
| 承認の続行（Spec 72） | `settings.rs` | **止まったターンの** `root` | 止まったターン | Resume |
| 検収の再依頼（Spec 46） | `schedules.rs` | **発火の** `root` | 前の試行のターン | Redeliver |

- **判断役はターンを持たないが、呼び出し元のターンのツール呼び出しの中で走る**ので、呼び出し元の `Cause` と受信の id は
  そのツール呼び出しの手元にある（`ask` と同じ経路 = 予算や `waiting` を渡している `HandoffTools` が `Cause` も持つ）
- **続きの経路はメモリの状態に `Cause` を足して持つ** — `plan_sessions` の値に提示したターンの `Cause` と波の番号 /
  `approval_stopped` に止まったターンの `Cause` / `pending_acceptances` に発火の `root` と前の試行の発話の id。
  再起動で状態が消えれば続きの経路自体が無くなる（今と同じ）ので、引き継ぐ相手が居ない形は生まれない
- `deliver_and_wait` の `via: &'static str` は `TurnVia` へ置き換える（輪の拒否のログ行の綴りは `TurnVia` の表示名で同じに保つ）

### D2. ターンの記録に 7 欄足す（加算・`#[serde(default)]`）

| 欄 | 型 | 中身 |
|---|---|---|
| `messageId` | `Option<String>` | このターンを始めた受信の `AgentMessage.id`（= ターンの識別子） |
| `rootId` | `Option<String>` | 図の根のターンの id |
| `parentId` | `Option<String>` | 生んだターンの id。根は `None` |
| `via` | `Option<TurnVia>` | 渡り方 |
| `planWave` | `Option<u32>` | Plan / Verify のとき、生んだターンの何番目の波か。既存の `waves`（自分が撒いた波の数）とは別 |
| `tools` | `Vec<ToolSpan>` | D3 |
| `toolsDropped` | `u32` | D3 の上限で落とした区間の数 |

- **`Option` にするのは旧い記録のため**（Spec 79 D4 と同じ — 「記録していない」と「値が空」を区別する）。この版から書く記録は
  `messageId` / `rootId` / `via` が必ず埋まり、`parentId` は根以外、`planWave` は Plan / Verify のときだけ埋まる
- 書くのは `settle_turn` の 1 実装（`turn:` 行・`Record::Turn`・統計と同じ構造体から）。5 出口すべて

### D3. ツールの区間は同じ記録の中に持つ。生んだ子の id を持つ

```rust
struct ToolSpan {
    name: String,          // 登録されたツール名（tools/list の名前。呼び出しごとの値ではない）
    round: u32,            // 何周目か
    start_ms: u64,         // ターン開始からの経過
    elapsed_ms: u64,       // 実行時間（`tool:` 行の elapsed_ms= と同じ値）
    state: ToolSpanState,  // Ok / Failed / Blocked（RepeatGuard）/ ApprovalPending（run の承認待ち = Spec 72）
    children: Vec<String>, // この呼び出しが生んだ子のターンの id（ask は 1、plan と判断役が撒くと N、ほかは空）
}
```

- **`children` は `deliver_and_wait` が作った発話の id を返し、呼び手のツールが区間へ添える。** これで「`ask` を同じターンで 2 回呼んだ」
  「1 つの `plan` から 6 体」「子が受信箱で待たされて遅れて始まった」のどれでも、区間と子の行が時刻の推測なしに結べる。
  子の行の開始（子の `tsMs`）と区間の開始の差が、受信箱での待ち
- 転送は区間を持たない（転送はツールの実行ではなくループの出口 — `tool:` 行も出ない = #94）。子の `via = Handoff` と `parentId` で結ぶ
- **新しい `Record` の種別にしない理由は旧版** — 旧版は知らない種別を読むと会話ごと読めなくなる（`unknown variant` で会話が空で始まった
  実例 = Spec 76 の `jpeg`）。知らない**欄**は `TurnRecord` の serde（JSON・`deny_unknown_fields` なし）が読み飛ばす。
  旧版が既存の `Record::Turn` を書き直すことは無く、旧版の `fork_session` もバイト列をそのまま写すので、**往復しても欄は落ちない**
- 名前は登録時の名前（MCP は `{server}__{tool}`。接続時に `tools/list` から 1 回決まり、呼び出しの引数を含まない）。`tool:` 行が
  既に出しているものの部分集合で、引数・本文・理由は持たない
- **上限は 1 ターン 256 本**。超えたら**子を持つ区間を全部残し**、残りの枠を開始の早い順で埋め、落とした数を `toolsDropped` に書く
  （子を生む `ask` / `plan` はターンの後半に来やすいので、先頭から切ると図の結び付きが消える。数えずに切らない = #44）
- 区間を集めるのは `CallRunner` が `tool:` 行・`tool blocked:` 行を出す箇所で、同じ `elapsed_ms` を使う（2 箇所で測らない）
- **LLM の区間は持たない** — 周の中のツールは直列なので、ターンの棒のうちツールの区間に覆われていない時間は LLM の呼び出し
  （**再試行の待ちを含む** = Spec 52）とターンの前後の組み立て。図はそこを「LLM（再試行の待ちを含む）」の色で塗る。
  承認待ちはターンの中で待たない（Spec 72 で止まる）、受信箱での待ちはターンの外（子の行の開始前）、判断役の待ちは判断役のツールの区間なので、
  どれも LLM の色に混ざらない

### D4. 読み口は純関数 1 本 + IPC 2 本

- `causal.rs` の `build_timeline(turns: &[(u64 seq, TurnRecord)], root: &str) -> Timeline`。`rootId` が一致するターンを集め、
  `parentId` で木を組み、**訪問済みの集合で輪を止める**（自分を親に持つ記録・互いを親に持つ 2 件でも有限で返る）。
  親が見つからない・輪の中にしか居ないターンは根の直下に置き、`orphan` の印を付ける
- 並びは深さ優先・兄弟は開始の早い順、**同じ時刻はレコードの seq の順**（同じミリ秒で始まる波の兄弟の順を決める）
- **根の全ターンは同じ会話にある** — Spec 75 凍結 1 で、因果の書き込み（ターンの記録を含む）は根の会話へ行く。転送・委譲・
  続きの経路はどれも会話の参照を写す。なので 1 会話の `Record::Turn` だけ読めばよい（統計画面が会話ごとに集計するのも今と同じ）
- IPC `causal_timeline(sessionId, rootId)` — `Timeline` に表示用の値（表示名・実効トークン = `budget.rs` の重み・`≈ $` = Spec 41）を添えて返す
- IPC `causal_roots(sessionId)` — その会話で `via = Root` のターンの `messageId`・開始時刻・根に属するターン数・合計の実効トークン。
  画面が「どの発話にアイコンを出すか」を決める材料

### D5. 画面

- 入口は**会話ペインの根の発話**（利用者 / 予定 / 外部依頼。どれも会話ペインに行として記録されている）の時刻の隣の小さなアイコン
  「この依頼の流れ」（未決 1）。その発話の id が `causal_roots` に居るときだけ出す（旧い発話には出ない）。続きの経路の発話
  （承認の続行・束ね・検収の再依頼）にはアイコンを出さない — 開けば元の依頼の図の中に居る
- ダイアログ（`Teleport` で body へ — 会話ペインは container query のコンテナ = Spec 79 P3 の教訓）。
  縦は D4 の並びでターン 1 本 1 行、字下げは深さ（上限なし・行の左に細い縦線）。横は壁時計。各行に
  アバターと表示名 / 渡り方の札（委譲 / 波 N / 検証 / 判断役 / 転送 / 束ね / 続行 / 再依頼）/ 横棒（ターンの開始から終わり）/
  横棒の中にツールの区間（色は `state` の 4 値と「子を持つ区間」の 5 種）/
  右端に 周回・実効トークン・`≈ $`・終わり方（予算切れ・打ち切り・失敗・承認待ちは色）
- 子を持つ区間に触れると、`children` の行が光る（逆に子の行に触れると親の区間が光る）
- 配色はトークンだけ（`style.css` の 1 箇所の規律）。座標は自前で計算する（会話ペインの中ではないので `zoom` の制約は無い）

### D6. 計器

- `turn:` 行の末尾（`session=` の後）に `root=<rootId> parent=<parentId | -> via=<TurnVia>` を足す。`turn interrupted` /
  `turn budget exhausted` の行には足さない（`model=` と同じ規律 — 欄を揃えたければ `Record::Turn` を読む）。**id は全桁**（先頭 8 字 = 32 ビットでは、ログ 1 本に
  根が数千あると別の因果が混ざりうる）。この版から出る `turn:` 行は必ず 3 つとも持つ（旧い行は持たないだけで、書き換えない）
- 新しい行は足さない

### D7. 旧い記録

- `rootId` の無いターンは図に載らない。根の発話にアイコンも出ないので、旧い会話では入口ごと現れない
- 統計画面（Spec 39）は新しい欄を読まない（集計の結果は 1 バイトも変わらない）

### D8. 外へ出るもの

- **ネットワークの外へ送るものは増えない。** `Cause` は封筒（プロセスの中の受信箱の 1 通）の欄で、モデルへのプロンプトにも、
  MCP の扉の応答にも入らない。記録はローカルの `sessions.redb`、IPC はローカル。PRIVACY は改訂しない見込み
- 利用者が押す会話の書き出し（JSONL。ローカルのファイル）には `Record::Turn` が既に出ているので、新しい欄も出る（id・ツール名・時刻だけ）

## 範囲外

- **飛行中のターンを図に出す**（記録はターンの終わりに書く。走っている最中は会話ペインの入力中のバブルとツール行が担う）
- OpenTelemetry などへの書き出し（外部の依存と送信先が増える）
- 旧い記録をログから遡って埋める（`turn:` 行に親が無いので結べない）
- 図からの操作（打ち切り・やり直し）
- 完遂の軸の集計画面（Notes 2。材料はこの Spec で揃う）
- 予算の根の規則（新しい天井をどこで作るか）は 1 つも変えない

## Tasks

**P0 は未決が閉じてから**（未決に関わる D の値を確定してから凍結する）。

- [x] **P0 契約** — `data_contract.yaml` の `session_store` の `TurnRecord` に 7 欄 / `entities` に `Cause`・`TurnVia`・`ToolSpan`・
      `ToolSpanState` / `observability_rule` の `turn:` 行に `root=` `parent=` `via=` / 新しい節 `causal_timeline_contract`
      （図の根と予算の根の分離・D1 の表・D3 の上限と残し方・D4 の輪と並び・旧版との互換の根拠）
- [x] **P1 コア** — `Cause` と `TurnVia` / 封筒を組む 3 箇所と呼び手 12 経路 / 続きの経路の 3 つの状態 / `deliver_and_wait` が子の id を返す /
      `CallRunner` で区間を集める / `settle_turn` で書く / `causal.rs` の `build_timeline` / IPC 2 本の Rust 側
  - 単体: `build_timeline`（親の無いターン / 自分を親に持つ記録 / 互いを親に持つ 2 件 / 同じ時刻の兄弟は seq 順 / 波の番号）/
    区間の上限（子を持つ区間が 256 本目より後にあっても残る・`toolsDropped`）
  - 結合（D1 の表の 12 経路ごと）: 記録の `rootId` / `parentId` / `via` / `planWave` が表のとおり。特に
    確認窓を経た波（ワーカー・検証役・束ねの 3 種が提示したターンの根に入る）/ 承認の続行 / 検収の再依頼
  - 結合: `ask` を同じターンで 2 回 → 2 つの区間がそれぞれ別の子を 1 つずつ持つ / `plan` で 3 体 → 1 区間が 3 子
  - 結合: 旧い形の `TurnRecord`（欄なし）を読める / 新しい欄を持つ記録を欄の無い型（v0.7.5 の写し）で読める /
    `fork_session` の後も新しい欄が残る
  - 走査: 封筒を組む 3 箇所がどれも `Cause` を引数で受ける
  - 変異: 子の `parent` に自分の id / `via` を常に Root / 区間の `children` を空 / 続行の `root` を新しい id — それぞれ予測どおり赤
- [x] **P2 画面** — IPC の TS 側 / 根の発話のアイコン / `CausalTimelineDialog.vue` / 辞書 3 言語 / 単体と走査
- [x] **P3 台帳** — DETAIL 3 言語 / README 3 言語は既存の行に 1 句 / CLAUDE.md
- [x] **P4 実機** — (1) 進行役へ依頼して 2 体へ撒かせ、図で波の 2 行と束ねが読める (2) `ask` の区間に触れると子の行が光る
      (3) 計画の確認 ON の進行役で、提示 → 承認 → 波 → 束ねが 1 枚の図に入る (4) コマンドの承認で止めて続けさせ、続きが同じ図に入る
      (5) 予定の発火から始まった依頼の図 (6) 再起動の後も同じ図 (7) `turn:` 行の `root=` で同じ因果の行が grep できる
      (8) v0.7.5 で同じ村を開いて会話が読め、分岐してからこの版に戻っても図が描ける

## P0 契約記録（2026-12-04）

`data_contract.yaml` の 4 箇所:

- `session_store` の `turn` の欄 — 7 欄（`messageId?` / `rootId?` / `parentId?` / `via?` / `planWave?` / `tools` / `toolsDropped`）と、
  どれも `serde(default)` の加算・旧い版は読み飛ばす、の注記
- `entities` に `Cause` / `TurnVia`（9 値）/ `ToolSpan` / `ToolSpanState`（4 値）。`ForkPoint` の前
- `observability_rule` に Spec 80 の段落 — `turn:` 行の末尾に全桁の `root=` `parent=` `via=`。`turn interrupted` / `turn budget exhausted`
  には足さない（D6 をこの規律へ合わせて 1 文足した）
- 新しい節 `causal_timeline_contract`（`session_binding_contract` の後）— 凍結 13 本と IPC 2 本・退けた形 5 つ

確かめ方: 新しい節と entities をそれぞれ単独で YAML として parse して通った。ファイル全体は**元から**通らない
（HEAD でも 8,038 行目の `**TTL …**:` で `mapping values are not allowed here`。追記の後は同じ行が 92 行下へ動いただけで、
新しい誤りは増えていない）。

## P1 実装記録（2026-12-04）

- **新しいファイル `causal.rs`**（型と純関数だけ）— `TurnVia`（9 値）/ `Cause` / `TurnLink` / `Origin` / `Lineage` / `ToolSpan` /
  `ToolSpanState` / `cap_spans` / `build_timeline`（明示のスタックで深さ優先・訪問済みの集合で輪を止める）/ 表示を添える
  `decorate` と `roots`。配線は `orchestrator`、保存は `session_store`
- **契約から 1 つ形を変えた: 呼び手が渡すのは `Cause` ではなく `Origin`**（由来）。子の発話の id は配送の中
  （`deliver` / `deliver_and_wait` の `AgentMessage::new`）で振られるので、呼び手は `Cause` を組めない。`Origin::Root` /
  `Origin::Child { link, via, plan_wave, spawned }` を受け、発話を作ったところで `resolve` する。子なら同じ点で
  `spawned`（送り手のツールの区間へ添える器）へ id を書く。**書くのは記録の後** — 輪の拒否・停止中の相手のように
  配られない依頼は子にならない。利用者の発話だけは呼び手が発話を持っているので `Cause::root(&message.id)` を直接組む
- 封筒の `cause` は `Option` ではなく、`deliver` と `deliver_and_wait` は `origin` を必須の引数で受ける — **由来の無い封筒は
  コンパイルが通らない**。Tasks の「走査: 3 箇所がどれも `Cause` を引数で受ける」は型が留めるので足していない
- `deliver_and_wait` / `fanout_and_wait` の `via: &'static str` を `&Origin` へ置き換えた。輪の拒否の行の `via=` は
  `TurnVia::label()` から出すので綴りは同じ（`ask` / `plan` / `verify` / `judge`）。**外部依頼だけ `ask` → `root` に変わる**
  （外部依頼は図の根なので）
- **続きの経路の状態**: `plan_sessions` の値を `(SessionRef, Option<TurnLink>)` へ（取り出す 4 箇所を合わせた）/
  `approval_stopped` を `HashSet` から `HashMap<(個体, 会話), Option<TurnLink>>` へ（立てる点 `finish_approval_pending` は
  `mark_approval_stopped` で控えを添える。外す点は今までどおり）/ `AcceptancePending.link`（発火の根と直前の試行の発話。
  再依頼のたびに `turn` を進める）
- `TurnContext` に `cause` / `lineage`（`link.turn` = 受信の id）/ `spans`（`std::sync::Mutex`）。区間を積むのは `tool:` 行と
  `tool blocked:` 行の 2 か所で、`elapsed_ms` は行と同じ値。子は呼び出しの後に `lineage.take_spawned()` で取り出す。
  **提示していない名前の呼び出し（`tool unknown:`）は区間にしない**（`tool:` 行も出ないので）
- `settle_turn` が 7 欄を書き（区間は `cap_spans` で 256 本へ）、`turn:` 行の末尾に `root=` `parent=` `via=`（全桁）
- IPC の Rust 側: `Orchestrator::causal_roots`（同期）/ `causal_timeline`（非同期 — 表示名と単価を村から引く）と Tauri の
  コマンド 2 本（`lib.rs` に登録）。TS 側は P2
- 実効トークンと `≈ $` は `stats::slice_of`（新設・集計と同じ `SliceAcc`）から — 重みと金額の式を 2 つ目に書かない

**テスト**: 単体 = `causal.rs` 11 本 + `session_store.rs` 1 本（旧い記録は欄なしで読める / 新しい記録を v0.7.5 の型の写しで読める /
`fork_session` の後も 7 欄が残る）。結合 = `tests/causal_timeline.rs` 5 本（同じ周で `ask` を 2 回 → 区間ごとに別の子 /
`plan` で 3 体 → 1 区間が 3 子・`planWave = 1` / 転送 → `via = handoff`・区間なし / 外部依頼 → 根 / 計画の確認 → 提示・承認・
波・検証役・束ねが提示したターンの根に入り根は 1 つ）+ `approval_stops_turn.rs` に (9')（続行は止まったターンの子・根は 1 つ・
止まった周の `run` の区間は `approval_pending`）。**結合テストにしていない経路が 3 つ** — 予定の発火（根）/ 検収の再依頼 / 判断役の中継。
どれも `origin` が必須の引数なので由来の書き忘れはコンパイルが止めるが、**渡した値が表のとおりかは確かめていない**（P4 の実機で
予定の発火を踏む）。

**変異 4 回とも予測どおり**（復元はハッシュで確認）: 子の `parent` を自分の id → 6 本赤（単体 1・続行 1・結合 4）/ `via` を常に
`root` → 6 本赤（同じ 6 本）/ 区間の子を空 → 2 本赤（`ask` 2 回・`plan`）/ 続行を新しい根 → 1 本赤（続行）。

**踏んだ罠 2 つ**: (1) **作業コピーが CRLF のファイルが 6 つあった**（`settings.rs` / `context.rs` / `lifecycle.rs` / `assist.rs` /
`event.rs` / `command.rs`。index は LF・`autocrlf` で戻る）。LF の文字列で当てる置換が `settings.rs` だけ 0 件で落ち、読んだ時点の
確かめ方（`open()` のテキストモード）は CRLF を LF に読み替えるので 1 件に見えて、原因を 3 往復探した。置換の道具は
ファイルが CRLF なら当てる文字列も CRLF へ直す形にした。**`cat -A` の出力も sqz のフックを通ると `^M` が見えない** —
改行は `git ls-files --eol` で見る (2) ヒアドキュメントで書いた Python の `"\r\n"` が実改行に化けた（`failures.md` #130 の家族。
スクリプトは Write で書く）

全体 = core + host の 95 バイナリ・1,703 本全緑（`-j 4`・`CARGO_INCREMENTAL=0`）/ clippy 0（GUI の crate を含む）/ `cargo check -p fuseforks` 緑。


## P2 実装記録（2026-12-04）

- **型と IPC**: `types.ts` に `TurnVia` / `ToolSpanState` / `ToolSpan` / `TurnRecord`（TS 側に初めて置いた。統計は行の写しを
  持たなかった）/ `TimelineRowView` / `TimelineView` / `CausalRoot`。`ipc.ts` に `causalRoots` / `causalTimeline`。
  `useOrchestrator` の `causalRoots` は `guard` を通さない（ターンが記録されるたびに呼ぶので、失敗のたびに通知を積まない —
  `busySessions` と同じ扱い）、`causalTimeline` は `guard` を通す（人が開いたときの読み込み）
- **並べ方は `lib/causalTimeline.ts` の純関数**: `layoutTimeline`（壁時計の横軸の %。区間はターンの開始に `startMs` を足した位置・
  幅の床 0.6%）/ `spanTone`（子を持つ区間は終わり方より「待ち」を優先）/ `highlighted`（区間 → 子の行・行 → それを生んだ区間。
  どちらも `children` で引く）/ `totals`（単価の無いターンがあれば `partial`）/ `costDigits`（1 セント未満は 4 桁）/ `VIA_LABEL_KEYS`
- **`CausalTimelineDialog.vue`**: `Teleport` で body へ・960×600。1 ターン 1 行（左 = 名前・渡り方の札・字下げ / 中 = 棒と区間 /
  右 = 周回・実効・`≈ $`・終わり方）、凡例、省いた区間と親なしの注記。棒の地の色が LLM（凡例に「再試行の待ちを含む」）。
  配色はトークンだけ（区間 = `run` / `fail` / `ink-dim` / `warn` / `accent`）。終わり方の文言は統計画面の `STOP_LABEL_KEYS` を共有
- **会話ペイン**: 時刻の行のコピーの隣に「この依頼の流れ」（SVG の 3 本線）。`causal_roots` に id が居る発話にだけ出す。
  根の写しは会話の切り替えと `turnRecordedTick` で取り直し、取り直しの間に会話が変わっていたら捨てる。会話を切り替えたら
  まず空にする（前の会話の根を出さない）。図は開いた時点の会話に固定
- **辞書**: `causal.*`（3 言語）と `orchestrator.op.causalTimeline`。中文は既存の語に合わせた（ターン = 回合 / 周 = 轮）

**テスト**: 単体 `causalTimeline.test.ts` 9 本 / 走査 `causalTimelineWiring.test.ts` 9 本（アイコンは根にだけ・取り直しの 2 つの契機・
ダイアログは body へ・座標を測らない・IPC の名前が Rust のコマンドと登録に一致・渡り方の 9 値が Rust の `TurnVia::label` と一致・
渡り方の鍵が 3 言語にある）。**変異 5 回とも予測どおり**（アイコンを全発話へ → 1 本 / 子を持つ区間の「待ち」を外す → 2 本 /
区間に触れたとき子ではなく自分を光らせる → 1 本 / 取り直しから `turnRecorded` を外す → 1 本 / 中文の渡り方の鍵を 1 つ欠く → 2 本 =
走査と既存の鍵集合の一致）。vitest 147 ファイル・1,293 本・vue-tsc 0・build 緑。**画面は実機で見ていない**（P4）。

## P3 台帳記録（2026-12-04）

- **DETAIL 3 言語**: 節「1 依頼の流れを図で見る」（ツール行を開く・束ねるの次。入口・図の読み方・続きの経路が元の依頼に入ること・
  材料は `turn` レコードだけで引数と本文を持たないこと・出ないもの・ログの `root=` `parent=` `via=`・旧版で壊れないこと）/
  ディレクトリ木に `causal.rs` / `lib/causalTimeline.ts` / `CausalTimelineDialog.vue` / 診断ログの段落に 1 文（日英。中文版は
  診断ログを要約だけで持つので足していない）
- **README 3 言語**: 📊 統計の行の末尾に 1 句（行数は 172 / 172 / 170 のまま）
- **PRIVACY は改訂しない**（D8 — 外へ送るものは増えていない。会話の書き出しの行は「利用者が明示的に書き出した会話」で、
  中に入る欄を列挙していない）
- **`data_contract.yaml` を 2 か所直した**: 凍結 3 に P1 の形（呼び手が渡すのは `Origin`、発話を作った点で `Cause` に確定）/
  `ask_cycle_contract` の計器 `ask refused:` の `via=` に `verify` `judge` `root` を足し、外部依頼が `ask` から `root` に変わったことを書いた
  （P1 の追従漏れ。P1 の記録には書いたが契約には写していなかった）

## P4 実機記録（2026-12-04）

開発ビルド（`app=0.1.0 profile=debug`）で利用者が 8 件とも確認。図は会話ペインの依頼の吹き出しの「この依頼の流れ」から開いた。

- **(1)(3)(7) 20:29 の 1 依頼で同時に踏めた** — ザリ（`agent`・計画の確認 ON）がロボットくん 1 号・2 号へ計画を提示 →
  承認 → 波 → 束ね → 束ねのターンがさらに 2 号へ `ask`。`turn:` 行 5 本が `root=351ff144-…` で揃い、図は 5 行
  （ザリ 依頼 / 1 号 波 1 / 2 号 波 1 / ザリ 束ね / └ 2 号 委譲（2 段下げ・親なしの印なし））。**承認は新しい予算の根を作るが、
  図の根は割れない**。根の行と波の行の間の空白が承認を押すまでの約 2 秒。合計 5 ターン・実効 84.9K・14.6 秒・≈ $0.23
- **(2)** 束ねの行の `ask_agent_5` の区間に触れると 2 号の委譲の行が光り、委譲の行に触れるとその区間に枠が付いた
- **(4)** ロボットくん 1 号に `whoami` を頼む → 承認待ちで停止 → 承認して「続けさせる」。図は 2 行（1 号 依頼・`run` の区間が
  黄色・「承認待ちで停止」/ └ 1 号 続行・2 周で完走）。根は 1 つ。最初にザリで試したが、ザリの許可リストの `bash *` で
  `bash -c whoami` が承認なしで通った（利用者の設定。11-12 に警告で名指しした 4 件の 1 つ）
- **(5)** 予定の発火（20:44:25 `turn start: … from=system`）が図の根になった（`via=root` `parent=-`）
- **(6)(8)** 開発ビルドを閉じて v0.7.5（`app=0.7.5 profile=release`・20:46:10）で同じ村を開き会話が読めた → v0.7.5 で
  20:29 の依頼より後の地点で分岐 → 開発ビルドで開き直し、元の会話と分岐した会話の両方で同じ図が出た

**実機で分かった形が 1 つ**: 計画の確認を経た波は承認のときにターンの外から配られるので、**提示したターンの `plan` の区間は子を
持たない**（区間は緑 = ツール、波の行に触れても根の行の区間は光らない）。親子のつながり（`parentId`）と字下げは正しい。
光らないのは承認を挟んだ波のホバーの結び付けだけ。直すなら `highlighted` が子の行から親の**行**を光らせる腕を足す形（区間を
持たない親子 = 転送・承認後の波・束ね・続行・再依頼に効く）。今は直していない。

**実機で踏んでいない経路**: 検証役（`via = verify`。結合テストだけ）/ 判断役の中継・検収の再依頼（どちらもテストが無く、
`origin` が必須の引数であることだけが留めている）/ 転送（結合テストだけ）。

## 未決

なし（2026-12-04 利用者が推しで確定）

1. ~~**入口**~~ → 会話ペインの根の発話だけ（契約の凍結 11）。旧文: — 会話ペインの根の発話だけか、統計画面のターンの一覧からも開けるか。推し: **会話ペインだけ**（統計は集計の画面で、
   1 依頼を見る画面ではない）
2. ~~**区間の上限**~~ → 1 ターン 256 本（凍結 7）。旧文: 1 ターン 256 本で足りるか。1 周に呼べる本数に上限は無く、周の上限は個体ごと（既定 36・この村は最大 64）。
   推し: **256**（実測の 1 ターンのツールは中央 4・p90 12）

## Notes

1. **Gemini の提案との差** — 提案は「今ある `Turn` レコードと `hop`・ツール所要時間から描ける」としていたが、親と根が無く、
   ツールの時間はログにしか無い。描くには D1〜D3 の 3 つが要る（どれもコアの小さな変更だが、封筒を組む全経路に触る）
2. **完遂の軸への効き** — 評価基盤の「完遂」は今 `reply: to=` / `author=core` / `acceptance:` のログ行を grep して数えている。
   この Spec の後は「`via = Ask | Plan | Verify | Judge` のターンの `stop`」を記録から数えられ、根ごとに「子のどれかが失敗・予算切れ・
   打ち切りで終わった依頼」を構造で拾える。集計の画面は範囲外（材料だけ揃える）
3. **`hop` は残す** — `hop` は `max_hops` の判定に使う配送の欄で、図のための欄ではない。図の深さは `parentId` から数える
4. **rev2 の査読対応**（2026-12-04。2 系統 = #1 16 点 / #2 7 点。重なりは 1 行にまとめた）

   | 指摘 | 判定 | 対応 |
   |---|---|---|
   | #1-1 波で `messageId` が衝突する | **反証** | 待つ配送は 1 通ごとに `AgentMessage::new` で発話を作り `shared.record` で記録する（`deliver_and_wait`）。6 体へ撒けば 6 つの id が別々に残る。「現況」と D1 に明記 |
   | #1-2 `wave` が封筒で運ばれない | 採用 | `Cause.plan_wave`。確認窓を経た波は提示時の番号を控えから写す |
   | #1-3 / #2-③ 区間と子が結べない | 採用 | `ToolSpan.children`。`deliver_and_wait` が子の id を返す |
   | #1-4 `deliver` と literal で `via` が決まらない / 判断役の配管 | 前提を訂正して採用 | 呼び手は既に `via` を文字列で渡している。`Cause` を引数で受ける形にして D1 に 12 経路の表。判断役は呼び出し元のツール呼び出しの中で走るので呼び出し元の `Cause` が手元にある |
   | #1-5 Goal 3「記録だけ」が偽 | 採用 | Goal 3 を「ターンの事実は記録だけ・表示の名前と単価は今の村と単価表」へ |
   | #1-6 旧版で壊れない根拠が無い | **反証** | 記録は JSON・`deny_unknown_fields` なし・旧版は `Record::Turn` を書き直さず `fork_session` もバイト列を写す（v0.7.5 のソースで確認）。根拠を D3 と「現況」に書き、P1 に往復の結合テスト・P4 に分岐の確認を足した |
   | #1-7 MCP の名前に引数が埋まる | **反証** | 名前は接続時に `tools/list` で 1 回決まる登録名で、呼び出しごとの値ではない。D3 に明記 |
   | #1-8 外へ出るものが増える | **反証** | 封筒はプロセスの中の受信箱の 1 通で、プロンプトにも扉の応答にも入らない。書き出しはローカルの利用者の操作。D8 の言葉を「ネットワークの外」へ精密にした |
   | #1-9 / #2-①⑥ 根 5 種に入口 3 種・確認窓の波が根に割れる・未決 1 との食い違い | 採用 | 図の根を予算の根から分け、続きの経路は元の根を引き継ぐ（D1）。根は 3 種だけになり入口と一致。rev1 の未決 1 は消えた。同報は宛先ごとに別の根（意図どおり） |
   | #1-10 転送が会話をまたぐ | **反証** | Spec 75 凍結 1 で転送も会話の参照を写し、子のターンの記録は既に根の会話へ書かれている。統計の振る舞いは変わらない |
   | #1-11 凍結と未決の矛盾 | 採用 | P0 は未決が閉じてから、と Tasks に明記。D の中の未決の値は推しとして書く |
   | #1-12 並列なら LLM の色が嘘 | 一部採用 | 周の中は直列（`for call in &calls`）なので区間は重ならない。承認・受信箱・判断役の待ちが LLM に混ざらないことを D3 に書き、色の名前を「再試行の待ちを含む」へ |
   | #1-13 / #2-④ 先頭 256 で後半が消える・`toolsDropped` が表に無い | 採用 | 子を持つ区間を全部残す規則へ。D2 の表と P0 に `toolsDropped` |
   | #1-14 どの `id` か曖昧 | 採用 | `AgentMessage.id` と明記。封筒は id を持たない |
   | #1-15 輪で止まらない・同時刻の並び | 採用 | 訪問済み集合・`orphan` の印・同時刻は seq 順 |
   | #1-16 8 字の衝突・旧い行の形 | 採用 | 全桁。この版の行は必ず 3 つ持つ |
   | #2-② IPC 1 本と 2 本の食い違い | 採用 | 見出しを 2 本へ |
   | #2-⑤ 検証役が `TurnVia` に無い | 採用 | `Verify`（波の番号つき） |
   | #2-⑦ `wave` と既存の `waves` が紛らわしい / Blocked・承認待ちの扱い | 採用 | `planWave` へ改名。`ToolSpan.state` を 4 値の閉じた列挙に |
