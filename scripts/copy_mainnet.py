#!/usr/bin/env python3
"""Copies from mainnet what tools/card_client/tests/mainnet_copy.rs needs to run a
whole card life in LiteSVM with real Jupiter swaps: two rounds of Jupiter answers for
all six legs of card 1, each followed at once by the accounts it names and the clock,
read in one request so they are all of one slot; then the programs and mints.

Read only: Jupiter quote requests (through scripts/jupiter_route.py) and account
reads. It signs nothing and sends no transaction. If a server refuses, it stops.

  copy_mainnet.py CARD_TX_BINARY OUT_DIR [--first LAMPORTS] [--second LAMPORTS] [--dexes LABELS] [--only NAMES]

OUT_DIR should be outside the repository (about 65 MB). Program
files already there are kept. --dexes is handed to jupiter_route.py
("proven" if not given, "any" for no limit). --only round1_leg4,round2_leg0 asks again
for those legs and keeps the rest: prices move between an answer and the read behind
it, so a leg can fail on slippage here as it can on mainnet, and needs a new answer.
"""
import base64
import hashlib
import json
import os
import subprocess
import sys
import time
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
RPC = "https://api.mainnet-beta.solana.com"
UA = {"User-Agent": "sharp-launch/1.0", "Content-Type": "application/json"}
TOKEN = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"
TOKEN_2022 = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
CLOCK = "SysvarC1ock11111111111111111111111111111111"
LOADER_V3 = "BPFLoaderUpgradeab1e11111111111111111111111"
MINTS = [
    "Xs3oZwbHvqis4NYcf4YKWmEia2eC84wSiVrcYcTqpH8",
    "XsvNBAYkrDRNhA7wPHQfX3ZUXZyZLdnCQDfHZ56bzpg",
    "XsYzw7XHj8K2WHeoeNQVyevMmzjzXfcJ8tQ4FmdN1DL",
    "RKLBnAXGqv31iZomqsuAWkQm1aqC7JwwvbCfzGdqAhz",
    "XsoBhf2ufR8fTyNSjqfU71DYGaE6Z3SUGAidpzriAA4",
    "96GQHCU6vBhgqzpv3ceYH1rdGMQFmJg6KwdSBimKgTWb",
]
PROGRAMS = [
    "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4",
    "metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s",
    "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL",
    TOKEN,
    TOKEN_2022,
]
ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"


