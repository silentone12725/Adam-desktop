#!/usr/bin/env bash
# Inventory every Go test, fuzz target, benchmark and example in the engine
# module, for the default build and for -tags adamplay_backend (union; tests
# that exist only with the tag are marked). Nothing is run: `go test -list`
# only builds the test binary and prints names.
#
# Output (TSV, sorted, stable): engine-rs/parity/go-tests.tsv, or $1.
# Columns: package  test  kind  file  line  tag_only  constraint
#   file is relative to the repo root; tag_only is 1 or 0; constraint is the
#   file's //go:build expression ("-" if none).
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
out=${1:-$root/engine-rs/parity/go-tests.tsv}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export LC_ALL=C
mkdir -p "$(dirname "$out")"
cd "$root/engine"

# The tagged build links libdrm_client. When it has not been built, link
# against an empty stand-in: the binary is only asked for test names.
if [ -f "$root/drm/libdrm_client.so" ]; then
  libdir=$root/drm
  ldextra=
else
  libdir=$tmp/stub
  mkdir -p "$libdir"
  : >"$libdir/e.c"
  gcc -shared -o "$libdir/libdrm_client.so" "$libdir/e.c"
  ldextra='-Wl,--unresolved-symbols=ignore-all'
fi
# The repo path may contain a space, which cgo's -L cannot take.
ln -sfT "$libdir" "$tmp/drmlib"
tagld="-L$tmp/drmlib $ldextra -Wl,-rpath,$tmp/drmlib"

# pkg <TAB> dir <TAB> test files, for every package that has any
pkgs() { # $1 = tags, $2 = GOOS (empty: host)
  GOOS=$2 CGO_ENABLED=1 go list -tags "$1" -f '{{if or .TestGoFiles .XTestGoFiles}}{{.ImportPath}}{{"\t"}}{{.Dir}}{{"\t"}}{{join .TestGoFiles " "}} {{join .XTestGoFiles " "}}{{end}}' ./...
}

# $1 = tags, $2 = output file with: pkg <TAB> name <TAB> file <TAB> line,
# $3 = GOOS (empty: host). Another GOOS cannot run a test binary, so for it
# the names come from the source (the same ^func Test|Fuzz|Benchmark|Example
# set `-list` prints, minus TestMain).
collect() {
  local tags=$1 res=$2 goos=${3:-}
  : >"$res"
  pkgs "$tags" "$goos" | while IFS=$'\t' read -r pkg dir files; do
    local names f n
    if [ -n "$goos" ]; then
      names=$(for f in $files; do grep -hoE '^func (Test|Fuzz|Benchmark|Example)[A-Za-z0-9_]*' "$dir/$f" | cut -d' ' -f2; done | grep -vx TestMain | sort -u || true)
    else
      if ! listing=$(CGO_LDFLAGS=$tagld go test -tags "$tags" -list '.*' "$pkg" </dev/null); then
        echo "go test -list failed for $pkg (tags: ${tags:-none})" >&2
        touch "$tmp/failed"
      fi
      names=$(grep -E '^(Test|Fuzz|Benchmark|Example)' <<<"$listing" || true)
    fi
    [ -n "$names" ] || continue
    for f in $files; do
      grep -nE '^func (Test|Fuzz|Benchmark|Example)[A-Za-z0-9_]*\(' "$dir/$f" 2>/dev/null |
        sed -E 's/^([0-9]+):func ([A-Za-z0-9_]+)\(.*/\2\t\1/' |
        while IFS=$'\t' read -r n l; do
          printf '%s\t%s\t%s\t%s\n' "$pkg" "$n" "${dir#"$root"/}/$f" "$l"
        done
    done | sort -u >"$tmp/defs"
    # keep only the names `go test -list` reported (drops helpers)
    while IFS= read -r n; do
      awk -F'\t' -v p="$pkg" -v n="$n" '$1==p && $2==n {print; found=1; exit} END{ if(!found) printf "%s\t%s\t?\t0\n", p, n }' "$tmp/defs"
    done <<<"$names" >>"$res"
  done
}

# Passes after the first only add rows the default build lacks (tag_only=1).
alltags=adamplay_backend,drmlive,itunlive
collect "" "$tmp/default"
collect adamplay_backend "$tmp/tagged"
# The live tags need credentials and fail to build here, so those two
# passes read names from the source instead of building.
collect "$alltags" "$tmp/live" linux
collect "$alltags" "$tmp/windows" windows
[ ! -e "$tmp/failed" ] || { echo "inventory incomplete" >&2; exit 1; }

constraint() { # $1 = repo-relative file
  local c
  c=$(grep -m1 -E '^//go:build ' "$root/$1" | sed 's|^//go:build ||' || true)
  # a file name suffix is an implicit constraint too
  case "$1" in
    *_windows_test.go) [[ $c == *windows* ]] || c="${c:+$c && }windows" ;;
    *_linux_test.go) [[ $c == *linux* ]] || c="${c:+$c && }linux" ;;
    *_darwin_test.go) [[ $c == *darwin* ]] || c="${c:+$c && }darwin" ;;
  esac
  printf '%s' "${c:--}"
}

# union: default rows are tag_only=0; tagged rows missing from default are 1
{
  sed 's/$/\t0/' "$tmp/default"
  awk -F'\t' '{k=$1 FS $2} !(k in seen){seen[k]=1; if (FILENAME != ARGV[1]) print $0 "\t1"}' "$tmp/default" "$tmp/tagged" "$tmp/live" "$tmp/windows"
} | while IFS=$'\t' read -r pkg name file line tagonly; do
  case $name in
    Test*) kind=Test ;;
    Fuzz*) kind=Fuzz ;;
    Benchmark*) kind=Benchmark ;;
    *) kind=Example ;;
  esac
  printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$pkg" "$name" "$kind" "$file" "$line" "$tagonly" "$(constraint "$file")"
done | sort -t$'\t' -k1,1 -k2,2 >"$out"

echo "wrote $(wc -l <"$out") rows to $out" >&2
