"""Tests for launch/lib.py with made-up chain answers. No network.
    python3 launch/test_lib.py"""
import base64, contextlib, hashlib, io, os, sys, unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import lib

key = lambda n: lib.b58(bytes([n]) * 32)
PROGRAM, DATA, CARD, OTHER, WALLET, BUYER, ALT = (key(n) for n in range(1, 8))
UPGRADED = 1000
disc = lambda n: hashlib.sha256(b"global:" + n.encode()).digest()[:8]
FULL = (10_000).to_bytes(2, "little") + b"\0"


def ix(name, rest=b"", card=CARD, program=PROGRAM):
    return name, rest, card, program


def fill(leg, **k):
    return ix("fill_leg", bytes([leg]) + bytes(8) + b"\1\0\0\0\7", **k)


class Chain:
    def __init__(self, txs):
        self.sigs, self.txs = [], {}
        for i, t in enumerate(txs):
            slot, ixs, err, table = (t + (None, False))[:4] if isinstance(t, tuple) else (UPGRADED + 1 + i, t, None, False)
            keys, loaded, out = [WALLET, BUYER, PROGRAM, ALT], [], []
            for name, rest, card, program in ixs:
                if card not in keys + loaded:
                    (loaded if table else keys).append(card)
                if program not in keys:
                    keys.append(program)
            every = keys + loaded
            for name, rest, card, program in ixs:
                accs = [0] * 8
                accs[lib.CARD_AT[name]] = every.index(card)
                out.append({"programIdIndex": every.index(program), "accounts": accs, "data": lib.b58(disc(name) + rest)})
            s = f"sig{i}"
            self.sigs.insert(0, {"signature": s, "slot": slot, "err": err})
            self.txs[s] = {"transaction": {"message": {"accountKeys": keys, "instructions": out}}, "meta": {"loadedAddresses": {"writable": loaded, "readonly": []}}}

    def rpc(self, method, params):
        if method == "getSignaturesForAddress":
            return self.sigs
        if method == "getTransaction":
            return self.txs[params[0]]
        data = {PROGRAM: b"\2\0\0\0" + lib.raw(DATA), DATA: b"\3\0\0\0" + UPGRADED.to_bytes(8, "little") + b"\1" + lib.raw(WALLET) + bytes(100)}[params[0]]
        return {"value": {"owner": lib.LOADER, "lamports": 5, "data": [base64.b64encode(data).decode(), "base64"]}}


MAKE = [ix("create_card"), ix("place_order")]
FILLS = [[fill(i)] for i in range(6)]
SALE = [[ix("place_sell_order")], [ix("sell_leg", b"\0" + bytes(12))]]
END = [*SALE, [ix("withdraw", FULL)], [ix("close_card")]]


class TestCard(unittest.TestCase):
    def go(self, *txs):
        """None if it passes, else why not"""
        lib.rpc, lib.time.sleep = Chain(txs).rpc, lambda s: None
        with contextlib.redirect_stdout(io.StringIO()):
            try:
                lib.test_card(PROGRAM, CARD)
            except SystemExit as e:
                return str(e.code)

    def no(self, why, *txs):
        self.assertIn(why, self.go(*txs) or "passed")

    def test_whole_life(self):
        self.assertIsNone(self.go(MAKE, *FILLS, *END))

    def test_everything_shared_or_split(self):
        self.assertIsNone(self.go(MAKE, [f[0] for f in FILLS], [e[0] for e in END]))
        self.assertIsNone(self.go([ix("create_card")], [ix("place_order")], *reversed(FILLS), *END))
        self.assertIsNone(self.go(MAKE + [f[0] for f in FILLS] + [e[0] for e in END]))

    def test_card_in_a_lookup_table(self):
        self.assertIsNone(self.go(MAKE, *[(2000 + i, f, None, True) for i, f in enumerate(FILLS)], *END))

    def test_missing_parts(self):
        self.no("no new card", [ix("place_order")], *FILLS, *END)
        self.no("no order", [ix("create_card")], *FILLS, *END)
        self.no("no withdrawal", MAKE, *FILLS, *SALE, END[-1])
        self.no("not closed", MAKE, *FILLS, *END[:-1])
        self.no("no one-signature sale", MAKE, *FILLS, SALE[1], *END[2:])
        self.no("no token sold", MAKE, *FILLS, SALE[0], *END[2:])
        for i in range(6):
            self.no("5 of the 6", MAKE, *FILLS[:i], *FILLS[i + 1 :], *END)
        self.no("5 of the 6", MAKE, *FILLS[:5], FILLS[0], *END)
        self.no("no new card")

    def test_a_holder_purchase_does_not_count(self):
        self.no("Legs [5] were bought by the holder", MAKE, *FILLS[:5], [ix("swap_leg", b"\5" + bytes(16))], *END)
        self.no("no order", [ix("create_card")], *[[ix("swap_leg", bytes([i]) + bytes(16))] for i in range(6)], *END)

    def test_before_the_upgrade_does_not_count(self):
        self.no("no new card", (UPGRADED, MAKE), *FILLS, *END)
        self.no("5 of the 6", (UPGRADED + 1, MAKE), (UPGRADED - 1, FILLS[0]), *FILLS[1:], *END)
        self.no("no new card", *[(500 + i, t) for i, t in enumerate([MAKE, *FILLS, *END])])

    def test_failed_transactions_do_not_count(self):
        self.no("5 of the 6", MAKE, *FILLS[:5], (3000, FILLS[5], {"InstructionError": [0, "x"]}), *END)

    def test_another_card_or_program_does_not_count(self):
        self.no("5 of the 6", MAKE, *FILLS[:5], [fill(5, card=OTHER)], *END)
        self.no("5 of the 6", MAKE, *FILLS[:5], [fill(5, program=ALT)], *END)

    def test_a_part_or_early_withdrawal_does_not_count(self):
        self.no("no withdrawal", MAKE, *FILLS, *SALE, [ix("withdraw", (9_999).to_bytes(2, "little") + b"\0")], END[-1])
        self.no("no withdrawal", MAKE, *FILLS, *SALE, [ix("withdraw", FULL[:2] + b"\1")], END[-1])
        self.no("no withdrawal", MAKE, *FILLS[:5], *SALE, END[2], FILLS[5], END[-1])

    def test_base58(self):
        for a in (PROGRAM, lib.TOKEN, lib.LOADER, "11111111111111111111111111111111"):
            self.assertEqual(lib.b58(lib.raw(a)), a)
        lib.rpc = Chain([]).rpc
        self.assertEqual(lib.program_data(PROGRAM), (DATA, UPGRADED, WALLET, 145, 5))


if __name__ == "__main__":
    unittest.main()
