//! SHARP vault cards.
//!
//! A card is an NFT with its own set of token accounts. A person pays SOL into a card.
//! 16% of each pay-in is set aside for each of five stock tokens and the rest (20%) for
//! the SHARP coin. The card holds exactly what its own SOL bought. There is no shared
//! pot and no share price. Whoever holds the NFT controls the card.
//!
//! The NFT is locked in its holder's wallet from the moment it is made: the config
//! address is the token delegate and the token account is frozen (Metaplex
//! FreezeDelegatedAccount). It still shows in the wallet, but no wallet, marketplace or
//! other program can move, list or burn it. A card changes hands only through
//! `transfer_card`, which checks what the card holds at that moment.
//!
//! - `initialize` (once, signed by the program's upgrade authority) fixes the six
//!   mints and the metadata base address and creates the collection. Nothing in the
//!   config can be changed afterwards; only the card counter moves.
//! - `create_card` mints the next numbered NFT to the payer and records the pay-in.
//! - `top_up` adds SOL to an existing card, same split.
//! - `deposit_sharp` (the NFT holder signs) moves SHARP the holder already owns from
//!   the holder's own token account into the card's SHARP account. A plain token
//!   transfer: no swap, no SOL, no split. Only the configured SHARP mint is accepted.
//! - `swap_leg` (the NFT holder signs) swaps part of one leg's waiting SOL through ONE
//!   CPI into the whitelisted swap program. Only the card's own address signs inside
//!   that CPI. Afterwards the program checks results, not instructions: at most the
//!   stated SOL left the card, the output landed in the card's own account for that
//!   leg, and every other token account of the card that the swap could reach is
//!   unchanged and still the card's alone.
//! - `place_order` (holder) lets one named buyer do those swaps for the holder: it
//!   writes down, per leg, the waiting SOL and the least tokens it must bring, and an
//!   expiry at most a day away. It goes in the same transaction as the pay-in.
//! - `fill_leg` (the named buyer) swaps one whole leg of an order, once, with the same
//!   checks as `swap_leg` and the holder's own minimum. The tokens can only land in the
//!   card. An order works only while its placer holds the card, and for at most a day.
//!   If the card leaves and comes back within that time, it works again; closing it
//!   ends it for good. The buyer picks the route, so the holder's protection is the
//!   signed minimum and the checks here: anything above the minimum a hostile buyer
//!   can keep.
//! - `tidy` (the named buyer) closes an EMPTY in-between account of the card, under the
//!   same conditions as a fill.
//! - `close_order` (its holder at any time, anyone once it is filled or expired) closes
//!   the order; everything in it goes to the holder.
//! - `place_sell_order` (holder) is the same thing the other way round: it writes down,
//!   per leg, how many tokens one named buyer may sell for the holder and the least SOL
//!   they must bring, with an expiry at most a day away. Nothing moves yet.
//! - `sell_leg` (the named buyer) sells one leg of a sell order, once, through ONE CPI
//!   into the same whitelisted swap program, with the same checks around it. At most the
//!   ordered tokens leave that leg's account and the SOL the sale brought goes straight
//!   to the holder's wallet in the same instruction, never to the buyer and never into
//!   the card's waiting SOL. It works only while the placer holds the card. What is not
//!   sold stays in the card. As with a fill, anything above the signed minimum a hostile
//!   buyer can keep.
//! - `tidy_sell` and `close_sell_order` are `tidy` and `close_order` for a sell order.
//! - `withdraw` (holder) moves a share, in basis points, of every holding and of the
//!   waiting SOL to the holder. Rounded down, so rounding stays in the card.
//! - `transfer_card` (holder and recipient both sign) moves the NFT to the recipient
//!   and locks it there. It fails unless the card holds at least the amounts the
//!   recipient asked for, read from the token accounts themselves, and it fails if a
//!   leg account that holds tokens is frozen.
//! - `close_card` (holder) closes an emptied card, burns the NFT and gives back the rent
//!   and any waiting SOL to the holder. With `burn_nft = false` it leaves the NFT
//!   alone and makes no call to Metaplex.
//! - `sweep` (holder) empties and closes a card-owned token account that is not one of
//!   the six leg accounts (an in-between account a swap route needed, or a stray one).
//! - `sync` (anyone) copies the six token balances into the card account, for display.
//!   It moves nothing.
//! - `check_card` (anyone) fails unless the card is the one for the stated NFT mint,
//!   holds at least the stated amounts and has no frozen leg account with tokens in it.
//!
//! There is no fee, no admin withdrawal, no pause and no setter. The only standing
//! power is the program upgrade authority, which can replace this whole program until
//! it is given up.

use anchor_lang::prelude::*;
use anchor_lang::compat::solana_instructions_sysvar as ix_sysvar;
use anchor_lang::solana_program::{
    instruction::{AccountMeta, Instruction},
    program::{invoke, invoke_signed},
};
use anchor_spl::associated_token::{self, get_associated_token_address_with_program_id, AssociatedToken};
use anchor_spl::token::{self, Token};
use anchor_spl::token_interface::{Mint, TokenAccount};

declare_id!("GArX3Y4sU1g5iyBiNXsAC9hUYCDaMn7ZPUTRYSqzAWLG");

/// security.txt (https://github.com/neodyme-labs/solana-security-txt format), embedded
/// by hand so the build needs no extra crate.
#[cfg(not(feature = "no-entrypoint"))]
#[cfg_attr(target_os = "solana", link_section = ".security.txt")]
#[allow(dead_code)]
#[no_mangle]
pub static security_txt: &str = concat!(
    "=======BEGIN SECURITY.TXT V1=======\0",
    "name\0SHARP card\0",
    "project_url\0https://investwithmeh.io\0",
    "contacts\0link:https://github.com/jlgas2023-maker/sharp-card/blob/main/SECURITY.md\0",
    "policy\0https://github.com/jlgas2023-maker/sharp-card/blob/main/SECURITY.md\0",
    "source_code\0https://github.com/jlgas2023-maker/sharp-card\0",
    "=======END SECURITY.TXT V1=======\0"
);

/// Five stock legs, then SHARP.
pub const LEGS: usize = 6;
pub const SHARP_LEG: usize = 5;
/// Each stock leg gets 16% of a pay-in. SHARP gets what is left (20% plus rounding).
pub const STOCK_BPS: u64 = 1_600;
pub const BPS: u64 = 10_000;
/// Smallest pay-in: 0.01 SOL.
pub const MIN_PAY_IN: u64 = 10_000_000;
pub const MAX_URI_LEN: usize = 128;
pub const SHARP_DECIMALS: u8 = 6;

pub const CONFIG_SEED: &[u8] = b"config";
pub const COLLECTION_SEED: &[u8] = b"collection";
pub const CARD_SEED: &[u8] = b"card";
pub const NFT_SEED: &[u8] = b"nft";
pub const ORDER_SEED: &[u8] = b"order";
pub const SELL_SEED: &[u8] = b"sell";
/// An order, to buy or to sell, lives at most this long.
pub const MAX_ORDER_SECS: i64 = 86_400;

/// The same name and symbol the metadata JSON carries, so a wallet shows one name
/// whichever it reads.
pub const NAME_PREFIX: &str = "SHARP Vault Card No. ";
/// Used only for card numbers too long for [`NAME_PREFIX`] (100 billion and up).
pub const NAME_PREFIX_SHORT: &str = "SHARP Card ";
pub const COLLECTION_NAME: &str = "SHARP Vault Cards";
pub const SYMBOL: &str = "SHARPCARD";
/// Metaplex Token Metadata's limits, in bytes.
pub const MAX_NAME_LEN: usize = 32;
pub const MAX_SYMBOL_LEN: usize = 10;
const _: () = assert!(SYMBOL.len() <= MAX_SYMBOL_LEN && COLLECTION_NAME.len() <= MAX_NAME_LEN);
// The short form fits every u64 (20 digits).
const _: () = assert!(NAME_PREFIX_SHORT.len() + 20 <= MAX_NAME_LEN);

/// The NFT's on-chain name: "SHARP Vault Card No. 0001", the number padded to four
/// digits. That fits Metaplex's 32 bytes up to card 99,999,999,999. From there on
/// the name is "SHARP Card <number>", which fits any number, so `create_card` can
/// never fail on the name's length.
pub fn card_name(number: u64) -> String {
    let name = format!("{NAME_PREFIX}{number:04}");
    if name.len() <= MAX_NAME_LEN {
        name
    } else {
        format!("{NAME_PREFIX_SHORT}{number}")
    }
}

pub const WSOL_MINT: Pubkey = pubkey!("So11111111111111111111111111111111111111112");
pub const METAPLEX_ID: Pubkey = pubkey!("metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s");
const TOKEN_ACCOUNT_LEN: usize = 165;

/// The only program `swap_leg` may CPI into: Jupiter v6.
#[cfg(not(feature = "test-swap"))]
pub const SWAP_PROGRAM_ID: Pubkey = pubkey!("JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4");
/// Test builds only: the local test swap program. Never deploy a `test-swap` build.
#[cfg(feature = "test-swap")]
pub const SWAP_PROGRAM_ID: Pubkey = pubkey!("EJ7sz5Jgr7xs6bAPPeExrQeydiXQKevZrnYmHqNc5EmE");

// Metaplex Token Metadata instruction numbers.
const TM_CREATE_METADATA_V3: u8 = 33;
const TM_CREATE_MASTER_EDITION_V3: u8 = 17;
const TM_VERIFY_SIZED_COLLECTION_ITEM: u8 = 30;
const TM_BURN_NFT: u8 = 29;
const TM_FREEZE_DELEGATED_ACCOUNT: u8 = 26;
const TM_THAW_DELEGATED_ACCOUNT: u8 = 27;

#[program]
pub mod sharp_card {
    use super::*;

    /// Once. Remaining accounts: the five stock mints, then the SHARP mint.
    pub fn initialize<'info>(ctx: Context<'info, Initialize<'info>>, base_uri: String) -> Result<()> {
        require!(!base_uri.is_empty() && base_uri.len() <= MAX_URI_LEN, CardError::BadUri);
        let rem = ctx.remaining_accounts;
        require!(rem.len() == LEGS, CardError::BadAccounts);
        let mut mints = [Pubkey::default(); LEGS];
        let mut programs = [Pubkey::default(); LEGS];
        for i in 0..LEGS {
            let info = &rem[i];
            let owner = *info.owner;
            require!(owner == token::ID || owner == anchor_spl::token_2022::ID, CardError::BadMint);
            let m = {
                let d = info.try_borrow_data()?;
                Mint::try_deserialize(&mut &d[..]).map_err(|_| error!(CardError::BadMint))?
            };
            for j in 0..i {
                require!(mints[j] != info.key(), CardError::BadMint);
            }
            require!(info.key() != WSOL_MINT, CardError::BadMint);
            if i == SHARP_LEG {
                // SHARP: a plain SPL token, 6 decimals, already final (nobody can mint
                // more or freeze an account).
                require!(
                    owner == token::ID
                        && m.decimals == SHARP_DECIMALS
                        && Option::<Pubkey>::from(m.mint_authority).is_none()
                        && Option::<Pubkey>::from(m.freeze_authority).is_none(),
                    CardError::SharpNotFinal
                );
            }
            mints[i] = info.key();
            programs[i] = owner;
        }
        let bump = ctx.bumps.config;
        {
            let c = &mut ctx.accounts.config;
            c.bump = bump;
            c.mints = mints;
            c.token_programs = programs;
            c.collection_mint = ctx.accounts.collection_mint.key();
            c.next_number = 1;
            c.open_cards = 0;
            c.base_uri = base_uri.clone();
        }

