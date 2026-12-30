#!/usr/bin/env python3
"""Chain and web lookups for the launch scripts, plus `send`, which submits a transaction
tools/card_launch already signed. Standard library only."""
import base64, hashlib, json, os, sys, time, urllib.parse, urllib.request

RPC = os.environ.get("RPC", "https://api.mainnet-beta.solana.com")
AGENT = {"User-Agent": "sharp-launch/1.0"}
ABC = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
TOKEN = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"
TOKEN_2022 = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
LOADER = "BPFLoaderUpgradeab1e11111111111111111111111"


def http(url, body=None):
    data = None if body is None else json.dumps(body).encode()
    head = {**AGENT, **({"Content-Type": "application/json"} if body is not None else {})}
    with urllib.request.urlopen(urllib.request.Request(url, data=data, headers=head), timeout=30) as r:
        return r.geturl(), r.headers.get("Content-Type", ""), r.read()


def rpc(method, params):
    try:
        out = json.loads(http(RPC, {"jsonrpc": "2.0", "id": 1, "method": method, "params": params})[2])
    except (OSError, ValueError) as e:
        sys.exit(f"RPC {method} at {RPC} did not answer ({e})")
    if "error" in out:
        sys.exit(f"RPC {method} failed: {json.dumps(out['error'])[:600]}")
    return out["result"]


def acct(addr):
    v = rpc("getAccountInfo", [addr, {"encoding": "base64", "commitment": "confirmed"}])["value"]
    return None if v is None else (v["owner"], v["lamports"], v["data"][0])


