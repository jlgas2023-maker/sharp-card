#!/bin/bash
# Step 6: replace the card program on chain with the new build, the one that lets a holder
# sell tokens out of a card with one signature. Run it after steps 1 to 4 and before step 5.
# Same address, same cards, same setup. Your wallet signs, as the upgrade authority.
# Puts launch/sharp_card.so on chain, the file built inside Docker by solana-verify, and
# nothing else. It never rebuilds. If it stops half way, run it again: it carries on with
# the same temporary account, and the program on chain stays the old one until the end.
source "$(dirname "$0")/common.sh"
# The build that is being replaced: public commit 72e39d5d0a5d99ad838f87fcd3d38b9dbfcff2d6.
OLD_HASH=d9a18cda1538c61e39138ef86a7485514224710a49f209807d057a2cd8061442
LOADER=BPFLoaderUpgradeab1e11111111111111111111111
verified_build
[ "$VERIFIED_HASH" != "$OLD_HASH" ] || die "$VERIFIED_ENV still names the build that is on chain already. Record the new Docker build first: see 'Verified build' in README.md."
deployed || die "the program is not deployed (step 1)"

ON_CHAIN=$(onchain_hash)
[ -n "$ON_CHAIN" ] || die "could not read the program's hash from the chain. Run this step again."
AUTH=$(program_authority)
if [ "$ON_CHAIN" = "$VERIFIED_HASH" ]; then
  echo "the upgrade is already done. On chain: the recorded verified build ($VERIFIED_HASH), upgrade authority $AUTH"
  exit 0
fi
[ "$ON_CHAIN" = "$OLD_HASH" ] || die "the program on chain has hash $ON_CHAIN. That is neither the build this step replaces ($OLD_HASH) nor the new one ($VERIFIED_HASH)"
[ "$AUTH" != none ] || die "the program is immutable, so it can never be upgraded"
[ "$AUTH" = "$ME" ] || die "the program's upgrade authority is $AUTH, not your wallet"

[ -f "$SO" ] || die "$SO is missing. See 'Verified build' in README.md."
HASH=$(solana-verify get-executable-hash "$SO")
[ "$HASH" = "$VERIFIED_HASH" ] || die "$SO has hash $HASH, the recorded verified build is $VERIFIED_HASH. Not uploading a file that cannot be verified."
grep -qaF "$SOURCE_REPO" "$SO" || die "the built program does not carry $SOURCE_REPO"
grep -qaF "BEGIN SECURITY.TXT" "$SO" || die "security.txt missing from the build"
[ -f "$UPGRADE_BUFFER_KEY" ] || (umask 077; solana-keygen new --no-bip39-passphrase -s -o "$UPGRADE_BUFFER_KEY" >/dev/null)
BUFFER=$(solana address -k "$UPGRADE_BUFFER_KEY")

SIZE=$(wc -c < "$SO" | tr -d ' ')
# read_program_data: sets NEED, the bytes the program's data account is short of, from its
# real size on chain (45 bytes of it are the header)
read_program_data() {
  local d; d=$(chain program-data "$PROGRAM_ID") || die "could not read the program's data account"
  set -- $d
  DEPLOY_SLOT="$2"; DATA_LEN="$4"; DATA_LAMPORTS="$5"; NEED=$((SIZE + 45 - DATA_LEN))
  if [ "$NEED" -le 0 ]; then NEED=0; elif [ "$NEED" -lt 10240 ]; then NEED=10240; fi # the smallest step the loader takes
}
read_program_data
EXTEND_RENT=0
if [ "$NEED" -gt 0 ]; then
  EXTEND_RENT=$(( $(chain rent $((DATA_LEN + NEED))) - DATA_LAMPORTS ))
  [ "$EXTEND_RENT" -gt 0 ] || EXTEND_RENT=0
