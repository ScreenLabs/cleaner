# Project copies analysis: v0.2 security checklist

Copy analysis (clones and worktrees) is off in v0.1 (`ANALISE_COPIAS = false`).
Every item below must be fixed, with a test, before turning it back on.
Threat model: an attacker who can write a copy's `.git` must not make Cleaner
run their code or touch the network (SMB/UNC) on its behalf.

## Open (found in the final review of 56aad98)

1. **Partial-clone lazy fetch.** `git status` on a partial clone can fetch
   missing objects and run `remote.*.uploadpack`.
   - Set `GIT_NO_LAZY_FETCH=1` in every git call.
   - Refuse keys: `extensions.partialclone`, `remote.*.promisor`,
     `*.uploadpack`, `core.gitproxy`, `protocol.*`, `url.*`.
2. **Whitespace in `commondir` / `gitdir`.** Rust trims the line, git does not
   (`" z"` is a different path for git).
   - Read these files exactly like git does.
   - Refuse any leading or trailing whitespace.
3. **`%(prefix)` paths.** Values like `%(prefix)///host/share` expand to a UNC
   path and bypass `valor_de_rede`.
   - Refuse every value starting with `%(`.
   - Add `diff.orderfile` to the risky keys.
4. **Index entries with UNC-like names.** An index entry named `//host/s/xx`
   makes `git status` stat a UNC path.
   - Run `git ls-files -z` before `status`.
   - Refuse any entry that starts with `/` or `\`, contains `\` or `:`, or has
     an empty, `.` or `..` component.

## Already in place (keep)

- One file-only gate before any git call. It checks:
  - `.git`, `gitdir` and `commondir` are on a fixed local disk, with no reparse
    point on the way.
  - No `objects/info/alternates`.
  - No reparse points at the git dir top level, in `refs` or in `objects/info`.
  - Every registered worktree is local.
- Config read with `git config --file <f> --list --no-includes -z`. It runs
  from a fresh empty folder with `GIT_CEILING_DIRECTORIES` set, so git never
  opens the repo.
- Refused config entries:
  - Keys: `filter.*`, `gpg.*`, `include*`, `credential.*`, `diff.*.textconv`,
    `core.fsmonitor`, `core.hooksPath`, `core.sshCommand`, `core.worktree`,
    `core.excludesFile`, `core.attributesFile`, `mailmap.*`, `*command`,
    `*cmd`.
  - Values starting with two slashes or backslashes, `\?`, `/?` or `file:`.
- Every git call:
  - Flags: `core.hooksPath=NUL`, `core.fsmonitor=false`,
    `log.showSignature=false`, `--no-optional-locks`, `--no-mailmap`
    (on log), `-C <dir>`.
  - `GIT_CEILING_DIRECTORIES` set to the parent folder; `GIT_*` overrides
    removed.
- Removal moves the copy to the quarantine. It never deletes in place.
