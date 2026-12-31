---
name: skill-creator
description: "Create, refine, test, and register Backplane skills across all providers (Claude, Codex, Antigravity, Grok, Muse, OpenCode, Pi, OMP). Use when building a new skill, turning a workflow into a reusable skill, improving trigger accuracy, or registering a skill for every provider."
---

# skill-creator

Design durable, high-signal skills and register them in Backplane's unified Custom Skills registry so every provider Backplane runs (Claude Code, Codex, Antigravity/`agy`, Grok, Muse, OpenCode, Pi, and Oh My Pi/`omp`) discovers and invokes them consistently.

> Need only quick registry operations (importing an existing skill, changing scopes, toggling a bundled skill, or removing one)? The companion `add-custom-skill` skill covers those directly.

## 1. Capture Intent & Check Existing Skills

1. **Inspect what already exists.** Call `skill_list` first to see registered custom skills, built-in bundled skills, and discovered filesystem/project skills. Avoid duplicating an existing skill — prefer updating an existing custom skill with `skill_update` when refining it.
2. **Reuse conversation context first.** If the person says "turn this into a skill", extract the workflow, tools, constraints, failure modes, and output expectations from the current thread before asking questions.
3. **Decide what matters.** Settle scope, outcome and boundaries from the thread and the project, and state what you assumed; a skill is easy to change later, so don't stop to ask. Decide:
   - What recurring task or domain knowledge does this skill capture?
   - When should agents load it — and what similar requests should **not** trigger it?
   - Should it apply everywhere (default: all providers, projects, and bots) or to a specific scope?
   - Does it need only markdown instructions/references, or also deterministic helper scripts or templates?

## 2. Design the Skill Structure

### Core Design Principles

- **Assume the agent is capable.** Include non-obvious workflow decisions, domain invariants, tool choices, and real guardrails — cut generic advice, filler, and repeated rules already enforced elsewhere.
- **Explain *why* for key constraints.** Concise rationale helps every model generalize cleanly across novel prompts instead of brittlely matching one example.
- **Match specificity to risk.** Leave flexible room where multiple approaches work; prescribe exact steps, formats, or scripts only where deviation causes real failures.
- **Keep it focused and surprise-free.** Only include files the skill actually uses (no `README.md`, changelogs, or placeholder folders), and never hide unexpected mutations or network/shell actions.

### Anatomy & Progressive Disclosure

Backplane exposes skills in three stages — put each piece at the right stage to keep context lean:

1. **Metadata (`name` + `description`)** — Always in context (`<available_skills>` and `$skill` autocomplete).
2. **`SKILL.md` body** — Loaded only when the skill triggers. Keep it concise and actionable (aim well under ~400–500 lines).
3. **Supporting resources** — Loaded or run on demand only when the task needs them:
   ```text
   <skill-id>/
   ├── SKILL.md           Required frontmatter + core workflow
   ├── references/        Optional mode-specific docs, schemas, rubrics (loaded on demand)
   ├── scripts/           Optional deterministic executable helpers
   └── assets/            Optional templates or output files copied/adapted into results
   ```
   Create supporting folders only when their concrete benefit justifies them. Link each reference from `SKILL.md` with a one-line pointer explaining *when* to read it, and avoid duplicating reference content in `SKILL.md`.

### Authoring `SKILL.md`

Start with YAML frontmatter delimited by `---`:

```markdown
---
name: my-skill
description: "What the skill does and when to trigger it (plus key exclusions if near-misses are likely)."
---
```

- **`name`**: lowercase slug (`[a-z0-9_-]`, max 64 chars), short and action-oriented. Match the skill ID/folder name.
- **`description`**: primary trigger across every provider. Backplane includes the **first ~300 characters** in `<available_skills>`, so front-load what it does, concrete trigger phrases/contexts, and any boundary that prevents misrouting. Keep the full description under 300 chars when possible.
- **Optional frontmatter fields** recognized by Backplane:
  - `user-invocable: true|false` — whether it appears in `$skill` composer autocomplete (default `true`).
  - `disable-model-invocation: true|false` — when `true`, omitted from automatic `<available_skills>` discovery so it runs only when explicitly invoked via `$skill` (default `false`; keep automatic discovery enabled unless the person asks for explicit-only).
  - `provider` — optional comma-separated provider filter.
  - `model` — optional glob pattern (e.g. `claude-*`, `gpt-*`).
- **Body**: use clear imperative steps, real examples only where they clarify format or judgment, and relative paths (`references/...`, `scripts/...`) for bundled resources.

## 3. Register Across All Backplane Providers

