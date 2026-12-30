# sharp_card

A Solana program for "vault cards". A card is an NFT with its own token accounts.

A person pays SOL into a card. 16% of each pay-in is set aside for each of five stock
tokens (80% in all) and 20% for the SHARP coin. The card holds exactly what its own SOL
bought, plus any SHARP its holder chose to add from their own wallet. There is no shared pot and no share price. Whoever holds the NFT controls the
card. The NFT is locked in the holder's wallet: it can only change hands through this
program's `transfer_card`, which checks what the card holds at that moment.

**Status on 2026-12-30: live on Solana mainnet, still upgradeable, not locked.** Its
program id is `GArX3Y4sU1g5iyBiNXsAC9hUYCDaMn7ZPUTRYSqzAWLG`. The wallet that deployed it is
its upgrade authority and can still replace it. The build on chain is hash
`d9a18cda1538c61e39138ef86a7485514224710a49f209807d057a2cd8061442`, made from commit
`72e39d5d0a5d99ad838f87fcd3d38b9dbfcff2d6`. It has the one-signature buy (`place_order`,
`fill_leg`, `tidy`, `close_order`). It does not have the one-signature sale
(`place_sell_order`, `sell_leg`, `tidy_sell`, `close_sell_order`), also described below.
That arrives with the next run of `launch/6_upgrade.sh`, which had not been run when this
was written. Compare the hash on chain with `launch/verified-build.env` to see which build is
live, and look the address up in an explorer to see whether it still has an upgrade
authority.

## What a holder should know first

- **The program can be replaced until its upgrade authority is removed.** From deploy
  until then, whoever holds that key can change every rule here, including who can take
  tokens out of a card. After it is removed nobody can, and nobody can fix a bug either.
- **The program has not had an outside audit.** It was tested by the people who wrote it.
- **The issuers of the five stock tokens keep power over their tokens inside a card.**
  They can freeze them, pause them or take them back. The program cannot stop that and
  cannot make it good.
- **The issuers' terms exclude US persons.** It has not been confirmed that those terms
  allow a program address to hold the tokens for whoever holds an NFT.
- **Whoever controls the wallet with the NFT controls everything in the card.** There is
  no recovery if that wallet is lost or its key is stolen.
- **A card cannot be sold on a general marketplace.** It moves only through this
  program's `transfer_card`, signed by both sides.
- **Buying is a separate step after a pay-in.** The holder can sign the six swaps one by
  one, or sign once: the pay-in and an order go in one transaction, and a buyer named in
  the order does the six swaps. Until a swap lands, that part of the card is still SOL. A
  swap can fail when the price moves; the SOL then stays in the card and can be swapped
  again or withdrawn.
- **An order trusts its buyer for everything above the signed minimum.** The buyer picks
  the route. A hostile buyer can keep anything above the minimum the holder signed for
  each leg. The program guarantees the minimum and nothing more.
- **A sell order trusts its buyer in the same way.** The holder signs the most tokens that
  may be sold and the least SOL for them. A hostile buyer can keep anything above that
  minimum. A sale can also fail, or not happen; the tokens then stay in the card.
- **Some costs do not come back:** a 0.01 SOL Metaplex fee per card, a small account
  that cannot be closed, network fees and what the pools charge on each swap.
- The rest is under "What the stock tokens can do", "What this depends on" and "Known
  limits".

## What a holder can do

| Step | Instruction | Who signs |
|---|---|---|
| Make a card with a first pay-in | `create_card` | the payer, who receives the NFT |
| Add SOL later, same split | `top_up` | the NFT holder |
| Add SHARP the holder already owns to the card's SHARP leg | `deposit_sharp` | the NFT holder |
| Buy one leg's token with that leg's waiting SOL | `swap_leg` | the NFT holder |
| Let a named buyer do the six buys, within stated minimums | `place_order` | the NFT holder |
| Buy one leg of an order | `fill_leg` | the buyer named in the order |
| Close an empty in-between token account of the card | `tidy` | the buyer named in the order |
| Close an order | `close_order` | the wallet that placed it at any time; anyone once it is filled or expired |
| Let a named buyer sell tokens of the card, within stated minimums | `place_sell_order` | the NFT holder |
| Sell one leg of a sell order; the SOL goes to the holder's wallet | `sell_leg` | the buyer named in the sell order |
| Close an empty in-between token account after a sale | `tidy_sell` | the buyer named in the sell order |
| Cancel or close a sell order | `close_sell_order` | the wallet that placed it at any time; anyone once it is sold or expired |
| Take out any percent of everything, in kind | `withdraw` | the NFT holder |
| Close an emptied card and burn the NFT | `close_card` | the NFT holder |
| Hand the card to someone else | `transfer_card` | the NFT holder and the recipient |
| Close a card-owned token account that is not a leg account | `sweep` | the NFT holder |
| Copy the six balances into the card account for display | `sync` | anyone |
| Fail unless the card holds at least stated amounts | `check_card` | anyone |

