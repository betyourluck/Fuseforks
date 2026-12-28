<script setup lang="ts">
/**
 * システム設定ダイアログ。タイトルバーの COG から開く（Spec 13）。
 *
 * 2 ペイン: 左メニューが「設定できるものの目録」そのもの（S2 の実体）で、
 * 右がその設定のページ。**未実装の設定はメニューに並べない** — 目録に載せて
 * 触れないのは、できないことをできると見せる嘘になる。
 *
 * **分類は主題で切る**（全般 / コスト管理 / ユーザーインターフェース）。初版は
 * 保存先（`world.json` か `localStorage` か）で切っていたが、それは実装の都合が
 * そのまま目録に出た形で読みにくかった（2026-08-03 の実機指摘）。保存先は
 * 分類ではなく各ページの注記で示す — 村に保存される設定は配布すると付いて回る、
 * という利用者に実害のある事実だけが伝わればよい。
 *
 * 保存の挙動もページごとに正直に書く: 村の設定（天井・言語）は「保存」を押した
 * ときだけ IPC で書き、端末側の設定（メッセージ表示/非表示）は即保存。
 * 触らず閉じたら `world.json` も `localStorage` も書き換わらない。
 */
import { computed, onMounted, ref } from "vue";
import { dialogSizeClass } from "../lib/dialogSize";
import DialogSizeButton from "./DialogSizeButton.vue";
import { useI18n } from "vue-i18n";

import * as ipc from "../lib/ipc";
import NextStepsSettings from "./NextStepsSettings.vue";
import ImageGenSettingsPage from "./ImageGenSettingsPage.vue";
import { avatarHue, avatarInitial } from "../lib/avatar";
import { formatError } from "../lib/errorText";
import { fileToWebpIcon } from "../lib/iconImage";
import { setLocale } from "../i18n";
import { askConfirm } from "../composables/useConfirm";
import { useOrchestrator } from "../composables/useOrchestrator";
import { useEditorSettings } from "../composables/useEditorSettings";
import { CHAT_ZOOM_STEPS, formatChatZoom } from "../lib/chatZoom";
import { JEV_THRESHOLDS, jevThresholdKey } from "../lib/jevThreshold";
import { useUiSettings, type Theme } from "../composables/useUiSettings";
import {
  CLOSING_DAY_MAX,
  closingMonthOf,
  labelParamsOf,
  type ClosingDay,
} from "../lib/statsPeriod";
import { machineRegistrationLeft, registeredElsewhere, runsUnattended } from "../lib/startupSettings";
import { SHORTCUT_SECTIONS, keyLabel, platformOf } from "../lib/shortcuts";
import type {
  AgentId,
  AutostartView,
  JevProbeView,
  JevSettingsView,
  DisplayLanguage,
  StartupSettings,
} from "../types";

const emit = defineEmits<{ (e: "close"): void; (e: "show-tour"): void }>();

const { t } = useI18n();
const orchestrator = useOrchestrator();
const { state } = orchestrator;

/**
 * 左メニューの選択。既定は**目録の先頭**（settings_contract）。
 *
 * 指す先は Spec 19 で「全般 → 言語」から「全般 → ユーザー」へ動いた。
 * **規則（先頭）は不変で、指す先だけが動く。**
 */
type Page =
  | "user"
  | "language"
  | "startup"
  | "tour"
  | "tokenBudget"
  | "mcpHost"
  | "jev"
  | "imageGen"
  | "pricing"
  | "theme"
  | "chatZoom"
  | "messages"
  | "nextSteps"
  | "editor"
  | "shortcuts";

/**
 * 開いたときのページ。省けば目録の先頭。「?」（`App.vue`）だけが `"shortcuts"` を渡す —
 * 一覧を独立のダイアログにせず設定のページに置いたのは、割り当ての変更（後日）が
 * 同じページに載るから。
 */
const props = defineProps<{ initialPage?: Page }>();
const page = ref<Page>(props.initialPage ?? "user");

/** ショートカット一覧の鍵の表記（mac は ⌘ ⌥ ⇧）。表示だけで、鍵を受ける側は両方見ている。 */
const keyPlatform = platformOf(navigator.userAgent);

/**
 * 村（`world.json`）に保存されるページ。読み込みに IPC が要る側でもあるので、
 * 「読み込み中…」の覆いと村の注記はこの 1 つの定義から引く。
 */
const VILLAGE_PAGES: Page[] = ["user", "language", "tokenBudget", "mcpHost"];

/**
 * 単価表の取得元（Spec 41）。**ここは読み書きだけで、1 度も取りに行かない。**
 *
 * 取得は「モデル登録」ダイアログの「取得」ボタンだけが呼ぶ
 * （`data_contract` の `pricing_fetch_freeze` — 画面を開いたときの到達確認も禁止）。
 */
const pricingUrlInput = ref("");
const pricingSaved = ref("");
const pricingBlocked = ref<string | null>(null);
const pricingSaving = ref(false);
const pricingNotice = ref("");
const pricingDirty = computed(() => pricingUrlInput.value.trim() !== pricingSaved.value);

async function loadPricingSource() {
  try {
    const view = await ipc.pricingSourceStatus();
    pricingSaved.value = view.url;
    pricingUrlInput.value = view.url;
    pricingBlocked.value = view.blocked;
  } catch (err) {
    pricingBlocked.value = String((err as { message?: string })?.message ?? err);
  }
}

async function savePricingUrl() {
  if (pricingSaving.value) return;
  pricingSaving.value = true;
  pricingNotice.value = "";
  try {
    const view = await ipc.savePricingSource(pricingUrlInput.value.trim());
    pricingSaved.value = view.url;
    pricingBlocked.value = view.blocked;
    pricingNotice.value = t("settings.pricing.saved");
  } catch (err) {
    pricingNotice.value = String((err as { message?: string })?.message ?? err);
  } finally {
    pricingSaving.value = false;
  }
}
/**
 * 起動と終了（Spec 69）。**端末側の設定**で、村には入らない。
 *
 * - 閉じるとトレイに隠れる / 起動したら一括起動 → `{app_data_dir}/startup.json`（`orchestrator` 経由 —
 *   閉じる経路が `state.startup` を読む）
 * - サインインしたら起動 → **OS の登録そのもの**。ページを開くたびに読み直す（タスクマネージャーで
 *   切った状態が開き直しで出る。`pricing` / `jev` と同じ `selectPage` の形）
 * - 終了する前に確認 → localStorage（`confirmClose`。鍵は変えず、置き場だけここへ移した）
 *
 * **押した時点で反映する**（保存ボタンを持たない）。失敗したら、`startup.json` は押す前の値へ戻し、
 * 自動起動は OS を読み直した値で出す（OS 側が途中まで書いた可能性があるので、押す前の値を信じない。D7）。
 */
const startupView = ref<StartupSettings | null>(null);
const autostart = ref<AutostartView | null>(null);
const startupBusy = ref(false);
const startupError = ref("");

async function loadStartup() {
  startupError.value = "";
  try {
    startupView.value = await ipc.getStartupSettings();
  } catch (err) {
    startupError.value = formatError(ipc.toErrorPayload(err));
  }
  try {
    autostart.value = await ipc.getAutostart();
  } catch (err) {
    startupError.value = formatError(ipc.toErrorPayload(err));
  }
}

/** 2 つの設定のどちらかを変える。**チェックの見た目は保存の結果で必ず上書きする**（失敗で戻すため）。 */
async function applyStartup(patch: Partial<StartupSettings>, target: HTMLInputElement) {
  const before = startupView.value;
  if (!before || startupBusy.value) return;
  startupBusy.value = true;
  startupError.value = "";
  try {
    startupView.value = await orchestrator.setStartupSettings({ ...before, ...patch });
  } catch (err) {
    startupView.value = before;
    startupError.value = formatError(ipc.toErrorPayload(err));
  } finally {
    startupBusy.value = false;
    const key = Object.keys(patch)[0] as keyof StartupSettings;
    target.checked = startupView.value?.[key] ?? false;
  }
}

async function applyAutostart(enabled: boolean, target: HTMLInputElement) {
  if (startupBusy.value) return;
  startupBusy.value = true;
  startupError.value = "";
  try {
    autostart.value = await ipc.setAutostart(enabled);
  } catch (err) {
    startupError.value = formatError(ipc.toErrorPayload(err));
    try {
      autostart.value = await ipc.getAutostart();
    } catch {
      // 読み直しにも失敗したら、最後に読めた値を出したままにする（理由は上に出ている）。
    }
  } finally {
    startupBusy.value = false;
    target.checked = autostart.value?.enabled ?? false;
  }
}

/**
 * ツール結果の即時圧縮（Spec 59）。**設定は `{app_data_dir}/jev.json`**、
 * トークンは資格情報ストア。**判定（`canEnable` / `active`）は Rust が返す**ものを
 * そのまま出す — 画面で組み直すと「ON に見えるのに掛かっていない」が作れる。
 *
 * **「接続を確かめる」だけが外へ出る。** ページを開いただけでは 1 バイトも出ない
 * （`pricing` の凍結と同じ形）。
 */
const jev = ref<JevSettingsView | null>(null);
const jevAccountInput = ref("");
const jevTokenInput = ref("");
const jevBusy = ref(false);
const jevNotice = ref("");
const jevProbe = ref<JevProbeView | null>(null);

const jevAccountDirty = computed(
  () => jevAccountInput.value.trim() !== (jev.value?.accountId ?? ""),
);

async function loadJev() {
  try {
    const view = await ipc.getJevSettings();
    jev.value = view;
    jevAccountInput.value = view.accountId;
  } catch (err) {
    jevNotice.value = formatError(ipc.toErrorPayload(err));
  }
}

/** 設定を 1 本の IPC で書く。**3 つの入口（ID・チェック・閾値）が同じ関数を通る。** */
async function saveJev(next: Partial<{ enabled: boolean; threshold: number }> = {}) {
  if (jevBusy.value) return;
  jevBusy.value = true;
  jevNotice.value = "";
  try {
    const view = await ipc.setJevSettings(
      next.enabled ?? jev.value?.enabled ?? false,
      jevAccountInput.value.trim(),
      next.threshold ?? jev.value?.threshold ?? 0.2,
    );
    jev.value = view;
    jevAccountInput.value = view.accountId;
    jevNotice.value = t("settings.jev.saved");
  } catch (err) {
    jevNotice.value = formatError(ipc.toErrorPayload(err));
  } finally {
    jevBusy.value = false;
  }
}

