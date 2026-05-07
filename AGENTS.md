# AGENTS.md — contract for AI agents working on LeScreen

This file is the agent operating contract. If you are Claude, Codex, Cursor, Gemini, or any other AI working on this repository, **read this file before doing anything else**. It tells you what is shipped, what is in flight, and the rules of the road.

If anything here disagrees with `CLAUDE.md` or repo-level skill files, this file wins for project-specific work. Personal-style rules in those other files still apply unless explicitly overridden here.

## Project at a glance

LeScreen is a fleet command center for AI agents and remote machines, with a phone-first UI. The active code lives in `lesd/` — a single Rust binary that runs in two modes:

- **Hub** (`lesd serve`) on the user's control machine. Exposes axum HTTP API + mobile web UI. Persists state in SQLite at `~/.config/lesd/lesd.db`.
- **Agent** (`lesd join`) on every other machine in the fleet. Pairs once, then heartbeats every 30s.

Read `README.md`, `ROADMAP.md`, `FEATURES.md`, and `lesd/README.md` to orient. The ambitious v2 design is in `SPEC.md` plus the 10 reports under `research/` — useful background but **not the active build target**. v0 is.

## Where to look first when picking up work

1. `git log --oneline -20` — recent commit messages summarize what was done.
2. `ROADMAP.md` — the **Done / In progress / Planned** lists. The "In progress" item is what you should likely pick up next.
3. `FEATURES.md` — capability matrix; mirrors roadmap state but indexed by feature.
4. `lesd/src/` — the actual code. Each module has a doc-comment header explaining its role.
5. `lesd/tests/integration.rs` — the smoke-test that proves end-to-end pair → heartbeat → fleet still works.

If a piece of work isn't listed in ROADMAP, ask before adding it. Scope creep kills small projects.

## How to work in this repo

### Branch strategy

- `main` is the default branch and reflects the latest committed state.
- All non-trivial work happens on a feature branch `feat/<slice>` (e.g. `feat/lesd-v0`, `feat/remote-term`).
- Open a PR back to `main` when the slice is green.
- **Never force-push to `main`.** Never push without running clippy + tests.

### Build verification (CRITICAL)

Before claiming any Rust change is done, run **both** from the repo root:

```bash
cargo clippy --all-targets -- -D warnings
cargo test -p lesd
```

Both must exit 0 with no warnings. There is a CI workflow planned but not yet wired (see [ROADMAP.md](./ROADMAP.md) Tooling section); for now this is enforced by convention.

If you change `lesd/Cargo.toml` features, also rebuild the **release** profile and the cross-compiled musl binary, otherwise the install path served at `/dl/lesd-linux-x86_64` drifts.

### Cross-compiling the Linux agent binary

The hub serves a prebuilt Linux x86_64 binary at `<HUB>/dl/lesd-linux-x86_64`. To regenerate it after changes:

```bash
docker run --rm --platform linux/amd64 \
  -v /Users/aryateja/Projects/lescreen:/volume \
  clux/muslrust:stable \
  cargo build --release -p lesd
cp target/x86_64-unknown-linux-musl/release/lesd ~/.config/lesd/binaries/lesd-linux-x86_64
```

This binary is **not committed** — it is staged into `~/.config/lesd/binaries/` on the hub at runtime. The hub serves whatever lives in that directory.

### Commit hygiene

