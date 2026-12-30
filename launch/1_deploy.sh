#!/bin/bash
# Step 1: put the card program on chain. The rent for the program (about 1.09 SOL at the
# rate read from mainnet on 2026-12-29) leaves your wallet and stays in the program
# account. Your wallet becomes the upgrade authority until step 5 removes it.
# Deploys launch/sharp_card.so, the file built inside Docker by solana-verify, and
# nothing else. It never rebuilds. If it stops half way, run it again: it carries on
# with the same temporary account.
source "$(dirname "$0")/common.sh"
verified_build
if deployed; then
  echo "program already deployed, checking it"
  onchain_matches_build
  AUTH=$(program_authority)
  [ "$AUTH" = "$ME" ] || [ "$AUTH" = none ] || die "the program's upgrade authority is $AUTH, not your wallet"
  echo "on chain: the recorded verified build ($VERIFIED_HASH), upgrade authority $AUTH"
  exit 0
fi
[ -f "$SO" ] || die "$SO is missing. See 'Verified build' in README.md."
HASH=$(solana-verify get-executable-hash "$SO")
[ "$HASH" = "$VERIFIED_HASH" ] || die "$SO has hash $HASH, the recorded verified build is $VERIFIED_HASH. Not deploying a file that cannot be verified."
grep -qaF "$SOURCE_REPO" "$SO" || die "the built program does not carry $SOURCE_REPO"
grep -qaF "BEGIN SECURITY.TXT" "$SO" || die "security.txt missing from the build"
[ -f "$PROGRAM_KEY" ] || die "$PROGRAM_KEY is missing"
[ "$(solana address -k "$PROGRAM_KEY")" = "$PROGRAM_ID" ] || die "$PROGRAM_KEY is not the key of $PROGRAM_ID"
[ -f "$BUFFER_KEY" ] || (umask 077; solana-keygen new --no-bip39-passphrase -s -o "$BUFFER_KEY" >/dev/null)
BUFFER=$(solana address -k "$BUFFER_KEY")

SIZE=$(wc -c < "$SO" | tr -d ' ')
# The program's data account (45 bytes of header) and the 36 byte program account. The
# temporary account is paid first and its deposit is moved over, so it is not extra.
RENT=$(( $(chain rent $((SIZE + 45))) + $(chain rent 36) ))
# One transaction for every 950 bytes or so. Before it starts, the Solana tool wants the
# wallet to hold the priority fee for the largest possible compute limit on each of them,
# and then spends far less: about 0.002 SOL in the rehearsal.
FEES=$(( (SIZE / 900 + 10) * (5000 + PRIORITY_MICRO_LAMPORTS * 14 / 10) ))
# Three thousandths more on a first try, so that a second try after a stop still has enough.
SLACK=3000000
IN_BUFFER=0; B=$(chain acct "$BUFFER")
if [ "$B" != MISSING ]; then
  set -- $B; [ "$1" = BPFLoaderUpgradeab1e11111111111111111111111 ] || die "$BUFFER is not a deploy buffer"
  IN_BUFFER="$2"; SLACK=0; echo "an earlier deploy stopped part way: $(sol "$IN_BUFFER") SOL is already in $BUFFER and is used"
fi
echo "program:  $PROGRAM_ID ($SIZE bytes)"
echo "file:     $SO"
echo "hash:     $HASH (matches the recorded verified build, source commit $VERIFIED_COMMIT)"
echo "cost:     $(sol "$RENT") SOL of rent, and about 0.002 SOL of fees. The wallet must hold $(sol $((FEES + SLACK))) SOL for fees while it runs; what is not used stays in it"
enough $((RENT + FEES + SLACK - IN_BUFFER))
ask "Deploy the card program?"
solana program deploy "$SO" --program-id "$PROGRAM_KEY" --buffer "$BUFFER_KEY" -u "$RPC" -k "$PAYER" --with-compute-unit-price "$PRIORITY_MICRO_LAMPORTS" \
  || die "the deploy did not finish. Run this step again: it carries on where it stopped and pays no second deposit."
solana program show "$PROGRAM_ID" -u "$RPC"
[ "$(program_authority)" = "$ME" ] || die "the upgrade authority is not your wallet"
onchain_matches_build
echo "Step 1 done. The program on chain matches the verified build. Next: ./launch/2_init.sh"
