//! Builds unsigned card transactions for a holder's wallet to sign.
//!
//! Nothing in this crate signs or sends anything, and nothing in it talks to the
//! network. A page (or the `card_tx` command) gives it addresses, a recent blockhash
//! and, for a swap, the JSON that Jupiter's `swap-instructions` endpoint returned, and
//! gets back instructions or a base64 transaction with empty signature slots.
//!
//! What it refuses to build is as much a part of it as what it builds: see
//! [`route_from_jupiter`], [`sell_route_from_jupiter`], [`check_quotes`], [`unsigned_tx_for`] and [`hook_metas`].

use {
    anchor_lang::{
        solana_program::{
            instruction::{AccountMeta, Instruction},
            pubkey::Pubkey,
        },
        prelude::pubkey,
        InstructionData, ToAccountMetas,
    },
    base64::Engine,
    sharp_card::{LEGS, METAPLEX_ID, SHARP_LEG, WSOL_MINT},
    solana_message::{v0, AddressLookupTableAccount, VersionedMessage},
};

pub const PROGRAM_ID: Pubkey = sharp_card::ID;
/// Jupiter v6. Kept here on purpose and not read from the program crate, whose
/// constant changes under the test feature.
pub const JUPITER: Pubkey = pubkey!("JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4");
pub const TOKEN: Pubkey = pubkey!("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
pub const TOKEN_2022: Pubkey = pubkey!("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");
pub const ATA_PROGRAM: Pubkey = pubkey!("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
pub const SYSTEM: Pubkey = pubkey!("11111111111111111111111111111111");
pub const INSTRUCTIONS_SYSVAR: Pubkey = pubkey!("Sysvar1nstructions1111111111111111111111111");
pub const COMPUTE_BUDGET: Pubkey = pubkey!("ComputeBudget111111111111111111111111111111");
/// The largest serialized transaction the network takes.
pub const MAX_TX_BYTES: usize = 1232;
/// The most accounts one transaction may name (the network's account lock limit),
/// counting each address once, lookup table entries included.
pub const MAX_TX_ACCOUNTS: usize = 64;
/// The first eight bytes of Jupiter v6's `route` instruction, the only one this crate
/// passes on.
pub const JUPITER_ROUTE: [u8; 8] = [0xe5, 0x17, 0xcb, 0x97, 0x7a, 0xe3, 0xad, 0x2a];
/// Jupiter v6's event authority, the eighth account of every `route` instruction.
pub const JUPITER_EVENT_AUTHORITY: Pubkey = pubkey!("D8cy77BBepLMngZx6ZukaTff5hCt1HrWyKk3Hnd9oitf");
/// Other Jupiter v6 swap instructions, by their first eight bytes. Each is refused by
/// name: none of them is what a card swap asks for.
const JUPITER_OTHERS: [([u8; 8], &str, &str); 5] = [
    ([0x96, 0x56, 0x47, 0x74, 0xa7, 0x5d, 0x0e, 0x68], "route_with_token_ledger", "it takes its amount from a ledger account, not from the instruction"),
    ([0xc1, 0x20, 0x9b, 0x33, 0x41, 0xd6, 0x9c, 0x81], "shared_accounts_route", "it moves the tokens through Jupiter's own accounts; ask with useSharedAccounts=false"),
    (
        [0xe6, 0x79, 0x8f, 0x50, 0x77, 0x9f, 0x6a, 0xaa],
        "shared_accounts_route_with_token_ledger",
        "it moves the tokens through Jupiter's own accounts; ask with useSharedAccounts=false",
    ),
    ([0xd0, 0x33, 0xef, 0x97, 0x7b, 0x2b, 0xed, 0x5c], "exact_out_route", "a card swap spends an exact amount in; ask with swapMode=ExactIn"),
    ([0xb0, 0xd1, 0x69, 0xa8, 0x9a, 0x7d, 0x45, 0x3e], "shared_accounts_exact_out_route", "a card swap spends an exact amount in; ask with swapMode=ExactIn"),
];

pub fn config() -> Pubkey {
    Pubkey::find_program_address(&[b"config"], &PROGRAM_ID).0
}
pub fn collection_mint() -> Pubkey {
    Pubkey::find_program_address(&[b"collection"], &PROGRAM_ID).0
}
pub fn card(number: u64) -> Pubkey {
    Pubkey::find_program_address(&[b"card", &number.to_le_bytes()], &PROGRAM_ID).0
}
pub fn nft_mint(number: u64) -> Pubkey {
    Pubkey::find_program_address(&[b"nft", &number.to_le_bytes()], &PROGRAM_ID).0
}
pub fn metadata(mint: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"metadata", METAPLEX_ID.as_ref(), mint.as_ref()], &METAPLEX_ID).0
}
pub fn edition(mint: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"metadata", METAPLEX_ID.as_ref(), mint.as_ref(), b"edition"], &METAPLEX_ID).0
}
pub fn ata(wallet: &Pubkey, mint: &Pubkey, token_program: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[wallet.as_ref(), token_program.as_ref(), mint.as_ref()], &ATA_PROGRAM).0
}
/// The holder's token account for card `number`'s NFT.
pub fn nft_token(holder: &Pubkey, number: u64) -> Pubkey {
    ata(holder, &nft_mint(number), &TOKEN)
}

/// The one order `holder` can have open on card `number`.
pub fn order(number: u64, holder: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"order", card(number).as_ref(), holder.as_ref()], &PROGRAM_ID).0
}

/// The one sell order `holder` can have open on card `number`. An [`order`] can be open
/// beside it.
pub fn sell_order(number: u64, holder: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[sharp_card::SELL_SEED, card(number).as_ref(), holder.as_ref()], &PROGRAM_ID).0
}

/// The six mints and their token programs, as stored in the config account.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Legs {
    pub mints: [Pubkey; LEGS],
    pub programs: [Pubkey; LEGS],
}

/// The config account, decoded.
#[derive(Clone, Debug, PartialEq)]
pub struct ConfigView {
    pub legs: Legs,
    pub collection_mint: Pubkey,
    pub next_number: u64,
    pub open_cards: u64,
    pub base_uri: String,
}

/// A card account, decoded. Amounts are raw token units and lamports.
#[derive(Clone, Debug, PartialEq)]
pub struct CardView {
    pub number: u64,
    pub nft_mint: Pubkey,
    pub amounts: [u64; LEGS],
    pub pending: [u64; LEGS],
    pub spent: [u64; LEGS],
    pub paid_in: u64,
    pub refunded: u64,
    pub created_at: i64,
}

/// An order account, decoded: which buyer may swap each leg's waiting SOL, for at
/// least what, until when.
#[derive(Clone, Debug, PartialEq)]
pub struct OrderView {
    pub card: Pubkey,
    pub holder: Pubkey,
    pub buyer: Pubkey,
    /// Lamports still to swap, per leg. 0 once the leg is filled.
    pub lamports: [u64; LEGS],
    /// The least raw tokens each leg must bring for the lamports it was placed with.
    pub min_out: [u64; LEGS],
    pub expires_at: i64,
    pub fee_per_leg: u64,
}
impl OrderView {
    /// What `fill_leg` will do for leg `leg` of a card with `pending` lamports waiting
    /// on that leg: the lamports it swaps and the least tokens it accepts, worked out
    /// as the program does. `None` if there is nothing left to swap.
    pub fn fill(&self, leg: usize, pending: u64) -> Option<(u64, u64)> {
        let ordered = self.lamports[leg];
        let amount_in = ordered.min(pending);
        if amount_in == 0 {
            return None;
        }
        Some((amount_in, (self.min_out[leg] as u128 * amount_in as u128).div_ceil(ordered as u128) as u64))
    }
}

/// A sell order account, decoded: which buyer may sell how much of each leg, for at
/// least how much SOL, until when.
#[derive(Clone, Debug, PartialEq)]
pub struct SellOrderView {
    pub card: Pubkey,
    pub holder: Pubkey,
    pub buyer: Pubkey,
    /// Raw tokens to sell, per leg. 0 for a leg not ordered and for one already sold.
    pub tokens: [u64; LEGS],
    /// The least lamports each leg must bring for the tokens it was placed with.
    pub min_sol: [u64; LEGS],
    pub expires_at: i64,
    pub fee_per_leg: u64,
}
impl SellOrderView {
    /// What `sell_leg` will do for leg `leg` of a card whose account for that leg holds
    /// `held` raw tokens: the most it hands to the swap and the least lamports it
    /// accepts, worked out as the program does. `None` if there is nothing to sell. The
    /// minimum shrinks only when the card holds less than was ordered; a route that takes
    /// only part of the tokens still has to bring all of it.
    pub fn sale(&self, leg: usize, held: u64) -> Option<(u64, u64)> {
        let ordered = self.tokens[leg];
        let amount = ordered.min(held);
        if amount == 0 {
            return None;
        }
        Some((amount, (self.min_sol[leg] as u128 * amount as u128).div_ceil(ordered as u128) as u64))
    }
}

fn u64_at(d: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(d[o..o + 8].try_into().unwrap())
}
fn key_at(d: &[u8], o: usize) -> Pubkey {
    Pubkey::new_from_array(d[o..o + 32].try_into().unwrap())
}
fn six(d: &[u8], o: usize) -> [u64; LEGS] {
    std::array::from_fn(|i| u64_at(d, o + 8 * i))
}

/// Decodes a card account's data (see INTERFACE.md for the byte layout).
pub fn decode_card(d: &[u8]) -> Result<CardView, String> {
    use anchor_lang::Discriminator;
    if d.len() < 217 || d[..8] != *sharp_card::Card::DISCRIMINATOR {
        return Err("not a card account".into());
    }
    Ok(CardView {
        number: u64_at(d, 8),
        nft_mint: key_at(d, 16),
        amounts: six(d, 49),
        pending: six(d, 97),
        spent: six(d, 145),
        paid_in: u64_at(d, 193),
        refunded: u64_at(d, 201),
        created_at: u64_at(d, 209) as i64,
    })
}

/// Decodes an order account's data. It is as long as a card account; only the first
/// eight bytes tell them apart.
pub fn decode_order(d: &[u8]) -> Result<OrderView, String> {
    use anchor_lang::Discriminator;
    if d.len() != 217 || d[..8] != *sharp_card::Order::DISCRIMINATOR {
        return Err("not an order account".into());
    }
    Ok(OrderView {
        card: key_at(d, 8),
        holder: key_at(d, 40),
        buyer: key_at(d, 72),
        lamports: six(d, 104),
        min_out: six(d, 152),
        expires_at: u64_at(d, 200) as i64,
        fee_per_leg: u64_at(d, 208),
    })
}

/// Decodes a sell order account's data. As long as a card and an order; only the first
/// eight bytes tell the three apart.
pub fn decode_sell_order(d: &[u8]) -> Result<SellOrderView, String> {
    use anchor_lang::Discriminator;
    if d.len() != 217 || d[..8] != *sharp_card::SellOrder::DISCRIMINATOR {
        return Err("not a sell order account".into());
    }
    Ok(SellOrderView {
        card: key_at(d, 8),
        holder: key_at(d, 40),
        buyer: key_at(d, 72),
        tokens: six(d, 104),
        min_sol: six(d, 152),
        expires_at: u64_at(d, 200) as i64,
        fee_per_leg: u64_at(d, 208),
    })
}

/// Decodes the config account's data.
pub fn decode_config(d: &[u8]) -> Result<ConfigView, String> {
    use anchor_lang::Discriminator;
    if d.len() < 445 || d[..8] != *sharp_card::Config::DISCRIMINATOR {
        return Err("not the config account".into());
    }
    let n = u32::from_le_bytes(d[441..445].try_into().unwrap()) as usize;
    if d.len() < 445 + n {
        return Err("config account is cut short".into());
    }
    Ok(ConfigView {
        legs: Legs {
            mints: std::array::from_fn(|i| key_at(d, 9 + 32 * i)),
            programs: std::array::from_fn(|i| key_at(d, 201 + 32 * i)),
        },
        collection_mint: key_at(d, 393),
        next_number: u64_at(d, 425),
        open_cards: u64_at(d, 433),
        base_uri: String::from_utf8(d[445..445 + n].to_vec()).map_err(|_| "bad base uri")?,
    })
}

/// "No. 0001"
pub fn display_number(number: u64) -> String {
    format!("No. {number:04}")
}

/// The NFT's on-chain name and symbol, exactly as `create_card` writes them:
/// ("SHARP Vault Card No. 0001", "SHARPCARD").
pub fn nft_name(number: u64) -> (String, &'static str) {
    (sharp_card::card_name(number), sharp_card::SYMBOL)
}

/// Creates `wallet`'s token account for `mint` if it is not there yet.
pub fn create_ata_ix(payer: &Pubkey, wallet: &Pubkey, mint: &Pubkey, token_program: &Pubkey) -> Instruction {
    Instruction {
        program_id: ATA_PROGRAM,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(ata(wallet, mint, token_program), false),
            AccountMeta::new_readonly(*wallet, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(SYSTEM, false),
            AccountMeta::new_readonly(*token_program, false),
        ],
        data: vec![1],
    }
}

/// The one-time setup, signed by the program's upgrade authority. The six mints (in leg
/// order) and `base_uri` can never be changed afterwards. Only launch/2_init.sh uses it.
pub fn initialize_ix(authority: &Pubkey, legs: &Legs, base_uri: &str) -> Instruction {
    let cm = collection_mint();
    let loader = anchor_lang::solana_program::bpf_loader_upgradeable::ID;
    let mut accounts = sharp_card::accounts::Initialize {
        authority: *authority,
        config: config(),
        collection_mint: cm,
        collection_token: ata(&config(), &cm, &TOKEN),
        collection_metadata: metadata(&cm),
        collection_edition: edition(&cm),
        program: PROGRAM_ID,
        program_data: Pubkey::find_program_address(&[PROGRAM_ID.as_ref()], &loader).0,
        token_program: TOKEN,
        associated_token_program: ATA_PROGRAM,
        metadata_program: METAPLEX_ID,
        system_program: SYSTEM,
    }
    .to_account_metas(None);
    accounts.extend(legs.mints.iter().map(|m| AccountMeta::new_readonly(*m, false)));
    Instruction { program_id: PROGRAM_ID, accounts, data: sharp_card::instruction::Initialize { base_uri: base_uri.into() }.data() }
}

/// `number` must be the config account's `next_number` at the moment the transaction
/// lands. If another card is created first, the transaction fails and moves nothing;
/// read the config again and rebuild.
pub fn create_card_ix(holder: &Pubkey, number: u64, lamports: u64) -> Instruction {
    let (mint, cm) = (nft_mint(number), collection_mint());
    Instruction {
        program_id: PROGRAM_ID,
        accounts: sharp_card::accounts::CreateCard {
            holder: *holder,
            config: config(),
            card: card(number),
            nft_mint: mint,
            nft_token: ata(holder, &mint, &TOKEN),
            metadata: metadata(&mint),
            edition: edition(&mint),
            collection_mint: cm,
            collection_metadata: metadata(&cm),
            collection_edition: edition(&cm),
            token_program: TOKEN,
            associated_token_program: ATA_PROGRAM,
            metadata_program: METAPLEX_ID,
            system_program: SYSTEM,
        }
        .to_account_metas(None),
        data: sharp_card::instruction::CreateCard { lamports }.data(),
    }
}

pub fn top_up_ix(holder: &Pubkey, number: u64, lamports: u64) -> Instruction {
    Instruction {
        program_id: PROGRAM_ID,
        accounts: sharp_card::accounts::TopUp {
            holder: *holder,
            card: card(number),
            nft_token: nft_token(holder, number),
            config: config(),
            system_program: SYSTEM,
        }
        .to_account_metas(None),
        data: sharp_card::instruction::TopUp { lamports }.data(),
    }
}

/// Moves `amount` SHARP (smallest units, 6 decimals) from the holder's own SHARP
/// account into the card. The card's SHARP account must exist; [`deposit_sharp_ixs`]
/// makes it first.
pub fn deposit_sharp_ix(holder: &Pubkey, number: u64, legs: &Legs, amount: u64) -> Instruction {
    deposit_sharp_ix_from(holder, &ata(holder, &legs.mints[SHARP_LEG], &TOKEN), number, legs, amount)
}

