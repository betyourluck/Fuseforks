<script setup lang="ts">
/**
 * エージェント設定のモーダル。左ペインのカードの鉛筆から開く。
 *
 * 右ペインに常駐させていた頃は、読み取り専用のプレビューと ✏️ による編集モードの
 * 二段構えにしていた。誤クリックで稼働中の設定を書き換えないための保険だったが、
 * **モーダルを開く操作そのものが既に意図の表明**なので、ここでは直接編集にする。
 *
 * 下書きは別に持ち、保存するまでコアへ送らない。1 フィールド変更するたびに
 * IPC を飛ばすと、途中の不整合な状態（接続先を差し替える最中の空配列など）が
 * コアの検査に引っかかる。
 */
import { computed, ref, watch } from "vue";
import { dialogSizeClass } from "../lib/dialogSize";
import DialogSizeButton from "./DialogSizeButton.vue";
import { useI18n } from "vue-i18n";
import { join } from "@tauri-apps/api/path";
import { openPath } from "@tauri-apps/plugin-opener";
import { open as openDialog } from "@tauri-apps/plugin-dialog";

import MarkdownEditor from "./MarkdownEditor.vue";
import SkillChecklist from "./SkillChecklist.vue";
import SoulMigrationCard from "./SoulMigrationCard.vue";
import McpOAuthControls from "./McpOAuthControls.vue";
import { snapshotToSpec } from "../lib/agentSpec";
import { planHints, servantPeerCount } from "../lib/allowPlan";
import { unsavedSummary } from "../lib/agentSettingsUnsaved";
import { avatarHue, avatarInitial } from "../lib/avatar";
import { compactNumber } from "../lib/format";
import { fileToWebpIcon } from "../lib/iconImage";
import * as ipc from "../lib/ipc";
import { judgesInOrder } from "../lib/judges";
import { askConfirm } from "../composables/useConfirm";
import { useOrchestrator } from "../composables/useOrchestrator";
import {
  STATUS_LABEL_KEYS,
  type AgentId,
  type AgentMcpStatus,
  type AgentSpec,
} from "../types";

const props = defineProps<{ agentId: AgentId }>();
const emit = defineEmits<{ (e: "close"): void }>();

const { t } = useI18n();
const orchestrator = useOrchestrator();
const { state } = orchestrator;

const agent = computed(
  () => state.agents.find((a) => a.id === props.agentId) ?? null,
);

/** 自分以外のエージェント。接続先の候補。 */
const others = computed(() =>
  state.agents.filter((a) => a.id !== props.agentId),
);

/**
 * 判断役（Spec 62 D9）。サーヴァント → 判断役の線は、この画面のチェックでも引ける。
 * 判断役 → サーヴァントは `judge.toml` の `to` が正本なので、ここには出さない。
 */
const judgeTargets = computed(() => judgesInOrder(state.judges));

const draft = ref<AgentSpec | null>(null);

/**
 * スナップショットから下書きを起こす。
 *
 * 全欄の複写は `snapshotToSpec` の 1 実装（Spec 29 D4）。この画面に UI の無い
 * 欄（`batchStart` / `roleId`）も**写さないと保存で既定へ戻る**が、その規律は
 * 複写の実装が 1 箇所になったことで、ここではなくあちらが持つ。
 */
function seed(): void {
  const source = agent.value;
  draft.value = source ? snapshotToSpec(source) : null;
}

/**
 * グループ select の表示値（Spec 51）。**村に無い id は「無所属」を選んだ状態で出す** —
 * 引けない id をそのまま `v-model` に流すと、どの選択肢にも一致せず空欄に見える。
 * 保存すると `null` が書かれる（凍結 3 の正規化）。
 */
const groupSelectValue = computed(() => {
  const id = draft.value?.groupId ?? null;
  return id !== null && state.groups.some((g) => g.id === id) ? id : "";
});

/**
 * 作業フォルダの入力バッファ。空文字と `null`（未設定）を同一視するため、
 * 保存時に trim して空なら `null` へ落とす。
 */
const workDirInput = computed({
  get: () => draft.value?.workDir ?? "",
  set: (value: string) => {
    if (draft.value) draft.value.workDir = value.trim() || null;
  },
});

/**
 * ネイティブのフォルダ選択ダイアログで作業フォルダを選ぶ。
 *
 * **手打ちを残したまま、ボタンを足す形にする。** 打てなくすると、
 * 設定を配ったり別の端末で開いたりしたときにパスを直す手段が消える。
 *
 * 選ばれたパスは**そのまま入力欄へ入れる**（存在の検査はしない）— 実在の強制は
 * Rust 側の `canonicalize` + 前方一致が持っており、ここで先回りすると
 * 同じ規律が 2 箇所に生える。取り消し（`null`）のときは何もしない。
 */
async function pickWorkDir(): Promise<void> {
  const picked = await openDialog({
    directory: true,
    multiple: false,
    defaultPath: draft.value?.workDir ?? undefined,
  });
  if (typeof picked === "string") workDirInput.value = picked;
}

/**
 * 同梱ツールの一覧（表示順）。Rust 側の BUNDLED_TOOL_NAMES /
 * WORK_DIR_TOOL_NAMES と対応させる（手動同期の契約）。
 */