        // The collection NFT. The config address is its authority and keeps the token.
        let seeds: &[&[u8]] = &[CONFIG_SEED, &[bump]];
        token::mint_to(
            CpiContext::new_with_signer(
                token::ID,
                token::MintTo {
                    mint: ctx.accounts.collection_mint.to_account_info(),
                    to: ctx.accounts.collection_token.to_account_info(),
                    authority: ctx.accounts.config.to_account_info(),
                },
                &[seeds],
            ),
            1,
        )?;
        let config_ai = ctx.accounts.config.to_account_info();
        let payer = ctx.accounts.authority.to_account_info();
        tm_create_nft(
            &ctx.accounts.collection_metadata,
            &ctx.accounts.collection_edition,
            &ctx.accounts.collection_mint.to_account_info(),
            &config_ai,
            &payer,
            &ctx.accounts.token_program.to_account_info(),
            &ctx.accounts.system_program.to_account_info(),
            &ctx.accounts.metadata_program,
            COLLECTION_NAME,
            &format!("{base_uri}collection"),
            None,
            seeds,
        )?;
        Ok(())
    }

    /// Mint the next card to the payer and record a first pay-in of `lamports`.
    pub fn create_card(ctx: Context<CreateCard>, lamports: u64) -> Result<()> {
        let number = ctx.accounts.config.next_number;
        let cfg_bump = ctx.accounts.config.bump;
        let seeds: &[&[u8]] = &[CONFIG_SEED, &[cfg_bump]];
        {
            let card = &mut ctx.accounts.card;
            card.number = number;
            card.nft_mint = ctx.accounts.nft_mint.key();
            card.bump = ctx.bumps.card;
            card.created_at = Clock::get()?.unix_timestamp;
        }
        pay_in(
            &ctx.accounts.holder,
            &mut ctx.accounts.card,
            &ctx.accounts.system_program,
            lamports,
        )?;

        token::mint_to(
            CpiContext::new_with_signer(
                token::ID,
                token::MintTo {
                    mint: ctx.accounts.nft_mint.to_account_info(),
                    to: ctx.accounts.nft_token.to_account_info(),
                    authority: ctx.accounts.config.to_account_info(),
                },
                &[seeds],
            ),
            1,
        )?;
        let config_ai = ctx.accounts.config.to_account_info();
        let payer = ctx.accounts.holder.to_account_info();
        let uri = format!("{}{}", ctx.accounts.config.base_uri, number);
        tm_create_nft(
            &ctx.accounts.metadata,
            &ctx.accounts.edition,
            &ctx.accounts.nft_mint.to_account_info(),
            &config_ai,
            &payer,
            &ctx.accounts.token_program.to_account_info(),
            &ctx.accounts.system_program.to_account_info(),
            &ctx.accounts.metadata_program,
            &card_name(number),
            &uri,
            Some(ctx.accounts.collection_mint.key()),
            seeds,
        )?;
        // Put the card in the collection, signed by the config address.
        let ix = Instruction {
            program_id: METAPLEX_ID,
            accounts: vec![
                AccountMeta::new(ctx.accounts.metadata.key(), false),
                AccountMeta::new_readonly(config_ai.key(), true),
                AccountMeta::new(payer.key(), true),
                AccountMeta::new_readonly(ctx.accounts.collection_mint.key(), false),
                AccountMeta::new(ctx.accounts.collection_metadata.key(), false),
                AccountMeta::new_readonly(ctx.accounts.collection_edition.key(), false),
            ],
            data: vec![TM_VERIFY_SIZED_COLLECTION_ITEM],
        };
        invoke_signed(
            &ix,
            &[
                ctx.accounts.metadata.to_account_info(),
                config_ai.clone(),
                payer,
                ctx.accounts.collection_mint.to_account_info(),
                ctx.accounts.collection_metadata.to_account_info(),
                ctx.accounts.collection_edition.to_account_info(),
                ctx.accounts.metadata_program.to_account_info(),
            ],
            &[seeds],
        )?;

        // Lock the NFT where it is: the holder makes the config address the delegate
        // for the one token, and the config address freezes the account. From here on
        // only this program can move or burn it.
        token::approve(
            CpiContext::new(
                token::ID,
                token::Approve {
                    to: ctx.accounts.nft_token.to_account_info(),
                    delegate: config_ai.clone(),
                    authority: ctx.accounts.holder.to_account_info(),
                },
            ),
            1,
        )?;
        tm_lock(
            TM_FREEZE_DELEGATED_ACCOUNT,
            &config_ai,
            &ctx.accounts.nft_token.to_account_info(),
            &ctx.accounts.edition,
            &ctx.accounts.nft_mint.to_account_info(),
            &ctx.accounts.token_program.to_account_info(),
            &ctx.accounts.metadata_program,
            seeds,
        )?;

        let c = &mut ctx.accounts.config;
        c.next_number = number.checked_add(1).ok_or(CardError::Overflow)?;
        c.open_cards = c.open_cards.checked_add(1).ok_or(CardError::Overflow)?;
        emit!(CardCreated { number, holder: ctx.accounts.holder.key(), lamports });
        Ok(())
    }

    /// Add `lamports` to a card. Same split as the first pay-in.
    pub fn top_up(ctx: Context<TopUp>, lamports: u64) -> Result<()> {
        nft_locked(&ctx.accounts.nft_token, &ctx.accounts.config.key())?;
        pay_in(
            &ctx.accounts.holder,
            &mut ctx.accounts.card,
            &ctx.accounts.system_program,
            lamports,
        )?;
        emit!(ToppedUp { number: ctx.accounts.card.number, lamports });
        Ok(())
    }

    /// Move `amount` raw units of SHARP from the holder's own token account into the
    /// card's SHARP account. Only the configured SHARP mint, only from an account the
    /// signing holder owns, only into the card's own account for the SHARP leg, which
    /// must already exist (anyone can create it). No SOL moves and nothing is split.
    /// The card's recorded SHARP amount is set to the account's real balance.
    pub fn deposit_sharp(ctx: Context<DepositSharp>, amount: u64) -> Result<()> {
        require!(amount > 0, CardError::ZeroAmount);
        nft_locked(&ctx.accounts.nft_token, &ctx.accounts.config.key())?;
        let card_key = ctx.accounts.card.key();
        let mint = ctx.accounts.config.mints[SHARP_LEG];
        // initialize only accepts SHARP under the plain Token program.
        require_keys_eq!(ctx.accounts.config.token_programs[SHARP_LEG], token::ID, CardError::BadMint);
        let leg_ai = ctx.accounts.card_sharp.to_account_info();
        require_keys_eq!(
            leg_ai.key(),
            get_associated_token_address_with_program_id(&card_key, &mint, &token::ID),
            CardError::BadAccounts
        );
        require!(!leg_ai.data_is_empty(), CardError::BadAccounts);
        // The card's alone: no delegate, no close authority, this mint.
        let before = card_token(&leg_ai, &token::ID, &card_key, &mint)?;
        token::transfer_checked(
            CpiContext::new(
                token::ID,
                token::TransferChecked {
                    from: ctx.accounts.holder_sharp.to_account_info(),
                    mint: ctx.accounts.sharp_mint.to_account_info(),
                    to: leg_ai.clone(),
                    authority: ctx.accounts.holder.to_account_info(),
                },
            ),
            amount,
            SHARP_DECIMALS,
        )?;
        let after = card_token(&leg_ai, &token::ID, &card_key, &mint)?;
        require!(before.checked_add(amount) == Some(after), CardError::CardTampered);
        let card = &mut ctx.accounts.card;
        card.amounts[SHARP_LEG] = after;
        solvent(card, &card.to_account_info())?;
        emit!(SharpDeposited { number: card.number, amount, held: after });
        Ok(())
    }

    /// Swap up to `amount_in` lamports of leg `leg`'s waiting SOL into that leg's token.
    /// Remaining accounts: the accounts of the swap instruction exactly as the swap
    /// program expects them. `swap_data` is that instruction's data. The card's leg
    /// account must already exist (anyone can create it).
    ///
    /// The SOL is wrapped into the card's wrapped SOL account for the length of this
    /// instruction only. What the swap does not spend goes back to the leg's waiting SOL.
    pub fn swap_leg<'info>(
        ctx: Context<'info, SwapLeg<'info>>,
        leg: u8,
        amount_in: u64,
        min_out: u64,
        swap_data: Vec<u8>,
    ) -> Result<()> {
        require!(amount_in > 0 && min_out > 0, CardError::ZeroAmount);
        nft_locked(&ctx.accounts.nft_token, &ctx.accounts.config.key())?;
        let a = ctx.accounts;
        run_swap(
            SwapParts {
                payer: a.holder.to_account_info(),
                card: &mut a.card,
                config: &a.config,
                wsol_mint: a.wsol_mint.to_account_info(),
                card_wsol: a.card_wsol.to_account_info(),
                leg_account: a.leg_account.to_account_info(),
                token_program: a.token_program.to_account_info(),
                system_program: a.system_program.to_account_info(),
                swap_program: a.swap_program.to_account_info(),
            },
            ctx.remaining_accounts,
            leg as usize,
            amount_in,
            min_out,
            swap_data,
        )
    }

    /// Let `buyer` swap everything this card has waiting right now, for the holder.
    ///
    /// `lamports` is the waiting SOL per leg the holder read when working out the
    /// minimums. It must be exactly what waits now: a pay-in that landed twice would
    /// otherwise let one minimum cover double the SOL.
    /// `min_out[i]` is the least raw tokens leg i's waiting SOL must bring; it is
    /// required for every leg with SOL waiting. `expires_at` is a unix time at most a
    /// day away. `fee_per_leg` lamports are set aside per leg with SOL waiting and go
    /// to the buyer for each leg it fills (its network costs); the rest comes back to
    /// the holder when the order is closed.
    ///
    /// The order never holds the card's SOL or tokens and gives the buyer no way to
    /// move them: see `fill_leg`. One order per card and holder at a time.
    pub fn place_order(
        ctx: Context<PlaceOrder>,
        buyer: Pubkey,
        lamports: [u64; LEGS],
        min_out: [u64; LEGS],
        expires_at: i64,
        fee_per_leg: u64,
    ) -> Result<()> {
        nft_locked(&ctx.accounts.nft_token, &ctx.accounts.config.key())?;
        let now = Clock::get()?.unix_timestamp;
        require!(expires_at > now && expires_at - now <= MAX_ORDER_SECS, CardError::BadExpiry);
        require!(ctx.accounts.card.pending == lamports, CardError::OrderChanged);
        let mut legs = 0u64;
        for i in 0..LEGS {
            if lamports[i] > 0 {
                require!(min_out[i] > 0, CardError::ZeroAmount);
                legs += 1;
            }
        }
        require!(legs > 0, CardError::NotOwed);
        let fees = fee_per_leg.checked_mul(legs).ok_or(CardError::Overflow)?;
        if fees > 0 {
            anchor_lang::system_program::transfer(
                CpiContext::new(
                    ctx.accounts.system_program.key(),
                    anchor_lang::system_program::Transfer {
                        from: ctx.accounts.holder.to_account_info(),
                        to: ctx.accounts.order.to_account_info(),
                    },
                ),
                fees,
            )?;
        }
        let number = ctx.accounts.card.number;
        ctx.accounts.order.set_inner(Order {
            card: ctx.accounts.card.key(),
            holder: ctx.accounts.holder.key(),
            buyer,
            lamports,
            min_out,
            expires_at,
            fee_per_leg,
            bump: ctx.bumps.order,
        });
        emit!(OrderPlaced { number, buyer, lamports, min_out, expires_at });
        Ok(())
    }

    /// The order's buyer swaps leg `leg` of it: all of the leg's SOL in the order, in
    /// one go, for at least the holder's minimum. Same swap, same checks as `swap_leg`,
    /// with the buyer in the holder's place only as the payer of the wrapped SOL
    /// account that lives inside the instruction. If the holder has taken some of the
    /// waiting SOL out since, what is left is swapped and the minimum shrinks with it,
    /// rounded up. A leg is filled once; its fee goes to the buyer.
    ///
    /// `min_fee` is the buyer's own protection: the holder can close the order and
    /// place one with a lower fee while a fill is on its way.
    pub fn fill_leg<'info>(
        ctx: Context<'info, FillLeg<'info>>,
        leg: u8,
        min_fee: u64,
        swap_data: Vec<u8>,
    ) -> Result<()> {
        let l = leg as usize;
        require!(l < LEGS, CardError::BadLeg);
        nft_locked(&ctx.accounts.nft_token, &ctx.accounts.config.key())?;
        let a = ctx.accounts;
        require!(Clock::get()?.unix_timestamp < a.order.expires_at, CardError::OrderExpired);
        require!(a.order.fee_per_leg >= min_fee, CardError::FeeTooLow);
        let ordered = a.order.lamports[l];
        let amount_in = ordered.min(a.card.pending[l]);
        require!(amount_in > 0, CardError::NotOwed);
        let min_out = scaled_min(a.order.min_out[l], amount_in, ordered)?;
        a.order.lamports[l] = 0;
        let fee = a.order.fee_per_leg;
        run_swap(
            SwapParts {
                payer: a.buyer.to_account_info(),
                card: &mut a.card,
                config: &a.config,
                wsol_mint: a.wsol_mint.to_account_info(),
                card_wsol: a.card_wsol.to_account_info(),
                leg_account: a.leg_account.to_account_info(),
                token_program: a.token_program.to_account_info(),
                system_program: a.system_program.to_account_info(),
                swap_program: a.swap_program.to_account_info(),
            },
            ctx.remaining_accounts,
            l,
            amount_in,
            min_out,
            swap_data,
        )?;
        let order_ai = a.order.to_account_info();
        order_ai.sub_lamports(fee)?;
        a.buyer.to_account_info().add_lamports(fee)?;
        let rent = Rent::get()?.minimum_balance(order_ai.data_len());
        require!(order_ai.lamports() >= rent, CardError::Insolvent);
        Ok(())
    }

    /// The order's buyer closes an in-between token account of the card that is EMPTY
    /// and is neither a leg account nor wrapped SOL. No tokens can move. The rent goes
    /// to the buyer, whoever paid it: normally the buyer, who makes such accounts for a
    /// route, but the program cannot tell. One with tokens in it, or with more SOL than
    /// its rent, is not touched and stays the card's until the holder calls `sweep`.
    /// The placer must still hold the card and the order must not have expired; filled
    /// legs do not matter.
    pub fn tidy(ctx: Context<Tidy>) -> Result<()> {
        nft_locked(&ctx.accounts.nft_token, &ctx.accounts.config.key())?;
        require!(Clock::get()?.unix_timestamp < ctx.accounts.order.expires_at, CardError::OrderExpired);
        close_empty(
            &ctx.accounts.card,
            &ctx.accounts.config,
            ctx.accounts.stray.to_account_info(),
            ctx.accounts.stray_program.to_account_info(),
            ctx.accounts.buyer.to_account_info(),
        )
    }

    /// Close an order. Its holder can at any time; anyone can once every leg is filled
    /// or it has expired. Its rent and unused fees go to the holder. Does not need the
    /// card to exist any more.
    pub fn close_order(ctx: Context<CloseOrder>) -> Result<()> {
        let o = &ctx.accounts.order;
        require!(
            ctx.accounts.signer.key() == o.holder
                || o.lamports.iter().all(|l| *l == 0)
                || Clock::get()?.unix_timestamp >= o.expires_at,
            CardError::OrderStillOpen
        );
        Ok(())
    }

    /// Let `buyer` sell tokens out of this card for the holder. The SOL of each sale goes
    /// straight to the holder's wallet (see `sell_leg`).
    ///
    /// `tokens[i]` is how many raw tokens of leg i to sell (0 for none) and `min_sol[i]`
    /// the least lamports they must bring. `held[i]` is the leg's balance the holder read
    /// when choosing `tokens`: the card must still hold at least that much, so an order
    /// signed twice cannot sell a second share after the first one was carried out. More
    /// than `held` is fine, since anyone can send a card tokens. Expiry and fee as in
    /// `place_order`. One sell order per card and holder at a time.
    ///
    /// Remaining accounts: the card's six leg accounts in order.
    #[allow(clippy::too_many_arguments)]
    pub fn place_sell_order<'info>(
        ctx: Context<'info, PlaceSellOrder<'info>>,
        buyer: Pubkey,
        tokens: [u64; LEGS],
        min_sol: [u64; LEGS],
        held: [u64; LEGS],
        expires_at: i64,
        fee_per_leg: u64,
    ) -> Result<()> {
        nft_locked(&ctx.accounts.nft_token, &ctx.accounts.config.key())?;
        let now = Clock::get()?.unix_timestamp;
        require!(expires_at > now && expires_at - now <= MAX_ORDER_SECS, CardError::BadExpiry);
        let card_key = ctx.accounts.card.key();
        let holds = leg_balances(ctx.remaining_accounts, &ctx.accounts.config, &card_key, false)?;
        let mut legs = 0u64;
        for i in 0..LEGS {
            if tokens[i] > 0 {
                require!(min_sol[i] > 0, CardError::ZeroAmount);
                require!(tokens[i] <= held[i] && held[i] <= holds[i], CardError::NotHeld);
                legs += 1;
            }
        }
        require!(legs > 0, CardError::ZeroAmount);
        let fees = fee_per_leg.checked_mul(legs).ok_or(CardError::Overflow)?;
        if fees > 0 {
            anchor_lang::system_program::transfer(
                CpiContext::new(
                    ctx.accounts.system_program.key(),
                    anchor_lang::system_program::Transfer {
                        from: ctx.accounts.holder.to_account_info(),
                        to: ctx.accounts.order.to_account_info(),
                    },
                ),
                fees,
            )?;
        }
        let number = ctx.accounts.card.number;
        ctx.accounts.order.set_inner(SellOrder {
            card: card_key,
            holder: ctx.accounts.holder.key(),
            buyer,
            tokens,
            min_sol,
            expires_at,
            fee_per_leg,
            bump: ctx.bumps.order,
        });
        emit!(SellOrderPlaced { number, buyer, tokens, min_sol, expires_at });
        Ok(())
    }

    /// The sell order's buyer sells leg `leg` of it: all of the leg's tokens in the
    /// order, in one go, for at least the holder's minimum. The SOL goes to the holder's
    /// wallet inside this instruction. If the card holds fewer tokens than ordered by now
    /// (the holder withdrew some), what is left is sold and the minimum shrinks with it,
    /// rounded up. A leg is sold once; its fee goes to the buyer.
    ///
    /// Remaining accounts, `swap_data` and `min_fee` as in `fill_leg`, for a route from
    /// the leg's token to wrapped SOL that pays into the card's wrapped SOL account.
    pub fn sell_leg<'info>(
        ctx: Context<'info, SellLeg<'info>>,
        leg: u8,
        min_fee: u64,
        swap_data: Vec<u8>,
    ) -> Result<()> {
        let l = leg as usize;
        require!(l < LEGS, CardError::BadLeg);
        nft_locked(&ctx.accounts.nft_token, &ctx.accounts.config.key())?;
        let a = ctx.accounts;
        require!(Clock::get()?.unix_timestamp < a.order.expires_at, CardError::OrderExpired);
        require!(a.order.fee_per_leg >= min_fee, CardError::FeeTooLow);
        let ordered = a.order.tokens[l];
        let min_sol = a.order.min_sol[l];
        a.order.tokens[l] = 0;
        let fee = a.order.fee_per_leg;
        run_sell(
            SwapParts {
                payer: a.buyer.to_account_info(),
                card: &mut a.card,
                config: &a.config,
                wsol_mint: a.wsol_mint.to_account_info(),
                card_wsol: a.card_wsol.to_account_info(),
                leg_account: a.leg_account.to_account_info(),
                token_program: a.token_program.to_account_info(),
                system_program: a.system_program.to_account_info(),
                swap_program: a.swap_program.to_account_info(),
            },
            a.holder.to_account_info(),
            ctx.remaining_accounts,
            l,
            ordered,
            min_sol,
            swap_data,
        )?;
        let order_ai = a.order.to_account_info();
        order_ai.sub_lamports(fee)?;
        a.buyer.to_account_info().add_lamports(fee)?;
        let rent = Rent::get()?.minimum_balance(order_ai.data_len());
        require!(order_ai.lamports() >= rent, CardError::Insolvent);
        Ok(())
    }

    /// `tidy`, for the buyer of a sell order.
    pub fn tidy_sell(ctx: Context<TidySell>) -> Result<()> {
        nft_locked(&ctx.accounts.nft_token, &ctx.accounts.config.key())?;
        require!(Clock::get()?.unix_timestamp < ctx.accounts.order.expires_at, CardError::OrderExpired);
        close_empty(
            &ctx.accounts.card,
            &ctx.accounts.config,
            ctx.accounts.stray.to_account_info(),
            ctx.accounts.stray_program.to_account_info(),
            ctx.accounts.buyer.to_account_info(),
        )
    }

    /// `close_order`, for a sell order. Its holder can at any time, which cancels it;
    /// anyone can once every leg is sold or it has expired.
    pub fn close_sell_order(ctx: Context<CloseSellOrder>) -> Result<()> {
        let o = &ctx.accounts.order;
        require!(
            ctx.accounts.signer.key() == o.holder
                || o.tokens.iter().all(|t| *t == 0)
                || Clock::get()?.unix_timestamp >= o.expires_at,
            CardError::OrderStillOpen
        );
        Ok(())
    }

    /// Move `bps` of 10,000 of every holding and of the waiting SOL to the holder.
    ///
    /// Remaining accounts, three per leg in order: [mint, the card's token account, the
    /// holder's token account], then the Token-2022 program and any extra accounts a
    /// transfer hook needs. Every one of them is passed on to every Token-2022
    /// transfer, never as a signer, whatever its address (a hook may list either token
    /// program, or the card itself).
    /// `skip_mask` bit i set = leave leg i's tokens where they are (for a token that
    /// cannot be moved right now). Its three accounts are then not looked at.
    pub fn withdraw<'info>(ctx: Context<'info, Withdraw<'info>>, bps: u16, skip_mask: u8) -> Result<()> {
        require!(bps > 0 && bps as u64 <= BPS, CardError::BadBps);
        nft_locked(&ctx.accounts.nft_token, &ctx.accounts.config.key())?;
        let rem = ctx.remaining_accounts;
        require!(rem.len() >= LEGS * 3, CardError::BadAccounts);
        let extras = &rem[LEGS * 3..];
        let card_key = ctx.accounts.card.key();
        let card_ai = ctx.accounts.card.to_account_info();
        let holder_key = ctx.accounts.holder.key();
        let number = ctx.accounts.card.number.to_le_bytes();
        let bump = [ctx.accounts.card.bump];
        let seeds: &[&[u8]] = &[CARD_SEED, &number, &bump];
        let cfg = &ctx.accounts.config;

        let mut paid = [0u64; LEGS];
        for i in 0..LEGS {
            if skip_mask & (1 << i) != 0 {
                continue;
            }
            let (mint_ai, from_ai, to_ai) = (&rem[i * 3], &rem[i * 3 + 1], &rem[i * 3 + 2]);
            let program = cfg.token_programs[i];
            require_keys_eq!(mint_ai.key(), cfg.mints[i], CardError::BadMint);
            require_keys_eq!(*mint_ai.owner, program, CardError::BadMint);
            require_keys_eq!(
                from_ai.key(),
                get_associated_token_address_with_program_id(&card_key, &cfg.mints[i], &program),
                CardError::BadAccounts
            );
            // A leg account that was never created holds nothing.
            if from_ai.data_is_empty() {
                ctx.accounts.card.amounts[i] = 0;
                continue;
            }
            let held = card_token(from_ai, &program, &card_key, &cfg.mints[i])?;
            // Round down: rounding stays in the card.
            let out = share(held, bps)?;
            if out > 0 {
                // In kind to the holder's own wallet.
                require_keys_eq!(*to_ai.owner, program, CardError::BadAccounts);
                {
                    let d = to_ai.try_borrow_data()?;
                    let t = TokenAccount::try_deserialize(&mut &d[..]).map_err(|_| error!(CardError::BadAccounts))?;
                    require!(t.owner == holder_key && t.mint == cfg.mints[i], CardError::BadAccounts);
                }
                let decimals = {
                    let d = mint_ai.try_borrow_data()?;
                    Mint::try_deserialize(&mut &d[..])?.decimals
                };
                // transfer_checked, built by hand so extra accounts can ride along for
                // a transfer hook. Only the card signs.
                let mut data = vec![12u8];
                data.extend_from_slice(&out.to_le_bytes());
                data.push(decimals);
                let mut metas = vec![
                    AccountMeta::new(from_ai.key(), false),
                    AccountMeta::new_readonly(mint_ai.key(), false),
                    AccountMeta::new(to_ai.key(), false),
                    AccountMeta::new_readonly(card_key, true),
                ];
                let mut infos = vec![from_ai.clone(), mint_ai.clone(), to_ai.clone(), card_ai.clone()];
                if program == anchor_spl::token_2022::ID {
                    hook_extras(extras, &mut metas, &mut infos);
                } else {
                    infos.push(ctx.accounts.token_program.to_account_info());
                }
                invoke_signed(&Instruction { program_id: program, accounts: metas, data }, &infos, &[seeds])?;
                paid[i] = out;
            }
            ctx.accounts.card.amounts[i] = card_token(from_ai, &program, &card_key, &cfg.mints[i])?;
        }

        // Waiting SOL leaves in the same share. Done last, after every CPI.
        let card = &mut ctx.accounts.card;
        let mut sol_out = 0u64;
        for p in card.pending.iter_mut() {
            let cut = share(*p, bps)?;
            *p = p.checked_sub(cut).ok_or(CardError::Overflow)?;
            sol_out = sol_out.checked_add(cut).ok_or(CardError::Overflow)?;
        }
        if sol_out > 0 {
            card.refunded = card.refunded.checked_add(sol_out).ok_or(CardError::Overflow)?;
            card_ai.sub_lamports(sol_out)?;
            ctx.accounts.holder.to_account_info().add_lamports(sol_out)?;
        }
        solvent(card, &card_ai)?;
        emit!(Withdrawn { number: card.number, bps, tokens: paid, lamports: sol_out });
        Ok(())
    }

    /// Close an emptied card: close its token accounts, burn the NFT and send the
    /// card's rent and any waiting SOL to the holder.
    ///
    /// `burn_nft` is `true` in normal use: the NFT is unlocked and burned through
    /// Metaplex and its rent comes back too. With `false` nothing is asked of Metaplex:
    /// the card and its token accounts are closed and paid out all the same, and the
    /// NFT stays in the wallet, locked for good, with no card behind it. That path
    /// exists so a card can always be closed even if the Metaplex program changes.
    ///
    /// Remaining accounts: the card's six leg token accounts in order, then its
    /// wrapped SOL account, then the Token-2022 program. A leg account that still
    /// holds tokens stops the close: withdraw first (in the same transaction).
    pub fn close_card<'info>(ctx: Context<'info, CloseCard<'info>>, burn_nft: bool) -> Result<()> {
        nft_locked(&ctx.accounts.nft_token, &ctx.accounts.config.key())?;
        let rem = ctx.remaining_accounts;
        require!(rem.len() >= LEGS + 1, CardError::BadAccounts);
        let extras = &rem[LEGS + 1..];
        let card_key = ctx.accounts.card.key();
        let card_ai = ctx.accounts.card.to_account_info();
        let holder_ai = ctx.accounts.holder.to_account_info();
        let number = ctx.accounts.card.number.to_le_bytes();
        let bump = [ctx.accounts.card.bump];
        let seeds: &[&[u8]] = &[CARD_SEED, &number, &bump];

        for i in 0..=LEGS {
            let (mint, program) = if i == LEGS {
                (WSOL_MINT, token::ID)
            } else {
                (ctx.accounts.config.mints[i], ctx.accounts.config.token_programs[i])
            };
            let ai = &rem[i];
            require_keys_eq!(
                ai.key(),
                get_associated_token_address_with_program_id(&card_key, &mint, &program),
                CardError::BadAccounts
            );
            if ai.data_is_empty() {
                continue;
            }
            let held = card_token(ai, &program, &card_key, &mint)?;
            require!(i == LEGS || held == 0, CardError::CardNotEmpty);
            // close_account: [account, destination, authority]. Same number in both
            // token programs.
            let ix = Instruction {
                program_id: program,
                accounts: vec![
                    AccountMeta::new(ai.key(), false),
                    AccountMeta::new(holder_ai.key(), false),
                    AccountMeta::new_readonly(card_key, true),
                ],
                data: vec![9u8],
            };
            let mut infos = vec![ai.clone(), holder_ai.clone(), card_ai.clone()];
            if program == token::ID {
                infos.push(ctx.accounts.token_program.to_account_info());
            } else {
                infos.extend(extras.iter().filter(|e| e.key() == program).cloned());
            }
            invoke_signed(&ix, &infos, &[seeds])?;
        }

        if burn_nft {
            // Unlock the NFT (the config address signs as its delegate), then burn it.
            // The holder signs the burn as its owner.
            let cfg_bump = [ctx.accounts.config.bump];
            tm_lock(
                TM_THAW_DELEGATED_ACCOUNT,
                &ctx.accounts.config.to_account_info(),
                &ctx.accounts.nft_token.to_account_info(),
                &ctx.accounts.edition,
                &ctx.accounts.nft_mint,
                &ctx.accounts.token_program.to_account_info(),
                &ctx.accounts.metadata_program,
                &[CONFIG_SEED, &cfg_bump],
            )?;
            let ix = Instruction {
                program_id: METAPLEX_ID,
                accounts: vec![
                    AccountMeta::new(ctx.accounts.metadata.key(), false),
                    AccountMeta::new(holder_ai.key(), true),
                    AccountMeta::new(ctx.accounts.nft_mint.key(), false),
                    AccountMeta::new(ctx.accounts.nft_token.key(), false),
                    AccountMeta::new(ctx.accounts.edition.key(), false),
                    AccountMeta::new_readonly(token::ID, false),
                    AccountMeta::new(ctx.accounts.collection_metadata.key(), false),
                ],
                data: vec![TM_BURN_NFT],
            };
            invoke(
                &ix,
                &[
                    ctx.accounts.metadata.to_account_info(),
                    holder_ai,
                    ctx.accounts.nft_mint.to_account_info(),
                    ctx.accounts.nft_token.to_account_info(),
                    ctx.accounts.edition.to_account_info(),
                    ctx.accounts.token_program.to_account_info(),
                    ctx.accounts.collection_metadata.to_account_info(),
                    ctx.accounts.metadata_program.to_account_info(),
                ],
            )?;
        }

        let waiting = ctx.accounts.card.pending.iter().try_fold(0u64, |a, p| a.checked_add(*p)).ok_or(CardError::Overflow)?;
        let c = &mut ctx.accounts.config;
        c.open_cards = c.open_cards.saturating_sub(1);
        // The card account itself is closed by Anchor on exit: every lamport it holds
        // (rent, waiting SOL, anything sent to it by mistake) goes to the holder.
        emit!(CardClosed { number: ctx.accounts.card.number, lamports: waiting });
        Ok(())
    }

    /// Empty and close a token account the card owns that is not one of its six leg
    /// accounts: an in-between account a swap route needed, or one somebody made.
    /// Its tokens and its rent go to the holder. Remaining accounts: the token
    /// program of that account if it is Token-2022, and any transfer hook accounts.
    pub fn sweep<'info>(ctx: Context<'info, Sweep<'info>>) -> Result<()> {
        nft_locked(&ctx.accounts.nft_token, &ctx.accounts.config.key())?;
        let card_key = ctx.accounts.card.key();
        let card_ai = ctx.accounts.card.to_account_info();
        let holder_ai = ctx.accounts.holder.to_account_info();
        let number = ctx.accounts.card.number.to_le_bytes();
        let bump = [ctx.accounts.card.bump];
        let seeds: &[&[u8]] = &[CARD_SEED, &number, &bump];
        let stray = ctx.accounts.stray.to_account_info();
        let mint_ai = ctx.accounts.mint.to_account_info();
        let to_ai = ctx.accounts.holder_token.to_account_info();
        let cfg = &ctx.accounts.config;
        for i in 0..LEGS {
            require_keys_neq!(
                stray.key(),
                get_associated_token_address_with_program_id(&card_key, &cfg.mints[i], &cfg.token_programs[i]),
                CardError::BadAccounts
            );
        }
        let program = *stray.owner;
        require!(program == token::ID || program == anchor_spl::token_2022::ID, CardError::BadAccounts);
        require_keys_eq!(*mint_ai.owner, program, CardError::BadMint);
        let held = card_token(&stray, &program, &card_key, &mint_ai.key())?;
        let program_infos: Vec<AccountInfo> = if program == token::ID {
            vec![ctx.accounts.token_program.to_account_info()]
        } else {
            ctx.remaining_accounts.iter().filter(|e| e.key() == program).cloned().collect()
        };
        // Wrapped SOL comes out with the close. Anything else is transferred first.
        if held > 0 && mint_ai.key() != WSOL_MINT {
            require_keys_eq!(*to_ai.owner, program, CardError::BadAccounts);
            {
                let d = to_ai.try_borrow_data()?;
                let t = TokenAccount::try_deserialize(&mut &d[..]).map_err(|_| error!(CardError::BadAccounts))?;
                require!(t.owner == holder_ai.key() && t.mint == mint_ai.key(), CardError::BadAccounts);
            }
            let decimals = {
                let d = mint_ai.try_borrow_data()?;
                Mint::try_deserialize(&mut &d[..])?.decimals
            };
            let mut data = vec![12u8];
            data.extend_from_slice(&held.to_le_bytes());
            data.push(decimals);
            let mut metas = vec![
                AccountMeta::new(stray.key(), false),
                AccountMeta::new_readonly(mint_ai.key(), false),
                AccountMeta::new(to_ai.key(), false),
                AccountMeta::new_readonly(card_key, true),
            ];
            let mut infos = vec![stray.clone(), mint_ai.clone(), to_ai.clone(), card_ai.clone()];
            if program == anchor_spl::token_2022::ID {
                hook_extras(ctx.remaining_accounts, &mut metas, &mut infos);
            } else {
                infos.extend(program_infos.iter().cloned());
            }
            invoke_signed(&Instruction { program_id: program, accounts: metas, data }, &infos, &[seeds])?;
        }
        let ix = Instruction {
            program_id: program,
            accounts: vec![
                AccountMeta::new(stray.key(), false),
                AccountMeta::new(holder_ai.key(), false),
                AccountMeta::new_readonly(card_key, true),
            ],
            data: vec![9u8],
        };
        let mut infos = vec![stray, holder_ai, card_ai];
        infos.extend(program_infos);
        invoke_signed(&ix, &infos, &[seeds])?;
        Ok(())
    }

    /// Anyone: copy the six token balances into the card account so one read shows
    /// them. Moves nothing. Remaining accounts: the six leg token accounts in order.
    pub fn sync<'info>(ctx: Context<'info, Sync<'info>>) -> Result<()> {
        let held = leg_balances(ctx.remaining_accounts, &ctx.accounts.config, &ctx.accounts.card.key(), false)?;
        ctx.accounts.card.amounts = held;
        Ok(())
    }

    /// Anyone: fail unless this is the card of NFT mint `nft_mint`, it holds at least
    /// `min_tokens` of each leg and at least `min_pending` lamports of waiting SOL in
    /// total, and no leg account with tokens in it is frozen. Changes nothing.
    /// Remaining accounts: the six leg token accounts in order.
    pub fn check_card<'info>(
        ctx: Context<'info, CheckCard<'info>>,
        nft_mint: Pubkey,
        min_tokens: [u64; LEGS],
        min_pending: u64,
    ) -> Result<()> {
        require_keys_eq!(ctx.accounts.card.nft_mint, nft_mint, CardError::WrongCard);
        holds_at_least(
            ctx.remaining_accounts,
            &ctx.accounts.config,
            &ctx.accounts.card,
            &ctx.accounts.card.to_account_info(),
            &min_tokens,
            min_pending,
        )
    }

    /// Hand the card to `recipient`. The holder and the recipient both sign.
    ///
    /// The NFT is unlocked, moved to the recipient's associated token account (made
    /// here if needed, paid for by the recipient) and locked again there. The old
    /// token account is closed and its rent goes back to the old holder.
    ///
    /// Last of all, after everything else in the instruction, the card must hold at
    /// least `min_tokens` of each leg and `min_pending` lamports of waiting SOL, read
    /// from the token accounts and the card's own lamports, and no leg account with
    /// tokens in it may be frozen. The recipient sets these numbers: they are what the
    /// recipient is agreeing to receive. Payment is not part of this program.
    ///
    /// It must be the last instruction of the transaction and must not be called from
    /// another program (`NotLastInstruction`). A payment goes in front of it.
    /// Remaining accounts: the six leg token accounts in order.
    pub fn transfer_card<'info>(
        ctx: Context<'info, TransferCard<'info>>,
        min_tokens: [u64; LEGS],
        min_pending: u64,
    ) -> Result<()> {
        // The recipient's signature covers the whole transaction, and from here on the
        // recipient is the holder. So this must be the transaction's last instruction,
        // called directly and not from inside another program: nothing can then run
        // after it with that signature.
        {
            let sysvar = ctx.accounts.instructions.to_account_info();
            let at = ix_sysvar::load_current_index_checked(&sysvar)? as usize;
            let this = ix_sysvar::load_instruction_at_checked(at, &sysvar)?;
            require!(
                this.program_id.to_bytes() == crate::ID.to_bytes()
                    && this.data.starts_with(instruction::TransferCard::DISCRIMINATOR),
                CardError::NotLastInstruction
            );
            require!(
                matches!(ix_sysvar::load_instruction_at_checked(at + 1, &sysvar), Err(ProgramError::InvalidArgument)),
                CardError::NotLastInstruction
            );
        }
        let config_ai = ctx.accounts.config.to_account_info();
        let config_key = config_ai.key();
        nft_locked(&ctx.accounts.nft_token, &config_key)?;
        let holder_ai = ctx.accounts.holder.to_account_info();
        let recipient_ai = ctx.accounts.recipient.to_account_info();
        let mint_ai = ctx.accounts.nft_mint.to_account_info();
        let from_ai = ctx.accounts.nft_token.to_account_info();
        let to_ai = ctx.accounts.recipient_token.to_account_info();
        let token_ai = ctx.accounts.token_program.to_account_info();
        require_keys_neq!(recipient_ai.key(), holder_ai.key(), CardError::BadRecipient);
        require_keys_eq!(
            to_ai.key(),
            get_associated_token_address_with_program_id(recipient_ai.key, mint_ai.key, &token::ID),
            CardError::BadRecipient
        );
        let cfg_bump = [ctx.accounts.config.bump];
        let seeds: &[&[u8]] = &[CONFIG_SEED, &cfg_bump];

        // 1. Unlock where it is.
        tm_lock(
            TM_THAW_DELEGATED_ACCOUNT,
            &config_ai,
            &from_ai,
            &ctx.accounts.edition,
            &mint_ai,
            &token_ai,
            &ctx.accounts.metadata_program,
            seeds,
        )?;

        // 2. The recipient's account: the associated one, new or empty and untouched.
        if to_ai.data_is_empty() {
            associated_token::create(CpiContext::new(
                associated_token::ID,
                associated_token::Create {
                    payer: recipient_ai.clone(),
                    associated_token: to_ai.clone(),
                    authority: recipient_ai.clone(),
                    mint: mint_ai.clone(),
                    system_program: ctx.accounts.system_program.to_account_info(),
                    token_program: token_ai.clone(),
                },
            ))?;
        }
        {
            let t = nft_account(&to_ai, recipient_ai.key, mint_ai.key)?;
            require!(
                t.amount == 0
                    && !t.is_frozen()
                    && Option::<Pubkey>::from(t.delegate).is_none()
                    && Option::<Pubkey>::from(t.close_authority).is_none(),
                CardError::BadRecipient
            );
        }

        // 3. Move the one token (the config address signs as the delegate) and close
        //    the emptied account; its rent goes back to the old holder.
        token::transfer_checked(
            CpiContext::new_with_signer(
                token::ID,
                token::TransferChecked {
                    from: from_ai.clone(),
                    mint: mint_ai.clone(),
                    to: to_ai.clone(),
                    authority: config_ai.clone(),
                },
                &[seeds],
            ),
            1,
            0,
        )?;
        token::close_account(CpiContext::new(
            token::ID,
            token::CloseAccount { account: from_ai, destination: holder_ai.clone(), authority: holder_ai.clone() },
        ))?;

        // 4. Lock it in the recipient's account.
        token::approve(
            CpiContext::new(
                token::ID,
                token::Approve { to: to_ai.clone(), delegate: config_ai.clone(), authority: recipient_ai.clone() },
            ),
            1,
        )?;
        tm_lock(
            TM_FREEZE_DELEGATED_ACCOUNT,
            &config_ai,
            &to_ai,
            &ctx.accounts.edition,
            &mint_ai,
            &token_ai,
            &ctx.accounts.metadata_program,
            seeds,
        )?;
        {
            let t = nft_account(&to_ai, recipient_ai.key, mint_ai.key)?;
            nft_locked(&t, &config_key)?;
        }

        // 5. Last: what the recipient gets.
        holds_at_least(
            ctx.remaining_accounts,
            &ctx.accounts.config,
            &ctx.accounts.card,
            &ctx.accounts.card.to_account_info(),
            &min_tokens,
            min_pending,
        )?;
        emit!(CardTransferred { number: ctx.accounts.card.number, from: holder_ai.key(), to: recipient_ai.key() });
        Ok(())
    }
}