`initialize` runs once, signed by the program's upgrade authority. It fixes the six
mints and the metadata base address and makes the collection. There is no setter for
any of it afterwards.

The program takes no fee (the fee of a buy or sell order is set by the holder and goes to its buyer). It has no admin withdrawal, no pause and no admin key. The
one standing power is the program upgrade authority, which can replace the whole
program until it is given up. `initialize` must run before it is given up.

## Design choices

**Buying is done one leg at a time, by the holder or by a buyer the holder names.** A
pay-in only moves SOL into the card account and records how much each leg is owed. The
holder then signs one swap per leg, or places an order. Either way each leg has a minimum
output that the holder signed. Nobody else can trade a card's SOL. SOL that
has not been swapped yet leaves through `withdraw` in the same percent as everything
else, and all of it leaves at `close_card`, so it cannot get stuck.

**An order is one signature for the whole buy.** `place_order` rides behind `create_card`
or `top_up` in the same transaction. It names one buyer, the SOL waiting in each leg, the
least of each token the holder accepts for it, an end time and a fee per leg.

- It fails with `OrderChanged` if the card's waiting SOL is not exactly what the holder
  signed for. Without that, two copies of a retried pay-in could both land and one minimum
  would then cover twice the SOL.
- It works only while its placer holds the card, and for at most a day. If the card is
  handed over it stops working. If the card comes back to that wallet within that time it
  works again. Close the order before handing a card over if that is not wanted.
- The buyer can do one thing with the card's SOL: swap an ordered leg, once, into that
  leg's token, inside the card. The route is chosen by the buyer, so only the checks on
  chain protect the holder. They are the same checks as in `swap_leg`. A hostile buyer can
  route so that the card gets the signed minimum and keep the rest. The minimums are
  therefore what matters, and the page must set them from a fresh quote.
- The fees for the ordered legs sit in the order account. Each fill pays one to the buyer.
  Fees not used, and the order's rent, go back to the holder when the order is closed.
- An order never blocks the holder. `swap_leg`, `withdraw`, `transfer_card` and
  `close_card` work with an order open. If some of the waiting SOL has left, a fill swaps
  what remains and the minimum shrinks in proportion, rounded up.
- `tidy` lets the buyer close an empty in-between token account of the card, for its rent.
  It leaves alone any account with tokens in it or with more SOL than its rent.
- If the buyer does nothing, the SOL stays waiting, and the holder can swap or withdraw it.

**A sell order is one signature for a sale.** `place_sell_order` mirrors the buy order. It
names one buyer, how many tokens of each leg to sell, the least SOL for each, an end time at
most a day away and a fee per leg.

- The SOL a sale brings goes to the holder's wallet inside the same instruction. It never
  mixes with the card's waiting SOL, and the buyer never holds it.
- The buyer can sell each ordered leg once, up to the ordered amount. If the route sells
  only part of it, the sale must still bring the whole minimum, and the rest of the tokens
  stay in the card. The minimum shrinks only when the card itself holds fewer tokens than
  ordered, because the holder took some out: then in proportion, rounded up.
- The holder also signs the balances the page read. The order fails with `NotHeld` if the
  card holds less by then. Without that, "sell half" signed twice could sell half, and then
  half of the rest.
- It works only while its placer holds the card. Handing the card over stops it, and it
  works again if the card comes back to that wallet before it expires. Close it before a
  handover if that is not wanted.
- The holder can cancel it at any time with `close_sell_order`. Anyone can close it once
  every leg is sold or it has expired. The rent and unused fees always go to the holder.
