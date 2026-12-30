#!/bin/bash
# Builds the card program three ways and runs every test. Nothing here sends a
# transaction anywhere; the only network use is one read-only download of the
# Metaplex Token Metadata program if it is not on disk yet.
#   .build/deploy/sharp_card.so     the real program (only Jupiter v6 may be the swap program)
#   .build/test/sharp_card.so       same code, with the test swap program allowed as well
#   .build/test/card_test_prog.so   the test swap and transfer hook program
# Never deploy anything from .build/test.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="$HOME/.local/share/solana/install/active_release/bin:$HOME/.cargo/bin:$PATH"
OUT="${SHARP_CARD_OUT:-$PWD/.build}"
export SHARP_CARD_OUT="$OUT"
mkdir -p "$OUT/deploy" "$OUT/test"
# --arch v3: mainnet no longer accepts deploys of older program formats.
cargo build-sbf --manifest-path programs/sharp_card/Cargo.toml --arch v3 --sbf-out-dir "$OUT/deploy"
cargo build-sbf --manifest-path programs/sharp_card/Cargo.toml --features test-swap --arch v3 --sbf-out-dir "$OUT/test"
cargo build-sbf --manifest-path test-programs/card_test_prog/Cargo.toml --arch v3 --sbf-out-dir "$OUT/test"
if [ ! -f "$OUT/test/mpl_token_metadata.so" ]; then
  SISTER="${CARGO_TARGET_DIR:-../sharp_v2/target}/test-deploy/mpl_token_metadata.so"
  if [ -f "$SISTER" ]; then
    cp "$SISTER" "$OUT/test/mpl_token_metadata.so"
  else
    solana program dump -u https://api.mainnet-beta.solana.com metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s "$OUT/test/mpl_token_metadata.so"
  fi
fi
cargo test --manifest-path programs/sharp_card/Cargo.toml --features test-swap --test card "$@"
cargo test --manifest-path tools/card_client/Cargo.toml "$@"
