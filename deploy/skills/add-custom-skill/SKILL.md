---
name: add-custom-skill
description: "Use when authoring a SKILL.md or registering, scoping, updating, or removing custom skills across Backplane providers."
---

# add-custom-skill

Backplane maintains a unified Custom Skills registry (`skill_*` tools and Settings › Agents › Skills) that delivers enabled, in-scope skills to every provider it runs (Claude Code, Codex, Antigravity/`agy`, Grok, Muse, OpenCode, Pi, and Oh My Pi) via prompt discovery (`<available_skills>`) and `$skill` composer autocomplete.

> Designing a new skill from scratch, organizing `references/` / `scripts/` / `assets/`, or testing trigger and execution quality? Use the bundled `$skill-creator` skill for the full end-to-end authoring workflow; use this skill as a quick reference for registry operations.

## Workflow

1. **Inspect existing skills first.**
   - Call `skill_list` to see registered custom skills (and whether this thread gets each one), built-in bundled skills, and discovered filesystem/project skills.

2. **Author a compliant `SKILL.md`.**
   - Start with YAML frontmatter delimited by `---`:
     ```markdown
     ---
     name: my-skill
     description: "Use when <specific trigger condition and workflow>."
     ---
     ```
   - `name`: lowercase slug (`[a-z0-9_-]`).
   - `description`: concise, trigger-focused sentence (first ~300 chars appear in `<available_skills>` across providers).
   - Optional frontmatter fields:
     - `user-invocable: true|false` (controls `$skill` composer autocomplete; default `true`).
     - `disable-model-invocation: true|false` (when `true`, omitted from `<available_skills>` auto-discovery; default `false`).
     - `provider`: optional comma-separated provider filter.
     - `model`: optional glob pattern for model filtering.
   - Body: keep instructions concise, actionable, and self-contained. Use relative paths for any supporting scripts or reference files inside the skill folder.

3. **Register the skill with `skill_add`.**
   Choose one source mode:
   - **Inline markdown (`content`):** pass `name`, optional `description`, `content` (full `SKILL.md` or markdown body; frontmatter is added if missing), and optional `files` (`{"scripts/helper.py": "..."}`).
   - **Local folder or file (`local_path`):** pass `local_path` pointing to a skill directory containing `SKILL.md` (or directly to a `SKILL.md` file).
   - **Git repository (`git_url`):** pass `git_url` plus optional `git_ref` (branch/tag) and `subpath` (subdirectory holding `SKILL.md`).

4. **Scope, update, or remove.**
   - Optional scope on `skill_add` and `skill_update`:
     - `providers`: subset of `["claude", "codex", "antigravity", "agy", "grok", "opencode", "muse", "pi", "omp"]` (empty = all).
     - `projects`: project IDs (empty = all).
     - `bots`: `null` = every bot, `[]` = no bots (human threads still get it), or specific bot IDs.
     - `model_pattern`: optional model glob (e.g. `claude-*`, `gpt-*`).
     - `enabled`: `true` / `false`.
   - `skill_update` can also edit `name`, `description`, `content`, or `files` on custom skills, or toggle `enabled` on a bundled skill.
   - `skill_remove {id}` deletes a custom skill and its hub-managed folder.

5. **Script approval & cross-provider delivery.**
   - Markdown-only skills take effect immediately.
   - Skills containing executable scripts (`.sh`, `.py`, `.js`, `.ts`, files under `scripts/` or `bin/`, shebangs, executable binaries, executable mode), frontmatter `hooks:`, or inline `` !`cmd` `` shell commands wait for a one-tap person confirmation (`custom_skill`) unless the project allows agents (`skills.agents.<project>`). End your turn when `status == "awaiting person"`.
   - Enabled in-scope skills are immediately indexed for `$skill` composer autocomplete and included in every provider's next turn (Claude also gets each in-scope custom skill folder via `--add-dir`).
   - To point the person to the UI:
     [Open Settings › Agents › Skills](backplane://settings/skills)
