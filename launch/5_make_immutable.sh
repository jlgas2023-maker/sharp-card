#!/bin/bash
# Step 5, last and on its own: remove the upgrade authority so nobody can ever change the
# card program. After it a bug can never be fixed. There is no undo.
# It refuses until the chain itself shows one real card that went all the way on the
# program as it is now, after its last upgrade: paid in with an order (place_order), all
# six tokens bought through that order (fill_leg), at least one token sold through a sale
# order (place_sell_order, sell_leg), the rest withdrawn, closed.
#   ./launch/5_make_immutable.sh CARD_NUMBER
source "$(dirname "$0")/common.sh"
verified_build
deployed || die "the program is not deployed (step 1)"
# Whatever else is true, the code that is about to become permanent must be the
# recorded build, byte for byte.
onchain_matches_build
AUTH=$(program_authority)
if [ "$AUTH" = none ]; then echo "the program is already immutable, and it is the recorded verified build"; exit 0; fi
[ "$AUTH" = "$ME" ] || die "the upgrade authority is $AUTH, not your wallet"
read_config
[ -n "$CONFIG_DATA" ] || die "the setup (step 2) has not run, and it can never run after this step"
tool check-config "$CONFIG_DATA" "$MINTS" "$BASE_URI" || die "the setup on chain is not the one in launch/common.sh"

N="${1:-}"
[[ "$N" =~ ^[1-9][0-9]*$ ]] || die "give the number of the finished test card: ./launch/5_make_immutable.sh CARD_NUMBER"
CARD=$(tool card "$N")
echo "test card $N: $CARD"
[ "$(chain acct "$CARD")" = MISSING ] || die "card $N is still open. It has to be emptied and closed first."
chain test-card "$PROGRAM_ID" "$CARD" || die "card $N has not gone all the way through. Nothing was sent."

# Into a file first, not a pipe into `grep -q`: grep stops reading at the first match,
# solana-verify then dies on the closed pipe, and with pipefail that reads as "no record".
if [ -n "$ON_MAINNET" ] || [ -z "${REHEARSAL_NO_RECORD:-}" ]; then
  solana-verify get-program-pda -u "$RPC" --program-id "$PROGRAM_ID" --signer "$ME" >"$TMP/pda" 2>/dev/null && grep -q "$VERIFIED_COMMIT" "$TMP/pda" \
    || die "the verified-build record is not on chain yet. Run ./launch/4_verify.sh first: only the upgrade authority can write it."
fi
echo "IRREVERSIBLE: after this nobody, including you, can change or fix the card program."
echo "on chain: hash $VERIFIED_HASH (the recorded verified build, source commit $VERIFIED_COMMIT)"
echo "cost:     one transaction fee (0.000005 SOL)"
solana program show "$PROGRAM_ID" -u "$RPC"
OK=""; read -r -p "This is permanent. Type MAKE IMMUTABLE to send: " OK || true; [ "$OK" = "MAKE IMMUTABLE" ] || die "not sent"
solana program set-upgrade-authority "$PROGRAM_ID" --final -u "$RPC" -k "$PAYER"
[ "$(program_authority)" = none ] || die "the program still has an upgrade authority"
onchain_matches_build
echo "Step 5 done. The program is immutable."
