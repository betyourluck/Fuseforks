/**
 * 「止めて送る」（Spec 91 D3・`data_contract` の `hard_stop` 9）の、画面の側の規則。
 *
 * 処理中の相手へ、今のターンを止めてから発話を送る。ふつうの送信（Enter）は今までどおり
 * 今のターンへ差し込むか、次のターンとして待つ（Spec 84）。止めるのは、こちらを選んだときだけ。
 *
 * 部品は判定をここから引く — ボタンを出す条件とキーの意味が 2 か所でずれると、
 * 「ボタンは出ていないのに Mod+Enter で止まる」が作れる。
 */

/** 送り方。 */
export type SendMode = "send" | "stopAndSend";

/**
 * 「止めて送る」のボタンを出すか。送れる下書きがあり、宛先が処理中のときだけ。
 *
 * 処理中でない相手には出さない — 止めるものが無く、ふつうの送信と同じ結果になる
 * （選べない選択肢を並べない）。
 */
export function offersStopAndSend(state: { canSend: boolean; targetBusy: boolean }): boolean {
  return state.canSend && state.targetBusy;
}

/**
 * Mod+Enter（mac は Cmd、他は Ctrl）の意味。宛先が処理中なら止めて送り、処理中でなければ
 * ふつうの送信と同じ（コアの口も、処理中でない相手にはふつうの送信として働く）。
 */
export function modEnterMode(targetBusy: boolean): SendMode {
  return targetBusy ? "stopAndSend" : "send";
}