async function saveJevToken() {
  const secret = jevTokenInput.value.trim();
  if (!secret || jevBusy.value) return;
  jevBusy.value = true;
  jevNotice.value = "";
  try {
    jev.value = await ipc.setJevToken(secret);
    jevTokenInput.value = "";
    jevNotice.value = t("settings.jev.tokenSaved");
  } catch (err) {
    jevNotice.value = formatError(ipc.toErrorPayload(err));
  } finally {
    jevBusy.value = false;
  }
}

async function clearJevToken() {
  if (jevBusy.value) return;
  const ok = await askConfirm({
    title: t("settings.jev.clearToken"),
    message: t("settings.jev.clearTokenConfirm"),
    danger: true,
  });
  if (!ok) return;
  jevBusy.value = true;
  jevNotice.value = "";
  try {
    jev.value = await ipc.clearJevToken();
    jevProbe.value = null;
    jevNotice.value = t("settings.jev.tokenCleared");
  } catch (err) {
    jevNotice.value = formatError(ipc.toErrorPayload(err));
  } finally {
    jevBusy.value = false;
  }
}

/** **押したときだけ外へ出る。** 起動・画面遷移からは呼ばない（Spec 59 D10）。 */
async function testJev() {
  if (jevBusy.value) return;
  jevBusy.value = true;
  jevNotice.value = "";
  jevProbe.value = null;
  try {
    jevProbe.value = await ipc.testJev();
  } catch (err) {
    jevNotice.value = formatError(ipc.toErrorPayload(err));
  } finally {
    jevBusy.value = false;
  }
}

const isVillagePage = computed(() => VILLAGE_PAGES.includes(page.value));

/** 端末側の設定（localStorage）。チェックの変更は watch が即座に保存する。 */
const { settings } = useUiSettings();

/**
 * 外部エディタ（2026-11-08。端末の棚 `editor.json`）。発話の中のファイルの位置を「エディタで開く」ときに
 * 起動するコマンド。**既定は空** — 勝手に `code` を探すと、入っていない人には黙って失敗する。
 * 引数は 1 行 1 引数（シェルを通さないので引用符は要らない）。
 */
const editorSettings = useEditorSettings();
const editorCommand = ref("");
const editorArgs = ref("");
const editorNote = ref("");
const editorError = ref("");
const editorBusy = ref(false);
/** 名前の知れたエディタのひな形。押すと欄へ流し込むだけ（保存は人が押す）。 */
const EDITOR_PRESETS = [
  { label: "VS Code", command: "code", args: ["-g", "{path}:{line}"] },
  { label: "Cursor", command: "cursor", args: ["-g", "{path}:{line}"] },
] as const;
async function loadEditor(): Promise<void> {
  editorNote.value = "";
  editorError.value = "";
  await editorSettings.reload();
  editorCommand.value = editorSettings.settings.value.command;
  editorArgs.value = editorSettings.settings.value.args.join("\n");
}
function applyEditorPreset(preset: (typeof EDITOR_PRESETS)[number]): void {
  editorCommand.value = preset.command;
  editorArgs.value = preset.args.join("\n");
  editorNote.value = "";
}
async function saveEditor(): Promise<void> {
  if (editorBusy.value) return;
  editorBusy.value = true;
  editorNote.value = "";
  editorError.value = "";
  try {
    const saved = await editorSettings.save({
      command: editorCommand.value,
      args: editorArgs.value.split(/\r?\n/),
    });
    editorCommand.value = saved.command;
    editorArgs.value = saved.args.join("\n");
    editorNote.value = t("settings.editor.saved");
  } catch (err) {
    editorError.value = formatError(ipc.toErrorPayload(err));
  } finally {
    editorBusy.value = false;
  }
}

/** 配色の選択肢。`Theme` と 1 対 1（増やしたら `style.css` にも足す）。 */
const THEME_OPTIONS: Theme[] = ["dark", "light"];

/**
 * 統計の締め日の選択肢（Spec 42 D1）。1〜28 と月末。**29〜31 は並べない** —
 * 2 月に存在しない日を選ばせると「その月はどうなるか」の規則がもう 1 つ要る。
 */
const CLOSING_DAY_OPTIONS: ClosingDay[] = [
  ...Array.from({ length: CLOSING_DAY_MAX }, (_, i) => i + 1),
  "eom",
];

/**
 * 選んだ締め日での「今の期間」。**選択肢の直下にライブで出す** — 締め日 1（7/2〜8/1）と
 * 月末（8/1〜8/31）は別の期間で、暦の月を期待して 1 を選ぶ取り違えを説明文ではなく
 * 構造で防ぐ。統計画面と同じ `statsPeriod` の 1 実装から導くので、ここで見た範囲と
 * 統計で見る範囲が食い違わない。時計はここ（呼び出し側）で読む。
 */
const currentPeriodLabel = computed(() =>
  t("stats.period.label", labelParamsOf(settings.statsClosingDay, closingMonthOf(settings.statsClosingDay, new Date()))),
);

const loading = ref(true);
const busy = ref(false);
const error = ref("");
/** 保存が成功した直後の告知。次の操作で消す。 */
const savedNote = ref("");

// ---- トークン天井（村の設定） --------------------------------------------------

/** 保存済みの値。差分検出（触らず閉じたら書かない）の基準。 */
const savedCeiling = ref<number | null>(null);
/** フォームの状態。「天井なし」はラジオで明示的に選ぶ（0 のマジック値を作らない）。 */
const hasCeiling = ref(true);
const ceilingInput = ref<number>(1_000_000);

/** フォームが表す天井。`null` = 天井なし。 */
const formCeiling = computed<number | null>(() =>
  hasCeiling.value ? ceilingInput.value : null,
);

/**
 * 0 と非整数は入力段で弾く（コアの `INVALID_TOKEN_BUDGET` との二重化 —
 * 「保存したのに黙って別の値になる」を画面に作らない）。
 */
const ceilingValid = computed(() => {
  if (!hasCeiling.value) return true;
  return Number.isInteger(ceilingInput.value) && ceilingInput.value >= 1;
});

const ceilingDirty = computed(() => formCeiling.value !== savedCeiling.value);

// ---- 委譲の待ち時間（村の設定。Spec 44） ---------------------------------------

/** 保存済みの値。`null` = 既定（600 秒）。差分検出の基準。 */
const savedAskTimeout = ref<number | null>(null);
/** フォームの状態。「既定」はラジオで明示的に選ぶ（0 のマジック値を作らない）。 */
const hasCustomAskTimeout = ref(false);
const askTimeoutInput = ref<number>(600);

/** フォームが表す待ち時間。`null` = 既定（600 秒）。 */
const formAskTimeout = computed<number | null>(() =>
  hasCustomAskTimeout.value ? askTimeoutInput.value : null,
);

/**
 * 範囲（30〜3600 秒）は入力段でも弾く（コアの `INVALID_ASK_TIMEOUT` との
 * 二重化 — 天井の 0 と同じ理由）。上限はコアの `ASK_TIMEOUT_MAX_SECS` と同値。
 */
const askTimeoutValid = computed(() => {
  if (!hasCustomAskTimeout.value) return true;
  return (
    Number.isInteger(askTimeoutInput.value) &&
    askTimeoutInput.value >= 30 &&
    askTimeoutInput.value <= 3600
  );
});

const askTimeoutDirty = computed(() => formAskTimeout.value !== savedAskTimeout.value);

/**
 * 委譲の待ち時間だけの保存告知。`savedNote` と分けるのは、同じページに保存
 * ボタンが 2 つ並ぶため — 共有すると片方を保存しただけで両方の枠に告知が出る。
 */
const askTimeoutNote = ref("");

// ---- 言語（村の設定） ----------------------------------------------------------

/** 保存済みの言語。差分検出の基準。 */
const savedLanguage = ref<DisplayLanguage>("ja");
const languageInput = ref<DisplayLanguage>("ja");

const languageDirty = computed(() => languageInput.value !== savedLanguage.value);

// ---- 利用者の呼び名（村の設定。Spec 19） --------------------------------------

/** 保存済みの呼び名。`null` = 未設定。差分検出の基準。 */
const savedUserName = ref<string | null>(null);
/** フォームの状態。空文字は「未設定へ戻す」を表す。 */
const userNameInput = ref("");

/** フォームが表す呼び名。空白だけの入力は未設定と同じ扱いにする。 */
const formUserName = computed<string | null>(() => {
  const trimmed = userNameInput.value.trim();
  return trimmed === "" ? null : trimmed;
});

const userNameDirty = computed(() => formUserName.value !== savedUserName.value);

// ---- 利用者のアイコン（Spec 19） -----------------------------------------------

const userIconInput = ref<HTMLInputElement | null>(null);
const iconBusy = ref(false);
const iconError = ref("");

/** アバターの頭文字と色は未設定時の表示名から引く（3 画面共通の規則）。 */
const avatarName = computed(() => formUserName.value ?? t("chat.you"));

async function onUserIconPicked(event: Event): Promise<void> {
  const input = event.target as HTMLInputElement;
  const file = input.files?.[0];
  // 同じファイルを選び直しても change が飛ぶよう、値は毎回捨てる。
  input.value = "";
  if (!file) return;

  iconBusy.value = true;
  iconError.value = "";
  try {
    const bytes = await fileToWebpIcon(file);
    await orchestrator.setUserIcon(bytes);
  } catch (e) {
    // 変換の失敗は画像側の問題なので、村の設定の error とは別枠に出す。
    iconError.value = e instanceof Error ? e.message : t("agentSettings.iconConvertFailed");
  } finally {
    iconBusy.value = false;
  }
}

async function removeUserIcon(): Promise<void> {
  const ok = await askConfirm({
    title: t("settings.user.iconRemoveTitle"),
    message: t("settings.user.iconRemoveMessage"),
  });
  if (!ok) return;
  await orchestrator.clearUserIcon();
}

