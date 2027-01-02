# Privacy Policy — Outcasts Fuseforks

**Last updated: 2026-12-28**

日本語版: [PRIVACY.md](PRIVACY.md)

---

## Summary

**The developer of Outcasts Fuseforks (the "app") collects no information from users.**

- The app has **no developer-operated server**, with one exception: the **model price table**
  is fetched, by default, from a static file the developer publishes on GitHub (see below).
- It performs **no usage measurement, analytics, or crash reporting**. No such mechanism is built in.
- There is **no account registration**.
- It performs **no update check** (it contacts nothing on startup).
- All data you create is stored **entirely on your own device**.

The app communicates externally with **two kinds of destination**: the ones **you configure
yourself**, and the **model price table** (for an MCP server you chose to authorize with OAuth, this includes the
authorization server that MCP server names; see 4-3). **There are two exceptions:**

- **Web fetching** (see 4-6) — when you turn it on for an agent, the app itself goes to web pages that agent's
  model chooses. It is off by default
- **Downloading local models** (see 4-7) — only when you press a download button, the app fetches files from
  Hugging Face and GitHub

**About the price-table fetch** (used to fill in per-model rates on screen):

- It happens **only when you press the "fetch" button**. There is **no fetch on startup,
  no fetch when a screen opens, and no periodic check**.
- The default source is a **static file the developer publishes on GitHub**. You can
  **change it, or clear it, from the system settings screen**; cleared, this request never
  happens at all (rates can also be typed in by hand).
- The request is an **HTTP GET only**. It carries **no village data, no conversation, and no
  model names**. The host (GitHub) sees only that the file was requested, plus the
  originating IP address.

---

## 1. Information the developer receives

**None.**

The app runs entirely on your device. The developer receives no information,
including whether you use the app at all.

---

## 2. Information stored on your device

The app stores the following in your device's application data area. None of it
is transmitted anywhere.

### Workspace

| Location | Contents |
|---|---|
| `world.json` | Agent definitions, model connection settings (**excluding credentials**), roles, layout |
| `sessions.redb` | Conversation history |
| `Ordinance.md` | Shared rules you wrote |
| `schedules.json` | Time-triggered request settings |
| `goals.json` | Goal settings and state — the objective, the owner agent, the running token total and ceiling, the deadline, the command that checks completion, and a proposal waiting for approval. Goals suggested by an agent (name, objective, finish condition, deadline, and first request) are also kept here until you approve or reject them or a new suggestion replaces them |
| `goals/<id>.md` | Notes per goal (written by the owner agent; you can also edit them in the app) |
| `mcp.json` | Declarations of MCP servers to connect to |
| `agents/<id>/` | Per-agent persona, memory, icon, and the list of commands you allowed |
| `skills/<name>/` | Skills you created or imported (procedure text and accompanying files) |
| `judges/<id>/judge.toml` | The questions and rules you wrote for a judge (see 4-4) |
| `user/icon.webp`, `external/icon.webp` | Icons you set (only if set) |
| `attachments/*` | Images, audio, video, and PDFs attached to conversations, and copies of images agents generated (see 4-5) (**auto-deleted after 30 days or 500MB total**; re-sending one restarts its clock) |
| `exports/*.jsonl` | Conversations you explicitly exported |
| `village_id` | A random value identifying this configuration set (it does not identify your device or you) |
| `fuseforks.log` | Diagnostic log (see section 6) |
| `.fuseforks.lock` | A marker so that two processes never open the same configuration set at once (**empty**) |

### Per-device settings (outside the workspace)

