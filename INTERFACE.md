# sharp_card interface

For the card page and the image Worker. Byte offsets are little endian and counted
from the start of the account data. Everything here is checked by the tests in
`tools/card_client` (`decoders_match_the_program_layout`) or in
`programs/sharp_card/tests/card.rs`.

Program id: `GArX3Y4sU1g5iyBiNXsAC9hUYCDaMn7ZPUTRYSqzAWLG`

## Changes

### Latest (one-signature sale)

Four new instructions and one new account. A holder signs one sell order, and a buyer named
in it sells tokens out of the card, leg by leg. The SOL goes straight to the holder's
wallet. Every older instruction has the same accounts, data and codes as before, and cards
and buy orders made before the upgrade work unchanged. None of this is on chain until
`launch/6_upgrade.sh` has been run with the new build; before that these instructions fail
with 101 (unknown instruction).

- New instructions `place_sell_order`, `sell_leg`, `tidy_sell`, `close_sell_order`. See
  "Instructions", and "A sale with one signature" for the flow.
- New account `SellOrder`, 217 bytes, the same length as a card and a buy order. Tell them
  apart by the first 8 bytes. See "Sell order account". A sell order and a buy order of the
  same wallet can be open on a card at the same time.
- New events `SellOrderPlaced` and `LegSold`. New errors 32 `NotHeld` and 33 `WrongSale`.
- **The SOL of a sale never mixes with the card's waiting SOL.** `pending` does not change,
  and the card cannot swap or withdraw that SOL later. It is in the holder's wallet when the
  instruction ends.
- **A sale that sells only part of the tokens must still bring the whole minimum.** The
  tokens it did not sell stay in the card, and the leg counts as sold.
- **What a sell order does not protect against.** The buyer chooses the route. A hostile
  buyer can keep anything above the signed minimum. Set `min_sol` from a fresh quote.
- Client: `place_sell_order_ix`, `sell_leg_ix`, `sell_leg_ixs`, `tidy_sell_ix`,
  `close_sell_order_ix`, `sell_order`, `decode_sell_order`, `jupiter_ask_sell`,
  `sell_route_from_jupiter`, `check_sell_quotes`. `card_tx` has `ask-sell`,
  `read-sell-order`, `place-sell-order`, `sell`, `tidy-sell` and `close-sell-order`, and
  `addresses` prints `sell_order` when it is given a holder.

### Before that (one signature)

Four new instructions and one new account. A holder signs one transaction, the pay-in and
an order, and a buyer named in the order does the six swaps. Every older instruction has
the same accounts, data and codes as before, and cards made before the upgrade work
unchanged. This is the build that is live on mainnet now (source commit
`72e39d5d0a5d99ad838f87fcd3d38b9dbfcff2d6`).

- New instructions `place_order`, `fill_leg`, `tidy`, `close_order`. See "Instructions".
- New account `Order`, 217 bytes, the same length as a card. Tell them apart by the first
  8 bytes, never by length. See "Order account".
- New event `OrderPlaced`. New errors 26 to 31.
- An order works only while its placer holds the card, and for at most a day. It can work
  again if the card comes back to that wallet within that time.
- **What an order does not protect against.** The buyer chooses the route in `fill_leg`,
  so only the checks on chain protect the holder. A hostile buyer can keep anything above
  the signed minimum. Set `min_out` from a fresh quote.
- `place_order` states the lamports waiting in each leg as they will be after the pay-in in
  front of it. If the card then holds anything else it fails with `OrderChanged` (6030) and
  the pay-in is undone with it. Read the card again, check whether an earlier try landed,
  and rebuild.
- Client: `place_order_ix`, `fill_leg_ix`, `fill_leg_ixs`, `tidy_ix`, `close_order_ix`, the
  order's address and its decoder. `card_tx` has `read-order`, `place-order`, `fill`,
  `tidy` and `close-order`, and `addresses` prints the order's address when it is given a
  holder.
- The program is 473,064 bytes built locally (424,056 before).

### Before that (the real program id)

- The program id is now the one that will be deployed (above). Every address derived
  from it changed: the config, the collection and all card and NFT addresses. Anything
  that has the old id or an address made from it must be updated.
- The program carries a security.txt block. No instruction, account, error code or
  layout changed. It is 424,056 bytes (424,176 before).
- `launch/2_init.sh` passes `https://cards.investwithmeh.io/c/` as `base_uri`.
- `launch/3_lookup_table.sh` prints the address of the lookup table of the common
  addresses (`common_addresses` in the client, 19 of them). A page passes it with the
  full exit.
- Client: new `initialize_ix`, used only by the launch tool.

### Before that (real swaps on copied mainnet accounts)

Client only. The program is unchanged.

- `route_from_jupiter` and `card_tx swap` read four more step types to the byte. Three
  pool types have two step numbers each, an older and a newer, and live answers use
  both. Any page with its own reader needs these rows too, or it refuses good routes:

  | Step number | Own bytes | Jupiter's name |
  |---|---|---|
  | `0x11` | 1 | Whirlpool |
  | `0x1a` | 0 | Raydium CLMM (also PancakeSwap pools) |
  | `0x26` | 0 | Meteora DLMM |
  | `0x4b` | 4, all zero | Meteora DLMM |

  Seen and still refused: Scorch `0xcf`, Archer `0xae`.
- `card_tx withdraw` and `card_tx close` ask for 800,000 compute units by default (was 400,000). Making
  the wallet's six accounts, withdrawing 100% and closing used 399,567 units in one run
  and more than 400,000 in another. A page that sets its own limit should do the same.
- `scripts/jupiter_route.py --dexes proven` asks only for pool types that have been
  executed locally (it leaves out ZeroFi and BisonFi).
- Measured compute units, sizes and accounts of every step: README.md, "A card's life
  on copied mainnet accounts".

### Before that (the NFT's on-chain name and symbol)

- The NFT's on-chain name is now `SHARP Vault Card No. 0001` (was
  `Sharp Card No. 0001`) and its symbol `SHARPCARD` (was `SCARD`), the same strings
  the image Worker's metadata JSON carries, so a wallet shows one name whichever
  it reads. The collection NFT is named `SHARP Vault Cards` (was `Sharp Cards`),
  symbol `SHARPCARD`.
- The number is padded to four digits and grows past them: `No. 0001`, `No. 9999`,
  `No. 10000`. Metaplex allows 32 bytes for a name and 10 for a symbol. The name
  fits up to card 99,999,999,999 (exactly 32 bytes there). From card
  100,000,000,000 on the program writes `SHARP Card <number>` instead, which fits
  every number, so `create_card` can never fail on the name. The Worker's JSON
  keeps the long form there; that is the only place the two would differ.
- Nothing else changed: accounts, data, discriminators, error codes, sizes of
  transactions. Client: new `nft_name(number)` returns the pair. The program is
  424,176 bytes (423,800 before).
