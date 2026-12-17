<script setup lang="ts">
/**
 * 発話に添える接地の来歴（Spec 05 Phase 4）。
 *
 * # なぜ吹き出しの外に出すか
 *
 * これは**モデルの発言ではなく、こちらが観測した事実**である。本文と同じ地に
 * 置くと、モデルが書いた「出典」と、実際に返ってきた参照元の区別が消える。
 * その区別を守ることが、この欄の存在理由そのものになる。
 *
 * # なぜ 0 件でも欄を消さないか
 *
 * `sources` が空であることは、情報が無いのではなく **「出典は存在しない」という
 * 判定**である。黙って畳むと、利用者は本文中の URL を出典だと信じる。
 * その URL は、参照元を運ぶ経路を持たないモデルが**作ったもの**でありうる。
 *
 * # 多いときだけ一覧を畳む（2026-12-17）
 *
 * 検索語と参照元は件数を減らさないので、多いターンでは来歴だけで会話を埋める
 * （実機で検索語 50 件超）。規則は `lib/groundingFold.ts`。畳むのは 2 つの一覧だけで、
 * 見出し・エンジン名・件数と「参照元は返ってきていません」の文は畳みの外に置く。
 * 畳まないときの見た目は以前と同じ（`div` と `p` のまま）。
 */
import { computed } from "vue";
import { openUrl } from "@tauri-apps/plugin-opener";

import {
  isOpenableUrl,
  sourceIcon,
  sourceLabel,
  type GroundingView,
} from "../lib/grounding";

import { foldsGrounding, groundingCounts } from "../lib/groundingFold";

const props = defineProps<{ view: GroundingView }>();

/** 一覧を畳んで出すか。 */
const folded = computed(() => foldsGrounding(props.view));
/** 畳んだときに見出しへ出す件数。 */
const counts = computed(() => groundingCounts(props.view));

/** 参照元を外部ブラウザで開く。http / https 以外は無視する。 */
function open(uri: string): void {
  if (isOpenableUrl(uri)) void openUrl(uri);
}
</script>

<template>
  <div
    class="mt-1 min-w-0 max-w-full rounded-lg border border-line bg-surface-1 px-2 py-1.5 text-[10px] leading-relaxed text-ink-dim"
  >
    <!-- 畳むときだけ details / summary になる。畳まないときは以前と同じ div / p。 -->
    <component :is="folded ? 'details' : 'div'" class="group" data-grounding-list>
    <component
      :is="folded ? 'summary' : 'p'"
      class="flex flex-wrap items-baseline gap-1"
      :class="folded ? 'cursor-pointer list-none select-none' : ''"
    >
      <svg
        v-if="folded"
        class="size-2 shrink-0 self-center transition-transform group-open:rotate-90"
        viewBox="0 0 8 8"
        fill="currentColor"
        aria-hidden="true"
      >
        <path d="M2 0.5 6.5 4 2 7.5z" />
      </svg>
      <span class="font-medium text-ink">{{ $t("grounding.heading") }}</span>
      <!-- エンジン名は記録から引く。固定文にすると、Google 以外で接地した
           発話が「Google 検索」と名乗る（実機で Grok の X 検索が誤って
           そう出ていた）。 -->
      <span>{{ $t(`grounding.engine.${view.engine}`) }}</span>
      <span v-if="folded" class="tabular-nums" data-grounding-counts>{{
        $t("grounding.counts", counts)
      }}</span>
    </component>

    <p v-if="view.queries.length" class="mt-0.5 wrap-anywhere">
      <span class="mr-1">{{ $t("grounding.queries") }}</span>
      <span
        v-for="query in view.queries"
        :key="query"
        class="mr-1 inline-block rounded bg-surface-2 px-1 py-px text-ink"
        >{{ query }}</span
      >
    </p>

    <!--
      **1 行ずつではなく横へ流す。** X 検索は同じホストの投稿を数十件返すので
      （実機で 45 件）、縦に積むと来歴だけで画面を埋める。件数を先に出すのは、
      読む前に規模が分かるようにするため — 打ち切りはしない（黙って減らすと
      「これで全部」と読まれる）。
    -->
    <p v-if="!view.sourcesMissing" class="mt-0.5 wrap-anywhere">
      <span class="mr-1">{{ $t("grounding.sources", { count: view.sources.length }) }}</span>
      <template v-for="(source, index) in view.sources" :key="source.uri">
        <button
          type="button"
          class="text-left text-accent underline decoration-dotted underline-offset-2 hover:decoration-solid"
          :title="source.uri"
          @click="open(source.uri)"
        >
          <!--
            X の投稿だけに付くマーク。**`fill` は `currentColor`** —
            原本は fill 指定が無く、SVG の既定である黒になる。ダーク背景では
            見えず、テーマにも追従しない（Auto Fit のアイコンで踏んだのと
            同じ形。もらった図形もそのままでは置かない）。
          -->
          <svg
            v-if="sourceIcon(source) === 'x'"
            class="mr-0.5 inline-block size-2.5 align-[-0.1em]"
            viewBox="0 0 24 24"
            fill="currentColor"
            xmlns="http://www.w3.org/2000/svg"
            aria-hidden="true"
          >
            <path
              d="M18.244 2.25h3.308l-7.227 8.26 8.502 11.24H16.17l-5.214-6.817L4.99 21.75H1.68l7.73-8.835L1.254 2.25H8.08l4.713 6.231zm-1.161 17.52h1.833L7.084 4.126H5.117z"
            />
          </svg>{{ sourceLabel(source) }}</button
        ><span v-if="index < view.sources.length - 1" class="mr-1">,</span>
      </template>
    </p>
    </component>

    <!-- 本文に URL が無い返答でも文が成立する形にする。「本文中の URL は」と
         書くと、URL を書かなかった返答では存在しないものを指してしまう。
         **畳みの外に置く** — 出典が無いことは、一覧を畳んでいても読める。 -->
    <p v-if="view.sourcesMissing" class="mt-0.5" data-grounding-missing>
      {{ $t("grounding.sourcesMissing") }}
    </p>
  </div>
</template>
