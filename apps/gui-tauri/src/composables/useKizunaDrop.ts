/**
 * サーヴァントを絆の地図のノードへ落として絆を張る経路の共有部分（Spec 21）。
 *
 * 入口は 2 つ — 一覧のカード（`AgentList.vue`。Sortable の force-fallback で動かす）と、左を畳んだ
 * ときの縦バーのアイコン（`AgentRail.vue`。ポインタのイベントで自前に動かす。2026-12-07 利用者要望 —
 * 「アイコンになったときも絆へのドラッグで配線されるように」）。**動かし方は入口ごとに違うが、
 * 地図の上での見た目・どのノードに落ちたか・張れるか・張れないときの応答はここ 1 箇所**。
 * 2 箇所に書くと、片方だけ判断役を受け側にし忘れる（Spec 62 D9）・片方だけ無音になる（D3）。
 */
import { useOrchestrator } from "./useOrchestrator";
import { tieAddition, type DropPoint } from "../lib/kizunaDrop";
import type { AgentId } from "../types";

/** ドラッグ開始時に測った地図の矩形。copy カーソルの判定に使う。 */
let mapRect: DOMRect | null = null;

function trackPointer(event: PointerEvent): void {
  if (!mapRect) return;
  const inside =
    event.clientX >= mapRect.left &&
    event.clientX <= mapRect.right &&
    event.clientY >= mapRect.top &&
    event.clientY <= mapRect.bottom;
  document.body.classList.toggle("kizuna-drop-target", inside);
}

export function useKizunaDrop() {
  const orchestrator = useOrchestrator();
  const { state } = orchestrator;

  return {
    /**
     * ドラッグを始めた。地図の矩形に入ったら copy カーソルで「落とせる」を示す
     * （矩形判定だけの安い検査。D2 の連続ヒットテストとは別物）。
     */
    begin(): void {
      mapRect = document.querySelector(".v-ng-container")?.getBoundingClientRect() ?? null;
      document.addEventListener("pointermove", trackPointer);
    },

    /** ドラッグを終えた（落とした先に関わらず必ず呼ぶ）。 */
    end(): void {
      document.removeEventListener("pointermove", trackPointer);
      document.body.classList.remove("kizuna-drop-target");
      mapRect = null;
    },

    /**
     * 落とした点にある地図のノード。無ければ `null`。
     *
     * 分身（一覧のカードの分身・縦バーの影）はここを呼ぶ時点で当たらない — カードの分身は
     * イベント配送前に除去済み（Spec 21 P0 実測 2）、縦バーの影は `pointer-events: none`。
     * `closest` は輪・名前等の子要素から辿るため。
     *
     * **選択子は自前の属性にする**（2026-08-13）。以前はここに描画ライブラリのクラス名
     * （`.vue-flow__node`）を書いており、**地図の描画を差し替えた瞬間に黙って壊れた** — 型検査にも
     * lint にも掛からない種類の結合。`data-kizuna-node` は `TopologyMap` が自分で付けているので、
     * ライブラリを変えても意味が変わらない。**id もここから読む**（属性 1 つで両方足りる）。
     */
    nodeAt(point: DropPoint | null): Element | null {
      if (!point) return null;
      return document.elementFromPoint(point.x, point.y)?.closest("[data-kizuna-node]") ?? null;
    },

    /**
     * `sourceId` からノードの個体へ絆を張る。判断役のノードにも落とせる
     * （Spec 62 D9 — サーヴァント → 判断役の線は今の線と同じ引き方）。
     */
    async tie(sourceId: AgentId, node: Element): Promise<void> {
      const targetId = node.getAttribute("data-kizuna-node") as AgentId | null;
      if (!targetId) return;
      const next = tieAddition(state.agents, sourceId, targetId, state.judges.map((j) => j.id));
      if (!next) {
        // 接続済み（方向付き）か自分自身。無音にしない（D3）—
        // 「届いたが張られなかった」ことをノードのパルスで返す。
        node.classList.add("kizuna-pulse");
        window.setTimeout(() => node.classList.remove("kizuna-pulse"), 400);
        return;
      }
      await orchestrator.setConnections(sourceId, next);
    },
  };
}
