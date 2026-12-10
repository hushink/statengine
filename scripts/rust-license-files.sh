#!/usr/bin/env bash
# rust-license-files.sh - generate or check per-package LICENSE and NOTICE files.
#
# Usage:
#   bash scripts/rust-license-files.sh generate [PACKAGE_DIR...]
#   bash scripts/rust-license-files.sh check    [PACKAGE_DIR...]
#
# PACKAGE_DIR is a directory containing Cargo.toml. If omitted, every workspace
# member is discovered from the project root. Metadata is always read with jq.
#
# Requirements: bash 4.4+, cargo, cargo-about 0.9+, jq.
#
# Environment:
#   PROJECT_ROOT        Project root. Default: git root, else current directory.
#   PROJECT_NAME        Overrides the NOTICE header. Default: crate name.
#   CARGO_ABOUT         cargo-about executable. Default: cargo-about.
#   CARGO_ABOUT_ARGS    Extra generate args. Default: --all-features.
#   ABOUT_CONFIG        about.toml path. Default: <root>/about.toml.
#   NOTICE_JQ           Custom jq renderer. Default: built-in renderer.
#   LICENSE_STAGE_DIR   Parent of the temporary output directory. Default: <root>/target.
#   SKIP_LICENSE_COPY=1 Only manage NOTICE files.
#
# Generated files:
#   <package>/LICENSE*  Copied from the project root.
#   <package>/NOTICE    Rendered from that package's dependency graph.
#
# NOTICE files are merged, not blindly replaced. Everything above the
# "BEGIN GENERATED THIRD-PARTY NOTICES" sentinel is preserved; everything below
# it is regenerated. This keeps hand-written Apache NOTICE text intact.
#
# Exit codes: 0 up to date or generated, 1 drift/failure, 2 usage/config error.

set -euo pipefail

die() {
  printf 'error: %s\n' "$*" >&2
  exit 2
}

usage() {
  awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "$0"
  exit "${1:-2}"
}

MODE=${1:-}
case "$MODE" in
  generate | check) shift ;;
  -h | --help | help) usage 0 ;;
  '') usage 2 ;;
  *) die "unknown mode '$MODE' (expected generate or check)" ;;
esac

if ((BASH_VERSINFO[0] < 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] < 4))); then
  die "bash 4.4+ is required"
fi

ROOT=${PROJECT_ROOT:-$(git rev-parse --show-toplevel 2>/dev/null || pwd)}
ROOT=$(cd "$ROOT" && pwd -P)
cd "$ROOT"

ABOUT_BIN=${CARGO_ABOUT:-cargo-about}
command -v "$ABOUT_BIN" >/dev/null 2>&1 ||
  die "cargo-about not found. Install: cargo install --locked --features cli cargo-about --version 0.9.3"
command -v cargo >/dev/null 2>&1 || die "cargo not found"

JQ_BIN=${JQ:-jq}
command -v "$JQ_BIN" >/dev/null 2>&1 ||
  die "jq not found. Install it from https://jqlang.github.io/jq/"

CONFIG=${ABOUT_CONFIG:-$ROOT/about.toml}
[ -f "$CONFIG" ] || die "missing $CONFIG"

if [ "$MODE" = check ] && [ ! -f "$ROOT/Cargo.lock" ]; then
  die "check mode requires Cargo.lock; run 'cargo generate-lockfile' and commit it, or run generate"
fi

STAGE_PARENT=${LICENSE_STAGE_DIR:-$ROOT/target}
mkdir -p "$STAGE_PARENT" || die "cannot create stage directory: $STAGE_PARENT"
STAGE_ROOT="$STAGE_PARENT/rust-license-artifacts.$$"
rm -rf "$STAGE_ROOT"
mkdir -p "$STAGE_ROOT" || die "cannot create stage directory: $STAGE_ROOT"
trap 'rm -rf "$STAGE_ROOT"' EXIT

