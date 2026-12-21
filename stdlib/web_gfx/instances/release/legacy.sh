# SPDX-License-Identifier: Apache-2.0
# The certified gates rebuild in place. Run them only in an isolated tree
# including the Git tags and the prebuilt verifier used by M-015.
set -euo pipefail
copy="$1/legacy"
mkdir "$copy"
rsync -a --exclude='target/' --exclude='.lake/' --exclude='node_modules/' ./ "$copy/"
bin=platform/verify_ir_tv/target/release/vuro-verify-ir
mkdir -p "$copy/$(dirname "$bin")"
cp -p "$bin" "$copy/$bin"
cd "$copy"
unset CARGO_TARGET_DIR GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE
export CARGO_NET_OFFLINE=true
# VGL-005 includes VGL-001 through VGL-004, M-014 and M-017.
bash verify/gates/VGL-005.sh