// ---- MCP サーバー（扉。Spec 25） ----------------------------------------------

/**
 * 扉の状態。**真実は共有状態**（`state.mcpHost`）で、ここはその読み口。
 * ステータスバーも同じ値を読むので、片方だけが古くなる形を作らない。
 *
 * **保存済みの値と入力欄を分けない** — このページの操作（ON/OFF・ポート）は
 * 押した時点で反映する形にしてあり、「保存していない状態」を持たない。
 * トークン天井と規律が違うのは、扉は**開いたか開かないかが結果**で、
 * 押すまで分からないものを溜めても意味が無いため。
 */
const mcpHost = computed(() => state.mcpHost);
/** ポートだけは入力中の値を持つ（打っている途中で bind し直さない）。 */
const portInput = ref(39641);
const tokenCopied = ref(false);

/** 窓口（`world.json`）。`null` = 未設定。 */
const receptionInput = ref<AgentId | "">("");

const portValid = computed(
  () => Number.isInteger(portInput.value) && portInput.value >= 1024 && portInput.value <= 65535,
);

/** 扉の設定を適用する（ON にした時点で合鍵ができる）。 */
async function applyMcpHost(enabled: boolean): Promise<void> {
  if (busy.value || !portValid.value) return;
  busy.value = true;
  error.value = "";
  savedNote.value = "";
  tokenCopied.value = false;
  try {
    await orchestrator.setMcpHost(enabled, portInput.value);
  } catch (e) {
    error.value = formatError(ipc.toErrorPayload(e));
  } finally {
    busy.value = false;
  }
}

async function regenerateToken(): Promise<void> {
  if (busy.value) return;
  const ok = await askConfirm({
    title: t("settings.mcpHost.regenerate"),
    message: t("settings.mcpHost.regenerateConfirm"),
  });
  if (!ok) return;
  busy.value = true;
  error.value = "";
  tokenCopied.value = false;
  try {
    await orchestrator.regenerateMcpHostToken();
  } catch (e) {
    error.value = formatError(ipc.toErrorPayload(e));
  } finally {
    busy.value = false;
  }
}

async function copyToken(): Promise<void> {
  const token = mcpHost.value?.token;
  if (!token) return;
  await navigator.clipboard.writeText(token);
  tokenCopied.value = true;
}

/** 窓口を保存する。**選んだ瞬間に反映する**（保存ボタンを置かない）。 */
async function saveReception(): Promise<void> {
  if (busy.value) return;
  busy.value = true;
  error.value = "";
  try {
    await ipc.setReception(receptionInput.value === "" ? null : receptionInput.value);
  } catch (e) {
    error.value = formatError(ipc.toErrorPayload(e));
  } finally {
    busy.value = false;
  }
}

// ---- 外部クライアントの呼び名とアイコン（Spec 25） ----------------------------

/** 保存済みの呼び名。`null` = 未設定（名乗りへ落ちる）。差分検出の基準。 */
const savedExternalName = ref<string | null>(null);
const externalNameInput = ref("");

/** フォームが表す呼び名。空白だけの入力は未設定と同じ扱い（呼び名と同じ規則）。 */
const formExternalName = computed<string | null>(() => {
  const trimmed = externalNameInput.value.trim();
  return trimmed === "" ? null : trimmed;
});

const externalNameDirty = computed(
  () => formExternalName.value !== savedExternalName.value,
);

/**
 * アバターの頭文字と色の元になる名前。
 *
 * 未設定のときは**名乗りが分かっていない**（依頼が来るまで不明）ので、
 * 種別の語へ落とす。会話ペインでは実際の名乗りが使われる — ここだけは
 * 「まだ誰も来ていない」状態を描くしかない。
 */
const externalAvatarName = computed(
  () => formExternalName.value ?? t("settings.mcpHost.externalNameFallback"),
);

const externalIconInput = ref<HTMLInputElement | null>(null);

async function saveExternalName(): Promise<void> {
  if (!externalNameDirty.value || busy.value) return;
  busy.value = true;
  error.value = "";
  savedNote.value = "";
  try {
    // **`orchestrator` 経由の 1 本だけ**（生の `ipc` と併用しない — 2 回書くと
    // 片方が失敗したときに画面とコアが食い違う）。`mutate` は例外を飲んで
    // `false` を返すので、**成否は戻り値で見る**。書式の検査はコアに任せる
    // （呼び名と同じ述語を通る）ので、フロントに同じ規律を生やさない。
    if (await orchestrator.setExternalName(formExternalName.value)) {
      savedExternalName.value = formExternalName.value;
      // 保存できた場合だけ正規化後の値を欄へ映す（前後の空白が消える）。
      externalNameInput.value = formExternalName.value ?? "";
      savedNote.value = t("settings.mcpHost.nameSaved");
    }
  } finally {
    busy.value = false;
  }
}

async function onExternalIconPicked(event: Event): Promise<void> {
  const input = event.target as HTMLInputElement;
  const file = input.files?.[0];
  input.value = "";
  if (!file) return;
  iconBusy.value = true;
  iconError.value = "";
  try {
    const bytes = await fileToWebpIcon(file);
    await orchestrator.setExternalIcon(bytes);
  } catch (e) {
    iconError.value = e instanceof Error ? e.message : t("agentSettings.iconConvertFailed");
  } finally {
    iconBusy.value = false;
  }
}

async function removeExternalIcon(): Promise<void> {
  const ok = await askConfirm({
    title: t("settings.user.iconRemoveTitle"),
    message: t("settings.user.iconRemoveMessage"),
  });
  if (!ok) return;
  await orchestrator.clearExternalIcon();
}

/** クライアントへ貼る設定の例。**合鍵をそのまま埋める**（貼るための値なので）。 */
const clientConfigSample = computed(() => {
  const token = mcpHost.value?.token ?? "<token>";
  const port = mcpHost.value?.port ?? portInput.value;
  return JSON.stringify(
    {
      mcpServers: {
        fuseforks: {
          type: "http",
          url: `http://127.0.0.1:${port}/mcp`,
          headers: { Authorization: `Bearer ${token}` },
        },
      },
    },
    null,
    2,
  );
});

// ---- 読み書き ------------------------------------------------------------------

async function load(): Promise<void> {
  loading.value = true;
  error.value = "";
  try {
    const ceiling = await ipc.getTokenBudget();
    savedCeiling.value = ceiling;
    hasCeiling.value = ceiling !== null;
    if (ceiling !== null) ceilingInput.value = ceiling;

    const askTimeout = await ipc.getAskTimeout();
    savedAskTimeout.value = askTimeout;
    hasCustomAskTimeout.value = askTimeout !== null;
    if (askTimeout !== null) askTimeoutInput.value = askTimeout;

    const language = await ipc.getLanguage();
    savedLanguage.value = language;
    languageInput.value = language;

    // 呼び名は起動時に投影へ載っているが、ここでも引き直す — このダイアログは
    // 別の窓で変えられた後に開かれることがある。
    const userName = await ipc.getUserName();
    savedUserName.value = userName;
    userNameInput.value = userName ?? "";

    // 扉（Spec 25）。状態は起動時に共有状態へ載っているので、ここでは
    // ポート入力の初期値を合わせるだけ。
    portInput.value = state.mcpHost?.port ?? portInput.value;
    savedExternalName.value = state.externalName;
    externalNameInput.value = state.externalName ?? "";
    receptionInput.value = (await ipc.getReception()) ?? "";
  } catch (e) {
    const payload = ipc.toErrorPayload(e);
    error.value = formatError(payload);
  } finally {
    loading.value = false;
  }
}

onMounted(load);

async function saveCeiling(): Promise<void> {
  if (!ceilingValid.value || !ceilingDirty.value || busy.value) return;
  busy.value = true;
  error.value = "";
  savedNote.value = "";
  askTimeoutNote.value = "";
  try {
    await ipc.setTokenBudget(formCeiling.value);
    savedCeiling.value = formCeiling.value;
    savedNote.value = t("settings.tokenBudget.saved");
  } catch (e) {
    const payload = ipc.toErrorPayload(e);
    error.value = formatError(payload);
  } finally {
    busy.value = false;
  }
}

async function saveAskTimeout(): Promise<void> {
  if (!askTimeoutValid.value || !askTimeoutDirty.value || busy.value) return;
  busy.value = true;
  error.value = "";
  savedNote.value = "";
  askTimeoutNote.value = "";
  try {
    await ipc.setAskTimeout(formAskTimeout.value);
    savedAskTimeout.value = formAskTimeout.value;
    askTimeoutNote.value = t("settings.askTimeout.saved");
  } catch (e) {
    const payload = ipc.toErrorPayload(e);
    error.value = formatError(payload);
  } finally {
    busy.value = false;
  }
}

/**
 * 呼び名を保存する（Spec 19）。
 *
 * **書式の検査はコアに任せる**（空 / `】` / 制御文字 / 32 字超）。フロントで
 * 先回りすると同じ規律が 2 箇所に生え、片方だけ直したときに画面とコアが食い違う。
 * 天井の 0 を入力段で弾いているのとは事情が違う — あちらは「保存したのに黙って
 * 別の値になる」正規化を打ち消すためで、こちらは拒否がそのまま返ってくる。
 */
async function saveUserName(): Promise<void> {
  if (!userNameDirty.value || busy.value) return;
  busy.value = true;
  error.value = "";
  savedNote.value = "";
  try {
    // **`orchestrator` 経由で呼ぶ**（生の `ipc` ではなく）— 会話ペインの投影
    // `state.userName` を同時に更新するため。`mutate` は例外を飲んで `false` を
    // 返すので、**成否は戻り値で見る**（`saveLanguage` の生 IPC + try/catch とは
    // 経路が違う）。拒否の理由は `mutate` が通知で出す。
    if (await orchestrator.setUserName(formUserName.value)) {
      savedUserName.value = formUserName.value;
      // 保存できた場合だけ正規化後の値を欄へ映す（前後の空白が消える）。
      userNameInput.value = formUserName.value ?? "";
      savedNote.value = t("settings.user.saved");
    }
  } finally {
    busy.value = false;
  }
}