- `base_uri` (unchanged, stated here because the Worker now exists): `initialize`
  takes 1 to 128 bytes. A card's metadata address is `base_uri` followed by the
  card number in plain decimal with no padding, so for the Worker's
  `<host>/c/<card number>` pass `https://<host>/c/` with the trailing slash. The
  collection NFT's address is `base_uri` + `collection`, so `<host>/c/collection`.
  `base_uri` cannot be changed after `initialize`: the config account is made once
  and no instruction writes to it again, and every NFT's metadata is written as
  immutable, so the address inside an existing NFT cannot be changed either. Only
  replacing the program through its upgrade authority, while that still exists,
  could add a setter for cards made later.

### Before that (`deposit_sharp`)

New instruction. The holder moves SHARP they already own from their own wallet
into the card's SHARP leg. Nothing else in the program changed: every other
instruction has the same accounts, data and codes as before.

- `deposit_sharp(amount: u64)`. Data is 16 bytes: discriminator `09fa29737b510c4b`,
  then `amount` as a little endian u64, in SHARP's smallest units (6 decimals, so
  1 SHARP = 1,000,000). `amount` must be over zero (`ZeroAmount`, 6008).
- Eight accounts, in this order:

  | # | Account | Signer | Writable |
  |---|---|---|---|
  | 0 | holder | yes | no |
  | 1 | card | no | yes |
  | 2 | nft_token: the holder's token account for the card's NFT | no | no |
  | 3 | config | no | no |
  | 4 | sharp_mint: `config.mints[5]` | no | no |
  | 5 | holder_sharp: a SHARP token account the holder owns (normally the holder's associated token account) | no | yes |
  | 6 | card_sharp: the card's SHARP leg account (the card's associated token account for the SHARP mint, Token program) | no | yes |
  | 7 | token_program: `TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA` | no | no |

- The holder is the fee payer and the only signer. Same holder check as `top_up`:
  the NFT account must belong to the signer, hold the card's one NFT and be in the
  locked state (`NotHolder` 6005, `NftNotLocked` 6006).
- SHARP only. Account 4 must be the config's SHARP mint and account 5 must be an
  account of that mint (`BadMint` 6001 otherwise). A stock token cannot be deposited.
- New error 25 `NotYourTokens` (6025): account 5 is not owned by the signer. Being
  the delegate of somebody else's account is not enough.
- Account 6 must be exactly the card's SHARP leg account and it must exist
  (`BadAccounts` 6000 otherwise). It does not exist on a card whose SHARP leg has
  never been swapped, so always put an idempotent "create associated token account"
  for it in front (payer = holder, wallet = card, mint = SHARP, Token program).
  The client's `deposit_sharp_ixs` and `card_tx deposit-sharp` do that. Its rent
  (2,039,280 lamports) comes back to the holder when the card is closed.
- It is a plain token transfer signed by the holder. No swap, no SOL moves, no
  split, no fee. The card's waiting SOL (`pending`) and its pay-in records are not
  touched.
- The card account's `amounts[5]` is set to the leg account's real balance in the
  same instruction, so the page, `check_card`, `withdraw`, `close_card`,
  `transfer_card` and the card image see the deposit at once. No `sync` is needed.
  Deposited SHARP is the card's from then on: it comes out through `withdraw` like
  the rest and goes with the card in a `transfer_card`.
