<script setup lang="ts">
/**
 * Soul.md への移行の案内（Spec 83 追補）。
 *
 * サーヴァントのフォルダに旧い `Construct.md` / `SKILL.md` が残っている間だけ、設定ダイアログの
 * 右のエディタの下（保存ボタンの上）に浮かべる。移行は起動時に済んでおり Soul.md には旧 2 枚が
 * つないで入っているので、案内するのは**整理の仕方**（いつも効く人格は Soul.md に残す・場面限定の
 * 手順はスキルへ移す・チェックで使えるようにする・旧 2 枚を消す）。
 *
 * **旧 2 枚を消すまで毎回出る。** ✕ はこの表示を閉じるだけで、どこにも保存しない — ダイアログを
 * 開き直すとまた出る。消すことが「整理が済んだ」の合図で、コアは中身を見ない。
 */
import { ref, watch } from "vue";
import * as ipc from "../lib/ipc";
import type { AgentId } from "../types";

const props = defineProps<{ agentId: AgentId }>();
const emit = defineEmits<{ (e: "open-folder"): void }>();

/** 手順の行（辞書の鍵 `soulMigration.steps.<key>`）。並びがそのまま画面の番号。 */
const STEP_KEYS = ["review", "skills", "check", "remove"] as const;

const files = ref<string[]>([]);
const dismissed = ref(false);

async function refresh(): Promise<void> {
  dismissed.value = false;
  try {
    files.value = await ipc.listLegacySoulFiles(props.agentId);
  } catch {
    // 案内は付加情報。確かめられなければ出さない（「無い」とは言わず、黙る）。
    files.value = [];
  }
}

watch(() => props.agentId, refresh, { immediate: true });

defineExpose({ STEP_KEYS });
</script>

<template>
  <div
    v-if="files.length > 0 && !dismissed"
    class="absolute inset-x-3 bottom-[52px] z-10 max-h-[70%] overflow-y-auto rounded-lg border border-accent/50 bg-surface-2 p-3 text-[11px] shadow-xl"
    role="note"
    data-soul-migration
  >
    <div class="mb-1.5 flex items-start gap-2">
      <h4 class="flex-1 font-semibold text-accent">{{ $t("soulMigration.title") }}</h4>
      <button
        class="px-1 text-ink-dim hover:text-ink"
        :aria-label="$t('soulMigration.close')"
        :title="$t('soulMigration.close')"
        data-soul-migration-close
        @click="dismissed = true"
      >
        ✕
      </button>
    </div>
    <p class="mb-2 leading-relaxed text-ink">{{ $t("soulMigration.lead") }}</p>
    <ol class="mb-2 list-decimal space-y-1 pl-4 leading-relaxed text-ink">
      <li v-for="key in STEP_KEYS" :key="key">{{ $t(`soulMigration.steps.${key}`) }}</li>
    </ol>
    <p class="mb-2 leading-relaxed text-ink-dim">{{ $t("soulMigration.note") }}</p>
    <div class="flex items-center gap-2">
      <span class="min-w-0 flex-1 truncate font-mono text-ink-dim">
        {{ $t("soulMigration.files", { files: files.join(" / ") }) }}
      </span>
      <button
        class="shrink-0 rounded border border-line px-2 py-0.5 text-ink-dim hover:border-accent hover:text-accent"
        data-soul-migration-folder
        @click="emit('open-folder')"
      >
        {{ $t("soulMigration.openFolder") }}
      </button>
    </div>
  </div>
</template>
