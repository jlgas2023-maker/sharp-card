#!/bin/bash
# Step 2: the one-time setup. It fixes, for good, the six tokens a card buys and the web
# address wallets read card names and pictures from, and makes the collection NFT.
# Nothing written here can be changed later, not even by you, so the script first checks
# that the web address already serves the collection and that each mint is the token it
# should be. About 0.02 SOL, shown exactly before you are asked.
source "$(dirname "$0")/common.sh"
verified_build
deployed || die "the program is not deployed (step 1)"
onchain_matches_build
read_config
if [ -n "$CONFIG_DATA" ]; then
  tool check-config "$CONFIG_DATA" "$MINTS" "$BASE_URI" || die "the setup on chain is not the one in launch/common.sh"
  echo "already set up, with exactly these six tokens and $BASE_URI"
  exit 0
fi
[ "$(program_authority)" = "$ME" ] || die "your wallet is not the program's upgrade authority, and only it can do the setup"

# On mainnet the address checked is always the one that is written. A rehearsal has no
# web server at that name and may point the check at a local one.
CHECK_URI="$BASE_URI"
if [ -z "$ON_MAINNET" ] && [ -n "${REHEARSAL_URI:-}" ]; then CHECK_URI="$REHEARSAL_URI"; echo "REHEARSAL: checking $CHECK_URI in place of $BASE_URI"; fi
chain collection "$CHECK_URI" "SHARP Vault Cards" SHARPCARD || die "the collection address does not work yet. It becomes permanent in this step, so nothing was sent."
chain mints "$MINTS" "$SYMBOLS" || die "a mint is not the expected token. Nothing was sent."

echo "PERMANENT, metadata base address: $BASE_URI"
echo "PERMANENT, the six tokens in the order above"
# Run on the node without sending, to see that it works and what it costs.
BEFORE=$(chain balance "$ME")
TX=$(tool init "$PAYER" "$MINTS" "$BASE_URI" "$(chain blockhash)" "$PRIORITY_MICRO_LAMPORTS")
AFTER=$(chain simulate "$TX" "$ME") || die "the setup would fail. Nothing was sent."
echo "cost:     $(sol $((BEFORE - AFTER))) SOL (rent and Metaplex's 0.01 SOL fee; it does not come back)"
ask "Write the permanent setup?"
# A fresh blockhash: the first one may have run out while the prompt was open.
chain send "$(tool init "$PAYER" "$MINTS" "$BASE_URI" "$(chain blockhash)" "$PRIORITY_MICRO_LAMPORTS")"
read_config
[ -n "$CONFIG_DATA" ] || die "the setup is not on chain"
tool check-config "$CONFIG_DATA" "$MINTS" "$BASE_URI" || die "the setup on chain is not what was asked for"
echo "Step 2 done. Next: ./launch/3_lookup_table.sh"