async function saveLanguage(): Promise<void> {
  if (!languageDirty.value || busy.value) return;
  busy.value = true;
  error.value = "";
  savedNote.value = "";
  try {
    await ipc.setLanguage(languageInput.value);
    savedLanguage.value = languageInput.value;
    // 保存できてから表示を切り替える。切り替えてから保存に失敗すると、
    // 画面と world.json の言語が食い違ったまま残る。
    setLocale(languageInput.value);
    savedNote.value = t("settings.language.saved");
  } catch (e) {
    const payload = ipc.toErrorPayload(e);
    error.value = formatError(payload);
  } finally {
    busy.value = false;
  }
}

function selectPage(next: Page): void {
  page.value = next;
  savedNote.value = "";
  askTimeoutNote.value = "";
  error.value = "";
  // **設定の読み込みだけ。取得はしない**（Spec 41 の凍結 — 画面を開いたときの
  // 自動 GET も、到達確認も持たない）。
  if (next === "pricing") void loadPricingSource();
  // **設定を読むだけ。接続の確認はしない**（Spec 59 D10 — 開いただけで
  // 外へ出る経路を作らない。`pricing` と同じ凍結の形）。
  if (next === "jev") void loadJev();
  // **OS の登録はページを開くたびに読み直す**（タスクマネージャーで切った状態が開き直しで出る。Spec 69 D7）。
  if (next === "startup") void loadStartup();
  if (next === "editor") void loadEditor();
}

/** 最大化しているか（見出しの `DialogSizeButton`）。開くたびに通常の大きさから始まる。 */
const maximized = ref(false);
</script>