/// The same, out of any SHARP token account the holder owns (`source`).
pub fn deposit_sharp_ix_from(holder: &Pubkey, source: &Pubkey, number: u64, legs: &Legs, amount: u64) -> Instruction {
    Instruction {
        program_id: PROGRAM_ID,
        accounts: sharp_card::accounts::DepositSharp {
            holder: *holder,
            card: card(number),
            nft_token: nft_token(holder, number),
            config: config(),
            sharp_mint: legs.mints[SHARP_LEG],
            holder_sharp: *source,
            card_sharp: ata(&card(number), &legs.mints[SHARP_LEG], &TOKEN),
            token_program: TOKEN,
        }
        .to_account_metas(None),
        data: sharp_card::instruction::DepositSharp { amount }.data(),
    }
}

/// The deposit as the holder signs it: the card's SHARP account is made if it is
/// not there yet (the holder pays its rent, which comes back when the card closes),
/// then the deposit.
pub fn deposit_sharp_ixs(holder: &Pubkey, number: u64, legs: &Legs, amount: u64) -> Vec<Instruction> {
    vec![create_ata_ix(holder, &card(number), &legs.mints[SHARP_LEG], &TOKEN), deposit_sharp_ix(holder, number, legs, amount)]
}

/// One instruction of a swap program, as the card program passes it on.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub accounts: Vec<AccountMeta>,
    pub data: Vec<u8>,
    /// Lookup tables the route's accounts can be loaded from.
    pub lookup_tables: Vec<Pubkey>,
    /// In-between tokens of a route with several steps (SOL to USDC to the stock
    /// token, say), as (mint, token program). The card needs its own account for each
    /// while the swap runs; [`swap_leg_ixs`] makes them before the swap and sweeps
    /// them back to the holder after it.
    pub between: Vec<(Pubkey, Pubkey)>,
    /// What the route spends, read from the instruction itself: lamports for a purchase,
    /// raw units of the leg's token for a sale.
    pub in_amount: u64,
    /// What the route was quoted to pay, read from the instruction itself: raw units of
    /// the leg's token for a purchase, lamports for a sale.
    pub quoted_out: u64,
    /// The slippage the route itself allows, in bps, read from the instruction.
    pub slippage_bps: u16,
}

pub struct JupiterAsk {
    pub input_mint: Pubkey,
    pub output_mint: Pubkey,
    pub user_public_key: Pubkey,
    pub destination_token_account: Pubkey,
}
pub fn jupiter_ask(number: u64, leg: usize, legs: &Legs) -> JupiterAsk {
    let c = card(number);
    JupiterAsk {
        input_mint: WSOL_MINT,
        output_mint: legs.mints[leg],
        user_public_key: c,
        destination_token_account: ata(&c, &legs.mints[leg], &legs.programs[leg]),
    }
}

/// [`jupiter_ask`] for a sale: the leg's token in, wrapped SOL out, into the card's
/// wrapped SOL account. `sell_leg` makes that account and pays it out to the holder.
pub fn jupiter_ask_sell(number: u64, leg: usize, legs: &Legs) -> JupiterAsk {
    let c = card(number);
    JupiterAsk { input_mint: legs.mints[leg], output_mint: WSOL_MINT, user_public_key: c, destination_token_account: ata(&c, &WSOL_MINT, &TOKEN) }
}

/// Reads the answer of Jupiter's `swap-instructions` endpoint and keeps only what the
/// card program accepts. Refuses, before anything is signed:
/// - a swap instruction for any program other than Jupiter v6,
/// - any Jupiter instruction other than `route` (each other one is named in the
///   refusal), and any instruction this crate does not know,
/// - a `route` whose first nine accounts are not, in this order: the leg's token
///   program, the card (the only signer), the card's wrapped SOL account, the card's
///   account for this leg, the same account again, the leg's mint, no platform fee
///   account, Jupiter's event authority, Jupiter,
/// - a platform fee other than zero (the last byte of the instruction),
/// - any signer other than the card's own address,
/// - setup instructions that are anything but "make the card's token account for a
///   mint", a token ledger instruction, a cleanup instruction, other instructions.
///
/// The amounts the route was built for are returned in the [`Route`]; pass it to
/// [`check_quotes`] before building the transaction.
pub fn route_from_jupiter(json: &str, number: u64, leg: usize, legs: &Legs) -> Result<Route, String> {
    route_from_jupiter_with(json, number, leg, legs, false)
}

/// The steps of a Jupiter route plan this client can read to the byte: the pool type
/// number, how many bytes of its own a step of that type carries, and the name
/// Jupiter's quote gives it. Each row was read off a saved live answer
/// (tests/fixtures). After its own bytes every step has three more: percent, input
/// index, output index.
///
/// A pool type's own bytes can hold a list or an optional value, whose length is not
/// fixed. Those are accepted only in the empty form the live answers carry
/// (`must_be_zero` counts the bytes from the end of the step's own bytes that must be
/// zero), so the length is known.
const JUPITER_STEPS: [(u8, usize, usize, &str); 11] = [
    (0x11, 1, 0, "Whirlpool"),
    // Also how Jupiter names a PancakeSwap pool, which takes the same accounts.
    (0x1a, 0, 0, "Raydium CLMM"),
    (0x26, 0, 0, "Meteora DLMM"),
    (0x28, 0, 0, "Raydium CLMM"),
    (0x2f, 2, 1, "Whirlpool"),
    // The pool type of the one pool SHARP trades in (tests/fixtures/route_sharp.json).
    (0x4b, 4, 4, "Meteora DLMM"),
    (0x4d, 0, 0, "Meteora DAMM v2"),
    (0x74, 1, 0, "Manifest"),
    (0xcd, 1, 0, "BisonFi"),
    (0xd2, 4, 4, "Meteora DLMM Pro"),
    (0xe4, 0, 0, "ZeroFi"),
];

/// Reads the route plan of a `route` instruction from the front and returns where it
/// ends. Jupiter reads its arguments from the front and ignores anything after them,
/// so bytes added at the end would make the last 19 bytes say something other than
/// what Jupiter executes. `Ok(None)`: the plan holds a pool type this client cannot
/// read, so its end is not known.
fn route_plan_end(data: &[u8]) -> Result<Option<usize>, String> {
    let steps = u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize;
    if steps == 0 || steps > 32 {
        return Err(format!("the route plan has {steps} steps"));
    }
    let mut at = 12;
    for _ in 0..steps {
        let kind = *data.get(at).ok_or("the route plan runs past the end of the data")?;
        let Some((_, own, zero, _)) = JUPITER_STEPS.iter().find(|(k, _, _, _)| *k == kind) else {
            return Ok(None);
        };
        let end = at + 1 + own + 3;
        let step = data.get(at..end).ok_or("the route plan runs past the end of the data")?;
        if step[1 + own - zero..1 + own].iter().any(|b| *b != 0) {
            return Err(format!("a step of pool type {kind} carries extra values this tool cannot read"));
        }
        if step[1 + own] == 0 || step[1 + own] > 100 {
            return Err("a step of the route plan has a percent that is not 1 to 100".into());
        }
        at = end;
    }
    Ok(Some(at))
}

/// [`route_from_jupiter`], with a choice about pool types this client cannot read to
/// the byte. With `allow_unknown_pools` false (the default everywhere) a route through
/// such a pool is refused. With true it is passed on, and for that route the check
/// that the data ends right after the fee byte is NOT made: the amounts and the fee
/// are then read from the last 19 bytes on trust. The card program's own limits
/// (`amount_in`, `min_out`) hold either way.
pub fn route_from_jupiter_with(json: &str, number: u64, leg: usize, legs: &Legs, allow_unknown_pools: bool) -> Result<Route, String> {
    read_route(json, number, leg, legs, Side::Buy, allow_unknown_pools)
}

/// [`route_from_jupiter`] for a sale. The same checks, with the fixed accounts the other
/// way round: the Token program (that of the wrapped SOL paid out), the card, the card's
/// account for this leg, the card's wrapped SOL account twice, the wrapped SOL mint, then
/// as before. Live answers for all six legs are laid out so (tests/fixtures).
pub fn sell_route_from_jupiter(json: &str, number: u64, leg: usize, legs: &Legs) -> Result<Route, String> {
    sell_route_from_jupiter_with(json, number, leg, legs, false)
}

/// [`sell_route_from_jupiter`] with the choice [`route_from_jupiter_with`] explains.
pub fn sell_route_from_jupiter_with(json: &str, number: u64, leg: usize, legs: &Legs, allow_unknown_pools: bool) -> Result<Route, String> {
    read_route(json, number, leg, legs, Side::Sell, allow_unknown_pools)
}

/// Which way a leg is swapped: SOL into its token, or its token into SOL.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Buy,
    Sell,
}

fn read_route(json: &str, number: u64, leg: usize, legs: &Legs, side: Side, allow_unknown_pools: bool) -> Result<Route, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("not JSON: {e}"))?;
    if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
        return Err(format!("Jupiter answered with an error: {e}"));
    }
    let key = |s: &serde_json::Value| -> Result<Pubkey, String> {
        s.as_str().ok_or("missing address")?.parse::<Pubkey>().map_err(|_| "bad address".to_string())
    };
    let swap = v.get("swapInstruction").ok_or("no swapInstruction in the answer")?;
    if key(&swap["programId"])? != JUPITER {
        return Err("the swap instruction is not for Jupiter v6".into());
    }
    let c = card(number);
    let mut accounts = vec![];
    for a in swap["accounts"].as_array().ok_or("no accounts")? {
        let k = key(&a["pubkey"])?;
        let signer = a["isSigner"].as_bool().unwrap_or(false);
        if signer && k != c {
            return Err(format!("the route names a signer that is not the card: {k}"));
        }
        // The card program adds the card's signature itself.
        accounts.push(AccountMeta { pubkey: k, is_signer: false, is_writable: a["isWritable"].as_bool().unwrap_or(false) });
    }
    let data = base64::engine::general_purpose::STANDARD
        .decode(swap["data"].as_str().ok_or("no data")?)
        .map_err(|_| "bad swap data")?;
    if data.len() < 8 {
        return Err("the swap instruction is too short to be a Jupiter swap".into());
    }
    if data[..8] != JUPITER_ROUTE {
        if let Some((_, name, why)) = JUPITER_OTHERS.iter().find(|(d, _, _)| data[..8] == *d) {
            return Err(format!("the swap instruction is Jupiter's {name}, which is refused: {why}"));
        }
        return Err("the swap instruction is not one this tool knows; only Jupiter's route instruction is passed on".into());
    }
    // route: 8 bytes, the route plan (a list, at least its 4 byte length), then
    // in_amount u64, quoted_out_amount u64, slippage_bps u16, platform_fee_bps u8.
    if data.len() < 8 + 4 + 19 {
        return Err("the route instruction is cut short".into());
    }
    match route_plan_end(&data)? {
        Some(end) if end + 19 == data.len() => {}
        Some(end) if end + 19 < data.len() => {
            return Err(format!("the route instruction has {} bytes after the fee byte; Jupiter would not read them", data.len() - end - 19))
        }
        Some(_) => return Err("the route instruction is cut short".into()),
        // Every step is at least four bytes long.
        None if allow_unknown_pools => {
            let steps = u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize;
            if data.len() < 12 + 4 * steps + 19 {
                return Err("the route instruction is cut short".into());
            }
        }
        None => {
            return Err("the route goes through a pool type this tool cannot read to the byte, so it cannot tell where the instruction ends; \
                        ask for another route"
                .into())
        }
    }
    let tail = &data[data.len() - 19..];
    let (in_amount, quoted_out, slippage_bps) = (u64_at(tail, 0), u64_at(tail, 8), u16::from_le_bytes([tail[16], tail[17]]));
    if tail[18] != 0 {
        return Err(format!("the route takes a platform fee of {} bps; a card swap pays none", tail[18]));
    }
    // The fixed accounts of `route`, by position.
    if accounts.len() < 9 {
        return Err("the route instruction names too few accounts".into());
    }
    let (wsol_account, leg_account) = (ata(&c, &WSOL_MINT, &TOKEN), ata(&c, &legs.mints[leg], &legs.programs[leg]));
    let at = |i: usize, k: Pubkey, writable: bool| accounts[i].pubkey == k && accounts[i].is_writable == writable;
    match side {
        Side::Buy => {
            if !at(0, legs.programs[leg], false) {
                return Err("the route's first account is not this leg's token program".into());
            }
            if accounts[1].pubkey != c {
                return Err("the route does not spend on the card's authority".into());
            }
            if !at(2, wsol_account, true) {
                return Err("the route does not pay from the card's wrapped SOL account".into());
            }
            if !at(3, leg_account, true) || !at(4, leg_account, true) {
                return Err("the route does not pay into the card's account for this leg".into());
            }
            if !at(5, legs.mints[leg], false) {
                return Err("the route's output mint is not this leg's token".into());
            }
        }
        Side::Sell => {
            if !at(0, TOKEN, false) {
                return Err("the route's first account is not the token program of wrapped SOL".into());
            }
            if accounts[1].pubkey != c {
                return Err("the route does not spend on the card's authority".into());
            }
            if !at(2, leg_account, true) {
                return Err("the route does not sell from the card's account for this leg".into());
            }
            if !at(3, wsol_account, true) || !at(4, wsol_account, true) {
                return Err("the route does not pay into the card's wrapped SOL account".into());
            }
            if !at(5, WSOL_MINT, false) {
                return Err("the route's output mint is not wrapped SOL".into());
            }
        }
    }
    if !at(6, JUPITER, false) {
        return Err("the route names a platform fee account; a card swap pays no platform fee".into());
    }
    if !at(7, JUPITER_EVENT_AUTHORITY, false) || !at(8, JUPITER, false) {
        return Err("the route's event accounts are not Jupiter's".into());
    }
    // Jupiter sends "setup" instructions that make the token accounts the route needs,
    // paid for by the card. A card cannot pay (it holds data), so they are not used
    // as sent. Each one is read, must be nothing but "make the card's token account
    // for mint M if it is missing", and is rebuilt here with the holder paying.
    let mut between = vec![];
    if let Some(setup) = v.get("setupInstructions").and_then(|x| x.as_array()) {
        for ix in setup {
            let refuse = || "the answer carries a setup instruction that is not a plain token account creation for the card".to_string();
            let accs = ix["accounts"].as_array().ok_or_else(refuse)?;
            let data = base64::engine::general_purpose::STANDARD.decode(ix["data"].as_str().unwrap_or("!")).map_err(|_| refuse())?;
            if key(&ix["programId"])? != ATA_PROGRAM || data != [1] || accs.len() != 6 {
                return Err(refuse());
            }
            let at = |i: usize| key(&accs[i]["pubkey"]);
            let (account, owner, mint, program) = (at(1)?, at(2)?, at(3)?, at(5)?);
            if owner != c || (program != TOKEN && program != TOKEN_2022) || account != ata(&c, &mint, &program) || at(4)? != SYSTEM {
                return Err(refuse());
            }
            let is_leg = (0..LEGS).any(|i| legs.mints[i] == mint);
            if mint != WSOL_MINT && !is_leg && !between.contains(&(mint, program)) {
                between.push((mint, program));
            }
            if is_leg && mint != legs.mints[leg] {
                return Err("the route passes through another leg's token; ask for another route".into());
            }
        }
    }
    if v.get("otherInstructions").and_then(|x| x.as_array()).map(|x| !x.is_empty()).unwrap_or(false) {
        return Err("the answer carries otherInstructions; they are not used".into());
    }
    if v.get("cleanupInstruction").map(|x| !x.is_null()).unwrap_or(false) {
        return Err("the answer carries a cleanupInstruction; ask again with wrapAndUnwrapSol=false".into());
    }
    if v.get("tokenLedgerInstruction").map(|x| !x.is_null()).unwrap_or(false) {
        return Err("the answer carries a tokenLedgerInstruction; it is not used".into());
    }
    let mut lookup_tables = vec![];
    if let Some(t) = v.get("addressLookupTableAddresses").and_then(|x| x.as_array()) {
        for k in t {
            lookup_tables.push(key(k)?);
        }
    }
    Ok(Route { accounts, data, lookup_tables, between, in_amount, quoted_out, slippage_bps })
}

/// One price answer for a swap: so many raw units of one token in, so many of the other
/// out (lamports where the token is wrapped SOL).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quote {
    pub input_mint: Pubkey,
    pub output_mint: Pubkey,
    pub in_amount: u64,
    pub out_amount: u64,
}