| Location | Contents |
|---|---|
| `mcp_server.json` | Enable/disable, port, and access token for the local intake feature described below |
| `probe_approvals.json` | Record of which schedule pre-check and acceptance commands, and goal completion-check commands, you allowed to run on this device |
| `pricing.json` | The URL the price table is fetched from |
| `jev.json` | Jev settings (see 4-4) — enable/disable, account ID, and strength for tool-result pruning |
| `image_gen.json` | Image-generation settings (see 4-5) — the chosen provider, each provider's model, URL and timeout, the default aspect ratio and resolution (no API keys) |
| `startup.json` | Startup and exit settings — whether closing hides the app in the tray, and whether it batch-starts servants on launch (both off by default) |
| `editor.json` | The external editor's command and argument template (used by "Open in editor" on a file location in the conversation or on the blackboard; empty by default) |
| `local_llm/` | Only if you use local models (see 4-7) — the models and the inference server (llama.cpp) you downloaded, the list of installed models, whether to use the GPU, and the inference server's log `server.log` (see 6). On Windows, unlike the other settings, this sits under `%LOCALAPPDATA%`, which is not synced |

**These live outside the village (workspace).** Handing your village to someone else
never puts their copy in a state where it talks to a destination they do not know about.

### Outside the app (OS registration)

Only when you turn on "Launch Fuseforks when you sign in" does the app write to the OS's launch-at-sign-in
registration (**off by default**). It contains only the path to this app's executable and the argument `--autostart`,
and nothing is sent anywhere.

| OS | Written to |
|---|---|
| Windows | Registry value `fuseforks` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (current user only) |
| macOS | `~/Library/LaunchAgents/fuseforks.plist` |
| Linux | `~/.config/autostart/fuseforks.desktop` |

---

## 3. How credentials (API keys) are handled

**API keys are never written to configuration files.**

Keys you enter are stored in your **operating system's credential store**:

- Windows: Credential Manager
- macOS: Keychain
- Linux: freedesktop Secret Service

The service name used for storage is `jp.outcasts.fuseforks`. Besides model API keys,
this is also where the Cloudflare API token for Jev (see 4-4; shared by tool-result pruning and judges), the API key
for each image-generation provider (see 4-5; kept separately from model API keys), and the
values that MCP server headers reference as `${secret:NAME}` (see 4-3) are kept.
The records for MCP servers connected with OAuth authorization (see 4-3) are kept here too — per server, the
authorization server's identifier, the refresh token, the authorized scopes and when it was received; per authorization
server, the client ID and redirect URL it was registered with. **Access tokens are not stored; they live only in the app's
memory** and are gone when the app exits.
**None of them can be shown back on screen** — the screen only shows whether a key is stored. The single exception is
`fuseforks-cli bake --env-out`, run without the GUI: **only when you pass it explicitly**, it writes keys to a plain-text
file for use in a container (see "When running in a container" below).

The app's configuration files (such as `world.json`) **have no field capable of
holding a key**. Because those files are stored in plain text, the place where a
secret could be written was removed from the structure itself.

Credentials are also never written to the diagnostic log.

Local models (see 4-7) have no API key of yours. To make it harder for other programs to use the inference server the
app starts, the app creates a throwaway key each time it starts that server. The key exists **only in the memory of the app
and the inference server**; it is saved neither to a file nor to the credential store.

### When running without the GUI (`fuseforks-cli`)

The `fuseforks-cli` executable, which you build from source, **sends the same things as the GUI**.
It opens the same configuration set through the same machinery, so no destination is added.

`fuseforks-cli` can also **read API keys from environment variables** instead of the operating system's
credential store (`--secrets env`, for containers and other places without a credential store; the default is
the credential store). If you choose this, **the keys sit in the process environment and the credential store's
protection does not apply** (other programs running as the same user, or tools that record the environment, may
be able to read them). **Which place to use is the choice of whoever runs it.** The app only reads environment
variables and never writes to them. The GUI always uses the credential store only.
MCP servers connected with OAuth authorization work only with the credential store. With environment variables the
pre-start check stops (the refresh token is replaced on every refresh and cannot be written back to an environment
variable).

### When running in a container (`fuseforks-cli bake`)