/// `min` for `ordered` lamports (or tokens), scaled to `amount_in` of them and rounded up.
fn scaled_min(min: u64, amount_in: u64, ordered: u64) -> Result<u64> {
    let p = (min as u128).checked_mul(amount_in as u128).ok_or(CardError::Overflow)?;
    Ok(p.div_ceil(ordered as u128) as u64)
}

/// Closes `stray`, an EMPTY token account of the card that is neither a leg account nor
/// wrapped SOL, and pays its rent to `buyer`. One with tokens in it or with more SOL
/// than its rent is left alone, without an error.
fn close_empty<'info>(
    card: &Account<'info, Card>,
    cfg: &Config,
    stray: AccountInfo<'info>,
    stray_program: AccountInfo<'info>,
    buyer: AccountInfo<'info>,
) -> Result<()> {
    let card_key = card.key();
    let program = stray_program.key();
    require!(program == token::ID || program == anchor_spl::token_2022::ID, CardError::BadAccounts);
    let mint = {
        let d = stray.try_borrow_data()?;
        require!(d.len() >= TOKEN_ACCOUNT_LEN, CardError::BadAccounts);
        Pubkey::new_from_array(d[..32].try_into().unwrap())
    };
    require!(mint != WSOL_MINT && !cfg.mints.contains(&mint), CardError::BadAccounts);
    // Something is in it (a route's leftover, or dust anyone can send): leave it
    // alone and let the rest of the transaction, the buy, go through.
    if card_token(&stray, &program, &card_key, &mint)? != 0 {
        return Ok(());
    }
    // Closing pays out every lamport. More than the rent was never the buyer's.
    if stray.lamports() > Rent::get()?.minimum_balance(stray.data_len()) {
        return Ok(());
    }
    let number = card.number.to_le_bytes();
    let bump = [card.bump];
    let seeds: &[&[u8]] = &[CARD_SEED, &number, &bump];
    let ix = Instruction {
        program_id: program,
        accounts: vec![
            AccountMeta::new(stray.key(), false),
            AccountMeta::new(buyer.key(), false),
            AccountMeta::new_readonly(card_key, true),
        ],
        data: vec![9u8],
    };
    invoke_signed(
        &ix,
        &[stray, buyer, card.to_account_info(), stray_program],
        &[seeds],
    )?;
    Ok(())
}