const BUNDLED_TOOLS = [
  { name: "remember", labelKey: "agentSettings.tools.remember", needsWorkDir: false },
  { name: "grep", labelKey: "agentSettings.tools.grep", needsWorkDir: true },
  { name: "fd", labelKey: "agentSettings.tools.fd", needsWorkDir: true },
  { name: "diff", labelKey: "agentSettings.tools.diff", needsWorkDir: true },
  { name: "sd", labelKey: "agentSettings.tools.sd", needsWorkDir: true },
  { name: "yq", labelKey: "agentSettings.tools.yq", needsWorkDir: true },
  {
    name: "file",
    labelKey: "agentSettings.tools.file",
    needsWorkDir: true,
  },
  // `rag` はこの一覧に**入れない**（Spec 18 D13）。提示は「参照 RAG」の宣言
  // だけが決める — 宣言 = オプトインで、チェックは同じ意図の 2 つ目の
  // スイッチだった（明示配列の個体に宣言しても出ない、を実機で踏んだ）。
  // Spec 15。**既定集合の外**なので、`enabledTools: null` でもチェックが付かない。
  // 作業フォルダは提示条件の一部だが `needsWorkDir` では表せない
  // （登録に `cwd` があれば作業フォルダ無しでも実行できる）ため false。
  { name: "run", labelKey: "agentSettings.tools.run", needsWorkDir: false },
  // Spec 76。**既定集合の外**（費用がかかり外へ送る）。作業フォルダが無くても会話とモデルへは
  // 届くので false（保存だけが無くなる）。提示はシステム設定の画像生成が効いているときだけ。
  { name: "image", labelKey: "agentSettings.tools.image", needsWorkDir: false },
  // Spec 78。**既定集合の外**（モデルが選んだ URL へ送る — 入れると `enabledTools: null` の個体が
  // 更新しただけで送れるようになる）。作業フォルダを使わないので false。設定を持たないので、チェックすれば提示される。
  { name: "fetch", labelKey: "agentSettings.tools.fetch", needsWorkDir: false },
] as const;

/**
 * `enabledTools: null`（既定に従う）で提示される集合。
 *
 * **Rust 側の `DEFAULT_ENABLED_TOOLS` と対応させる**（手動同期の契約。
 * `BUNDLED_TOOL_NAMES` と対応する `BUNDLED_TOOLS` と同じ扱い）。
 * `run` だけがここに居ないので、**更新しただけで実行能力が増えない**。
 */
const DEFAULT_ENABLED_TOOLS: readonly string[] = [
  "remember",
  "grep",
  "fd",
  "diff",
  "sd",
  "yq",
  "file",
];

/**
 * ツールのチェック状態。`enabledTools: null` は「既定に従う」= 全 ON 表示。
 * これは null の**効果の表示**であって、明示配列 7 本を保存するのではない。
 * 利用者がどれかを触った瞬間に明示配列へ切り替わる（Spec 02）。
 */
function isToolChecked(name: string): boolean {
  const list = draft.value?.enabledTools;
  // **`null` は「全部 ON」ではない。** 既定集合に居るものだけが ON
  // （Spec 15 で `run` を既定の外へ出した）。
  return list === null || list === undefined
    ? DEFAULT_ENABLED_TOOLS.includes(name)
    : list.includes(name);
}

/** ツールの ON/OFF。null（既定）から触ると明示配列へ切り替わる。 */
function toggleTool(name: string, checked: boolean): void {
  if (!draft.value) return;
  const current = draft.value.enabledTools ?? [...DEFAULT_ENABLED_TOOLS];
  draft.value.enabledTools = checked
    ? [...current.filter((tool) => tool !== name), name]
    : current.filter((tool) => tool !== name);
}

/** 作業フォルダが無いため提示されない（チェック不能にして理由を見せる）。 */
function isToolGated(tool: (typeof BUNDLED_TOOLS)[number]): boolean {
  return tool.needsWorkDir && !draft.value?.workDir;
}

/**
 * ツール実行上限の入力バッファ。空欄 = 既定値（null）。
 * 0 以下や数値でない入力も null（既定値）へ落とす — 不正値で保存を
 * 止めるより、既定へ戻る方が復帰しやすい。
 */
const maxToolIterationsInput = computed({
  get: () => draft.value?.maxToolIterations?.toString() ?? "",
  set: (value: string) => {
    if (!draft.value) return;
    const parsed = Number.parseInt(value, 10);
    draft.value.maxToolIterations =
      Number.isFinite(parsed) && parsed >= 1 ? Math.min(parsed, 99) : null;
  },
});

watch(() => props.agentId, seed, { immediate: true });

/**
 * 「手分けを許す」まわりの説明文をいつ出すか（Spec 81 D5）。条件は `planHints` の 1 実装 —
 * 手分けを外しても確認の値は保つので、確認の説明を `planReview` だけで出すと
 * 「使えません」と「撒く前に提案として止まります」が同時に出る。接続先は判断役を除いて数える
 * （`plan` が出る条件と同じ数え方）。
 */
