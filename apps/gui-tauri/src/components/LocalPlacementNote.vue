<script setup lang="ts">
/** ローカルのモデルがどこで動いているかの 1 行（Spec 87 D3）。読めなかったときは何も出さない。 */
import { computed } from "vue";

import { placementText } from "../lib/localModels";
import type { LocalPlacement } from "../types";

const props = defineProps<{ placement: LocalPlacement | null | undefined }>();
const TONES = { run: "text-run", warn: "text-warn", dim: "text-ink-dim" } as const;
const note = computed(() => placementText(props.placement));
</script>

<template>
  <p v-if="note" class="text-[11px]" :class="TONES[note.tone]" data-local-placement>
    {{ $t(note.key, note.params) }}
  </p>
</template>