/// The accounts of one swap: for `swap_leg` the payer is the holder, for `fill_leg` and
/// `sell_leg` the order's buyer. The caller has checked who may swap, how much and for what minimum.
struct SwapParts<'a, 'info> {
    payer: AccountInfo<'info>,
    card: &'a mut Account<'info, Card>,
    config: &'a Account<'info, Config>,
    wsol_mint: AccountInfo<'info>,
    card_wsol: AccountInfo<'info>,
    leg_account: AccountInfo<'info>,
    token_program: AccountInfo<'info>,
    system_program: AccountInfo<'info>,
    swap_program: AccountInfo<'info>,
}

fn run_swap<'info>(
    parts: SwapParts<'_, 'info>,
    route: &[AccountInfo<'info>],
    leg: usize,
    amount_in: u64,
    min_out: u64,
    swap_data: Vec<u8>,
) -> Result<()> {
    let SwapParts {
        payer: payer_ai,
        card,
        config,
        wsol_mint,
        card_wsol: wsol_ai,
        leg_account: leg_ai,
        token_program,
        system_program: system_ai,
        swap_program,
    } = parts;
    require!(leg < LEGS, CardError::BadLeg);
    require!(amount_in <= card.pending[leg], CardError::NotOwed);

    let card_key = card.key();
    let card_ai = card.to_account_info();
    let number = card.number.to_le_bytes();
    let bump = [card.bump];
    let seeds: &[&[u8]] = &[CARD_SEED, &number, &bump];
    let (mint, program) = (config.mints[leg], config.token_programs[leg]);

    check_swap_accounts(&card_key, &mint, &program, &leg_ai, &wsol_ai, &swap_program)?;

    // 1. Before the swap.
    let leg_before = card_token(&leg_ai, &program, &card_key, &mint)?;
    let (leg_bytes, leg_lamports) = (leg_ai.try_borrow_data()?.to_vec(), leg_ai.lamports());
    let guard = RouteGuard::before(route, config, leg, &card_key, &leg_ai.key(), &wsol_ai.key())?;

    // 2. Wrap `amount_in`. The wrapped SOL account exists only inside this
    //    instruction; the payer (the holder, or an order's buyer) fronts
    //    its rent and gets it back below.
    let existed = !wsol_ai.data_is_empty();
    if existed {
        card_token(&wsol_ai, &token::ID, &card_key, &WSOL_MINT)?;
    } else {
        associated_token::create(CpiContext::new(
            associated_token::ID,
            associated_token::Create {
                payer: payer_ai.clone(),
                associated_token: wsol_ai.clone(),
                authority: card_ai.clone(),
                mint: wsol_mint,
                system_program: system_ai.clone(),
                token_program: token_program,
            },
        ))?;
    }
    // The card holds data, so its lamports are moved directly. The runtime only
    // learns of a direct move for accounts passed to the next CPI, so a
    // zero-lamport system transfer carries both accounts, then the token program
    // syncs the wrapped balance.
    card_ai.sub_lamports(amount_in)?;
    wsol_ai.add_lamports(amount_in)?;
    let mut touch = anchor_lang::solana_program::system_instruction::transfer(payer_ai.key, wsol_ai.key, 0);
    touch.accounts.push(AccountMeta::new_readonly(card_key, false));
    invoke(&touch, &[payer_ai.clone(), wsol_ai.clone(), card_ai.clone(), system_ai])?;
    token::sync_native(CpiContext::new(token::ID, token::SyncNative { account: wsol_ai.clone() }))?;
    let wsol_before = card_token(&wsol_ai, &token::ID, &card_key, &WSOL_MINT)?;

    // 3. One CPI into the whitelisted swap program, signed by the card's address
    //    and by nothing else.
    call_swap(route, &card_ai, swap_program, swap_data, seeds)?;

    // 4. What the swap did.
    let wsol_after = card_token(&wsol_ai, &token::ID, &card_key, &WSOL_MINT)?;
    let spent = wsol_before.checked_sub(wsol_after).ok_or(CardError::WrongSpend)?;
    require!(spent <= amount_in, CardError::WrongSpend);
    let leg_after = card_token(&leg_ai, &program, &card_key, &mint)?;
    let out = leg_after.checked_sub(leg_before).ok_or(CardError::CardTampered)?;
    require!(out > 0 && out >= min_out, CardError::MinOut);
    only_amount_changed(&leg_ai, &leg_bytes, leg_lamports)?;
    guard.after(route, config)?;

    // 5. Unwrap: closing the wrapped SOL account sends what is left, and its rent,
    //    back to the card. The rent goes back to the payer who fronted it.
    token::close_account(CpiContext::new_with_signer(
        token::ID,
        token::CloseAccount { account: wsol_ai, destination: card_ai.clone(), authority: card_ai.clone() },
        &[seeds],
    ))?;
    if !existed {
        let rent = Rent::get()?.minimum_balance(TOKEN_ACCOUNT_LEN);
        card_ai.sub_lamports(rent)?;
        payer_ai.add_lamports(rent)?;
    }

    // 6. Books.
    card.pending[leg] = card.pending[leg].checked_sub(spent).ok_or(CardError::Overflow)?;
    card.spent[leg] = card.spent[leg].checked_add(spent).ok_or(CardError::Overflow)?;
    card.amounts[leg] = leg_after;
    solvent(card, &card_ai)?;
    emit!(LegSwapped { number: card.number, leg: leg as u8, lamports: spent, tokens: out });
    Ok(())
}

