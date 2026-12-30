#!/bin/bash
# Step 3: an address lookup table with the addresses every card transaction repeats.
# Without it, taking everything out and closing a card in one go does not fit in a
# transaction when the wallet has no account for the six tokens yet. The table holds
# nothing of value and gives no power over any card. Its authority is your wallet, which
# can add addresses or retire the table; it is not frozen, as with the SHARP vault's.
source "$(dirname "$0")/common.sh"
deployed || die "the program is not deployed (step 1)"
LIST=$(field "$(tool addresses "$MINTS")" LOOKUP_ADDRESSES)
IFS=, read -ra ALL <<< "$LIST"
if [ -n "$CARD_ALT" ]; then
  # A run that stopped between making the table and filling it leaves it short. Add
  # only what is missing.
  TABLE="$CARD_ALT"; TODO=$(chain table-missing "$TABLE" "$LIST")
  [ -n "$TODO" ] || { echo "lookup table already made: $TABLE"; exit 0; }
  echo "lookup table $TABLE is short of some addresses (an earlier run stopped part way)"
  ask "Add the missing addresses (about $(sol "$(chain rent $((56 + 32 * ${#ALL[@]})))") SOL at most)?"
else
  COST=$(chain rent $((56 + 32 * ${#ALL[@]})))
  echo "cost:     $(sol "$COST") SOL of rent for ${#ALL[@]} addresses, and two transaction fees"
  enough $((COST + 100000))
  ask "Create the lookup table?"
  # The table's address comes from a recent slot. A finalized slot is one that every
  # node already knows, so the network cannot answer that it is "not a recent slot".
  read -r TABLE TX <<< "$(tool table "$PAYER" "$(chain slot)" "$(chain blockhash)" "$PRIORITY_MICRO_LAMPORTS")"
  chain send "$TX"
  save CARD_ALT "$TABLE"; TODO="$LIST"
fi
# Twenty addresses at a time: more would not fit in one transaction.
IFS=, read -ra ALL <<< "$TODO"
for (( i = 0; i < ${#ALL[@]}; i += 20 )); do
  PART=$(IFS=,; echo "${ALL[*]:$i:20}")
  solana address-lookup-table extend "$TABLE" --addresses "$PART" -u "$RPC" -k "$PAYER"
done
[ -z "$(chain table-missing "$TABLE" "$LIST")" ] || die "the lookup table $TABLE is not complete. Run this step again."
echo "Lookup table = $TABLE (the card page needs this address)"
echo "Step 3 done. Next: ./launch/4_verify.sh"
