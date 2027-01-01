<script setup lang="ts">
/**
 * 目標の案（Spec 93）の全文。会話ペインの帯の「全文」と、目標のタブが同じ部品で描く
 * （読む場所で見える欄が違うと、片方だけを見て承認した人が依頼文を見落とす）。
 *
 * **日時は計算して出さない** — 最初の 1 回は「承認してから N 分後」（承認した時刻で決まる）。
 */
import { afterApproval, SUGGESTED_CEILING } from "../lib/goalSuggestions";
import { formatClock } from "../lib/clock";
import type { GoalSuggestionView } from "../types";
import RelativeTime from "./RelativeTime.vue";

defineProps<{ suggestion: GoalSuggestionView }>();
</script>

<template>
  <dl class="selectable space-y-1.5" data-goal-suggestion-detail>
    <div>
      <dt class="text-ink-dim">{{ $t("goals.objective") }}</dt>
      <dd class="whitespace-pre-wrap text-ink">{{ suggestion.objective }}</dd>
    </div>
    <div>
      <dt class="text-ink-dim">{{ $t("goals.suggestion.doneWhenHeading") }}</dt>
      <dd class="whitespace-pre-wrap text-ink">{{ suggestion.doneWhen }}</dd>
    </div>
    <div>
      <dt class="text-ink-dim">
        {{ $t("goals.suggestion.firstRunHeading") }}
        <template v-if="suggestion.firstRun">
          ·
          {{
            $t(afterApproval(suggestion.firstRun.afterMinutes).key, {
              count: afterApproval(suggestion.firstRun.afterMinutes).count,
            })
          }}
        </template>
      </dt>
      <dd class="whitespace-pre-wrap text-ink">
        {{ suggestion.firstRun ? suggestion.firstRun.message : $t("goals.suggestion.none") }}
      </dd>
    </div>
    <div class="flex flex-wrap gap-x-3 text-ink-dim">
      <span>
        {{
          suggestion.deadlineMs == null
            ? $t("goals.suggestion.noDeadline")
            : $t("goals.deadlineAt", { time: formatClock(new Date(suggestion.deadlineMs)) })
        }}
      </span>
      <span>{{ $t("goals.suggestion.ceiling", { ceiling: SUGGESTED_CEILING.toLocaleString("en-US") }) }}</span>
      <RelativeTime :ms="suggestion.suggestedAtMs" />
      <span v-if="suggestion.replaced > 0">
        {{ $t("goals.suggestion.replaced", { count: suggestion.replaced }) }}
      </span>
    </div>
    <p v-if="!suggestion.ownerExists" class="text-warn">
      {{ $t("goals.ownerMissing", { id: suggestion.agentId }) }}
    </p>
  </dl>
</template>