/// Sells `ordered` raw tokens of leg `leg`, or all of it if the card holds less by now,
/// and pays the SOL to `holder`. The mirror of `run_swap`.
fn run_sell<'info>(
    parts: SwapParts<'_, 'info>,
    holder_ai: AccountInfo<'info>,
    route: &[AccountInfo<'info>],
    leg: usize,
    ordered: u64,
    min_sol: u64,
    swap_data: Vec<u8>,
) -> Result<()> {
    let SwapParts {
        payer: payer_ai,
        card,
        config,
        wsol_mint,
        card_wsol: wsol_ai,
        leg_account: leg_ai,
        token_program,
        system_program: system_ai,
        swap_program,
    } = parts;
    let card_key = card.key();
    let card_ai = card.to_account_info();
    let number = card.number.to_le_bytes();
    let bump = [card.bump];
    let seeds: &[&[u8]] = &[CARD_SEED, &number, &bump];
    let (mint, program) = (config.mints[leg], config.token_programs[leg]);
    check_swap_accounts(&card_key, &mint, &program, &leg_ai, &wsol_ai, &swap_program)?;

    // 1. Before the swap: how much is sold, for what minimum.
    let leg_before = card_token(&leg_ai, &program, &card_key, &mint)?;
    let amount = ordered.min(leg_before);
    require!(amount > 0, CardError::NotHeld);
    let min_sol = scaled_min(min_sol, amount, ordered)?;
    let (leg_bytes, leg_lamports) = (leg_ai.try_borrow_data()?.to_vec(), leg_ai.lamports());
    let guard = RouteGuard::before(route, config, leg, &card_key, &leg_ai.key(), &wsol_ai.key())?;

    // 2. The wrapped SOL account the route pays into exists only inside this
    //    instruction; the buyer fronts its rent and gets it back below. If one is
    //    there already, SOL sent to it is counted before the swap, so that a route
    //    cannot pass it off as its own.
    let existed = !wsol_ai.data_is_empty();
    if existed {
        card_token(&wsol_ai, &token::ID, &card_key, &WSOL_MINT)?;
        token::sync_native(CpiContext::new(token::ID, token::SyncNative { account: wsol_ai.clone() }))?;
    } else {
        associated_token::create(CpiContext::new(
            associated_token::ID,
            associated_token::Create {
                payer: payer_ai.clone(),
                associated_token: wsol_ai.clone(),
                authority: card_ai.clone(),
                mint: wsol_mint,
                system_program: system_ai,
                token_program,
            },
        ))?;
    }
    let wsol_before = card_token(&wsol_ai, &token::ID, &card_key, &WSOL_MINT)?;

    // 3. One CPI into the whitelisted swap program.
    call_swap(route, &card_ai, swap_program, swap_data, seeds)?;

    // 4. What the swap did. The card's address signed for the whole leg account, so
    //    the balance itself says how much was taken.
    let leg_after = card_token(&leg_ai, &program, &card_key, &mint)?;
    let sold = leg_before.checked_sub(leg_after).ok_or(CardError::WrongSale)?;
    require!(sold > 0 && sold <= amount, CardError::WrongSale);
    let wsol_after = card_token(&wsol_ai, &token::ID, &card_key, &WSOL_MINT)?;
    let out = wsol_after.checked_sub(wsol_before).ok_or(CardError::CardTampered)?;
    require!(out > 0 && out >= min_sol, CardError::MinOut);
    only_amount_changed(&leg_ai, &leg_bytes, leg_lamports)?;
    guard.after(route, config)?;

    // 5. Unwrap into the card, then pass exactly what the sale brought to the holder.
    //    Anything that was in the account before stays in the card.
    token::close_account(CpiContext::new_with_signer(
        token::ID,
        token::CloseAccount { account: wsol_ai, destination: card_ai.clone(), authority: card_ai.clone() },
        &[seeds],
    ))?;
    if !existed {
        let rent = Rent::get()?.minimum_balance(TOKEN_ACCOUNT_LEN);
        card_ai.sub_lamports(rent)?;
        payer_ai.add_lamports(rent)?;
    }
    card_ai.sub_lamports(out)?;
    holder_ai.add_lamports(out)?;

    // 6. Books. The waiting SOL is untouched and still all there.
    card.amounts[leg] = leg_after;
    solvent(card, &card_ai)?;
    emit!(LegSold { number: card.number, leg: leg as u8, tokens: sold, lamports: out });
    Ok(())
}

/// The leg account and the wrapped SOL account are the card's own associated accounts,
/// and the swap program is the whitelisted one.
fn check_swap_accounts(
    card_key: &Pubkey,
    mint: &Pubkey,
    program: &Pubkey,
    leg_ai: &AccountInfo,
    wsol_ai: &AccountInfo,
    swap_program: &AccountInfo,
) -> Result<()> {
    require_keys_eq!(
        leg_ai.key(),
        get_associated_token_address_with_program_id(card_key, mint, program),
        CardError::BadAccounts
    );
    require_keys_eq!(
        wsol_ai.key(),
        get_associated_token_address_with_program_id(card_key, &WSOL_MINT, &token::ID),
        CardError::BadAccounts
    );
    require_keys_eq!(swap_program.key(), SWAP_PROGRAM_ID, CardError::BadSwapProgram);
    require!(swap_program.executable, CardError::BadSwapProgram);
    Ok(())
}

/// Calls the whitelisted swap program once, signed by the card's address and by nothing
/// else.
fn call_swap<'info>(
    route: &[AccountInfo<'info>],
    card_ai: &AccountInfo<'info>,
    swap_program: AccountInfo<'info>,
    swap_data: Vec<u8>,
    seeds: &[&[u8]],
) -> Result<()> {
    let metas: Vec<AccountMeta> = route
        .iter()
        .map(|a| AccountMeta { pubkey: a.key(), is_signer: a.key() == *card_ai.key, is_writable: a.is_writable })
        .collect();
    let ix = Instruction { program_id: SWAP_PROGRAM_ID, accounts: metas, data: swap_data };
    let mut infos: Vec<AccountInfo> = route.to_vec();
    infos.push(card_ai.clone());
    infos.push(swap_program);
    invoke_signed(&ix, &infos, &[seeds])?;
    Ok(())
}

/// Nothing but the amount may differ from `before` in a token account: no new
/// extension, no changed state. Nor may it hold less SOL: a route could close it and make
/// it again just the same, to keep what it held above its rent.
fn only_amount_changed(ai: &AccountInfo, before: &[u8], lamports: u64) -> Result<()> {
    require!(ai.lamports() >= lamports, CardError::CardTampered);
    let now = ai.try_borrow_data()?;
    require!(
        now.len() == before.len() && now[..64] == before[..64] && now[72..] == before[72..],
        CardError::CardTampered
    );
    Ok(())
}

/// What a route could reach of the card before a swap, to compare with afterwards. The
/// traded leg's account and the wrapped SOL account are checked by the caller.
struct RouteGuard {
    card_key: Pubkey,
    leg_key: Pubkey,
    wsol_key: Pubkey,
    /// The card's other token accounts in the route: place, owner program, bytes, SOL.
    others: Vec<(usize, Pubkey, Vec<u8>, u64)>,
    known: Vec<bool>,
    /// The card's other five leg accounts: address, mint, token program.
    other_legs: Vec<(Pubkey, Pubkey, Pubkey)>,
}

impl RouteGuard {
    /// Also fails if an account of the route signs the outer transaction: the card's
    /// address is the only signer the swap ever sees.
    fn before(
        route: &[AccountInfo],
        config: &Config,
        leg: usize,
        card_key: &Pubkey,
        leg_key: &Pubkey,
        wsol_key: &Pubkey,
    ) -> Result<Self> {
        let mut others: Vec<(usize, Pubkey, Vec<u8>, u64)> = Vec::new();
        let mut known = vec![false; route.len()];
        // The addresses of the card's other five leg accounts. Nothing but the card's
        // own token account may ever sit at one of them.
        let mut other_legs: Vec<(Pubkey, Pubkey, Pubkey)> = Vec::with_capacity(LEGS - 1);
        for j in (0..LEGS).filter(|j| *j != leg) {
            let (m, p) = (config.mints[j], config.token_programs[j]);
            other_legs.push((get_associated_token_address_with_program_id(card_key, &m, &p), m, p));
        }
        for (i, a) in route.iter().enumerate() {
            require!(!a.is_signer, CardError::RouteNamesSigner);
            if a.key() == *leg_key || a.key() == *wsol_key {
                continue;
            }
            // Another leg's address. A route has no business there: if the account
            // does not exist yet the swap could make it and hand it to someone else,
            // which would leave the card unable to close or change hands. If it
            // exists it must be the card's, and it is compared byte for byte below.
            if let Some((_, m, p)) = other_legs.iter().find(|(k, _, _)| *k == a.key()) {
                require!(!a.data_is_empty(), CardError::BadAccounts);
                card_token(a, p, card_key, m)?;
            }
            // Every other token account of this card that the swap could reach.
            if card_owned(a, card_key)? {
                others.push((i, *a.owner, a.try_borrow_data()?.to_vec(), a.lamports()));
                known[i] = true;
            }
        }
        Ok(Self { card_key: *card_key, leg_key: *leg_key, wsol_key: *wsol_key, others, known, other_legs })
    }