/// Reads a quote in the shape of Jupiter's `quote` endpoint: `inputMint`, `outputMint`,
/// `inAmount`, `outAmount` (amounts as decimal strings or numbers). A quote from any
/// other source can be written in the same four fields.
pub fn quote_from_json(v: &serde_json::Value) -> Result<Quote, String> {
    let key = |f: &str| v[f].as_str().and_then(|s| s.parse::<Pubkey>().ok()).ok_or(format!("the quote has no {f}"));
    let amount = |f: &str| {
        v[f].as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v[f].as_u64()).ok_or(format!("the quote has no {f}"))
    };
    if v["swapMode"].as_str().map(|m| m != "ExactIn").unwrap_or(false) {
        return Err("the quote is not for an exact amount in".into());
    }
    Ok(Quote { input_mint: key("inputMint")?, output_mint: key("outputMint")?, in_amount: amount("inAmount")?, out_amount: amount("outAmount")? })
}

/// The limits [`check_quotes`] holds a swap to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuoteLimits {
    /// How far apart, in bps of the larger one, the route's own quoted amount and the
    /// second quote may be.
    pub tolerance_bps: u64,
    /// How far below the lower of the two quotes `min_out` may be set, in bps.
    pub max_slippage_bps: u64,
}
impl Default for QuoteLimits {
    fn default() -> Self {
        QuoteLimits { tolerance_bps: 100, max_slippage_bps: 300 }
    }
}

/// The floor a swap's `min_out` must not be below: the lower of the two quotes, less
/// the allowed slippage, rounded up.
pub fn min_out_floor(route_out: u64, second_out: u64, max_slippage_bps: u64) -> u64 {
    let low = route_out.min(second_out) as u128;
    ((low * (10_000 - max_slippage_bps.min(10_000)) as u128 + 9_999) / 10_000) as u64
}

/// `min_out` must not rest on the answer being executed alone. This compares the
/// amounts written inside the route instruction with a second quote taken on its own,
/// and refuses unless:
/// - the route spends exactly `amount_in` lamports,
/// - the second quote is for the same pair and the same `amount_in`,
/// - the two quoted amounts are within `tolerance_bps` of each other,
/// - `min_out` is no lower than [`min_out_floor`] and is not zero.
pub fn check_quotes(route: &Route, second: &Quote, leg: usize, legs: &Legs, amount_in: u64, min_out: u64, limits: &QuoteLimits) -> Result<(), String> {
    compare_quotes(route, second, (WSOL_MINT, legs.mints[leg]), "lamports", amount_in, min_out, limits)
}

/// [`check_quotes`] for a sale: `amount` raw tokens of leg `leg` for at least `min_sol`
/// lamports.
pub fn check_sell_quotes(route: &Route, second: &Quote, leg: usize, legs: &Legs, amount: u64, min_sol: u64, limits: &QuoteLimits) -> Result<(), String> {
    compare_quotes(route, second, (legs.mints[leg], WSOL_MINT), "raw tokens", amount, min_sol, limits)
}

fn compare_quotes(route: &Route, second: &Quote, pair: (Pubkey, Pubkey), unit: &str, amount_in: u64, min_out: u64, limits: &QuoteLimits) -> Result<(), String> {
    if route.in_amount != amount_in {
        return Err(format!("the route was built to spend {} {unit}, not {amount_in}", route.in_amount));
    }
    if (second.input_mint, second.output_mint) != pair {
        return Err("the second quote is for another pair of tokens".into());
    }
    if second.in_amount != amount_in {
        return Err(format!("the second quote is for {} {unit}, not {amount_in}", second.in_amount));
    }
    let (a, b) = (route.quoted_out as u128, second.out_amount as u128);
    if a == 0 || b == 0 {
        return Err("a quote of zero".into());
    }
    let (hi, lo) = (a.max(b), a.min(b));
    if (hi - lo) * 10_000 > hi * limits.tolerance_bps as u128 {
        return Err(format!(
            "the route quotes {a} and the second quote {b}: more than {} bps apart; take both again",
            limits.tolerance_bps
        ));
    }
    let floor = min_out_floor(route.quoted_out, second.out_amount, limits.max_slippage_bps);
    if min_out == 0 || min_out < floor {
        return Err(format!("min_out {min_out} is below {floor}, the lower quote less {} bps", limits.max_slippage_bps));
    }
    Ok(())
}

/// Swap up to `amount_in` lamports of leg `leg`'s waiting SOL through `route`, for at
/// least `min_out` raw units of that leg's token. `swap_program` is [`JUPITER`]
/// everywhere but in local tests.
pub fn swap_leg_ix(holder: &Pubkey, number: u64, leg: usize, legs: &Legs, amount_in: u64, min_out: u64, swap_program: &Pubkey, route: &Route) -> Instruction {
    let c = card(number);
    let mut accounts = sharp_card::accounts::SwapLeg {
        holder: *holder,
        card: c,
        nft_token: nft_token(holder, number),
        config: config(),
        wsol_mint: WSOL_MINT,
        card_wsol: ata(&c, &WSOL_MINT, &TOKEN),
        leg_account: ata(&c, &legs.mints[leg], &legs.programs[leg]),
        token_program: TOKEN,
        associated_token_program: ATA_PROGRAM,
        system_program: SYSTEM,
        swap_program: *swap_program,
    }
    .to_account_metas(None);
    accounts.extend(route.accounts.iter().cloned());
    Instruction {
        program_id: PROGRAM_ID,
        accounts,
        data: sharp_card::instruction::SwapLeg { leg: leg as u8, amount_in, min_out, swap_data: route.data.clone() }.data(),
    }
}

/// The instructions of one leg's purchase: make the card's account for the leg if it
/// is missing (the holder pays its rent, and gets it back when the card is closed),
/// make an account for each in-between token of the route, swap, then sweep the
/// in-between accounts back to the holder (their rent, and anything left in them).
///
/// Jupiter routes spend all of each in-between token, so the sweep normally finds the
/// account empty. If one is not empty and the holder has no wallet account for that
/// token, the sweep fails and with it the whole transaction: nothing moves. Build it
/// again with a `create_ata_ix` for the holder's wallet in front.
pub fn swap_leg_ixs(holder: &Pubkey, number: u64, leg: usize, legs: &Legs, amount_in: u64, min_out: u64, swap_program: &Pubkey, route: &Route) -> Vec<Instruction> {
    let c = card(number);
    let mut ixs = vec![create_ata_ix(holder, &c, &legs.mints[leg], &legs.programs[leg])];
    for (mint, program) in &route.between {
        ixs.push(create_ata_ix(holder, &c, mint, program));
    }
    ixs.push(swap_leg_ix(holder, number, leg, legs, amount_in, min_out, swap_program, route));
    for (mint, program) in &route.between {
        ixs.push(sweep_ix(holder, number, mint, program));
    }
    ixs
}

/// The holder lets `buyer` swap everything the card has waiting when this runs. Put it
/// behind [`create_card_ix`] or [`top_up_ix`] in the same transaction: one signature for
/// the pay-in and all the buys. `lamports` must be exactly what is then waiting, leg by
/// leg (`OrderChanged` otherwise). `min_out[i]` must be over zero for every leg with SOL
/// waiting. `expires_at` is a unix time at most a day away. `fee_per_leg` lamports a leg
/// go to the buyer as it fills them; the rest comes back when the order is closed.
/// Fails while the holder has another order on this card: close that one first.
pub fn place_order_ix(holder: &Pubkey, number: u64, buyer: &Pubkey, lamports: [u64; LEGS], min_out: [u64; LEGS], expires_at: i64, fee_per_leg: u64) -> Instruction {
    Instruction {
        program_id: PROGRAM_ID,
        accounts: sharp_card::accounts::PlaceOrder {
            holder: *holder,
            card: card(number),
            nft_token: nft_token(holder, number),
            config: config(),
            order: order(number, holder),
            system_program: SYSTEM,
        }
        .to_account_metas(None),
        data: sharp_card::instruction::PlaceOrder { buyer: *buyer, lamports, min_out, expires_at, fee_per_leg }.data(),
    }
}

/// The order's buyer swaps leg `leg` of `holder`'s order on card `number`. The amount
/// and the minimum come from the order, not from this instruction ([`OrderView::fill`]).
/// `min_fee` is the least the order must pay the buyer for it (`FeeTooLow` otherwise).
pub fn fill_leg_ix(buyer: &Pubkey, holder: &Pubkey, number: u64, leg: usize, min_fee: u64, legs: &Legs, swap_program: &Pubkey, route: &Route) -> Instruction {
    let c = card(number);
    let mut accounts = sharp_card::accounts::FillLeg {
        buyer: *buyer,
        order: order(number, holder),
        card: c,
        nft_token: nft_token(holder, number),
        config: config(),
        wsol_mint: WSOL_MINT,
        card_wsol: ata(&c, &WSOL_MINT, &TOKEN),
        leg_account: ata(&c, &legs.mints[leg], &legs.programs[leg]),
        token_program: TOKEN,
        associated_token_program: ATA_PROGRAM,
        system_program: SYSTEM,
        swap_program: *swap_program,
    }
    .to_account_metas(None);
    accounts.extend(route.accounts.iter().cloned());
    Instruction {
        program_id: PROGRAM_ID,
        accounts,
        data: sharp_card::instruction::FillLeg { leg: leg as u8, min_fee, swap_data: route.data.clone() }.data(),
    }
}

/// [`swap_leg_ixs`] with the buyer in the holder's place: it pays for the accounts. The
/// leg account's rent goes to the holder when the card is closed; the rent of an
/// in-between account comes back to the buyer through [`tidy_ix`] if the route left it
/// empty.
pub fn fill_leg_ixs(buyer: &Pubkey, holder: &Pubkey, number: u64, leg: usize, min_fee: u64, legs: &Legs, swap_program: &Pubkey, route: &Route) -> Vec<Instruction> {
    let c = card(number);
    let mut ixs = vec![create_ata_ix(buyer, &c, &legs.mints[leg], &legs.programs[leg])];
    for (mint, program) in &route.between {
        ixs.push(create_ata_ix(buyer, &c, mint, program));
    }
    ixs.push(fill_leg_ix(buyer, holder, number, leg, min_fee, legs, swap_program, route));
    for (mint, program) in &route.between {
        ixs.push(tidy_ix(buyer, holder, number, mint, program));
    }
    ixs
}

/// The order's buyer closes an empty in-between account of the card and gets its rent.
/// One with tokens or extra SOL in it is left alone, without an error. Works only while
/// the order would let a fill through: the holder has the card, and it has not expired.
pub fn tidy_ix(buyer: &Pubkey, holder: &Pubkey, number: u64, mint: &Pubkey, token_program: &Pubkey) -> Instruction {
    let c = card(number);
    Instruction {
        program_id: PROGRAM_ID,
        accounts: sharp_card::accounts::Tidy {
            buyer: *buyer,
            order: order(number, holder),
            card: c,
            nft_token: nft_token(holder, number),
            config: config(),
            stray: ata(&c, mint, token_program),
            stray_program: *token_program,
        }
        .to_account_metas(None),
        data: sharp_card::instruction::Tidy {}.data(),
    }
}

/// Closes `holder`'s order; everything in it goes to `holder`. The holder can sign this
/// at any time, anyone else once every leg is filled or the order has expired.
pub fn close_order_ix(signer: &Pubkey, holder: &Pubkey, number: u64) -> Instruction {
    Instruction {
        program_id: PROGRAM_ID,
        accounts: sharp_card::accounts::CloseOrder { signer: *signer, order: order(number, holder), holder: *holder }.to_account_metas(None),
        data: sharp_card::instruction::CloseOrder {}.data(),
    }
}

/// The holder lets `buyer` sell `tokens[i]` raw tokens of each leg (0 for a leg that
/// stays) for at least `min_sol[i]` lamports each. One signature for all the sales, and
/// nothing moves until the buyer sells. `held[i]` is the balance the holder read for that
/// leg: it must cover `tokens[i]`, and the card must hold at least that much when this
/// runs (`NotHeld` otherwise). `expires_at` and `fee_per_leg` as in [`place_order_ix`],
/// the fee for ordered legs only. Fails while the holder has another sell order on this
/// card: put [`close_sell_order_ix`] in front.
#[allow(clippy::too_many_arguments)]
pub fn place_sell_order_ix(
    holder: &Pubkey,
    number: u64,
    buyer: &Pubkey,
    legs: &Legs,
    tokens: [u64; LEGS],
    min_sol: [u64; LEGS],
    held: [u64; LEGS],
    expires_at: i64,
    fee_per_leg: u64,
) -> Instruction {
    let c = card(number);
    let mut accounts = sharp_card::accounts::PlaceSellOrder {
        holder: *holder,
        card: c,
        nft_token: nft_token(holder, number),
        config: config(),
        order: sell_order(number, holder),
        system_program: SYSTEM,
    }
    .to_account_metas(None);
    accounts.extend((0..LEGS).map(|i| AccountMeta::new_readonly(ata(&c, &legs.mints[i], &legs.programs[i]), false)));
    Instruction {
        program_id: PROGRAM_ID,
        accounts,
        data: sharp_card::instruction::PlaceSellOrder { buyer: *buyer, tokens, min_sol, held, expires_at, fee_per_leg }.data(),
    }
}

/// The sell order's buyer sells leg `leg` of `holder`'s sell order on card `number`
/// through `route` (from [`sell_route_from_jupiter`]). The amount and the minimum come
/// from the order ([`SellOrderView::sale`]), and the SOL goes to the holder's wallet in
/// the same instruction. A leg is sold once. `min_fee` as in [`fill_leg_ix`].
pub fn sell_leg_ix(buyer: &Pubkey, holder: &Pubkey, number: u64, leg: usize, min_fee: u64, legs: &Legs, swap_program: &Pubkey, route: &Route) -> Instruction {
    let c = card(number);
    let mut accounts = sharp_card::accounts::SellLeg {
        buyer: *buyer,
        order: sell_order(number, holder),
        holder: *holder,
        card: c,
        nft_token: nft_token(holder, number),
        config: config(),
        wsol_mint: WSOL_MINT,
        card_wsol: ata(&c, &WSOL_MINT, &TOKEN),
        leg_account: ata(&c, &legs.mints[leg], &legs.programs[leg]),
        token_program: TOKEN,
        associated_token_program: ATA_PROGRAM,
        system_program: SYSTEM,
        swap_program: *swap_program,
    }
    .to_account_metas(None);
    accounts.extend(route.accounts.iter().cloned());
    Instruction {
        program_id: PROGRAM_ID,
        accounts,
        data: sharp_card::instruction::SellLeg { leg: leg as u8, min_fee, swap_data: route.data.clone() }.data(),
    }
}

/// The instructions of one leg's sale: an account for each in-between token of the route
/// (the buyer pays), the sale, then [`tidy_sell_ix`] for each. The leg's own account is
/// there already, or there would be nothing to sell, and `sell_leg` makes and closes the
/// wrapped SOL account itself.
pub fn sell_leg_ixs(buyer: &Pubkey, holder: &Pubkey, number: u64, leg: usize, min_fee: u64, legs: &Legs, swap_program: &Pubkey, route: &Route) -> Vec<Instruction> {
    let c = card(number);
    let mut ixs: Vec<Instruction> = route.between.iter().map(|(mint, program)| create_ata_ix(buyer, &c, mint, program)).collect();
    ixs.push(sell_leg_ix(buyer, holder, number, leg, min_fee, legs, swap_program, route));
    ixs.extend(route.between.iter().map(|(mint, program)| tidy_sell_ix(buyer, holder, number, mint, program)));
    ixs
}

/// [`tidy_ix`] for the buyer of a sell order.
pub fn tidy_sell_ix(buyer: &Pubkey, holder: &Pubkey, number: u64, mint: &Pubkey, token_program: &Pubkey) -> Instruction {
    let c = card(number);
    Instruction {
        program_id: PROGRAM_ID,
        accounts: sharp_card::accounts::TidySell {
            buyer: *buyer,
            order: sell_order(number, holder),
            card: c,
            nft_token: nft_token(holder, number),
            config: config(),
            stray: ata(&c, mint, token_program),
            stray_program: *token_program,
        }
        .to_account_metas(None),
        data: sharp_card::instruction::TidySell {}.data(),
    }
}