- It never blocks the holder, and it can be open next to a buy order.

**Each card has its own token accounts.** The six leg accounts are the associated
token accounts of the card's own address. A shared account with a ledger would cost
less rent, but a single arithmetic mistake there would let one card take another's
tokens. With separate accounts the token program itself keeps cards apart. The holder
pays the rent of each leg account when it is first made (12,722,880 lamports for all
six, measured) and gets it back at close.

**The swap is checked by its results.** `swap_leg` makes one call into Jupiter v6,
signed only by the card's address. It refuses a route that names any signer. After the
call it checks that at most the stated SOL left the card, that the leg's account went
up by at least the minimum, that nothing in the leg account changed except its
balance, and that every other token account of the card named in the route is
unchanged. A token account the swap itself makes for the card, or hands to the card,
must come out with no delegate and no close authority. An account for an in-between token of a route with several steps may end
with more than it started with, never less.

**SHARP can be added directly, nothing else can.** `deposit_sharp` moves SHARP out
of a token account the signing holder owns into the card's SHARP leg account and
updates the card's recorded SHARP amount in the same instruction. It is a plain
token transfer: no swap, no SOL, no fee. The mint must be the SHARP mint fixed at
`initialize`; there is no instruction that deposits a stock token. It is its own
top level step, so it cannot run in the middle of a swap and a swap never counts a
deposit as its own output. In a handover transaction it can only come before
`transfer_card`, signed by the outgoing holder with the outgoing holder's own SHARP,
which only adds to what the recipient receives.

**The NFT is a classic Metaplex Token Metadata NFT in a verified collection, with zero
royalties.** That is the standard every wallet and marketplace reads, and "holds one
token of this mint" is a check the token program enforces. Cost: Metaplex keeps a
0.01 SOL fee per card that does not come back at close. Metaplex Core would be cheaper
per card and was not chosen because wallet and marketplace support for it is less
uniform. This is a judgement from memory, not something measured here.

**The NFT is locked, and cards move only through the program.** `create_card` makes
the program's config address the token delegate of the holder's NFT account and
freezes that account through Metaplex. The NFT shows in the wallet as usual, but it
cannot be transferred, listed through a delegate, or burned outside this program,
so a card cannot be sold on a general marketplace, where a seller could empty it
just before the sale lands. Only the program can unlock it, and it does so in two
places: inside `transfer_card`, which locks it again in the recipient's wallet in the
same instruction, and inside `close_card`, which burns it. No key can unlock a card;
the config address signs only from inside the program. Every holder instruction
(`top_up`, `deposit_sharp`, `swap_leg`, `place_order`, `withdraw`, `sweep`, `close_card`,
`transfer_card`, `place_sell_order`), and the buyer's `fill_leg`, `tidy`, `sell_leg` and
`tidy_sell`, refuses unless the NFT is in that
locked state.

**A card changes hands with the recipient's own minimums.** `transfer_card` is signed
by the holder and the recipient. The recipient states the least of each token and of
waiting SOL they will accept. The program checks those against the real balances as
the last step, and refuses if a leg account that holds tokens is frozen. Payment is
not the program's business: the recipient's payment rides in the same transaction, in
front, so it is undone if the check fails. `transfer_card` must be the last
instruction of its transaction and cannot be called by another program, so nothing
runs with the recipient's signature once the recipient is the holder. What the
recipient's client must do on its side is in INTERFACE.md, "Receiving a card safely".

**Closing does not have to depend on Metaplex.** `close_card(true)` unlocks and burns
the NFT through Metaplex. Metaplex is an upgradeable program that this one does not
control, so `close_card(false)` closes the card and pays everything out without any
call to it. The NFT then stays in the wallet, locked for good, with no card behind
it. `withdraw` does not call Metaplex either, so tokens and SOL can always leave.

**Withdrawals round down.** The card keeps the rounding. Repeated small withdrawals
can never add up to more than a single large one.

**One stuck leg does not trap the rest.** `withdraw` takes a skip mask. If a stock
token account is frozen, or the token is paused by its issuer, the holder skips that
leg and takes the other five and the SOL. The stuck leg stays in the card until it can
move. A card cannot be closed while a leg still holds tokens.