    /// Every one of the card's other accounts is as it was.
    fn after(&self, route: &[AccountInfo], config: &Config) -> Result<()> {
        let leg_mints = config.mints;
        for (i, owner, bytes, lamports) in &self.others {
            let a = &route[*i];
            require_keys_eq!(*a.owner, *owner, CardError::CardTampered);
            require!(a.lamports() >= *lamports, CardError::CardTampered);
            let now = a.try_borrow_data()?;
            require!(now.len() == bytes.len(), CardError::CardTampered);
            if leg_mints.iter().any(|m| m.as_ref() == &bytes[..32]) {
                // Another leg's account.
                require!(now[..] == bytes[..], CardError::CardTampered);
            } else {
                // An account for an in-between token of a route with several steps
                // (SOL to USDC to the stock token, say). It may end with more than it
                // started with, never with less, and nothing else in it may change.
                // `sweep` gives such an account, and what is in it, back to the holder.
                require!(now[..64] == bytes[..64] && now[72..] == bytes[72..], CardError::CardTampered);
                let (was, is) = (
                    u64::from_le_bytes(bytes[64..72].try_into().unwrap()),
                    u64::from_le_bytes(now[64..72].try_into().unwrap()),
                );
                require!(is >= was, CardError::CardTampered);
            }
        }
        // An account the swap itself made (or handed to the card) was not in the list
        // above. If it is now a token account of the card it must be the card's alone:
        // `card_owned` fails on a delegate or a close authority.
        for (i, a) in route.iter().enumerate() {
            if a.key() == self.leg_key || a.key() == self.wsol_key {
                continue;
            }
            // Whatever is at another leg's address now is the card's token account
            // for that leg and nothing else, whoever owns the bytes.
            if let Some((_, m, p)) = self.other_legs.iter().find(|(k, _, _)| *k == a.key()) {
                card_token(a, p, &self.card_key, m)?;
            }
            if self.known[i] {
                continue;
            }
            card_owned(a, &self.card_key)?;
        }
        Ok(())
    }
}

/// `x * bps / 10_000`, rounded down.
pub fn share(x: u64, bps: u16) -> Result<u64> {
    let p = (x as u128).checked_mul(bps as u128).ok_or(CardError::Overflow)?;
    Ok((p / BPS as u128) as u64)
}

/// How a pay-in is split: 16% to each stock leg, the rest to SHARP.
pub fn split(lamports: u64) -> Result<[u64; LEGS]> {
    let each = ((lamports as u128).checked_mul(STOCK_BPS as u128).ok_or(CardError::Overflow)? / BPS as u128) as u64;
    let stocks = each.checked_mul(SHARP_LEG as u64).ok_or(CardError::Overflow)?;
    let mut out = [each; LEGS];
    out[SHARP_LEG] = lamports.checked_sub(stocks).ok_or(CardError::Overflow)?;
    Ok(out)
}

fn pay_in<'info>(
    holder: &Signer<'info>,
    card: &mut Account<'info, Card>,
    system_program: &Program<'info, System>,
    lamports: u64,
) -> Result<()> {
    require!(lamports >= MIN_PAY_IN, CardError::TooSmall);
    anchor_lang::system_program::transfer(
        CpiContext::new(
            system_program.key(),
            anchor_lang::system_program::Transfer { from: holder.to_account_info(), to: card.to_account_info() },
        ),
        lamports,
    )?;
    let parts = split(lamports)?;
    for i in 0..LEGS {
        card.pending[i] = card.pending[i].checked_add(parts[i]).ok_or(CardError::Overflow)?;
    }
    card.paid_in = card.paid_in.checked_add(lamports).ok_or(CardError::Overflow)?;
    solvent(card, &card.to_account_info())
}

/// The card account always holds its rent plus every lamport its legs are owed.
fn solvent(card: &Card, card_ai: &AccountInfo) -> Result<()> {
    let waiting = card.pending.iter().try_fold(0u64, |a, p| a.checked_add(*p)).ok_or(CardError::Overflow)?;
    let need = Rent::get()?.minimum_balance(card_ai.data_len()).checked_add(waiting).ok_or(CardError::Overflow)?;
    require!(card_ai.lamports() >= need, CardError::Insolvent);
    Ok(())
}

/// The locked state every card NFT is in from `create_card` on: one token, the account
/// frozen, the config address its delegate for that one token. A frozen account cannot
/// be transferred from, burned from, approved, revoked, re-owned or closed by its
/// owner, and only the delegate can ask Metaplex to thaw it, so nobody but this
/// program can change this state.
fn nft_locked(t: &anchor_spl::token::spl_token::state::Account, lock: &Pubkey) -> Result<()> {
    require!(
        t.amount == 1 && t.is_frozen() && Option::<Pubkey>::from(t.delegate) == Some(*lock) && t.delegated_amount == 1,
        CardError::NftNotLocked
    );
    Ok(())
}

/// Reads the SPL token account `ai`, which must hold mint `mint` for wallet `owner`.
fn nft_account(ai: &AccountInfo, owner: &Pubkey, mint: &Pubkey) -> Result<token::TokenAccount> {
    require_keys_eq!(*ai.owner, token::ID, CardError::BadRecipient);
    let d = ai.try_borrow_data()?;
    let t = token::TokenAccount::try_deserialize(&mut &d[..]).map_err(|_| error!(CardError::BadRecipient))?;
    require!(t.owner == *owner && t.mint == *mint, CardError::BadRecipient);
    Ok(t)
}

/// Metaplex FreezeDelegatedAccount / ThawDelegatedAccount on an NFT token account,
/// signed by the config address as that account's delegate.
#[allow(clippy::too_many_arguments)]
fn tm_lock<'info>(
    op: u8,
    config: &AccountInfo<'info>,
    nft_token: &AccountInfo<'info>,
    edition: &AccountInfo<'info>,
    mint: &AccountInfo<'info>,
    token_program: &AccountInfo<'info>,
    metadata_program: &AccountInfo<'info>,
    seeds: &[&[u8]],
) -> Result<()> {
    let ix = Instruction {
        program_id: METAPLEX_ID,
        accounts: vec![
            AccountMeta::new_readonly(config.key(), true),
            AccountMeta::new(nft_token.key(), false),
            AccountMeta::new_readonly(edition.key(), false),
            AccountMeta::new_readonly(mint.key(), false),
            AccountMeta::new_readonly(token_program.key(), false),
        ],
        data: vec![op],
    };
    invoke_signed(
        &ix,
        &[config.clone(), nft_token.clone(), edition.clone(), mint.clone(), token_program.clone(), metadata_program.clone()],
        &[seeds],
    )?;
    Ok(())
}

/// Extra accounts for a Token-2022 transfer that may run a transfer hook. Every one is
/// passed on, with its writable flag and never as a signer. That includes both token
/// program ids and the card's own address, any of which a hook may list. Passing the
/// card's address here gives a hook nothing: Token-2022 hands the hook the transfer's
/// authority without its signature and strips the signature from any repeat of it.
fn hook_extras<'info>(extras: &[AccountInfo<'info>], metas: &mut Vec<AccountMeta>, infos: &mut Vec<AccountInfo<'info>>) {
    for e in extras {
        metas.push(AccountMeta { pubkey: e.key(), is_signer: false, is_writable: e.is_writable });
        infos.push(e.clone());
    }
}

/// Fails unless the card holds at least `min_tokens` per leg and `min_pending` waiting
/// lamports, measured on the token accounts and the card's lamports.
fn holds_at_least(
    rem: &[AccountInfo],
    cfg: &Config,
    card: &Card,
    card_ai: &AccountInfo,
    min_tokens: &[u64; LEGS],
    min_pending: u64,
) -> Result<()> {
    let held = leg_balances(rem, cfg, card_ai.key, true)?;
    for i in 0..LEGS {
        require!(held[i] >= min_tokens[i], CardError::BelowCheck);
    }
    let waiting = card.pending.iter().try_fold(0u64, |a, p| a.checked_add(*p)).ok_or(CardError::Overflow)?;
    require!(waiting >= min_pending, CardError::BelowCheck);
    // The waiting SOL is really there.
    solvent(card, card_ai)
}

/// Reads a token account that must be the card's alone: right program, right mint,
/// owned by the card, no delegate, no close authority. A frozen account is not refused
/// here: a frozen leg fails in its own transfer and must not stop anything else.
fn card_token(ai: &AccountInfo, program: &Pubkey, card: &Pubkey, mint: &Pubkey) -> Result<u64> {
    require_keys_eq!(*ai.owner, *program, CardError::CardTampered);
    let data = ai.try_borrow_data()?;
    let t = TokenAccount::try_deserialize(&mut &data[..]).map_err(|_| error!(CardError::CardTampered))?;
    require!(
        t.owner == *card
            && t.mint == *mint
            && Option::<Pubkey>::from(t.delegate).is_none()
            && Option::<Pubkey>::from(t.close_authority).is_none(),
        CardError::CardTampered
    );
    Ok(t.amount)
}

/// Whether `ai` is a token account owned by `card`. One that is must carry no delegate
/// and no close authority.
fn card_owned(ai: &AccountInfo, card: &Pubkey) -> Result<bool> {
    if *ai.owner != token::ID && *ai.owner != anchor_spl::token_2022::ID {
        return Ok(false);
    }
    let data = ai.try_borrow_data()?;
    if data.len() < TOKEN_ACCOUNT_LEN || data[32..64] != card.to_bytes() {
        return Ok(false);
    }
    let t = TokenAccount::try_deserialize(&mut &data[..]).map_err(|_| error!(CardError::CardTampered))?;
    require!(
        t.owner == *card
            && Option::<Pubkey>::from(t.delegate).is_none()
            && Option::<Pubkey>::from(t.close_authority).is_none(),
        CardError::CardTampered
    );
    Ok(true)
}

/// The balances of the card's six leg accounts (0 for one that does not exist).
/// `strict` (a check for someone about to receive the card): an account with tokens in
/// it must be the card's alone and must not be frozen.
fn leg_balances(rem: &[AccountInfo], cfg: &Config, card: &Pubkey, strict: bool) -> Result<[u64; LEGS]> {
    require!(rem.len() >= LEGS, CardError::BadAccounts);
    let mut held = [0u64; LEGS];
    for i in 0..LEGS {
        let ai = &rem[i];
        require_keys_eq!(
            ai.key(),
            get_associated_token_address_with_program_id(card, &cfg.mints[i], &cfg.token_programs[i]),
            CardError::BadAccounts
        );
        if ai.data_is_empty() {
            continue;
        }
        require_keys_eq!(*ai.owner, cfg.token_programs[i], CardError::CardTampered);
        let d = ai.try_borrow_data()?;
        let t = TokenAccount::try_deserialize(&mut &d[..]).map_err(|_| error!(CardError::CardTampered))?;
        if strict {
            require!(
                t.owner == *card
                    && t.mint == cfg.mints[i]
                    && Option::<Pubkey>::from(t.delegate).is_none()
                    && Option::<Pubkey>::from(t.close_authority).is_none(),
                CardError::CardTampered
            );
            require!(t.amount == 0 || !t.is_frozen(), CardError::LegFrozen);
        }
        held[i] = t.amount;
    }
    Ok(held)
}

fn borsh_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

/// Metadata and master edition for a one-of-one NFT whose mint and update authority is
/// the config address. Royalties zero, not mutable. `collection` = the collection this
/// item belongs to (not yet verified), or `None` to make the collection NFT itself.
#[allow(clippy::too_many_arguments)]
fn tm_create_nft<'info>(
    metadata: &AccountInfo<'info>,
    edition: &AccountInfo<'info>,
    mint: &AccountInfo<'info>,
    config: &AccountInfo<'info>,
    payer: &AccountInfo<'info>,
    token_program: &AccountInfo<'info>,
    system_program: &AccountInfo<'info>,
    metadata_program: &AccountInfo<'info>,
    name: &str,
    uri: &str,
    collection: Option<Pubkey>,
    seeds: &[&[u8]],
) -> Result<()> {
    let mut data = vec![TM_CREATE_METADATA_V3];
    borsh_str(&mut data, name);
    borsh_str(&mut data, SYMBOL);
    borsh_str(&mut data, uri);
    data.extend_from_slice(&0u16.to_le_bytes()); // seller fee: zero
    // creators: the config address, verified, 100%.
    data.push(1);
    data.extend_from_slice(&1u32.to_le_bytes());
    data.extend_from_slice(config.key.as_ref());
    data.push(1);
    data.push(100);
    match collection {
        Some(key) => {
            data.push(1);
            data.push(0);
            data.extend_from_slice(key.as_ref());
        }
        None => data.push(0),
    }
    data.push(0); // uses: none
    data.push(0); // is_mutable: false
    match collection {
        // The collection NFT itself: a sized collection, starting at 0.
        None => {
            data.push(1);
            data.push(0);
            data.extend_from_slice(&0u64.to_le_bytes());
        }
        Some(_) => data.push(0),
    }
    let ix = Instruction {
        program_id: METAPLEX_ID,
        accounts: vec![
            AccountMeta::new(metadata.key(), false),
            AccountMeta::new_readonly(mint.key(), false),
            AccountMeta::new_readonly(config.key(), true),
            AccountMeta::new(payer.key(), true),
            AccountMeta::new_readonly(config.key(), true),
            AccountMeta::new_readonly(system_program.key(), false),
        ],
        data,
    };
    invoke_signed(
        &ix,
        &[metadata.clone(), mint.clone(), config.clone(), payer.clone(), system_program.clone(), metadata_program.clone()],
        &[seeds],
    )?;

    let mut data = vec![TM_CREATE_MASTER_EDITION_V3, 1];
    data.extend_from_slice(&0u64.to_le_bytes()); // max supply 0: no prints
    let ix = Instruction {
        program_id: METAPLEX_ID,
        accounts: vec![
            AccountMeta::new(edition.key(), false),
            AccountMeta::new(mint.key(), false),
            AccountMeta::new_readonly(config.key(), true),
            AccountMeta::new_readonly(config.key(), true),
            AccountMeta::new(payer.key(), true),
            AccountMeta::new(metadata.key(), false),
            AccountMeta::new_readonly(token_program.key(), false),
            AccountMeta::new_readonly(system_program.key(), false),
        ],
        data,
    };
    invoke_signed(
        &ix,
        &[
            edition.clone(),
            mint.clone(),
            config.clone(),
            payer.clone(),
            metadata.clone(),
            token_program.clone(),
            system_program.clone(),
            metadata_program.clone(),
        ],
        &[seeds],
    )?;
    Ok(())
}

