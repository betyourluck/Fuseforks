/**
 * 会話バブル用の Markdown 描画。
 *
 * # 安全性の前提
 *
 * 入力は **LLM の出力**であり、信頼できないテキストとして扱う。
 * - `html: false` — 原文中の生 HTML はタグとして解釈せず、そのままテキストへ
 *   エスケープされる。サニタイザを後掛けするのではなく、HTML を解釈する経路を
 *   最初から持たない（DOMPurify を足す理由ごと消す）。
 * - リンク先は `lib/links.ts` の閉じた許容（http / https / mailto だけ描く）。
 *   markdown-it 既定の `validateLink` は `javascript:` 等を落とす除外リストで、
 *   カスタムスキームを通していた（2026-10-30 の監査 8）。
 *
 * # 改行の扱い
 *
 * `breaks: true` で単独の改行を `<br>` にする。従来の表示は
 * `whitespace-pre-wrap` で全改行が見えていたので、md 描画に切り替えても
 * 「改行したのに詰まった」という見た目の退行を起こさないため。
 */
import MarkdownIt from "markdown-it";
import type Token from "markdown-it/lib/token.mjs";

import { isRenderableLink } from "./links";
import { parsePathRef } from "./messagePath";
import { markdownEmphasis } from "./markdownEmphasis";
import { markdownMath } from "./markdownMath";

const md = new MarkdownIt({
  html: false,
  linkify: true,
  breaks: true,
});

// 日本語の中の太字（`持つ**「事業」**に`）を閉じる。
md.use(markdownEmphasis);

// 描くリンクは閉じた許容で決める（既定は除外リスト）。linkify が拾った素の URL も同じ門を通る。
// 落ちたリンクは `[text](url)` の文字のまま出る（黙って消えない）。
// **パスの形をした行き先**（`[foo](src/foo.ts:42)`）も通すが、`<a>` にはしない — 下の
// `path_links` が `<span data-path>` へ置き換える（webview の中で相対 URL へ遷移させない）。
md.validateLink = (url) => isRenderableLink(url) || parsePathRef(url) !== null;

/**
 * ファイルの位置の印（2026-11-08）。バッククォートの中のパスと、パスの形をしたリンクの行き先に
 * `data-path`（発話に書かれた文字列そのもの）を付ける。押したときの解決と動作は描く側
 * （`ChatPanel` / `BlackboardPane` の `onMarkdownClick`）が持ち、ここは形だけを見る（`lib/messagePath.ts`）。
 */
const defaultCodeInline =
  md.renderer.rules.code_inline ??
  ((tokens, idx, options, _env, self) => self.renderToken(tokens, idx, options));
md.renderer.rules.code_inline = (tokens, idx, options, env, self) => {
  const content = tokens[idx].content;
  if (parsePathRef(content) !== null) tokens[idx].attrSet("data-path", content);
  return defaultCodeInline(tokens, idx, options, env, self);
};

md.core.ruler.push("path_links", (state) => {
  for (const block of state.tokens) {
    if (block.type !== "inline" || !block.children) continue;
    const opened: boolean[] = [];
    for (const token of block.children) {
      if (token.type === "link_open") {
        const href = token.attrGet("href") ?? "";
        const isPath = !isRenderableLink(href) && parsePathRef(href) !== null;
        opened.push(isPath);
        if (isPath) {
          token.type = "path_open";
          token.tag = "span";
          token.attrs = [
            ["class", "md-path"],
            ["data-path", href],
          ];
        }
      } else if (token.type === "link_close") {
        if (opened.pop()) {
          token.type = "path_close";
          token.tag = "span";
        }
      }
    }
  }
});

