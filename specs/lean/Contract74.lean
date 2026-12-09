/-
  failures.md #74 の形式化（2026-12-10）— 契約の 1 つの箇条書きが自分の中で矛盾していた。

  回し方: このフォルダで `lean Contract74.lean`（`lean-toolchain` が版を決める。elan が要る）。
  エラーが 0 件で終われば定理はすべて成り立っている。`#eval` の出力が 矛盾する前提の最小の組（SMT の unsat core に当たる）。
  状態は Bool の組だけで閉じているので、`decide`（全通りの総当たり）で判定する。
  Lean 4 core だけで、Mathlib は使わない。

  **前提を緩めて通さない。** 定理が通らなくなったら、直すのは前提の書き下しが
  契約の文面と合っているかであって、定理の向きではない（`specs/tla/` の
  「違反しなくなったら直すのは .tla」と同じ規律）。
  **後知恵が入っている。** 答えを知ってから書いたので、どの前提を取り出すかは
  書き手が選んでいる（下の「前提」の各行は契約の文面の引用か、その読み方）。
-/

/-! ## #74 — run の承認画面で、allow が空の個体に 1 件目を足せない

2026-08-05 の `data_contract.yaml`（`command_tool_contract`）から取った前提:

* D10 後半: 「enabledTools に run を入れても allow が空なら提示されず実行もできない」
* 届く: 「提示されず実行もできない」= 提示されないツールへの呼び出しは run に届かない
* 3 状態: 「どちらにも無い = 拒否して pending へ積む」（積むのは run が呼び出しを受けたとき）
* D9: 「pending に該当が無ければ承認も却下もしない」
* D10 前半: 「run.json を持たない個体は『全部 pending』」
* Spec 20 の目的: allow が空の個体でも、承認画面から 1 件目を allow へ足せる
-/

/-- ある個体が、allow に無いコマンドで run を呼ぼうとした瞬間の状態。 -/
structure S74 where
  runEnabled : Bool   -- enabledTools に run がある
  allowEmpty : Bool   -- allow が空（run.json が無い個体を含む）
  presented  : Bool   -- run がモデルへ提示される
  reaches    : Bool   -- 呼び出しが run に届く
  pending    : Bool   -- pending に 1 件積まれる
  approvable : Bool   -- 承認画面から allow へ足せる
deriving Repr, DecidableEq

/-- 前提に名前を付けておく（どれとどれがぶつかるかを後で総当たりするため）。 -/
inductive P74 where
  | d10Late   -- allow が空なら提示しない
  | reach     -- 提示されないものは届かない
  | threeState-- 届いた未知のコマンドは pending へ
  | d9        -- 承認できるのは pending にあるものだけ
  | d10Early  -- run.json を持たない個体は「全部 pending」
  | goal20    -- Spec 20: 1 件目を承認画面から足せる
deriving Repr, DecidableEq

def P74.holds : P74 → S74 → Bool
  | .d10Late,    s => s.presented == (s.runEnabled && !s.allowEmpty)
  | .reach,      s => s.reaches == s.presented
  | .threeState, s => s.pending == s.reaches    -- allow が空なので届いた呼び出しはすべて未知
  | .d9,         s => s.approvable == s.pending
  | .d10Early,   s => !(s.runEnabled && s.allowEmpty) || s.pending
  | .goal20,     s => !(s.runEnabled && s.allowEmpty) || s.approvable

def allS74 : List S74 := Id.run do
  let bs := [false, true]
  let mut out := []
  for a in bs do for b in bs do for c in bs do for d in bs do for e in bs do for f in bs do
    out := ⟨a, b, c, d, e, f⟩ :: out
  return out

/-- 前提の集合を、run を有効にした allow が空の個体で満たす状態が 1 つでもあるか。 -/
def sat74 (ps : List P74) : Bool :=
  allS74.any fun s => s.runEnabled && s.allowEmpty && ps.all (·.holds s)

def allP74 : List P74 := [.d10Late, .reach, .threeState, .d9, .d10Early, .goal20]

/-- 当時の契約の前提をすべて並べると、満たす状態が無い（= 矛盾）。 -/
theorem contract74_inconsistent : sat74 allP74 = false := by decide

/-- SMT の unsat core に当たるもの: 満たせない部分集合のうち、どの 1 つを抜いても満たせるもの。 -/
def sublists {α} : List α → List (List α)
  | [] => [[]]
  | x :: xs => let r := sublists xs; r.map (x :: ·) ++ r

def minimalCores74 : List (List P74) :=
  (sublists allP74).filter fun ps =>
    !sat74 ps && ps.all fun p => sat74 (ps.erase p)

#eval minimalCores74

/-- 処方（2026-08-06）: 提示を決めるのは enabledTools の 1 段だけ。allow が空でも提示する。 -/
def holdsFixed : P74 → S74 → Bool
  | .d10Late, s => s.presented == s.runEnabled
  | p, s => p.holds s

def sat74Fixed (ps : List P74) : Bool :=
  allS74.any fun s => s.runEnabled && s.allowEmpty && ps.all (holdsFixed · s)

/-- 直した契約では、同じ前提を並べても満たす状態がある。 -/
theorem contract74_fixed_consistent : sat74Fixed allP74 = true := by decide

/-- そして Spec 20 の目的は規則から導かれる（目的を前提に入れなくても成り立つ）。 -/
theorem contract74_fixed_goal :
    allS74.all (fun s =>
      !( [P74.d10Late, .reach, .threeState, .d9].all (holdsFixed · s) )
      || !(s.runEnabled && s.allowEmpty) || s.approvable) = true := by decide
