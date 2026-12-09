/-
  failures.md #64 の形式化（2026-12-10）— 「既定 ON で新設」が明示配列の個体に届かない。
  規則どうしは矛盾しない。Spec の約束（宣言すれば出る）が規則から導けないことを、反例で示す。

  回し方: このフォルダで `lean Contract64.lean`（`lean-toolchain` が版を決める。elan が要る）。
  エラーが 0 件で終われば定理はすべて成り立っている。`#eval` の出力が 約束を破る状態（反例）。
  状態は Bool の組だけで閉じているので、`decide`（全通りの総当たり）で判定する。
  Lean 4 core だけで、Mathlib は使わない。

  **前提を緩めて通さない。** 定理が通らなくなったら、直すのは前提の書き下しが
  契約の文面と合っているかであって、定理の向きではない（`specs/tla/` の
  「違反しなくなったら直すのは .tla」と同じ規律）。
  **後知恵が入っている。** 答えを知ってから書いたので、どの前提を取り出すかは
  書き手が選んでいる（下の「前提」の各行は契約の文面の引用か、その読み方）。
-/

/-! ## #64 — 「既定 ON で新設」した rag が、明示配列の個体に届かない

Spec 18 当時の前提:

* 既定集合: rag は DEFAULT_ENABLED_TOOLS に入る（enabledTools が null の個体には有効）
* 明示配列: enabledTools が明示配列なら、その配列に書かれたものだけ
* 自動では増えない（enabled_tools_invariant）: rag より前から居る個体の明示配列に rag は無い
* 2 段ゲート: 提示 = enabledTools で有効 かつ rag_sources の宣言がある
* Spec 18 の約束: 宣言した個体には rag が出る
-/

structure S64 where
  isNull     : Bool   -- enabledTools が null（既定に従う）
  arrayHasRag: Bool   -- 明示配列に rag が書かれている
  olderAgent : Bool   -- rag が入る前から居る個体
  declared   : Bool   -- rag_sources に宣言がある
deriving Repr, DecidableEq

def S64.enabled (s : S64) : Bool := if s.isNull then true else s.arrayHasRag
/-- 自動では増えない。 -/
def S64.noAuto (s : S64) : Bool := !(s.olderAgent && !s.isNull) || !s.arrayHasRag
/-- 2 段ゲート（Spec 18 rev3）。 -/
def S64.presentedOld (s : S64) : Bool := s.enabled && s.declared
/-- 処方（D13）: 宣言だけで決める。 -/
def S64.presentedNew (s : S64) : Bool := s.declared

def allS64 : List S64 := Id.run do
  let bs := [false, true]
  let mut out := []
  for a in bs do for b in bs do for c in bs do for d in bs do
    out := ⟨a, b, c, d⟩ :: out
  return out

/-- 約束「宣言すれば出る」を破る状態（規則は守っている）。 -/
def counterexamples64 : List S64 :=
  allS64.filter fun s => s.noAuto && s.declared && !s.presentedOld

#eval counterexamples64

/-- 約束は当時の規則から導けない — 反例がある。 -/
theorem promise64_fails : counterexamples64 ≠ [] := by decide

/-- ただし既定に従う個体（null）だけを見れば約束は成り立つ。新しい村のテストが通った理由。 -/
theorem promise64_holds_for_null :
    allS64.all (fun s => !s.isNull || !s.declared || s.presentedOld) = true := by decide

/-- 処方（D13）の後は、どの個体でも約束が成り立つ。 -/
theorem promise64_fixed :
    allS64.all (fun s => !s.declared || s.presentedNew) = true := by decide
