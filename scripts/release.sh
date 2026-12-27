#!/usr/bin/env bash
# Releases the version in Cargo.toml from this Mac: GitHub, crates.io, npm and Homebrew.
#
#   scripts/release.sh --check   # build and check everything, publish nothing
#   scripts/release.sh           # release, or finish a release that stopped halfway
#
# It holds no secrets and reads none: gh, cargo and npm use their own logins.
# Only committed files are built. The code that runs during a build cannot read
# the home folder or reach the network, and nothing is published when a file
# names this Mac, its user or its folders.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD

RUST_IMAGE="rust:1.100-bookworm@sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d"
SCAN_IMAGE="ghcr.io/gitleaks/gitleaks:v8.30.1@sha256:c00b6bd0aeb3071cbcb79009cb16a60dd9e0a7c60e2be9ab65d25e6bc8abbb7f"
NEWEST_GLIBC=2.34 # Ubuntu 22.04, Debian 12 and later

CHECK=
[ "${1:-}" = --check ] && CHECK=1
stop() { echo "release: $*" >&2; exit 1; }
step() { echo "==> $*"; }

[ "$(uname -sm)" = "Darwin arm64" ] || stop "needs a Mac with Apple Silicon"
for tool in docker gh jq npm rustup; do command -v "$tool" >/dev/null || stop "$tool is not installed"; done
docker info >/dev/null 2>&1 || stop "Docker is not running"

TOOL=$(jq -r '.bin | keys[0]' npm/package.json)
PACKAGE=$(jq -r .name npm/package.json) # npm may know the tool by another name
REPO="pzzaworks/$TOOL"
CRATES=$(cargo metadata --no-deps --format-version 1 --locked | jq -r '.packages[] | "\(.name) \(.version)"')
VERSION=$(awk -v name="$TOOL" '$1 == name { print $2 }' <<<"$CRATES")
TAG="v$VERSION"
[ -n "$VERSION" ] || stop "found no version for $TOOL"

if [ -z "$CHECK" ]; then
  [ -z "$(git status --porcelain)" ] || stop "commit or remove your changes first"
  git fetch --quiet --tags origin main
  [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ] || stop "HEAD is not the pushed main branch"
fi

WORK=$(cd "$(mktemp -d)" && pwd -P)
trap 'rm -rf "$WORK"' EXIT
mkdir "$WORK"/{src,out,home,tmp,cargo,npm,tap}