If you use `bake`, which makes a copy of a GUI village to run in a container, **the copy of the village (including
the conversations and memory that build up in the container) and the secrets passed as environment variables sit on
the host of whoever runs the container**. The app does not send that copy or those secrets anywhere, and running in a
container sends the same things as the GUI.

`bake` **stops without making a copy** if an MCP server header contains what looks like a key in plain text (the copy
flows into volumes and backups). Rewriting it as a `${secret:NAME}` reference lets it through. If you pass
`--allow-plaintext-headers` instead, the value goes into the copy in plain text. Whether a value looks like a key is
guessed from the header's name; there is no guarantee that every secret is recognised.

Only when you add `--env-out <file>` to `bake`, the keys in the credential store that the village uses (the API keys of the
models in use, the values MCP server headers reference, the Jev API token, and the selected image-generation provider's API
key) are **written in plain text to an `.env`
file** for passing to the container. Without the option nothing is written. The file stays on your machine; the app does not
send it anywhere. **Handling that file (not sharing it, not committing it to a repository, deleting it when no longer needed)
is your responsibility.** Values are never displayed on screen or on standard output. OAuth authorization records are
not written out.

---

## 4. Information sent to third parties

The app communicates **only with destinations you configure**. You decide both
where data goes and what goes there. **The one exception: for an agent with web fetching on (see 4-6), that
agent's model chooses the URL** (whether to turn it on is your decision). **For local model downloads (see 4-7) the
destinations are fixed by the app**, and you decide whether to press the button.

### 4-1. AI model providers

When you register a model, the following is sent to that provider:

- The requests you type
- Conversation history (a recent window)
- Rules, personas, and memory text you wrote
- A goal's objective and notes (to the owner agent's model, when a schedule bound to that goal fires)
- The name of a suggested goal (to the model of the agent that suggested it, while it waits for approval and once after you approve or reject it)
- Skill names and descriptions (only skills chosen for that agent). A skill's body and accompanying files
  are sent when the agent reads them, or when you attach the skill to a request with `/name` in the input box