/**
 * **表のセルの `<br>` は改行にする**（2026-11-15 利用者要望）。表のセルは 1 行しか書けないので、
 * LLM はセルの中の改行を `<br>` で書く。`html: false` のままだと文字の `<br>` が見えていた。
 *
 * - **HTML を解釈する経路は開けない。** 文字列 `<br>` / `<br/>` / `<br />`（大文字小文字不問）だけを
 *   markdown-it の改行（`hardbreak`）の印へ置き換える。他のタグは今までどおり文字のまま
 * - **効くのは表のセルの中だけ。** 地の文では `breaks: true` が改行をそのまま描くので要らず、
 *   「`<br>` タグを使う」のような説明文を書き換えない
 * - **書いた形のまま残したい `<br>` は残る。** バッククォートの中は `code_inline` で文字の印を持たず、
 *   `\<br>` と `&lt;br&gt;` は `text_special` に割れているので、それらを畳む `text_join` より前に走らせる
 */
const BR_TAG = /<br\s*\/?>/i;

md.core.ruler.before("text_join", "table_cell_breaks", (state) => {
  state.tokens.forEach((block, index) => {
    if (block.type !== "inline" || !block.children) return;
    const opener = state.tokens[index - 1]?.type;
    if (opener !== "td_open" && opener !== "th_open") return;

    const children: typeof block.children = [];
    for (const token of block.children) {
      if (token.type !== "text" || !BR_TAG.test(token.content)) {
        children.push(token);
        continue;
      }
      // `split` は g フラグが無くても全部の一致で割る（`test` が lastIndex を持ち越さないよう g は付けない）。
      token.content.split(BR_TAG).forEach((piece, i) => {
        if (i > 0) {
          const br = new state.Token("hardbreak", "br", 0);
          br.level = token.level;
          children.push(br);
        }
        if (piece !== "") {
          const text = new state.Token("text", "", 0);
          text.content = piece;
          text.level = token.level;
          children.push(text);
        }
      });
    }
    block.children = children;
  });
});

// **画像は展開しない**（2026-10-30 の監査）。`![](https://…)` を `<img>` にすると、描画した
// 瞬間に WebView がその URL へ GET を出す — 利用者のクリックなしに、本文へ混ぜた文字列が
// 外へ届く経路になる（web 検索・URL 取得・MCP の fetch で読んだページからの注入が入口）。
// 添付の画像は `blob:` の別経路で描くので、ここを切っても失うものは無い。
// 画像記法は `![alt](url)` のテキストのまま出る。
md.disable("image");

// リンクは新しいウィンドウ扱いにする。Tauri の webview 内でそのまま遷移すると
// アプリ画面ごとリンク先に置き換わって戻れなくなる。実際に外部ブラウザで開く
// 処理は ChatPanel 側のクリックハンドラ（plugin-opener）が担い、この属性は
// 「webview 内では遷移しない」ことの保険になる。
const defaultLinkOpen =
  md.renderer.rules.link_open ??
  ((tokens, idx, options, _env, self) => self.renderToken(tokens, idx, options));
md.renderer.rules.link_open = (tokens, idx, options, env, self) => {
  tokens[idx].attrSet("target", "_blank");
  tokens[idx].attrSet("rel", "noopener noreferrer");
  return defaultLinkOpen(tokens, idx, options, env, self);
};

/**
 * 描画の選択肢。`env` として markdown-it へ渡す（描画規則が読む）。
 */
export interface RenderOptions {
  /**
   * コードブロックの右上に置く「コードをコピー」ボタンのラベル（2026-10-15 利用者要望）。
   * **省く（既定）とボタンは生えず、出力は従来どおり**。ボタンを押したときの動作は
   * 描く側（ChatPanel の `onMarkdownClick`）が `data-code-copy` で受ける —
   * ここは純関数なので、クリップボードにも i18n にも触らない（ラベルは呼び手が訳して渡す）。
   */
  codeCopyLabel?: string;
}

/** `data-code-copy` の在る `<button>` を 1 本組む。ラベルはエスケープして属性へ。 */
function codeCopyButton(label: string): string {
  const escaped = md.utils.escapeHtml(label);
  return `<button type="button" class="code-copy" data-code-copy aria-label="${escaped}" title="${escaped}">⧉</button>`;
}

/**
 * フェンスコード（```）とインデントコードを `<div class="code-block">` で包み、ラベルが
 * 渡されたときだけボタンを添える。**`<pre>` 自体は既定の描画のまま** — 包むだけなので、
 * ラベル無しでは出力が 1 バイトも変わらない（`markdown.test.ts` の既存の期待がそのまま効く）。
 */