- New event `SharpDeposited {number: u64, amount: u64, held: u64}` (`held` is the
  card's SHARP balance after the deposit).
- In one transaction with other instructions: it can go in front of a `swap_leg`
  or behind it (a deposit never counts toward a swap's `min_out`, which is measured
  inside the swap). It can go in front of `transfer_card`, where it only adds to
  what the recipient receives, and never behind it (`NotLastInstruction`). It cannot
  move the recipient's SHARP (`NotYourTokens`), and a swap route cannot call it.
- Client: `deposit_sharp_ix`, `deposit_sharp_ix_from` (another SHARP account of the
  holder's), `deposit_sharp_ixs` (account creation, then the deposit).
  `card_tx deposit-sharp HOLDER CONFIG NUMBER AMOUNT BLOCKHASH [--from TOKEN_ACCOUNT]`.
- Sizes, with the two compute budget instructions: the deposit alone 471 bytes
  (412 with a table of the common addresses), 10 accounts; with the account
  creation in front 545 bytes (455 with the table), 12 accounts. Limit 1,232.
- Compute units in the local tests: about 26,000 for the deposit alone, about
  41,000 with the account creation. `card_tx` asks for 400,000 by default; 60,000
  is plenty.
- The program is 423,800 bytes (412,592 before).

### Before that (the SHARP leg's pool)

Client only. The program is unchanged: `swap_leg` never looks at pool types.

- `route_from_jupiter` and `card_tx swap` now read a seventh pool type to the byte:
  Meteora DAMM v2, Jupiter's step number `0x4d`, with no bytes of its own (the step
  is `4d`, percent, input index, output index). SHARP
  (`96GQHCU6vBhgqzpv3ceYH1rdGMQFmJg6KwdSBimKgTWb`) trades in one pool of that type,
  `DRvr1LEu9F9j3ttFPddWtvGu3arnNRQDtfL8HTDszjbL`, against SOL, so a leg 5 swap is
  accepted without `--allow-unknown-pools`, with every check the stock legs get,
  the exact end of the data included.
- The row was read off a live Jupiter answer saved on 2026-12-29 as
  `tools/card_client/tests/fixtures/route_sharp.json` (0.2 SOL for card 1). Route of 24 accounts: Jupiter's nine, then the pool
  program `cpamdpZCGKUy5JxQXB4dcpGPiikHawvSWAd6mEn1sGG`, the pool authority, the
  pool, the card's wrapped SOL account, the card's SHARP account, the two vaults,
  the SHARP mint, the wrapped SOL mint, the card, the Token program twice, the pool
  program (no referral), its event authority, the pool program.
- Size of that swap transaction: 570 bytes with Jupiter's lookup table, 908 without
  (it fits either way), 21 accounts.

### Before that (after the first `transfer_card` build)

For a page that already builds against the first `transfer_card` build:

- `transfer_card` takes one more account, the instructions sysvar
  `Sysvar1nstructions1111111111111111111111111`, read only, at position 12, right
  after `metadata_program`. The six leg accounts move to positions 13 to 18. 19
  accounts in all; the data is unchanged (64 bytes).
- `transfer_card` must be the last instruction of its transaction and must be called
  directly, not from inside another program. Otherwise it fails with the new error
  24 `NotLastInstruction` (6024). Compute budget instructions, the payment and a
  `check_card` go in front of it. Two handovers cannot share a transaction.
- Because it must be called directly, the recipient must be an address that signs
  the transaction itself. An address owned by another program (a multisig vault,
  say) cannot receive a card.
- `swap_leg`: a route account that sits at the address of one of the card's other
  five leg accounts must already exist as the card's token account before the swap
  (`BadAccounts` if nothing is there yet), and must still be the card's own after it
  (`CardTampered`). Make every leg account the route touches before the swap; the
  client already refuses a route through another leg's token.
- Client: `route_from_jupiter` reads the route plan from the front and refuses data
  that does not end right after the fee byte, and a route through a pool type it
  cannot read to the byte. New `route_from_jupiter_with` and
  `card_tx swap --allow-unknown-pools`. `unsigned_tx_for` refuses anything after
  `transfer_card`. New constant `INSTRUCTIONS_SYSVAR`.
- Sizes: payment + `transfer_card` is 963 bytes (930 before), 21 accounts (20
  before). The program is 412,592 bytes (403,856 before).

### Earlier

Everything that differs from the interface before the lock.

Program:

- The card's NFT is locked from `create_card` on. The config address is the token
  delegate of the holder's NFT account (for the one token) and the account is frozen
  through Metaplex. The NFT shows in the wallet. It cannot be transferred, listed
  through a delegate, or burned outside this program. See "The lock".
- New instruction `transfer_card(min_tokens, min_pending)`: the only way a card
  changes hands. Holder and recipient both sign. See "Receiving a card safely".
- Every instruction that needs the holder now needs the locked state as well, where
  before it needed "no delegate, not frozen". Error 6 is renamed from `NftEncumbered`
  to `NftNotLocked`; the code is the same (6006).
- `top_up` takes one more account, the config address, at position 3 (before the
  system program), and now also requires the locked state.
- `close_card` takes one argument, `burn_nft: bool`. The account list is unchanged.
  With `true` it unlocks and burns the NFT. With `false` it makes no call to
  Metaplex.
- `check_card` takes one more argument in front, `nft_mint`, and fails with
  `WrongCard` if the card is not that mint's card. It also fails with `LegFrozen` if
  a leg account that holds tokens is frozen.
- `withdraw` and `sweep` pass every extra account on to every Token-2022 transfer,
  never as a signer, with its writable flag. Before, an extra equal to a token
  program id or to the card address was dropped, and a hook that listed one of those
  stranded the leg.
- `swap_leg` checks, after the swap, every route account that is now a token account
  of the card, including ones the swap itself made: no delegate, no close authority,
  owned by the token program it had. Fails with `CardTampered`.
- New errors 21 `LegFrozen`, 22 `BadRecipient`, 23 `WrongCard`. New event
  `CardTransferred {number, from, to}`.
- Account sizes and the cost of a card are unchanged.

Client (`tools/card_client`, `card_tx`, `scripts/jupiter_route.py`):

- `card_tx` output is `{transaction, bytes, accounts, signers}`; `signers` is a list
  in signature order (before: one `signer`).
- `card_tx swap` needs a second quote and refuses if it disagrees. A Jupiter answer
  must be the plain `route` instruction with the card's accounts at fixed places and
  no platform fee. The script always sends `maxAccounts`. A transaction naming more
  than 64 accounts is refused.
- `card_tx withdraw` with 10000 and mask 0 always adds `close_card`.
- `card_tx withdraw`, `close` and `transfer` need the mint account data (`--mint`)
  and work out transfer hook accounts (`--hook-list`).
- New `card_tx transfer`, `close --no-burn`.
- Library: `withdraw_ix`, `close_card_ix`, `top_up_ix`, `check_card_ix` changed
  their arguments; new `transfer_card_ix`, `withdraw_all_and_close_ixs`,
  `check_quotes`, `mint_facts`, `hook_metas`, `unsigned_tx_for`.

## Addresses

All are program derived addresses of the card program unless noted. `number` is the
card number as 8 bytes, little endian.

| Thing | Seeds |
|---|---|
| Config | `"config"` |
| Collection mint | `"collection"` |
| Card | `"card"`, number |
| Card's NFT mint | `"nft"`, number |
| Metadata (Metaplex program) | `"metadata"`, Metaplex id, mint |
| Master edition (Metaplex program) | `"metadata"`, Metaplex id, mint, `"edition"` |
| Order | `"order"`, card address, address of the wallet that placed it. One per card and wallet |
| Sell order | `"sell"`, card address, address of the wallet that placed it. One per card and wallet |
| Card's account for leg i | associated token account of (card, mint i, token program i) |
| Card's wrapped SOL account | associated token account of (card, wrapped SOL mint, Token program). Exists only inside a swap. |
| Holder's NFT account | a Token program account of the holder holding 1 of the NFT mint, in the locked state. `create_card` and `transfer_card` always use the associated one |

Legs: 0 SPCXx, 1 HOODx, 2 ANTx, 3 RKLB, 4 PLTRx (all Token-2022), 5 SHARP (Token
program, 6 decimals). The mints are read from the config account, never hard coded.

## Card account (217 bytes)

One read of this account gives everything the page and the Worker show.

| Offset | Size | Field | Meaning |
|---|---|---|---|
| 0 | 8 | discriminator | |
| 8 | 8 | `number` u64 | card number, from 1. Show as "No. 0001" (pad to four digits, longer numbers in full) |
| 16 | 32 | `nft_mint` | |
| 48 | 1 | `bump` | |
| 49 | 6 x 8 | `amounts` u64 | raw token amount in each leg account, as of the last swap, withdrawal or `sync` |
| 97 | 6 x 8 | `pending` u64 | lamports waiting to be swapped, per leg |
| 145 | 6 x 8 | `spent` u64 | lamports swapped so far, per leg |
| 193 | 8 | `paid_in` u64 | total lamports ever paid in |
| 201 | 8 | `refunded` u64 | total waiting lamports given back by withdrawals |
| 209 | 8 | `created_at` i64 | unix seconds |

`amounts` is a copy. It is right after any swap or withdrawal. A gift to a leg
account, or tokens frozen or taken by an issuer, show only after someone calls `sync`
(anyone may). For exact live figures read the six leg token accounts (amount at byte
64 of each). Raw amounts have 8 decimals for legs 0, 1, 2 and 4, and 6 decimals for
legs 3 and 5.

A closed card's account no longer exists.

## Order account (217 bytes)

| Offset | Size | Field | Meaning |
|---|---|---|---|
| 0 | 8 | discriminator | `86addfb94d561c33` |
| 8 | 32 | `card` | the card's address |
| 40 | 32 | `holder` | the wallet that placed it |
| 72 | 32 | `buyer` | the only wallet that can fill it |
| 104 | 6 x 8 | `lamports` u64 | SOL to swap, per leg. 0 = filled, or nothing was ordered |
| 152 | 6 x 8 | `min_out` u64 | least raw tokens for all of that leg's `lamports` |
| 200 | 8 | `expires_at` i64 | unix seconds. No fill at or after this time |
| 208 | 8 | `fee_per_leg` u64 | lamports the buyer gets per filled leg |
| 216 | 1 | `bump` | |

The account also holds the fees not paid out yet, on top of its rent. A closed order's
account no longer exists. A filled leg shows only as `lamports` 0; `min_out` stays.

## Sell order account (217 bytes)

| Offset | Size | Field | Meaning |
|---|---|---|---|
| 0 | 8 | discriminator | `7d1cdb961940faec` |
| 8 | 32 | `card` | the card's address |
| 40 | 32 | `holder` | the wallet that placed it and gets the SOL |
| 72 | 32 | `buyer` | the only wallet that can carry it out |
| 104 | 6 x 8 | `tokens` u64 | raw tokens to sell, per leg. 0 = sold, or nothing was ordered |
| 152 | 6 x 8 | `min_sol` u64 | least lamports for all of that leg's `tokens` |
| 200 | 8 | `expires_at` i64 | unix seconds. No sale at or after this time |
| 208 | 8 | `fee_per_leg` u64 | lamports the buyer gets per sold leg |
| 216 | 1 | `bump` | |

It holds its rent and the fees not paid out yet. It never holds tokens or the SOL of a sale.
A sold leg shows only as `tokens` 0; `min_sol` stays. How many tokens were really sold is in
the `LegSold` event.

## Config account

| Offset | Size | Field |
|---|---|---|
| 0 | 8 | discriminator |
| 8 | 1 | `bump` |
| 9 | 6 x 32 | `mints` |
| 201 | 6 x 32 | `token_programs` |
| 393 | 32 | `collection_mint` |
| 425 | 8 | `next_number` u64 (the number the next card will get) |
| 433 | 8 | `open_cards` u64 |
| 441 | 4 + n | `base_uri` (u32 length, then bytes; at most 128) |

Only `next_number` and `open_cards` ever change.

## NFT

Classic Metaplex Token Metadata NFT: supply 1, 0 decimals, master edition with max
supply 0, in the verified collection `collection_mint`, zero royalties, immutable
metadata, update authority = the config address.

- name: `SHARP Vault Card No. 0001` (collection: `SHARP Vault Cards`), symbol
  `SHARPCARD`. From card 100,000,000,000 on the name is `SHARP Card <number>`, to
  stay inside Metaplex's 32 bytes.
- uri: `base_uri` followed by the card number in plain decimal, for example
  `https://example/c/` + `17`. The collection's uri is `base_uri` + `collection`.
  Fixed at `initialize`; there is no way to change it later. The Worker answers that address with the metadata
  JSON and draws the image from the card account.

To show that a wallet holds a card: the wallet owns a token account with amount 1 of
`nft_mint(number)`. The mint address is derived from the number, so it cannot be
faked, and the collection is verified by the config address.

### The lock

From `create_card` on, the holder's NFT token account is in this state, and every
holder instruction fails with `NftNotLocked` unless it is:

| Token account field | Offset | Value |
|---|---|---|
| amount | 64 | 1 |
| delegate | 72 (4 byte tag, then 32) | the config address |
| state | 108 | 2 (frozen) |
| delegated amount | 121 | 1 |

The freeze is Metaplex `FreezeDelegatedAccount`, signed by the config address as
the delegate. A frozen token account cannot be transferred from, burned from,
approved, revoked or closed by its owner, and only the delegate can ask Metaplex to
thaw it. The config address signs only inside this program, and the program thaws
only in `transfer_card` (which locks again in the same instruction) and in
`close_card(true)` (which burns in the same instruction). There is no key that can
unlock a card.

A wallet shows the NFT as usual. A marketplace cannot list it, because a listing
needs a delegate or an escrow transfer and both fail on a frozen account.

## Instructions

Anchor instructions (8 byte discriminator, then borsh arguments). The client crate
builds all of them; the lists below give the fixed accounts in order, then the
remaining accounts.

### initialize(base_uri: string)
Once. Signer must be the program's upgrade authority.
`authority (signer, writable), config, collection_mint, collection_token,
collection_metadata, collection_edition, program, program_data, token_program,
associated_token_program, metadata_program, system_program`, then the six mints in leg
order. Leg 5 must be a Token program mint with 6 decimals and no mint or freeze
authority.

### create_card(lamports: u64)
At least 10,000,000 lamports. Mints the NFT for card `config.next_number` to the
signer and records the pay-in.
`holder (signer, writable), config, card, nft_mint, nft_token, metadata, edition,
collection_mint, collection_metadata, collection_edition, token_program,
associated_token_program, metadata_program, system_program`.
If another card is created first the transaction fails and moves nothing; read the
config again and rebuild.

### top_up(lamports: u64)
`holder (signer, writable), card, nft_token, config, system_program`. Same split and
minimum.

### deposit_sharp(amount: u64)
`holder (signer), card, nft_token, config, sharp_mint, holder_sharp, card_sharp,
token_program`. Moves `amount` of the holder's own SHARP into the card's SHARP leg
account and sets `amounts[5]` to that account's balance. `amount` over zero;
`sharp_mint` is `config.mints[5]`; `holder_sharp` is a SHARP account the signer
owns; `card_sharp` is the card's SHARP leg account and must exist. No SOL moves.

### swap_leg(leg: u8, amount_in: u64, min_out: u64, swap_data: bytes)
`holder (signer, writable), card, nft_token, config, wsol_mint, card_wsol,
leg_account, token_program, associated_token_program, system_program, swap_program`,
then the accounts of the Jupiter swap instruction exactly as Jupiter gives them, with
every signer flag cleared. `swap_data` is that instruction's data.
The leg account must exist first (anyone can create it; the client adds the
instruction). If the route names the address of another of the card's leg accounts,
that account must exist first as well (`BadAccounts`), and the swap must leave it
exactly as it was (`CardTampered`). `amount_in` may be less than the leg's waiting SOL. SOL the route does
not use stays waiting.

### place_order(buyer: pubkey, lamports: [u64; 6], min_out: [u64; 6], expires_at: i64, fee_per_leg: u64)
`holder (signer, writable), card, nft_token, config, order (writable), system_program`.
152 bytes of data with the discriminator. No token moves.
Goes behind `create_card` or `top_up` in the same transaction, or alone on a card with
waiting SOL.
- `lamports` must equal the card's `pending`, leg by leg (`OrderChanged`). At least one leg
  must be over zero (`NotOwed`).
- `min_out` must be over zero for every leg that has lamports (`ZeroAmount`).
- `expires_at` must be in the future and at most 86,400 seconds away by the chain's clock
  (`BadExpiry`). Leave a margin; the chain's clock can lag.
- The holder pays the order's rent and `fee_per_leg` for each leg that has lamports.
- One order per card and wallet. If one is open the instruction fails (the account already
  exists). To replace it put `close_order` in front, in the same transaction.

### fill_leg(leg: u8, min_fee: u64, swap_data: bytes)
`buyer (signer, writable), order (writable), card (writable), nft_token, config, wsol_mint,
card_wsol (writable), leg_account (writable), token_program, associated_token_program,
system_program, swap_program`, then the route's accounts as in `swap_leg`.
Data: discriminator, `leg` (byte 8), `min_fee` (8 bytes), `swap_data` (u32 length, then
bytes). `nft_token` is the placer's token account for the card's NFT; the placer does not
sign.
Swaps all of the leg's SOL in the order in one go, with the same checks as `swap_leg`. The
amount is the smaller of the order's `lamports` and the card's `pending` for that leg; if
it is the card's, the minimum shrinks in proportion, rounded up. Build the route for that
exact amount. The leg is then marked filled and `fee_per_leg` goes to the buyer.
`min_fee` protects the buyer: the holder can replace the order with one that pays less
while a fill is on its way. It fails with `FeeTooLow` if the order's fee is under `min_fee`.
Fails with `NotBuyer`, `NotHolder` (the placer does not hold the card), `NftNotLocked`,
`OrderExpired`, `NotOwed` (filled already, or nothing waiting), `MinOut`, and the other
codes of `swap_leg`.

### tidy()
`buyer (signer, writable), order, card, nft_token, config, stray (writable), stray_program`.
Closes an empty token account of the card that a route made for an in-between token. Its
rent goes to the buyer, whoever paid it. It is refused for a leg account and for wrapped
SOL (`BadAccounts`), and it needs the same buyer, holder, lock and end time as `fill_leg`.
It works straight after the last fill, in the same transaction, and must come before
`close_order`.
If the account has tokens in it, or more SOL than its rent, the instruction succeeds and
touches nothing. The account then stays the card's until the holder calls `sweep`.

### close_order()
`signer (signer), order (writable), holder (writable)`. `holder` is the wallet in the order.
The placer can call it at any time. Anyone can once every leg is filled or the order has
expired; before that it fails with `OrderStillOpen`. Rent and unused fees go to `holder`.
The card does not have to exist any more.

### place_sell_order(buyer: pubkey, tokens: [u64; 6], min_sol: [u64; 6], held: [u64; 6], expires_at: i64, fee_per_leg: u64)
`holder (signer, writable), card, nft_token, config, sell_order (writable), system_program`,
then the card's six leg accounts in leg order (read only).
200 bytes of data with the discriminator. No token moves.
- `tokens` is the raw amount to sell per leg, 0 to leave a leg alone. At least one leg must
  be over zero, and every leg for sale needs a `min_sol` over zero (`ZeroAmount`).
- `held` is the balance of each leg account as the page read it when it worked out `tokens`.
  For a leg that is for sale, `tokens` can be at most `held`, and the card must hold at
  least `held` at that moment (`NotHeld`). This stops an order that is signed twice, "sell
  half" for example, from selling a second half after the first was carried out. More than
  `held` is fine, since anyone can send a card tokens. `held` is not looked at for a leg
  that is not for sale.
- `expires_at` must be in the future and at most 86,400 seconds away by the chain's clock
  (`BadExpiry`). Leave a margin.
- The NFT must be in the signer's wallet and locked (`NotHolder`, `NftNotLocked`).
- The holder pays the order's rent and `fee_per_leg` for each leg that is for sale.
- One sell order per card and wallet. If one is open the instruction fails (the account
  already exists). To replace it put `close_sell_order` in front, in the same transaction.

### sell_leg(leg: u8, min_fee: u64, swap_data: bytes)
`buyer (signer, writable), sell_order (writable), holder (writable), card (writable),
nft_token, config, wsol_mint, card_wsol (writable), leg_account (writable), token_program,
associated_token_program, system_program, swap_program`, then the route's accounts as in
`swap_leg`. The route goes from the leg's token to wrapped SOL and pays into the card's
wrapped SOL account. `holder` is the wallet in the order; it does not sign.
Data: as in `fill_leg`.
Sells all of the leg's tokens in the order in one go. The amount is the smaller of the
order's `tokens` and what the leg account really holds. Build the route for that exact
amount.
- **The minimum.** If the card holds fewer tokens than ordered, `min_sol` shrinks in
  proportion, rounded up. That is the only thing that lowers it. A route that takes only
  part of the amount must still bring all of it (`MinOut`).
- The route must take at least 1 raw token and at most the amount (`WrongSale`). Tokens it
  leaves stay in the card.
- **Where the SOL goes.** Exactly what the sale brought goes to the holder's wallet inside
  the instruction, never to the buyer and never into the card's `pending`. SOL somebody sent
  to the wrapped SOL account earlier is not counted as part of the sale; it stays with the
  card.
- The buyer pays the rent of the wrapped SOL account and gets it back in the same
  instruction. The leg is then marked sold and `fee_per_leg` goes to the buyer.
- `min_fee` as in `fill_leg` (`FeeTooLow`).
- The checks on the card's other accounts are the same as in `swap_leg`.
Fails with `NotHeld` when the leg is sold already, was not ordered, or is empty. Also
`BadLeg`, `NotBuyer`, `NotHolder` (the placer does not hold the card), `NftNotLocked`,
`WrongCard`, `OrderExpired`, and the swap codes `RouteNamesSigner`, `BadAccounts`,
`BadSwapProgram`, `CardTampered`, `Insolvent`.

### tidy_sell()
`buyer (signer, writable), sell_order, card, nft_token, config, stray (writable),
stray_program`. The same as `tidy`, for the buyer of a sell order. It must come before
`close_sell_order`.

### close_sell_order()
`signer (signer), sell_order (writable), holder (writable)`. `holder` is the wallet in the
order. The wallet that placed it can call it at any time, which cancels the order. Anyone
can once every leg is sold or the order has expired; before that it fails with
`OrderStillOpen`. The buyer has no right of its own to cancel. Rent and unused fees go to
`holder`, whoever signs. The card does not have to exist any more.

### withdraw(bps: u16, skip_mask: u8)
`holder (signer, writable), card, nft_token, config, token_program`, then for each leg
in order `mint, card's leg account, holder's token account`, then the Token-2022
program, then any transfer hook accounts.
Every account after the Token-2022 program is passed to every Token-2022 transfer
with its writable flag and never as a signer. A hook's accounts go in this order:
the extra accounts its list names, the hook program, the hook's list account
(`"extra-account-metas"`, mint, under the hook program). `hook_metas` in the client
works them out.
`bps` is 1 to 10,000. Bit i of `skip_mask` leaves leg i's tokens in the card. The
holder's token accounts must exist for every leg that pays out.

### close_card(burn_nft: bool)
`holder (signer, writable), card, nft_token, config, nft_mint, metadata, edition,
collection_metadata, token_program, metadata_program`, then the card's six leg
accounts in order, the card's wrapped SOL account, the Token-2022 program.
Fails while any leg account holds tokens. Put `withdraw(10000, 0)` in front of it in
the same transaction; the client always does.

`burn_nft = true` is the normal form: the NFT is unlocked and burned through
Metaplex, and the rent of its token account, metadata and edition comes back.
`burn_nft = false` makes no call to Metaplex. The card account and its token
accounts are closed and paid out the same way. The NFT stays in the wallet, frozen
for good, with no card behind it, and the rent of its accounts stays there. Use it
only if the `true` form fails because Metaplex changed. The account list is the same
for both; with `false` the Metaplex accounts are not looked at.

### sweep()
`holder (signer, writable), card, nft_token, config, mint, stray, holder_token,
token_program`, then the Token-2022 program and any hook accounts.
Closes a card-owned token account that is not a leg account. `holder_token` is only
read when the stray account is not empty.

### sync() and check_card(nft_mint: pubkey, min_tokens: [u64; 6], min_pending: u64)
`card, config`, then the six leg accounts. No signer. `sync` writes `amounts`.
`check_card` changes nothing. It fails with `WrongCard` if the card is not the card
of `nft_mint`, with `BelowCheck` if a leg account holds less than its minimum or
the waiting SOL in all is less than `min_pending`, and with `LegFrozen` if a leg
account that holds tokens is frozen. Balances are read from the token accounts, not
from the copy in the card account.

### transfer_card(min_tokens: [u64; 6], min_pending: u64)
`holder (signer, writable), recipient (signer, writable), card, nft_token (writable),
config, nft_mint, recipient_token (writable), edition, token_program,
associated_token_program, system_program, metadata_program, instructions`, then the
six leg accounts in order. 19 accounts, 64 bytes of data. `instructions` is the
instructions sysvar `Sysvar1nstructions1111111111111111111111111`.

It must be the last instruction of the transaction, and it must be an instruction of
the transaction itself, not a call made by another program. Anything else fails with
`NotLastInstruction`. Compute budget instructions and the payment go in front.

`recipient_token` must be the recipient's associated token account for the NFT
mint. It is made here if it does not exist; the recipient pays its rent (2,039,280
lamports). If it exists it must be empty, not frozen, with no delegate and no close
authority.

In order: the NFT is unlocked, moved, the old token account is closed (its rent goes
to the old holder), the NFT is locked in the recipient's account, and last the
contents are checked the way `check_card` checks them. If the check fails the whole
transaction fails and nothing has moved.

Fails with `BadRecipient` if the recipient is the holder or the recipient's account
is not as described, `NftNotLocked`, `NotHolder`, `BelowCheck`, `LegFrozen`,
`NotLastInstruction`.
Payment is not part of the program. See the next section.

## Receiving a card safely

For whoever builds the page a card is handed over on. The program promises one
thing: when `transfer_card` succeeds, the card held at least the stated minimums at
that moment, in real balances, and no leg account with tokens in it was frozen.
Everything else is the recipient's client's job.

1. **The minimums are the recipient's.** Read the card account and the six leg
   token accounts yourself (amount at byte 64) and set `min_tokens` and
   `min_pending` to what the recipient has agreed to receive. Never take them from
   the holder or from a transaction the holder built. Zeros accept an empty card.
   `amounts` in the card account is a copy and can be stale; use the token accounts.
2. **Read the six mints.** The program can see a frozen token account. It cannot
   see a paused mint, because the pause is stored in the mint account, which the
   instruction does not receive. For each Token-2022 leg read the mint account and
   look at its extensions (they start at byte 166; each is a 2 byte type, a 2 byte
   length, then the value):
   - type 26, pausable: 32 bytes authority, then 1 byte `paused`. If it is 1 the
     tokens of that leg cannot be moved by anyone until the issuer lifts it.
   - type 14, transfer hook: 32 bytes authority, then the 32 byte hook program id.
     If it is not all zeros, every withdrawal of that leg runs that program, which
     can refuse.
   `mint_facts` in the client reads both. `card_tx transfer` refuses when a leg with
   a minimum above zero is paused.
3. **One transaction, both sign.** Payment and `transfer_card` go in the same
   transaction: compute budget instructions first, then the recipient's payment to
   the holder, and `transfer_card` last. If the contents check fails the payment is
   undone with it. The recipient is the fee payer. `card_tx transfer --pay` builds
   exactly this.
4. **Nothing runs after the handover; check what runs before it.** The program
   refuses `transfer_card` unless it is the last instruction of the transaction and
   is called directly (`NotLastInstruction`), so nothing can act on the card with
   the recipient's signature after the recipient becomes the holder. The program
   does not look at the instructions in front. The recipient's signature covers
   those too, so a transaction with any instruction other than the compute budget,
   the one payment and `transfer_card` must not be signed.
5. **What no check can cover.** The issuers of the stock tokens can freeze, pause or
   take tokens at any time after the transfer. The value of the contents is not
   checked by anything here.

A recipient must sign the transaction itself. An address owned by another program
signs only through that program, and `transfer_card` refuses to be called by another
program, so such an address (a multisig vault, a program that would hold cards for
others) cannot receive a card.


## Events

`CardCreated {number, holder, lamports}`, `ToppedUp {number, lamports}`,
`SharpDeposited {number, amount, held}`,
`LegSwapped {number, leg, lamports, tokens}`,
`Withdrawn {number, bps, tokens[6], lamports}`, `CardClosed {number, lamports}`,
`CardTransferred {number, from, to}`,
`OrderPlaced {number, buyer, lamports[6], min_out[6], expires_at}`. A fill emits `LegSwapped`,
the same as a swap by the holder.
`SellOrderPlaced {number, buyer, tokens[6], min_sol[6], expires_at}` (`66812c9eebdbd880`),
`LegSold {number, leg, tokens, lamports}` (`4319eb8139923c86`). `tokens` and `lamports` in
`LegSold` are what was really sold and what the holder got for it.

## Discriminators

First 8 bytes of the instruction data (sha256 of `global:` + name).

| Instruction | Hex |
|---|---|
| initialize | `afaf6d1f0d989bed` |
| create_card | `1df27f08f16ddb64` |
| top_up | `ece160093c6a4dd0` |
| deposit_sharp | `09fa29737b510c4b` |
| swap_leg | `a1b376996986e343` |
| withdraw | `b712469c946da122` |
| close_card | `8eceaab6e3ccb973` |
| sweep | `2817eaaf0e3d9ab1` |
| sync | `04db28a4159dbd58` |
| check_card | `935bc7abb1fee0a2` |
| transfer_card | `3a484fee68ee40e0` |
| place_order | `33c29baf6d82606a` |
| fill_leg | `4c8abdd4a12e31cf` |
| tidy | `325b7ab4ccc0a90d` |
| close_order | `5a67d11c073fa804` |
| place_sell_order | `feb1b468abc24f56` |
| sell_leg | `bfff1401f96ed0f1` |
| tidy_sell | `bee4457e32e79814` |
| close_sell_order | `b9dbe2af62701bda` |

## Errors (custom code = 6000 + n)

0 BadAccounts, 1 BadMint, 2 SharpNotFinal, 3 BadUri, 4 NotUpgradeAuthority,
5 NotHolder, 6 NftNotLocked (the NFT's token account is not in the locked state),
7 BadLeg, 8 ZeroAmount, 9 TooSmall, 10 NotOwed (more than the leg's waiting SOL),
11 BadSwapProgram, 12 RouteNamesSigner, 13 WrongSpend, 14 CardTampered, 15 MinOut,
16 BadBps, 17 CardNotEmpty, 18 BelowCheck, 19 Insolvent, 20 Overflow,
21 LegFrozen (a leg account that holds tokens is frozen), 22 BadRecipient,
23 WrongCard, 24 NotLastInstruction (`transfer_card` was not the last instruction of
the transaction, or was called by another program), 25 NotYourTokens (the SHARP
account named in `deposit_sharp` is not owned by the signer), 26 BadExpiry (an order's end
time is not within the next day), 27 OrderExpired, 28 NotBuyer (the signer is not the
order's buyer), 29 OrderStillOpen (only its placer can close it now), 30 OrderChanged (the
card's waiting SOL is not what the order was signed for), 31 FeeTooLow (the order pays the
buyer less than `min_fee`), 32 NotHeld (6032: the card holds fewer of a token than the sell
order says, or there is nothing left to sell on that leg), 33 WrongSale (6033: the sale took
no tokens, or more than the order allows).

Token-2022 errors the page will meet: 17 account frozen, 67 mint paused. Offer the
holder a withdrawal that skips that leg.

## Building transactions

`tools/card_client` (Rust) builds version 0 transactions with empty signature
slots. `card_tx` prints them as JSON `{transaction, bytes, accounts, signers}` with
the transaction in base64, the number of accounts it names, and the signers in
signature order (one, the holder, except for `transfer`: recipient then holder, and for
`fill`, `tidy`, `sell` and `tidy-sell`: the buyer).
Neither touches the network: the page reads the config account, the mint accounts,
a recent blockhash and any lookup tables itself and passes them in.

```
card_tx addresses NUMBER [HOLDER]
card_tx read-config CONFIG_BASE64
card_tx read-card CARD_BASE64
card_tx create HOLDER CONFIG LAMPORTS BLOCKHASH
card_tx top-up HOLDER NUMBER LAMPORTS BLOCKHASH
card_tx deposit-sharp HOLDER CONFIG NUMBER AMOUNT BLOCKHASH [--from TOKEN_ACCOUNT]
card_tx ask CONFIG NUMBER LEG
card_tx swap HOLDER CONFIG NUMBER LEG AMOUNT_IN MIN_OUT JUPITER_JSON BLOCKHASH --table ADDRESS=BASE64 ...
card_tx read-order ORDER_BASE64
card_tx place-order HOLDER CONFIG NUMBER BUYER WAIT0 .. WAIT5 MIN0 .. MIN5 EXPIRES_AT FEE_PER_LEG BLOCKHASH [--create LAMPORTS | --top-up LAMPORTS]
card_tx fill BUYER CONFIG CARD_BASE64 ORDER_BASE64 LEG MIN_FEE JUPITER_JSON BLOCKHASH --table ADDRESS=BASE64 ...
card_tx tidy BUYER HOLDER NUMBER MINT TOKEN_PROGRAM BLOCKHASH
card_tx close-order SIGNER HOLDER NUMBER BLOCKHASH
card_tx ask-sell CONFIG NUMBER LEG
card_tx read-sell-order SELL_ORDER_BASE64
card_tx place-sell-order HOLDER CONFIG NUMBER BUYER TOKENS0 .. TOKENS5 MIN_SOL0 .. MIN_SOL5 HELD0 .. HELD5 EXPIRES_AT FEE_PER_LEG BLOCKHASH [--replace]
card_tx sell BUYER CONFIG CARD_BASE64 SELL_ORDER_BASE64 LEG MIN_FEE JUPITER_JSON BLOCKHASH [--held N] --table ADDRESS=BASE64 ...
card_tx tidy-sell BUYER HOLDER NUMBER MINT TOKEN_PROGRAM BLOCKHASH
card_tx close-sell-order SIGNER HOLDER NUMBER BLOCKHASH
card_tx withdraw HOLDER CONFIG NUMBER BPS SKIP_MASK BLOCKHASH [--make-accounts]
card_tx close HOLDER CONFIG NUMBER BLOCKHASH [--make-accounts] [--no-burn]
card_tx transfer HOLDER RECIPIENT CONFIG NUMBER MIN0 MIN1 MIN2 MIN3 MIN4 MIN5 MIN_PENDING BLOCKHASH [--pay LAMPORTS]
```

Options: `--table ADDRESS=BASE64`, `--units N`, `--price N`, `--mint ADDRESS=BASE64`,
`--hook-list MINT=BASE64`, `--no-mint-check`, `--from ADDRESS`, `--second-quote FILE`,
`--tolerance-bps N` (default 100), `--max-slippage-bps N` (default 300). An option
it does not know stops it.

`WAIT0` to `WAIT5` are the lamports waiting per leg once the pay-in in front is in. `fill`
takes the amount and the minimum from the card and the order, and makes the same route and
quote checks as `swap`. The minimum it checks the route against is the higher of the
order's and the route's own.

`place-sell-order` stops if nothing is for sale, a leg for sale has no minimum, or more is
for sale than is held. `--replace` closes the holder's open sell order in front, in the same
transaction. `sell` works like `fill`. It reads the leg's balance from the card account's
copy, which can be out of date; `--held N` gives the leg account's real balance instead. The
swap data must sell exactly what the program will, so use `--held` whenever a token account
was read. It stops if the route quotes less than the order's minimum.

A transaction that names more than 64 accounts (the network's limit), counting each
address once, is refused.

### Everything out

`card_tx withdraw` with BPS 10000 and SKIP_MASK 0, and `card_tx close`, both build
`withdraw(10000, 0)` followed by `close_card` in one transaction. There is no way to
get one without the other from the command line, so tokens sent to a leg account in
between cannot leave a card emptied but open. In the library use
`withdraw_all_and_close_ixs`.

### Mint data and transfer hooks

`withdraw`, `close` and `transfer` need `--mint ADDRESS=BASE64` (the mint account's
data) for every Token-2022 leg that is not skipped. From it the client reads the
pause flag and the hook program. `--no-mint-check` builds without, and then nothing
is known about hooks or pauses.

If a mint has a hook program, pass `--hook-list MINT=BASE64` with the data of the
account at seeds `"extra-account-metas"`, mint, under the hook program. The client
works out the extra accounts and adds them, then the hook program, then the list
account. It handles entries that are a fixed address, and entries that are a
derived address whose seeds are fixed bytes or the address of another account of
the transfer. An entry whose seeds come from the instruction data or from another
account's data is refused, not guessed.

Checked against the real Token-2022 program in the program tests: fixed address
entries, including a hook that lists the Token program, Token-2022 or the card
itself. The derived address forms are written from the published layout and are
not checked against a real hook.

### One leg's swap

1. `card_tx ask` gives what to ask Jupiter: input mint (wrapped SOL), output mint,
   `userPublicKey` = the card address, `destinationTokenAccount` = the card's leg
   account, `wrapAndUnwrapSol` = false.
2. Ask Jupiter `/quote` with `maxAccounts`, then `/swap-instructions` with those
   values and `useSharedAccounts` = false, then `/quote` once more on its own.
   `scripts/jupiter_route.py` does this, always sends `maxAccounts` (default 40) and
   writes the second quote into the answer file as `second_quote`.
3. `card_tx swap` (or `route_from_jupiter`, `check_quotes` and `swap_leg_ixs`)
   checks the answer and builds the transaction. It refuses unless all of this
   holds:
   - the swap instruction is for Jupiter v6 and its data starts with the `route`
     discriminator `e517cb977ae3ad2a`. The other known forms (`route_with_token_ledger`,
     `shared_accounts_route`, `shared_accounts_route_with_token_ledger`,
     `exact_out_route`, `shared_accounts_exact_out_route`) are each refused by
     name, and anything else is refused as unknown;
   - its first nine accounts are, in order: the leg's token program, the card (the
     only signer), the card's wrapped SOL account, the card's leg account, the
     card's leg account again, the leg's mint, the Jupiter program id (which means
     "no fee account"), Jupiter's event authority
     `D8cy77BBepLMngZx6ZukaTff5hCt1HrWyKk3Hnd9oitf`, the Jupiter program;
   - the data ends exactly where Jupiter stops reading it. Jupiter reads the route
     plan, then 19 bytes (amount in, quoted amount out, slippage, fee), and ignores
     anything after. The client reads the route plan from the front and refuses
     any byte after the fee byte. It can do that only for pool types whose step
     layout it knows, taken from the saved live answers: Raydium CLMM, Whirlpool,
     Meteora DAMM v2 (the SHARP pool), Meteora DLMM, Manifest, BisonFi, Meteora DLMM
     Pro, ZeroFi
     (`JUPITER_STEPS` in the client).
     A route through any other pool type is refused. `--allow-unknown-pools`
     (`route_from_jupiter_with(.., true)`) passes such a route on; for it the end
     of the data is not checked and the 19 bytes are read from the end on trust.
     The card program's own `amount_in` and `min_out` hold either way;
   - the last byte of the data, the platform fee, is 0;
   - no other account is a signer, the route does not pass through another leg's
     token, and there is no token ledger instruction, cleanup instruction or other
     instruction.
4. `MIN_OUT` cannot rest on the answer alone. The swap data holds the amount in,
   the quoted amount out and the slippage (the 19 bytes at the end: u64, u64, u16,
   u8). `check_quotes` refuses unless: the amount in equals `AMOUNT_IN`; the second
   quote is for the same mints and amount; the two quoted amounts are within
   `--tolerance-bps` of each other; and `MIN_OUT` is no lower than the lower quote
   less `--max-slippage-bps`. By default both quotes come from Jupiter, which
   catches an answer that is stale or altered, not a price that is wrong on Jupiter
   itself. `--second-quote FILE` takes a quote from any other source (fields
   `inputMint`, `outputMint`, `inAmount`, `outAmount`).
5. Jupiter's setup instructions are not used as sent, because they have the card pay.
   Each must be a plain "make the card's token account for this mint" and is rebuilt
   with the holder paying. The transaction is: make the leg account if missing, make
   an account for each in-between token, `swap_leg`, `sweep` each in-between account.
6. Pass every lookup table the answer lists with `--table`. Without them only
   a route through one pool fits.

Measured from six saved live Jupiter answers (0.16 SOL per leg, 2026-12-29, kept in
`tools/card_client/tests/fixtures`): 24 to 57 route accounts, 25 to 46 different
accounts in the transaction, 577 to 733 bytes with the answer's own lookup tables.
The SHARP leg, from the saved live answer for the real SHARP mint (0.2 SOL, one
Meteora DAMM v2 pool): 24 route accounts, 21 different accounts in the transaction,
570 bytes with the answer's lookup table and 908 without.
The swap default compute limit is 1,000,000 units. Twelve swaps executed on copied
mainnet accounts used 154,824 to 517,295 units, 775 to 1,161 bytes and 21 to 46
accounts.

### A sale with one signature

1. The page reads the six leg token accounts (not the copy in the card) and works out
   `tokens`: for half of a leg, half of its balance, rounded down. The balances it read are
   `held`.
2. It gets a fresh quote per leg, token to wrapped SOL, and sets `min_sol` to the quote less
   the slippage the holder accepts. This number is the holder's only protection.
3. The holder signs `place_sell_order`, once.
4. For each leg the buyer reads the leg account again, asks Jupiter for that exact amount
   (`card_tx ask-sell` gives the accounts: input the leg's mint, output wrapped SOL,
   `userPublicKey` the card, `destinationTokenAccount` the card's wrapped SOL account,
   `wrapAndUnwrapSol` false) and signs the sale. The transaction is: make an account for
   each in-between token, `sell_leg`, `tidy_sell` for each of them. The rules for the answer
   are those of "One leg's swap", with the two directions swapped: of the first nine
   accounts the first is the Token program, the third the card's leg account, the fourth and
   fifth the card's wrapped SOL account, the sixth the wrapped SOL mint.
5. After each sale the SOL is in the holder's wallet. When every leg is sold, or the order
   has expired, anyone can call `close_sell_order`, and the rent and unused fees go to the
   holder.

If the buyer does nothing, nothing is sold, and the tokens stay in the card. An open sell
order blocks nothing: the holder can withdraw, hand over or close the card meanwhile. If the
card is handed over the order stops working; it works again if the card comes back to that
wallet before it expires. A card that was emptied leaves nothing to sell (`NotHeld`).

`scripts/jupiter_route.py` asks for purchases only, so the answer for a sale, with its
`second_quote`, has to come from somewhere else for now.

Measured from six saved live Jupiter answers for card 1 (2026-12-30, kept in
`tools/card_client/tests/fixtures/sell*.json`): 24 to 65 route accounts, 23 to 46 different
accounts in the transaction, 618 to 689 bytes with the answer's own lookup tables. These
answers were read and checked, not executed. No sale through the real Jupiter program has
been run yet; the program tests use the test swap program.

### Sizes of the other transactions (bytes, limit 1,232)

| Transaction | Plain | With a table of the common addresses | Accounts |
|---|---|---|---|
| create_card | 669 | 455 | 16 |
| top_up | 372 | 344 | 7 |
| deposit_sharp | 471 | 412 | 10 |
| card's SHARP account + deposit_sharp | 545 | 455 | 12 |
| place_order | 530 | | 8 |
| create_card + place_order | 851 | | 17 |
| top_up + place_order | 554 | | 8 |
| fill_leg, SHARP leg (saved live answer) | 921 | | 22 |
| place_sell_order | 788 | 760 | 14 |
| close_sell_order + place_sell_order | 802 | 774 | 14 |
| sell_leg, SHARP leg (saved live answer) | 944 | | 23 |
| close_sell_order | 266 | 266 | 4 |
| payment + transfer_card (two signatures) | 963 | 873 | 21 |
| withdraw | 994 | 749 | 26 |
| six wallet accounts + withdraw | 1,118 | 842 | 28 |
| withdraw 100% + close | 1,216 | 909 | 32 |
| six wallet accounts + withdraw 100% + close | 1,340 | 1,002 | 34 |

Hook accounts add 33 bytes each without a table. `common_addresses` in the client
lists what such a table should hold. Nobody has made that table; it would be made
once after deploy.

Compute units measured in the local tests: create_card 233,694; payment +
transfer_card 125,244; deposit_sharp about 26,000 (41,000 with the account
creation in front); withdraw 100% + close 265,106; the same with
`burn_nft = false` 140,377. `swap_leg` with the test route 145,710 (124,593 before
the check of the other leg addresses). The figures move by a few thousand from run
to run with the addresses involved. `card_tx` asks for 400,000 by default,
800,000 for `withdraw` and `close`, 1,000,000 for `swap`, `fill` and `sell`.