# Convert a path reported by cargo (Windows drive letter on Git Bash) to the
# physical POSIX form used for comparisons. Missing files keep their shape and
# are reported by the caller.
to_posix_path() {
  local path=$1
  local dir
  local base
  [ -n "$path" ] || {
    printf ''
    return 0
  }
  path=${path//\\//}
  dir=$(dirname "$path")
  base=$(basename "$path")
  if [ -d "$dir" ]; then
    printf '%s/%s\n' "$(cd "$dir" && pwd -P)" "$base"
  else
    printf '%s\n' "$path"
  fi
}

# Compare physical paths instead of strings. Git Bash exposes the same directory
# as both /c/... and /tmp/..., so a string prefix check produces false
# "outside the project" warnings on Windows.
path_is_under() {
  local path=$1
  local parent=$2
  local dir
  [ -n "$path" ] || return 1
  if [ -d "$path" ]; then
    dir=$(cd "$path" && pwd -P) || return 1
  else
    dir=$(cd "$(dirname "$path")" 2>/dev/null && pwd -P) || return 1
  fi
  while :; do
    if [ "$dir" -ef "$parent" ]; then
      return 0
    fi
    [ "$dir" = "/" ] && return 1
    dir=$(dirname "$dir")
  done
}

# ---------------------------------------------------------------------------
# Package metadata
# ---------------------------------------------------------------------------

metadata_json="$STAGE_ROOT/metadata.json"
metadata_args=()
if [ "$MODE" = check ] && [ -f "$ROOT/Cargo.lock" ]; then
  metadata_args+=(--locked)
else
  # Generation may add or remove workspace members. Resolve the lock file once
  # with the full dependency graph before the per-member runs use --locked.
  lock_before="$STAGE_ROOT/Cargo.lock.before"
  if [ -f "$ROOT/Cargo.lock" ]; then
    cp "$ROOT/Cargo.lock" "$lock_before"
  fi
  if ! cargo metadata --format-version 1 --quiet >/dev/null; then
    die "cargo metadata failed while resolving Cargo.lock"
  fi
  if [ ! -f "$lock_before" ] && [ -f "$ROOT/Cargo.lock" ]; then
    printf 'note: Cargo.lock was created; commit it with the regenerated files\n' >&2
  elif [ -f "$lock_before" ] && ! cmp -s "$lock_before" "$ROOT/Cargo.lock"; then
    printf 'note: Cargo.lock was updated; commit it with the regenerated files\n' >&2
  fi
fi

if ! cargo metadata --no-deps --format-version 1 --quiet "${metadata_args[@]}" >"$metadata_json"; then
  die "cargo metadata --no-deps failed"
fi

if ! "$JQ_BIN" -e '.packages | type == "array"' "$metadata_json" >/dev/null; then
  die "cargo metadata returned an unexpected JSON shape"
fi

package_dirs=()
package_names=()
package_licenses=()
package_license_files=()

packages_tsv="$STAGE_ROOT/packages.tsv"
if ! "$JQ_BIN" -r \
  '.packages[] | [.manifest_path, .name, (.license // ""), (.license_file // "")] | @tsv' \
  "$metadata_json" >"$packages_tsv"; then
  die "failed to parse cargo metadata with jq"
fi

while IFS= read -r line; do
  line=${line%$'\r'}
  IFS=$'\t' read -r manifest name license license_file <<<"$line"
  manifest=${manifest//\\//}
  license_file=${license_file//\\//}
  dir=$(dirname "$manifest")
  dir=$(cd "$dir" && pwd -P) || die "cannot resolve package directory: $dir"
  # cargo metadata reports license_file relative to the package root (unless it
  # is already absolute). Resolve it before any path comparison.
  case "$license_file" in
    '') ;;
    /* | [A-Za-z]:/*) ;;
    *) license_file="$dir/$license_file" ;;
  esac
  license_file=$(to_posix_path "$license_file")
  package_dirs+=("$dir")
  package_names+=("$name")
  package_licenses+=("$license")
  package_license_files+=("$license_file")
done <"$packages_tsv"

[ "${#package_dirs[@]}" -gt 0 ] || die "cargo metadata returned no packages"

# ---------------------------------------------------------------------------
# Project license files
# ---------------------------------------------------------------------------

license_files=()

add_license_file() {
  local file=$1
  local existing
  local base
  local lower
  [ -n "$file" ] || return 0
  if [ -L "$file" ] && [ ! -e "$file" ]; then
    printf 'warning: skipping broken license symlink: %s\n' "$file" >&2
    return 0
  fi
  [ -f "$file" ] || return 0
  base=$(basename "$file")
  for existing in "${license_files[@]-}"; do
    [ -n "$existing" ] || continue
    if [ "$existing" -ef "$file" ]; then
      return 0
    fi
    if [ "$(basename "$existing")" = "$base" ]; then
      die "two license files would be copied as '$base': $existing and $file"
    fi
  done
  lower=$(printf '%s' "$base" | tr '[:upper:]' '[:lower:]')
  case "$lower" in
    *third*party* | *thirdparty* | *dependenc* | *vendor*)
      printf 'warning: %s looks like third-party attribution, not the project license; verify it\n' "$file" >&2
      ;;
  esac
  license_files+=("$file")
}

if [ "${SKIP_LICENSE_COPY:-0}" != "1" ]; then
  # Conventional names at the project root. Include symlinks: monorepos often
  # link LICENSE files instead of duplicating them.
  while IFS= read -r file; do
    add_license_file "$file"
  done < <(
    find "$ROOT" -maxdepth 1 \( -type f -o -type l \) \
      \( -iname 'LICENSE' -o -iname 'LICENSE.*' -o -iname 'LICENSE-*' \
      -o -iname 'COPYING' -o -iname 'COPYING.*' \) -print | LC_ALL=C sort
  )

  # A root package may declare a custom license-file name (for example
  # legal/TERMS.md). It is the project license even though it is not named
  # LICENSE*. Add it explicitly.
  for i in "${!package_dirs[@]}"; do
    if [ "${package_dirs[$i]}" -ef "$ROOT" ]; then
      add_license_file "${package_license_files[$i]}"
    fi
  done

  # A virtual workspace can set [workspace.package] license-file. Each member
  # then reports the same shared file; it is outside the member directories but
  # under the project root. Add it once. Member-specific license files stay
  # with their member and are not copied to every crate.
  for i in "${!package_dirs[@]}"; do
    file=${package_license_files[$i]}
    [ -n "$file" ] || continue
    [ -f "$file" ] || continue
    if path_is_under "$file" "${package_dirs[$i]}"; then
      continue
    fi
    if path_is_under "$file" "$ROOT"; then
      add_license_file "$file"
    fi
  done

fi

# ---------------------------------------------------------------------------
# Members to process
# ---------------------------------------------------------------------------

member_dirs=()
member_names=()
member_licenses=()
member_license_files=()

add_member() {
  local dir=$1
  local name=""
  local license=""
  local license_file=""
  local matched=0
  local i
  local existing
  for i in "${!package_dirs[@]}"; do
    if [ "${package_dirs[$i]}" -ef "$dir" ]; then
      name=${package_names[$i]}
      license=${package_licenses[$i]}
      license_file=${package_license_files[$i]}
      matched=1
      break
    fi
  done
  if [ "$matched" -eq 0 ]; then
    name=$(basename "$dir")
  fi
  for existing in "${member_dirs[@]-}"; do
    [ -n "$existing" ] || continue
    if [ "$existing" -ef "$dir" ]; then
      return 0
    fi
  done
  member_dirs+=("$dir")
  member_names+=("$name")
  member_licenses+=("$license")
  member_license_files+=("$license_file")
}

if [ "$#" -gt 0 ]; then
  for dir in "$@"; do
    [ -f "$dir/Cargo.toml" ] || die "not a package directory: $dir"
    add_member "$(cd "$dir" && pwd -P)"
  done
else
  for i in "${!package_dirs[@]}"; do
    add_member "${package_dirs[$i]}"
  done
fi

[ "${#member_dirs[@]}" -gt 0 ] || die "no Cargo packages found"

# A workspace can be licensed per package instead of at the root. If there is
# no project-level license file, every selected member must bring its own
# license-file; otherwise there is nothing to package.
if [ "${SKIP_LICENSE_COPY:-0}" != "1" ] && [ "${#license_files[@]}" -eq 0 ]; then
  for i in "${!member_dirs[@]}"; do
    if [ -z "${member_license_files[$i]}" ]; then
      die "no LICENSE/COPYING file in $ROOT and ${member_names[$i]} has no license-file"
    fi
  done
  printf 'note: no project-level LICENSE file; every package declares its own license-file\n' >&2
fi

# The root package's license is only used for a warning; a virtual workspace has
# no root package, so the comparison is skipped there.
root_license=""
for i in "${!package_dirs[@]}"; do
  if [ "${package_dirs[$i]}" -ef "$ROOT" ]; then
    root_license=${package_licenses[$i]}
    break
  fi
done

# ---------------------------------------------------------------------------
# NOTICE renderer
# ---------------------------------------------------------------------------

if [ -n "${NOTICE_JQ:-}" ]; then
  cp "$NOTICE_JQ" "$STAGE_ROOT/notice.jq" || die "cannot read NOTICE_JQ: $NOTICE_JQ"
else
  cat >"$STAGE_ROOT/notice.jq" <<'JQ'
def external_crates:
  [.crates[]?
   | select(.package != null)
   | select((.package.source // "") != "")]
  | sort_by(.package.name, .package.version);

def external_licenses:
  [.licenses[]?
   | select(any(.used_by[]?; (.crate != null and (.crate.source // "") != "")))]
  | sort_by(.id, .name);

def component_lines:
  external_crates
  | map(
      "* \(.package.name) \(.package.version)\n" +
      "  License: \(.license // "UNKNOWN")" +
      (if (.package.repository // "") != ""
       then "\n  Source: \(.package.repository)"
       else "" end) + "\n"
    );

def license_blocks:
  external_licenses
  | map(
      ("=" * 80) + "\n" +
      "\(.name) (\(.id))\n" +
      ("=" * 80) + "\n\n" +
      ([.used_by[]?
        | select(.crate != null)
        | select((.crate.source // "") != "")
        | "- \(.crate.name) \(.crate.version)"] | join("\n")) +
      "\n\n" +
      (.text // "") + "\n"
    );

def header:
  [
    "\($project) - THIRD-PARTY SOFTWARE NOTICES",
    "Generated by cargo-about from Cargo.lock; do not edit by hand.",
    ""
  ];

if (external_crates | length) == 0 then
  header + ["This package has no third-party dependencies."]
else
  header + [
    "Third-party components: \(external_crates | length)",
    "",
    ("-" * 80),
    "COMPONENTS",
    ("-" * 80),
    ""
  ] + (component_lines) + [
    "",
    ("-" * 80),
    "LICENSE TEXTS",
    ("-" * 80),
    ""
  ] + (license_blocks)
end
| join("\n")
JQ
fi

locked_args=()
if [ -f "$ROOT/Cargo.lock" ]; then
  locked_args+=(--locked)
fi

about_args=(--all-features)
if [ "${CARGO_ABOUT_ARGS+x}" = "x" ]; then
  read -r -a about_args <<<"$CARGO_ABOUT_ARGS"
fi

SENTINEL='===== BEGIN GENERATED THIRD-PARTY NOTICES ====='

failures=0
updates=0

# ---------------------------------------------------------------------------
# Per-package work
# ---------------------------------------------------------------------------

for i in "${!member_dirs[@]}"; do
  member=${member_dirs[$i]}
  name=${member_names[$i]}
  member_license=${member_licenses[$i]}
  member_license_file=${member_license_files[$i]}
  printf '== %s ==\n' "$name"

  if ! path_is_under "$member" "$ROOT"; then
    printf '  warning    package directory is outside PROJECT_ROOT\n' >&2
  fi

  if [ -n "$root_license" ] && [ -n "$member_license" ] &&
    [ "$member_license" != "$root_license" ]; then
    printf '  warning    license "%s" differs from root package "%s"\n' \
      "$member_license" "$root_license" >&2
  fi

  # -------------------------------------------------------------------------
  # LICENSE
  # -------------------------------------------------------------------------

  if [ "${SKIP_LICENSE_COPY:-0}" != "1" ]; then
    if [ -n "$member_license_file" ]; then
      if [ -f "$member_license_file" ]; then
        printf '  %-16s declared\n' "$(basename "$member_license_file")"
        if ! path_is_under "$member_license_file" "$ROOT"; then
          printf '  warning    license-file is outside PROJECT_ROOT\n' >&2
        fi
      elif [ -e "$member_license_file" ] || [ -L "$member_license_file" ]; then
        printf '  %-16s not a regular file: %s\n' 'license-file' "$member_license_file"
        failures=$((failures + 1))
      else
        printf '  %-16s missing: %s\n' 'license-file' "$member_license_file"
        failures=$((failures + 1))
      fi
    elif [ ! "$member" -ef "$ROOT" ]; then
      for src in "${license_files[@]}"; do
        file_name=$(basename "$src")
        dest="$member/$file_name"
        if [ -f "$dest" ] && cmp -s "$src" "$dest"; then
          printf '  %-16s ok\n' "$file_name"
        elif [ -e "$dest" ] || [ -L "$dest" ]; then
          if [ "$MODE" = generate ] && [ -f "$dest" ]; then
            cp "$src" "$dest"
            printf '  %-16s updated\n' "$file_name"
            updates=$((updates + 1))
          elif [ "$MODE" = check ] && [ -f "$dest" ]; then
            printf '  %-16s differs from %s/%s\n' "$file_name" "$ROOT" "$file_name"
            failures=$((failures + 1))
          else
            printf '  %-16s not a regular file: %s\n' "$file_name" "$dest"
            failures=$((failures + 1))
          fi
        else
          if [ "$MODE" = generate ]; then
            cp "$src" "$dest"
            printf '  %-16s created\n' "$file_name"
            updates=$((updates + 1))
          else
            printf '  %-16s missing\n' "$file_name"
            failures=$((failures + 1))
          fi
        fi
      done
    fi
  fi

  # -------------------------------------------------------------------------
  # NOTICE
  # -------------------------------------------------------------------------

  notice="$member/NOTICE"
  if { [ -e "$notice" ] || [ -L "$notice" ]; } && [ ! -f "$notice" ]; then
    printf '  NOTICE           not a regular file: %s\n' "$notice"
    failures=$((failures + 1))
    continue
  fi

  json_out="$STAGE_ROOT/$i.json"
  generated_notice="$STAGE_ROOT/$i.NOTICE"
  if ! "$ABOUT_BIN" generate \
    --config "$CONFIG" \
    --manifest-path "$member/Cargo.toml" \
    --format json \
    --output-file "$json_out" \
    --fail \
    "${about_args[@]}" "${locked_args[@]}"; then
    printf '  NOTICE           cargo-about failed\n'
    failures=$((failures + 1))
    continue
  fi

  if ! "$JQ_BIN" -r --arg project "${PROJECT_NAME:-$name}" \
    -f "$STAGE_ROOT/notice.jq" "$json_out" >"$generated_notice"; then
    printf '  NOTICE           renderer failed after cargo-about output\n'
    failures=$((failures + 1))
    continue
  fi

  expected_notice="$STAGE_ROOT/$i.expected"
  prefix="$STAGE_ROOT/$i.prefix"
  : >"$prefix"
  if [ -f "$notice" ]; then
    awk -v sentinel="$SENTINEL" 'index($0, sentinel) { exit } { print }' "$notice" >"$prefix"
  fi

  {
    if [ -s "$prefix" ]; then
      cat "$prefix"
      # Never glue the sentinel onto a hand-written last line that lacks a
      # trailing newline.
      if [ "$(tail -c 1 "$prefix" | wc -l)" -eq 0 ]; then
        printf '\n'
      fi
    fi
    printf '%s\n' "$SENTINEL"
    cat "$generated_notice"
  } >"$expected_notice"

  if [ ! -f "$notice" ]; then
    if [ "$MODE" = generate ]; then
      cp "$expected_notice" "$notice"
      printf '  NOTICE           created\n'
      updates=$((updates + 1))
    else
      printf '  NOTICE           missing\n'
      failures=$((failures + 1))
    fi
  elif cmp -s "$expected_notice" "$notice"; then
    printf '  NOTICE           ok\n'
  else
    if [ "$MODE" = generate ]; then
      cp "$expected_notice" "$notice"
      printf '  NOTICE           updated\n'
      updates=$((updates + 1))
    else
      printf '  NOTICE           differs\n'
      diff -u "$notice" "$expected_notice" | sed -n '1,20p' || true
      failures=$((failures + 1))
    fi
  fi
done

if [ "$MODE" = generate ]; then
  printf '\n%d file(s) written.\n' "$updates"
  if [ "$failures" -gt 0 ]; then
    printf '%d package(s) could not be processed (see above).\n' "$failures" >&2
    exit 1
  fi
else
  if [ "$failures" -gt 0 ]; then
    printf '\n%d artifact problem(s). Run: %s generate\n' "$failures" "${BASH_SOURCE[0]}" >&2
    exit 1
  fi
  printf '\nAll LICENSE and NOTICE files are up to date.\n'
fi