# Runs a command without this shell's variables, the home folder (the Rust
# toolchain aside) and the keychain. "offline" also takes away the network.
TOOLCHAIN=$(dirname "$(rustup which cargo)")
boxed() {
  local network=""
  [ "$1" = offline ] && network='(deny network*)'
  shift
  env -i PATH="$TOOLCHAIN:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$WORK/home" TMPDIR="$WORK/tmp" \
    CARGO_HOME="$WORK/cargo" CARGO_TARGET_DIR="$WORK/target" RUSTFLAGS="--remap-path-prefix=$WORK=/build" \
    sandbox-exec -p "(version 1)(allow default)$network
      (deny mach-lookup (global-name \"com.apple.SecurityServer\"))
      (deny file-read-data file-write* (subpath \"$HOME\"))
      (allow file-read-data (subpath \"${RUSTUP_HOME:-$HOME/.rustup}\"))" "$@"
}

crates_to_publish() {
  local name version
  while read -r name version; do
    [ "$(curl -s -o /dev/null -m 20 -A release-check -w '%{http_code}' "https://crates.io/api/v1/crates/$name/$version")" = 200 ] || echo "-p $name"
  done <<<"$CRATES"
}

build() {
  git archive HEAD | tar -x -C "$WORK/src"

  step "Building and testing for macOS"
  (
    cd "$WORK/src"
    boxed online cargo fetch --quiet --locked
    boxed offline cargo test --quiet --workspace --locked --offline
    boxed offline cargo build --quiet --release --locked --offline -p "$TOOL"
  )
  cp "$WORK/target/release/$TOOL" "$WORK/out/$TOOL-aarch64-apple-darwin"

  # The committed files are all the container gets. It has no folder of this Mac.
  step "Building and testing for Linux, and scanning the source for secrets"
  docker build --quiet --platform linux/arm64 --provenance=false --build-arg "TOOL=$TOOL" \
    --output "type=local,dest=$WORK/linux" --file - "$WORK/src" >/dev/null <<DOCKERFILE
FROM $SCAN_IMAGE AS scan
COPY . /src
RUN --network=none gitleaks dir /src --redact --no-banner && touch /tmp/clean

FROM $RUST_IMAGE AS build
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends gcc-x86-64-linux-gnu libc6-dev-amd64-cross >/dev/null
RUN rustup target add x86_64-unknown-linux-gnu
ENV CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc
WORKDIR /src
COPY . .
RUN cargo fetch --locked
RUN --network=none cargo test --quiet --workspace --locked --offline
ARG TOOL
RUN --network=none mkdir /out && for target in aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu; do \
  cargo build --quiet --release --locked --offline -p "\$TOOL" --target "\$target" && \
  cp "target/\$target/release/\$TOOL" "/out/\$TOOL-\$target" || exit 1; done
RUN --network=none "/out/\$TOOL-aarch64-unknown-linux-gnu" --version > /out/arm64.version && \
  /usr/x86_64-linux-gnu/lib/ld-linux-x86-64.so.2 --library-path /usr/x86_64-linux-gnu/lib "/out/\$TOOL-x86_64-unknown-linux-gnu" --version > /out/x64.version

FROM scratch
COPY --from=scan /tmp/clean /
COPY --from=build /out /
DOCKERFILE
  mv "$WORK/linux/$TOOL"-* "$WORK/out/"

  step "Checking the files"
  local file glibc
  boxed offline "$WORK/out/$TOOL-aarch64-apple-darwin" --version > "$WORK/linux/mac.version"
  for file in mac arm64 x64; do
    [ "$(cat "$WORK/linux/$file.version")" = "$TOOL $VERSION" ] || stop "the $file build does not say it is $TOOL $VERSION"
  done
  for file in "$WORK/out/$TOOL"-*-linux-gnu; do
    glibc=$(LC_ALL=C grep -aoE 'GLIBC_[0-9.]+' "$file" | sed 's/GLIBC_//' | sort -V | tail -1)
    [ "$(printf '%s\n' "$glibc" "$NEWEST_GLIBC" | sort -V | tail -1)" = "$NEWEST_GLIBC" ] || stop "$(basename "$file") needs glibc $glibc"
  done

  cp -R "$WORK/src/npm/." "$WORK/src/README.md" "$WORK/src/LICENSE" "$WORK/src/crates/sessions/src/opencode.mjs" "$WORK/npm/"
  nothing_private "$WORK/out" "$WORK/npm"

  (cd "$WORK/out" && gzip -9 -n "$TOOL"-* && shasum -a 256 "$TOOL"-*.gz > SHA256SUMS)
  jq --arg version "$VERSION" --argjson sums "$(jq -Rn '[inputs | split("  ") | { (.[1]): .[0] }] | add' "$WORK/out/SHA256SUMS")" \
    '.version = $version | .checksums = $sums' "$WORK/src/npm/package.json" > "$WORK/npm/package.json"
  (cd "$WORK/out" && npm pack --silent --ignore-scripts "$WORK/npm" >/dev/null)
  [ "$(tar -tzf "$WORK/out/$PACKAGE-$VERSION.tgz" | LC_ALL=C sort | tr '\n' ' ')" = "package/LICENSE package/README.md package/opencode.mjs package/package.json package/plugin.mjs package/program.mjs package/run.mjs " ] ||
    stop "the npm package holds files it should not"

  local missing
  missing=$(crates_to_publish)
  if [ -n "$missing" ]; then
    step "Checking the crates"
    # shellcheck disable=SC2086
    (cd "$WORK/src" && boxed online cargo publish --quiet --dry-run --locked $missing)
  fi
}

# Stops when a file names this Mac, its user or its folders. Says which file, not what it found.
nothing_private() {
  local words=("$HOME" "$WORK" /var/folders/ "$(scutil --get LocalHostName)" "$(git config user.email || echo "$HOME")") args=() word found
  for word in "${words[@]}"; do args+=(-e "$word"); done
  found=$({ LC_ALL=C grep -rlaiF "${args[@]}" "$@"; LC_ALL=C grep -rlawF -e "$(id -un)" "$@"; } | sort -u || true)
  [ -z "$found" ] || stop "these name this Mac or its user, so nothing was published:"$'\n'"$found"
}

published() { [ "$(gh release view "$TAG" -R "$REPO" --json isDraft --jq .isDraft 2>/dev/null)" = false ]; }

if [ -n "$CHECK" ]; then
  build
  step "$TOOL $VERSION is ready. Nothing was published."
  cat "$WORK/out/SHA256SUMS"
  exit
fi

# The files of a public release never change: npm and Homebrew hold their checksums.
if published; then
  step "$TAG is on GitHub already, going on with the rest"
  gh release download "$TAG" -R "$REPO" --dir "$WORK/out" --pattern '*.tgz'
else
  build
  step "Publishing $TAG on GitHub"
  git rev-parse --quiet --verify "refs/tags/$TAG" >/dev/null || git tag -a "$TAG" -m "$TAG"
  [ "$(git rev-parse "$TAG^{commit}")" = "$(git rev-parse HEAD)" ] || stop "$TAG is another commit"
  git push --quiet origin "refs/tags/$TAG"
  gh release view "$TAG" -R "$REPO" >/dev/null 2>&1 || gh release create "$TAG" -R "$REPO" --draft --verify-tag --generate-notes --title "$TAG"
  gh release upload "$TAG" "$WORK/out"/* -R "$REPO" --clobber
  gh release edit "$TAG" -R "$REPO" --draft=false
fi

LEFT=()

step "crates.io"
missing=$(crates_to_publish)
if [ -z "$missing" ]; then
  echo "has $VERSION"
elif ! git diff --quiet "$TAG" HEAD -- crates Cargo.toml Cargo.lock; then
  LEFT+=("crates.io: the code changed after $TAG, publish it from that tag")
else
  # Built and checked above, so no code of a dependency runs next to the login.
  # shellcheck disable=SC2086
  cargo publish --quiet --locked --no-verify $missing || LEFT+=("crates.io: cargo login, then run this again")
fi

step "npm"
package="$WORK/out/$PACKAGE-$VERSION.tgz"
if [ "$(curl -s -o /dev/null -m 20 -w '%{http_code}' "https://registry.npmjs.org/$PACKAGE/$VERSION")" = 200 ]; then
  echo "has $VERSION"
else
  npm publish "$package" --access public --ignore-scripts || LEFT+=("npm: npm login, then run this again")
fi

step "Homebrew"
if gh repo clone pzzaworks/homebrew-tap "$WORK/tap" -- --quiet --depth 1 && (
  cd "$WORK/tap" && ./update.sh "$TOOL" "$VERSION" &&
    { git diff --quiet || { git commit --quiet -am "Update $TOOL to $VERSION" && git push --quiet; }; }
); then
  echo "has $VERSION"
else
  LEFT+=("Homebrew: run this again")
fi

if [ ${#LEFT[@]} -gt 0 ]; then
  echo "==> $TAG is on GitHub, but this is left:"
  printf '  %s\n' "${LEFT[@]}"
  exit 1
fi
step "Done: https://github.com/$REPO/releases/tag/$TAG"