/// Set once at `initialize`. Only `next_number` and `open_cards` ever change.
#[account]
#[derive(InitSpace)]
pub struct Config {
    pub bump: u8,
    /// The five stock mints, then SHARP.
    pub mints: [Pubkey; LEGS],
    pub token_programs: [Pubkey; LEGS],
    pub collection_mint: Pubkey,
    /// The number the next card gets. Starts at 1.
    pub next_number: u64,
    pub open_cards: u64,
    /// A card's metadata address is this plus its number.
    #[max_len(MAX_URI_LEN)]
    pub base_uri: String,
}

/// Everything the card image needs, in one account.
#[account]
#[derive(InitSpace)]
pub struct Card {
    /// Shown as "No. 0001".
    pub number: u64,
    pub nft_mint: Pubkey,
    pub bump: u8,
    /// Raw token amounts in the six leg accounts, as of the last swap, withdrawal or
    /// `sync`. Display only: the token accounts themselves are what the card holds.
    pub amounts: [u64; LEGS],
    /// Lamports waiting to be swapped, per leg.
    pub pending: [u64; LEGS],
    /// Lamports swapped so far, per leg.
    pub spent: [u64; LEGS],
    /// Every lamport ever paid in.
    pub paid_in: u64,
    /// Waiting lamports that went back to a holder through `withdraw`.
    pub refunded: u64,
    pub created_at: i64,
}

/// A holder's standing instruction to one buyer. It holds no SOL or tokens of the card,
/// only its own rent and the fees set aside for the buyer.
#[account]
#[derive(InitSpace)]
pub struct Order {
    pub card: Pubkey,
    /// Who placed it. It works only while this wallet holds the card.
    pub holder: Pubkey,
    /// The only address that can fill it.
    pub buyer: Pubkey,
    /// Lamports still to swap, per leg. 0 once filled.
    pub lamports: [u64; LEGS],
    /// The least raw tokens each leg must bring for the lamports it was placed with.
    pub min_out: [u64; LEGS],
    pub expires_at: i64,
    pub fee_per_leg: u64,
    pub bump: u8,
}

/// A holder's standing instruction to one buyer to sell tokens out of the card. It holds
/// no tokens or SOL of the card, only its own rent and the fees set aside for the buyer.
#[account]
#[derive(InitSpace)]
pub struct SellOrder {
    pub card: Pubkey,
    /// Who placed it and who gets the SOL. It works only while this wallet holds the card.
    pub holder: Pubkey,
    /// The only address that can carry it out.
    pub buyer: Pubkey,
    /// Raw tokens still to sell, per leg. 0 once sold.
    pub tokens: [u64; LEGS],
    /// The least lamports each leg must bring for the tokens it was placed with.
    pub min_sol: [u64; LEGS],
    pub expires_at: i64,
    pub fee_per_leg: u64,
    pub bump: u8,
}

#[derive(Accounts)]
pub struct Initialize<'info> {
    /// The program's upgrade authority.
    #[account(mut)]
    pub authority: Signer<'info>,
    #[account(init, payer = authority, space = 8 + Config::INIT_SPACE, seeds = [CONFIG_SEED], bump)]
    pub config: Box<Account<'info, Config>>,
    #[account(
        init,
        payer = authority,
        seeds = [COLLECTION_SEED],
        bump,
        mint::decimals = 0,
        mint::authority = config,
        mint::freeze_authority = config,
        mint::token_program = token_program
    )]
    pub collection_mint: Box<Account<'info, token::Mint>>,
    #[account(
        init,
        payer = authority,
        associated_token::mint = collection_mint,
        associated_token::authority = config,
        associated_token::token_program = token_program
    )]
    pub collection_token: Box<Account<'info, token::TokenAccount>>,
    /// CHECK: created and checked by the metadata program.
    #[account(mut)]
    pub collection_metadata: UncheckedAccount<'info>,
    /// CHECK: created and checked by the metadata program.
    #[account(mut)]
    pub collection_edition: UncheckedAccount<'info>,
    #[account(constraint = program.programdata_address()? == Some(program_data.key()) @ CardError::NotUpgradeAuthority)]
    pub program: Program<'info, crate::program::SharpCard>,
    #[account(constraint = program_data.upgrade_authority_address == Some(authority.key()) @ CardError::NotUpgradeAuthority)]
    pub program_data: Account<'info, ProgramData>,
    pub token_program: Program<'info, Token>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    /// CHECK: Metaplex Token Metadata.
    #[account(address = METAPLEX_ID)]
    pub metadata_program: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct CreateCard<'info> {
    #[account(mut)]
    pub holder: Signer<'info>,
    #[account(mut, seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    #[account(
        init,
        payer = holder,
        space = 8 + Card::INIT_SPACE,
        seeds = [CARD_SEED, &config.next_number.to_le_bytes()],
        bump
    )]
    pub card: Box<Account<'info, Card>>,
    #[account(
        init,
        payer = holder,
        seeds = [NFT_SEED, &config.next_number.to_le_bytes()],
        bump,
        mint::decimals = 0,
        mint::authority = config,
        mint::freeze_authority = config,
        mint::token_program = token_program
    )]
    pub nft_mint: Box<Account<'info, token::Mint>>,
    #[account(
        init,
        payer = holder,
        associated_token::mint = nft_mint,
        associated_token::authority = holder,
        associated_token::token_program = token_program
    )]
    pub nft_token: Box<Account<'info, token::TokenAccount>>,
    /// CHECK: created and checked by the metadata program.
    #[account(mut)]
    pub metadata: UncheckedAccount<'info>,
    /// CHECK: created and checked by the metadata program.
    #[account(mut)]
    pub edition: UncheckedAccount<'info>,
    /// CHECK: the collection mint fixed at initialize.
    #[account(address = config.collection_mint)]
    pub collection_mint: UncheckedAccount<'info>,
    /// CHECK: checked by the metadata program against the collection mint.
    #[account(mut)]
    pub collection_metadata: UncheckedAccount<'info>,
    /// CHECK: checked by the metadata program against the collection mint.
    pub collection_edition: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    /// CHECK: Metaplex Token Metadata.
    #[account(address = METAPLEX_ID)]
    pub metadata_program: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct TopUp<'info> {
    #[account(mut)]
    pub holder: Signer<'info>,
    #[account(mut, seeds = [CARD_SEED, &card.number.to_le_bytes()], bump = card.bump)]
    pub card: Account<'info, Card>,
    /// The holder's token account with this card's NFT in it.
    #[account(
        constraint = nft_token.mint == card.nft_mint @ CardError::NotHolder,
        constraint = nft_token.owner == holder.key() @ CardError::NotHolder,
        constraint = nft_token.amount == 1 @ CardError::NotHolder
    )]
    pub nft_token: Account<'info, token::TokenAccount>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, Config>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct DepositSharp<'info> {
    pub holder: Signer<'info>,
    #[account(mut, seeds = [CARD_SEED, &card.number.to_le_bytes()], bump = card.bump)]
    pub card: Account<'info, Card>,
    /// The holder's token account with this card's NFT in it.
    #[account(
        constraint = nft_token.mint == card.nft_mint @ CardError::NotHolder,
        constraint = nft_token.owner == holder.key() @ CardError::NotHolder,
        constraint = nft_token.amount == 1 @ CardError::NotHolder
    )]
    pub nft_token: Account<'info, token::TokenAccount>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, Config>,
    /// CHECK: the configured SHARP mint and nothing else.
    #[account(address = config.mints[SHARP_LEG] @ CardError::BadMint)]
    pub sharp_mint: UncheckedAccount<'info>,
    /// The holder's own SHARP: a token account of the SHARP mint whose owner is the
    /// signer. An account the signer is only a delegate of is refused.
    #[account(
        mut,
        constraint = holder_sharp.mint == config.mints[SHARP_LEG] @ CardError::BadMint,
        constraint = holder_sharp.owner == holder.key() @ CardError::NotYourTokens
    )]
    pub holder_sharp: Account<'info, token::TokenAccount>,
    /// CHECK: the card's token account for the SHARP leg; checked in the handler.
    #[account(mut)]
    pub card_sharp: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
}

