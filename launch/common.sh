# Shared by every launch script. Sourced, not run.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.local/share/solana/install/active_release/bin:$HOME/.cargo/bin:$PATH"

# --- What gets deployed and what becomes permanent -------------------------------------
PROGRAM_ID=GArX3Y4sU1g5iyBiNXsAC9hUYCDaMn7ZPUTRYSqzAWLG
SOURCE_REPO=https://github.com/jlgas2023-maker/sharp-card
# The program adds the collection's and each card's own path to this. It is written once,
# by step 2, and nobody can change it afterwards.
BASE_URI=https://cards.investwithmeh.io/c/
# The six tokens in leg order: symbol the mint must carry, and its address.
LEG_SYMBOLS=(SPCXx HOODx ANTx RKLB PLTRx SHARP)
LEG_MINTS=(
  Xs3oZwbHvqis4NYcf4YKWmEia2eC84wSiVrcYcTqpH8
  XsvNBAYkrDRNhA7wPHQfX3ZUXZyZLdnCQDfHZ56bzpg
  XsYzw7XHj8K2WHeoeNQVyevMmzjzXfcJ8tQ4FmdN1DL
  RKLBnAXGqv31iZomqsuAWkQm1aqC7JwwvbCfzGdqAhz
  XsoBhf2ufR8fTyNSjqfU71DYGaE6Z3SUGAidpzriAA4
  96GQHCU6vBhgqzpv3ceYH1rdGMQFmJg6KwdSBimKgTWb
)
MINTS=$(IFS=,; echo "${LEG_MINTS[*]}")
SYMBOLS=$(IFS=,; echo "${LEG_SYMBOLS[*]}")
# ---------------------------------------------------------------------------------------

SO=launch/sharp_card.so
PROGRAM_KEY=launch/program-keypair.json
# A throwaway key for the temporary account the deploy uploads into. Keeping it means a
# deploy that stops half way is carried on, not started again with a second deposit.
BUFFER_KEY=launch/deploy-buffer.json
# The same for the upgrade (step 6). Its own key: the first one was used up by the deploy.
UPGRADE_BUFFER_KEY=launch/upgrade-buffer.json
STATE=launch/state.env
VERIFIED_ENV=launch/verified-build.env
MAINNET_GENESIS=5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d
export RPC="${RPC:-https://api.mainnet-beta.solana.com}"
PAYER="${PAYER:-$HOME/.config/solana/id.json}"
PRIORITY_MICRO_LAMPORTS="${PRIORITY_MICRO_LAMPORTS:-50000}"