<template>
  <div
    class="fixed inset-0 z-40 flex items-center justify-center bg-scrim"
    @click.self="emit('close')"
  >
    <div
      class="flex flex-col overflow-hidden border border-line bg-surface-1 shadow-2xl"
      :class="dialogSizeClass('h-[560px] w-[760px]', maximized)"
    >
      <header class="flex shrink-0 items-center gap-2 border-b border-line px-3 py-2.5 text-xs">
        <h2 class="flex-1 font-semibold">{{ $t("settings.title") }}</h2>
        <DialogSizeButton v-model="maximized" />
        <button
          class="px-1 text-ink-dim hover:text-ink"
          :aria-label="$t('settings.close')"
          @click="emit('close')"
        >
          ✕
        </button>
      </header>

      <div class="flex min-h-0 flex-1">
        <!-- 左メニュー = 設定できるものの目録（S2）。 -->
        <nav class="w-44 shrink-0 overflow-y-auto border-r border-line bg-surface-0 py-2 text-[11px]">
          <p class="px-3 pb-1 pt-1 font-semibold text-ink-dim">{{ $t("settings.groupGeneral") }}</p>
          <button
            class="menu-item"
            :class="{ active: page === 'user' }"
            @click="selectPage('user')"
          >
            {{ $t("settings.menuUser") }}
          </button>
          <button
            class="menu-item"
            :class="{ active: page === 'language' }"
            @click="selectPage('language')"
          >
            {{ $t("settings.menuLanguage") }}
          </button>
          <button
            class="menu-item"
            :class="{ active: page === 'startup' }"
            @click="selectPage('startup')"
          >
            {{ $t("settings.menuStartup") }}
          </button>

          <p class="px-3 pb-1 pt-3 font-semibold text-ink-dim">{{ $t("settings.groupCost") }}</p>
          <button
            class="menu-item"
            :class="{ active: page === 'tokenBudget' }"
            @click="selectPage('tokenBudget')"
          >
            {{ $t("settings.menuTokenLimit") }}
          </button>

          <p class="px-3 pb-1 pt-3 font-semibold text-ink-dim">
            {{ $t("settings.groupIntegration") }}
          </p>
          <button
            class="menu-item"
            :class="{ active: page === 'mcpHost' }"
            @click="selectPage('mcpHost')"
          >
            {{ $t("settings.menuMcpHost") }}
          </button>
          <button
            class="menu-item"
            :class="{ active: page === 'jev' }"
            @click="selectPage('jev')"
          >
            {{ $t("settings.menuJev") }}
          </button>
          <button
            class="menu-item"
            :class="{ active: page === 'imageGen' }"
            @click="selectPage('imageGen')"
          >
            {{ $t("settings.menuImageGen") }}
          </button>
          <button
            class="menu-item"
            :class="{ active: page === 'pricing' }"
            @click="selectPage('pricing')"
          >
            {{ $t("settings.menuPricing") }}
          </button>

          <p class="px-3 pb-1 pt-3 font-semibold text-ink-dim">{{ $t("settings.groupUi") }}</p>
          <button
            class="menu-item"
            :class="{ active: page === 'theme' }"
            @click="selectPage('theme')"
          >
            {{ $t("settings.menuTheme") }}
          </button>
          <button
            class="menu-item"
            :class="{ active: page === 'chatZoom' }"
            @click="selectPage('chatZoom')"
          >
            {{ $t("settings.menuChatZoom") }}
          </button>
          <button
            class="menu-item"
            :class="{ active: page === 'messages' }"
            @click="selectPage('messages')"
          >
            {{ $t("settings.menuMessages") }}
          </button>
          <button
            class="menu-item"
            :class="{ active: page === 'nextSteps' }"
            @click="selectPage('nextSteps')"
          >
            {{ $t("settings.nextSteps.heading") }}
          </button>
          <button
            class="menu-item"
            :class="{ active: page === 'editor' }"
            @click="selectPage('editor')"
          >
            {{ $t("settings.menuEditor") }}
          </button>
          <button
            class="menu-item"
            :class="{ active: page === 'shortcuts' }"
            @click="selectPage('shortcuts')"
          >
            {{ $t("settings.menuShortcuts") }}
          </button>
          <button
            class="menu-item"
            :class="{ active: page === 'tour' }"
            @click="selectPage('tour')"
          >
            {{ $t("settings.menuTour") }}
          </button>
        </nav>

        <!-- 右ページ -->
        <div class="min-h-0 flex-1 overflow-y-auto p-4 text-[11px]">
          <!-- 読み込み待ちは IPC を持つページ（村に保存される側）だけ。
               localStorage のページは即描く。 -->
          <p v-if="loading && isVillagePage" class="py-8 text-center text-ink-dim">
            {{ $t("settings.loading") }}
          </p>

          <!-- 全般 > ユーザー（Spec 19） -->
          <template v-else-if="page === 'user'">
            <h3 class="mb-1 text-xs font-semibold text-ink">
              {{ $t("settings.user.heading") }}
            </h3>
            <p class="mb-3 text-ink-dim">{{ $t("settings.user.help") }}</p>

            <p v-if="error" class="selectable mb-2 rounded border border-fail/50 bg-surface-0 p-2 text-fail">
              {{ error }}
            </p>

            <!-- アイコン。丸抜きのプレビューが会話ペインと同じ見た目になる。 -->
            <div class="mb-3 flex items-center gap-3 rounded border border-line bg-surface-0 p-3">
              <img
                v-if="state.userIcon"
                :src="state.userIcon"
                class="size-14 shrink-0 rounded-full object-cover ring-1 ring-line"
                :alt="$t('settings.user.iconAlt')"
              />
              <div
                v-else
                class="flex size-14 shrink-0 items-center justify-center rounded-full text-lg font-semibold text-surface-0"
                :style="{ backgroundColor: avatarHue(avatarName) }"
              >
                {{ avatarInitial(avatarName) }}
              </div>

              <div class="min-w-0">
                <div class="flex gap-2">
                  <button
                    class="rounded border border-line px-2 py-1 hover:border-accent hover:text-accent disabled:opacity-40"
                    :disabled="iconBusy"
                    @click="userIconInput?.click()"
                  >
                    {{
                      iconBusy
                        ? $t("agentSettings.iconConverting")
                        : state.userIcon
                          ? $t("agentSettings.iconChange")
                          : $t("agentSettings.iconChoose")
                    }}
                  </button>
                  <button
                    v-if="state.userIcon"
                    class="rounded border border-fail/60 px-2 py-1 text-fail hover:bg-fail/10"
                    @click="removeUserIcon"
                  >
                    {{ $t("agentSettings.delete") }}
                  </button>
                </div>
                <p class="mt-1 text-ink-dim">{{ $t("agentSettings.iconHint") }}</p>
                <p v-if="iconError" class="mt-0.5 text-fail">{{ iconError }}</p>
              </div>

              <input
                ref="userIconInput"
                type="file"
                accept="image/*"
                class="hidden"
                @change="onUserIconPicked"
              />
            </div>

            <!-- 呼び名。**保存は明示的**（アイコンは即保存）— 入力中の 1 文字ごとに
                 封筒が変わると、途中の名前でサーヴァントに呼ばれる周ができる。 -->
            <div class="space-y-2 rounded border border-line bg-surface-0 p-3">
              <label class="block">
                <span class="mb-1 block text-ink-dim">{{ $t("settings.user.nameLabel") }}</span>
                <input
                  v-model="userNameInput"
                  type="text"
                  :placeholder="$t('chat.you')"
                  class="w-64 rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent"
                  @keyup.enter="saveUserName"
                />
              </label>
              <p class="text-ink-dim">{{ $t("settings.user.nameHint") }}</p>

              <div class="flex items-center justify-end gap-2 pt-1">
                <span v-if="savedNote" class="text-run">{{ savedNote }}</span>
                <button
                  class="rounded bg-accent px-3 py-1 font-medium text-surface-0 disabled:opacity-40"
                  :disabled="!userNameDirty || busy"
                  @click="saveUserName"
                >
                  {{ busy ? $t("settings.language.saving") : $t("settings.language.save") }}
                </button>
              </div>
            </div>
            <p class="mt-2 text-ink-dim">{{ $t("settings.villageScope") }}</p>
          </template>

          <!-- 全般 > 言語 -->
          <template v-else-if="page === 'language'">
            <h3 class="mb-1 text-xs font-semibold text-ink">
              {{ $t("settings.language.heading") }}
            </h3>
            <p class="mb-3 text-ink-dim">{{ $t("settings.language.help") }}</p>

            <p v-if="error" class="selectable mb-2 rounded border border-fail/50 bg-surface-0 p-2 text-fail">
              {{ error }}
            </p>

            <div class="space-y-2 rounded border border-line bg-surface-0 p-3">
              <!-- 言語名は常に自国語で書く（日本語 / English / 简体中文）。訳さない —
                   いま読めない言語の一覧から自分の言語を探す人が読むため。 -->
              <label class="flex items-center gap-2">
                <input v-model="languageInput" type="radio" value="ja" />
                <span>日本語</span>
              </label>
              <label class="flex items-center gap-2">
                <input v-model="languageInput" type="radio" value="en" />
                <span>English</span>
              </label>
              <label class="flex items-center gap-2">
                <input v-model="languageInput" type="radio" value="zh-Hans" />
                <span lang="zh-Hans">简体中文</span>
              </label>

              <p class="text-ink-dim">{{ $t("settings.language.promptNote") }}</p>

              <div class="flex items-center justify-end gap-2 pt-1">
                <span v-if="savedNote" class="text-run">{{ savedNote }}</span>
                <button
                  class="rounded bg-accent px-3 py-1 font-medium text-surface-0 disabled:opacity-40"
                  :disabled="!languageDirty || busy"
                  @click="saveLanguage"
                >
                  {{ busy ? $t("settings.language.saving") : $t("settings.language.save") }}
                </button>
              </div>
            </div>
            <p class="mt-2 text-ink-dim">{{ $t("settings.villageScope") }}</p>
          </template>

          <!--
            全般 > 起動と終了（Spec 69）。**端末側の設定**で、村には入らない。押した時点で反映する。
            「終了する前に確認する」はユーザーインターフェース > メッセージ表示/非表示 から移した —
            トレイが ON のとき確認が掛かるのは ✕ ではなくトレイの「終了」になり、意味がトレイの設定に依る。
          -->
          <template v-else-if="page === 'startup'">
            <h3 class="mb-1 text-xs font-semibold text-ink">
              {{ $t("settings.startup.heading") }}
            </h3>
            <p class="mb-3 text-ink-dim">{{ $t("settings.startup.intro") }}</p>

            <p
              v-if="startupError"
              class="selectable mb-2 rounded border border-fail/50 bg-surface-0 p-2 text-fail"
            >
              {{ startupError }}
            </p>

            <section class="space-y-2 rounded border border-line bg-surface-0 p-3" data-startup="tray">
              <h4 class="font-semibold text-ink">{{ $t("settings.startup.tray.heading") }}</h4>
              <label class="flex items-center gap-2">
                <input
                  type="checkbox"
                  :checked="startupView?.minimizeToTray ?? false"
                  :disabled="startupBusy || startupView === null"
                  @change="applyStartup({ minimizeToTray: ($event.target as HTMLInputElement).checked }, $event.target as HTMLInputElement)"
                />
                <span>{{ $t("settings.startup.tray.checkbox") }}</span>
              </label>
              <p class="pl-6 text-ink-dim">
                {{ startupView?.minimizeToTray ? $t("settings.startup.tray.onNote") : $t("settings.startup.tray.offNote") }}
              </p>
            </section>

            <section class="mt-3 space-y-2 rounded border border-line bg-surface-0 p-3" data-startup="batch">
              <h4 class="font-semibold text-ink">{{ $t("settings.startup.batch.heading") }}</h4>
              <label class="flex items-center gap-2">
                <input
                  type="checkbox"
                  :checked="startupView?.batchStartOnLaunch ?? false"
                  :disabled="startupBusy || startupView === null"
                  @change="applyStartup({ batchStartOnLaunch: ($event.target as HTMLInputElement).checked }, $event.target as HTMLInputElement)"
                />
                <span>{{ $t("settings.startup.batch.checkbox") }}</span>
              </label>
              <p class="pl-6 text-ink-dim">{{ $t("settings.startup.batch.note") }}</p>
            </section>

            <section class="mt-3 space-y-2 rounded border border-line bg-surface-0 p-3" data-startup="autostart">
              <h4 class="font-semibold text-ink">{{ $t("settings.startup.autostart.heading") }}</h4>
              <label class="flex items-center gap-2">
                <input
                  type="checkbox"
                  :checked="autostart?.enabled ?? false"
                  :disabled="startupBusy || autostart === null"
                  @change="applyAutostart(($event.target as HTMLInputElement).checked, $event.target as HTMLInputElement)"
                />
                <span>{{ $t("settings.startup.autostart.checkbox") }}</span>
              </label>
              <p class="pl-6 text-ink-dim">{{ $t("settings.startup.autostart.note") }}</p>
              <p v-if="autostart?.registeredCommand" class="selectable pl-6 text-ink-dim">
                {{ $t("settings.startup.autostart.registered", { command: autostart.registeredCommand }) }}
              </p>
              <p v-if="autostart && registeredElsewhere(autostart)" class="pl-6 text-warn">
                {{ $t("settings.startup.autostart.elsewhere") }}
              </p>
              <p v-if="autostart && machineRegistrationLeft(autostart)" class="pl-6 text-warn">
                {{ $t("settings.startup.autostart.machine") }}
              </p>
            </section>

            <section class="mt-3 space-y-2 rounded border border-line bg-surface-0 p-3" data-startup="confirm">
              <h4 class="font-semibold text-ink">{{ $t("settings.startup.confirm.heading") }}</h4>
              <label class="flex items-center gap-2">
                <input v-model="settings.confirmClose" type="checkbox" />
                <span>{{ $t("settings.startup.confirm.checkbox") }}</span>
              </label>
              <p v-if="startupView?.minimizeToTray" class="pl-6 text-ink-dim">
                {{ $t("settings.startup.confirm.trayNote") }}
              </p>
              <p v-if="!settings.confirmClose" class="pl-6 text-warn">
                {{ $t("settings.startup.confirm.offWarning") }}
              </p>
            </section>

            <p
              v-if="startupView && runsUnattended(startupView, autostart)"
              class="mt-3 rounded border border-warn/50 bg-surface-0 p-2 text-warn"
            >
              {{ $t("settings.startup.unattended") }}
            </p>
            <p class="mt-2 text-ink-dim">{{ $t("settings.startup.deviceScope") }}</p>
          </template>

          <!--
            ユーザーインターフェース > 案内（2026-09-13。利用者裁定で全般からここへ — 案内は
            画面の見え方の側）。初回起動のナビゲーションを呼び直す**唯一の入口**。
            一度でも使った村では初回判定で出ないので、ここが消えると二度と見られない。
            押すと設定を閉じてから出す（対象の要素はダイアログの下に居るため）。
          -->
          <template v-else-if="page === 'tour'">
            <h3 class="mb-1 text-xs font-semibold text-ink">
              {{ $t("settings.tour.heading") }}
            </h3>
            <p class="mb-3 text-ink-dim">{{ $t("settings.tour.intro") }}</p>
            <div class="flex items-center gap-3 rounded border border-line bg-surface-0 p-3">
              <button
                class="rounded bg-accent px-3 py-1 font-medium text-surface-0"
                @click="emit('show-tour')"
              >
                {{ $t("settings.tour.show") }}
              </button>
              <span class="text-ink-dim">{{ $t("settings.tour.showNote") }}</span>
            </div>
          </template>

          <!--
            ユーザーインターフェース > キーボードショートカット（2026-10-27。チートシート）。
            中身は `lib/shortcuts.ts` の写しで、鍵を受ける handler とは `shortcutsWiring.test.ts` が
            突き合わせる。割り当ての変更は後日（そのときもこのページに載る）。
          -->
          <template v-else-if="page === 'shortcuts'">
            <h3 class="mb-1 text-xs font-semibold text-ink">
              {{ $t("settings.shortcuts.heading") }}
            </h3>
            <p class="mb-1 text-ink-dim">{{ $t("settings.shortcuts.intro") }}</p>
            <p class="mb-3 text-ink-dim">
              {{ $t("settings.shortcuts.typingNote") }} {{ $t("settings.shortcuts.remapNote") }}
            </p>
            <section
              v-for="section in SHORTCUT_SECTIONS"
              :key="section.id"
              :data-shortcut-section="section.id"
              class="mb-3 rounded border border-line bg-surface-0"
            >
              <h4 class="border-b border-line px-3 py-1.5 font-semibold text-ink">
                {{ $t(`settings.shortcuts.section.${section.id}`) }}
              </h4>
              <ul>
                <li
                  v-for="item in section.items"
                  :key="item.id"
                  class="flex items-baseline gap-3 border-b border-line/60 px-3 py-1.5 last:border-b-0"
                >
                  <span class="min-w-0 flex-1 text-ink">
                    {{ $t(`settings.shortcuts.item.${item.id}`) }}
                  </span>
                  <span class="flex shrink-0 flex-wrap items-center justify-end gap-1">
                    <template v-for="(combo, ci) in item.keys" :key="ci">
                      <span v-if="ci > 0" class="text-ink-dim">{{ $t("settings.shortcuts.or") }}</span>
                      <template v-for="(token, ti) in combo" :key="ti">
                        <span v-if="ti > 0" class="text-ink-dim">+</span>
                        <kbd
                          class="min-w-[1.6em] rounded border border-line bg-surface-2 px-1.5 py-px text-center font-mono text-[10px] text-ink"
                        >{{ keyLabel(token, keyPlatform) }}</kbd>
                      </template>
                    </template>
                  </span>
                </li>
              </ul>
            </section>
          </template>

          <!-- コスト管理 -->
          <template v-else-if="page === 'tokenBudget'">
            <h3 class="mb-1 text-xs font-semibold text-ink">
              {{ $t("settings.tokenBudget.heading") }}
            </h3>
            <!-- ヘルプ文言は settings_contract で凍結（rev3 D1 — 素の値は出さない）。 -->
            <p class="mb-3 text-ink-dim">{{ $t("settings.tokenBudget.help") }}</p>

            <p v-if="error" class="selectable mb-2 rounded border border-fail/50 bg-surface-0 p-2 text-fail">
              {{ error }}
            </p>

            <div class="space-y-2 rounded border border-line bg-surface-0 p-3">
              <label class="flex items-center gap-2">
                <input v-model="hasCeiling" type="radio" :value="true" />
                <span>{{ $t("settings.tokenBudget.hasCeiling") }}</span>
                <input
                  v-model.number="ceilingInput"
                  type="number"
                  min="1"
                  step="1"
                  :disabled="!hasCeiling"
                  class="w-32 rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent disabled:opacity-40"
                />
                <span class="text-ink-dim">{{ $t("settings.tokenBudget.unit") }}</span>
              </label>
              <p v-if="hasCeiling && !ceilingValid" class="pl-6 text-fail">
                {{ $t("settings.tokenBudget.invalid") }}
              </p>
              <p class="pl-6 text-ink-dim">{{ $t("settings.tokenBudget.guideline") }}</p>

              <label class="flex items-center gap-2">
                <input v-model="hasCeiling" type="radio" :value="false" />
                <span>{{ $t("settings.tokenBudget.noCeiling") }}</span>
              </label>
              <!-- 制限なしはその場で赤く示す（機構 3 — 起動 WARN を待たせない）。 -->
              <p v-if="!hasCeiling" class="pl-6 text-fail">
                {{ $t("settings.tokenBudget.noCeilingWarning") }}
              </p>

              <div class="flex items-center justify-end gap-2 pt-1">
                <span v-if="savedNote" class="text-run">{{ savedNote }}</span>
                <button
                  class="rounded bg-accent px-3 py-1 font-medium text-surface-0 disabled:opacity-40"
                  :disabled="!ceilingValid || !ceilingDirty || busy"
                  @click="saveCeiling"
                >
                  {{ busy ? $t("settings.tokenBudget.saving") : $t("settings.tokenBudget.save") }}
                </button>
              </div>
            </div>
            <p class="mt-2 text-ink-dim">{{ $t("settings.villageScope") }}</p>

            <!--
              委譲の待ち時間（Spec 44）。輪の不成立は構造（Envelope.waiting）が
              保証するので、時計は「遅い・固まったワーカーの保険」— 長くしても
              安全が崩れない側の設定としてコスト管理に置く（凍結 5 の続報）。
            -->
            <h3 class="mt-5 mb-1 text-xs font-semibold text-ink">
              {{ $t("settings.askTimeout.heading") }}
            </h3>
            <p class="mb-3 text-ink-dim">{{ $t("settings.askTimeout.help") }}</p>
            <div class="space-y-2 rounded border border-line bg-surface-0 p-3">
              <label class="flex items-center gap-2">
                <input v-model="hasCustomAskTimeout" type="radio" :value="false" />
                <span>{{ $t("settings.askTimeout.default") }}</span>
              </label>
              <label class="flex items-center gap-2">
                <input v-model="hasCustomAskTimeout" type="radio" :value="true" />
                <span>{{ $t("settings.askTimeout.custom") }}</span>
                <input
                  v-model.number="askTimeoutInput"
                  type="number"
                  min="30"
                  max="3600"
                  step="1"
                  :disabled="!hasCustomAskTimeout"
                  class="w-24 rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent disabled:opacity-40"
                />
                <span class="text-ink-dim">{{ $t("settings.askTimeout.unit") }}</span>
              </label>
              <p v-if="hasCustomAskTimeout && !askTimeoutValid" class="pl-6 text-fail">
                {{ $t("settings.askTimeout.invalid") }}
              </p>
              <!-- 既定 600 は MCP クライアントの既定より長い（Spec 25 S1 の続報）。 -->
              <p class="pl-6 text-ink-dim">{{ $t("settings.askTimeout.mcpNote") }}</p>
              <div class="flex items-center justify-end gap-2 pt-1">
                <span v-if="askTimeoutNote" class="text-run">{{ askTimeoutNote }}</span>
                <button
                  class="rounded bg-accent px-3 py-1 font-medium text-surface-0 disabled:opacity-40"
                  :disabled="!askTimeoutValid || !askTimeoutDirty || busy"
                  @click="saveAskTimeout"
                >
                  {{ busy ? $t("settings.askTimeout.saving") : $t("settings.askTimeout.save") }}
                </button>
              </div>
            </div>
            <p class="mt-2 text-ink-dim">{{ $t("settings.villageScope") }}</p>

            <!--
              集計の締め日（Spec 42）。**端末に保存・選んだ瞬間に反映**（テーマと同じ）。
              同じページに村の設定（トークン制限）と並ぶが、分類は保存先ではなく主題
              （#52 — コスト管理）。注記で保存先を分けて言う。
            -->
            <h3 class="mt-5 mb-1 text-xs font-semibold text-ink">
              {{ $t("settings.closingDay.heading") }}
            </h3>
            <p class="mb-3 text-ink-dim">{{ $t("settings.closingDay.help") }}</p>
            <div class="space-y-2 rounded border border-line bg-surface-0 p-3">
              <label class="flex items-center gap-2">
                <span>{{ $t("settings.closingDay.label") }}</span>
                <select
                  v-model="settings.statsClosingDay"
                  class="rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent"
                  data-stats-closing-day
                >
                  <option v-for="option in CLOSING_DAY_OPTIONS" :key="option" :value="option">
                    {{ option === "eom" ? $t("settings.closingDay.eom") : $t("settings.closingDay.day", { day: option }) }}
                  </option>
                </select>
              </label>
              <!-- ライブ表示（D1 / D2）。値が変わった瞬間に境界が見える。 -->
              <p class="pl-6 text-ink" data-stats-closing-day-preview>
                {{ $t("settings.closingDay.current", { period: currentPeriodLabel }) }}
              </p>
              <p class="pl-6 text-ink-dim">{{ $t("settings.closingDay.note") }}</p>
            </div>
            <p class="mt-2 text-ink-dim">{{ $t("settings.closingDay.deviceNote") }}</p>
          </template>

          <!--
            外部連携 > MCP サーバー（Spec 25）。**押した時点で反映する** —
            扉は「開いたか開かないか」が結果なので、保存を溜めると
            ポートが埋まっていたことに気づくのが遅れる。
          -->
          <template v-else-if="page === 'mcpHost'">
            <h3 class="mb-1 text-xs font-semibold text-ink">
              {{ $t("settings.mcpHost.heading") }}
            </h3>
            <p class="mb-3 text-ink-dim">{{ $t("settings.mcpHost.lead") }}</p>

            <p
              v-if="error"
              class="selectable mb-2 rounded border border-fail/50 bg-surface-0 p-2 text-fail"
            >
              {{ error }}
            </p>
            <!-- 設定ファイルが読めないときは、保存できない理由をそのまま出す。 -->
            <p
              v-if="mcpHost?.blocked"
              class="selectable mb-2 rounded border border-fail/50 bg-surface-0 p-2 text-fail"
            >
              {{ mcpHost.blocked }}
            </p>

            <div class="space-y-3 rounded border border-line bg-surface-0 p-3">
              <label class="flex items-center gap-2">
                <input
                  type="checkbox"
                  :checked="mcpHost?.enabled ?? false"
                  :disabled="busy || !portValid || !!mcpHost?.blocked"
                  @change="applyMcpHost(($event.target as HTMLInputElement).checked)"
                />
                <span>{{ $t("settings.mcpHost.enable") }}</span>
              </label>
              <p class="pl-6 text-ink-dim">{{ $t("settings.mcpHost.enableHint") }}</p>

              <!-- **ON と「待ち受け中」を別に出す。** ポートが埋まっていると
                   設定は ON のまま開いていない状態になる。 -->
              <p v-if="mcpHost?.listening" class="pl-6 text-run">
                {{ $t("settings.mcpHost.listening", { port: mcpHost.port }) }}
              </p>
              <p v-else-if="mcpHost?.enabled" class="pl-6 text-fail">
                {{ $t("settings.mcpHost.notListening") }}
              </p>
              <p v-if="mcpHost?.lastError" class="selectable pl-6 text-fail">
                {{ mcpHost.lastError }}
              </p>

              <label class="flex items-center gap-2">
                <span class="w-20 text-ink-dim">{{ $t("settings.mcpHost.port") }}</span>
                <input
                  v-model.number="portInput"
                  type="number"
                  min="1024"
                  max="65535"
                  step="1"
                  class="w-28 rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent"
                  @change="mcpHost?.enabled && applyMcpHost(true)"
                />
              </label>
              <p class="pl-[5.5rem] text-ink-dim">{{ $t("settings.mcpHost.portHint") }}</p>

              <div class="space-y-1">
                <p class="text-ink-dim">{{ $t("settings.mcpHost.token") }}</p>
                <div v-if="mcpHost?.token" class="flex items-center gap-2">
                  <code
                    class="selectable min-w-0 flex-1 truncate rounded border border-line bg-surface-1 px-2 py-1"
                  >
                    {{ mcpHost.token }}
                  </code>
                  <button class="rounded border border-line px-2 py-1" @click="copyToken">
                    {{ tokenCopied ? $t("settings.mcpHost.copied") : $t("settings.mcpHost.copy") }}
                  </button>
                  <button
                    class="rounded border border-line px-2 py-1"
                    :disabled="busy"
                    @click="regenerateToken"
                  >
                    {{ $t("settings.mcpHost.regenerate") }}
                  </button>
                </div>
                <p v-else class="text-ink-dim">{{ $t("settings.mcpHost.tokenNotYet") }}</p>
                <p class="text-ink-dim">{{ $t("settings.mcpHost.tokenHint") }}</p>
              </div>

              <div class="space-y-1">
                <label class="flex items-center gap-2">
                  <span class="w-20 text-ink-dim">{{ $t("settings.mcpHost.reception") }}</span>
                  <select
                    v-model="receptionInput"
                    class="rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent"
                    :disabled="busy"
                    @change="saveReception"
                  >
                    <option value="">{{ $t("settings.mcpHost.receptionNone") }}</option>
                    <option v-for="agent in state.agents" :key="agent.id" :value="agent.id">
                      {{ agent.name }}
                    </option>
                  </select>
                </label>
                <p class="text-ink-dim">{{ $t("settings.mcpHost.receptionHint") }}</p>
              </div>

              <!-- 外部クライアントの呼び名とアイコン（Spec 25）。
                   **アイコンは即保存・呼び名は明示保存** — 入力中の 1 文字ごとに
                   封筒が変わると、途中の名前でサーヴァントに呼ばれる周ができる
                   （利用者の呼び名と同じ規律）。 -->
              <div class="space-y-2 border-t border-line pt-3">
                <p class="text-ink">{{ $t("settings.mcpHost.identity") }}</p>
                <p class="text-ink-dim">{{ $t("settings.mcpHost.identityHint") }}</p>

                <div class="flex items-center gap-3">
                  <img
                    v-if="state.externalIcon"
                    :src="state.externalIcon"
                    class="size-12 shrink-0 rounded-full object-cover ring-1 ring-line"
                    :alt="$t('settings.mcpHost.iconAlt')"
                  />
                  <div
                    v-else
                    class="flex size-12 shrink-0 items-center justify-center rounded-full text-base font-semibold text-surface-0"
                    :style="{ backgroundColor: avatarHue(externalAvatarName) }"
                  >
                    {{ avatarInitial(externalAvatarName) }}
                  </div>

                  <div class="min-w-0">
                    <div class="flex gap-2">
                      <button
                        class="rounded border border-line px-2 py-1 hover:border-accent hover:text-accent disabled:opacity-40"
                        :disabled="iconBusy"
                        @click="externalIconInput?.click()"
                      >
                        {{
                          iconBusy
                            ? $t("agentSettings.iconConverting")
                            : state.externalIcon
                              ? $t("agentSettings.iconChange")
                              : $t("agentSettings.iconChoose")
                        }}
                      </button>
                      <button
                        v-if="state.externalIcon"
                        class="rounded border border-fail/60 px-2 py-1 text-fail hover:bg-fail/10"
                        @click="removeExternalIcon"
                      >
                        {{ $t("agentSettings.delete") }}
                      </button>
                    </div>
                    <p class="mt-1 text-ink-dim">{{ $t("agentSettings.iconHint") }}</p>
                    <p v-if="iconError" class="mt-0.5 text-fail">{{ iconError }}</p>
                  </div>

                  <input
                    ref="externalIconInput"
                    type="file"
                    accept="image/*"
                    class="hidden"
                    @change="onExternalIconPicked"
                  />
                </div>

                <label class="flex items-center gap-2">
                  <span class="w-20 shrink-0 text-ink-dim">
                    {{ $t("settings.mcpHost.externalName") }}
                  </span>
                  <input
                    v-model="externalNameInput"
                    type="text"
                    :maxlength="32"
                    :placeholder="$t('settings.mcpHost.externalNamePlaceholder')"
                    class="min-w-0 flex-1 rounded border border-line bg-surface-1 px-2 py-1 outline-none focus:border-accent"
                    @keydown.enter.prevent="saveExternalName"
                  />
                  <button
                    class="shrink-0 rounded bg-accent px-3 py-1 font-medium text-surface-0 disabled:opacity-40"
                    :disabled="!externalNameDirty || busy"
                    @click="saveExternalName"
                  >
                    {{ $t("settings.mcpHost.nameSave") }}
                  </button>
                </label>
                <p class="text-ink-dim">{{ $t("settings.mcpHost.externalNameHint") }}</p>
                <span v-if="savedNote" class="text-run">{{ savedNote }}</span>
              </div>

              <div v-if="mcpHost?.token" class="space-y-1">
                <p class="text-ink-dim">{{ $t("settings.mcpHost.clientConfig") }}</p>
                <pre
                  class="selectable overflow-x-auto rounded border border-line bg-surface-1 p-2 text-[10px]"
                  >{{ clientConfigSample }}</pre
                >
              </div>

              <p class="text-ink-dim">{{ $t("settings.mcpHost.concurrencyNote") }}</p>
            </div>
            <p class="mt-2 text-ink-dim">{{ $t("settings.mcpHost.scopeNote") }}</p>
          </template>

          <!--
            テーマ。**選んだ瞬間に反映する**（保存ボタンを持たない）— 見た目の
            設定は結果を見て決めるものなので、押すまで変わらないと選べない。
          -->
          <!--
            単価表の取得元（Spec 41）。**この村で 1 本目の非 LLM 外向き通信**なので、
            接続先を画面に出して変えられることが「利用者が自分で設定した接続先」の
            根拠になる。**空にすればこの通信は一切起きない。**
            **ここには「取得」ボタンを置かない** — 取得はモデル登録ダイアログの側で、
            対象のモデルが決まっている場所でだけ押せる。
          -->
          <!--
            外部連携 > 判断特化モデル（Jev）（Spec 59 P2。Spec 62 の判断役も同じ鍵を使うので、
            ページの見出しは鍵の側で名付け、圧縮は小見出しの下に置く）。**押した時点で反映する**（MCP のページと同じ）。
            **「接続を確かめる」だけが外へ出る** — 開いただけでは 1 バイトも出ない。
            チェックは Account ID とトークンが揃うまで `disabled`（`canEnable` は
            Rust が決めた判定で、ここで組み直さない）。
          -->
          <template v-else-if="page === 'jev'">
            <h3 class="mb-1 text-sm font-semibold">{{ $t("settings.jev.heading") }}</h3>
            <p class="mb-3 text-xs text-ink-dim">{{ $t("settings.jev.lead") }}</p>

            <p v-if="jev?.blocked" class="mb-3 rounded border border-warn px-2 py-1 text-xs text-warn">
              {{ $t("settings.jev.blocked", { reason: jev.blocked }) }}
            </p>

            <label class="mb-1 block text-xs text-ink-dim">
              {{ $t("settings.jev.accountLabel") }}
            </label>
            <div class="flex items-center gap-2">
              <input
                v-model="jevAccountInput"
                type="text"
                spellcheck="false"
                :disabled="!!jev?.blocked"
                :placeholder="$t('settings.jev.accountPlaceholder')"
                class="flex-1 rounded border border-line bg-surface-0 px-2 py-1 font-mono text-xs outline-none focus:border-accent disabled:opacity-50"
              />
              <button
                type="button"
                class="rounded border border-line px-3 py-1 text-xs hover:border-accent disabled:opacity-50"
                :disabled="!jevAccountDirty || jevBusy || !!jev?.blocked"
                @click="saveJev()"
              >
                {{ $t("common.save") }}
              </button>
            </div>

            <label class="mb-1 mt-3 block text-xs text-ink-dim">
              {{ $t("settings.jev.tokenLabel") }}
            </label>
            <div class="flex items-center gap-2">
              <input
                v-model="jevTokenInput"
                type="password"
                spellcheck="false"
                autocomplete="off"
                :placeholder="
                  jev?.hasToken
                    ? $t('settings.jev.tokenPlaceholderSet')
                    : $t('settings.jev.tokenPlaceholder')
                "
                class="flex-1 rounded border border-line bg-surface-0 px-2 py-1 font-mono text-xs outline-none focus:border-accent"
              />
              <button
                type="button"
                class="rounded border border-line px-3 py-1 text-xs hover:border-accent disabled:opacity-50"
                :disabled="!jevTokenInput.trim() || jevBusy"
                @click="saveJevToken"
              >
                {{ $t("settings.jev.saveToken") }}
              </button>
              <button
                v-if="jev?.hasToken"
                type="button"
                class="rounded border border-line px-3 py-1 text-xs text-warn hover:border-warn disabled:opacity-50"
                :disabled="jevBusy"
                @click="clearJevToken"
              >
                {{ $t("settings.jev.clearToken") }}
              </button>
            </div>
            <p class="mt-1 text-xs text-ink-dim">{{ $t("settings.jev.tokenHint") }}</p>

            <div class="mt-3 flex items-center gap-2">
              <button
                type="button"
                class="rounded border border-line px-3 py-1 text-xs hover:border-accent disabled:opacity-50"
                :disabled="jevBusy || !jev?.hasToken || !jevAccountInput.trim()"
                @click="testJev"
              >
                {{ $t("settings.jev.test") }}
              </button>
              <span v-if="jevProbe" class="text-xs text-ink-dim">
                {{
                  $t("settings.jev.testResult", {
                    model: jevProbe.model,
                    ms: jevProbe.elapsedMs,
                    relevant: jevProbe.relevant ?? "-",
                    boilerplate: jevProbe.boilerplate ?? "-",
                  })
                }}
              </span>
            </div>

            <h4 class="mt-5 mb-1 text-xs font-semibold text-ink">{{ $t("settings.jev.pruneHeading") }}</h4>
            <div class="rounded border border-line bg-surface-0 p-3">
              <label class="flex items-start gap-2">
                <input
                  type="checkbox"
                  class="mt-0.5"
                  :checked="jev?.enabled ?? false"
                  :disabled="!jev?.canEnable || jevBusy"
                  @change="saveJev({ enabled: ($event.target as HTMLInputElement).checked })"
                />
                <span>
                  <span class="text-ink">{{ $t("settings.jev.enable") }}</span>
                  <span class="block text-ink-dim">{{ $t("settings.jev.enableNote") }}</span>
                </span>
              </label>
              <p v-if="jev && !jev.canEnable" class="mt-1 text-xs text-ink-dim">
                {{ $t("settings.jev.needsKeys") }}
              </p>
              <p v-else-if="jev" class="mt-1 text-xs" :class="jev.active ? 'text-run' : 'text-ink-dim'">
                {{ jev.active ? $t("settings.jev.activeYes") : $t("settings.jev.activeNo") }}
              </p>

              <label class="mb-1 mt-3 block text-xs text-ink-dim">
                {{ $t("settings.jev.thresholdLabel") }}
              </label>
              <select
                class="rounded border border-line bg-surface-1 px-2 py-1 text-xs outline-none focus:border-accent disabled:opacity-50"
                :value="jev?.threshold ?? 0.2"
                :disabled="jevBusy || !!jev?.blocked"
                @change="saveJev({ threshold: Number(($event.target as HTMLSelectElement).value) })"
              >
                <option v-for="level in JEV_THRESHOLDS" :key="level" :value="level">
                  {{ $t(jevThresholdKey(level)) }}
                </option>
              </select>
              <p class="mt-1 text-xs text-ink-dim">{{ $t("settings.jev.thresholdHint") }}</p>
            </div>

            <span v-if="jevNotice" class="mt-2 block text-xs text-ink-dim">{{ jevNotice }}</span>
            <p class="mt-4 text-xs text-ink-dim">{{ $t("settings.jev.privacy") }}</p>
            <p class="mt-1 text-xs text-ink-dim">{{ $t("settings.jev.deviceNote") }}</p>
          </template>

          <!-- 画像生成（Spec 76 D8）。読み込みは部品の onMounted — 開いただけでは外へ出ない。 -->
          <ImageGenSettingsPage v-else-if="page === 'imageGen'" />

          <!-- 次の候補（Spec 90）。村に保存するが、読み書きと注記は部品の中で閉じる。 -->
          <NextStepsSettings v-else-if="page === 'nextSteps'" />

          <template v-else-if="page === 'pricing'">
            <h3 class="mb-1 text-sm font-semibold">{{ $t("settings.pricing.title") }}</h3>
            <p class="mb-3 text-xs text-ink-dim">{{ $t("settings.pricing.lead") }}</p>

            <label class="mb-1 block text-xs text-ink-dim">
              {{ $t("settings.pricing.urlLabel") }}
            </label>
            <input
              v-model="pricingUrlInput"
              type="url"
              spellcheck="false"
              :placeholder="$t('settings.pricing.urlPlaceholder')"
              class="w-full rounded border border-line bg-surface-0 px-2 py-1 font-mono text-xs outline-none focus:border-accent"
            />
            <p class="mt-1 text-xs text-ink-dim">{{ $t("settings.pricing.urlHint") }}</p>
            <p v-if="pricingBlocked" class="mt-1 text-xs text-warn">
              {{ pricingBlocked }}
            </p>

            <div class="mt-3 flex items-center gap-2">
              <button
                type="button"
                class="rounded border border-line px-3 py-1 text-xs hover:border-accent disabled:opacity-50"
                :disabled="!pricingDirty || pricingSaving"
                @click="savePricingUrl"
              >
                {{ $t("common.save") }}
              </button>
              <span v-if="pricingNotice" class="text-xs text-ink-dim">{{ pricingNotice }}</span>
            </div>

            <p class="mt-4 text-xs text-ink-dim">{{ $t("settings.pricing.privacy") }}</p>
          </template>

          <template v-else-if="page === 'theme'">
            <h3 class="mb-1 text-xs font-semibold text-ink">
              {{ $t("settings.theme.heading") }}
            </h3>
            <p class="mb-3 text-ink-dim">{{ $t("settings.theme.intro") }}</p>

            <div class="space-y-2 rounded border border-line bg-surface-0 p-3">
              <label
                v-for="option in THEME_OPTIONS"
                :key="option"
                class="flex items-start gap-2"
              >
                <input v-model="settings.theme" type="radio" :value="option" class="mt-0.5" />
                <span>
                  <span class="text-ink">{{ $t(`settings.theme.${option}`) }}</span>
                  <span class="block text-ink-dim">
                    {{ $t(`settings.theme.${option}Note`) }}
                  </span>
                </span>
              </label>
            </div>
            <p class="mt-2 text-ink-dim">{{ $t("settings.theme.deviceNote") }}</p>
          </template>

          <!--
            ユーザーインターフェース > 会話の表示倍率（2026-09-09 利用者要望）。
            **選んだ瞬間に反映**（保存ボタン無し。テーマと同じ）— 大きさは見て決める
            ものなので、押すまで分からない形にすると選べない。
          -->
          <template v-else-if="page === 'chatZoom'">
            <h3 class="mb-1 text-xs font-semibold text-ink">
              {{ $t("settings.chatZoom.heading") }}
            </h3>
            <p class="mb-3 text-ink-dim">{{ $t("settings.chatZoom.intro") }}</p>

            <div class="flex items-center gap-2 rounded border border-line bg-surface-0 p-3">
              <label for="chat-zoom" class="text-ink">
                {{ $t("settings.chatZoom.label") }}
              </label>
              <select
                id="chat-zoom"
                v-model="settings.chatZoom"
                class="rounded border border-line bg-surface-1 px-2 py-1 text-ink"
              >
                <option v-for="step in CHAT_ZOOM_STEPS" :key="step" :value="step">
                  {{ formatChatZoom(step) }}
                </option>
              </select>
            </div>
            <p class="mt-2 text-ink-dim">{{ $t("settings.chatZoom.scopeNote") }}</p>
            <p class="mt-1 text-ink-dim">{{ $t("settings.chatZoom.costNote") }}</p>
            <p class="mt-1 text-ink-dim">{{ $t("settings.chatZoom.deviceNote") }}</p>
          </template>

          <!-- ユーザーインターフェース > 外部エディタ（2026-11-08。端末の棚 editor.json）。 -->
          <template v-else-if="page === 'editor'">
            <h3 class="mb-1 text-xs font-semibold text-ink">
              {{ $t("settings.editor.heading") }}
            </h3>
            <p class="mb-3 text-ink-dim">{{ $t("settings.editor.intro") }}</p>

            <div class="space-y-2 rounded border border-line bg-surface-0 p-3">
              <div class="flex items-center gap-2">
                <span class="text-ink-dim">{{ $t("settings.editor.presets") }}</span>
                <button
                  v-for="preset in EDITOR_PRESETS"
                  :key="preset.label"
                  class="rounded border border-line px-2 py-0.5 text-ink hover:border-accent hover:text-accent"
                  @click="applyEditorPreset(preset)"
                >
                  {{ preset.label }}
                </button>
              </div>
              <label class="block">
                <span class="mb-1 block text-ink">{{ $t("settings.editor.command") }}</span>
                <input
                  v-model="editorCommand"
                  class="w-full rounded border border-line bg-surface-1 px-2 py-1 font-mono text-ink"
                  :placeholder="$t('settings.editor.commandPlaceholder')"
                  spellcheck="false"
                />
              </label>
              <label class="block">
                <span class="mb-1 block text-ink">{{ $t("settings.editor.args") }}</span>
                <textarea
                  v-model="editorArgs"
                  rows="3"
                  class="w-full rounded border border-line bg-surface-1 px-2 py-1 font-mono text-ink"
                  spellcheck="false"
                />
              </label>
              <p class="text-ink-dim">{{ $t("settings.editor.argsHelp") }}</p>
              <div class="flex items-center gap-2">
                <button
                  class="rounded bg-accent px-3 py-1 text-surface-0 disabled:opacity-50"
                  :disabled="editorBusy"
                  @click="saveEditor"
                >
                  {{ $t("common.save") }}
                </button>
                <span v-if="editorNote" class="text-run">{{ editorNote }}</span>
                <span v-if="editorError" class="text-fail">{{ editorError }}</span>
              </div>
            </div>
            <p class="mt-2 text-ink-dim">{{ $t("settings.editor.safetyNote") }}</p>
            <p class="mt-1 text-ink-dim">{{ $t("settings.editor.deviceNote") }}</p>
          </template>

          <!--
            ユーザーインターフェース: 非表示にできるメッセージの一覧。
            **節を足せば項目が増える形**にしてあるが、機構としての切り替えは
            いまも線の削除 1 つだけ（settings_contract）。1 つ足すたびに
            「便利さと安全のどちらかを機械が決められない」の検討が要る。
          -->
          <template v-else-if="page === 'messages'">
            <h3 class="mb-1 text-xs font-semibold text-ink">
              {{ $t("settings.messages.heading") }}
            </h3>
            <p class="mb-3 text-ink-dim">{{ $t("settings.messages.intro") }}</p>

            <section class="space-y-2 rounded border border-line bg-surface-0 p-3">
              <h4 class="font-semibold text-ink">
                {{ $t("settings.messages.edgeDelete.heading") }}
              </h4>
              <p class="text-ink-dim">{{ $t("settings.messages.edgeDelete.intro") }}</p>
              <label class="flex items-center gap-2">
                <input v-model="settings.confirmEdgeDelete" type="checkbox" />
                <span>{{ $t("settings.messages.edgeDelete.checkbox") }}</span>
              </label>
              <p v-if="!settings.confirmEdgeDelete" class="pl-6 text-warn">
                {{ $t("settings.messages.edgeDelete.offWarning") }}
              </p>
            </section>

            <!--
              入退室の通知（2026-08-08）。**表示だけの設定**なので、
              intro でモデルへ届く量が変わらないことを言い切る。
            -->
            <section class="space-y-1.5">
              <h4 class="font-semibold text-ink">
                {{ $t("settings.messages.presence.heading") }}
              </h4>
              <p class="text-ink-dim">{{ $t("settings.messages.presence.intro") }}</p>
              <label class="flex items-center gap-2">
                <input v-model="settings.showPresenceNotices" type="checkbox" />
                <span>{{ $t("settings.messages.presence.checkbox") }}</span>
              </label>
              <p class="pl-6 text-ink-dim">
                {{ $t("settings.messages.presence.failureNote") }}
              </p>
            </section>

            <!--
              OS の通知（2026-12-07）。鳴る場面と載せるものを intro で言い切る — 既定 ON なので、
              ここを読まずに鳴った人が理由を探しに来る場所になる。規則は lib/osNotice.ts。
            -->
            <section class="space-y-1.5">
              <h4 class="font-semibold text-ink">
                {{ $t("settings.messages.osNotice.heading") }}
              </h4>
              <p class="text-ink-dim">{{ $t("settings.messages.osNotice.intro") }}</p>
              <label class="flex items-center gap-2">
                <input v-model="settings.osNotifications" type="checkbox" />
                <span>{{ $t("settings.messages.osNotice.checkbox") }}</span>
              </label>
            </section>
            <p class="mt-2 text-ink-dim">{{ $t("settings.messages.instantNote") }}</p>
          </template>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.menu-item {
  display: block;
  width: 100%;
  padding: 5px 12px;
  text-align: left;
  color: var(--color-ink-dim);
  background: transparent;
  border: none;
  cursor: pointer;
}
.menu-item:hover {
  color: var(--color-ink);
  background: color-mix(in oklab, currentColor 8%, transparent);
}
.menu-item.active {
  color: var(--color-ink);
  background: color-mix(in oklab, currentColor 12%, transparent);
  font-weight: 600;
}
</style>