/// Closes `holder`'s sell order; everything in it goes to `holder`. The holder can sign
/// this at any time (that cancels it), anyone else once every ordered leg is sold or the
/// order has expired.
pub fn close_sell_order_ix(signer: &Pubkey, holder: &Pubkey, number: u64) -> Instruction {
    Instruction {
        program_id: PROGRAM_ID,
        accounts: sharp_card::accounts::CloseSellOrder { signer: *signer, order: sell_order(number, holder), holder: *holder }.to_account_metas(None),
        data: sharp_card::instruction::CloseSellOrder {}.data(),
    }
}

/// Closes a token account the card owns that is not one of its six leg accounts, and
/// sends what it holds (and its rent) to the holder. The holder's wallet account for
/// that token must exist if the stray account is not empty.
pub fn sweep_ix(holder: &Pubkey, number: u64, mint: &Pubkey, token_program: &Pubkey) -> Instruction {
    sweep_ix_with(holder, number, mint, token_program, &[])
}

/// [`sweep_ix`] for a token whose mint has a transfer hook: `hook_accounts` from
/// [`hook_metas`].
pub fn sweep_ix_with(holder: &Pubkey, number: u64, mint: &Pubkey, token_program: &Pubkey, hook_accounts: &[AccountMeta]) -> Instruction {
    let c = card(number);
    let mut accounts = sharp_card::accounts::Sweep {
        holder: *holder,
        card: c,
        nft_token: nft_token(holder, number),
        config: config(),
        mint: *mint,
        stray: ata(&c, mint, token_program),
        holder_token: ata(holder, mint, token_program),
        token_program: TOKEN,
    }
    .to_account_metas(None);
    accounts.push(AccountMeta::new_readonly(TOKEN_2022, false));
    accounts.extend(plain(hook_accounts));
    Instruction { program_id: PROGRAM_ID, accounts, data: sharp_card::instruction::Sweep {}.data() }
}

/// `bps` of 10,000 of every holding and of the waiting SOL, to the holder. Bit i of
/// `skip_mask` leaves leg i's tokens in the card. `hook_accounts` are the extra
/// accounts a transfer hook needs, if an issuer ever sets one (none today): the
/// output of [`hook_metas`] for every leg that moves, one list after the other. The
/// program hands all of them to every Token-2022 transfer, never as signers.
pub fn withdraw_ix(holder: &Pubkey, number: u64, legs: &Legs, bps: u16, skip_mask: u8, hook_accounts: &[AccountMeta]) -> Instruction {
    let c = card(number);
    let mut accounts =
        sharp_card::accounts::Withdraw { holder: *holder, card: c, nft_token: nft_token(holder, number), config: config(), token_program: TOKEN }
            .to_account_metas(None);
    for i in 0..LEGS {
        accounts.push(AccountMeta::new_readonly(legs.mints[i], false));
        accounts.push(AccountMeta::new(ata(&c, &legs.mints[i], &legs.programs[i]), false));
        accounts.push(AccountMeta::new(ata(holder, &legs.mints[i], &legs.programs[i]), false));
    }
    accounts.push(AccountMeta::new_readonly(TOKEN_2022, false));
    accounts.extend(plain(hook_accounts));
    Instruction { program_id: PROGRAM_ID, accounts, data: sharp_card::instruction::Withdraw { bps, skip_mask }.data() }
}

/// The holder's six wallet token accounts, created if missing. A withdrawal needs the
/// ones for legs that hold tokens. Each new one costs the holder its rent.
pub fn wallet_ata_ixs(holder: &Pubkey, legs: &Legs, skip_mask: u8) -> Vec<Instruction> {
    (0..LEGS).filter(|i| skip_mask & (1 << i) == 0).map(|i| create_ata_ix(holder, holder, &legs.mints[i], &legs.programs[i])).collect()
}

/// No account of a hook list is ever passed as a signer, and none twice.
fn plain(metas: &[AccountMeta]) -> Vec<AccountMeta> {
    let mut out: Vec<AccountMeta> = vec![];
    for m in metas {
        match out.iter_mut().find(|o| o.pubkey == m.pubkey) {
            Some(o) => o.is_writable |= m.is_writable,
            None => out.push(AccountMeta { pubkey: m.pubkey, is_signer: false, is_writable: m.is_writable }),
        }
    }
    out
}

/// Close an empty card: closes the card's token accounts and the card, and gives
/// their rent back to the holder. Put a 100% [`withdraw_ix`] in front of it, in the
/// same transaction ([`withdraw_all_and_close_ixs`] does).
///
/// `burn_nft` true also burns the NFT through Metaplex and returns its rent. False
/// asks nothing of Metaplex: the NFT stays in the wallet, locked for good, with no
/// card behind it. Use false only if the burn fails.
pub fn close_card_ix(holder: &Pubkey, number: u64, legs: &Legs, burn_nft: bool) -> Instruction {
    let (c, mint) = (card(number), nft_mint(number));
    let mut accounts = sharp_card::accounts::CloseCard {
        holder: *holder,
        card: c,
        nft_token: nft_token(holder, number),
        config: config(),
        nft_mint: mint,
        metadata: metadata(&mint),
        edition: edition(&mint),
        collection_metadata: metadata(&collection_mint()),
        token_program: TOKEN,
        metadata_program: METAPLEX_ID,
    }
    .to_account_metas(None);
    for i in 0..LEGS {
        accounts.push(AccountMeta::new(ata(&c, &legs.mints[i], &legs.programs[i]), false));
    }
    accounts.push(AccountMeta::new(ata(&c, &WSOL_MINT, &TOKEN), false));
    accounts.push(AccountMeta::new_readonly(TOKEN_2022, false));
    Instruction { program_id: PROGRAM_ID, accounts, data: sharp_card::instruction::CloseCard { burn_nft }.data() }
}

/// Everything out and the card closed, in one transaction. A 100% withdrawal is never
/// built without the close behind it: between two transactions anyone could send the
/// card a token and the close would then wait on another withdrawal.
pub fn withdraw_all_and_close_ixs(holder: &Pubkey, number: u64, legs: &Legs, burn_nft: bool, hook_accounts: &[AccountMeta]) -> Vec<Instruction> {
    vec![withdraw_ix(holder, number, legs, 10_000, 0, hook_accounts), close_card_ix(holder, number, legs, burn_nft)]
}

/// Hands card `number` from `holder` to `recipient`. Both sign.
///
/// `min_tokens` and `min_pending` are the recipient's: the least the card must hold,
/// per leg in raw units and in waiting lamports, at the end of this instruction. The
/// program reads the real balances. See "Receiving a card safely" in INTERFACE.md for
/// what the recipient must read first and how the transaction must be put together.
pub fn transfer_card_ix(holder: &Pubkey, recipient: &Pubkey, number: u64, legs: &Legs, min_tokens: [u64; LEGS], min_pending: u64) -> Instruction {
    let (c, mint) = (card(number), nft_mint(number));
    let mut accounts = sharp_card::accounts::TransferCard {
        holder: *holder,
        recipient: *recipient,
        card: c,
        nft_token: ata(holder, &mint, &TOKEN),
        config: config(),
        nft_mint: mint,
        recipient_token: ata(recipient, &mint, &TOKEN),
        edition: edition(&mint),
        token_program: TOKEN,
        associated_token_program: ATA_PROGRAM,
        system_program: SYSTEM,
        metadata_program: METAPLEX_ID,
        instructions: INSTRUCTIONS_SYSVAR,
    }
    .to_account_metas(None);
    accounts.extend((0..LEGS).map(|i| AccountMeta::new_readonly(ata(&c, &legs.mints[i], &legs.programs[i]), false)));
    Instruction { program_id: PROGRAM_ID, accounts, data: sharp_card::instruction::TransferCard { min_tokens, min_pending }.data() }
}

/// A plain SOL payment, for the transaction that carries a [`transfer_card_ix`].
pub fn pay_ix(from: &Pubkey, to: &Pubkey, lamports: u64) -> Instruction {
    let mut data = 2u32.to_le_bytes().to_vec();
    data.extend_from_slice(&lamports.to_le_bytes());
    Instruction { program_id: SYSTEM, accounts: vec![AccountMeta::new(*from, true), AccountMeta::new(*to, false)], data }
}

/// What a client needs from a Token-2022 mint account before it moves that token or
/// agrees to receive a card that holds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MintFacts {
    /// The mint is paused by its issuer: no transfer of it works until that is lifted.
    /// The card program cannot see this.
    pub paused: bool,
    /// The transfer hook program, if the issuer has set one.
    pub hook_program: Option<Pubkey>,
}

/// Reads the pause flag and the transfer hook of a mint from its account data.
/// `owner` is the program that owns the mint account. A mint of the first Token
/// program has neither.
pub fn mint_facts(owner: &Pubkey, data: &[u8]) -> Result<MintFacts, String> {
    let mut f = MintFacts { paused: false, hook_program: None };
    if *owner == TOKEN {
        return if data.len() == 82 { Ok(f) } else { Err("not a mint account".into()) };
    }
    if *owner != TOKEN_2022 || data.len() < 82 {
        return Err("not a mint account".into());
    }
    if data.len() == 82 {
        return Ok(f);
    }
    // Extensions start after the account type byte at 165: type u16, length u16, value.
    if data.len() < 166 || data[165] != 1 {
        return Err("not a mint account".into());
    }
    let mut o = 166;
    while o + 4 <= data.len() {
        let (kind, len) = (u16::from_le_bytes([data[o], data[o + 1]]), u16::from_le_bytes([data[o + 2], data[o + 3]]) as usize);
        if kind == 0 {
            break;
        }
        let v = data.get(o + 4..o + 4 + len).ok_or("the mint account is cut short")?;
        match kind {
            // TransferHook: authority, program id.
            14 if len >= 64 => {
                let p = key_at(v, 32);
                if p != Pubkey::default() {
                    f.hook_program = Some(p);
                }
            }
            // Pausable: authority, paused.
            26 if len >= 33 => f.paused = v[32] != 0,
            14 | 26 => return Err("the mint account has an extension this tool cannot read".into()),
            _ => {}
        }
        o += 4 + len;
    }
    Ok(f)
}

/// The account a hook program keeps its list of extra accounts in, for `mint`.
pub fn hook_list_address(mint: &Pubkey, hook_program: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"extra-account-metas", mint.as_ref()], hook_program).0
}

/// The extra accounts a Token-2022 transfer of `mint` needs when the mint has a
/// transfer hook: the accounts on the hook's list, then the hook program, then the
/// list account. `list_data` is the data of the account at [`hook_list_address`].
/// `source`, `destination` and `authority` are the transfer's own accounts (for a
/// withdrawal: the card's leg account, the holder's wallet account, the card).
///
/// Entries that are fixed addresses, or addresses derived from fixed bytes and the
/// transfer's own accounts, are worked out here. An entry derived from the amount
/// being moved or from the data of another account is refused: this crate reads no
/// chain data on its own, and a wrong guess would only make the transfer fail.
pub fn hook_metas(mint: &Pubkey, hook_program: &Pubkey, list_data: &[u8], source: &Pubkey, destination: &Pubkey, authority: &Pubkey) -> Result<Vec<AccountMeta>, String> {
    const EXECUTE: [u8; 8] = [105, 37, 101, 197, 75, 251, 102, 26];
    let list = hook_list_address(mint, hook_program);
    if list_data.len() < 16 || list_data[..8] != EXECUTE {
        return Err("the hook's account list is not in the form this tool reads".into());
    }
    let count = u32::from_le_bytes(list_data[12..16].try_into().unwrap()) as usize;
    if list_data.len() < 16 + 35 * count {
        return Err("the hook's account list is cut short".into());
    }
    // The accounts of the hook's own instruction, by index: the transfer's four, the
    // list account, then the extras in order.
    let mut known: Vec<Pubkey> = vec![*source, *mint, *destination, *authority, list];
    let mut out = vec![];
    for i in 0..count {
        let e = &list_data[16 + 35 * i..16 + 35 * (i + 1)];
        let (kind, config, writable) = (e[0], &e[1..33], e[34] != 0);
        let address = if kind == 0 {
            Pubkey::new_from_array(config.try_into().unwrap())
        } else {
            let program = if kind == 1 {
                *hook_program
            } else if kind & 0x80 != 0 {
                *known.get((kind & 0x7f) as usize).ok_or("the hook's account list points past its own end")?
            } else {
                return Err("the hook's account list has an entry this tool cannot read".into());
            };
            let mut seeds: Vec<Vec<u8>> = vec![];
            let mut o = 0;
            while o < config.len() {
                match config[o] {
                    0 => break,
                    1 => {
                        let n = *config.get(o + 1).ok_or("bad seed")? as usize;
                        seeds.push(config.get(o + 2..o + 2 + n).ok_or("bad seed")?.to_vec());
                        o += 2 + n;
                    }
                    3 => {
                        let k = *config.get(o + 1).ok_or("bad seed")? as usize;
                        seeds.push(known.get(k).ok_or("the hook's account list points past its own end")?.to_bytes().to_vec());
                        o += 2;
                    }
                    2 => return Err("a hook account is derived from the amount being moved; this tool cannot work it out".into()),
                    4 => return Err("a hook account is derived from another account's data; this tool cannot work it out".into()),
                    _ => return Err("the hook's account list has a seed this tool cannot read".into()),
                }
            }
            let refs: Vec<&[u8]> = seeds.iter().map(|s| &s[..]).collect();
            Pubkey::find_program_address(&refs, &program).0
        };
        known.push(address);
        out.push(AccountMeta { pubkey: address, is_signer: false, is_writable: writable });
    }
    out.push(AccountMeta::new_readonly(*hook_program, false));
    out.push(AccountMeta::new_readonly(list, false));
    Ok(out)
}

/// Fails the transaction it is in unless card `number` is the card of the NFT mint
/// this crate derives for that number, holds at least these raw amounts and this much
/// waiting SOL, and has no frozen leg account with tokens in it. A card changes hands
/// only through [`transfer_card_ix`], which makes the same check itself; this is for
/// any other program or page that wants the same proof.
pub fn check_card_ix(number: u64, legs: &Legs, min_tokens: [u64; LEGS], min_pending: u64) -> Instruction {
    let c = card(number);
    let mut accounts = sharp_card::accounts::CheckCard { card: c, config: config() }.to_account_metas(None);
    accounts.extend((0..LEGS).map(|i| AccountMeta::new_readonly(ata(&c, &legs.mints[i], &legs.programs[i]), false)));
    Instruction { program_id: PROGRAM_ID, accounts, data: sharp_card::instruction::CheckCard { nft_mint: nft_mint(number), min_tokens, min_pending }.data() }
}

/// Anyone may call this: copies the six real balances into the card account.
pub fn sync_ix(number: u64, legs: &Legs) -> Instruction {
    let c = card(number);
    let mut accounts = sharp_card::accounts::Sync { card: c, config: config() }.to_account_metas(None);
    accounts.extend((0..LEGS).map(|i| AccountMeta::new_readonly(ata(&c, &legs.mints[i], &legs.programs[i]), false)));
    Instruction { program_id: PROGRAM_ID, accounts, data: sharp_card::instruction::Sync {}.data() }
}

/// Compute budget instructions for the front of a transaction.
pub fn budget_ixs(units: u32, micro_lamports_per_unit: u64) -> Vec<Instruction> {
    let mut v = vec![Instruction { program_id: COMPUTE_BUDGET, accounts: vec![], data: [&[2u8][..], &units.to_le_bytes()].concat() }];
    if micro_lamports_per_unit > 0 {
        v.push(Instruction { program_id: COMPUTE_BUDGET, accounts: vec![], data: [&[3u8][..], &micro_lamports_per_unit.to_le_bytes()].concat() });
    }
    v
}

/// An unsigned version-0 transaction: the wire bytes with every signature slot zeroed.
/// The holder is the only signer of every card transaction but a transfer, which the
/// recipient signs as well.
pub struct Unsigned {
    pub bytes: Vec<u8>,
    pub signers: usize,
    /// How many different accounts the transaction names, lookup table entries
    /// included.
    pub accounts: usize,
}
impl Unsigned {
    pub fn base64(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(&self.bytes)
    }
    pub fn fits(&self) -> bool {
        self.bytes.len() <= MAX_TX_BYTES
    }
}

/// `tables` are lookup tables with their current contents; pass none to build a
/// transaction that names every account in full.
pub fn unsigned_tx(payer: &Pubkey, ixs: &[Instruction], blockhash: [u8; 32], tables: &[(Pubkey, Vec<Pubkey>)]) -> Result<Unsigned, String> {
    unsigned_tx_for(payer, &[], ixs, blockhash, tables)
}