def raw(s):
    """base58 -> bytes"""
    n = 0
    for c in s:
        n = n * 58 + ABC.index(c)
    lead = len(s) - len(s.lstrip("1"))
    return b"\0" * lead + n.to_bytes((n.bit_length() + 7) // 8, "big")


def b58(b):
    """bytes -> base58"""
    n, s = int.from_bytes(b, "big"), ""
    while n:
        n, r = divmod(n, 58)
        s = ABC[r] + s
    return "1" * (len(b) - len(b.lstrip(b"\0"))) + s


def program_data(program):
    """The account that holds a program's code: (address, slot of the last deploy or
    upgrade, upgrade authority or "none", bytes in it, lamports in it)."""
    v = acct(program)
    p = base64.b64decode(v[2]) if v else b""
    if not v or v[0] != LOADER or len(p) != 36 or p[:4] != b"\2\0\0\0":
        sys.exit(f"{program} is not an upgradeable program")
    at = b58(p[4:36])
    v = acct(at)
    d = base64.b64decode(v[2]) if v else b""
    if not v or v[0] != LOADER or len(d) < 45 or d[:4] != b"\3\0\0\0":
        sys.exit(f"{at} is not a program data account")
    return at, int.from_bytes(d[4:12], "little"), b58(d[13:45]) if d[12] == 1 else "none", len(d), v[1]


def t22_symbol(data):
    """The symbol in a Token-2022 mint's own metadata (extension 19)."""
    i = 166
    while i + 4 <= len(data):
        kind, size = int.from_bytes(data[i : i + 2], "little"), int.from_bytes(data[i + 2 : i + 4], "little")
        if kind == 19:
            v = data[i + 68 : i + 4 + size]
            n = int.from_bytes(v[:4], "little")
            m = int.from_bytes(v[4 + n : 8 + n], "little")
            return v[8 + n : 8 + n + m].decode()
        if kind == 0:
            break
        i += 4 + size
    return None


def collection(base, name, symbol):
    """The address that is about to become permanent must serve the collection, itself and
    without sending the reader on to another address."""
    url = base + "collection"
    try:
        at, kind, body = http(url)
        j = json.loads(body)
    except Exception as e:
        sys.exit(f"{url} does not serve json ({e})")
    if at != url:
        sys.exit(f"{url} sends the reader on to {at}")
    if "json" not in kind:
        sys.exit(f"{url} says it is {kind}, not json")
    if not isinstance(j, dict) or j.get("name") != name or j.get("symbol") != symbol:
        sys.exit(f"{url} is not the collection: {body[:200]!r}")
    image = j.get("image")
    here = urllib.parse.urlsplit(url)
    if not isinstance(image, str) or urllib.parse.urlsplit(image)[:2] != here[:2]:
        sys.exit(f"{url} names a picture somewhere else: {image}")
    try:
        _, kind, pic = http(image)
    except Exception as e:
        sys.exit(f"the collection picture {image} does not load ({e})")
    if not kind.startswith("image/") or not pic:
        sys.exit(f"the collection picture {image} is {kind}")
    print(f"collection json is live at {url}: {j['name']}, {j['symbol']}, picture {image}")


def mints(addrs, symbols):
    for i, (a, want) in enumerate(zip(addrs, symbols, strict=True)):
        v = acct(a)
        if v is None:
            sys.exit(f"mint {a} ({want}) is not on chain")
        data = base64.b64decode(v[2])
        if want == "SHARP":  # a plain token, 6 decimals, with no mint and no freeze authority left
            good = v[0] == TOKEN and len(data) == 82 and data[44] == 6 and data[0:4] == bytes(4) and data[46:50] == bytes(4)
            got = "a finished 6 decimal token" if good else "not a finished 6 decimal token"
        else:
            got = t22_symbol(data) if v[0] == TOKEN_2022 else None
            good = got == want
        print(f"  leg {i}: {want:6} {a}  ({'the mint says ' if want != 'SHARP' else ''}{got})")
        if not good:
            sys.exit(f"leg {i} should be {want}")


# The card program's instructions that count for `test_card`, and where the card stands
# in each one's account list.
CARD_AT = {"create_card": 2, "place_order": 1, "fill_leg": 2, "swap_leg": 1, "withdraw": 1, "close_card": 1,
           "place_sell_order": 1, "sell_leg": 3}


def test_card(program, card):
    """Reads every transaction that names the card and checks that, on the program as it
    is now (after its last upgrade), the card was made, had an order placed, had all six
    tokens bought through orders, sold at least one token through a sell order, then paid
    everything out and was closed. One
    transaction may hold several of these."""
    kinds = {hashlib.sha256(b"global:" + n.encode()).digest()[:8]: n for n in CARD_AT}
    since = program_data(program)[1]
    done, legs, by_hand, old, out = {}, set(), set(), 0, []
    sigs = rpc("getSignaturesForAddress", [card, {"limit": 1000, "commitment": "finalized"}])
    for s in reversed(sigs):
        if s.get("err"):
            continue
        # Code goes live in the slot after the one it is deployed in.
        if s["slot"] <= since:
            old += 1
            continue
        t = rpc("getTransaction", [s["signature"], {"encoding": "json", "commitment": "finalized", "maxSupportedTransactionVersion": 0}])
        if t is None:
            sys.exit(f"the node no longer has {s['signature']}; use another RPC")
        m, more = t["transaction"]["message"], (t.get("meta") or {}).get("loadedAddresses") or {}
        keys = m["accountKeys"] + more.get("writable", []) + more.get("readonly", [])
        for ix in m["instructions"]:
            if keys[ix["programIdIndex"]] != program:
                continue
            data = raw(ix["data"])
            kind = kinds.get(data[:8])
            if kind is None or keys[ix["accounts"][CARD_AT[kind]]] != card:
                continue  # something else, or another card's
            note = ""
            if kind == "fill_leg":
                legs.add(data[8])
                note = f" leg {data[8]}"
            elif kind == "swap_leg":
                by_hand.add(data[8])
                note = f" leg {data[8]} (bought by the holder, does not count)"
            elif kind == "sell_leg":
                note = f" leg {data[8]}"
            elif kind == "withdraw" and (data[8:11] != (10_000).to_bytes(2, "little") + b"\0" or legs != set(range(6))):
                continue  # a part, or with a token skipped, or before everything was bought
            done[kind] = s["signature"]
            out.append(f"  {kind}{note}: {s['signature']}")
        time.sleep(0.3)
    print("\n".join(out))
    if old:
        print(f"  ({old} transactions from before the last upgrade are not counted)")
    after = " since the program was last upgraded"
    if "create_card" not in done:
        sys.exit("the chain shows no new card and pay-in here" + after)
    if "place_order" not in done:
        sys.exit("the chain shows no order for this card" + after + ". The test card must be bought the one-signature way")
    if legs != set(range(6)):
        hand = f". Legs {sorted(by_hand)} were bought by the holder, which does not test the order" if by_hand else ""
        sys.exit(f"the chain shows {len(legs)} of the 6 tokens bought through the order (legs {sorted(legs)}){hand}")
    for kind, what in (("place_sell_order", "no one-signature sale"), ("sell_leg", "no token sold through a sale order"), ("withdraw", "no withdrawal of everything after the six purchases"), ("close_card", "not closed")):
        if kind not in done:
            sys.exit(f"the chain shows {what} for this card")
    print("the chain shows, on the program as it is now: a pay-in, an order, all six tokens bought through it, a one-signature sale, a withdrawal of everything and the close")


def main():
    cmd, a = sys.argv[1], sys.argv[2:]
    if cmd == "blockhash":
        print(rpc("getLatestBlockhash", [{"commitment": "finalized"}])["value"]["blockhash"])
    elif cmd == "slot":
        print(rpc("getSlot", [{"commitment": "finalized"}]))
    elif cmd == "acct":  # -> OWNER LAMPORTS DATA_B64, or MISSING
        v = acct(a[0])
        print("MISSING" if v is None else f"{v[0]} {v[1]} {v[2] or '-'}")
    elif cmd == "genesis":
        print(rpc("getGenesisHash", []))
    elif cmd == "rent":
        print(rpc("getMinimumBalanceForRentExemption", [int(a[0])]))
    elif cmd == "balance":
        print(rpc("getBalance", [a[0], {"commitment": "confirmed"}])["value"])
    elif cmd == "collection":  # BASE NAME SYMBOL
        collection(*a)
    elif cmd == "mints":  # ADDR,... SYMBOL,...
        mints(a[0].split(","), a[1].split(","))
    elif cmd == "program-data":  # PROGRAM -> ADDRESS DEPLOY_SLOT AUTHORITY BYTES LAMPORTS
        print(*program_data(a[0]))
    elif cmd == "test-card":  # PROGRAM CARD
        test_card(*a)
    elif cmd == "source":  # REPO COMMIT PROGRAM_ID
        url = a[0].replace("https://github.com/", "https://raw.githubusercontent.com/") + f"/{a[1]}/programs/sharp_card/src/lib.rs"
        try:
            text = http(url)[2].decode()
        except Exception as e:
            sys.exit(f"{url}: {e}")
        if f'declare_id!("{a[2]}")' not in text:
            sys.exit(f"{url} is for another program id")
        print(f"commit {a[1]} is public and declares {a[2]}")
    elif cmd == "send":  # signed base64 transaction -> signature, waits until confirmed
        sig = rpc("sendTransaction", [a[0], {"encoding": "base64", "preflightCommitment": "confirmed", "maxRetries": 5}])
        print(f"sent {sig}", file=sys.stderr)
        for _ in range(45):
            time.sleep(2)
            st = rpc("getSignatureStatuses", [[sig]])["value"][0]
            if st and st.get("err"):
                sys.exit(f"transaction FAILED on chain: {st['err']}")
            if st and st.get("confirmationStatus") in ("confirmed", "finalized"):
                print(sig)
                return
        sys.exit(f"not confirmed after 90s, check {sig} in an explorer, then run this step again")
    elif cmd == "table-missing":  # TABLE ADDR,ADDR,... -> those of the addresses the table does not hold yet
        v = acct(a[0])
        if v is None or v[0] != "AddressLookupTab1e1111111111111111111111111":
            sys.exit(f"{a[0]} is not a lookup table on this cluster")
        data = base64.b64decode(v[2])[56:]
        have = {data[i : i + 32] for i in range(0, len(data), 32)}
        print(",".join(x for x in a[1].split(",") if raw(x) not in have))
    elif cmd == "simulate":  # TX_B64 ACCOUNT -> runs it on the node WITHOUT sending it; prints ACCOUNT's lamports afterwards
        cfg = {"encoding": "base64", "sigVerify": False, "replaceRecentBlockhash": True, "commitment": "confirmed", "accounts": {"encoding": "base64", "addresses": [a[1]]}}
        v = rpc("simulateTransaction", [a[0], cfg])["value"]
        if v.get("err"):
            print("\n".join((v.get("logs") or [])[-6:]), file=sys.stderr)
            sys.exit(f"would fail: {json.dumps(v['err'])[:200]}")
        print(v["accounts"][0]["lamports"])
    else:
        sys.exit("unknown command")


if __name__ == "__main__":
    main()
