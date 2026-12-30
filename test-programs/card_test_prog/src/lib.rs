//! Test-only program. Never deployed.
//!
//! Two jobs in one program:
//!
//! 1. A stand-in for a swap program (Jupiter in production) that can also misbehave.
//!    Data: [pool bump, ops...]. Accounts: [0] the caller's signer (the card), [1] the
//!    pool address (seeds ["pool"]), then whatever the ops point at. Every op names its
//!    accounts by position in the account list.
//!      0 Take   amount u64, mint, from, to, n, extra...   signer = account 0
//!      1 Give   amount u64, mint, from, to, n, extra...   signer = the pool
//!      2 Approve amount u64, account, delegate             signer = account 0
//!      3 SetOwner account      (new owner = the pool)      signer = account 0
//!      4 SetClose account      (close authority = pool)    signer = account 0
//!      5 Close  account, destination                       signer = account 0
//!      6 Reenter program, n, account..., len u16, data     calls another program
//!      7 SystemTake amount u64, to                          system transfer from account 0
//!      8 SystemGive amount u64, to                          system transfer from the pool
//!
//! 2. A Token-2022 transfer hook (`Execute`). It refuses if any account it is handed
//!    is a signer. With no extra account it allows the transfer. If the first extra
//!    account is the system program it refuses. If it is a token program, or not a
//!    program at all, it allows the transfer. If it is any other program it tries to
//!    call that program (a re-entry attempt).

use anchor_lang::solana_program::{
    account_info::AccountInfo,
    entrypoint::ProgramResult,
    instruction::{AccountMeta, Instruction},
    program::{invoke, invoke_signed},
    program_error::ProgramError,
    system_instruction, system_program,
};
use anchor_lang::prelude::Pubkey;

anchor_lang::declare_id!("EJ7sz5Jgr7xs6bAPPeExrQeydiXQKevZrnYmHqNc5EmE");

pub const POOL_SEED: &[u8] = b"pool";
const TOKEN: Pubkey = anchor_lang::pubkey!("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
const TOKEN_2022: Pubkey = anchor_lang::pubkey!("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");
/// spl-transfer-hook-interface `Execute`.
pub const EXECUTE: [u8; 8] = [105, 37, 101, 197, 75, 251, 102, 26];

#[cfg(not(feature = "no-entrypoint"))]
anchor_lang::solana_program::entrypoint!(process);

struct Reader<'a>(&'a [u8]);
impl Reader<'_> {
    fn u8(&mut self) -> Result<u8, ProgramError> {
        let (h, t) = self.0.split_first().ok_or(ProgramError::InvalidInstructionData)?;
        self.0 = t;
        Ok(*h)
    }
    fn idx(&mut self) -> Result<usize, ProgramError> {
        Ok(self.u8()? as usize)
    }
    fn u64(&mut self) -> Result<u64, ProgramError> {
        if self.0.len() < 8 {
            return Err(ProgramError::InvalidInstructionData);
        }
        let (h, t) = self.0.split_at(8);
        self.0 = t;
        Ok(u64::from_le_bytes(h.try_into().unwrap()))
    }
    fn bytes(&mut self, n: usize) -> Result<Vec<u8>, ProgramError> {
        if self.0.len() < n {
            return Err(ProgramError::InvalidInstructionData);
        }
        let (h, t) = self.0.split_at(n);
        self.0 = t;
        Ok(h.to_vec())
    }
}

fn at<'a, 'b>(accounts: &'a [AccountInfo<'b>], i: usize) -> Result<&'a AccountInfo<'b>, ProgramError> {
    accounts.get(i).ok_or(ProgramError::NotEnoughAccountKeys)
}