fi
# The temporary account that takes the upload. Its deposit comes back when the upgrade lands.
BUFFER_RENT=$(chain rent $((SIZE + 45)))
# Before it starts, the Solana tool wants the wallet to hold the priority fee for the
# largest possible compute limit on each upload transaction, and then spends far less.
FEES=$(( (SIZE / 900 + 10) * (5000 + PRIORITY_MICRO_LAMPORTS * 14 / 10) ))
SLACK=3000000
IN_BUFFER=0; B=$(chain acct "$BUFFER")
if [ "$B" != MISSING ]; then
  set -- $B
  python3 - "$1" "$3" "$LOADER" "$((SIZE + 37))" "$ME" <<'PY' || die "the temporary account $BUFFER does not fit this file. To get its deposit back: solana program close $BUFFER -u $RPC -k $PAYER --bypass-warning. Then delete $UPGRADE_BUFFER_KEY and run this step again."
import base64, sys
sys.path.insert(0, "launch")
from lib import b58
owner, data, loader, size, me = sys.argv[1:]
d = base64.b64decode(data) if data != "-" else b""
sys.exit(0 if owner == loader and len(d) == int(size) and d[:5] == b"\1\0\0\0\1" and b58(d[5:37]) == me else 1)
PY
  IN_BUFFER="$2"; SLACK=0; echo "an earlier try stopped part way: $(sol "$IN_BUFFER") SOL is already in $BUFFER and is used"
fi
LEFT=$((BUFFER_RENT - IN_BUFFER)); [ "$LEFT" -gt 0 ] || LEFT=0
echo "program:  $PROGRAM_ID"
echo "now:      $ON_CHAIN"
echo "new file: $SO ($SIZE bytes)"
echo "new hash: $HASH (matches the recorded verified build, source commit $VERIFIED_COMMIT)"
if [ "$NEED" -gt 0 ]; then
  echo "size:     the program's account holds $DATA_LEN bytes and gets $NEED more"
  echo "cost:     $(sol "$EXTEND_RENT") SOL of rent for the extra bytes. It stays in the program"
else
  echo "size:     the program's account holds $DATA_LEN bytes, which is enough"
  echo "cost:     no more rent"
fi
echo "deposit:  $(sol "$BUFFER_RENT") SOL for the upload ($(sol "$LEFT") SOL of it still to pay). It comes back to your wallet when the upgrade lands"
echo "fees:     about 0.002 SOL. The wallet must hold $(sol $((FEES + SLACK))) SOL for them while it runs; what is not used stays in it"
enough $((EXTEND_RENT + LEFT + FEES + SLACK))
ask "Upgrade the card program?"
if [ "$NEED" -gt 0 ]; then
  solana program extend "$PROGRAM_ID" "$NEED" -u "$RPC" -k "$PAYER" || die "the extra bytes were not added. The program is unchanged. Run this step again."
  read_program_data
  [ "$NEED" = 0 ] || die "the chain does not show the extra bytes yet. Wait a minute and run this step again."
  sleep 3 # the loader refuses an upgrade in the slot of the extension
fi
read_program_data; SLOT_BEFORE=$DEPLOY_SLOT
if ! solana program deploy "$SO" --program-id "$PROGRAM_ID" --buffer "$UPGRADE_BUFFER_KEY" -u "$RPC" -k "$PAYER" --with-compute-unit-price "$PRIORITY_MICRO_LAMPORTS"; then
  # The tool can also give up waiting on an upgrade that did land: the chain decides.
  read_program_data
  [ "$DEPLOY_SLOT" != "$SLOT_BEFORE" ] || die "the upgrade did not finish. The program on chain is still the old one. Run this step again: it carries on where it stopped and pays no second deposit."
fi
echo "sent. Waiting for the chain to show the new build (up to two minutes)"
[ "$(program_authority)" = "$ME" ] || die "the upgrade authority is not your wallet"
ON_CHAIN=$(onchain_hash "$VERIFIED_HASH")
[ "$ON_CHAIN" = "$VERIFIED_HASH" ] || die "the chain still shows hash ${ON_CHAIN:-unreadable}, not $VERIFIED_HASH. Run this step again in a minute: if the upgrade landed it says so."
rm -f "$UPGRADE_BUFFER_KEY" # used up; its deposit is back in the wallet
echo "wallet:   $(sol "$(chain balance "$ME")") SOL"
echo "Step 6 done. The program on chain is the new verified build and your wallet can still upgrade it."
echo "Next: ./launch/4_verify.sh (the public record must name the new commit), then one real card bought with one signature and partly sold with another. See 'Launch order' in README.md."