**Always register reusable skills through Backplane's `skill_add` / `skill_update` tools** rather than writing only to `~/.claude/skills` or `~/.codex/skills`. Hub-managed custom skills are stored under `<hub-home>/skills/<id>/` and delivered automatically to **every** Backplane provider (prompt `<available_skills>`, `$skill` composer autocomplete, and `--add-dir` for Claude).

### Choosing the Registration Mode (`skill_add`)

Pick one source mode:

- **Inline markdown (`content` + optional `files`):** best when authoring directly.
  - Pass `name`, `description`, `content` (full `SKILL.md`), and optional `files` map (`{"references/guide.md": "...", "scripts/check.py": "..."}`).
  - Relative paths only (no `..`, no absolute paths, no `.git`, and never pass `"SKILL.md"` inside `files`).
  - Limits: max 200 files, 2 MB per file, 10 MB total.
- **Local folder or file (`local_path`):** when staging or testing a skill directory on disk first (symlinks escaping the folder are rejected).
- **Git repository (`git_url`):** with optional `git_ref` (branch/tag) and `subpath` (folder containing `SKILL.md`).
- Pass `overwrite: true` only when intentionally replacing an existing custom skill of the same ID.

### Scoping (Default: All Providers)

Omit scope filters to register globally for **all providers, projects, and bots** (the right default for general skills). Narrow only when requested:

- `providers`: subset of `["claude", "codex", "antigravity", "agy", "grok", "opencode", "muse", "pi", "omp"]` (empty/omitted = **all providers**).
- `projects`: project IDs (empty/omitted = all projects).
- `bots`: `null`/omitted = every bot, `[]` = no bots (human threads still receive it), or specific bot IDs.
- `model_pattern`: optional model glob (e.g. `claude-*`, `gpt-*`).
- `enabled`: `true` (default) or `false`.

### Immediate Registration vs. Script Confirmation Flow

- **Markdown-only skills** (including plain-text/markdown `references/` and non-executable `assets/`) register **immediately** (`status == "done"`) and are active across all in-scope providers on the next turn.
- **Skills with executable behavior** trigger a one-tap person confirmation card (`custom_skill`) unless the project explicitly allows agents (`skills.agents.<project>`). This applies whenever the skill includes:
  - files with script/code/binary extensions (`.sh`, `.py`, `.js`, `.ts`, etc.), files under `scripts/` or `bin/`, shebangs (`#!`), executable binaries, or executable file permissions;
  - frontmatter `hooks:` in `SKILL.md`; or
  - inline `` !`cmd` `` shell commands outside fenced code blocks.
- When `skill_add` or `skill_update` returns `status == "awaiting person"`, **summarize what scripts/hooks are included and end your turn** — Backplane wakes you once the person confirms or declines.
- For UI management or manual review, link the person to [Open Settings › Agents › Skills](backplane://settings/skills).

### Updating or Removing

- Use `skill_update {id, ...}` to revise `content`, `files`, `name`, `description`, or scope fields without losing the skill's ID. (Built-in bundled skills only support toggling `enabled`.)
- Use `skill_remove {id}` to delete a custom skill and its hub-managed folder.

## 4. Validate, Test, and Iterate

Skip heavy evaluation for tiny one-off edits, but validate every new or substantial skill before calling it done:

1. **Structural & script check:**
   - Verify YAML frontmatter parses cleanly (`name` slug valid, `description` concise and within ~300 chars).
   - Check that every linked `references/`, `scripts/`, or `assets/` path exists and matches its relative path.
   - Run any helper script in `scripts/` against sample input to verify exit codes, arguments, and error messages.
2. **Trigger quality check:**
   - Draft a small set of realistic user prompts: 3–5 **should-trigger** queries (varied phrasing, indirect requests without naming the skill) and 3–5 tricky **should-not-trigger** near-misses (adjacent topics sharing keywords that should use normal tools or another skill).
   - Review the first ~300 characters of `description` against both sets. Tighten vague catchalls (over-triggering) or add missing concrete situations/terms (under-triggering).
3. **Real task execution check (for complex skills):**
   - Run 2–3 realistic prompts in an isolated temporary workspace so test artifacts never touch live project files. When independent verification adds confidence, delegate the test run through a Backplane subthread (`delegate_task` or `thread_launch`) given only the realistic request, the skill path or `$<skill-id>`, and minimal raw inputs — never the expected answer or hints.
   - Inspect actual outputs and friction points (wasted steps, missing constraints, repeated boilerplate that belongs in `scripts/`).
   - Generalize fixes into the instructions rather than overfitting to one test prompt, apply updates with `skill_update`, and re-check until results are solid.
4. **Confirm delivery:** call `skill_list` after final registration/updates to confirm the skill is enabled, `this_thread_gets_it` is `true` (when in scope), and its path/files look right.