## What the stock tokens can do (measured on mainnet, 2026-12-29)

All five stock mints are Token-2022. Each carries: permanent delegate, pausable
(not paused), default account state (initialized), scaled UI amount (multiplier 1.0),
confidential transfer mint, transfer hook (no hook program set), metadata pointer and
token metadata. None carries a transfer fee. All have a mint authority and a freeze
authority. Four have 8 decimals; RKLB has 6.

What follows from that:

- The issuer can freeze a card's account for a token, pause the token, or take tokens
  out of a card with the permanent delegate. The program cannot prevent this. It
  reports real balances (`sync`, `check_card`) and does not block the other legs.
- The issuer can set a transfer hook program later. `withdraw` and `sweep` pass every
  extra hook account through, whatever it is, never as a signer; tested with hooks
  that list the Token program, Token-2022 and the card itself. The client works the
  accounts out from the mint and the hook's list account. A swap route would need
  them too, and that is untested with a real hook.
- The issuer can pause a token. The program cannot see a pause (it is stored in the
  mint), so `transfer_card` cannot refuse a card whose token is paused. The
  recipient's client must read the mints; `card_tx transfer` does.
- The mint data used by the tests is a copy of the real mint accounts, in `fixtures/`.

## Costs measured in the local tests

The rent figures here are at the rate the local tests use, 6,960 lamports a byte.
Mainnet asked for 2,575 a byte when read on 2026-12-29, so rent there is about 37% of
what is listed. The 0.01 SOL Metaplex fee inside the `create_card` figure is the same on both.

- `create_card`: 22,052,760 lamports on top of the pay-in (card account, NFT mint,
  NFT token account, metadata with the 0.01 SOL Metaplex fee, edition).
- Six leg accounts: 12,722,880 lamports, paid as each is first made, back at close.
- Create, withdraw everything and close, with no swap: 11,476,600 lamports net
  (the Metaplex fee, the NFT mint account that cannot be closed, network fees).
- `transfer_card`: the recipient pays 2,039,280 lamports for their NFT token account
  if it does not exist; the old holder gets the same amount back from theirs. The
  lock itself adds no account and no rent.
- An order account, to buy or to sell, is 217 bytes. The holder pays its rent and gets it back when the order
  is closed.
- Program size: the build with the one-signature buy is 473,064 bytes built locally, against
  424,056 for the first one. The build with the sale is larger again; its size is known once
  the Docker build is made, and `launch/6_upgrade.sh` prints it. An upgrade costs rent for
  the bytes the program's account is short of, which stays there, and a deposit for the
  upload, which comes back when the upgrade lands. The script shows both before it asks.