pub fn process(program_id: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    if data.len() == 16 && data[..8] == EXECUTE {
        return hook(accounts);
    }
    let mut r = Reader(data);
    let bump = [r.u8()?];
    let seeds: &[&[u8]] = &[POOL_SEED, &bump];
    let auth = at(accounts, 0)?.key;
    let pool = at(accounts, 1)?.key;
    let _ = program_id;
    while !r.0.is_empty() {
        let op = r.u8()?;
        match op {
            0 | 1 => {
                let amount = r.u64()?;
                let (mint, from, to) = (at(accounts, r.idx()?)?, at(accounts, r.idx()?)?, at(accounts, r.idx()?)?);
                let decimals = mint.try_borrow_data()?[44];
                let signer = if op == 0 { auth } else { pool };
                let mut metas = vec![
                    AccountMeta::new(*from.key, false),
                    AccountMeta::new_readonly(*mint.key, false),
                    AccountMeta::new(*to.key, false),
                    AccountMeta::new_readonly(*signer, true),
                ];
                for _ in 0..r.u8()? {
                    let e = at(accounts, r.idx()?)?;
                    metas.push(AccountMeta { pubkey: *e.key, is_signer: false, is_writable: e.is_writable });
                }
                let mut d = vec![12u8];
                d.extend_from_slice(&amount.to_le_bytes());
                d.push(decimals);
                let ix = Instruction { program_id: *mint.owner, accounts: metas, data: d };
                if op == 0 {
                    invoke(&ix, accounts)?;
                } else {
                    invoke_signed(&ix, accounts, &[seeds])?;
                }
            }
            2 => {
                let amount = r.u64()?;
                let (acct, delegate) = (at(accounts, r.idx()?)?, at(accounts, r.idx()?)?);
                let mut d = vec![4u8];
                d.extend_from_slice(&amount.to_le_bytes());
                let ix = Instruction {
                    program_id: *acct.owner,
                    accounts: vec![
                        AccountMeta::new(*acct.key, false),
                        AccountMeta::new_readonly(*delegate.key, false),
                        AccountMeta::new_readonly(*auth, true),
                    ],
                    data: d,
                };
                invoke(&ix, accounts)?;
            }
            3 | 4 => {
                let acct = at(accounts, r.idx()?)?;
                // set_authority: 2 = account owner, 3 = close authority.
                let mut d = vec![6u8, if op == 3 { 2 } else { 3 }, 1];
                d.extend_from_slice(pool.as_ref());
                let ix = Instruction {
                    program_id: *acct.owner,
                    accounts: vec![AccountMeta::new(*acct.key, false), AccountMeta::new_readonly(*auth, true)],
                    data: d,
                };
                invoke(&ix, accounts)?;
            }
            5 => {
                let (acct, dest) = (at(accounts, r.idx()?)?, at(accounts, r.idx()?)?);
                let ix = Instruction {
                    program_id: *acct.owner,
                    accounts: vec![
                        AccountMeta::new(*acct.key, false),
                        AccountMeta::new(*dest.key, false),
                        AccountMeta::new_readonly(*auth, true),
                    ],
                    data: vec![9u8],
                };
                invoke(&ix, accounts)?;
            }
            6 => {
                let program = at(accounts, r.idx()?)?;
                let mut metas = Vec::new();
                for _ in 0..r.u8()? {
                    let a = at(accounts, r.idx()?)?;
                    metas.push(AccountMeta { pubkey: *a.key, is_signer: a.is_signer, is_writable: a.is_writable });
                }
                let len = u16::from_le_bytes(r.bytes(2)?.try_into().unwrap()) as usize;
                let d = r.bytes(len)?;
                invoke(&Instruction { program_id: *program.key, accounts: metas, data: d }, accounts)?;
            }
            7 => {
                let amount = r.u64()?;
                let to = at(accounts, r.idx()?)?;
                invoke(&system_instruction::transfer(auth, to.key, amount), accounts)?;
            }
            8 => {
                let amount = r.u64()?;
                let to = at(accounts, r.idx()?)?;
                invoke_signed(&system_instruction::transfer(pool, to.key, amount), accounts, &[seeds])?;
            }
            _ => return Err(ProgramError::InvalidInstructionData),
        }
    }
    Ok(())
}

/// Accounts: source, mint, destination, authority, validation account, extras.
fn hook(accounts: &[AccountInfo]) -> ProgramResult {
    // A hook must never be handed anybody's signature.
    if accounts.iter().any(|a| a.is_signer) {
        return Err(ProgramError::Custom(0x5161));
    }
    let Some(extra) = accounts.get(5) else { return Ok(()) };
    if *extra.key == system_program::ID {
        return Err(ProgramError::Custom(0xdead));
    }
    // A token program, or an account that is not a program: nothing to do.
    if *extra.key == TOKEN || *extra.key == TOKEN_2022 || !extra.executable {
        return Ok(());
    }
    // Try to call back into the program named by the first extra account, handing it
    // every account this hook was given.
    let metas = accounts[..5]
        .iter()
        .map(|a| AccountMeta { pubkey: *a.key, is_signer: a.is_signer, is_writable: a.is_writable })
        .collect();
    invoke(&Instruction { program_id: *extra.key, accounts: metas, data: vec![0u8; 8] }, accounts)
}