def b58decode(s):
    n = 0
    for c in s:
        n = n * 58 + ALPHABET.index(c)
    return b"\0" * (len(s) - len(s.lstrip("1"))) + n.to_bytes((n.bit_length() + 7) // 8, "big")


def b58encode(b):
    n, out = int.from_bytes(b, "big"), ""
    while n:
        n, r = divmod(n, 58)
        out = ALPHABET[r] + out
    return "1" * (len(b) - len(b.lstrip(b"\0"))) + out


def key(s):
    b = b58decode(s)
    assert len(b) == 32, s
    return b


def rpc(method, params):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    with urllib.request.urlopen(urllib.request.Request(RPC, data=body, headers=UA), timeout=120) as r:
        v = json.load(r)
    if "error" in v:
        sys.exit("%s: %s" % (method, v["error"]))
    return v["result"]


def config_base64():
    """The config account as `initialize` will write it, for `card_tx ask`."""
    d = hashlib.sha256(b"account:Config").digest()[:8] + b"\1"
    d += b"".join(key(m) for m in MINTS) + key(TOKEN_2022) * 5 + key(TOKEN) + bytes(32)
    uri = b"https://cards.example/c/"
    d += (1).to_bytes(8, "little") + (0).to_bytes(8, "little") + len(uri).to_bytes(4, "little") + uri
    return base64.b64encode(d).decode()


def option(name, default):
    return type(default)(sys.argv[sys.argv.index(name) + 1]) if name in sys.argv else default


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    card_tx, out = sys.argv[1], sys.argv[2]
    os.makedirs(out, exist_ok=True)
    pay = [option("--first", 1_000_000_000), option("--second", 500_000_000)]
    cfg = config_base64()
    dexes, only = option("--dexes", "proven"), option("--only", "")
    accounts, slots = {}, {}
    if only:
        old = json.load(open(os.path.join(out, "state.json")))
        accounts, slots = old["accounts"], old["slots"]
        if [old["first"], old["second"]] != pay:
            sys.exit("--only needs the same --first and --second as before")

    def read(keys):
        res = rpc("getMultipleAccounts", [keys, {"encoding": "base64", "commitment": "processed"}])
        return res["context"]["slot"], {k: {"lamports": a["lamports"], "owner": a["owner"], "executable": a["executable"], "data": a["data"][0]}
                                        for k, a in zip(keys, res["value"]) if a is not None}

    for r, lamports in enumerate(pay, 1):
        stock = lamports * 1600 // 10000
        for leg in range(6):
            name = "round%d_leg%d" % (r, leg)
            if only and name not in only.split(","):
                continue
            path = os.path.join(out, name + ".json")
            amount = stock if leg < 5 else lamports - 5 * stock
            ask = json.loads(subprocess.check_output([card_tx, "ask", cfg, "1", str(leg)]))
            p = subprocess.run([sys.executable, os.path.join(HERE, "jupiter_route.py"), ask["userPublicKey"], ask["outputMint"],
                                ask["destinationTokenAccount"], str(amount), "100", path] + ([] if dexes == "any" else ["--dexes", dexes]),
                               capture_output=True, text=True)
            if p.returncode:
                sys.exit("round %d leg %d: %s" % (r, leg, (p.stderr or p.stdout).strip()[-600:]))
            a = json.load(open(path))
            keys = [m["pubkey"] for m in a["swapInstruction"]["accounts"]] + a.get("addressLookupTableAddresses", [])
            for ix in a.get("setupInstructions") or []:
                keys += [m["pubkey"] for m in ix["accounts"]]
            keys = [k for k in dict.fromkeys(keys) if not k.startswith("Sysvar")] + [CLOCK]
            if len(keys) > 100:
                sys.exit("round %d leg %d: %d accounts do not fit in one request" % (r, leg, len(keys)))
            slots[name], got = read(keys)
            # What moves goes with its leg; programs and tables are the same for all.
            json.dump(got, open(os.path.join(out, name + ".accounts.json"), "w"))
            accounts.update(got)
            print(name, "slot", slots[name], "accounts", len(got), "in", a["quote"]["inAmount"], "out", a["quote"]["outAmount"],
                  [p["swapInfo"]["label"] for p in a["quote"]["routePlan"]], flush=True)
            time.sleep(1.5)
    accounts.update(read(MINTS + PROGRAMS + ["So11111111111111111111111111111111111111112"])[1])
    for k in [k for k, a in accounts.items() if a["executable"] and a["owner"] == LOADER_V3]:
        data = b58encode(base64.b64decode(accounts[k]["data"])[4:36])
        cache = os.path.join(out, "programdata_%s.json" % data)
        if not os.path.exists(cache):
            json.dump(read([data])[1][data], open(cache, "w"))
            print("program", k, os.path.getsize(cache) * 3 // 4, "bytes", flush=True)
            time.sleep(0.5)
        accounts[data] = json.load(open(cache))
    # The oldest clock: the run moves forward from there.
    accounts[CLOCK] = json.load(open(os.path.join(out, "round1_leg0.accounts.json")))[CLOCK]
    json.dump({"first": pay[0], "second": pay[1], "slots": slots, "accounts": accounts}, open(os.path.join(out, "state.json"), "w"))
    print("wrote", os.path.join(out, "state.json"), os.path.getsize(os.path.join(out, "state.json")) // 1_000_000, "MB")


if __name__ == "__main__":
    main()
