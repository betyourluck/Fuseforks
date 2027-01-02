**English** | [日本語](README_jp.md)

# Running a village in a container

A reference setup for running a village that you built and stabilised in the GUI inside a Docker
container, without the GUI (Spec 65). **The GUI is where you design and stabilise; the container is
where a stable flow runs.** You always change the village's settings on the GUI side.

> This setup is not a distributed product. The image is not published and `fuseforks-cli` is not
> shipped. You build both from the source in this repository.

## Where things live

| Host folder | Container | Contents |
|---|---|---|
| `deploy/village/` | `/data` | The copy of the village made by `bake`. Conversations, `Memory.md` and logs accumulate here |
| `deploy/work/` | `/work` | The **parent** of the work folders. Clone repositories underneath it |
| `deploy/.env` | Environment | Time zone and secrets (`FUSEFORKS_SECRET_*`) |

None of the three go into git (`.gitignore`). The image holds no village, so one image can run any number of villages.

## Steps

### 1. Build `fuseforks-cli` (on the GUI machine)

```powershell
cargo build -p fuseforks-cli --release
```

`bake` reads the GUI's village and writes a copy with its paths rewritten. **Run it on the GUI machine**
(it takes the village lock and reads the source machine's time zone).

### 2. Close the GUI and `bake`

```powershell
target\release\fuseforks-cli.exe bake --data-dir "$env:APPDATA\jp.outcasts.fuseforks" --out deploy\village --map "D:\Github=/work" --env-out deploy\.env
```

- `--map <from>=<to>` rewrites exactly three fields: work folders, `rag` declarations and the `cwd` of
  pre-checks. The longest prefix wins. If any absolute path is left unmapped, nothing is written and it exits 3
- A plaintext key in the `headers` of an `mcp.json` stops it with 10. Rewrite it as
  `Authorization: Bearer ${secret:NAME}` (the value goes in `.env` as `FUSEFORKS_SECRET_MCP_NAME`)
- Windows paths left in the text of `Soul.md` or a skill's `SKILL.md` or in `run.json`'s allowed commands are
  named as warnings (the copy is still written)
- What was written is printed. You need `sourceTimeZone` from `deploy/village/bake.json` in the next steps

### 3. Prepare the work folders

```bash
git clone <repository> deploy/work/<name>
```

Match the folder name to the target of `--map` (for example `/work/mathlab`). **Do not put a repository
directly at `/work`**: when a file is deleted, the trash is created at the top of the mount
(`/work/.Trash-10001`), so mounting a repository makes it show up in `git status`. The trash is never emptied automatically.

Results travel back through the work folder: servants push with `git` via `run`. Neither `bake` nor compose copies work folders.

### 4. Check `.env`

`--env-out` in step 2 has written the keys the village needs **from the GUI's credential store** into `deploy/.env`
(Spec 66). **The values are plain text** — do not commit or share the file (it is in `.gitignore`).

- It writes the keys of the templates servants use, the `${secret:NAME}` of enabled http MCP servers, the Jev key (only when
  pruning or judges are on), plus `TZ` (the `sourceTimeZone` in `bake.json`) and **a door key newly made for the container**
  (separate from the GUI's door key)
- **Lines marked `# … # bake:` are gaps for keys that could not be written**; the reason is at the end of the line
  - "not in the credential store" — register the key in the GUI and run `bake --update --env-out` again, or write that line by hand
  - "characters `.env` cannot hold" — the value contains `'`, `\` or a newline. Write just that line by hand
- To expose the door, add `FUSEFORKS_DOMAIN` by hand (`--env-out` does not write it)
- On macOS the keychain may ask for permission once per key (`fuseforks-cli` is a different executable from the GUI)

You can also write it by hand without `--env-out` (`cp deploy/.env.example deploy/.env`). Name each secret after its template
ID in upper case (`claude_sonnet` → `FUSEFORKS_SECRET_CLAUDE_SONNET`). After copying, `bake --env-out deploy/.env --update`
fills the example lines marked `# bake:` with the names your village uses, from the credential store (lines it does not use stay empty).

### 5. Check before starting

```bash
cd deploy
docker compose build
docker compose run --rm fuseforks check --for serve --data-dir /data --start batch --secrets env
```

`check` only inspects; it does not open the village. Rejections exit 3, each with a one-line fix. The usual ones:

| Code | Fix |
|---|---|
| `SECRET_MISSING` | Add the variable it names to `.env` |
| `WORK_DIR_MISSING` | Clone into `deploy/work/` (step 3) |
| `PLAN_REVIEW_WAITS` | Turn off "Review before dispatching (plan review)" for that servant in the GUI, or add `--bypass-plan-review` to `command` (nobody approves headless). A servant with "Allow splitting work" unchecked is not reported |
| `TIMEZONE_MISMATCH` | Set `TZ` in `.env` to `sourceTimeZone` |
| `MCP_COMMAND_NOT_FOUND` | stdio MCP servers are not in the image. Use a remote MCP server (`type: "http"`) or add it to a derived image |
| `RUN_COMMAND_NOT_FOUND` | An allowed command is not in the image. Add it to a derived image |

### 6. Start

```bash
docker compose up -d
docker compose logs -f
```

Servants with "batch start" turned on are started (`--start batch`). Schedules fire inside the container.

## When you change the village (re-`bake`)

After editing `Soul.md`, skills or settings in the GUI, rebuild the copy.

```powershell
docker compose -f deploy\compose.yaml stop
target\release\fuseforks-cli.exe bake --data-dir "$env:APPDATA\jp.outcasts.fuseforks" --out deploy\village --update --env-out deploy\.env
docker compose -f deploy\compose.yaml up -d
```

- **Always stop the container before `--update`.** `bake --update` takes the copy's lock, but **on Docker
  Desktop the lock does not cross a bind mount between Windows and the container** (measured: with the
  container holding the village, a Windows process opened the same village too; not checked on a Linux
  server). Whether or not the lock holds, rebuilding without stopping replaces files underneath a running village
- Only design files are replaced (`world.json`, the ordinance, `Soul.md`, `skills/`, `mcp.json`, …).
  **Conversations, `Memory.md`, consumed schedule records and pending command approvals stay as the container left them**
- **Goals** (`goals.json`): the objective, owner, ceiling, deadline and completion check come from the GUI; the status,
  running total and pending proposal stay as the container left them. Notes (`goals/<id>.md`) are copied only on the
  first `bake`. **The container has no screen to approve a proposal** — an owner's proposal stays in the copy's
  `goals.json` and does not become a schedule. A schedule whose goal is missing is reported as `GOAL_MISSING` and does not fire
- **Suggested goals** (put forward by a servant, not yet approved) are not copied. A re-`bake` keeps whatever suggestions are in
  the container's `goals.json`. Servants make no new suggestions in a container, even with "Allow goal suggestions" on
- Lines that "auto-approve and allow" added to `run.json`'s `allow` inside the container disappear on re-`bake`
  (the GUI owns `allow`). They are named on stderr; copy them into the GUI's village if you want to keep them
- `--update --env-out` **does not rewrite lines already in `.env`**. It only adds missing names and fills a gap line once its value is available.
  These are only reported (by name): a key whose value differs from the store (`ENV_VALUE_DIFFERS`) / a key the village no longer
  needs (`ENV_UNUSED` — delete it by hand if you don't need it) / a different `TZ` (`ENV_TZ_DIFFERS`). The door key is never regenerated
- Omitting `--map` reuses the previous mappings

## Exposing the door (optional)

Only when something outside should send requests to the village over MCP, add Caddy on top.

```bash
# put FUSEFORKS_DOMAIN and FUSEFORKS_SECRET_DOOR_TOKEN in .env
cd deploy
docker compose -f compose.yaml -f compose.door.yaml up -d
```

- Caddy's configuration is `deploy/Caddyfile` (the domain comes from `.env`). Edit it to change how certificates are obtained
- The door stays bound to `127.0.0.1:39641`; Caddy reaches it from the same network namespace and terminates TLS
- The door checks the key (`Authorization: Bearer <FUSEFORKS_SECRET_DOOR_TOKEN>`). Caddy is given no secrets
- **There is no request limit.** Each external request runs with a fresh budget (`tokenBudget`), so a leaked key
  costs "one request's ceiling × the number of requests". Add rate limiting to Caddy if you need it
- Give the caller a timeout longer than the village's delegation wait (600 seconds by default)

## Things to know

- **Stopping**: `docker compose stop` (or `down`). `stop_grace_period: 40s` waits for in-flight turns before closing.
  With Docker's default of 10 seconds a turn is cut by SIGKILL and its spend record (the `turn:` line) is lost
- **Bind mounts on Linux** keep the host's owner, so let the image user (UID 10001) write:
  ```bash
  sudo chown -R 10001:10001 deploy/village deploy/work
  ```
  If it cannot write, startup fails with 5. Running `docker compose up` before `bake` makes Docker create
  `deploy/village` owned by root, so the order is `bake`, then `up`
- **Same name, different program**: the image's Debian ships `sg` (run as another group). In a village that
  allows ast-grep's `sg`, `check` reports it as present but the other program runs. Build a derived image with
  ast-grep and allow it under the name `ast-grep`
- **Adding tools**: add `lake`, `node` and the like in an image derived from this one
  ```dockerfile
  FROM fuseforks:local
  USER root
  RUN apt-get update && apt-get install -y --no-install-recommends nodejs && rm -rf /var/lib/apt/lists/*
  USER 10001
  ```
- **Version number**: `.git` is not sent to the image build, so pass the version as a build argument.
  Without it `fuseforks-cli --version` reports `0.0.0`
  ```bash
  FUSEFORKS_CLI_VERSION="$(git describe --tags --abbrev=0 | sed 's/^v//')+g$(git rev-parse --short HEAD)" docker compose build
  ```
- **Do not run two copies of the same village** in two containers. Pre-check approvals are tied to the village ID,
  so every copy claims to be the same village
- The container sends data to the same places as the GUI (LLMs, MCP servers, Jev, the price table). Running in a
  container sends nothing new