#[derive(Accounts)]
pub struct SwapLeg<'info> {
    #[account(mut)]
    pub holder: Signer<'info>,
    #[account(mut, seeds = [CARD_SEED, &card.number.to_le_bytes()], bump = card.bump)]
    pub card: Account<'info, Card>,
    #[account(
        constraint = nft_token.mint == card.nft_mint @ CardError::NotHolder,
        constraint = nft_token.owner == holder.key() @ CardError::NotHolder,
        constraint = nft_token.amount == 1 @ CardError::NotHolder
    )]
    pub nft_token: Account<'info, token::TokenAccount>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, Config>,
    /// CHECK: the wrapped SOL mint.
    #[account(address = WSOL_MINT)]
    pub wsol_mint: UncheckedAccount<'info>,
    /// CHECK: the card's wrapped SOL account; address checked in the handler. Created
    /// and closed inside the instruction.
    #[account(mut)]
    pub card_wsol: UncheckedAccount<'info>,
    /// CHECK: the card's token account for this leg; checked in the handler.
    #[account(mut)]
    pub leg_account: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
    /// CHECK: must equal SWAP_PROGRAM_ID; checked in the handler.
    pub swap_program: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct PlaceOrder<'info> {
    #[account(mut)]
    pub holder: Signer<'info>,
    #[account(seeds = [CARD_SEED, &card.number.to_le_bytes()], bump = card.bump)]
    pub card: Account<'info, Card>,
    #[account(
        constraint = nft_token.mint == card.nft_mint @ CardError::NotHolder,
        constraint = nft_token.owner == holder.key() @ CardError::NotHolder,
        constraint = nft_token.amount == 1 @ CardError::NotHolder
    )]
    pub nft_token: Account<'info, token::TokenAccount>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, Config>,
    #[account(
        init,
        payer = holder,
        space = 8 + Order::INIT_SPACE,
        seeds = [ORDER_SEED, card.key().as_ref(), holder.key().as_ref()],
        bump
    )]
    pub order: Account<'info, Order>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct FillLeg<'info> {
    #[account(mut)]
    pub buyer: Signer<'info>,
    #[account(
        mut,
        has_one = buyer @ CardError::NotBuyer,
        has_one = card @ CardError::WrongCard,
        seeds = [ORDER_SEED, card.key().as_ref(), order.holder.as_ref()],
        bump = order.bump
    )]
    pub order: Box<Account<'info, Order>>,
    #[account(mut, seeds = [CARD_SEED, &card.number.to_le_bytes()], bump = card.bump)]
    pub card: Box<Account<'info, Card>>,
    /// The card's NFT, still with the wallet that placed the order.
    #[account(
        constraint = nft_token.mint == card.nft_mint @ CardError::NotHolder,
        constraint = nft_token.owner == order.holder @ CardError::NotHolder,
        constraint = nft_token.amount == 1 @ CardError::NotHolder
    )]
    pub nft_token: Box<Account<'info, token::TokenAccount>>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    /// CHECK: the wrapped SOL mint.
    #[account(address = WSOL_MINT)]
    pub wsol_mint: UncheckedAccount<'info>,
    /// CHECK: the card's wrapped SOL account; address checked in `run_swap`.
    #[account(mut)]
    pub card_wsol: UncheckedAccount<'info>,
    /// CHECK: the card's token account for this leg; checked in `run_swap`.
    #[account(mut)]
    pub leg_account: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
    /// CHECK: must equal SWAP_PROGRAM_ID; checked in `run_swap`.
    pub swap_program: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct Tidy<'info> {
    #[account(mut)]
    pub buyer: Signer<'info>,
    #[account(
        has_one = buyer @ CardError::NotBuyer,
        has_one = card @ CardError::WrongCard,
        seeds = [ORDER_SEED, card.key().as_ref(), order.holder.as_ref()],
        bump = order.bump
    )]
    pub order: Box<Account<'info, Order>>,
    #[account(seeds = [CARD_SEED, &card.number.to_le_bytes()], bump = card.bump)]
    pub card: Box<Account<'info, Card>>,
    /// The card's NFT, still with the wallet that placed the order.
    #[account(
        constraint = nft_token.mint == card.nft_mint @ CardError::NotHolder,
        constraint = nft_token.owner == order.holder @ CardError::NotHolder,
        constraint = nft_token.amount == 1 @ CardError::NotHolder
    )]
    pub nft_token: Box<Account<'info, token::TokenAccount>>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    /// CHECK: an empty token account owned by the card; checked in the handler.
    #[account(mut)]
    pub stray: UncheckedAccount<'info>,
    /// CHECK: the token program that owns `stray`; checked in the handler.
    pub stray_program: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct CloseOrder<'info> {
    pub signer: Signer<'info>,
    #[account(
        mut,
        close = holder,
        has_one = holder @ CardError::NotHolder,
        seeds = [ORDER_SEED, order.card.as_ref(), order.holder.as_ref()],
        bump = order.bump
    )]
    pub order: Account<'info, Order>,
    /// CHECK: the wallet that placed the order; gets everything in it.
    #[account(mut)]
    pub holder: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct PlaceSellOrder<'info> {
    #[account(mut)]
    pub holder: Signer<'info>,
    #[account(seeds = [CARD_SEED, &card.number.to_le_bytes()], bump = card.bump)]
    pub card: Box<Account<'info, Card>>,
    #[account(
        constraint = nft_token.mint == card.nft_mint @ CardError::NotHolder,
        constraint = nft_token.owner == holder.key() @ CardError::NotHolder,
        constraint = nft_token.amount == 1 @ CardError::NotHolder
    )]
    pub nft_token: Box<Account<'info, token::TokenAccount>>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    #[account(
        init,
        payer = holder,
        space = 8 + SellOrder::INIT_SPACE,
        seeds = [SELL_SEED, card.key().as_ref(), holder.key().as_ref()],
        bump
    )]
    pub order: Box<Account<'info, SellOrder>>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct SellLeg<'info> {
    #[account(mut)]
    pub buyer: Signer<'info>,
    #[account(
        mut,
        has_one = buyer @ CardError::NotBuyer,
        has_one = card @ CardError::WrongCard,
        has_one = holder @ CardError::NotHolder,
        seeds = [SELL_SEED, card.key().as_ref(), order.holder.as_ref()],
        bump = order.bump
    )]
    pub order: Box<Account<'info, SellOrder>>,
    /// CHECK: the wallet that placed the order; gets the SOL of the sale.
    #[account(mut)]
    pub holder: UncheckedAccount<'info>,
    #[account(mut, seeds = [CARD_SEED, &card.number.to_le_bytes()], bump = card.bump)]
    pub card: Box<Account<'info, Card>>,
    /// The card's NFT, still with the wallet that placed the order.
    #[account(
        constraint = nft_token.mint == card.nft_mint @ CardError::NotHolder,
        constraint = nft_token.owner == order.holder @ CardError::NotHolder,
        constraint = nft_token.amount == 1 @ CardError::NotHolder
    )]
    pub nft_token: Box<Account<'info, token::TokenAccount>>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    /// CHECK: the wrapped SOL mint.
    #[account(address = WSOL_MINT)]
    pub wsol_mint: UncheckedAccount<'info>,
    /// CHECK: the card's wrapped SOL account; address checked in `run_sell`.
    #[account(mut)]
    pub card_wsol: UncheckedAccount<'info>,
    /// CHECK: the card's token account for this leg; checked in `run_sell`.
    #[account(mut)]
    pub leg_account: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
    /// CHECK: must equal SWAP_PROGRAM_ID; checked in `run_sell`.
    pub swap_program: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct TidySell<'info> {
    #[account(mut)]
    pub buyer: Signer<'info>,
    #[account(
        has_one = buyer @ CardError::NotBuyer,
        has_one = card @ CardError::WrongCard,
        seeds = [SELL_SEED, card.key().as_ref(), order.holder.as_ref()],
        bump = order.bump
    )]
    pub order: Box<Account<'info, SellOrder>>,
    #[account(seeds = [CARD_SEED, &card.number.to_le_bytes()], bump = card.bump)]
    pub card: Box<Account<'info, Card>>,
    /// The card's NFT, still with the wallet that placed the order.
    #[account(
        constraint = nft_token.mint == card.nft_mint @ CardError::NotHolder,
        constraint = nft_token.owner == order.holder @ CardError::NotHolder,
        constraint = nft_token.amount == 1 @ CardError::NotHolder
    )]
    pub nft_token: Box<Account<'info, token::TokenAccount>>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    /// CHECK: an empty token account owned by the card; checked in the handler.
    #[account(mut)]
    pub stray: UncheckedAccount<'info>,
    /// CHECK: the token program that owns `stray`; checked in the handler.
    pub stray_program: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct CloseSellOrder<'info> {
    pub signer: Signer<'info>,
    #[account(
        mut,
        close = holder,
        has_one = holder @ CardError::NotHolder,
        seeds = [SELL_SEED, order.card.as_ref(), order.holder.as_ref()],
        bump = order.bump
    )]
    pub order: Account<'info, SellOrder>,
    /// CHECK: the wallet that placed the order; gets everything in it.
    #[account(mut)]
    pub holder: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct Withdraw<'info> {
    #[account(mut)]
    pub holder: Signer<'info>,
    #[account(mut, seeds = [CARD_SEED, &card.number.to_le_bytes()], bump = card.bump)]
    pub card: Account<'info, Card>,
    #[account(
        constraint = nft_token.mint == card.nft_mint @ CardError::NotHolder,
        constraint = nft_token.owner == holder.key() @ CardError::NotHolder,
        constraint = nft_token.amount == 1 @ CardError::NotHolder
    )]
    pub nft_token: Account<'info, token::TokenAccount>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, Config>,
    pub token_program: Program<'info, Token>,
}

#[derive(Accounts)]
pub struct CloseCard<'info> {
    #[account(mut)]
    pub holder: Signer<'info>,
    #[account(mut, close = holder, seeds = [CARD_SEED, &card.number.to_le_bytes()], bump = card.bump)]
    pub card: Account<'info, Card>,
    #[account(
        mut,
        constraint = nft_token.mint == card.nft_mint @ CardError::NotHolder,
        constraint = nft_token.owner == holder.key() @ CardError::NotHolder,
        constraint = nft_token.amount == 1 @ CardError::NotHolder
    )]
    pub nft_token: Account<'info, token::TokenAccount>,
    #[account(mut, seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, Config>,
    /// CHECK: this card's NFT mint.
    #[account(mut, address = card.nft_mint)]
    pub nft_mint: UncheckedAccount<'info>,
    /// CHECK: checked by the metadata program against the mint.
    #[account(mut)]
    pub metadata: UncheckedAccount<'info>,
    /// CHECK: checked by the metadata program against the mint.
    #[account(mut)]
    pub edition: UncheckedAccount<'info>,
    /// CHECK: checked by the metadata program against the card's collection.
    #[account(mut)]
    pub collection_metadata: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
    /// CHECK: Metaplex Token Metadata.
    #[account(address = METAPLEX_ID)]
    pub metadata_program: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct Sweep<'info> {
    #[account(mut)]
    pub holder: Signer<'info>,
    #[account(seeds = [CARD_SEED, &card.number.to_le_bytes()], bump = card.bump)]
    pub card: Account<'info, Card>,
    #[account(
        constraint = nft_token.mint == card.nft_mint @ CardError::NotHolder,
        constraint = nft_token.owner == holder.key() @ CardError::NotHolder,
        constraint = nft_token.amount == 1 @ CardError::NotHolder
    )]
    pub nft_token: Account<'info, token::TokenAccount>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, Config>,
    /// CHECK: the mint of the stray account; checked in the handler.
    pub mint: UncheckedAccount<'info>,
    /// CHECK: a token account owned by the card; checked in the handler.
    #[account(mut)]
    pub stray: UncheckedAccount<'info>,
    /// CHECK: the holder's token account for that mint; checked in the handler when
    /// tokens move.
    #[account(mut)]
    pub holder_token: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
}

#[derive(Accounts)]
pub struct TransferCard<'info> {
    /// The current holder. Gets the rent of the old NFT token account.
    #[account(mut)]
    pub holder: Signer<'info>,
    /// The new holder. Pays for the new NFT token account if it has to be made.
    #[account(mut)]
    pub recipient: Signer<'info>,
    #[account(seeds = [CARD_SEED, &card.number.to_le_bytes()], bump = card.bump)]
    pub card: Box<Account<'info, Card>>,
    #[account(
        mut,
        constraint = nft_token.mint == card.nft_mint @ CardError::NotHolder,
        constraint = nft_token.owner == holder.key() @ CardError::NotHolder,
        constraint = nft_token.amount == 1 @ CardError::NotHolder
    )]
    pub nft_token: Box<Account<'info, token::TokenAccount>>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    /// CHECK: this card's NFT mint.
    #[account(address = card.nft_mint)]
    pub nft_mint: UncheckedAccount<'info>,
    /// CHECK: the recipient's associated token account for the NFT; address and
    /// contents checked in the handler.
    #[account(mut)]
    pub recipient_token: UncheckedAccount<'info>,
    /// CHECK: checked by the metadata program against the mint.
    pub edition: UncheckedAccount<'info>,
    pub token_program: Program<'info, Token>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
    /// CHECK: Metaplex Token Metadata.
    #[account(address = METAPLEX_ID)]
    pub metadata_program: UncheckedAccount<'info>,
    /// CHECK: the instructions sysvar, by address.
    #[account(address = ix_sysvar::ID)]
    pub instructions: UncheckedAccount<'info>,
}

#[derive(Accounts)]
pub struct Sync<'info> {
    #[account(mut, seeds = [CARD_SEED, &card.number.to_le_bytes()], bump = card.bump)]
    pub card: Account<'info, Card>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, Config>,
}

#[derive(Accounts)]
pub struct CheckCard<'info> {
    #[account(seeds = [CARD_SEED, &card.number.to_le_bytes()], bump = card.bump)]
    pub card: Account<'info, Card>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Account<'info, Config>,
}

#[event]
pub struct CardCreated {
    pub number: u64,
    pub holder: Pubkey,
    pub lamports: u64,
}

#[event]
pub struct ToppedUp {
    pub number: u64,
    pub lamports: u64,
}

#[event]
pub struct SharpDeposited {
    pub number: u64,
    /// Raw units moved in by this call.
    pub amount: u64,
    /// Raw units the card's SHARP account holds after it.
    pub held: u64,
}

#[event]
pub struct OrderPlaced {
    pub number: u64,
    pub buyer: Pubkey,
    pub lamports: [u64; LEGS],
    pub min_out: [u64; LEGS],
    pub expires_at: i64,
}

#[event]
pub struct LegSwapped {
    pub number: u64,
    pub leg: u8,
    pub lamports: u64,
    pub tokens: u64,
}

#[event]
pub struct SellOrderPlaced {
    pub number: u64,
    pub buyer: Pubkey,
    pub tokens: [u64; LEGS],
    pub min_sol: [u64; LEGS],
    pub expires_at: i64,
}

#[event]
pub struct LegSold {
    pub number: u64,
    pub leg: u8,
    pub tokens: u64,
    /// What the sale brought. All of it went to the holder.
    pub lamports: u64,
}

#[event]
pub struct Withdrawn {
    pub number: u64,
    pub bps: u16,
    pub tokens: [u64; LEGS],
    pub lamports: u64,
}

#[event]
pub struct CardTransferred {
    pub number: u64,
    pub from: Pubkey,
    pub to: Pubkey,
}

#[event]
pub struct CardClosed {
    pub number: u64,
    pub lamports: u64,
}

#[error_code]
pub enum CardError {
    #[msg("wrong or missing accounts")]
    BadAccounts,
    #[msg("not a usable mint")]
    BadMint,
    #[msg("SHARP must be a plain SPL token with 6 decimals and no mint or freeze authority")]
    SharpNotFinal,
    #[msg("metadata address is empty or too long")]
    BadUri,
    #[msg("only the program's upgrade authority can initialize")]
    NotUpgradeAuthority,
    #[msg("the signer does not hold this card's NFT")]
    NotHolder,
    #[msg("the card's NFT is not in its locked state")]
    NftNotLocked,
    #[msg("no such leg")]
    BadLeg,
    #[msg("amount is zero")]
    ZeroAmount,
    #[msg("pay-in is below the minimum")]
    TooSmall,
    #[msg("more than this leg has waiting")]
    NotOwed,
    #[msg("not the whitelisted swap program")]
    BadSwapProgram,
    #[msg("the swap route names a signer; only the card may sign")]
    RouteNamesSigner,
    #[msg("the swap spent more than stated, or paid SOL back in")]
    WrongSpend,
    #[msg("a card token account was changed by the swap")]
    CardTampered,
    #[msg("the swap paid less than the minimum")]
    MinOut,
    #[msg("share must be 1 to 10000 basis points")]
    BadBps,
    #[msg("a leg account still holds tokens; withdraw first")]
    CardNotEmpty,
    #[msg("the card holds less than the check asked for")]
    BelowCheck,
    #[msg("the card would hold less SOL than its legs are owed")]
    Insolvent,
    #[msg("arithmetic overflow")]
    Overflow,
    #[msg("a leg account that holds tokens is frozen")]
    LegFrozen,
    #[msg("the recipient is the holder, or the recipient's NFT account is not a clean associated account")]
    BadRecipient,
    #[msg("this is not the card of the stated NFT mint")]
    WrongCard,
    #[msg("transfer_card must be called directly and be the last instruction of the transaction")]
    NotLastInstruction,
    #[msg("the SHARP to deposit is not in a token account the signer owns")]
    NotYourTokens,
    #[msg("the order's expiry must be in the future and at most a day away")]
    BadExpiry,
    #[msg("the order has expired")]
    OrderExpired,
    #[msg("the signer is not this order's buyer")]
    NotBuyer,
    #[msg("the order is still open; only its holder can close it now")]
    OrderStillOpen,
    #[msg("the card's waiting SOL is not what the order was made for; read the card again")]
    OrderChanged,
    #[msg("the order pays the buyer less per leg than the fill asks for")]
    FeeTooLow,
    #[msg("the card holds fewer tokens than the sell order was made for")]
    NotHeld,
    #[msg("the swap took more tokens than ordered, or put some in")]
    WrongSale,
}