/// [`unsigned_tx`] for a transaction that `payer` and `others` sign, in that order.
/// Refuses a transaction that would need any other signature, one fewer, or more
/// accounts than the network locks for one transaction ([`MAX_TX_ACCOUNTS`]), and one
/// with anything after a `transfer_card` (the program refuses that too).
pub fn unsigned_tx_for(payer: &Pubkey, others: &[Pubkey], ixs: &[Instruction], blockhash: [u8; 32], tables: &[(Pubkey, Vec<Pubkey>)]) -> Result<Unsigned, String> {
    let transfer = sharp_card::instruction::TransferCard { min_tokens: [0; LEGS], min_pending: 0 }.data();
    if let Some(i) = ixs.iter().position(|ix| ix.program_id == PROGRAM_ID && ix.data.starts_with(&transfer[..8])) {
        if i + 1 != ixs.len() {
            return Err("transfer_card must be the last instruction of its transaction".into());
        }
    }
    let lookups: Vec<AddressLookupTableAccount> =
        tables.iter().map(|(key, addresses)| AddressLookupTableAccount { key: *key, addresses: addresses.clone() }).collect();
    let msg = v0::Message::try_compile(payer, ixs, &lookups, solana_hash::Hash::new_from_array(blockhash))
        .map_err(|e| format!("cannot build the transaction: {e}"))?;
    let signers = msg.header.num_required_signatures as usize;
    let mut expected = vec![*payer];
    expected.extend(others.iter().filter(|k| *k != payer));
    let mut got = msg.account_keys[..signers].to_vec();
    if got[0] != *payer || {
        got.sort();
        expected.sort();
        got != expected
    } {
        return Err(format!("the transaction would need {signers} signatures, not exactly those of the {} expected", expected.len()));
    }
    let accounts =
        msg.account_keys.len() + msg.address_table_lookups.iter().map(|l| l.writable_indexes.len() + l.readonly_indexes.len()).sum::<usize>();
    if accounts > MAX_TX_ACCOUNTS {
        return Err(format!(
            "the transaction names {accounts} accounts, over the network's limit of {MAX_TX_ACCOUNTS}; ask Jupiter for a route with fewer accounts (a lower maxAccounts)"
        ));
    }
    let body = bincode::serialize(&VersionedMessage::V0(msg)).map_err(|e| e.to_string())?;
    let mut bytes = vec![signers as u8];
    bytes.extend(std::iter::repeat(0u8).take(64 * signers));
    bytes.extend(body);
    Ok(Unsigned { bytes, signers, accounts })
}

/// The addresses inside a lookup table account's data.
pub fn lookup_table_addresses(data: &[u8]) -> Vec<Pubkey> {
    if data.len() < 56 {
        return vec![];
    }
    data[56..].chunks_exact(32).map(|c| Pubkey::new_from_array(c.try_into().unwrap())).collect()
}

