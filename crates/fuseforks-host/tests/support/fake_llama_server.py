"""llama-server の代わり（Spec 86 P1 の結合テスト専用）。

`llama-server` と同じ引数（`-m <file> --host 127.0.0.1 --port N ...`）を受け、
- 受け取った環境変数の名前を `<model>.env.json` へ、引数を `<model>.args.json` へ書く
- モデルのファイルの中身で振る舞いを変える:
  - `ok` — 普通に起動する
  - `libgomp` — `llama-server` が共有ライブラリを読めないときと同じ 1 行を標準エラーへ出して終わる
  - `bind-once` — 1 回目だけ「couldn't bind」を出して終わる（印のファイルで 2 回目を見分ける）
  - `port-taken` / `port-taken-open` — 1 回目だけ、同じポートをほかのプログラムに取られた形。そのポートでは**相手**が
    答え（`/health` は 200。前者は別の鍵を求め、後者は鍵が無くても何にでも 200 を返す）、少し後に自分が
    「couldn't bind」を出して終わる（`failures.md` #166）
  - `never-ready` — `/health` に 503 を返し続ける
  - `gpu-crash` — `--device none` が無ければ準備の前に終わる（ドライバーとの相性・GPU のメモリ不足の形）
  - `broken` — どの装置でも準備の前に終わる（モデルのファイルが壊れている形）
  - `partial` / `no-gpu` — 一部の層だけ GPU に載った / GPU が無いときの起動のログを出す（行は本物から写した）
- 起動した順に引数を `<model>.starts` へ 1 行ずつ足す（何回・どの装置で起こしたか）
- `/health` は鍵なしで 200、それ以外は `Authorization: Bearer <LLAMA_API_KEY>` が無ければ 401（P0 実測と同じ）
"""
import http.server
import json
import os
import socketserver
import sys
import threading
import time

args = sys.argv[1:]
model = args[args.index("-m") + 1]
port = int(args[args.index("--port") + 1])
mode = open(model, encoding="utf-8").read().strip()

with open(model + ".env.json", "w", encoding="utf-8") as f:
    json.dump(sorted(os.environ.keys()), f)
with open(model + ".args.json", "w", encoding="utf-8") as f:
    json.dump(args, f)

with open(model + ".starts", "a", encoding="utf-8") as f:
    f.write(json.dumps(args) + "\n")

on_gpu = "--device" not in args
if mode == "broken" or (mode == "gpu-crash" and on_gpu):
    sys.stderr.write("ggml_vulkan: Device memory allocation of size 1 failed.\n")
    sys.exit(1)
if mode in ("partial", "no-gpu"):
    # GPU が無いときも、本物は「全部載った」と書く。
    layers = "28/37" if mode == "partial" and on_gpu else "37/37"
    sys.stderr.write(f"0.00.848.363 I load_tensors: offloaded {layers} layers to GPU\n"
                     "0.00.900.000 I llama_kv_cache:        CPU KV buffer size =   238.00 MiB\n")
if mode == "partial" and on_gpu:
    sys.stderr.write("0.01.939.858 I llama_kv_cache:    Vulkan0 KV buffer size =  1792.00 MiB\n")

if mode == "libgomp":
    sys.stderr.write("./llama-server: error while loading shared libraries: libgomp.so.1: "
                     "cannot open shared object file: No such file or directory\n")
    sys.exit(127)

if mode == "bind-once":
    marker = model + ".bound"
    if not os.path.exists(marker):
        open(marker, "w").close()
        sys.stderr.write("0.00.1 E srv start: couldn't bind HTTP server socket, hostname: 127.0.0.1, "
                         f"port: {port}\n")
        sys.exit(1)

KEY = os.environ.get("LLAMA_API_KEY", "")
OPEN = False
if mode in ("port-taken", "port-taken-open"):
    marker = model + ".taken"
    if not os.path.exists(marker):
        open(marker, "w").close()
        KEY = "somebody-else"
        OPEN = mode == "port-taken-open"

        def lose_the_port():
            time.sleep(1.0)
            sys.stderr.write("0.00.1 E srv start: couldn't bind HTTP server socket, hostname: 127.0.0.1, "
                             f"port: {port}\n")
            sys.stderr.flush()
            os._exit(1)

        threading.Thread(target=lose_the_port, daemon=True).start()


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def _send(self, code, body):
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def _authorized(self):
        return OPEN or KEY and self.headers.get("Authorization", "") == f"Bearer {KEY}"

    def do_GET(self):
        if self.path == "/health":
            if mode == "never-ready":
                self._send(503, {"error": "loading"})
            else:
                self._send(200, {"status": "ok"})
            return
        if not self._authorized():
            self._send(401, {"error": {"message": "Invalid API Key"}})
            return
        if self.path == "/quit":
            # 落ちた形を作る（テストがプロセスの外から終わらせる代わり）。
            self._send(200, {"bye": True})
            self.wfile.flush()
            os._exit(3)
        self._send(200, {"data": [{"id": "fake", "meta": {"n_ctx_train": 40960}}]})

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        self.rfile.read(length)
        if not self._authorized():
            self._send(401, {"error": {"message": "Invalid API Key"}})
            return
        self._send(200, {
            "id": "x", "object": "chat.completion",
            "choices": [{"index": 0, "message": {"role": "assistant", "content": "偽のサーバーの答え"},
                         "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 5, "completion_tokens": 3, "total_tokens": 8},
        })


class Server(http.server.HTTPServer):
    """`HTTPServer.server_bind` は待ち受けの前に `socket.getfqdn("127.0.0.1")` で名前を逆引きする。macOS の
    CI ではこれが 30 秒を超えて「準備ができなかった」になった（v0.9.0 の 1 度目のタグ）。逆引きだけを省く。"""

    def server_bind(self):
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]


sys.stderr.write(f"listening on http://localhost:{port}\n")
sys.stderr.flush()
Server(("127.0.0.1", port), Handler).serve_forever()
