#!/bin/bash
# Step 4: the public "verified build" record. Two things, both signed by your wallet or
# sent in its name:
#   1. writes a small on-chain record (about 0.002 SOL) saying which repository, commit
#      and build settings produce this program;
#   2. asks the public verifier (verify.osec.io, run by OtterSec) to rebuild that commit
#      and compare. When it agrees, explorers show the program as verified.
# Needs no Docker on this Mac: the script checks that the program on chain has the
# recorded hash, and the rebuild happens on the verifier's side.
source "$(dirname "$0")/common.sh"
deployed || die "the program is not deployed (step 1)"
verified_build
onchain_matches_build
if solana-verify get-program-pda -u "$RPC" --program-id "$PROGRAM_ID" --signer "$ME" >"$TMP/pda" 2>/dev/null && grep -q "$VERIFIED_COMMIT" "$TMP/pda"; then
  echo "the on-chain verify record already exists:"; cat "$TMP/pda"
else
  [ "$(program_authority)" = "$ME" ] || die "your wallet is not the program's upgrade authority, so it cannot sign the record"
  # The recorded commit must be public and hold this program.
  chain source "$SOURCE_REPO" "$VERIFIED_COMMIT" "$PROGRAM_ID" || die "the recorded commit is not in the public repository. Nothing was sent."
  echo "program:  $PROGRAM_ID"
  echo "hash:     $VERIFIED_HASH (on chain, matches the recorded build)"
  echo "source:   $SOURCE_REPO at commit $VERIFIED_COMMIT"
  echo "build:    $VERIFY_IMAGE, --arch v3, library sharp_card"
  echo "cost:     about 0.002 SOL"
  enough 5000000
  ask "Write the verify record on chain?"
  # solana-verify wants a Solana CLI settings file even when the wallet and cluster
  # are given; a temporary one is written here so nothing on this Mac is changed.
  printf 'json_rpc_url: "%s"\nwebsocket_url: ""\nkeypair_path: "%s"\naddress_labels: {}\ncommitment: "confirmed"\n' "$RPC" "$PAYER" > "$TMP/cli.yml"
  solana-verify verify-from-repo -c "$TMP/cli.yml" -u "$RPC" -k "$PAYER" --program-id "$PROGRAM_ID" "$SOURCE_REPO" \
    --commit-hash "$VERIFIED_COMMIT" --library-name sharp_card --arch v3 -b "$VERIFY_IMAGE" --skip-build -y
fi
[ -n "$ON_MAINNET" ] || { echo "not mainnet: skipping the public verifier"; echo "Step 4 done (record only)."; exit 0; }
ask "Ask the public verifier (verify.osec.io) to rebuild and compare? No transaction, no cost."
solana-verify remote submit-job -u "$RPC" --program-id "$PROGRAM_ID" --uploader "$ME"
echo "Step 4 done. Check any time: https://verify.osec.io/status/$PROGRAM_ID"
echo "Next: one real card with a small amount, all the way through. See 'Launch order' in README.md."