- Compute units: create 233,694; payment and transfer 125,244; withdraw everything
  and close 265,106; a swap with the test route 145,710; a SHARP deposit about
  26,000 (41,000 when the card's SHARP account is made in the same transaction).
  Real routes use more: see the next section.

## A card's life on copied mainnet accounts

Run on 2026-12-29 in LiteSVM with the deployable build, the real Jupiter program, the
real pools and their programs, the real mints, Metaplex and lookup tables, all copied
from mainnet by reading accounts. Nothing was sent to a cluster. Card: 1 SOL, six
swaps, 5,000 SHARP added, 0.5 SOL more, six swaps, 25% out, handed over for 2 SOL,
everything out and closed by the new holder. After every step `check_card` passed for
the exact balances and refused one more of any of them.

| Step | Route | Compute units | Bytes (limit 1,232) | Accounts (limit 64) |
|---|---|---|---|---|
| initialize | | 161,475 | 777 | 19 |
| create_card | | 224,174 | 657 | 16 |
| SPCXx, 0.16 SOL | Meteora DLMM Pro, Whirlpool | 362,129 | 1,079 | 40 |
| HOODx, 0.16 SOL | Meteora DLMM Pro, Whirlpool | 379,021 | 988 | 41 |
| ANTx, 0.16 SOL | Whirlpool three times | 517,295 | 969 | 45 |
| RKLB, 0.16 SOL | Manifest, Raydium CLMM | 329,322 | 814 | 35 |
| PLTRx, 0.16 SOL | Manifest, Whirlpool | 323,767 | 813 | 34 |
| SHARP, 0.2 SOL | Meteora DAMM v2 | 163,902 | 775 | 21 |
| deposit_sharp | | 37,949 | 533 | 12 |
| top_up | | 18,499 | 360 | 7 |
| SPCXx, 0.08 SOL | Meteora DLMM Pro, Whirlpool | 345,532 | 1,048 | 40 |
| HOODx, 0.08 SOL | Meteora DLMM Pro, Whirlpool | 356,262 | 955 | 40 |
| ANTx, 0.08 SOL | Whirlpool, Meteora DLMM, Manifest | 476,719 | 1,161 | 46 |
| RKLB, 0.08 SOL | Raydium CLMM twice | 352,132 | 847 | 38 |
| PLTRx, 0.08 SOL | Meteora DLMM, Whirlpool | 366,806 | 913 | 37 |
| SHARP, 0.1 SOL | Meteora DAMM v2 | 154,824 | 775 | 21 |
| six wallet accounts + withdraw 25% | | 237,423 | 1,106 | 28 |
| payment + transfer_card | | 128,443 | 951 | 21 |
| six wallet accounts + withdraw 100% + close | | 399,567 | 990, with a table of the common addresses | 34 |

- Closest to a limit: a three pool route at 1,161 bytes. A route with one more pool or
  fewer lookup table hits may not fit; ask again with a lower `--max-accounts`.
- The full exit with the wallet's six accounts made in front is 1,328 bytes without a
  lookup table and does not fit. It also came within 433 units of the 400,000 that
  `card_tx` used to ask for, and passed it in another run, so `withdraw` and `close`
  now ask for 800,000.
- Not run: routes through **ZeroFi** and **BisonFi**. With copied accounts ZeroFi
  returns its own error 5 and BisonFi pays out nothing. ZeroFi does the same when a
  plain wallet runs the same route with no card involved, so it is not the card
  program. Both are market maker programs; a price that has gone stale in the copy is
  the likely reason, not a proven one. `--dexes proven` leaves both out.
- Some answers failed on Jupiter's own slippage check (6001) at 1% slippage and passed
  with a fresh answer. A swap that fails leaves the SOL waiting in the card.

To run it again: `scripts/copy_mainnet.py`, then the command at the top of
`tools/card_client/tests/mainnet_copy.rs`. It needs a fresh copy, so `./test.sh` skips it.

## Transactions a holder signs

Every transaction has one signer, the holder, except a handover, which the recipient
signs too.

With an order the holder signs once: `create_card` and `place_order` in one transaction
(851 bytes), or `top_up` and `place_order` (554 bytes). The buyer then signs the six fills
and pays their network fees. The SHARP leg's fill, with the saved live answer, is 921 bytes
without a lookup table. Closing an order early is one more signature (`close_order`).

A sale with a sell order is also one signature: `place_sell_order` (788 bytes, 14 accounts).
The buyer then signs one sale per leg and pays its network fee. With six saved live Jupiter
answers those came to 618 to 689 bytes with the answers' lookup tables. Cancelling is one
more signature (`close_sell_order`); replacing one is not, since the close fits in front of
the new order (802 bytes).

Without an order:

1. Create: one transaction.
2. Buy: one transaction per leg, six in all. A route through more than
   one pool needs Jupiter's lookup tables to fit. With six saved live Jupiter answers for 0.16 SOL per leg they came
   to 577 to 733 bytes (limit 1,232) and 25 to 46 accounts (limit 64); executed ones came
   to 813 to 1,161 bytes. The SHARP leg
   goes through its one pool (Meteora DAMM v2, SHARP against SOL): with the saved
   live answer for 0.2 SOL, 570 bytes with Jupiter's lookup table, 908 without, 21
   accounts.
3. Top up: one transaction, then up to six swaps again.
   Add SHARP: one transaction (`deposit_sharp`, 545 bytes with the creation of the
   card's SHARP account in front, 471 without). No swap follows.
4. Withdraw a percent: one transaction. Making the holder's six wallet token accounts
   in the same transaction also fits.
5. Close: `withdraw` 100% and `close_card`, always in one transaction (1,216 bytes).
   If the wallet's six token accounts must be made in the same transaction, or a
   token has a transfer hook, it needs a lookup table of the common addresses.
6. Hand over: one transaction with the recipient's payment and `transfer_card`
   (963 bytes), signed by both. `transfer_card` is the last instruction.

## Build and test

```
./test.sh
```

Needs Rust 1.89.0, Anchor 1.2.2 crates and the Solana tools with `cargo build-sbf`.
It builds the program twice (the real one, and one that also accepts the test swap
program), builds the test swap and hook program, and runs 102 program tests in LiteSVM
against the real Metaplex Token Metadata binary, plus 29 client tests (19 in the
library, 10 that run `card_tx`). Set
`CARGO_TARGET_DIR` to share a build cache with a sister project.

`python3 launch/test_lib.py` tests the check that `5_make_immutable.sh` makes on the test
card (10 tests, made-up transactions, no network).

## Verified build

The program that gets deployed must be built inside Docker, the same way as the SHARP
vault program:

    solana-verify build --library-name sharp_card --arch v3 \
        -b solanafoundation/solana-verifiable-build:4.1.2

The result is `launch/sharp_card.so`. Its hash, the source commit and the image are in
`launch/verified-build.env`. Only that file is deployed: `launch/1_deploy.sh` and
`launch/6_upgrade.sh` refuse any other. For an upgrade, push the source first, build that
commit with the command above, copy the result to `launch/sharp_card.so`, and put its hash
and the commit in `launch/verified-build.env`. Each script then checks the program on chain against the same hash. To check
it yourself, run the command above on that commit and compare:

    solana-verify get-executable-hash target/deploy/sharp_card.so
    solana-verify get-program-hash -u https://api.mainnet-beta.solana.com \
        GArX3Y4sU1g5iyBiNXsAC9hUYCDaMn7ZPUTRYSqzAWLG

A normal local build does not have to match the Docker build byte for byte, so the
output of `./test.sh` is for testing and is not deployed.

## Client

`tools/card_client` builds unsigned transactions for a wallet to sign. It signs
nothing, sends nothing and makes no network calls. `card_tx` is its command line
form. `scripts/jupiter_route.py` asks Jupiter's public API for a quote, the swap
instruction and a second quote (read only), for purchases only so far. See INTERFACE.md.

The client does not trust a Jupiter answer. It accepts only the plain `route`
instruction with the card's own accounts at fixed places and no platform fee, needs
a second quote that agrees before it accepts a minimum output, refuses swap data
with anything after the fee byte or with a pool type it cannot read to the byte,
refuses a transaction that names more than 64 accounts, and always puts the close in the same
transaction as a withdrawal of everything.

## What this depends on

- **Metaplex Token Metadata** (upgradeable, not ours). Used by `create_card`,
  `transfer_card` and `close_card(true)`. If it changed so that those calls fail, new
  cards and handovers would stop. `top_up`, `deposit_sharp`, `swap_leg`, `place_order`,
  `fill_leg`, `tidy`, `close_order`, the four sale instructions, `withdraw`, `sweep` and `close_card(false)` make no call to it, so nothing a card holds can be trapped by
  it. If it changed so that a frozen NFT could be thawed by someone else, the lock
  would be weaker; the program still requires the locked state for every holder
  instruction, so a card whose NFT was moved that way would stop working, and
  nothing in this program could put it back.
- **Jupiter v6** (upgradeable, not ours). The only swap program the real build
  accepts. The program trusts nothing about it and checks results. If Jupiter went
  away, waiting SOL could not be swapped and would leave through `withdraw`, and tokens
  could not be sold from inside a card and would leave the same way.
- **Token and Token-2022**, and the stock token issuers' powers listed above.

## Launch order

The scripts in `launch/` do one step each. Each one checks that it is talking to
mainnet, says what the step costs, asks before it sends, and can be run again. Steps 1 to
4 are done, and `6_upgrade.sh` has been run once, for the one-signature buy. What is left is
the upgrade that adds the sale, and step 5, which is the last one.

1. `1_deploy.sh` deploys the verified build. The deploying wallet becomes the upgrade
   authority. The build in `.build/test` also accepts a test swap program and must never
   be deployed; the script takes only the file with the recorded hash.
2. `2_init.sh` runs `initialize`: the six mints and the metadata base address
   `https://cards.investwithmeh.io/c/`, both permanent. It refuses until that address
   serves the collection's JSON.
3. `3_lookup_table.sh` makes the lookup table of common addresses. Its authority is the
   deploying wallet and it is not frozen. That wallet can add addresses or retire the
   table. Neither touches a card. Without a table, a wallet with no
   accounts for the six tokens has to make them in a transaction of its own before the
   full exit.
4. `4_verify.sh` writes the public verified build record.
5. `6_upgrade.sh` puts the build with the sale in place of the one that is live now, at the
   same address. Cards and buy orders made before it keep working. It takes only the file
   with the recorded hash and replaces only the build named in it, makes the program's
   account larger if needed, uploads the file to a temporary account and then swaps it in.
   The old program stays live until the last transaction. If it stops half way, run it
   again: it carries on with the same temporary account.
   The page and the buyer service must not offer the sale before it.
6. `4_verify.sh` again, so that the public record names the new commit.
7. One real card on mainnet with a small amount, made after the upgrade: create and order
   in one signature, six fills by the buyer through real Jupiter, sell part of it with a sell
   order and see the SOL arrive in the wallet, withdraw everything and close. Also hand a
   card to a second wallet, withdraw a part, and run `close_card(false)` on a second card.
8. `5_make_immutable.sh CARD_NUMBER` removes the upgrade authority for good. It refuses
   until the chain shows that this card was made, ordered, filled in all six legs, paid out
   in full and closed, all after the last upgrade. Legs bought with `swap_leg` do not count.
   It also refuses unless at least one token was sold through a one-signature sale. It does not look for the handover or for the second card: check those by hand. After it nothing can be fixed.

## Known limits

- Real Jupiter swaps have been executed only in LiteSVM on copied mainnet accounts,
  not in this repository's tests on a cluster. Routes through ZeroFi and BisonFi have not
  been executed at all.
- `fill_leg` has been run only with the test swap program, in LiteSVM and on a local
  validator, not with a real Jupiter route. It runs the same swap code as `swap_leg`.
- `sell_leg` has been run only with the test swap program, in LiteSVM. Six live Jupiter
  answers for a sale were read and pass the client's checks, but none was executed.
- A sell order can sell for less than the market if its minimum is low or old. The program
  knows no prices.
- The program cannot tell a good fill from a poor one above the signed minimum, and it
  cannot make a buyer act.
- The holder decides when and whether to swap each leg. A holder can leave a leg as
  SOL, including the SHARP leg.
- The NFT cannot be burned or moved outside the program while it is locked, and it is
  locked from creation. A card whose leg account is frozen while holding tokens
  cannot be handed over until the issuer lifts the freeze.
- A recipient must sign the handover transaction itself, because `transfer_card`
  cannot be called by another program. An address owned by a program, such as a
  multisig vault, cannot receive a card. A plain wallet whose key is shared or held
  by a service can.
- The client can check where Jupiter's swap data ends only for the pool types
  seen in live answers (Meteora DAMM v2, the type of the one pool SHARP
  trades in, among them). A route through another pool type is refused
  unless `--allow-unknown-pools` is given. If SHARP's liquidity moves to a pool of
  another type, or Jupiter changes the DAMM v2 step, that step layout has to be
  added to `JUPITER_STEPS` in the client, or that flag used.
- The second quote comes from Jupiter by default, the same source as the route. It
  catches a stale or altered answer, not a wrong price on Jupiter itself.
- Transfer hook accounts whose addresses are derived from seeds are worked out from
  the published layout and have not been run against a real hook. Fixed addresses
  have.
- In-between token accounts must be swept before the card is closed. After close
  nothing can sign for them and their rent is lost. The client sweeps them in the
  same transaction as the swap.
- A closed card leaves behind its NFT mint account (supply 0) and a one byte Metaplex
  metadata account. One closed with `close_card(false)` leaves the whole NFT behind,
  locked, with no card.
- The amounts stored in the card account are a copy for display. They are fresh after
  a swap, a withdrawal, a `deposit_sharp` (the SHARP amount) or `sync`. A gift to a leg account or a seizure by an issuer
  shows only after the next `sync`. `withdraw` and `check_card` always use the real
  balances.
