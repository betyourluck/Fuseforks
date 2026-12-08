# Contributing to Outcasts Fuseforks

[日本語](CONTRIBUTING_jp.md)

Fuseforks is a hobby project maintained by one person (with an AI pair). Contributions are welcome, but please
read this page first so that neither of us wastes time.

## What to expect

- **Replies can be slow.** Days, sometimes longer.
- **Not every pull request will be merged.** The project keeps its settings few and its mechanisms small on
  purpose. A change that adds a setting, a dependency or a background behaviour needs a reason that outweighs
  that.
- **For anything larger than a small fix, open an issue first** and describe what you want to change. Design
  decisions here are written down as specs (`specs/NN_*.md`) before code, and many "missing" features were
  left out deliberately — the issue lets us check that before you write code.
- Issues and pull requests may be written in **English, Japanese or Chinese**.

## Good first contributions

- **Bug reports.** See "Reporting a bug" below.
- **Translation fixes.** The Simplified Chinese UI (`apps/gui-tauri/src/locales/zh-Hans.json`), `README_zh.md`
  and `DETAIL_zh.md` were translated by AI. Corrections from native speakers are very welcome.
- **macOS and Linux checks.** Development happens on Windows. Reports of what does or does not work on the
  other two are useful even without a fix.
- **A new LLM wire** for a provider you actually use. See "Adding an LLM wire" below.

## Reporting a bug

Please include:

- The version shown at the right end of the status bar (`Version: x.y.z`) and your OS.
- What you did, what you expected, and what happened.
- The relevant lines of `fuseforks.log`. It is in the workspace folder:
  `%APPDATA%\jp.outcasts.fuseforks\workspace\` on Windows,
  `~/Library/Application Support/jp.outcasts.fuseforks/workspace/` on macOS, and usually
  `~/.local/share/jp.outcasts.fuseforks/workspace/` on Linux. The log is designed to record counts and
  identifiers, not message bodies or API keys — but it does contain servant ids, model names and command
  names, so read what you paste before posting it.

Do not post API keys, the MCP door token, or the contents of `world.json` from a village you care about.

**Security problems:** please do not put the details in a public issue. Open an issue that only says you have
a security report, and we will arrange a private channel.

## Building and testing

Requirements: Rust 1.89 or later, [Bun](https://bun.sh/), and the
[Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/) for your OS.

```bash
cd apps/gui-tauri && bun install
cd apps/gui-tauri && bun run tauri dev      # run the app

cargo test --workspace                      # Rust tests
cargo clippy --workspace --all-targets -- -D warnings
cd apps/gui-tauri && bun run test           # frontend tests (vitest)
cd apps/gui-tauri && bunx vue-tsc --noEmit  # type check
```

- `cargo test --workspace` fails while the app is running (the executable cannot be replaced).
  `cargo test -p fuseforks-core` works with the app open.
- **There is no CI on pull requests.** The build workflow runs only on release tags, on Windows, macOS and
  Ubuntu. Please run the tests above locally and say in the pull request which OS you ran them on.
- A development build opens **the same village as an installed copy** (same identifier, same data folder).
  Close the installed app first, or work on a village you can afford to break.

## Rules for code changes

- **Do not run `cargo fmt`.** The repository is not rustfmt-clean, and formatting the whole tree buries the
  real change. Format the lines you touch by hand.
- **Keep the diff to the change.** No drive-by refactors, renames or reformatting in the same pull request.
- **Tests come with the change.** For a bug fix, add a test that fails before the fix. Many tests here are
  "wiring" tests that read source files to keep two tables in sync (for example a Rust list and its
  TypeScript copy) — if one of them turns red, it is usually telling you about a second place to update.
- **UI text goes through the dictionaries** (`apps/gui-tauri/src/locales/{ja,en,zh-Hans}.json`). All three
  must have the same keys; a test checks this. If you cannot write one of the languages, say so in the pull
  request and we will fill it in.
- **Colours come from the tokens in `style.css`.** No raw colour values in components (light and dark themes
  both read the same tokens).
- **No telemetry, analytics, crash reporting or auto-update dependencies.** `PRIVACY.md` states that the app
  has none. A change that sends anything to a new destination must update `PRIVACY.md` and will be reviewed
  with that in mind.
- **Prefer pure-Rust dependencies, and few of them.** Say in the pull request what a new dependency pulls in.
- **Bundled tools stay inside their fences.** File tools work only under the servant's work folder, deletion
  goes to the OS trash, and `run` never goes through a shell. These are design decisions, not omissions.

When you change a mechanism, an enum, a field or an API, search the documentation for its name and update
what you find: `DETAIL.md` / `DETAIL_en.md` / `DETAIL_zh.md` (how things work), `data_contract.yaml` (the
domain contract), and `README*.md` if the feature is listed there. `CLAUDE.md`, `failures.md` and `specs/` are
the maintainers' working notes in Japanese — you do not need to edit them.

## Adding an LLM wire

OpenAI-compatible endpoints already work through a model template (set the base URL and the model name), so
check that first. A new wire is worth adding when a provider has a native endpoint that carries something the
compatible endpoint does not — search grounding, reasoning summaries, attachments.

The wires live in `crates/fuseforks-core/src/llm/`: one adapter file per wire (`anthropic.rs`, `gemini.rs`,
`openai_responses.rs`, …) that encodes the canonical request (`canonical.rs`) into the provider's JSON and
decodes the response back. Adding one touches roughly these places:

1. A new variant of `Provider` (Rust) and of the `Provider` type in the frontend.
2. The adapter file and its wire types (`wire.rs`), plus the branch in `client.rs`.
3. The attachment table `Provider::carries` (which kinds of attachment the wire can carry) and its tests.
4. The model template dialog (protocol choice, default base URL, provider-specific skills if any).
5. `DETAIL*.md`, `data_contract.yaml`, and `PRIVACY*.md` if the wire sends something new.

The compiler and the wiring tests will point at most of the places you missed.

**Measure the real endpoint before designing.** Provider documentation and actual behaviour have disagreed
several times in this project. Write down what you sent and what came back (status codes, the usage fields,
what happens with a tool call and its result) in the issue or the pull request. Never include your API key in
logs, tests or fixtures.

Worked examples, in Japanese: [`specs/34_openai-responses.md`](specs/34_openai-responses.md),
[`specs/37_meta-responses.md`](specs/37_meta-responses.md), [`specs/45_perplexity-tools.md`](specs/45_perplexity-tools.md).

## Commits and pull requests

- One topic per pull request, against `main`.
- Commit messages in the repository are in Japanese; English is fine for yours.
- Describe what you tested and on which OS. If something is untested, say so — "not verified on macOS" is
  more useful than silence.

## License

Fuseforks is licensed under [MPL-2.0](LICENSE). By submitting a contribution you agree that it is provided
under the same license.