const planHint = computed(() => {
  const current = draft.value;
  if (!current) return { off: false, review: false, needsTwo: false };
  return planHints({
    allowPlan: current.allowPlan,
    planReview: current.planReview,
    servantPeers: servantPeerCount(
      current.connectedAgents,
      state.agents.map((a) => a.id),
    ),
  });
});

/** 未保存の変更があるか。閉じるときの確認に使う。 */
const dirty = computed(() => {
  const source = agent.value;
  const current = draft.value;
  if (!source || !current) return false;
  return (
    current.name !== source.name ||
    current.modelTemplateId !== source.modelTemplateId ||
    current.ragSources.join() !== source.ragSources.join() ||
    current.connectedAgents.join() !== source.connectedAgents.join() ||
    current.workDir !== source.workDir ||
    current.maxToolIterations !== source.maxToolIterations ||
    JSON.stringify(current.enabledTools) !== JSON.stringify(source.enabledTools) ||
    // スキルだけを変えたときも保存できること（Spec 83）。
    current.skills.join() !== source.skills.join() ||
    current.hearsRoomLog !== source.hearsRoomLog ||
    current.allowHandoff !== source.allowHandoff ||
    current.allowPlan !== source.allowPlan ||
    current.planReview !== source.planReview ||
    current.usesBlackboard !== source.usesBlackboard ||
    current.allowGoalSuggestions !== source.allowGoalSuggestions ||
    // 役職だけを変えたときも保存できること。**入れ忘れると、選び直しても
    // 保存ボタンが有効にならず「変えられない」と読まれる。**
    current.roleId !== source.roleId ||
    // 所属だけを変えたときも保存できること（Spec 51。役職と同じ穴）。
    current.groupId !== source.groupId
  );
});

/** 右の設定ファイルのエディタ。未保存のファイルを読むためだけに持つ。 */
const editor = ref<InstanceType<typeof MarkdownEditor> | null>(null);

/**
 * 左の設定と右のファイルの未保存をまとめたもの。**閉じるときの確認とフッターの表示が
 * 同じものを読む。** 左の「保存」は右のファイルを保存しないので、どちらが未保存かを名指しする。
 * 左だけを見ていた頃は、右だけを書き換えて閉じると確認なしで編集が消えた（2026-10-19）。
 */
const unsaved = computed(() => unsavedSummary(dirty.value, editor.value?.unsavedKind ?? null));

async function save(): Promise<void> {
  if (!draft.value) return;
  await orchestrator.updateAgent(draft.value);
  // 保存結果を画面へ残す。閉じてしまうと「反映されたのか」が確かめられない。
  seed();
}

async function requestClose(): Promise<void> {
  const summary = unsaved.value;
  if (
    summary !== null &&
    !(await askConfirm({
      title: t("agentSettings.discardTitle"),
      message: t(summary.messageKey, summary.params),
      confirmLabel: t("agentSettings.discardConfirm"),
      cancelLabel: t("agentSettings.discardCancel"),
      danger: true,
    }))
  ) {
    return;
  }
  emit("close");
}

function toggleConnection(targetId: AgentId, connected: boolean): void {
  if (!draft.value) return;
  draft.value.connectedAgents = connected
    ? [...draft.value.connectedAgents, targetId]
    : draft.value.connectedAgents.filter((id) => id !== targetId);
}

/**
 * 参照 RAG のフォルダを追加する（Spec 18）。作業フォルダの「参照…」と同じ
 * `dialog` プラグインで、選ばれたパスは**そのまま宣言へ入れる**（実在の検査は
 * しない — Rust 側が呼び出しごとに掛け、無効なら印を付ける。ここで先回りすると
 * 同じ規律が 2 箇所に生える）。同じフォルダの二重宣言だけは畳む。
 */
async function addRagSource(): Promise<void> {
  if (!draft.value) return;
  const picked = await openDialog({ directory: true, multiple: false });
  if (typeof picked !== "string") return;
  if (!draft.value.ragSources.includes(picked)) {
    draft.value.ragSources = [...draft.value.ragSources, picked];
  }
}

/** 宣言からフォルダを外す。**消せるのは人だけ**（rag_tool_contract）。 */
function removeRagSource(source: string): void {
  if (!draft.value) return;
  draft.value.ragSources = draft.value.ragSources.filter((s) => s !== source);
}

async function remove(): Promise<void> {
  const target = agent.value;
  if (!target) return;
  const ok = await askConfirm({
    title: t("agentSettings.deleteTitle", { name: target.name }),
    message: t("agentSettings.deleteMessage"),
    confirmLabel: t("agentSettings.deleteAction"),
    danger: true,
  });
  if (!ok) return;
  await orchestrator.deleteAgent(target.id);
  emit("close");
}

/**
 * 設定ファイルの置き場をエクスプローラで開く。
 *
 * 失敗は通知へ落とす。ここで reject を素通しにすると Vue の ErrorBoundary
 * まで昇り、無関係な「エージェント一覧」の区画が丸ごと落ちたうえに
 * 失敗の主語まで取り違えられる（実際に起きた。failures.md #28）。
 *
 * 区切りは tauri の `join` に任せる — 旧実装は `\agents\` を直書きしており、
 * macOS / Linux では存在しないパスを開きに行った（2026-10-30 の監査 10）。
 */