/// The addresses every card transaction repeats. One lookup table holding these
/// (made once, by anyone) keeps the larger transactions under the size limit.
pub fn common_addresses(legs: &Legs) -> Vec<Pubkey> {
    let cm = collection_mint();
    let mut v = vec![
        PROGRAM_ID, config(), cm, metadata(&cm), edition(&cm), TOKEN, TOKEN_2022, ATA_PROGRAM, SYSTEM, METAPLEX_ID, WSOL_MINT, JUPITER,
        COMPUTE_BUDGET,
    ];
    v.extend(legs.mints);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn legs() -> Legs {
        let stock = |s: &str| s.parse::<Pubkey>().unwrap();
        Legs {
            mints: [
                stock("Xs3oZwbHvqis4NYcf4YKWmEia2eC84wSiVrcYcTqpH8"),
                stock("XsvNBAYkrDRNhA7wPHQfX3ZUXZyZLdnCQDfHZ56bzpg"),
                stock("XsYzw7XHj8K2WHeoeNQVyevMmzjzXfcJ8tQ4FmdN1DL"),
                stock("RKLBnAXGqv31iZomqsuAWkQm1aqC7JwwvbCfzGdqAhz"),
                stock("XsoBhf2ufR8fTyNSjqfU71DYGaE6Z3SUGAidpzriAA4"),
                // The saved live answers bought JUP as a stand-in for SHARP.
                stock("JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN"),
            ],
            programs: [TOKEN_2022, TOKEN_2022, TOKEN_2022, TOKEN_2022, TOKEN_2022, TOKEN],
        }
    }

    const IN: u64 = 160_000_000;
    const OUT: u64 = 6_000_000;

    fn route_data(disc: [u8; 8], amount_in: u64, out: u64, slippage: u16, fee: u8) -> Vec<u8> {
        let mut d = disc.to_vec();
        // A route plan of one step: a Manifest pool, 100 percent, token 0 to token 1.
        d.extend_from_slice(&1u32.to_le_bytes());
        d.extend_from_slice(&[0x74, 1, 100, 0, 1]);
        d.extend_from_slice(&amount_in.to_le_bytes());
        d.extend_from_slice(&out.to_le_bytes());
        d.extend_from_slice(&slippage.to_le_bytes());
        d.push(fee);
        d
    }
    fn b64(d: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(d)
    }

    /// An answer laid out like the live ones: nine fixed accounts, then the pools'.
    fn jupiter_json(number: u64, leg: usize, l: &Legs, extra: usize, tweak: impl Fn(&mut serde_json::Value)) -> String {
        let c = card(number);
        let m = |k: Pubkey, s: bool, w: bool| serde_json::json!({"pubkey": k.to_string(), "isSigner": s, "isWritable": w});
        let leg_account = ata(&c, &l.mints[leg], &l.programs[leg]);
        let mut accounts = vec![
            m(l.programs[leg], false, false),
            m(c, true, false),
            m(ata(&c, &WSOL_MINT, &TOKEN), false, true),
            m(leg_account, false, true),
            m(leg_account, false, true),
            m(l.mints[leg], false, false),
            m(JUPITER, false, false),
            m(JUPITER_EVENT_AUTHORITY, false, false),
            m(JUPITER, false, false),
        ];
        for _ in 0..extra {
            accounts.push(m(Pubkey::new_unique(), false, true));
        }
        let mut v = serde_json::json!({
            "tokenLedgerInstruction": null,
            "setupInstructions": [],
            "swapInstruction": {"programId": JUPITER.to_string(), "accounts": accounts, "data": b64(&route_data(JUPITER_ROUTE, IN, OUT, 100, 0))},
            "cleanupInstruction": null,
            "otherInstructions": [],
            "addressLookupTableAddresses": [Pubkey::new_unique().to_string()],
        });
        tweak(&mut v);
        v.to_string()
    }

    #[test]
    fn a_jupiter_answer_becomes_a_route_with_no_signers() {
        let l = legs();
        let r = route_from_jupiter(&jupiter_json(7, 2, &l, 20, |_| {}), 7, 2, &l).unwrap();
        assert_eq!(r.accounts.len(), 29);
        assert!(r.accounts.iter().all(|m| !m.is_signer));
        assert_eq!(r.data, route_data(JUPITER_ROUTE, IN, OUT, 100, 0));
        assert_eq!((r.in_amount, r.quoted_out, r.slippage_bps), (IN, OUT, 100));
        assert_eq!(r.lookup_tables.len(), 1);
        let holder = Pubkey::new_unique();
        let ix = swap_leg_ix(&holder, 7, 2, &l, 5, 1, &JUPITER, &r);
        // Only the holder signs.
        assert_eq!(ix.accounts.iter().filter(|m| m.is_signer).map(|m| m.pubkey).collect::<Vec<_>>(), vec![holder]);
    }

    /// A setup instruction as Jupiter sends it: the card as payer and signer.
    fn setup(owner: &Pubkey, mint: &Pubkey, program: &Pubkey, tag: u8) -> serde_json::Value {
        let m = |k: Pubkey, s: bool, w: bool| serde_json::json!({"pubkey": k.to_string(), "isSigner": s, "isWritable": w});
        serde_json::json!({
            "programId": ATA_PROGRAM.to_string(),
            "accounts": [m(*owner, true, true), m(ata(owner, mint, program), false, true), m(*owner, false, false), m(*mint, false, false), m(SYSTEM, false, false), m(*program, false, false)],
            "data": b64(&[tag]),
        })
    }

    #[test]
    fn setup_instructions_are_rebuilt_with_the_holder_paying() {
        let l = legs();
        let c = card(7);
        let usdc: Pubkey = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".parse().unwrap();
        let mid22 = Pubkey::new_unique();
        let json = jupiter_json(7, 2, &l, 20, |v| {
            v["setupInstructions"] = serde_json::json!([
                setup(&c, &WSOL_MINT, &TOKEN, 1),
                setup(&c, &usdc, &TOKEN, 1),
                setup(&c, &mid22, &TOKEN_2022, 1),
                setup(&c, &l.mints[2], &TOKEN_2022, 1),
                setup(&c, &usdc, &TOKEN, 1),
            ])
        });
        let r = route_from_jupiter(&json, 7, 2, &l).unwrap();
        assert_eq!(r.between, vec![(usdc, TOKEN), (mid22, TOKEN_2022)]);
        let h = Pubkey::new_unique();
        let ixs = swap_leg_ixs(&h, 7, 2, &l, 5, 1, &JUPITER, &r);
        // leg account, two in-between accounts, swap, two sweeps.
        assert_eq!(ixs.len(), 6);
        assert_eq!(ixs.iter().map(|i| i.program_id).collect::<Vec<_>>(), vec![ATA_PROGRAM, ATA_PROGRAM, ATA_PROGRAM, PROGRAM_ID, PROGRAM_ID, PROGRAM_ID]);
        for ix in &ixs {
            // The holder is the only signer anywhere, and the card never pays.
            assert_eq!(ix.accounts.iter().filter(|m| m.is_signer).map(|m| m.pubkey).collect::<Vec<_>>(), vec![h]);
            assert_eq!(ix.accounts[0].pubkey, h);
        }
        assert_eq!(ixs[1].accounts[1].pubkey, ata(&c, &usdc, &TOKEN));
        assert_eq!(ixs[2].accounts[1].pubkey, ata(&c, &mid22, &TOKEN_2022));
    }

    #[test]
    fn a_jupiter_answer_that_could_hurt_is_refused() {
        let l = legs();
        let bad = |tweak: &dyn Fn(&mut serde_json::Value)| route_from_jupiter(&jupiter_json(7, 2, &l, 3, tweak), 7, 2, &l).unwrap_err();
        let stranger = Pubkey::new_unique();
        let put = move |i: usize| move |v: &mut serde_json::Value| v["swapInstruction"]["accounts"][i]["pubkey"] = stranger.to_string().into();
        // Another signer (the holder's wallet, say).
        assert!(bad(&|v| v["swapInstruction"]["accounts"][0]["isSigner"] = true.into()).contains("signer"));
        // Another program.
        assert!(bad(&|v| v["swapInstruction"]["programId"] = TOKEN.to_string().into()).contains("Jupiter"));
        // Every fixed position, one at a time.
        assert!(bad(&put(0)).contains("token program"));
        assert!(bad(&put(1)).contains("signer"));
        assert!(bad(&|v| {
            v["swapInstruction"]["accounts"][1]["pubkey"] = stranger.to_string().into();
            v["swapInstruction"]["accounts"][1]["isSigner"] = false.into();
        })
        .contains("authority"));
        assert!(bad(&put(2)).contains("wrapped"));
        assert!(bad(&put(3)).contains("leg"));
        assert!(bad(&put(4)).contains("leg"));
        assert!(bad(&put(5)).contains("output mint"));
        assert!(bad(&put(6)).contains("platform fee account"));
        assert!(bad(&put(7)).contains("event"));
        assert!(bad(&put(8)).contains("event"));
        // The right accounts in the wrong places: the card's two accounts swapped, and
        // the leg account only among the pool accounts.
        assert!(bad(&|v| {
            let a = v["swapInstruction"]["accounts"].as_array_mut().unwrap();
            a.swap(2, 3);
        })
        .contains("wrapped"));
        assert!(bad(&|v| {
            let a = v["swapInstruction"]["accounts"].as_array_mut().unwrap();
            let leg = a[3].clone();
            a[3]["pubkey"] = stranger.to_string().into();
            a[4]["pubkey"] = stranger.to_string().into();
            a.push(leg);
        })
        .contains("leg"));
        // The card's accounts not writable.
        assert!(bad(&|v| v["swapInstruction"]["accounts"][2]["isWritable"] = false.into()).contains("wrapped"));
        assert!(bad(&|v| v["swapInstruction"]["accounts"][3]["isWritable"] = false.into()).contains("leg"));
        // A platform fee, in the data.
        let data = |d: Vec<u8>| move |v: &mut serde_json::Value| v["swapInstruction"]["data"] = b64(&d).into();
        assert!(bad(&data(route_data(JUPITER_ROUTE, IN, OUT, 100, 50))).contains("platform fee of 50"));
        // Every other Jupiter swap instruction, by name, and one nobody knows.
        for (disc, name, _) in JUPITER_OTHERS {
            let e = bad(&data(route_data(disc, IN, OUT, 100, 0)));
            assert!(e.contains(name) && e.contains("refused"), "{e}");
        }
        assert_eq!(JUPITER_OTHERS.len(), 5);
        assert!(bad(&data(route_data([1; 8], IN, OUT, 100, 0))).contains("not one this tool knows"));
        assert!(bad(&data(vec![1, 2, 3])).contains("too short"));
        assert!(bad(&data(JUPITER_ROUTE.to_vec())).contains("cut short"));
        // Bytes after the fee byte. Jupiter reads from the front and would not see
        // them, so the last 19 bytes would not be what it executes: here a second,
        // made up set of amounts with no fee, behind a real one with a fee of 50.
        let good = route_data(JUPITER_ROUTE, IN, OUT, 100, 0);
        let mut longer = route_data(JUPITER_ROUTE, IN, OUT / 2, 5_000, 50);
        longer.extend_from_slice(&good[good.len() - 19..]);
        assert!(bad(&data(longer)).contains("19 bytes after the fee byte"));
        let mut one_more = good.clone();
        one_more.push(0);
        assert!(bad(&data(one_more)).contains("1 bytes after the fee byte"));
        // One byte short, a plan that says it has more steps than it has, none, too many.
        assert!(bad(&data(good[..good.len() - 1].to_vec())).contains("cut short"));
        let steps = |n: u32| {
            let mut d = good.clone();
            d[8..12].copy_from_slice(&n.to_le_bytes());
            d
        };
        assert!(bad(&data(steps(2))).contains("cannot read to the byte"));
        assert!(bad(&data(steps(0))).contains("0 steps"));
        assert!(bad(&data(steps(u32::MAX))).contains("steps"));
        // A percent of zero, and a pool type with values where the live answers have none.
        let mut d = good.clone();
        d[14] = 0;
        assert!(bad(&data(d)).contains("percent"));
        let mut d = JUPITER_ROUTE.to_vec();
        d.extend_from_slice(&1u32.to_le_bytes());
        d.extend_from_slice(&[0x2f, 1, 1, 100, 0, 1]);
        d.extend_from_slice(&good[good.len() - 19..]);
        assert!(bad(&data(d)).contains("extra values"));
        // A pool type this tool cannot read: refused, unless the caller says to pass
        // it on without the end check.
        let mut d = good.clone();
        d[12] = 9;
        assert!(bad(&data(d.clone())).contains("cannot read to the byte"));
        let json = jupiter_json(7, 2, &l, 3, &data(d));
        let r = route_from_jupiter_with(&json, 7, 2, &l, true).unwrap();
        assert_eq!((r.in_amount, r.quoted_out), (IN, OUT));
        // Too few accounts.
        assert!(bad(&|v| {
            v["swapInstruction"]["accounts"].as_array_mut().unwrap().truncate(8);
        })
        .contains("too few"));
        // Extra instructions riding along.
        assert!(bad(&|v| v["setupInstructions"] = serde_json::json!([{"programId": SYSTEM.to_string()}])).contains("setup"));
        assert!(bad(&|v| v["otherInstructions"] = serde_json::json!([{"programId": SYSTEM.to_string()}])).contains("otherInstructions"));
        assert!(bad(&|v| v["tokenLedgerInstruction"] = serde_json::json!({"programId": JUPITER.to_string()})).contains("tokenLedger"));
        // Setup instructions that are not "make the card's own token account".
        let usdc: Pubkey = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".parse().unwrap();
        assert!(bad(&|v| v["setupInstructions"] = serde_json::json!([setup(&stranger, &usdc, &TOKEN, 1)])).contains("setup"));
        assert!(bad(&|v| v["setupInstructions"] = serde_json::json!([setup(&card(7), &usdc, &TOKEN, 0)])).contains("setup"));
        assert!(bad(&|v| v["setupInstructions"] = serde_json::json!([setup(&card(7), &usdc, &SYSTEM, 1)])).contains("setup"));
        assert!(bad(&|v| {
            let mut ix = setup(&card(7), &usdc, &TOKEN, 1);
            ix["accounts"][1]["pubkey"] = Pubkey::new_unique().to_string().into();
            v["setupInstructions"] = serde_json::json!([ix]);
        })
        .contains("setup"));
        // A route through another leg's token.
        assert!(bad(&|v| v["setupInstructions"] = serde_json::json!([setup(&card(7), &l.mints[0], &TOKEN_2022, 1)])).contains("another leg"));
        assert!(bad(&|v| v["cleanupInstruction"] = serde_json::json!({"programId": TOKEN.to_string()})).contains("cleanup"));
        // A route for another card or another leg.
        assert!(route_from_jupiter(&jupiter_json(7, 2, &l, 3, |_| {}), 8, 2, &l).is_err());
        assert!(route_from_jupiter(&jupiter_json(7, 2, &l, 3, |_| {}), 7, 3, &l).is_err());
        assert!(route_from_jupiter("{\"error\":\"no route\"}", 7, 2, &l).unwrap_err().contains("no route"));
    }

    fn fixture(leg: usize) -> String {
        std::fs::read_to_string(format!("{}/tests/fixtures/route{leg}.json", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    /// Six answers Jupiter's live API gave for card 1, one per leg, saved as they came
    /// (tests/fixtures). Every one of them passes the checks, and each stops passing
    /// when one byte of what the checks look at is changed.
    #[test]
    fn saved_live_answers_pass_every_check() {
        let l = legs();
        let h = Pubkey::new_unique();
        for leg in 0..LEGS {
            let json = fixture(leg);
            let r = route_from_jupiter(&json, 1, leg, &l).unwrap_or_else(|e| panic!("leg {leg}: {e}"));
            let v: serde_json::Value = serde_json::from_str(&json).unwrap();
            let q = quote_from_json(&v["quote"]).unwrap();
            // The amounts inside the instruction are the quote's.
            assert_eq!((r.in_amount, r.quoted_out, r.slippage_bps), (q.in_amount, q.out_amount, 100));
            assert_eq!(r.in_amount, 160_000_000);
            let min_out: u64 = v["quote"]["otherAmountThreshold"].as_str().unwrap().parse().unwrap();
            check_quotes(&r, &q, leg, &l, 160_000_000, min_out, &QuoteLimits::default()).unwrap();
            // The same answer is refused for another leg and another card.
            assert!(route_from_jupiter(&json, 1, (leg + 1) % LEGS, &l).is_err());
            assert!(route_from_jupiter(&json, 2, leg, &l).is_err());
            // Its data ends right after the fee byte; one byte more is refused.
            assert_eq!(route_plan_end(&r.data).unwrap(), Some(r.data.len() - 19), "leg {leg}");
            let mut w = v.clone();
            let mut d = r.data.clone();
            d.push(0);
            w["swapInstruction"]["data"] = b64(&d).into();
            assert!(route_from_jupiter(&w.to_string(), 1, leg, &l).unwrap_err().contains("after the fee byte"));
            // With a fee byte set, refused.
            let mut w = v.clone();
            let mut d = r.data.clone();
            *d.last_mut().unwrap() = 1;
            w["swapInstruction"]["data"] = b64(&d).into();
            assert!(route_from_jupiter(&w.to_string(), 1, leg, &l).unwrap_err().contains("platform fee"));
            // How many accounts the whole swap transaction names, with the route's
            // accounts in a lookup table as Jupiter arranges it.
            let ixs = swap_leg_ixs(&h, 1, leg, &l, 160_000_000, min_out, &JUPITER, &r);
            let table = (Pubkey::new_unique(), r.accounts[9..].iter().map(|m| m.pubkey).collect::<Vec<_>>());
            let mut all = budget_ixs(1_000_000, 1_000);
            all.extend(ixs);
            let tx = unsigned_tx(&h, &all, [1; 32], &[table]).unwrap();
            println!(
                "live answer, leg {leg}: route of {} accounts, {} in-between tokens, transaction names {} accounts (limit {MAX_TX_ACCOUNTS}), {} bytes",
                r.accounts.len(),
                r.between.len(),
                tx.accounts,
                tx.bytes.len()
            );
            assert!(tx.accounts <= MAX_TX_ACCOUNTS);
        }
    }

    /// The swap data of nine live answers (tests/fixtures/route_steps.json), which between
    /// them hold every step type in [`JUPITER_STEPS`]. Each is read from the front, step
    /// by step under the names Jupiter gave them, to exactly 19 bytes before the end, and
    /// those 19 bytes say the same amounts as the quote.
    #[test]
    fn every_known_step_type_reads_a_live_answer_to_the_byte() {
        use base64::Engine;
        let text = std::fs::read_to_string(format!("{}/tests/fixtures/route_steps.json", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        for r in v.as_array().unwrap() {
            let data = base64::engine::general_purpose::STANDARD.decode(r["data"].as_str().unwrap()).unwrap();
            let end = route_plan_end(&data).unwrap().unwrap();
            assert_eq!(end + 19, data.len());
            let num = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap()).to_string();
            assert_eq!((num(end), num(end + 8)), (r["in"].as_str().unwrap().into(), r["out"].as_str().unwrap().into()));
            assert_eq!(u16::from_le_bytes([data[end + 16], data[end + 17]]) as u64, r["slippage_bps"].as_u64().unwrap());
            let mut at = 12;
            for pool in r["pools"].as_array().unwrap() {
                let (kind, own, zero, name) = JUPITER_STEPS.iter().find(|s| s.0 == data[at]).unwrap();
                assert_eq!(*name, pool.as_str().unwrap());
                seen.insert(*kind);
                // A step whose list or optional value is not empty has another length.
                if *zero > 0 {
                    let mut changed = data.clone();
                    changed[at + own] = 1;
                    assert!(route_plan_end(&changed).is_err());
                }
                at += 1 + own + 3;
            }
        }
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), JUPITER_STEPS.iter().map(|s| s.0).collect::<Vec<_>>());
    }

    /// The answer Jupiter's live API gave for card 1 buying the real SHARP coin with
    /// 0.2 SOL, saved as it came (tests/fixtures/route_sharp.json). SHARP trades in one
    /// pool, a Meteora DAMM v2 pool against SOL, so this is the route the 20% leg takes.
    #[test]
    fn the_saved_live_sharp_answer_passes_every_check() {
        let k = |s: &str| s.parse::<Pubkey>().unwrap();
        let sharp = k("96GQHCU6vBhgqzpv3ceYH1rdGMQFmJg6KwdSBimKgTWb");
        let pool = k("DRvr1LEu9F9j3ttFPddWtvGu3arnNRQDtfL8HTDszjbL");
        let cp_amm = k("cpamdpZCGKUy5JxQXB4dcpGPiikHawvSWAd6mEn1sGG");
        let pool_authority = k("HLnpSz9h2S4hiLQ43rnSD9XkcUThA7B8hQMKmDaiTLcC");
        let mut l = legs();
        l.mints[SHARP_LEG] = sharp;
        let json = std::fs::read_to_string(format!("{}/tests/fixtures/route_sharp.json", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["quote"]["routePlan"].as_array().unwrap().len(), 1);
        assert_eq!(v["quote"]["routePlan"][0]["swapInfo"]["label"], "Meteora DAMM v2");
        assert_eq!(v["quote"]["routePlan"][0]["swapInfo"]["ammKey"], pool.to_string());
        // Read with the strict reader: no pool type is waved through.
        let r = route_from_jupiter(&json, 1, SHARP_LEG, &l).unwrap();
        let q = quote_from_json(&v["quote"]).unwrap();
        assert_eq!((r.in_amount, r.quoted_out, r.slippage_bps), (q.in_amount, q.out_amount, 100));
        assert_eq!((r.in_amount, q.output_mint), (200_000_000, sharp));
        assert!(r.between.is_empty());
        let min_out: u64 = v["quote"]["otherAmountThreshold"].as_str().unwrap().parse().unwrap();
        check_quotes(&r, &q, SHARP_LEG, &l, 200_000_000, min_out, &QuoteLimits::default()).unwrap();
        // One step of the DAMM v2 type, which carries no bytes of its own, and the data
        // ends right after the fee byte.
        assert_eq!(r.data[8..16], [1, 0, 0, 0, 0x4d, 100, 0, 1]);
        assert_eq!((r.data.len(), route_plan_end(&r.data).unwrap()), (35, Some(16)));
        // After Jupiter's nine accounts come the DAMM v2 swap's fourteen, in the pool
        // program's own order, and they are this pool's.
        let c = card(1);
        let (wsol, leg_account) = (ata(&c, &WSOL_MINT, &TOKEN), ata(&c, &sharp, &TOKEN));
        let vault = |mint: &Pubkey| Pubkey::find_program_address(&[b"token_vault", mint.as_ref(), pool.as_ref()], &cp_amm).0;
        let event_authority = Pubkey::find_program_address(&[b"__event_authority"], &cp_amm).0;
        let want = [
            (cp_amm, false),
            (pool_authority, false),
            (pool, true),
            (wsol, true),
            (leg_account, true),
            (vault(&sharp), true),
            (vault(&WSOL_MINT), true),
            (sharp, false),
            (WSOL_MINT, false),
            (c, false),
            (TOKEN, false),
            (TOKEN, false),
            (cp_amm, false),
            (event_authority, false),
            (cp_amm, false),
        ];
        let got: Vec<(Pubkey, bool)> = r.accounts[9..].iter().map(|m| (m.pubkey, m.is_writable)).collect();
        assert_eq!(got, want);
        assert!(r.accounts.iter().all(|m| !m.is_signer));
        // The only token accounts of the card it names are the two the program expects.
        // Refused for a stock leg, for another card, and for a SHARP leg of another mint.
        assert!(route_from_jupiter(&json, 1, 0, &l).is_err());
        assert!(route_from_jupiter(&json, 2, SHARP_LEG, &l).is_err());
        assert!(route_from_jupiter(&json, 1, SHARP_LEG, &legs()).is_err());
        let with_data = |d: &[u8]| {
            let mut w = v.clone();
            w["swapInstruction"]["data"] = b64(d).into();
            w.to_string()
        };
        // One byte more, also with the unknown pool switch on: refused.
        let mut d = r.data.clone();
        d.push(0);
        assert!(route_from_jupiter(&with_data(&d), 1, SHARP_LEG, &l).unwrap_err().contains("after the fee byte"));
        assert!(route_from_jupiter_with(&with_data(&d), 1, SHARP_LEG, &l, true).unwrap_err().contains("after the fee byte"));
        // One byte fewer, a fee, a percent of zero: refused.
        assert!(route_from_jupiter(&with_data(&r.data[..34]), 1, SHARP_LEG, &l).is_err());
        let mut d = r.data.clone();
        d[34] = 1;
        assert!(route_from_jupiter(&with_data(&d), 1, SHARP_LEG, &l).unwrap_err().contains("platform fee"));
        let mut d = r.data.clone();
        d[13] = 0;
        assert!(route_from_jupiter(&with_data(&d), 1, SHARP_LEG, &l).unwrap_err().contains("percent"));
        // The whole swap transaction, with the route's accounts in a lookup table as
        // Jupiter arranges it, and without one.
        let h = Pubkey::new_unique();
        let mut all = budget_ixs(1_000_000, 1_000);
        all.extend(swap_leg_ixs(&h, 1, SHARP_LEG, &l, 200_000_000, min_out, &JUPITER, &r));
        let table = (Pubkey::new_unique(), r.accounts[9..].iter().map(|m| m.pubkey).collect::<Vec<_>>());
        let with = unsigned_tx(&h, &all, [1; 32], &[table]).unwrap();
        let without = unsigned_tx(&h, &all, [1; 32], &[]).unwrap();
        println!(
            "live SHARP answer: route of {} accounts, transaction names {} accounts (limit {MAX_TX_ACCOUNTS}), {} bytes with the lookup table, {} without (limit {MAX_TX_BYTES})",
            r.accounts.len(),
            with.accounts,
            with.bytes.len(),
            without.bytes.len()
        );
        assert!(with.accounts <= MAX_TX_ACCOUNTS && with.bytes.len() <= MAX_TX_BYTES);
    }

    #[test]
    fn min_out_needs_a_second_quote_that_agrees() {
        let l = legs();
        let r = route_from_jupiter(&jupiter_json(7, 2, &l, 3, |_| {}), 7, 2, &l).unwrap();
        let lim = QuoteLimits::default();
        let q = |out: u64| Quote { input_mint: WSOL_MINT, output_mint: l.mints[2], in_amount: IN, out_amount: out };
        // 1% apart is the default tolerance; min_out may sit 3% under the lower quote.
        check_quotes(&r, &q(OUT), 2, &l, IN, OUT * 97 / 100, &lim).unwrap();
        check_quotes(&r, &q(OUT * 99 / 100), 2, &l, IN, min_out_floor(OUT, OUT * 99 / 100, 300), &lim).unwrap();
        check_quotes(&r, &q(OUT * 100 / 99), 2, &l, IN, OUT * 97 / 100, &lim).unwrap();
        // The answer being executed says 6,000,000; an honest second quote says much
        // more. Whatever min_out is, the swap is refused.
        assert!(check_quotes(&r, &q(OUT * 2), 2, &l, IN, OUT, &lim).unwrap_err().contains("apart"));
        assert!(check_quotes(&r, &q(OUT * 98 / 100), 2, &l, IN, OUT, &lim).unwrap_err().contains("apart"));
        assert!(check_quotes(&r, &q(OUT / 2), 2, &l, IN, 1, &lim).unwrap_err().contains("apart"));
        // A wider tolerance is the caller's to set.
        check_quotes(&r, &q(OUT * 98 / 100), 2, &l, IN, OUT * 98 / 100, &QuoteLimits { tolerance_bps: 300, max_slippage_bps: 300 }).unwrap();
        // The quotes agree, but min_out is too low, or zero.
        assert!(check_quotes(&r, &q(OUT), 2, &l, IN, OUT * 97 / 100 - 1, &lim).unwrap_err().contains("below"));
        assert!(check_quotes(&r, &q(OUT), 2, &l, IN, 0, &QuoteLimits { tolerance_bps: 100, max_slippage_bps: 10_000 }).unwrap_err().contains("below"));
        // The route spends another amount than the instruction will hand it.
        assert!(check_quotes(&r, &q(OUT), 2, &l, IN + 1, OUT, &lim).unwrap_err().contains("built to spend"));
        // The second quote is for another amount or another token.
        assert!(check_quotes(&r, &Quote { in_amount: IN - 1, ..q(OUT) }, 2, &l, IN, OUT, &lim).unwrap_err().contains("second quote is for"));
        assert!(check_quotes(&r, &Quote { output_mint: l.mints[1], ..q(OUT) }, 2, &l, IN, OUT, &lim).unwrap_err().contains("another pair"));
        assert!(check_quotes(&r, &q(OUT), 3, &l, IN, OUT, &lim).unwrap_err().contains("another pair"));
        assert!(check_quotes(&r, &q(0), 2, &l, IN, OUT, &lim).is_err());
        // Reading a quote.
        let v = serde_json::json!({"inputMint": WSOL_MINT.to_string(), "outputMint": l.mints[2].to_string(), "inAmount": IN.to_string(), "outAmount": OUT, "swapMode": "ExactIn"});
        assert_eq!(quote_from_json(&v).unwrap(), q(OUT));
        assert!(quote_from_json(&serde_json::json!({"inputMint": WSOL_MINT.to_string()})).is_err());
        let mut w = v.clone();
        w["swapMode"] = "ExactOut".into();
        assert!(quote_from_json(&w).is_err());
    }

    #[test]
    fn a_transaction_over_the_account_limit_is_refused() {
        let l = legs();
        let h = Pubkey::new_unique();
        // A swap transaction names 15 accounts of its own (budget program included)
        // on top of the route's 9 fixed ones, of which Jupiter and the leg account are
        // counted once: 15 + 6 new ones + the pools' accounts.
        let build = |extra: usize| {
            let r = route_from_jupiter(&jupiter_json(1, 0, &l, extra, |_| {}), 1, 0, &l).unwrap();
            let table = (r.lookup_tables[0], r.accounts[9..].iter().map(|m| m.pubkey).collect::<Vec<_>>());
            let mut all = budget_ixs(1_000_000, 0);
            all.extend(swap_leg_ixs(&h, 1, 0, &l, IN, 1, &JUPITER, &r));
            unsigned_tx(&h, &all, [1; 32], &[table])
        };
        let base = build(0).unwrap().accounts;
        println!("a swap with no pool accounts names {base} accounts");
        assert_eq!(build(MAX_TX_ACCOUNTS - base).unwrap().accounts, MAX_TX_ACCOUNTS);
        let e = build(MAX_TX_ACCOUNTS - base + 1).err().unwrap();
        assert!(e.contains("65 accounts") && e.contains("maxAccounts"), "{e}");
    }

    #[test]
    fn signatures_are_exactly_the_expected_ones() {
        let l = legs();
        let (h, r, x) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let t = transfer_card_ix(&h, &r, 1, &l, [1; 6], 0);
        assert_eq!(t.accounts.iter().filter(|m| m.is_signer).map(|m| m.pubkey).collect::<Vec<_>>(), vec![h, r]);
        // A transfer cannot be built as a one-signature transaction, by either side.
        assert!(unsigned_tx(&h, &[t.clone()], [1; 32], &[]).is_err());
        assert!(unsigned_tx(&r, &[t.clone()], [1; 32], &[]).is_err());
        // The recipient pays the fee and the price, and both sign.
        let tx = unsigned_tx_for(&r, &[h], &[pay_ix(&r, &h, 5), t.clone()], [1; 32], &[]).unwrap();
        assert_eq!((tx.signers, tx.bytes[0]), (2, 2));
        assert!(tx.bytes[1..129].iter().all(|b| *b == 0));
        // No third signature rides along, and none is missing.
        assert!(unsigned_tx_for(&r, &[h], &[t.clone(), pay_ix(&x, &h, 5)], [1; 32], &[]).is_err());
        assert!(unsigned_tx_for(&r, &[h, x], &[t], [1; 32], &[]).is_err());
        assert!(unsigned_tx(&h, &[top_up_ix(&h, 1, 5), pay_ix(&x, &h, 5)], [1; 32], &[]).is_err());
        // Everything else is the holder's signature alone.
        for ix in [create_card_ix(&h, 1, 5), top_up_ix(&h, 1, 5), deposit_sharp_ix(&h, 1, &l, 5), withdraw_ix(&h, 1, &l, 5, 0, &[]), close_card_ix(&h, 1, &l, true), sweep_ix(&h, 1, &x, &TOKEN)] {
            assert_eq!(unsigned_tx(&h, &[ix], [1; 32], &[]).unwrap().signers, 1);
        }
        for ix in [check_card_ix(1, &l, [0; 6], 0), sync_ix(1, &l)] {
            assert!(ix.accounts.iter().all(|m| !m.is_signer));
        }
        // A deposit with its account creation is still one signature, the holder's,
        // and the holder is the only signer the instruction names.
        assert_eq!(unsigned_tx(&h, &deposit_sharp_ixs(&h, 1, &l, 5), [1; 32], &[]).unwrap().signers, 1);
        let d = deposit_sharp_ix(&h, 1, &l, 5);
        assert_eq!(d.accounts.iter().filter(|m| m.is_signer).map(|m| m.pubkey).collect::<Vec<_>>(), vec![h]);
        assert!(unsigned_tx(&x, &[d], [1; 32], &[]).is_err());
    }

    #[test]
    fn everything_out_always_carries_the_close() {
        use anchor_lang::Discriminator;
        let l = legs();
        let h = Pubkey::new_unique();
        for burn in [true, false] {
            let ixs = withdraw_all_and_close_ixs(&h, 1, &l, burn, &[]);
            assert_eq!(ixs.len(), 2);
            assert_eq!(ixs[0].data, sharp_card::instruction::Withdraw { bps: 10_000, skip_mask: 0 }.data());
            assert_eq!(ixs[1].data[..8], *sharp_card::instruction::CloseCard::DISCRIMINATOR);
            assert_eq!(ixs[1].data[8], burn as u8);
        }
    }

    /// A Token-2022 mint account with the given extensions.
    fn mint_data(ext: &[(u16, Vec<u8>)]) -> Vec<u8> {
        let mut d = vec![0u8; 166];
        d[45] = 1;
        d[165] = 1;
        for (kind, v) in ext {
            d.extend_from_slice(&kind.to_le_bytes());
            d.extend_from_slice(&(v.len() as u16).to_le_bytes());
            d.extend_from_slice(v);
        }
        d
    }

    #[test]
    fn a_mint_account_tells_pause_and_hook() {
        let (auth, hook) = (Pubkey::new_unique(), Pubkey::new_unique());
        let none = MintFacts { paused: false, hook_program: None };
        assert_eq!(mint_facts(&TOKEN, &[0u8; 82]).unwrap(), none);
        assert_eq!(mint_facts(&TOKEN_2022, &[0u8; 82]).unwrap(), none);
        assert_eq!(mint_facts(&TOKEN_2022, &mint_data(&[])).unwrap(), none);
        let pausable = |p: u8| (26u16, [auth.as_ref(), &[p]].concat());
        let hooked = |k: Pubkey| (14u16, [auth.as_ref(), k.as_ref()].concat());
        // Other extensions in front (a permanent delegate, say) are stepped over.
        let other = (12u16, auth.to_bytes().to_vec());
        assert_eq!(mint_facts(&TOKEN_2022, &mint_data(&[other.clone(), pausable(0)])).unwrap(), none);
        assert!(mint_facts(&TOKEN_2022, &mint_data(&[other.clone(), pausable(1)])).unwrap().paused);
        assert_eq!(mint_facts(&TOKEN_2022, &mint_data(&[hooked(Pubkey::default())])).unwrap(), none);
        let f = mint_facts(&TOKEN_2022, &mint_data(&[pausable(1), other, hooked(hook)])).unwrap();
        assert_eq!(f, MintFacts { paused: true, hook_program: Some(hook) });
        // Not a mint: a token account, another program's account, a cut-off account.
        let mut account = mint_data(&[]);
        account[165] = 2;
        assert!(mint_facts(&TOKEN_2022, &account).is_err());
        assert!(mint_facts(&SYSTEM, &mint_data(&[])).is_err());
        assert!(mint_facts(&TOKEN, &mint_data(&[])).is_err());
        let mut cut = mint_data(&[hooked(hook)]);
        cut.truncate(200);
        assert!(mint_facts(&TOKEN_2022, &cut).is_err());
    }

    #[test]
    fn hook_accounts_are_worked_out_from_the_hook_list() {
        let l = legs();
        let (h, hook, fixed) = (Pubkey::new_unique(), Pubkey::new_unique(), Pubkey::new_unique());
        let (c, mint) = (card(1), l.mints[0]);
        let (from, to) = (ata(&c, &mint, &TOKEN_2022), ata(&h, &mint, &TOKEN_2022));
        let list = |entries: &[(u8, Vec<u8>, bool)]| {
            let mut v = vec![105, 37, 101, 197, 75, 251, 102, 26];
            v.extend_from_slice(&(4 + 35 * entries.len() as u32).to_le_bytes());
            v.extend_from_slice(&(entries.len() as u32).to_le_bytes());
            for (kind, config, writable) in entries {
                let mut cfg = config.clone();
                cfg.resize(32, 0);
                v.push(*kind);
                v.extend_from_slice(&cfg);
                v.extend_from_slice(&[0, *writable as u8]);
            }
            v
        };
        let tail = [AccountMeta::new_readonly(hook, false), AccountMeta::new_readonly(hook_list_address(&mint, &hook), false)];
        // An empty list still needs the hook program and the list account.
        assert_eq!(hook_metas(&mint, &hook, &list(&[]), &from, &to, &c).unwrap(), tail.to_vec());
        // A fixed address (either token program, as in the program's tests), a
        // writable account derived from fixed bytes and the destination's address under
        // the hook program, and one derived under another program on the list.
        let literal = [&[1u8, 5][..], b"state", &[3, 2]].concat();
        let external = [&[3u8, 1][..], &[3, 3]].concat();
        let got = hook_metas(
            &mint,
            &hook,
            &list(&[(0, TOKEN.to_bytes().to_vec(), false), (0, fixed.to_bytes().to_vec(), false), (1, literal, true), (0x80 | 6, external, false)]),
            &from,
            &to,
            &c,
        )
        .unwrap();
        let state = Pubkey::find_program_address(&[b"state", to.as_ref()], &hook).0;
        let ext = Pubkey::find_program_address(&[mint.as_ref(), c.as_ref()], &fixed).0;
        let mut want = vec![AccountMeta::new_readonly(TOKEN, false), AccountMeta::new_readonly(fixed, false), AccountMeta::new(state, false), AccountMeta::new_readonly(ext, false)];
        want.extend(tail.clone());
        assert_eq!(got, want);
        // Entries that need the amount or other accounts' data, or are unknown, are
        // refused, not guessed.
        assert!(hook_metas(&mint, &hook, &list(&[(1, vec![2, 8, 8], false)]), &from, &to, &c).unwrap_err().contains("amount"));
        assert!(hook_metas(&mint, &hook, &list(&[(1, vec![4, 0, 0, 32], false)]), &from, &to, &c).unwrap_err().contains("data"));
        assert!(hook_metas(&mint, &hook, &list(&[(2, vec![1], false)]), &from, &to, &c).is_err());
        assert!(hook_metas(&mint, &hook, &list(&[(0x80 | 9, vec![], false)]), &from, &to, &c).is_err());
        assert!(hook_metas(&mint, &hook, &[0u8; 20], &from, &to, &c).is_err());
        let mut cut = list(&[(0, fixed.to_bytes().to_vec(), false)]);
        cut.pop();
        assert!(hook_metas(&mint, &hook, &cut, &from, &to, &c).is_err());
        // In a withdrawal they follow the Token-2022 program, each once, none a signer,
        // a hook that lists the card or the holder included.
        let mut metas = got.clone();
        metas.extend([AccountMeta::new(c, true), AccountMeta::new_readonly(h, true), AccountMeta::new(fixed, false)]);
        let ix = withdraw_ix(&h, 1, &l, 10_000, 0, &metas);
        let extras = &ix.accounts[5 + 18 + 1..];
        assert_eq!(ix.accounts[5 + 18].pubkey, TOKEN_2022);
        assert_eq!(extras.len(), 8);
        assert!(extras.iter().all(|m| !m.is_signer));
        assert!(extras[1].pubkey == fixed && extras[1].is_writable);
        assert_eq!(ix.accounts.iter().filter(|m| m.is_signer).count(), 1);
        let ix = sweep_ix_with(&h, 1, &mint, &TOKEN_2022, &got);
        assert_eq!(ix.accounts.len(), 8 + 1 + 6);
    }

    #[test]
    fn an_order_decodes_and_sizes_its_fills_like_the_program() {
        use anchor_lang::AccountSerialize;
        let (h, b) = (Pubkey::new_unique(), Pubkey::new_unique());
        let o = sharp_card::Order {
            card: card(12),
            holder: h,
            buyer: b,
            lamports: [100, 0, 3, 4, 5, 6],
            min_out: [7, 8, 9, 10, 11, 12],
            expires_at: -13,
            fee_per_leg: 14,
            bump: 255,
        };
        let mut d = vec![];
        o.try_serialize(&mut d).unwrap();
        assert_eq!(d.len(), 217);
        let v = decode_order(&d).unwrap();
        assert_eq!((v.card, v.holder, v.buyer), (card(12), h, b));
        assert_eq!((v.lamports, v.min_out, v.expires_at, v.fee_per_leg), (o.lamports, o.min_out, -13, 14));
        // Same length as a card, so only the discriminator keeps them apart.
        assert!(decode_card(&d).is_err());
        assert!(decode_order(&d[..216]).is_err());
        let mut other = d.clone();
        other[0] ^= 1;
        assert!(decode_order(&other).is_err());
        // Whole leg, part of it (rounded up), more waiting than ordered, nothing left.
        assert_eq!(v.fill(0, 100), Some((100, 7)));
        assert_eq!(v.fill(0, 50), Some((50, 4)));
        assert_eq!(v.fill(0, 500), Some((100, 7)));
        assert_eq!(v.fill(0, 0), None);
        assert_eq!(v.fill(1, 100), None);
        assert_ne!(order(12, &h), order(12, &b));
        assert_ne!(order(12, &h), order(13, &h));
    }

    #[test]
    fn a_sell_order_decodes_and_sizes_its_sales_like_the_program() {
        use anchor_lang::AccountSerialize;
        let (h, b) = (Pubkey::new_unique(), Pubkey::new_unique());
        let o = sharp_card::SellOrder {
            card: card(12),
            holder: h,
            buyer: b,
            tokens: [100, 0, 3, 4, 5, 6],
            min_sol: [7, 8, 9, 10, 11, 12],
            expires_at: -13,
            fee_per_leg: 14,
            bump: 255,
        };
        let mut d = vec![];
        o.try_serialize(&mut d).unwrap();
        assert_eq!(d.len(), 217);
        let v = decode_sell_order(&d).unwrap();
        assert_eq!((v.card, v.holder, v.buyer), (card(12), h, b));
        assert_eq!((v.tokens, v.min_sol, v.expires_at, v.fee_per_leg), (o.tokens, o.min_sol, -13, 14));
        // A card and a buy order are the same length.
        assert!(decode_card(&d).is_err() && decode_order(&d).is_err());
        assert!(decode_sell_order(&d[..216]).is_err());
        let mut buy = d.clone();
        buy[..8].copy_from_slice(<sharp_card::Order as anchor_lang::Discriminator>::DISCRIMINATOR);
        assert!(decode_order(&buy).is_ok() && decode_sell_order(&buy).is_err());
        // All of it, less held than ordered (rounded up), more held, none held, not ordered.
        assert_eq!(v.sale(0, 100), Some((100, 7)));
        assert_eq!(v.sale(0, 50), Some((50, 4)));
        assert_eq!(v.sale(0, 500), Some((100, 7)));
        assert_eq!(v.sale(0, 0), None);
        assert_eq!(v.sale(1, 100), None);
        assert_ne!(sell_order(12, &h), sell_order(12, &b));
        assert_ne!(sell_order(12, &h), sell_order(13, &h));
        assert_ne!(sell_order(12, &h), order(12, &h));
    }

    #[test]
    fn sell_instructions_name_the_accounts_interface_md_lists() {
        use anchor_lang::Discriminator;
        let l = legs();
        let (h, b, c) = (Pubkey::new_unique(), Pubkey::new_unique(), card(7));
        let list = |ix: &Instruction| ix.accounts.iter().map(|m| (m.pubkey, m.is_signer, m.is_writable)).collect::<Vec<_>>();
        let (nft, o) = (nft_token(&h, 7), sell_order(7, &h));
        let leg = |i: usize| ata(&c, &l.mints[i], &l.programs[i]);

        let ix = place_sell_order_ix(&h, 7, &b, &l, [1, 2, 3, 4, 5, 6], [7; 6], [8; 6], 9, 10);
        let mut want = vec![(h, true, true), (c, false, false), (nft, false, false), (config(), false, false), (o, false, true), (SYSTEM, false, false)];
        want.extend((0..LEGS).map(|i| (leg(i), false, false)));
        assert_eq!(list(&ix), want);
        let mut data = sharp_card::instruction::PlaceSellOrder::DISCRIMINATOR.to_vec();
        data.extend(b.to_bytes());
        for n in [1, 2, 3, 4, 5, 6, 7, 7, 7, 7, 7, 7, 8, 8, 8, 8, 8, 8, 9, 10u64] {
            data.extend(n.to_le_bytes());
        }
        assert_eq!((ix.data.len(), &ix.data), (200, &data));

        let usdc: Pubkey = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".parse().unwrap();
        let r = Route { accounts: vec![AccountMeta::new(c, false)], data: vec![5, 6], lookup_tables: vec![], between: vec![(usdc, TOKEN)], in_amount: 1, quoted_out: 1, slippage_bps: 0 };
        let ixs = sell_leg_ixs(&b, &h, 7, 2, 11, &l, &JUPITER, &r);
        assert_eq!(ixs.len(), 3);
        assert_eq!(ixs[0], create_ata_ix(&b, &c, &usdc, &TOKEN));
        assert_eq!(
            list(&ixs[1]),
            vec![
                (b, true, true),
                (o, false, true),
                (h, false, true),
                (c, false, true),
                (nft, false, false),
                (config(), false, false),
                (WSOL_MINT, false, false),
                (ata(&c, &WSOL_MINT, &TOKEN), false, true),
                (leg(2), false, true),
                (TOKEN, false, false),
                (ATA_PROGRAM, false, false),
                (SYSTEM, false, false),
                (JUPITER, false, false),
                (c, false, true),
            ]
        );
        assert_eq!(ixs[1].data, [sharp_card::instruction::SellLeg::DISCRIMINATOR, &[2], &11u64.to_le_bytes(), &2u32.to_le_bytes(), &[5, 6]].concat());
        assert_eq!(
            list(&ixs[2]),
            vec![(b, true, true), (o, false, false), (c, false, false), (nft, false, false), (config(), false, false), (ata(&c, &usdc, &TOKEN), false, true), (TOKEN, false, false)]
        );
        assert_eq!(ixs[2].data, sharp_card::instruction::TidySell::DISCRIMINATOR);

        let ix = close_sell_order_ix(&b, &h, 7);
        assert_eq!(list(&ix), vec![(b, true, false), (o, false, true), (h, false, true)]);
        assert_eq!(ix.data, sharp_card::instruction::CloseSellOrder::DISCRIMINATOR);
    }

    fn sell_fixture(leg: usize) -> String {
        let name = if leg == SHARP_LEG { "sell_sharp".to_string() } else { format!("sell{leg}") };
        std::fs::read_to_string(format!("{}/tests/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    /// Six answers Jupiter's live API gave for sales by card 1, one per leg (the real
    /// SHARP among them), saved as they came. Each passes, and is refused once one of the
    /// fixed accounts is another, or it is read as a purchase, or for another card or leg.
    #[test]
    fn saved_live_sale_answers_pass_every_check() {
        let mut l = legs();
        l.mints[SHARP_LEG] = "96GQHCU6vBhgqzpv3ceYH1rdGMQFmJg6KwdSBimKgTWb".parse().unwrap();
        let (h, b) = (Pubkey::new_unique(), Pubkey::new_unique());
        for leg in 0..LEGS {
            let json = sell_fixture(leg);
            let r = sell_route_from_jupiter(&json, 1, leg, &l).unwrap_or_else(|e| panic!("leg {leg}: {e}"));
            let v: serde_json::Value = serde_json::from_str(&json).unwrap();
            let (q, second) = (quote_from_json(&v["quote"]).unwrap(), quote_from_json(&v["second_quote"]).unwrap());
            assert_eq!((r.in_amount, r.quoted_out, r.slippage_bps), (q.in_amount, q.out_amount, 100));
            let ask = jupiter_ask_sell(1, leg, &l);
            assert_eq!((q.input_mint, q.output_mint), (ask.input_mint, ask.output_mint));
            assert_eq!((r.accounts[1].pubkey, r.accounts[3].pubkey), (ask.user_public_key, ask.destination_token_account));
            let lim = QuoteLimits::default();
            let floor = min_out_floor(q.out_amount, second.out_amount, lim.max_slippage_bps);
            check_sell_quotes(&r, &second, leg, &l, q.in_amount, floor, &lim).unwrap();
            assert!(check_sell_quotes(&r, &second, leg, &l, q.in_amount, floor - 1, &lim).unwrap_err().contains("below"));
            assert!(check_sell_quotes(&r, &second, leg, &l, q.in_amount + 1, floor, &lim).unwrap_err().contains("raw tokens"));
            // The quote of a purchase does not stand in for one of a sale, or the reverse.
            assert!(check_quotes(&r, &second, leg, &l, q.in_amount, floor, &lim).unwrap_err().contains("another pair"));
            assert!(sell_route_from_jupiter(&json, 1, (leg + 1) % LEGS, &l).is_err());
            assert!(sell_route_from_jupiter(&json, 2, leg, &l).is_err());
            assert!(route_from_jupiter(&json, 1, leg, &l).is_err());
            for (i, why) in [(0, "token program"), (1, "signer"), (2, "sell from"), (3, "pay into"), (4, "pay into"), (5, "output mint"), (6, "platform fee"), (7, "event"), (8, "event")] {
                let mut w = v.clone();
                w["swapInstruction"]["accounts"][i]["pubkey"] = h.to_string().into();
                let e = sell_route_from_jupiter(&w.to_string(), 1, leg, &l).unwrap_err();
                assert!(e.contains(why), "leg {leg}, account {i}: {e}");
            }
            let table = (Pubkey::new_unique(), r.accounts[9..].iter().map(|m| m.pubkey).collect::<Vec<_>>());
            let mut all = budget_ixs(1_000_000, 1_000);
            all.extend(sell_leg_ixs(&b, &h, 1, leg, 1, &l, &JUPITER, &r));
            let tx = unsigned_tx(&b, &all, [1; 32], &[table]).unwrap();
            println!("live sale answer, leg {leg}: route of {} accounts, {} in-between tokens, transaction names {} accounts, {} bytes", r.accounts.len(), r.between.len(), tx.accounts, tx.bytes.len());
        }
        // A purchase answer is not read as a sale.
        assert!(sell_route_from_jupiter(&fixture(0), 1, 0, &l).is_err());
    }

    #[test]
    fn decoders_match_the_program_layout() {
        use anchor_lang::AccountSerialize;
        let l = legs();
        let c = sharp_card::Card {
            number: 12,
            nft_mint: nft_mint(12),
            bump: 250,
            amounts: [1, 2, 3, 4, 5, 6],
            pending: [7, 8, 9, 10, 11, 12],
            spent: [13, 14, 15, 16, 17, 18],
            paid_in: 19,
            refunded: 20,
            created_at: -21,
        };
        let mut d = vec![];
        c.try_serialize(&mut d).unwrap();
        let v = decode_card(&d).unwrap();
        assert_eq!((v.number, v.nft_mint, v.amounts, v.pending, v.spent), (12, nft_mint(12), c.amounts, c.pending, c.spent));
        assert_eq!((v.paid_in, v.refunded, v.created_at), (19, 20, -21));
        assert_eq!(d.len(), 217);
        assert_eq!(display_number(12), "No. 0012");
        assert_eq!(nft_name(12), ("SHARP Vault Card No. 0012".to_string(), "SHARPCARD"));
        assert_eq!(display_number(123_456), "No. 123456");
        let cfg = sharp_card::Config {
            bump: 1,
            mints: l.mints,
            token_programs: l.programs,
            collection_mint: collection_mint(),
            next_number: 33,
            open_cards: 4,
            base_uri: "https://cards.example/c/".into(),
        };
        let mut d = vec![];
        cfg.try_serialize(&mut d).unwrap();
        let v = decode_config(&d).unwrap();
        assert_eq!((v.legs, v.collection_mint, v.next_number, v.open_cards), (l, collection_mint(), 33, 4));
        assert_eq!(v.base_uri, "https://cards.example/c/");
        assert!(decode_card(&d).is_err());
    }

    /// The numbers INTERFACE.md prints: discriminators and account counts.
    #[test]
    fn interface_numbers() {
        use anchor_lang::Discriminator;
        let l = legs();
        let (h, r) = (Pubkey::new_unique(), Pubkey::new_unique());
        let hex = |d: &[u8]| d.iter().map(|b| format!("{b:02x}")).collect::<String>();
        println!("transfer_card {}", hex(sharp_card::instruction::TransferCard::DISCRIMINATOR));
        println!("check_card {}", hex(sharp_card::instruction::CheckCard::DISCRIMINATOR));
        println!("close_card {}", hex(sharp_card::instruction::CloseCard::DISCRIMINATOR));
        println!("top_up {}", hex(sharp_card::instruction::TopUp::DISCRIMINATOR));
        let t = transfer_card_ix(&h, &r, 1, &l, [0; 6], 0);
        assert_eq!((t.accounts.len(), t.data.len()), (19, 8 + 48 + 8));
        assert_eq!(t.accounts[12].pubkey, INSTRUCTIONS_SYSVAR);
        assert_eq!(t.accounts[3].pubkey, nft_token(&h, 1));
        assert_eq!(t.accounts[6].pubkey, nft_token(&r, 1));
        assert_eq!(top_up_ix(&h, 1, 5).accounts.len(), 5);
        assert_eq!(top_up_ix(&h, 1, 5).accounts[3].pubkey, config());
        assert_eq!(close_card_ix(&h, 1, &l, true).data.len(), 9);
        println!("place_sell_order {}", hex(sharp_card::instruction::PlaceSellOrder::DISCRIMINATOR));
        println!("sell_leg {}", hex(sharp_card::instruction::SellLeg::DISCRIMINATOR));
        println!("tidy_sell {}", hex(sharp_card::instruction::TidySell::DISCRIMINATOR));
        println!("close_sell_order {}", hex(sharp_card::instruction::CloseSellOrder::DISCRIMINATOR));
        println!("SellOrder {}", hex(sharp_card::SellOrder::DISCRIMINATOR));
        println!("SellOrderPlaced {}", hex(sharp_card::SellOrderPlaced::DISCRIMINATOR));
        println!("LegSold {}", hex(sharp_card::LegSold::DISCRIMINATOR));
        assert_eq!((sharp_card::CardError::NotHeld as u32, sharp_card::CardError::WrongSale as u32), (32, 33));
        println!("deposit_sharp {}", hex(sharp_card::instruction::DepositSharp::DISCRIMINATOR));
        let d = deposit_sharp_ix(&h, 1, &l, 7);
        assert_eq!((d.accounts.len(), d.data.len()), (8, 8 + 8));
        assert_eq!(d.data[8..], 7u64.to_le_bytes());
        assert_eq!(
            d.accounts.iter().map(|m| (m.pubkey, m.is_signer, m.is_writable)).collect::<Vec<_>>(),
            vec![
                (h, true, false),
                (card(1), false, true),
                (nft_token(&h, 1), false, false),
                (config(), false, false),
                (l.mints[SHARP_LEG], false, false),
                (ata(&h, &l.mints[SHARP_LEG], &TOKEN), false, true),
                (ata(&card(1), &l.mints[SHARP_LEG], &TOKEN), false, true),
                (TOKEN, false, false),
            ]
        );
        let ixs = deposit_sharp_ixs(&h, 1, &l, 7);
        assert_eq!((ixs.len(), ixs[0].program_id, ixs[0].accounts[1].pubkey), (2, ATA_PROGRAM, d.accounts[6].pubkey));
        assert_eq!(ixs[1], d);
        assert_eq!(sharp_card::CardError::NotYourTokens as u32, 25);
        let c = check_card_ix(1, &l, [0; 6], 0);
        assert_eq!((c.accounts.len(), c.data.len()), (8, 8 + 32 + 48 + 8));
        assert_eq!(c.data[8..40], nft_mint(1).to_bytes());
    }

    /// Prints the wire size of every transaction a holder signs, with and without a
    /// lookup table of the common addresses. Run with `--nocapture` to see them.
    #[test]
    fn transaction_sizes() {
        let l = legs();
        let h = Pubkey::new_unique();
        let buyer = Pubkey::new_unique();
        let table = (Pubkey::new_unique(), common_addresses(&l));
        let size_for = |name: &str, payer: &Pubkey, others: &[Pubkey], ixs: Vec<Instruction>, extra_tables: &[(Pubkey, Vec<Pubkey>)]| -> (usize, usize) {
            let mut all = budget_ixs(400_000, 1_000);
            all.extend(ixs);
            let plain = unsigned_tx_for(payer, others, &all, [1; 32], &[]).map(|t| t.bytes.len()).unwrap_or(usize::MAX);
            let mut tables = vec![table.clone()];
            tables.extend_from_slice(extra_tables);
            let tx = unsigned_tx_for(payer, others, &all, [1; 32], &tables).unwrap();
            let with = tx.bytes.len();
            let plain_text = if plain == usize::MAX { "over the account limit".to_string() } else { format!("{plain} bytes") };
            println!("{name}: {plain_text}, {with} with the common lookup table (limit {MAX_TX_BYTES}), {} accounts", tx.accounts);
            (plain, with)
        };
        let size = |name: &str, ixs: Vec<Instruction>, extra_tables: &[(Pubkey, Vec<Pubkey>)]| size_for(name, &h, &[], ixs, extra_tables);
        let (plain, with) = size("create_card", vec![create_card_ix(&h, 1, 1_000_000_000)], &[]);
        assert!(plain <= MAX_TX_BYTES && with < plain);
        assert!(size("top_up", vec![top_up_ix(&h, 1, 1_000_000_000)], &[]).0 <= MAX_TX_BYTES);
        let (plain, with) = size("deposit_sharp (the card's SHARP account exists)", vec![deposit_sharp_ix(&h, 1, &l, 1_000_000)], &[]);
        assert!(plain <= MAX_TX_BYTES && with < plain);
        let (plain, with) = size("create the card's SHARP account + deposit_sharp", deposit_sharp_ixs(&h, 1, &l, 1_000_000), &[]);
        assert!(plain <= MAX_TX_BYTES && with < plain);
        let (plain, with) = size_for("payment + transfer_card", &buyer, &[h], vec![pay_ix(&buyer, &h, 1), transfer_card_ix(&h, &buyer, 1, &l, [1; 6], 0)], &[]);
        assert!(plain <= MAX_TX_BYTES && with <= MAX_TX_BYTES);
        let (plain, with) = size("withdraw (holder's six accounts exist)", vec![withdraw_ix(&h, 1, &l, 2_500, 0, &[])], &[]);
        assert!(plain <= MAX_TX_BYTES && with <= MAX_TX_BYTES);
        let mut ixs = wallet_ata_ixs(&h, &l, 0);
        ixs.push(withdraw_ix(&h, 1, &l, 2_500, 0, &[]));
        let (plain, with) = size("withdraw + create the holder's six accounts", ixs, &[]);
        assert!(plain <= MAX_TX_BYTES && with <= MAX_TX_BYTES);
        let (plain, with) = size("withdraw 100% + close", withdraw_all_and_close_ixs(&h, 1, &l, true, &[]), &[]);
        assert!(plain <= MAX_TX_BYTES && with <= MAX_TX_BYTES);
        let mut ixs = wallet_ata_ixs(&h, &l, 0);
        ixs.extend(withdraw_all_and_close_ixs(&h, 1, &l, true, &[]));
        let (_, with) = size("create six accounts + withdraw 100% + close", ixs, &[]);
        assert!(with <= MAX_TX_BYTES);
        let sell = place_sell_order_ix(&h, 1, &buyer, &l, [1; 6], [1; 6], [1; 6], 1, 1);
        let (plain, _) = size("place_sell_order", vec![sell.clone()], &[]);
        assert!(plain <= MAX_TX_BYTES);
        let (plain, _) = size("close_sell_order + place_sell_order", vec![close_sell_order_ix(&h, &h, 1), sell], &[]);
        assert!(plain <= MAX_TX_BYTES);
        size("close_sell_order", vec![close_sell_order_ix(&h, &h, 1)], &[]);
        // A swap whose route names 20 or 40 pool accounts, all of them in the route's
        // own lookup table (as Jupiter's answers arrange it), and with none in a table.
        for n in [20usize, 40] {
            let r = route_from_jupiter(&jupiter_json(1, 0, &l, n, |_| {}), 1, 0, &l).unwrap();
            let route_table = (r.lookup_tables[0], r.accounts[9..].iter().map(|m| m.pubkey).collect::<Vec<_>>());
            let ixs = swap_leg_ixs(&h, 1, 0, &l, 160_000_000, 1, &JUPITER, &r);
            size(&format!("swap_leg, route of {} accounts, route not in a table", n + 9), ixs.clone(), &[]);
            let (_, with) = size(&format!("swap_leg, route of {} accounts, route in its own table", n + 9), ixs, &[route_table]);
            assert!(with <= MAX_TX_BYTES);
        }
    }
}