for (const rule of ["fence", "code_block"] as const) {
  const defaultRule =
    md.renderer.rules[rule] ??
    ((tokens, idx, options, _env, self) => self.renderToken(tokens, idx, options));
  md.renderer.rules[rule] = (tokens, idx, options, env, self) => {
    const html = defaultRule(tokens, idx, options, env, self);
    const label = (env as RenderOptions | undefined)?.codeCopyLabel;
    if (!label) return html;
    return `<div class="code-block">${html}${codeCopyButton(label)}</div>`;
  };
}

// 数式（2026-10-24）。**コピーボタンの包み込みより後に組み込む** — ```math のフェンスは
// 数式の規則が先に受けてコードブロックにせず、それ以外のフェンスだけを上の包み込みへ渡す
// （順を逆にすると KaTeX の出力が `.code-block` に包まれてボタンが生える）。
md.use(markdownMath);

/**
 * Markdown を HTML 文字列へ描画する。戻り値は `v-html` で挿す前提。
 * 入力が Markdown として不成立でも例外にはならない（プレーンテキストとして出る）。
 */
export function renderMarkdown(source: string, options: RenderOptions = {}): string {
  return md.render(source, options);
}

/**
 * Markdown の本文から記号を除いた平文を取り出す（2026-12-07 — OS の通知に答えの先頭を載せるため）。
 *
 * **描画と同じ解析器を通す**（正規表現で記号を消さない）。見出し・強調・リスト・引用・表・リンクの
 * 記号は解析の結果として落ち、文字どおりに書かれた記号（`\*` のエスケープ・コードの中身・数式の TeX）は
 * 本文として残る。リンクは表示の文字だけ、画像は代替テキストだけを残す。塊の境目と改行は空白にして、
 * 連続する空白は 1 つに畳む。
 */
export function markdownToPlainText(source: string): string {
  const out: string[] = [];
  collectPlainText(md.parse(source, {}), out);
  return out.join("").replace(/\s+/g, " ").trim();
}

function collectPlainText(tokens: Token[], out: string[]): void {
  for (const token of tokens) {
    switch (token.type) {
      case "inline":
      case "image":
        if (token.children) collectPlainText(token.children, out);
        break;
      case "text":
      case "code_inline":
      case "math":
        out.push(token.content);
        break;
      case "fence":
      case "code_block":
      case "math_block":
        out.push(" ", token.content, " ");
        break;
      case "softbreak":
      case "hardbreak":
        out.push(" ");
        break;
      default:
        // 段落・見出し・リストの項目・表のセルの閉じ。塊どうしが続けて読めないように空白を挟む。
        if (token.block && token.nesting === -1) out.push(" ");
    }
  }
}

/** 描画結果のキャッシュ上限。会話ログの上限（コア側 5,000 件）と同程度に持つ。 */
const CACHE_LIMIT = 5000;

interface CacheEntry {
  /** 描いたときのラベル。違えば描き直す（言語を切り替えた直後の 1 回だけ）。 */
  codeCopyLabel: string | undefined;
  html: string;
}

const cache = new Map<string, CacheEntry>();

/**
 * メッセージ ID をキーに描画結果を記憶する版。
 *
 * 発話は一度記録されたら不変なので、ID キャッシュは安全。バブルは
 * リアクティブ更新のたびに再描画されるため、素で `render` を呼ぶと
 * 新着 1 件のたびに全履歴を parse し直すことになる。
 * 選択肢（ボタンのラベル）はキャッシュの一部 — 一致しない古い描画は捨てる。
 */
export function renderMarkdownCached(
  id: string,
  source: string,
  options: RenderOptions = {},
): string {
  const hit = cache.get(id);
  if (hit !== undefined && hit.codeCopyLabel === options.codeCopyLabel) return hit.html;

  const rendered = renderMarkdown(source, options);
  if (hit === undefined && cache.size >= CACHE_LIMIT) {
    // 挿入順の先頭 = 最も古い描画から捨てる。
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
  cache.set(id, { codeCopyLabel: options.codeCopyLabel, html: rendered });
  return rendered;
}
