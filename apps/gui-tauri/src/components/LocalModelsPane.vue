<script setup lang="ts">
/**
 * ローカルのモデル（Spec 86 P2・D6）。モデル登録のダイアログの右側に出す。
 *
 * **外へ出るのは「ダウンロード」と「推論サーバーを取得」を押したときだけ**（`local_llm_contract` 3・15）。
 * 開いただけでは手元のファイルしか見ない。取得はこの画面を閉じても続き、開き直せば今の進みが出る。
 */
import { computed, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";

import { askConfirm } from "../composables/useConfirm";
import { useLocalModels } from "../composables/useLocalModels";
import { useOrchestrator } from "../composables/useOrchestrator";
import { formatError } from "../lib/errorText";
import * as ipc from "../lib/ipc";
import {
  downloadPercent,
  failureText,
  formatSize,
  parseModelUrl,
  RECOMMENDED,
  sameModel,
} from "../lib/localModels";
import type { ErrorPayload, LocalModelRef, LocalModelView } from "../types";
import LocalPlacementNote from "./LocalPlacementNote.vue";

const props = defineProps<{
  /** テンプレートが指しているのにこの端末に無いモデル。入力欄へ先に入れておく。 */
  wanted: LocalModelRef | null;
}>();
const emit = defineEmits<{ (e: "create-template", model: LocalModelRef): void }>();

const { t } = useI18n();
const { state } = useOrchestrator();
const { view, download, downloading, refresh } = useLocalModels();

const repo = ref(props.wanted?.repo ?? "");
const file = ref(props.wanted?.file ?? "");
const error = ref("");
const trashing = ref(false);

/** IPC を呼び、失敗はこの区画に出す。 */
async function guard(run: () => Promise<void>): Promise<void> {
  error.value = "";
  try {
    await run();
  } catch (err) {
    error.value = formatError(err as ErrorPayload);
  }
}

onMounted(() => guard(refresh));
// 「使用中」は個体の起動と停止で変わる。
watch(
  () => state.agents.map((a) => `${a.id}:${a.status}`).join(),
  () => guard(refresh),
);

/** URL を貼ったら 2 つの欄へ割る。 */
watch([repo, file], ([r, f]) => {
  const parsed = parseModelUrl(r) ?? parseModelUrl(f);
  if (!parsed) return;
  repo.value = parsed.repo;
  file.value = parsed.file;
});

const runtime = computed(() => view.value?.runtime ?? null);
const canDownload = computed(
  () => runtime.value !== null && !downloading.value && repo.value.trim() !== "" && file.value.trim() !== "",
);

const installed = (model: LocalModelRef) =>
  (view.value?.models ?? []).some((m) => m.present && sameModel(m, model));

/** 取得を始める。**呼び出し元は押したときの 3 つのボタンだけ。** */
async function start(model: LocalModelRef | null): Promise<void> {
  await guard(async () => {
    const outcome = await ipc.startLocalDownload(model);
    if (outcome !== "started") error.value = t(`localModels.start.${outcome}`);
  });
}

function startTyped(): void {
  void start({ repo: repo.value.trim(), file: file.value.trim() });
}

async function trash(model: LocalModelView): Promise<void> {
  const users = state.templates.filter((tpl) => tpl.localModel && sameModel(tpl.localModel, model));
  const lines = [t("localModels.trashMessage", { size: formatSize(model.bytes) })];
  if (users.length) {
    lines.push(t("localModels.trashTemplates", { names: users.map((u) => u.name).join(", ") }));
  }
  const ok = await askConfirm({
    title: t("localModels.trashTitle", { file: model.file }),
    message: lines.join("\n"),
    confirmLabel: t("localModels.trash"),
    danger: true,
  });
  if (!ok) return;
  trashing.value = true;
  await guard(async () => {
    const result = await ipc.trashLocalModel({ repo: model.repo, file: model.file });
    await refresh();
    if (result.outcome === "in_use") error.value = t("localModels.inUseHint");
    if (result.outcome === "failed") error.value = t("localModels.trashFailed", { detail: result.detail });
  });
  trashing.value = false;
}

/** GPU を使うかを変える。書けなければ、読み直した値（元のまま）へチェックを戻す。 */
async function setUseGpu(box: HTMLInputElement): Promise<void> {
  await guard(async () => {
    try {
      await ipc.setLocalUseGpu(box.checked);
    } finally {
      await refresh();
    }
  });
  box.checked = view.value?.useGpu ?? box.checked;
}

const percent = computed(() => (download.value ? downloadPercent(download.value) : null));
const failure = computed(() => (download.value?.failure ? failureText(download.value.failure) : null));
const cancelled = computed(() => download.value?.failure?.reason === "cancelled");
const target = computed(() =>
  download.value?.step === "model" && download.value.model
    ? download.value.model.file
    : t("localModels.runtimeName"),
);
</script>

<template>
  <div class="min-h-0 flex-1 space-y-4 overflow-y-auto p-4 text-[12px]" data-local-models>
    <p class="text-ink-dim">{{ $t("localModels.intro") }}</p>
    <!-- 速さの目安。測った値（Spec 86 と 87 の実測記録）から書く。 -->
    <p class="rounded border border-line bg-surface-0 p-2 text-[11px] text-ink-dim" data-local-speed>
      {{ $t("localModels.speed") }}
    </p>

    <!-- 進みと結末。画面を閉じても取得は続く。 -->
    <div v-if="download" class="space-y-1.5 rounded border border-line p-2" data-local-download>
      <template v-if="download.state === 'running'">
        <div class="flex items-center gap-2">
          <span class="min-w-0 flex-1 truncate">{{ $t("localModels.downloading", { name: target }) }}</span>
          <span class="tabular-nums text-ink-dim">
            {{ formatSize(download.done)
            }}<template v-if="download.total"> / {{ formatSize(download.total) }} · {{ percent }}%</template>
          </span>
          <button
            class="rounded border border-line px-2 py-0.5 text-[11px] hover:border-fail hover:text-fail"
            @click="guard(ipc.cancelLocalDownload)"
          >
            {{ $t("localModels.cancel") }}
          </button>
        </div>
        <div class="h-1.5 overflow-hidden rounded bg-surface-2">
          <div class="h-full bg-accent" :style="{ width: `${percent ?? 0}%` }" />
        </div>
        <p class="text-[11px] text-ink-dim">{{ $t("localModels.keepsGoing") }}</p>
      </template>
      <div v-else class="flex items-start gap-2">
        <div class="min-w-0 flex-1">
          <p v-if="download.state === 'done'" class="text-run">{{ $t("localModels.done", { name: target }) }}</p>
          <template v-else-if="failure">
            <p :class="cancelled ? 'text-ink-dim' : 'text-fail'">
              {{ $t(failure.key, failure.params) }}
            </p>
            <p v-if="download.failure?.detail" class="break-all font-mono text-[10px] text-ink-dim">
              {{ download.failure.detail }}
            </p>
          </template>
        </div>
        <button
          class="px-1 text-ink-dim hover:text-ink"
          :title="$t('localModels.dismiss')"
          @click="guard(ipc.dismissLocalDownload)"
        >
          ✕
        </button>
      </div>
    </div>
    <p v-if="error" class="whitespace-pre-wrap break-all text-fail">{{ error }}</p>

    <template v-if="view">
      <p v-if="view.catalogError" class="text-fail">
        {{ $t("localModels.catalogError", { detail: view.catalogError }) }}
      </p>
      <p v-if="!runtime" class="text-warn">{{ $t("localModels.start.unsupported") }}</p>

      <section>
        <h4 class="mb-1.5 font-semibold">{{ $t("localModels.installedTitle") }}</h4>
        <p v-if="!view.models.length" class="text-[11px] text-ink-dim">{{ $t("localModels.none") }}</p>
        <ul class="space-y-1.5">
          <li
            v-for="m in view.models"
            :key="`${m.repo}/${m.file}`"
            class="flex items-center gap-2 rounded border border-line px-2 py-1.5"
          >
            <div class="min-w-0 flex-1">
              <p class="truncate font-mono" :title="m.file">{{ m.file }}</p>
              <p class="truncate text-[11px] text-ink-dim" :title="m.sha256">
                {{ m.repo }} · {{ formatSize(m.bytes) }} · sha256 {{ m.sha256.slice(0, 12) }}
              </p>
              <p v-if="!m.present" class="text-[11px] text-warn">{{ $t("localModels.fileMissing") }}</p>
              <template v-else-if="m.running">
                <p class="text-[11px] text-run">{{ $t("localModels.serverRunning") }}</p>
                <LocalPlacementNote :placement="m.placement" />
              </template>
            </div>
            <button
              class="shrink-0 rounded border border-line px-2 py-1 text-[11px] hover:border-accent hover:text-accent disabled:opacity-40"
              :disabled="!m.present"
              @click="emit('create-template', { repo: m.repo, file: m.file })"
            >
              {{ $t("localModels.createTemplate") }}
            </button>
            <button
              class="shrink-0 rounded border border-line px-2 py-1 text-[11px] text-fail hover:border-fail disabled:opacity-40"
              :disabled="m.inUse || trashing"
              :title="m.inUse ? $t('localModels.inUseHint') : undefined"
              @click="trash(m)"
            >
              {{ $t("localModels.trash") }}
            </button>
          </li>
        </ul>
        <!-- モデルはあるのに推論サーバーが無い（Fuseforks の更新で固定する版が変わった）形。 -->
        <p v-if="runtime && !runtime.installed && view.models.length" class="mt-2 text-[11px] text-warn">
          {{ $t("localModels.runtimeMissing", { version: runtime.version }) }}
          <button
            class="ml-1 underline hover:text-ink disabled:opacity-40"
            :disabled="downloading"
            @click="start(null)"
          >
            {{ $t("localModels.getRuntime", { size: formatSize(runtime.bytes) }) }}
          </button>
        </p>
      </section>

      <!-- GPU（Spec 87）。端末の設定で、村には入らない。 -->
      <section v-if="runtime" data-local-gpu>
        <label class="flex items-center gap-2" :class="{ 'opacity-50': view.settingsError }">
          <input
            type="checkbox"
            :checked="view.useGpu"
            :disabled="view.settingsError !== null"
            @change="setUseGpu($event.target as HTMLInputElement)"
          />
          <span>{{ $t("localModels.useGpu") }}</span>
        </label>
        <p v-if="view.settingsError" class="mt-1 text-[11px] text-fail">
          {{ $t("localModels.settingsError", { detail: view.settingsError }) }}
        </p>
        <p v-else class="mt-1 text-[11px] text-ink-dim">{{ $t("localModels.useGpuHint") }}</p>
      </section>

      <section v-if="runtime" class="space-y-2">
        <h4 class="font-semibold">{{ $t("localModels.addTitle") }}</h4>
        <!-- 押す前に、どこから何を取るかを言う。 -->
        <p class="text-[11px] text-ink-dim">
          {{ $t("localModels.sources") }}
          <template v-if="!runtime.installed">
            {{ $t("localModels.runtimeAlso", { size: formatSize(runtime.bytes) }) }}
          </template>
        </p>
        <ul class="space-y-1.5">
          <li
            v-for="r in RECOMMENDED"
            :key="r.file"
            class="flex items-center gap-2 rounded border border-line px-2 py-1.5"
          >
            <div class="min-w-0 flex-1">
              <p>{{ r.label }} · {{ formatSize(r.bytes) }}</p>
              <p class="text-[11px] text-ink-dim">
                <template v-if="r.gpuSecondsPer38k">
                  {{ $t("localModels.gpu38k", { seconds: r.gpuSecondsPer38k }) }} ·
                </template>
                {{ $t("localModels.cpu4k", { seconds: r.cpuSecondsPer4k }) }}
              </p>
              <p v-if="r.trialOnly" class="text-[11px] text-warn">{{ $t("localModels.trialOnly") }}</p>
            </div>
            <span v-if="installed(r)" class="text-[11px] text-run">{{ $t("localModels.alreadyInstalled") }}</span>
            <button
              v-else
              class="shrink-0 rounded border border-line px-2 py-1 text-[11px] hover:border-accent hover:text-accent disabled:opacity-40"
              :disabled="downloading"
              @click="start({ repo: r.repo, file: r.file })"
            >
              {{ $t("localModels.download") }}
            </button>
          </li>
        </ul>

        <div class="grid grid-cols-[96px_minmax(0,1fr)] items-center gap-x-3 gap-y-2 pt-1">
          <label class="text-ink-dim" for="local-model-repo">{{ $t("localModels.repo") }}</label>
          <input
            id="local-model-repo"
            v-model="repo"
            spellcheck="false"
            placeholder="owner/name"
            class="rounded border border-line bg-surface-0 px-2 py-1 font-mono outline-none focus:border-accent"
          />
          <label class="text-ink-dim" for="local-model-file">{{ $t("localModels.file") }}</label>
          <input
            id="local-model-file"
            v-model="file"
            spellcheck="false"
            placeholder="model-Q4_K_M.gguf"
            class="rounded border border-line bg-surface-0 px-2 py-1 font-mono outline-none focus:border-accent"
          />
        </div>
        <div class="flex items-center gap-2">
          <p class="min-w-0 flex-1 text-[11px] text-ink-dim">{{ $t("localModels.typedHint") }}</p>
          <button
            class="shrink-0 rounded bg-accent px-3 py-1 text-[11px] font-medium text-surface-0 disabled:opacity-40"
            :disabled="!canDownload"
            @click="startTyped"
          >
            {{ $t("localModels.download") }}
          </button>
        </div>
      </section>
    </template>
  </div>
</template>