async function openFolder(): Promise<void> {
  if (!state.workspace) return;
  try {
    await openPath(await join(state.workspace, "agents", props.agentId));
  } catch (error) {
    orchestrator.notify(
      "error",
      t("agentSettings.openFolderFailed"),
      error instanceof Error ? error.message : String(error),
    );
  }
}

// ---- アイコン ----------------------------------------------------------------

const iconInput = ref<HTMLInputElement | null>(null);
const iconBusy = ref(false);
const iconError = ref("");

const iconUrl = computed(() => state.icons[props.agentId] ?? null);

/**
 * 選択された画像を WebP へ変換して保存する。
 *
 * 変換はここ（UI 層）の責務。コアは WebP 以外を受け付けない契約なので、
 * 生の png / jpg をそのまま送る経路は最初から存在しない。
 */
async function onIconPicked(event: Event): Promise<void> {
  const input = event.target as HTMLInputElement;
  const file = input.files?.[0];
  // 同じファイルを選び直しても change が発火するよう、先に値を消す。
  input.value = "";
  if (!file) return;

  iconBusy.value = true;
  iconError.value = "";
  try {
    const bytes = await fileToWebpIcon(file);
    await orchestrator.setAgentIcon(props.agentId, bytes);
  } catch (error) {
    // 変換の失敗（壊れた画像など）は IPC まで到達しないので、ここで表示する。
    iconError.value =
      error instanceof Error ? error.message : t("agentSettings.iconConvertFailed");
  } finally {
    iconBusy.value = false;
  }
}

async function removeIcon(): Promise<void> {
  const ok = await askConfirm({
    title: t("agentSettings.iconRemoveTitle"),
    message: t("agentSettings.iconRemoveMessage"),
    confirmLabel: t("agentSettings.deleteAction"),
    danger: true,
  });
  if (!ok) return;
  await orchestrator.clearAgentIcon(props.agentId);
}

// ---- エージェント別 MCP（Spec 02） -----------------------------------------

/**
 * 個別 MCP の接続状態。接続はエージェントの稼働に紐付くため、
 * 停止中は「未接続」としか分からない（状態は永続化されない設計）。
 */
const mcpStatus = ref<AgentMcpStatus | null>(null);

async function refreshMcpStatus(): Promise<void> {
  try {
    mcpStatus.value = await ipc.agentMcpStatus(props.agentId);
  } catch {
    // 状態表示は診断用の付加情報。取得失敗でダイアログ全体を壊さない。
    mcpStatus.value = null;
  }
}

watch(() => props.agentId, refreshMcpStatus, { immediate: true });

// ---- 画像生成（Spec 76 D2） -------------------------------------------------

/**
 * 画像生成がいま効いているか（提示の 2 段の門の 2 段目。判定は Rust の `status` の 1 実装）。
 * **読むだけで外へは出ない。** `null` = 読めていない — 分からないことを「効いていない」と書かない。
 */
const imageGenActive = ref<boolean | null>(null);

async function loadImageGenActive(): Promise<void> {
  try {
    imageGenActive.value = (await ipc.getImageGenSettings()).active;
  } catch {
    imageGenActive.value = null;
  }
}

void loadImageGenActive();

/** 最大化しているか（見出しの `DialogSizeButton`）。開くたびに通常の大きさから始まる。 */
const maximized = ref(false);
</script>

