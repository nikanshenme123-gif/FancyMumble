#!/usr/bin/env bash
set -euo pipefail

DRY_RUN=0
NO_PUSH=0
VERSION=""

for arg in "$@"; do
  case "$arg" in
    --dry-run) DRY_RUN=1 ;;
    --no-push) NO_PUSH=1 ;;
    -h|--help)
      echo "Usage: $0 <X.Y.Z> [--dry-run] [--no-push]"
      exit 0
      ;;
    *)
      if [[ -z "$VERSION" ]]; then
        VERSION="$arg"
      else
        echo "Unexpected argument: $arg" >&2
        exit 1
      fi
      ;;
  esac
done

if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "Invalid version '$VERSION'. Expected SemVer X.Y.Z (e.g. 0.3.4)." >&2
  exit 1
fi

REPO_ROOT="$(git rev-parse --show-toplevel)"
cd "$REPO_ROOT"

BRANCH="$(git rev-parse --abbrev-ref HEAD)"
if [[ "$BRANCH" != "main" ]]; then
  echo "Must be on branch 'main' (currently '$BRANCH')." >&2
  exit 1
fi

if [[ -n "$(git status --porcelain)" ]]; then
  echo "Working tree is not clean. Commit or stash changes before releasing." >&2
  git status --short >&2
  exit 1
fi

TAG="v$VERSION"
if [[ -n "$(git tag -l "$TAG")" ]]; then
  echo "Git tag '$TAG' already exists locally." >&2
  exit 1
fi

echo "Preparing FancyMumble release $TAG (Debian/Linux lightweight mode) ..."

python3 - "$VERSION" "$DRY_RUN" << 'PYEOF'
import pathlib, re, sys

ver = sys.argv[1]
dry_run = sys.argv[2] == "1"

def replace_once(path_str: str, pattern: str, repl: str):
    p = pathlib.Path(path_str)
    text = p.read_text(encoding="utf-8")
    new_text, count = re.subn(pattern, repl, text, count=1, flags=re.MULTILINE | re.DOTALL)
    if count != 1:
        raise RuntimeError(f"Failed to match version pattern in {path_str}")
    if dry_run:
        print(f"  [DRY-RUN] would update {path_str}")
    else:
        p.write_text(new_text, encoding="utf-8")
        print(f"  updated {path_str}")

replace_once(
    "crates/mumble-tauri/tauri.conf.json",
    r'("version":\s*")[^"]+(")',
    rf'\g<1>{ver}\g<2>',
)
replace_once(
    "crates/mumble-tauri/Cargo.toml",
    r'(\[package\]\r?\nname\s*=\s*"mumble-tauri"\r?\nversion\s*=\s*")[^"]+(")',
    rf'\g<1>{ver}\g<2>',
)
replace_once(
    "crates/mumble-protocol/Cargo.toml",
    r'(\[package\]\r?\nname\s*=\s*"mumble-protocol"\r?\nversion\s*=\s*")[^"]+(")',
    rf'\g<1>{ver}\g<2>',
)
replace_once(
    "crates/mumble-tauri/ui/package.json",
    r'("name":\s*"mumble-tauri-ui",\s*\r?\n\s*"private":\s*true,\s*\r?\n\s*"version":\s*")[^"]+(")',
    rf'\g<1>{ver}\g<2>',
)
replace_once(
    "crates/mumble-tauri/ui/package-lock.json",
    r'("name":\s*"mumble-tauri-ui",\s*\r?\n\s*"version":\s*")[^"]+(".*?"":\s*\{\s*\r?\n\s*"name":\s*"mumble-tauri-ui",\s*\r?\n\s*"version":\s*")[^"]+(")',
    rf'\g<1>{ver}\g<2>{ver}\g<3>',
)
replace_once(
    "Cargo.lock",
    r'(\[\[package\]\]\r?\nname\s*=\s*"mumble-protocol"\r?\nversion\s*=\s*")[^"]+(")',
    rf'\g<1>{ver}\g<2>',
)
replace_once(
    "Cargo.lock",
    r'(\[\[package\]\]\r?\nname\s*=\s*"mumble-tauri"\r?\nversion\s*=\s*")[^"]+(")',
    rf'\g<1>{ver}\g<2>',
)
PYEOF

if [[ "$DRY_RUN" == "1" ]]; then
  echo "[DRY-RUN] would commit 'release: $TAG', create tag '$TAG', and push origin main + $TAG"
  exit 0
fi

git add -- \
  crates/mumble-tauri/tauri.conf.json \
  crates/mumble-tauri/Cargo.toml \
  crates/mumble-protocol/Cargo.toml \
  crates/mumble-tauri/ui/package.json \
  crates/mumble-tauri/ui/package-lock.json \
  Cargo.lock

git commit -m "release: $TAG"
git tag "$TAG"

if [[ "$NO_PUSH" == "0" ]]; then
  git push origin main
  git push origin "$TAG"
else
  echo "Skipped push (--no-push). Run later: git push origin main && git push origin $TAG"
fi

echo "Release $TAG triggered! Actions: https://github.com/nikanshenme123-gif/FancyMumble/actions"