- Results of tools the agent ran (which may include file contents and search results)
- Images, audio, video, and PDFs attached to conversations
- Images an MCP server returned as a tool result (including images of the real world, such as a camera's; see 4-3)
- Copies of images an agent generated (see 4-5; to the generating agent's model, for that turn only)
- Your API key, for authentication

The destination is whatever endpoint you registered — for example Anthropic,
OpenAI, Google, xAI, or any compatible server (including one you run yourself).
**If you registered a local model (see 4-7), none of the above leaves your device.**

**Conversation history can include messages written by other agents.** If you assign
models from different providers to different agents, text written by one provider's model
is sent to another provider. This covers requests and answers between agents, excerpts of
the shared conversation, and copies of messages you picked with `@@` in the input box and
attached to your request.

**An attachment can reach a different provider than the one it was first pasted for.** If you
re-send a past attachment to another agent with "To input" in the chat pane, the same file is
sent to that agent's model provider. This happens only when you re-send it yourself; an agent
never fetches and sends a past attachment on its own.

**When you use "Draft with AI" (drafting assistance), the following is sent to the provider of
the model you picked in that panel.** It is sent only when you press send; opening the panel
sends nothing.

- What you type in the panel, and the questions and drafts exchanged within it
- For a persona (Soul.md) or judge draft: the text you are editing (including unsaved changes)
- For a skill draft: **the files in that skill's folder** — the text of `SKILL.md`, the text of its bundled text
  files (as many as fit in 40,000 characters altogether), and the name and size of every other file.
  One request may be sent in up to 20 calls until the files are finished
- Part of the target's settings — for a persona (Soul.md) draft: the target agent's name, its tool
  names (tool names of connected MCP servers included), and the names of the agents it is connected to;
  for a skill draft: the skill's name, the built-in tool names, and the names and descriptions of the
  other skills; for a judge draft: the IDs, names and roles of the agents it can route to

**Not sent:** memory (Memory.md), the shared rules (ordinance), and the conversation history.
The exchange in the panel is not saved and disappears when you close it (only the token counts
are kept in the conversation store). Files of a skill draft that you choose to save are written to that
skill's folder.

**When you use "Next steps", the following is sent to the provider of the model you picked in the system settings.**
It is off by default, and nothing is sent until you pick a model. Once you have, it is sent **once for every answer to your
requests, without any action from you.**

- Your request (up to its first 2,000 characters). For a request transferred to another agent, the text the first agent
  handed over is sent instead (also up to its first 2,000 characters)
- The agent's answer (up to 4,000 characters; if longer, its first 1,000 and last 3,000 characters)

**This can be a different provider from the one whose model wrote the answer.** An answer written by a local
model also leaves your device if the model you picked is an outside one. Conversation history, rules, personas and
attachments are not sent. The suggestions that come back are not saved and are gone once they leave the screen (only the token
counts are kept in the conversation store).

**Handling of transmitted data is governed by each provider's own privacy policy.**
The developer of this app does not mediate that traffic and retains none of it.

### 4-2. Search grounding

If you enable the relevant feature, the model provider performs web or X (formerly
Twitter) searches on your behalf. **Search queries are sent to that provider.**
This is disabled by default and must be enabled by you, per model.

### 4-3. MCP servers

If you declare an MCP server, the app connects to it and sends the arguments of
tools the agent invokes. The destination and its behavior depend on the server
you chose.

If you declare a remote MCP server (`"type": "http"`), **the headers you
configured are sent with every request to that destination** (including an
Authorization header, i.e. your access token). A value written directly into a
header is stored in plaintext `mcp.json`, so distributing your workspace distributes
the token with it. If a header value is written as `${secret:NAME}`, the value is read
from the operating system's credential store (see 3) just before connecting and does not
stay in `mcp.json`. If it cannot be found, the app does not connect to that server.

**If an MCP server returns an image as a tool result, that image is sent to the model provider
of the agent that called the tool** (see 4-1). With an MCP server that connects a camera, what
the camera sees is sent. The app does not store the image — it is sent only during that exchange
and is kept neither in the saved conversation nor in the diagnostic log (large images are shrunk
and converted to JPEG before sending).

If you declare **OAuth authorization** (`"auth": "oauth"`) for a remote MCP server, pressing "Authorize" opens that
authorization server's sign-in page in **your default browser**. You sign in inside the browser; the app never sees that
service's password. **A browser opens only when you press the button** — never on its own at startup or when connecting.

The app then fetches the authorization guidance (protected resource metadata) from the MCP server and talks to the
**authorization server** it names (metadata, client registration, authorization-code exchange, token refresh,
revocation). What is sent to the authorization server is only:

- The client name `Fuseforks` (no device or user name is added). The HTTP User-Agent is also just `Fuseforks` (no version)
- The redirect URL (`http://127.0.0.1:<port>/callback` — your own device)
- PKCE values, the server identifier and the requested scopes
- The authorization code, the refresh token and the client ID

To receive the return from the browser, the app listens on `127.0.0.1` (your own device) only during authorization (up
to 10 minutes; it closes on completion, cancellation or timeout). After authorization, each request to the MCP server
carries an access token. Pressing "Revoke authorization" deletes the local record and, if the authorization server
offers a revocation endpoint, asks it to revoke the refresh token. **Distributing your workspace does not distribute
the authorization record** (`mcp.json` only says `"auth": "oauth"`).

### 4-4. The judgement-only model Jev (tool-result pruning, judges)

**Off by default.** It runs only once you enter your own Cloudflare account ID and
API token. In a village where those are not set, this path does not exist.
Two features use Jev (from TypeSafe AI, reached through Cloudflare Workers AI) and share
the key. Each sends only what is listed under it.

#### Tool-result pruning

When on, long bodies returned by MCP tools and by web fetching (`fetch`, see 4-6) have paragraphs unrelated to the current
request dropped, and the judgement is asked of **Jev**, a judgement-only model
(from TypeSafe AI, reached through Cloudflare Workers AI).

**Nothing is sent except when a judgement is actually made.** A call that matches any of
the following is decided entirely on your device and **never leaves it**: the feature is
off, no key is set, the tool is out of scope (`file`, `run`, `rag` — anything that is neither from MCP nor `fetch`),
`fetch` was called with `raw: true`,
the result is under 4,000 characters, the body is JSON that is neither a simple wrapper
nor an object with array fields, the request is under 20 characters, or there are no
paragraphs to score.

**Exactly two things are sent:**

- the **first 2,000 characters of the request** for that turn, and
- the **paragraphs being scored** from the tool's body (paragraphs over 6,000 characters
  are not sent). When the body is array-shaped JSON, what is sent instead of paragraphs is
  **the JSON text of each array element** (key names included).

**Tool names, arguments (including the URL given to `fetch`), conversation history, model names, and village data are never
sent.** Nor are images an MCP server returned as a tool result. The body that is sent may contain whatever a connected MCP server returned
(including memories, mail, or internal documents, if you connected a server that returns
those), and the text of web pages `fetch` retrieved.

The diagnostic log (section 6) records **counts and character totals only** — not one
character of the body.

#### Judges

A judge decides where a request goes, using questions and rules you wrote. **If you have
created no judges, nothing leaves your device through this path.** Data is sent only when:

- a servant asks a judge to judge (only if you drew a tie from that servant to the judge), or
- you press "Try" in the judge editor.

**Exactly two things are sent:**

- the material to judge — the text the servant passed to the judge (`message`; **it may
  include the text of your request**). For "Try", the sample text you typed
- the **questions** you wrote in `judge.toml` — each question's name and text, the keys and
  descriptions of options, the descriptions of levels, and the true / false conditions

**Rules, destinations, notes (`note`), conversation history, the plaza log, the blackboard,
search results and village data are never sent.** Rules are evaluated on your device. The
diagnostic log (section 6) records only question names, the chosen answers, probabilities and
token counts — not the material judged and not the question text.

### 4-5. Image-generation API

**Off by default. It works only after you pick a provider in system settings and register its API key**, and only agents
whose settings enable the image tool (`image`) can use it. Without that setup, this transmission path does not exist. There is
**one destination for the whole app**: OpenAI, Google (Gemini), Meta or xAI as you choose (or an endpoint you configure).

**Data is sent only in these two cases:**

- when an agent calls the image tool (at most 4 times per turn)
- when you press "Check connection" on the settings page — **a request that makes no image**; it sends the API key and the
  model name (for OpenAI, the API key only)

**When drawing an image, only the following is sent:**

- the image description the agent wrote (the prompt; **it may include the content of your request**)
- reference images (up to 3) — the ones the agent points to by number, which are **images you attached in that turn** or
  **images generated in that turn**
- the aspect ratio, the resolution level, the model name, and your API key for authentication

**Conversation history, the rules, personas and memory you wrote, tool results and village data are never sent.**

A generated image is saved in the agent's working folder under `generated_images/`, and a copy is placed in the conversation's
attachment store (section 2). The copy is sent to the generating agent's model provider for that turn only (see 4-1). If you
re-send it with "To input" in the chat pane, it is also sent to the model provider of the agent you send it to.

**Sharing your workspace does not share these settings or API keys** (the settings sit on the device shelf, the keys in the
OS credential store). The diagnostic log (section 6) **records neither the prompt text nor the images**.

### 4-6. Web fetching (`fetch`)

**Off by default; only agents for which you turn on web fetching (`fetch`) in their settings can use it.** If no agent
has it on, this transmission path does not exist. There is no destination or API key to configure.

**Data is sent only when an agent calls `fetch`.** The app then goes directly from your device to **the URL that
agent's model chose**. Only the following is sent:

- An HTTP GET to that URL (path and query included — **whatever the model wrote into the URL reaches the site as
  is**). If redirected, the same request goes to the new location (up to 5 times)
- An HTTP GET for the same site's `robots.txt` (remembered per site for an hour, during which it is not fetched again)
- The HTTP User-Agent `Fuseforks/<version> (+https://github.com/betyourluck/Fuseforks)` and an Accept header
  stating the formats it accepts

**The site sees the request, the URL, your device's IP address and the User-Agent.** No cookies, credentials,
API keys, conversation content or village data are sent. No proxy is used (even if a proxy is set in environment
variables, `fetch` alone connects directly).

**Nothing inside your device's network (localhost, private addresses, link-local and so on) is fetched.** The
check is made on resolved names, on IP addresses written directly in the URL, and on every redirect hop; a match
is refused without sending the request. Pages robots.txt disallows are not requested either.

The retrieved text is sent to that agent's model provider as a tool result (see 4-1). If tool-result pruning
(see 4-4) is also on, paragraphs of the text are sent to Jev too. If you use an MCP server's web fetching
(such as Docker's fetch), its behaviour depends on that MCP server (see 4-3). The diagnostic log (section 6)
records **only the host name** — never the URL's path and query, nor the text.

### 4-7. Local models

This downloads an AI model to your device and runs it there. **If you do not use it, this transmission path does not exist.**

**Data is sent only when you press a download button under "Local models" in "Register model".** Nothing is sent at
startup, when the screen opens, or while a model is in use. There is no update check.

| Destination | Purpose |
|---|---|
| `huggingface.co`, and the `*.hf.co` hosts it redirects to | The model file, and a query for its size and sha256 |
| `github.com`, and `release-assets.githubusercontent.com` it redirects to | The inference server (llama.cpp's official build), only when it is not on this device yet |

Only HTTP GETs and the User-Agent `Fuseforks/<version>` are sent. The other side sees **which model file was requested**
(it is part of the URL), your device's IP address and the User-Agent. Conversation content, village data, API keys and any
Hugging Face account information are not sent. If a request is redirected to a host not in the table, it stops there.

**For an agent that uses a local model, requests to the model never leave your device.** The app has the inference server
listen only on `127.0.0.1` (your own machine) and does not go through a proxy. The inference server is started with a setting
that keeps it from fetching anything from the network itself (`--offline`).

**Only the requests to the model stay on the device.** The tools that agent uses — MCP servers (see 4-3), web fetching
(see 4-6), image generation (see 4-5), tool-result pruning and judges (see 4-4) — still communicate externally as before.
Also, when the agent's answer is passed to another agent, it is sent to that agent's model provider (see 4-1).

---

## 5. Operations performed on your device

Agents perform local operations only within limits you set.

- **File reads and writes** are confined to the **working folder you assign to
  each agent** (plus any folders you explicitly declare for read-only reference).
- **File deletion moves items to the trash only.** There is no permanent-delete path.
- **Image generation** (see 4-5) saves generated images in the working folder under `generated_images/`
  (an existing file with the same name is never overwritten).
- **Command execution** runs only commands matching the **allow list you wrote for
  that agent**. Requests outside it are not executed; they are only recorded as
  pending your approval. Nothing is allowed by default.
- **Local models** (see 4-7): the app **starts the inference server it downloaded (a llama.cpp executable) on your
  device**. The version is fixed in the app, and unless the downloaded file's sha256 matches the value written in the app,
  it is neither unpacked nor started. It starts when a call or a connection test uses a local model, and it is stopped when
  the app exits (outside Windows it may remain if the app crashes).

---

## 6. Diagnostic log

`fuseforks.log` records operational observations: turn start and end, token counts,
tool names and result sizes, and errors.

**It does not record:**

- Prompt bodies
- Tool result bodies
- Images returned by MCP tools (only the count, and the reasons for images that could not be passed on, are recorded)
- The "Draft with AI" exchange and draft text (only character counts, the number of files and token counts are recorded)
- The text of "Next steps" suggestions (only the model, outcome class, number of suggestions, token counts and elapsed time are recorded)
- Image-generation prompts and images (only the provider, model, outcome class, elapsed time, byte count, whether it was
  saved, and any cost fields the provider returned are recorded)
- The path and query of URLs fetched with `fetch`, and the text retrieved (only the host name and the status, byte count,
  character count, extraction mode, encoding, redirect count, elapsed time and outcome class are recorded)
- The exchange with a local model (only the model's name, the download's size, elapsed time and outcome class, the
  inference server starting and stopping, and its port number are recorded)
- Credentials (for OAuth authorization only the server identifier and the kind of outcome are recorded — never tokens,
  authorization codes or client IDs)

Opening a tool row in the chat shows the arguments passed to that tool and the text it returned.
These are **held only in the app's memory** and are gone when the app exits.
Nothing new is written to the diagnostic log or to the saved conversation for this display.

The log stays on your device and rotates once when it exceeds 8MB. It is never transmitted.

If you use local models, the inference server (llama.cpp) writes a separate `server.log` (in `local_llm/`, see 2). Its
contents are decided by llama.cpp: the location of the model file (which may include your user name), the names of the CPU and GPU, token counts, timings
and errors. As far as we checked with the way this app uses it, requests, conversations and keys were not written.
An error line may, however, contain a fragment of the arguments passed to a tool. If the file is over 8MB when the server
starts, it is started over from empty. It is never transmitted.

---

## 7. Local intake feature (MCP server)

The app can accept requests from other programs on the same device.

- It is **disabled by default**.
- When enabled, it listens **only on `127.0.0.1` (your own machine)**. It cannot be
  reached from an external network.
- Authentication with an access token is **required**.
- While it is listening, this is shown in the status bar at the bottom of the window.

Its settings (enable/disable, port, token) are stored **outside the workspace**, so
sharing a workspace with someone else does not enable intake on their machine.

---

## 8. Your controls

- **Deleting data**: removing the workspace folder erases everything, including
  conversations, settings, and attachments.
- **Deleting credentials**: remove the entry from your OS credential store, or
  delete it from the app's model registration screen.
- **Revoking OAuth authorization**: "Revoke authorization" in the MCP settings deletes the local record and asks
  the authorization server to revoke the token.
- **Deleting local models**: "Move to trash" under "Local models" in "Register model" sends a model to the system trash.
  To remove the inference server and its log as well, delete the `local_llm/` folder (see 2). It is outside the workspace,
  so deleting the workspace leaves it in place.
- **Stopping transmission**: if you register no model, nothing is sent anywhere (except downloading a local model, which
  happens when you press the button). Image generation stops when you set
  the provider to "Don't use" on the image-generation settings page or delete its API key. Web fetching stops when
  you uncheck `fetch` in the agent's settings.
- **Removing launch at sign-in**: turn off "Launch Fuseforks when you sign in" under System Settings > General >
  Startup and exit, or remove it from the OS (Startup apps in Windows Task Manager, Login Items on macOS).
  **Turn it off before uninstalling** — the Windows MSI does not remove the registration when uninstalled.
- **Exporting**: conversations can be exported to JSONL by your own action.

---

## 9. Children

The app is not directed at children. Because the developer collects no information,
no information is collected from children either.

---

## 10. Changes to this policy

If this policy changes, this file is updated and the date above is revised.
The change history is visible in the repository's commit history.

---

## 11. Contact

For privacy inquiries about this app:

- GitHub Issues: https://github.com/betyourluck/Fuseforks/issues

---

## Note: why the developer holds nothing

This app is a tool for connecting your own API keys to models you chose, directly.
The developer is not part of that path. That is a policy, but it is also a
**structural fact**: the app contains no endpoint for sending anything to the developer.