- [Conventional Commits](https://www.conventionalcommits.org/): `feat(lesd): …`, `fix(server): …`, `docs: …`, `chore: …`, `test: …`, `refactor: …`.
- One commit per logical slice. Keep diffs reviewable.
- Body explains the *why*, not just the *what*. Hooks/tests/clippy results, surprising trade-offs, or follow-ups go in the body.
- Co-author lines welcome; attribute models honestly.

### Test files are protected

The repo enforces a hook that blocks edits to anything under `tests/`, `__tests__/`, `*.test.rs`, etc. **Fix the implementation, not the test.** If a test signature must change because of a refactor, surface that in the PR description and ask the user before suppressing the hook.

If `AppState::new` has to grow a new arg, add a setter (`set_data_dir`, `set_public_url`, etc) instead of widening the constructor — the integration test calls `AppState::new` with three args and changing that contract is a tests-folder edit.

### Documentation is part of the feature

Any time you ship something user-facing, also update:

- `ROADMAP.md` — move the item from **In progress** to **Done**, add a `(commit shortsha)` reference.
- `FEATURES.md` — flip the cell to ✅, with a one-line note.
- `lesd/README.md` — if the item changed CLI surface, env vars, or HTTP API.
- `README.md` (top level) — if the item changed the project's status badge or feature list.

Drift here is a bug. Future agents (and humans) rely on these files reflecting reality.

## Hard rules (non-negotiable)

1. **Never commit secrets.** `LESD_ADMIN_SECRET`, agent tokens, pair tokens — none of these go into git. The user runs lesd with secrets pulled from `~/.config/lesd/admin.secret` (mode 600). When testing, generate ephemeral secrets with `openssl rand -base64 32`. Never paste them into chat or commits.
2. **Never push without running clippy + tests.** Local-only state can be inconsistent. Pushed state must pass.
3. **Never edit `tests/integration.rs` to make a failing implementation pass.** Fix the code.
4. **Never modify `SPEC.md` or `research/*.md`** without explicit user direction. Those are historical artifacts; their integrity is part of the project's design history.
5. **Never re-architect a module to fix a bug.** Surgical change first. If you genuinely think a module is misdesigned, file a `## Tech debt` note in `ROADMAP.md` and ask before reworking.
6. **Authoring and review are separate passes.** If you wrote code, do not also self-approve. Hand off to a `code-reviewer` agent or to the user.

## Workflow patterns by task type

### "Add a new HTTP route"

1. Define the wire types in `lesd/src/lib.rs` (the `*Request` / `*Response` structs).
2. Add the handler in `lesd/src/server.rs`. Keep handlers thin — push logic to `pair.rs`/`store.rs`/whatever module the data belongs in.
3. Wire the route in `build_router()` (same file).
4. Add an integration test that calls the route end-to-end. **Do not edit existing tests.**
5. Update the HTTP API table in `lesd/README.md`.
6. Bump `FEATURES.md` if the route is user-facing.

### "Add a new agent capability"

1. Code lives under `lesd/src/<module>.rs`. Add `pub mod <module>;` to `lib.rs`.
2. If it needs persistence, extend the schema in `lesd/src/store.rs`. Migrations are forward-only — append, never rewrite history.
3. Wire it from `lesd/src/main.rs` (CLI) or `lesd/src/join.rs` (heartbeat loop) as needed.
4. Update `lesd/README.md` CLI reference.

### "Fix a bug"

1. Reproduce locally first. If you can't, ask for the user's repro steps before guessing.
2. Add a regression test in `tests/integration.rs` if the bug is end-to-end. (You're allowed to *add* tests; the hook only blocks *modifications*.)
3. Fix with the smallest possible change.
4. Run clippy + tests. Commit with `fix(<scope>): <one-line cause>` plus a body that names the original-cause file and line.

### "Improve docs"

Open season — update freely. But don't rewrite the SPEC or research files.

## Things future agents have asked about

- **Why `lesd` and not `lescreen-agent`?** Unix daemon convention (`sshd`, `httpd`, `launchd`). Four chars, easy to type. Open to renaming if a better name surfaces.
- **Why xterm.js, not wterm?** v0 chose battle-tested over new. wterm (the Vercel Labs Zig+WASM emulator) is a planned upgrade path, deferred to a later phase. See [ROADMAP.md](./ROADMAP.md) Tooling section.
- **Why no Tailscale dependency?** Use case includes hackathon VMs, university clusters, friends' laptops — places you cannot install Tailscale. The daemon dials outbound, so it traverses NAT trivially. Hub is the only node that needs an ingress; expose it via Cloudflare Tunnel, Tailscale Funnel, or any other reverse proxy.
- **Why SQLite, not Postgres?** v0 is single-machine hub. SQLite is zero-ops. v1 may change.
- **Why no auth on `/v1/health`?** It's a liveness probe with no secrets. Anyone with the URL already knows the hub exists.

## When you finish a slice

Report back to the user with:

1. Commit shortsha + branch
2. Files changed (count + names)
3. Clippy/test status
4. ROADMAP/FEATURES files you updated
5. The exact command for them to smoke-test (don't make them dig through history)

## When in doubt

Ask. The user prefers a one-line clarifying question over a 200-line diff that has to be reverted. Keep responses tight; let the work speak.
