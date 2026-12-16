---
name: gh-verified-commit
description: >-
  Publish GitHub-verified (signed) commits and pull requests using GitHub's GraphQL
  createCommitOnBranch mutation via `gh api graphql` when local GPG signing is unavailable.
  Use when committing and pushing changes to a GitHub branch or replacing unsigned PR commits
  with verified commits.
---

# GitHub-Verified Commits via GraphQL

Use GitHub's GraphQL `createCommitOnBranch` mutation to create commits signed by GitHub (`web-flow`, `signature.state = VALID`) without requiring interactive local GPG signing.

## When to Use

- Publishing a new PR branch or adding a verified commit to an existing PR branch when local `git commit` cannot GPG-sign non-interactively.
- Replacing unverified commits on an open PR with a verified commit while keeping the PR open.

## Procedure

### 1. Prepare exact file changes

- Ensure only intended changes are included (never sweep in unrelated untracked files).
- Determine `<owner>/<repo>`, `<base_oid>` (e.g., `git rev-parse origin/master`), and the list of added/modified/deleted paths (`git diff --name-status` against `<base_oid>`, or staged changes).
- Read exact bytes for each added/modified file (base64-encoded) into `fileChanges.additions`, and list deleted paths in `fileChanges.deletions`. Note: `createCommitOnBranch` only accepts regular files (not symlinks or executable-bit-only changes—verify mode bits if changed).

### 2. Choose the target branch safely

- **New PR branch:** Create the branch on GitHub at `<base_oid>`:
  ```sh
  gh api -X POST repos/<owner>/<repo>/git/refs -f ref=refs/heads/<branch> -f sha=<base_oid>
  ```
  Then target `<branch>` with `expectedHeadOid = <base_oid>`.
- **Appending to an open PR branch:** Target `<branch>` directly with `expectedHeadOid = <current_remote_head_oid>`.
- **Replacing unsigned commits on an open PR (without closing the PR):**
  1. Never reset the open PR's branch to `<base_oid>` (GitHub auto-closes PRs at 0 commits ahead).
  2. Create a temporary ref at `<base_oid>` (`refs/heads/tmp-verified-<id>`).
  3. Run `createCommitOnBranch` targeting `tmp-verified-<id>` with `expectedHeadOid = <base_oid>` to get `<verified_oid>`.
  4. Force-update the PR branch directly to `<verified_oid>`:
     ```sh
     gh api -X PATCH repos/<owner>/<repo>/git/refs/heads/<branch> -f sha=<verified_oid> -F force=true
     ```
  5. Delete the temporary ref:
     ```sh
     gh api -X DELETE repos/<owner>/<repo>/git/refs/heads/tmp-verified-<id>
     ```

### 3. Execute `createCommitOnBranch`

Write the JSON request body to a scratch file and send it with `gh api graphql --input <payload.json>`:

```graphql
mutation($input: CreateCommitOnBranchInput!) {
  createCommitOnBranch(input: $input) {
    commit {
      oid
      url
      signature {
        isValid
        state
      }
    }
  }
}
```

Required input fields:
- `branch`: `{ "repositoryNameWithOwner": "<owner>/<repo>", "branchName": "<target_branch>" }`
- `message`: `{ "headline": "<short subject>", "body": "<optional body>" }`
- `expectedHeadOid`: `"<40-char sha>"`
- `fileChanges`: `{ "additions": [{ "path": "...", "contents": "<base64>" }], "deletions": [{ "path": "..." }] }`

### 4. Sync local Git and verify

1. Confirm the GraphQL response reports `signature.isValid == true` and `signature.state == "VALID"`.
2. Fetch and align the local branch:
   ```sh
   git fetch --prune origin
   git diff <previous_local_ref> origin/<branch>   # must be empty
   git reset --hard origin/<branch>
   ```
3. For a new PR, open it with `gh pr create --base <base> --head <branch> ...`. If updating an existing PR title/body and `gh pr edit` fails on classic-projects deprecation, use `gh api -X PATCH repos/<owner>/<repo>/pulls/<n> --input <json>`.