<template>
  <div
    class="fixed inset-0 z-40 flex items-center justify-center bg-scrim"
    @click.self="requestClose"
  >
    <div
      class="flex overflow-hidden border border-line bg-surface-1 shadow-2xl"
      :class="dialogSizeClass('h-[640px] w-[880px]', maximized)"
    >
      <!-- 左: 設定フォーム -->
      <div class="flex w-[340px] shrink-0 flex-col border-r border-line">
        <header
          class="flex shrink-0 items-center gap-2 border-b border-line px-3 py-2.5 text-xs"
        >
          <h2 class="min-w-0 flex-1 truncate font-semibold">
            {{ agent?.name ?? $t("agentSettings.fallbackName") }}
          </h2>
          <button
            class="flex size-6 items-center justify-center rounded border border-line hover:border-accent hover:text-accent"
            :title="$t('agentSettings.openFolderTitle')"
            @click="openFolder"
          >
            <svg
              class="size-3.5"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <path d="M3 7a2 2 0 0 1 2-2h4l2 3h8a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z" />
            </svg>
          </button>
        </header>

        <div v-if="agent && draft" class="min-h-0 flex-1 overflow-y-auto p-3">
          <!-- アイコン。丸抜きのプレビューが会話・マップ・一覧と同じ見た目になる。 -->
          <div class="mb-3 flex items-center gap-3">
            <img
              v-if="iconUrl"
              :src="iconUrl"
              class="size-14 shrink-0 rounded-full object-cover ring-1 ring-line"
              :alt="$t('agentSettings.iconAlt')"
            />
            <div
              v-else
              class="flex size-14 shrink-0 items-center justify-center rounded-full text-lg font-semibold text-surface-0"
              :style="{ backgroundColor: avatarHue(agent.name) }"
            >
              {{ avatarInitial(agent.name) }}
            </div>

            <div class="min-w-0 text-[11px]">
              <div class="flex gap-2">
                <button
                  class="rounded border border-line px-2 py-1 hover:border-accent hover:text-accent disabled:opacity-40"
                  :disabled="iconBusy"
                  @click="iconInput?.click()"
                >
                  {{
                    iconBusy
                      ? $t("agentSettings.iconConverting")
                      : iconUrl
                        ? $t("agentSettings.iconChange")
                        : $t("agentSettings.iconChoose")
                  }}
                </button>
                <button
                  v-if="iconUrl"
                  class="rounded border border-fail/60 px-2 py-1 text-fail hover:bg-fail/10"
                  @click="removeIcon"
                >
                  {{ $t("agentSettings.delete") }}
                </button>
              </div>
              <p class="mt-1 text-ink-dim">{{ $t("agentSettings.iconHint") }}</p>
              <p v-if="iconError" class="mt-0.5 text-fail">{{ iconError }}</p>
            </div>

            <input
              ref="iconInput"
              type="file"
              accept="image/png,image/jpeg"
              class="hidden"
              @change="onIconPicked"
            />
          </div>

          <dl class="grid grid-cols-[80px_minmax(0,1fr)] gap-x-2 gap-y-1 text-[11px]">
            <dt class="text-ink-dim">ID</dt>
            <dd class="selectable truncate font-mono">{{ agent.id }}</dd>
            <dt class="text-ink-dim">{{ $t("agentSettings.status") }}</dt>
            <dd>{{ $t(STATUS_LABEL_KEYS[agent.status]) }}</dd>
            <dt class="text-ink-dim">{{ $t("agentSettings.tokens") }}</dt>
            <dd class="tabular-nums">
              {{ compactNumber(agent.totalTokens) }}
            </dd>
          </dl>

          <hr class="my-3 border-line" />

          <label class="mb-1 block text-[11px] text-ink-dim">{{ $t("agentSettings.name") }}</label>
          <input
            v-model="draft.name"
            class="mb-3 w-full rounded border border-line bg-surface-0 px-2 py-1 outline-none focus:border-accent"
          />

          <label class="mb-1 block text-[11px] text-ink-dim">{{ $t("agentSettings.model") }}</label>
          <select
            v-model="draft.modelTemplateId"
            class="mb-3 w-full rounded border border-line bg-surface-0 px-2 py-1 outline-none focus:border-accent"
          >
            <option v-for="tpl in state.templates" :key="tpl.id" :value="tpl.id">
              {{ $t("agentSettings.modelOption", { name: tpl.name, model: tpl.model }) }}
            </option>
          </select>

          <!--
            役職（Spec 14）。**ここで変わるのはラベルだけ** — 設定の流し込みは
            新規作成のときにしか起きない（role_contract 凍結 4。上書きは
            取り消せないので、既存の Soul.md を雛形で潰さない）。
            その旨を注記に書く — 書かないと「役職を変えたのに中身が変わらない」
            と読まれる。

            **出す条件は「村に役職がある」か「この個体が役職を持っている」。**
            前半は「選べない選択肢を並べない」ため。後半を入れないと、役職を
            全部削除した村で**個体に残った孤児の `role_id` を外す入口が消える**
            （動作には影響しないが、「選べるのに変えられない」と同じ形の穴。
            failures.md #53）。
          -->
          <template v-if="state.roles.length || draft.roleId">
            <label class="mb-1 block text-[11px] text-ink-dim">
              {{ $t("agentSettings.role") }}
            </label>
            <select
              v-model="draft.roleId"
              class="mb-1 w-full rounded border border-line bg-surface-0 px-2 py-1 outline-none focus:border-accent"
            >
              <option :value="null">{{ $t("agentSettings.noRole") }}</option>
              <option v-for="role in state.roles" :key="role.id" :value="role.id">
                {{ role.name }}
              </option>
            </select>
            <p class="mb-3 text-[10px] text-ink-dim">{{ $t("agentSettings.roleHelp") }}</p>
          </template>

          <!--
            グループ（Spec 51）。所属は参照で、変わるのは一覧の区分けと地図の表示だけ。
            出す条件は役職と同じ —「村にグループがある」か「この個体が所属を持っている」。
            後半が無いと、グループを全部削除した村で**引けない id を外す入口が消える**。
            引けない id は「無所属」として表示し、保存で null を書く（凍結 3 の正規化）。
          -->
          <template v-if="state.groups.length || draft.groupId">
            <label class="mb-1 block text-[11px] text-ink-dim">
              {{ $t("agentSettings.group") }}
            </label>
            <select
              :value="groupSelectValue"
              class="mb-1 w-full rounded border border-line bg-surface-0 px-2 py-1 outline-none focus:border-accent"
              @change="draft.groupId = ($event.target as HTMLSelectElement).value || null"
            >
              <option value="">{{ $t("agentSettings.noGroup") }}</option>
              <option v-for="group in state.groups" :key="group.id" :value="group.id">
                {{ group.name }}
              </option>
            </select>
            <p class="mb-3 text-[10px] text-ink-dim">{{ $t("agentSettings.groupHelp") }}</p>
          </template>

          <label class="mb-1 block text-[11px] text-ink-dim">
            {{ $t("agentSettings.workDir") }}
          </label>
          <div class="mb-1 flex gap-1">
            <input
              v-model="workDirInput"
              spellcheck="false"
              :placeholder="$t('agentSettings.workDirPlaceholder')"
              class="min-w-0 flex-1 rounded border border-line bg-surface-0 px-2 py-1 font-mono text-[11px] outline-none focus:border-accent"
            />
            <!--
              手打ちは残す（配った村を別の端末で開いたときに直す手段が要る）。
              ボタンはネイティブのダイアログを開いて、選ばれたパスを欄へ入れるだけ。
            -->
            <button
              type="button"
              class="shrink-0 rounded border border-line px-2 py-1 text-[11px] hover:border-accent"
              :title="$t('agentSettings.workDirBrowse')"
              @click="pickWorkDir"
            >
              {{ $t("agentSettings.workDirBrowse") }}
            </button>
          </div>
          <!--
            範囲がそのまま「インジェクション時に漏洩しうる範囲」になるので、
            欄の説明として明示する。強制は Rust 側（canonicalize + 前方一致）。
          -->
          <p class="mb-3 text-[10px] text-ink-dim">
            {{ $t("agentSettings.workDirHint") }}
          </p>

          <label class="mb-1 block text-[11px] text-ink-dim">
            {{ $t("agentSettings.maxTools") }}
          </label>
          <input
            v-model="maxToolIterationsInput"
            type="number"
            min="1"
            max="99"
            :placeholder="$t('agentSettings.maxToolsPlaceholder')"
            class="mb-1 w-full rounded border border-line bg-surface-0 px-2 py-1 outline-none focus:border-accent"
          />
          <p class="mb-3 text-[10px] text-ink-dim">
            {{ $t("agentSettings.maxToolsHint") }}
          </p>

          <div class="mb-1 flex items-center gap-2">
            <label class="block text-[11px] text-ink-dim">{{ $t("agentSettings.bundledTools") }}</label>
            <span class="text-[10px] text-ink-dim opacity-70">
              {{
                draft.enabledTools === null
                  ? $t("agentSettings.toolsDefault")
                  : $t("agentSettings.toolsCustom")
              }}
            </span>
            <button
              v-if="draft.enabledTools !== null"
              class="ml-auto rounded border border-line px-1.5 py-0.5 text-[10px] text-ink-dim hover:border-accent hover:text-accent"
              @click="draft.enabledTools = null"
            >
              {{ $t("agentSettings.toolsReset") }}
            </button>
          </div>
          <!--
            提示しないツールのスキーマは毎ターンの固定費。雑談役からファイル系を
            外すと基礎トークンが下がる（トークン節約はこの製品の差別化軸）。
          -->
          <!--
            ツール固有の注記は**その行の直下**に出す（Spec 76 P2 の実機の指摘）。一覧の下にまとめると、
            末尾の行の説明に見える — `image` を末尾に足した時点で `run` の注記が `image` の下に来た。
          -->
          <div class="mb-1 space-y-1">
            <template v-for="tool in BUNDLED_TOOLS" :key="tool.name">
              <label
                class="flex items-center gap-2 text-[12px]"
                :class="isToolGated(tool) ? 'opacity-50' : ''"
              >
                <input
                  type="checkbox"
                  :checked="isToolChecked(tool.name)"
                  :disabled="isToolGated(tool)"
                  @change="toggleTool(tool.name, ($event.target as HTMLInputElement).checked)"
                />
                <span>{{ $t(tool.labelKey) }}</span>
              </label>
              <p
                v-if="tool.name === 'remember' && !isToolChecked('remember')"
                class="pl-5 text-[10px] text-warn"
                data-tool-note="remember"
              >
                {{ $t("agentSettings.rememberOffWarn") }}
              </p>
              <p
                v-if="tool.name === 'run' && isToolChecked('run')"
                class="pl-5 text-[10px] text-warn"
                data-tool-note="run"
              >
                {{ $t("agentSettings.runOnWarn") }}
              </p>
              <!-- チェックだけでは提示されない（2 段の門。`noWorkDirWarn` と同じ形で理由を見せる）。 -->
              <p
                v-if="tool.name === 'image' && isToolChecked('image') && imageGenActive === false"
                class="pl-5 text-[10px] text-warn"
                data-tool-note="image"
              >
                {{ $t("agentSettings.imageInactiveWarn") }}
              </p>
              <!-- チェックした時点で外へ送れるようになる（Spec 78 D8）。何がどこへ残るかをその行で言う。 -->
              <p
                v-if="tool.name === 'fetch' && isToolChecked('fetch')"
                class="pl-5 text-[10px] text-warn"
                data-tool-note="fetch"
              >
                {{ $t("agentSettings.fetchOnWarn") }}
              </p>
            </template>
          </div>
          <!-- 作業フォルダの注記は複数の行にかかるので、一覧の下に残す。 -->
          <p v-if="!draft.workDir" class="mb-1 text-[10px] text-warn">
            {{ $t("agentSettings.noWorkDirWarn") }}
          </p>
          <label class="flex items-center gap-2 text-[12px]">
            <input type="checkbox" v-model="draft.allowHandoff" />
            <span>{{ $t("agentSettings.allowHandoff") }}</span>
          </label>
          <p v-if="!draft.allowHandoff" class="mt-0.5 text-[10px] text-ink-dim">
            {{ $t("agentSettings.allowHandoffHint") }}
          </p>
          <!--
            手分け（Spec 81）。上の転送と同じ読み方の「許す」。外すとこの個体に手分けの道具が出ない。
            既定 ON — 既存の村と同じ。
          -->
          <label class="mt-1 flex items-center gap-2 text-[12px]">
            <input type="checkbox" v-model="draft.allowPlan" />
            <span>{{ $t("agentSettings.allowPlan") }}</span>
          </label>
          <p v-if="planHint.off" class="mt-0.5 text-[10px] text-ink-dim" data-plan-hint-off>
            {{ $t("agentSettings.allowPlanHint") }}
          </p>
          <p v-if="planHint.needsTwo" class="mt-0.5 text-[10px] text-ink-dim" data-plan-hint-needs-two>
            {{ $t("agentSettings.allowPlanNeedsTwo") }}
          </p>
          <!--
            計画の確認（Spec 43）。手分けにぶら下がる補助の設定なので字下げする。手分けを外している間は
            効かないので押せない（値は保つ — 付け直すと確認つきへ戻る）。既定 OFF。
          -->
          <label
            class="mt-1 ml-5 flex items-center gap-2 text-[12px]"
            :class="{ 'opacity-50': !draft.allowPlan }"
            data-plan-review
          >
            <input type="checkbox" v-model="draft.planReview" :disabled="!draft.allowPlan" />
            <span>{{ $t("agentSettings.planReview") }}</span>
          </label>
          <p v-if="planHint.review" class="mt-0.5 ml-5 text-[10px] text-ink-dim" data-plan-hint-review>
            {{ $t("agentSettings.planReviewHint") }}
          </p>
          <!--
            黒板の道具（Spec 55）。上のツール一覧（enabledTools）とは別の欄 — 既存の村は全個体が
            明示配列なので、一覧に入れると誰にも生えない（Spec 18 D13 の穴）。既定 ON。
          -->
          <label class="mt-1 flex items-center gap-2 text-[12px]">
            <input type="checkbox" v-model="draft.usesBlackboard" />
            <span>{{ $t("agentSettings.usesBlackboard") }}</span>
          </label>
          <p v-if="!draft.usesBlackboard" class="mt-0.5 text-[10px] text-ink-dim">
            {{ $t("agentSettings.usesBlackboardHint") }}
          </p>
          <!-- 目標の提案（Spec 93）。既定 OFF — 道具の定義が毎ターンの入力に乗る。黒板と同じくツール一覧の外。 -->
          <label class="mt-1 flex items-center gap-2 text-[12px]">
            <input type="checkbox" v-model="draft.allowGoalSuggestions" />
            <span>{{ $t("agentSettings.allowGoalSuggestions") }}</span>
          </label>
          <p class="mt-0.5 ml-5 text-[10px] text-ink-dim">
            {{ $t("agentSettings.allowGoalSuggestionsHint") }}
          </p>
          <div class="mb-3" />

          <!--
            スキル（Spec 83）。村の skills/ のうち、この個体が使うもの。選ぶと目録（名前と説明）が
            プロンプトの安定部に入り、skill ツールで本文を読める。入力欄の /名前 で呼べるのもここで選んだものだけ。
          -->
          <label class="mb-1 block text-[11px] text-ink-dim">{{ $t("agentSettings.skills") }}</label>
          <SkillChecklist v-model="draft.skills" />
          <div class="mb-3" />

          <label class="mb-1 block text-[11px] text-ink-dim">{{ $t("agentSettings.context") }}</label>
          <label class="flex items-center gap-2 text-[12px]">
            <input type="checkbox" v-model="draft.hearsRoomLog" />
            <span>{{ $t("agentSettings.hearsRoomLog") }}</span>
          </label>
          <p v-if="!draft.hearsRoomLog" class="mt-0.5 text-[10px] text-ink-dim">
            {{ $t("agentSettings.hearsRoomLogHint") }}
          </p>
          <div class="mb-3" />

          <div class="mb-1 flex items-center gap-2">
            <label class="block text-[11px] text-ink-dim">{{ $t("agentSettings.mcp") }}</label>
            <button
              class="ml-auto rounded border border-line px-1.5 py-0.5 text-[10px] text-ink-dim hover:border-accent hover:text-accent"
              :title="$t('agentSettings.mcpRefreshTitle')"
              @click="refreshMcpStatus"
            >
              {{ $t("agentSettings.refresh") }}
            </button>
          </div>
          <!--
            接続はエージェントの稼働に紐付く（状態は永続化しない設計）。
            編集は右の設定ファイルタブの mcp.json で。
          -->
          <div class="mb-3 space-y-1 text-[11px]">
            <p v-if="!mcpStatus || !mcpStatus.running" class="text-ink-dim">
              {{ $t("agentSettings.mcpIdle") }}
            </p>
            <template v-else>
              <p v-if="mcpStatus.loadError" class="text-fail">
                {{ $t("agentSettings.mcpLoadError", { error: mcpStatus.loadError }) }}
              </p>
              <p v-else-if="!mcpStatus.servers.length" class="text-ink-dim">
                {{ $t("agentSettings.mcpEmpty") }}
              </p>
              <div
                v-for="server in mcpStatus?.servers ?? []"
                :key="server.name"
                class="rounded border border-line px-2 py-1"
              >
                <p class="flex items-center gap-1.5">
                  <span
                    class="inline-block size-1.5 rounded-full"
                    :class="server.connected ? 'bg-run' : 'bg-fail'"
                  />
                  <span class="font-medium">{{ server.name }}</span>
                  <span v-if="server.connected" class="text-ink-dim">
                    {{ $t("agentSettings.mcpToolCount", { count: server.tools.length }) }}
                  </span>
                </p>
                <p v-if="server.error" class="mt-0.5 text-[10px] text-fail">
                  {{ server.error }}
                </p>
                <!-- OAuth のエントリだけ（Spec 67 D7）。終わったら状態を読み直す。 -->
                <McpOAuthControls :status="server" @changed="refreshMcpStatus" />
              </div>
            </template>
          </div>

          <label class="mb-1 block text-[11px] text-ink-dim">{{ $t("agentSettings.rag") }}</label>
          <div class="mb-3 space-y-1">
            <div
              v-for="source in draft.ragSources"
              :key="source"
              class="flex items-center gap-2 text-[12px]"
            >
              <span class="min-w-0 flex-1 truncate" :title="source">{{ source }}</span>
              <button
                type="button"
                class="shrink-0 rounded border border-line px-1.5 py-0.5 text-[11px] hover:bg-panel"
                @click="removeRagSource(source)"
              >
                {{ $t("agentSettings.ragRemove") }}
              </button>
            </div>
            <p v-if="!draft.ragSources.length" class="text-[11px] text-ink-dim">
              {{ $t("agentSettings.ragEmpty") }}
            </p>
            <button
              type="button"
              class="rounded border border-line px-2 py-0.5 text-[11px] hover:bg-panel"
              @click="addRagSource"
            >
              {{ $t("agentSettings.ragBrowse") }}
            </button>
            <p class="text-[10px] text-ink-dim">{{ $t("agentSettings.ragHint") }}</p>
          </div>

          <label class="mb-1 block text-[11px] text-ink-dim">{{ $t("agentSettings.connections") }}</label>
          <div class="space-y-1">
            <label
              v-for="other in others"
              :key="other.id"
              class="flex items-center gap-2 text-[12px]"
            >
              <input
                type="checkbox"
                :checked="draft.connectedAgents.includes(other.id)"
                @change="
                  toggleConnection(other.id, ($event.target as HTMLInputElement).checked)
                "
              />
              <span>{{ other.name }}</span>
            </label>
            <label
              v-for="judge in judgeTargets"
              :key="judge.id"
              class="flex items-center gap-2 text-[12px]"
              :data-connect-judge="judge.id"
            >
              <input
                type="checkbox"
                :checked="draft.connectedAgents.includes(judge.id)"
                @change="
                  toggleConnection(judge.id, ($event.target as HTMLInputElement).checked)
                "
              />
              <span>{{ judge.name }}</span>
              <span class="text-[10px] text-ink-dim">{{ $t("judges.connectionTag") }}</span>
            </label>
            <p v-if="!others.length && !judgeTargets.length" class="text-[11px] text-ink-dim">
              {{ $t("agentSettings.othersEmpty") }}
            </p>
          </div>
        </div>

        <div class="flex shrink-0 items-center gap-2 border-t border-line px-3 py-2.5">
          <button
            class="rounded border border-fail/60 px-2 py-1 text-[11px] text-fail hover:bg-fail/10"
            @click="remove"
          >
            {{ $t("agentSettings.delete") }}
          </button>
          <span v-if="unsaved" class="min-w-0 truncate text-[11px] text-warn">{{
            $t(unsaved.noteKey, unsaved.params)
          }}</span>
          <button
            class="ml-auto rounded bg-accent px-3 py-1 text-[11px] font-medium text-surface-0 disabled:opacity-40"
            :disabled="!dirty"
            @click="save"
          >
            {{ $t("agentSettings.save") }}
          </button>
        </div>
      </div>

      <!-- 右: 設定ファイルのエディタ（旧 2 枚が残っていれば、保存ボタンの上に移行の案内が浮かぶ。Spec 83 追補） -->
      <div class="relative flex min-w-0 flex-1 flex-col">
        <header
          class="flex shrink-0 items-center border-b border-line px-3 py-2.5 text-xs"
        >
          <h3 class="flex-1 font-semibold">{{ $t("agentSettings.configFiles") }}</h3>
          <DialogSizeButton v-model="maximized" />
          <button class="px-1 text-ink-dim hover:text-ink" @click="requestClose">
            ✕
          </button>
        </header>
        <MarkdownEditor ref="editor" :agent-id="agentId" :editable="true" />
        <SoulMigrationCard :agent-id="agentId" @open-folder="openFolder" />
      </div>
    </div>
  </div>
</template>
