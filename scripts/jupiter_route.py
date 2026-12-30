#!/usr/bin/env python3
"""Asks Jupiter for a quote and the swap instruction for one leg of one card, and
for a second quote on its own.

Read only: HTTPS requests to Jupiter's public API, nothing signed, nothing sent to a
Solana cluster. The answer is written to a file that `card_tx swap` turns into an
unsigned transaction.

  jupiter_route.py CARD_ADDRESS OUTPUT_MINT CARD_LEG_ACCOUNT LAMPORTS SLIPPAGE_BPS OUT.json
                   [--max-accounts N] [--tolerance-bps N] [--second-api URL]
                   [--dexes LABELS]

CARD_ADDRESS, OUTPUT_MINT and CARD_LEG_ACCOUNT come from `card_tx ask`.

--max-accounts (default 40) is always sent. A transaction may name 64 accounts at
most, and the card's own instructions use about 16 of them. `card_tx swap` counts
the accounts of the finished transaction and refuses over the limit; ask again
with a lower number then.

--dexes limits the route to pool types by the names Jupiter gives them, separated by
commas. `card_tx swap` refuses a route through a pool type it cannot read to the byte.
`--dexes proven` stands for PROVEN below: the types it can read, less BisonFi and
ZeroFi, which have not yet been seen to pay a card (README.md, "A card's life on copied mainnet accounts").
The second quote is asked without this limit, so it also shows what the limit costs.

The second quote is a separate request, made after the swap instruction came back,
with no account limit, so it is not the answer that is about to be executed. It is
written into OUT.json as "second_quote". The script stops if the two differ by more
than --tolerance-bps (default 100, which is 1%), and `card_tx swap` makes the same
comparison again against the amount inside the swap instruction itself.
--second-api names another server that answers GET /quote in Jupiter's form. By
default both quotes come from Jupiter: that catches a stale or altered answer, not
a wrong price on Jupiter itself. For a price that does not depend on Jupiter, write
one from another source into a file with the fields inputMint, outputMint, inAmount,
outAmount and pass it to `card_tx swap --second-quote`.

Jupiter's answer carries "setup" instructions that would have the card pay for its
own token accounts. `card_tx swap` does not use them as sent: it checks that each one
only makes a token account owned by the card and rebuilds it with the holder paying.
"""
import json
import sys
import urllib.parse
import urllib.request

API = "https://lite-api.jup.ag/swap/v1"
WSOL = "So11111111111111111111111111111111111111112"
UA = {"User-Agent": "sharp-launch/1.0", "Accept": "application/json"}
MAX_ACCOUNTS = 40
TOLERANCE_BPS = 100
PROVEN = "Raydium CLMM,Whirlpool,Meteora DAMM v2,Manifest,Meteora DLMM,Meteora DLMM Pro"


def get(url):
    with urllib.request.urlopen(urllib.request.Request(url, headers=UA), timeout=30) as r:
        return json.load(r)


def post(url, body):
    req = urllib.request.Request(url, data=json.dumps(body).encode(), headers={**UA, "Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=30) as r:
        return json.load(r)


def apart_bps(a, b):
    """How far apart two amounts are, in bps of the larger one."""
    hi, lo = max(a, b), min(a, b)
    return 10_000 if hi == 0 else (hi - lo) * 10_000 // hi


def options(argv):
    opts = {"--max-accounts": str(MAX_ACCOUNTS), "--tolerance-bps": str(TOLERANCE_BPS), "--second-api": API, "--dexes": ""}
    rest = []
    i = 0
    while i < len(argv):
        if argv[i] in opts:
            if i + 1 >= len(argv):
                sys.exit(argv[i] + " needs a value")
            opts[argv[i]] = argv[i + 1]
            i += 2
        elif argv[i].startswith("--"):
            sys.exit("unknown option " + argv[i])
        else:
            rest.append(argv[i])
            i += 1
    return opts, rest


def main():
    opts, args = options(sys.argv[1:])
    if len(args) != 6:
        sys.exit(__doc__)
    card, mint, leg_account, lamports, slippage, out = args
    max_accounts, tolerance = int(opts["--max-accounts"]), int(opts["--tolerance-bps"])
    if not 1 <= max_accounts <= 64:
        sys.exit("--max-accounts is 1 to 64")
    ask = {"inputMint": WSOL, "outputMint": mint, "amount": lamports, "slippageBps": slippage, "swapMode": "ExactIn"}
    # Always sent: a route with more accounts than a transaction may name cannot land.
    only = {"dexes": PROVEN if opts["--dexes"] == "proven" else opts["--dexes"]} if opts["--dexes"] else {}
    quote = get(API + "/quote?" + urllib.parse.urlencode({**ask, **only, "maxAccounts": max_accounts}))
    answer = post(API + "/swap-instructions", {
        "quoteResponse": quote,
        "userPublicKey": card,
        # The card program wraps and unwraps the SOL itself.
        "wrapAndUnwrapSol": False,
        "destinationTokenAccount": leg_account,
        "useSharedAccounts": False,
        "dynamicComputeUnitLimit": False,
    })
    # A second quote, asked on its own after the first answer is in hand.
    second = get(opts["--second-api"].rstrip("/") + "/quote?" + urllib.parse.urlencode(ask))
    answer["quote"] = quote
    answer["second_quote"] = second
    with open(out, "w") as f:
        json.dump(answer, f)
    swap = answer.get("swapInstruction") or {}
    first_out, second_out = int(quote.get("outAmount", 0)), int(second.get("outAmount", 0))
    apart = apart_bps(first_out, second_out)
    keys = {a["pubkey"] for a in swap.get("accounts", [])}
    print(json.dumps({
        "in_lamports": quote.get("inAmount"),
        "out_raw": quote.get("outAmount"),
        "second_out_raw": second.get("outAmount"),
        "quotes_apart_bps": apart,
        # The lower of the two quotes, less the slippage asked for.
        "min_out_raw": str(min(first_out, second_out) * (10_000 - int(slippage)) // 10_000),
        "price_impact_pct": quote.get("priceImpactPct"),
        "route": [p["swapInfo"].get("label") for p in quote.get("routePlan", [])],
        "route_accounts": len(swap.get("accounts", [])),
        "route_accounts_counted_once": len(keys),
        "lookup_tables": answer.get("addressLookupTableAddresses", []),
        "setup_instructions": len(answer.get("setupInstructions") or []),
        "cleanup_instruction": answer.get("cleanupInstruction") is not None,
    }, indent=1))
    if second.get("inAmount") != quote.get("inAmount") or second.get("outputMint") != mint:
        sys.exit("the second quote is for another swap; do not use this answer")
    if first_out == 0 or second_out == 0 or apart > tolerance:
        sys.exit("the two quotes are %d bps apart, over the %d allowed; do not use this answer, ask again" % (apart, tolerance))


if __name__ == "__main__":
    main()