# state.env holds results of earlier steps. It is read as plain KEY="value" lines with
# a fixed list of names and plain characters only; it is never run as shell.
CARD_ALT=""
if [ -f "$STATE" ]; then
  while IFS= read -r line || [ -n "$line" ]; do
    [ -n "$line" ] || continue
    [[ "$line" =~ ^(CARD_ALT)=\"([A-Za-z0-9]+)\"$ ]] \
      || { echo "STOP: $STATE has a line this script does not accept: $line" >&2; exit 1; }
    printf -v "${BASH_REMATCH[1]}" %s "${BASH_REMATCH[2]}"
  done < "$STATE"
fi
TMP=$(mktemp -d "${TMPDIR:-/tmp}/sharp-card-launch.XXXXXX"); trap 'rm -rf "$TMP"' EXIT

die() { echo "STOP: $*" >&2; exit 1; }
# Shares sharp_v2's build folder when it is next door, so nothing is compiled twice.
if [ -z "${CARGO_TARGET_DIR:-}" ] && [ -d ../sharp_v2/target ]; then CARGO_TARGET_DIR="$(cd ../sharp_v2/target && pwd)"; fi
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo build -q --locked -p card_launch
cp "$CARGO_TARGET_DIR/debug/card_launch" "$TMP/card_launch"
tool() { "$TMP/card_launch" "$@"; }
chain() { python3 launch/lib.py "$@"; }
save() { echo "$1=\"$2\"" >> "$STATE"; }
ask() { local ok=""; read -r -p "$1 Type yes to send: " ok || true; [ "$ok" = yes ] || die "not sent"; }
payer_address() { solana address -k "$PAYER"; }
# sol LAMPORTS -> SOL as a decimal string
sol() { python3 -c "import sys; print(f'{int(sys.argv[1])/10**9:.9f}'.rstrip('0').rstrip('.'))" "$1"; }
# field "K=V lines" K -> V
field() { echo "$1" | sed -n "s/^$2=//p"; }
# enough LAMPORTS: stops unless the wallet holds that much
enough() {
  local b; b=$(chain balance "$ME")
  [ "$b" -ge "$1" ] || die "the wallet holds $(sol "$b") SOL and this step needs $(sol "$1") SOL. Send at least $(sol $(($1 - b))) SOL to $ME and run it again. Nothing was sent."
}

[ "$(field "$(tool addresses "$MINTS")" PROGRAM)" = "$PROGRAM_ID" ] || die "the source declares another program id than $PROGRAM_ID"
# The cluster is identified by its genesis hash, not by the address typed in RPC.
# EXPECT_GENESIS=<hash> is only for rehearsals on a local test validator.
GENESIS=$(chain genesis)
[ "$GENESIS" = "${EXPECT_GENESIS:-$MAINNET_GENESIS}" ] || die "$RPC is not Solana mainnet (genesis $GENESIS)"
if [ "$GENESIS" = "$MAINNET_GENESIS" ]; then ON_MAINNET=1; echo "cluster: Solana mainnet ($RPC)"; else ON_MAINNET=""; echo "cluster: TEST cluster $GENESIS ($RPC)"; fi
ME=$(payer_address)
echo "wallet:  $ME ($(sol "$(chain balance "$ME")") SOL)"

# program_authority -> the upgrade authority's address, or "none"
program_authority() {
  solana program show "$PROGRAM_ID" -u "$RPC" --output json | python3 -c "import json,sys; a=json.load(sys.stdin).get('authority'); print(a if a and a.lower()!='none' else 'none')"
}
# verified_build: loads the recorded Docker build (hash, commit, image) or stops
verified_build() {
  [ -f "$VERIFIED_ENV" ] || die "$VERIFIED_ENV is missing. See 'Verified build' in README.md."
  VERIFIED_HASH=$(sed -n 's/^VERIFIED_HASH=\([0-9a-f]\{64\}\)$/\1/p' "$VERIFIED_ENV")
  VERIFIED_COMMIT=$(sed -n 's/^VERIFIED_COMMIT=\([0-9a-f]\{40\}\)$/\1/p' "$VERIFIED_ENV")
  VERIFY_IMAGE=$(sed -n 's/^VERIFY_IMAGE=\([A-Za-z0-9._:\/@-]*\)$/\1/p' "$VERIFIED_ENV")
  [ -n "$VERIFIED_HASH" ] && [ -n "$VERIFY_IMAGE" ] || die "$VERIFIED_ENV needs VERIFIED_HASH and VERIFY_IMAGE"
  [ -n "$VERIFIED_COMMIT" ] || die "$VERIFIED_ENV has no VERIFIED_COMMIT yet. It is the public commit (40 characters) the build came from; fill it in once the repository is published."
  command -v solana-verify >/dev/null || die "solana-verify is not installed (cargo install solana-verify)"
}
deployed() { [ "$(chain acct "$PROGRAM_ID")" != MISSING ]; }
# onchain_hash [HASH]: prints the hash of the program on chain, or nothing if it cannot be
# read. With HASH it keeps asking for up to two minutes until the chain shows that one:
# finalized data is about 15 seconds behind, so right after an upgrade it is the old one.
onchain_hash() {
  # The tool's notes about retries go to the same place as the hash, hence the last line only.
  local h="" got="" i tries=10
  [ -z "${1:-}" ] || tries=30
  for ((i = 0; i < tries; i++)); do
    h=$(solana-verify get-program-hash -u "$RPC" "$PROGRAM_ID" 2>/dev/null | tail -n 1) || h=""
    if [[ "$h" =~ ^[0-9a-f]{64}$ ]]; then got="$h"; [ "$h" != "${1:-$h}" ] || break; fi
    sleep 4
  done
  echo "$got"
}
# onchain_matches_build: stops unless the program on chain is byte for byte the recorded build
onchain_matches_build() {
  local h; h=$(onchain_hash)
  [ -n "$h" ] || die "could not read the program's hash from the chain. Run this step again."
  [ "$h" = "$VERIFIED_HASH" ] || die "the program on chain has hash $h, the recorded verified build is $VERIFIED_HASH"
}
# read_config: sets CONFIG_DATA (base64), empty if step 2 has not run
read_config() {
  local a; a=$(chain acct "$(field "$(tool addresses "$MINTS")" CONFIG)"); CONFIG_DATA=""
  [ "$a" != MISSING ] || return 0
  set -- $a
  # A stray gift of SOL to the address leaves an empty account, not a config.
  [ "$1" = "$PROGRAM_ID" ] || return 0
  CONFIG_DATA="$3"
}
