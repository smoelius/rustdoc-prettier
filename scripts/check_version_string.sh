#! /bin/bash

# set -x
set -euo pipefail

export PRETTIER_IS_INSTALLED="${PRETTIER_IS_INSTALLED:=$(prettier --version >/dev/null && echo true)}"

VERSION="$(cargo run -- --version)"

echo "VERSION='$VERSION'"

if [[ "$PRETTIER_IS_INSTALLED" = 'true' ]]; then
    expr "$VERSION" : '^rustdoc-prettier [0-9.]\{1,\} (using prettier [0-9.]\{1,\})$' >/dev/null
else
    expr "$VERSION" : '^rustdoc-prettier [0-9.]\{1,\} (using npx [0-9.]\{1,\})$' >/dev/null
fi
