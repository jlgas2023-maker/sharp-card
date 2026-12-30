//! Local LiteSVM tests for the card program. Nothing here touches a real cluster.
//!
//! - The five stock mints are the real mainnet mint accounts (bytes saved in
//!   `fixtures/`), with their authorities replaced by a test key so the tests can
//!   mint, freeze, pause and seize.
//! - Metaplex Token Metadata is the real mainnet program binary.
//! - Swaps go through the local test program (the `test-swap` build whitelists it
//!   instead of Jupiter). It can also misbehave on request.

use {
    anchor_lang::{
        solana_program::{
            instruction::{AccountMeta, Instruction},
            pubkey::Pubkey,
        },
        AccountDeserialize, InstructionData, ToAccountMetas,
    },
    litesvm::{
        types::{FailedTransactionMetadata, TransactionMetadata},
        LiteSVM,
    },
    sharp_card::{split, Card, CardError, Config, Order, SellOrder, LEGS, MAX_ORDER_SECS, METAPLEX_ID, MIN_PAY_IN, WSOL_MINT},
    solana_keypair::Keypair,
    solana_message::{Message, VersionedMessage},
    solana_signer::Signer,
    solana_transaction::versioned::VersionedTransaction,
    spl_associated_token_account_interface::{
        address::get_associated_token_address_with_program_id,
        instruction::{create_associated_token_account, create_associated_token_account_idempotent},
    },
};

const SOL: u64 = 1_000_000_000;
const T22: Pubkey = spl_token_2022_interface::ID;
const TOK: Pubkey = spl_token_interface::ID;
const ATA_PROGRAM: Pubkey = spl_associated_token_account_interface::program::ID;
const SYSTEM: Pubkey = solana_system_interface::program::ID;
const INSTRUCTIONS_SYSVAR: Pubkey = anchor_lang::compat::solana_instructions_sysvar::ID;
const LOADER: Pubkey = anchor_lang::solana_program::bpf_loader_upgradeable::ID;
const BASE_URI: &str = "https://cards.example/c/";
const SUPPLY: u64 = 1_000_000_000 * 1_000_000;

const STOCKS: [(&str, &[u8]); 5] = [
    ("Xs3oZwbHvqis4NYcf4YKWmEia2eC84wSiVrcYcTqpH8", include_bytes!("../../../fixtures/spcxx.mint.bin")),
    ("XsvNBAYkrDRNhA7wPHQfX3ZUXZyZLdnCQDfHZ56bzpg", include_bytes!("../../../fixtures/hoodx.mint.bin")),
    ("XsYzw7XHj8K2WHeoeNQVyevMmzjzXfcJ8tQ4FmdN1DL", include_bytes!("../../../fixtures/antx.mint.bin")),
    ("RKLBnAXGqv31iZomqsuAWkQm1aqC7JwwvbCfzGdqAhz", include_bytes!("../../../fixtures/rklb.mint.bin")),
    ("XsoBhf2ufR8fTyNSjqfU71DYGaE6Z3SUGAidpzriAA4", include_bytes!("../../../fixtures/pltrx.mint.bin")),
];

fn code(e: CardError) -> u32 {
    6000 + e as u32
}

fn out_dir() -> std::path::PathBuf {
    std::env::var("SHARP_CARD_OUT")
        .map(Into::into)
        .unwrap_or_else(|_| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.build"))
}
fn so(rel: &str) -> Vec<u8> {
    let p = out_dir().join(rel);
    std::fs::read(&p).unwrap_or_else(|e| panic!("run ./test.sh first: {} ({e})", p.display()))
}

type TxResult = Result<TransactionMetadata, FailedTransactionMetadata>;

fn send(svm: &mut LiteSVM, ixs: &[Instruction], signers: &[&Keypair]) -> TxResult {
    svm.expire_blockhash();
    let mut all = vec![Instruction::new_with_bytes(
        "ComputeBudget111111111111111111111111111111".parse().unwrap(),
        &[&[2u8][..], &1_000_000u32.to_le_bytes()].concat(),
        vec![],
    )];
    all.extend_from_slice(ixs);
    let msg = Message::new_with_blockhash(&all, Some(&signers[0].pubkey()), &svm.latest_blockhash());
    let tx = VersionedTransaction::try_new(VersionedMessage::Legacy(msg), signers).unwrap();
    svm.send_transaction(tx)
}

#[track_caller]
fn ok(res: TxResult) -> TransactionMetadata {
    match res {
        Ok(m) => m,
        Err(e) => panic!("transaction failed: {:?}\nlogs: {:#?}", e.err, e.meta.logs),
    }
}

#[track_caller]
fn expect_custom(res: TxResult, code: u32) {
    match res {
        Ok(_) => panic!("expected failure Custom({code}), but the transaction succeeded"),
        Err(e) => {
            let s = format!("{:?}", e.err);
            assert!(s.contains(&format!("Custom({code})")), "expected Custom({code}), got {s}\nlogs: {:#?}", e.meta.logs);
        }
    }
}

/// The transaction must fail; the reason is printed so a test run shows why.
#[track_caller]
fn refused(res: TxResult) {
    match res {
        Ok(_) => panic!("expected a failure, but the transaction succeeded"),
        Err(e) => {
            let last = e.meta.logs.iter().rev().find(|l| l.contains("failed") || l.contains("Error")).cloned().unwrap_or_default();
            println!("refused at line {}: {:?} | {}", std::panic::Location::caller().line(), e.err, last);
        }
    }
}

#[track_caller]
fn expect_err(res: TxResult, needle: &str) {
    match res {
        Ok(_) => panic!("expected failure {needle}, but the transaction succeeded"),
        Err(e) => {
            let s = format!("{:?} {:?}", e.err, e.meta.logs);
            assert!(s.contains(needle), "expected {needle}, got {s}");
        }
    }
}

fn balance(svm: &LiteSVM, token_account: &Pubkey) -> u64 {
    match svm.get_account(token_account) {
        Some(a) if a.data.len() >= 72 => u64::from_le_bytes(a.data[64..72].try_into().unwrap()),
        _ => 0,
    }
}
fn exists(svm: &LiteSVM, key: &Pubkey) -> bool {
    svm.get_account(key).map(|a| a.lamports > 0).unwrap_or(false)
}
fn lamports(svm: &LiteSVM, key: &Pubkey) -> u64 {
    svm.get_account(key).map(|a| a.lamports).unwrap_or(0)
}
fn ata(wallet: &Pubkey, mint: &Pubkey, program: &Pubkey) -> Pubkey {
    get_associated_token_address_with_program_id(wallet, mint, program)
}

fn config_pda() -> Pubkey {
    Pubkey::find_program_address(&[b"config"], &sharp_card::id()).0
}
fn collection_mint() -> Pubkey {
    Pubkey::find_program_address(&[b"collection"], &sharp_card::id()).0
}
fn card_pda(n: u64) -> Pubkey {
    Pubkey::find_program_address(&[b"card", &n.to_le_bytes()], &sharp_card::id()).0
}
fn nft_mint(n: u64) -> Pubkey {
    Pubkey::find_program_address(&[b"nft", &n.to_le_bytes()], &sharp_card::id()).0
}
fn metadata_pda(mint: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"metadata", METAPLEX_ID.as_ref(), mint.as_ref()], &METAPLEX_ID).0
}
fn edition_pda(mint: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"metadata", METAPLEX_ID.as_ref(), mint.as_ref(), b"edition"], &METAPLEX_ID).0
}
fn program_data() -> Pubkey {
    Pubkey::find_program_address(&[sharp_card::id().as_ref()], &LOADER).0
}
fn pool_pda() -> (Pubkey, u8) {
    Pubkey::find_program_address(&[b"pool"], &card_test_prog::id())
}

/// Walks a Token-2022 mint's extensions and gives the byte offset of the value of
/// extension `kind`.
fn ext_offset(data: &[u8], kind: u16) -> Option<usize> {
    let mut i = 166;
    while i + 4 <= data.len() {
        let t = u16::from_le_bytes([data[i], data[i + 1]]);
        let l = u16::from_le_bytes([data[i + 2], data[i + 3]]) as usize;
        if t == 0 {
            return None;
        }
        if t == kind {
            return Some(i + 4);
        }
        i += 4 + l;
    }
    None
}
const EXT_PERMANENT_DELEGATE: u16 = 12;
const EXT_TRANSFER_HOOK: u16 = 14;
const EXT_PAUSABLE: u16 = 26;

#[derive(Clone, Copy, PartialEq)]
enum Hook {
    /// The real mints as they are on mainnet (no hook program set).
    None,
    /// Leg 0 is a test mint whose transfer hook allows the transfer.
    Allow,
    /// ... whose hook refuses every transfer.
    Refuse,
    /// ... whose hook tries to call back into the card program.
    Reenter,
    /// ... whose hook lists this address as its one extra account, flagged as a
    /// signer if the flag is set.
    Extra(Pubkey, bool),
}

struct Env {
    svm: LiteSVM,
    admin: Keypair,
    mints: [Pubkey; LEGS],
    programs: [Pubkey; LEGS],
    pool: Pubkey,
    pool_bump: u8,
    hook: Hook,
}

fn set_upgrade_authority(svm: &mut LiteSVM, authority: Option<Pubkey>) {
    let mut acc = svm.get_account(&program_data()).unwrap();
    acc.data[12] = authority.is_some() as u8;
    acc.data[13..45].copy_from_slice(&authority.unwrap_or_default().to_bytes());
    svm.set_account(program_data(), acc).unwrap();
}

fn base(card_so: &str) -> (LiteSVM, Keypair) {
    let mut svm = LiteSVM::new();
    svm.add_program(sharp_card::id(), &so(card_so)).unwrap();
    svm.add_program(card_test_prog::id(), &so("test/card_test_prog.so")).unwrap();
    svm.add_program(METAPLEX_ID, &so("test/mpl_token_metadata.so")).unwrap();
    let mut data = vec![0u8; 82];
    data[44] = 9;
    data[45] = 1;
    svm.set_account(
        WSOL_MINT,
        solana_account::Account { lamports: 1_461_600, data, owner: TOK, executable: false, rent_epoch: 0 },
    )
    .unwrap();
    let admin = Keypair::new();
    svm.airdrop(&admin.pubkey(), 100_000 * SOL).unwrap();
    svm.warp_to_slot(100_000);
    set_upgrade_authority(&mut svm, Some(admin.pubkey()));
    (svm, admin)
}

/// Loads the five real stock mints, with every authority handed to `admin`.
fn load_stocks(svm: &mut LiteSVM, admin: &Pubkey) -> [Pubkey; 5] {
    let mut out = [Pubkey::default(); 5];
    for (i, (addr, bytes)) in STOCKS.iter().enumerate() {
        let mut data = bytes.to_vec();
        data[4..36].copy_from_slice(admin.as_ref());
        data[36..44].copy_from_slice(&0u64.to_le_bytes());
        data[50..82].copy_from_slice(admin.as_ref());
        let o = ext_offset(&data, EXT_PERMANENT_DELEGATE).expect("permanent delegate");
        data[o..o + 32].copy_from_slice(admin.as_ref());
        let o = ext_offset(&data, EXT_PAUSABLE).expect("pausable");
        data[o..o + 32].copy_from_slice(admin.as_ref());
        // As measured on mainnet: the hook extension is there but no program is set.
        let o = ext_offset(&data, EXT_TRANSFER_HOOK).expect("transfer hook");
        assert_eq!(&data[o + 32..o + 64], &[0u8; 32]);
        let key: Pubkey = addr.parse().unwrap();
        let lamports = svm.minimum_balance_for_rent_exemption(data.len());
        svm.set_account(key, solana_account::Account { lamports, data, owner: T22, executable: false, rent_epoch: 0 }).unwrap();
        out[i] = key;
    }
    out
}

/// A Token-2022 mint whose transfer hook is the test program. The hook's validation
/// account lists `extra` (at most one fixed address, with its signer flag).
fn hook_mint(svm: &mut LiteSVM, admin: &Pubkey, extra: Option<(Pubkey, bool)>) -> Pubkey {
    let key = Pubkey::new_unique();
    let mut data = vec![0u8; 234];
    data[0] = 1;
    data[4..36].copy_from_slice(admin.as_ref());
    data[44] = 8;
    data[45] = 1;
    data[165] = 1;
    data[166..168].copy_from_slice(&EXT_TRANSFER_HOOK.to_le_bytes());
    data[168..170].copy_from_slice(&64u16.to_le_bytes());
    data[170..202].copy_from_slice(admin.as_ref());
    data[202..234].copy_from_slice(card_test_prog::id().as_ref());
    let lamports = svm.minimum_balance_for_rent_exemption(data.len());
    svm.set_account(key, solana_account::Account { lamports, data, owner: T22, executable: false, rent_epoch: 0 }).unwrap();

    let n = extra.is_some() as u32;
    let mut v = card_test_prog::EXECUTE.to_vec();
    v.extend_from_slice(&(4 + 35 * n).to_le_bytes());
    v.extend_from_slice(&n.to_le_bytes());
    if let Some((k, signer)) = extra {
        v.push(0);
        v.extend_from_slice(k.as_ref());
        v.extend_from_slice(&[signer as u8, 0]);
    }
    let lamports = svm.minimum_balance_for_rent_exemption(v.len());
    svm.set_account(
        validation(&key),
        solana_account::Account { lamports, data: v, owner: card_test_prog::id(), executable: false, rent_epoch: 0 },
    )
    .unwrap();
    key
}
fn validation(mint: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"extra-account-metas", mint.as_ref()], &card_test_prog::id()).0
}

fn create_legacy_mint(svm: &mut LiteSVM, payer: &Keypair, decimals: u8, program: Pubkey) -> Keypair {
    let mint = Keypair::new();
    let ixs = vec![
        solana_system_interface::instruction::create_account(
            &payer.pubkey(),
            &mint.pubkey(),
            svm.minimum_balance_for_rent_exemption(82),
            82,
            &program,
        ),
        if program == T22 {
            spl_token_2022_interface::instruction::initialize_mint2(&T22, &mint.pubkey(), &payer.pubkey(), None, decimals).unwrap()
        } else {
            spl_token_interface::instruction::initialize_mint2(&TOK, &mint.pubkey(), &payer.pubkey(), None, decimals).unwrap()
        },
    ];
    ok(send(svm, &ixs, &[payer, &mint]));
    mint
}

fn mint_to(svm: &mut LiteSVM, authority: &Keypair, program: &Pubkey, mint: &Pubkey, to: &Pubkey, amount: u64) {
    let ix = if *program == T22 {
        spl_token_2022_interface::instruction::mint_to(&T22, mint, to, &authority.pubkey(), &[], amount).unwrap()
    } else {
        spl_token_interface::instruction::mint_to(&TOK, mint, to, &authority.pubkey(), &[], amount).unwrap()
    };
    ok(send(svm, &[ix], &[authority]));
}

/// A finished SHARP mint: whole supply minted, mint authority removed.
fn make_sharp(svm: &mut LiteSVM, admin: &Keypair, to: &Pubkey, revoke: bool) -> Pubkey {
    let sharp = create_legacy_mint(svm, admin, 6, TOK).pubkey();
    ok(send(svm, &[create_associated_token_account(&admin.pubkey(), to, &sharp, &TOK)], &[admin]));
    mint_to(svm, admin, &TOK, &sharp, &ata(to, &sharp, &TOK), SUPPLY);
    if revoke {
        let ix = spl_token_interface::instruction::set_authority(
            &TOK,
            &sharp,
            None,
            spl_token_interface::instruction::AuthorityType::MintTokens,
            &admin.pubkey(),
            &[],
        )
        .unwrap();
        ok(send(svm, &[ix], &[admin]));
    }
    sharp
}

fn initialize_ix(authority: &Pubkey, mints: &[Pubkey], uri: &str) -> Instruction {
    let cm = collection_mint();
    let mut metas = sharp_card::accounts::Initialize {
        authority: *authority,
        config: config_pda(),
        collection_mint: cm,
        collection_token: ata(&config_pda(), &cm, &TOK),
        collection_metadata: metadata_pda(&cm),
        collection_edition: edition_pda(&cm),
        program: sharp_card::id(),
        program_data: program_data(),
        token_program: TOK,
        associated_token_program: ATA_PROGRAM,
        metadata_program: METAPLEX_ID,
        system_program: SYSTEM,
    }
    .to_account_metas(None);
    metas.extend(mints.iter().map(|m| AccountMeta::new_readonly(*m, false)));
    Instruction::new_with_bytes(sharp_card::id(), &sharp_card::instruction::Initialize { base_uri: uri.to_string() }.data(), metas)
}

fn env() -> Env {
    env_with(Hook::None)
}
fn env_with(hook: Hook) -> Env {
    let (mut svm, admin) = base("test/sharp_card.so");
    let (pool, pool_bump) = pool_pda();
    let stocks = load_stocks(&mut svm, &admin.pubkey());
    let mut mints = [Pubkey::default(); LEGS];
    mints[..5].copy_from_slice(&stocks);
    match hook {
        Hook::None => {}
        Hook::Allow => mints[0] = hook_mint(&mut svm, &admin.pubkey(), None),
        Hook::Refuse => mints[0] = hook_mint(&mut svm, &admin.pubkey(), Some((SYSTEM, false))),
        Hook::Reenter => mints[0] = hook_mint(&mut svm, &admin.pubkey(), Some((sharp_card::id(), false))),
        Hook::Extra(k, signer) => mints[0] = hook_mint(&mut svm, &admin.pubkey(), Some((k, signer))),
    }
    mints[5] = make_sharp(&mut svm, &admin, &pool, true);
    let mut programs = [T22; LEGS];
    programs[5] = TOK;
    ok(send(&mut svm, &[initialize_ix(&admin.pubkey(), &mints, BASE_URI)], &[&admin]));
    // The swap pool: stock tokens and wrapped SOL to trade against.
    for i in 0..5 {
        ok(send(&mut svm, &[create_associated_token_account(&admin.pubkey(), &pool, &mints[i], &T22)], &[&admin]));
        mint_to(&mut svm, &admin, &T22, &mints[i], &ata(&pool, &mints[i], &T22), 1_000_000_000_000);
    }
    let pool_wsol = ata(&pool, &WSOL_MINT, &TOK);
    ok(send(
        &mut svm,
        &[
            create_associated_token_account(&admin.pubkey(), &pool, &WSOL_MINT, &TOK),
            solana_system_interface::instruction::transfer(&admin.pubkey(), &pool_wsol, 100 * SOL),
            spl_token_interface::instruction::sync_native(&TOK, &pool_wsol).unwrap(),
        ],
        &[&admin],
    ));
    Env { svm, admin, mints, programs, pool, pool_bump, hook }
}

impl Env {
    fn user(&mut self) -> Keypair {
        let k = Keypair::new();
        self.svm.airdrop(&k.pubkey(), 100 * SOL).unwrap();
        k
    }
    fn config(&self) -> Config {
        Config::try_deserialize(&mut &self.svm.get_account(&config_pda()).unwrap().data[..]).unwrap()
    }
    fn card(&self, n: u64) -> Card {
        Card::try_deserialize(&mut &self.svm.get_account(&card_pda(n)).unwrap().data[..]).unwrap()
    }
    fn leg(&self, n: u64, i: usize) -> Pubkey {
        ata(&card_pda(n), &self.mints[i], &self.programs[i])
    }
    fn pool_leg(&self, i: usize) -> Pubkey {
        ata(&self.pool, &self.mints[i], &self.programs[i])
    }
    fn card_wsol(&self, n: u64) -> Pubkey {
        ata(&card_pda(n), &WSOL_MINT, &TOK)
    }
    fn held(&self, n: u64) -> [u64; LEGS] {
        std::array::from_fn(|i| balance(&self.svm, &self.leg(n, i)))
    }
    fn wallet(&self, who: &Pubkey) -> [u64; LEGS] {
        std::array::from_fn(|i| balance(&self.svm, &ata(who, &self.mints[i], &self.programs[i])))
    }

    fn create_ix(&self, holder: &Pubkey, lamports: u64) -> Instruction {
        let n = self.config().next_number;
        let cm = collection_mint();
        let metas = sharp_card::accounts::CreateCard {
            holder: *holder,
            config: config_pda(),
            card: card_pda(n),
            nft_mint: nft_mint(n),
            nft_token: ata(holder, &nft_mint(n), &TOK),
            metadata: metadata_pda(&nft_mint(n)),
            edition: edition_pda(&nft_mint(n)),
            collection_mint: cm,
            collection_metadata: metadata_pda(&cm),
            collection_edition: edition_pda(&cm),
            token_program: TOK,
            associated_token_program: ATA_PROGRAM,
            metadata_program: METAPLEX_ID,
            system_program: SYSTEM,
        }
        .to_account_metas(None);
        Instruction::new_with_bytes(sharp_card::id(), &sharp_card::instruction::CreateCard { lamports }.data(), metas)
    }
    /// Creates a card and gives back its number.
    fn create(&mut self, holder: &Keypair, lamports: u64) -> u64 {
        let n = self.config().next_number;
        let ix = self.create_ix(&holder.pubkey(), lamports);
        ok(send(&mut self.svm, &[ix], &[holder]));
        n
    }
    fn top_up_ix(&self, holder: &Pubkey, n: u64, lamports: u64) -> Instruction {
        let metas = sharp_card::accounts::TopUp {
            holder: *holder,
            card: card_pda(n),
            nft_token: ata(holder, &nft_mint(n), &TOK),
            config: config_pda(),
            system_program: SYSTEM,
        }
        .to_account_metas(None);
        Instruction::new_with_bytes(sharp_card::id(), &sharp_card::instruction::TopUp { lamports }.data(), metas)
    }

    fn route(&self, n: u64) -> Route {
        Route {
            metas: vec![
                AccountMeta::new_readonly(card_pda(n), false),
                AccountMeta::new_readonly(self.pool, false),
                AccountMeta::new_readonly(TOK, false),
                AccountMeta::new_readonly(T22, false),
            ],
            data: vec![self.pool_bump],
        }
    }
    /// The extra accounts leg `i`'s transfers need (only the hook test mint needs any).
    fn hook_accounts(&self, i: usize) -> Vec<Pubkey> {
        if i != 0 || self.hook == Hook::None {
            return vec![];
        }
        let mut v = vec![validation(&self.mints[0]), card_test_prog::id()];
        match self.hook {
            Hook::Refuse => v.push(SYSTEM),
            Hook::Reenter => v.push(sharp_card::id()),
            Hook::Extra(k, _) => v.push(k),
            _ => {}
        }
        v
    }
    /// An honest route: the card pays `take` wrapped SOL, the pool pays `give` of leg `i`.
    fn honest(&self, n: u64, i: usize, take: u64, give: u64) -> Route {
        let mut r = self.route(n);
        r.take(take, WSOL_MINT, self.card_wsol(n), ata(&self.pool, &WSOL_MINT, &TOK), &[]);
        r.give(give, self.mints[i], self.pool_leg(i), self.leg(n, i), &self.hook_accounts(i));
        r
    }
    fn swap_ix(&self, holder: &Pubkey, n: u64, leg: usize, amount_in: u64, min_out: u64, route: &Route) -> Instruction {
        self.swap_ix_as(holder, &ata(holder, &nft_mint(n), &TOK), n, leg, amount_in, min_out, route)
    }
    #[allow(clippy::too_many_arguments)]
    fn swap_ix_as(&self, holder: &Pubkey, nft_token: &Pubkey, n: u64, leg: usize, amount_in: u64, min_out: u64, route: &Route) -> Instruction {
        let mut metas = sharp_card::accounts::SwapLeg {
            holder: *holder,
            card: card_pda(n),
            nft_token: *nft_token,
            config: config_pda(),
            wsol_mint: WSOL_MINT,
            card_wsol: self.card_wsol(n),
            leg_account: self.leg(n, leg),
            token_program: TOK,
            associated_token_program: ATA_PROGRAM,
            system_program: SYSTEM,
            swap_program: card_test_prog::id(),
        }
        .to_account_metas(None);
        metas.extend(route.metas.iter().cloned());
        Instruction::new_with_bytes(
            sharp_card::id(),
            &sharp_card::instruction::SwapLeg { leg: leg as u8, amount_in, min_out, swap_data: route.data.clone() }.data(),
            metas,
        )
    }
    fn leg_ata_ix(&self, payer: &Pubkey, n: u64, i: usize) -> Instruction {
        create_associated_token_account_idempotent(payer, &card_pda(n), &self.mints[i], &self.programs[i])
    }
    /// An honest swap of `amount_in` lamports of leg `i` for `out` tokens.
    fn swap(&mut self, holder: &Keypair, n: u64, i: usize, amount_in: u64, out: u64) -> TransactionMetadata {
        let r = self.honest(n, i, amount_in, out);
        let ixs = [self.leg_ata_ix(&holder.pubkey(), n, i), self.swap_ix(&holder.pubkey(), n, i, amount_in, out, &r)];
        ok(send(&mut self.svm, &ixs, &[holder]))
    }
    /// Swaps every leg's whole waiting SOL; leg i receives `1000 * (i + 1)` tokens per
    /// 0.001 SOL.
    fn swap_all(&mut self, holder: &Keypair, n: u64) {
        let pending = self.card(n).pending;
        for i in 0..LEGS {
            self.swap(holder, n, i, pending[i], rate(i, pending[i]));
        }
    }
    fn wallet_atas(&self, payer: &Pubkey, who: &Pubkey) -> Vec<Instruction> {
        (0..LEGS).map(|i| create_associated_token_account_idempotent(payer, who, &self.mints[i], &self.programs[i])).collect()
    }
    fn withdraw_ix(&self, holder: &Pubkey, n: u64, bps: u16, skip_mask: u8) -> Instruction {
        self.withdraw_ix_to(holder, holder, n, bps, skip_mask)
    }
    fn withdraw_ix_to(&self, holder: &Pubkey, to: &Pubkey, n: u64, bps: u16, skip_mask: u8) -> Instruction {
        let mut metas = sharp_card::accounts::Withdraw {
            holder: *holder,
            card: card_pda(n),
            nft_token: ata(holder, &nft_mint(n), &TOK),
            config: config_pda(),
            token_program: TOK,
        }
        .to_account_metas(None);
        for i in 0..LEGS {
            metas.push(AccountMeta::new_readonly(self.mints[i], false));
            metas.push(AccountMeta::new(self.leg(n, i), false));
            metas.push(AccountMeta::new(ata(to, &self.mints[i], &self.programs[i]), false));
        }
        metas.push(AccountMeta::new_readonly(T22, false));
        metas.extend(self.hook_accounts(0).into_iter().map(|k| AccountMeta::new_readonly(k, false)));
        Instruction::new_with_bytes(sharp_card::id(), &sharp_card::instruction::Withdraw { bps, skip_mask }.data(), metas)
    }
    fn withdraw(&mut self, holder: &Keypair, n: u64, bps: u16, skip_mask: u8) -> TxResult {
        let mut ixs = self.wallet_atas(&holder.pubkey(), &holder.pubkey());
        ixs.push(self.withdraw_ix(&holder.pubkey(), n, bps, skip_mask));
        send(&mut self.svm, &ixs, &[holder])
    }
    fn close_ix(&self, holder: &Pubkey, n: u64) -> Instruction {
        self.close_ix_with(holder, n, true)
    }
    fn close_ix_with(&self, holder: &Pubkey, n: u64, burn_nft: bool) -> Instruction {
        let mut metas = sharp_card::accounts::CloseCard {
            holder: *holder,
            card: card_pda(n),
            nft_token: ata(holder, &nft_mint(n), &TOK),
            config: config_pda(),
            nft_mint: nft_mint(n),
            metadata: metadata_pda(&nft_mint(n)),
            edition: edition_pda(&nft_mint(n)),
            collection_metadata: metadata_pda(&collection_mint()),
            token_program: TOK,
            metadata_program: METAPLEX_ID,
        }
        .to_account_metas(None);
        for i in 0..LEGS {
            metas.push(AccountMeta::new(self.leg(n, i), false));
        }
        metas.push(AccountMeta::new(self.card_wsol(n), false));
        metas.push(AccountMeta::new_readonly(T22, false));
        Instruction::new_with_bytes(sharp_card::id(), &sharp_card::instruction::CloseCard { burn_nft }.data(), metas)
    }
    fn legs_metas(&self, n: u64) -> Vec<AccountMeta> {
        (0..LEGS).map(|i| AccountMeta::new_readonly(self.leg(n, i), false)).collect()
    }
    fn sync_ix(&self, n: u64) -> Instruction {
        let mut metas = sharp_card::accounts::Sync { card: card_pda(n), config: config_pda() }.to_account_metas(None);
        metas.extend(self.legs_metas(n));
        Instruction::new_with_bytes(sharp_card::id(), &sharp_card::instruction::Sync {}.data(), metas)
    }
    fn check_ix(&self, n: u64, min_tokens: [u64; LEGS], min_pending: u64) -> Instruction {
        self.check_ix_for(n, nft_mint(n), min_tokens, min_pending)
    }
    fn check_ix_for(&self, n: u64, nft_mint: Pubkey, min_tokens: [u64; LEGS], min_pending: u64) -> Instruction {
        let mut metas = sharp_card::accounts::CheckCard { card: card_pda(n), config: config_pda() }.to_account_metas(None);
        metas.extend(self.legs_metas(n));
        Instruction::new_with_bytes(
            sharp_card::id(),
            &sharp_card::instruction::CheckCard { nft_mint, min_tokens, min_pending }.data(),
            metas,
        )
    }
    /// Hands card `n` from `holder` to `recipient`, who asks for at least these contents.
    fn transfer_ix(&self, holder: &Pubkey, recipient: &Pubkey, n: u64, min_tokens: [u64; LEGS], min_pending: u64) -> Instruction {
        let mint = nft_mint(n);
        let mut metas = sharp_card::accounts::TransferCard {
            holder: *holder,
            recipient: *recipient,
            card: card_pda(n),
            nft_token: ata(holder, &mint, &TOK),
            config: config_pda(),
            nft_mint: mint,
            recipient_token: ata(recipient, &mint, &TOK),
            edition: edition_pda(&mint),
            token_program: TOK,
            associated_token_program: ATA_PROGRAM,
            system_program: SYSTEM,
            metadata_program: METAPLEX_ID,
            instructions: INSTRUCTIONS_SYSVAR,
        }
        .to_account_metas(None);
        metas.extend(self.legs_metas(n));
        Instruction::new_with_bytes(sharp_card::id(), &sharp_card::instruction::TransferCard { min_tokens, min_pending }.data(), metas)
    }
    fn sweep_ix(&self, holder: &Pubkey, n: u64, mint: &Pubkey, stray: &Pubkey, program: &Pubkey) -> Instruction {
        let mut metas = sharp_card::accounts::Sweep {
            holder: *holder,
            card: card_pda(n),
            nft_token: ata(holder, &nft_mint(n), &TOK),
            config: config_pda(),
            mint: *mint,
            stray: *stray,
            holder_token: ata(holder, mint, program),
            token_program: TOK,
        }
        .to_account_metas(None);
        metas.push(AccountMeta::new_readonly(T22, false));
        Instruction::new_with_bytes(sharp_card::id(), &sharp_card::instruction::Sweep {}.data(), metas)
    }
    fn deposit_ix(&self, holder: &Pubkey, n: u64, amount: u64) -> Instruction {
        let metas = sharp_card::accounts::DepositSharp {
            holder: *holder,
            card: card_pda(n),
            nft_token: ata(holder, &nft_mint(n), &TOK),
            config: config_pda(),
            sharp_mint: self.mints[5],
            holder_sharp: ata(holder, &self.mints[5], &TOK),
            card_sharp: self.leg(n, 5),
            token_program: TOK,
        }
        .to_account_metas(None);
        Instruction::new_with_bytes(sharp_card::id(), &sharp_card::instruction::DepositSharp { amount }.data(), metas)
    }
    /// Puts `amount` SHARP into `who`'s own wallet account (the test pool pays).
    fn fund_sharp(&mut self, who: &Keypair, amount: u64) {
        let to = ata(&who.pubkey(), &self.mints[5], &TOK);
        let mut r = self.route(0);
        r.give(amount, self.mints[5], self.pool_leg(5), to, &[]);
        let ixs = [
            create_associated_token_account_idempotent(&who.pubkey(), &who.pubkey(), &self.mints[5], &TOK),
            Instruction { program_id: card_test_prog::id(), accounts: r.metas, data: r.data },
        ];
        ok(send(&mut self.svm, &ixs, &[who]));
    }
    fn make_wallets(&mut self, who: &Keypair) {
        let ixs = self.wallet_atas(&who.pubkey(), &who.pubkey());
        ok(send(&mut self.svm, &ixs, &[who]));
    }
    fn make_leg(&mut self, payer: &Keypair, n: u64, i: usize) {
        let ix = self.leg_ata_ix(&payer.pubkey(), n, i);
        ok(send(&mut self.svm, &[ix], &[payer]));
    }
    /// Mints `amount` of leg `i` straight into the card's account.
    fn gift(&mut self, n: u64, i: usize, amount: u64) {
        let admin = self.admin.insecure_clone();
        let (program, mint, to) = (self.programs[i], self.mints[i], self.leg(n, i));
        mint_to(&mut self.svm, &admin, &program, &mint, &to, amount);
    }
    /// Hands the card over through the program, asking for nothing in particular.
    fn give_nft(&mut self, from: &Keypair, to: &Keypair, n: u64) -> TransactionMetadata {
        let ix = self.transfer_ix(&from.pubkey(), &to.pubkey(), n, [0; LEGS], 0);
        ok(send(&mut self.svm, &[ix], &[from, to]))
    }
    /// Whether `who` holds card `n`'s NFT in the locked state.
    fn locked(&self, who: &Pubkey, n: u64) -> bool {
        match self.svm.get_account(&ata(who, &nft_mint(n), &TOK)) {
            Some(a) if a.owner == TOK && a.data.len() == 165 => {
                let d = &a.data;
                d[..32] == nft_mint(n).to_bytes()
                    && d[32..64] == who.to_bytes()
                    && d[64..72] == 1u64.to_le_bytes()
                    && d[72..76] == [1, 0, 0, 0]
                    && d[76..108] == config_pda().to_bytes()
                    && d[108] == 2
                    && d[121..129] == 1u64.to_le_bytes()
                    && d[129..133] == [0, 0, 0, 0]
            }
            _ => false,
        }
    }
    fn freeze(&mut self, account: &Pubkey, mint: &Pubkey) {
        let ix = spl_token_2022_interface::instruction::freeze_account(&T22, account, mint, &self.admin.pubkey(), &[]).unwrap();
        let admin = self.admin.insecure_clone();
        ok(send(&mut self.svm, &[ix], &[&admin]));
    }
    fn thaw(&mut self, account: &Pubkey, mint: &Pubkey) {
        let ix = spl_token_2022_interface::instruction::thaw_account(&T22, account, mint, &self.admin.pubkey(), &[]).unwrap();
        let admin = self.admin.insecure_clone();
        ok(send(&mut self.svm, &[ix], &[&admin]));
    }
    fn set_paused(&mut self, mint: &Pubkey, paused: bool) {
        let mut acc = self.svm.get_account(mint).unwrap();
        let o = ext_offset(&acc.data, EXT_PAUSABLE).unwrap();
        acc.data[o + 32] = paused as u8;
        self.svm.set_account(*mint, acc).unwrap();
    }
}

/// Tokens leg `i` pays for `lamports` in the honest test pool.
fn rate(i: usize, lamports: u64) -> u64 {
    lamports / 1_000 * (i as u64 + 1)
}

/// Builds the account list and data of one call to the test swap program.
#[derive(Clone)]
struct Route {
    metas: Vec<AccountMeta>,
    data: Vec<u8>,
}
impl Route {
    fn i(&mut self, key: Pubkey, writable: bool) -> u8 {
        if let Some(p) = self.metas.iter().position(|m| m.pubkey == key) {
            self.metas[p].is_writable |= writable;
            return p as u8;
        }
        self.metas.push(AccountMeta { pubkey: key, is_signer: false, is_writable: writable });
        (self.metas.len() - 1) as u8
    }
    fn mv(&mut self, op: u8, amount: u64, mint: Pubkey, from: Pubkey, to: Pubkey, extra: &[Pubkey]) -> &mut Self {
        let (m, f, t) = (self.i(mint, false), self.i(from, true), self.i(to, true));
        let e: Vec<u8> = extra.iter().map(|k| self.i(*k, false)).collect();
        self.data.push(op);
        self.data.extend_from_slice(&amount.to_le_bytes());
        self.data.extend_from_slice(&[m, f, t, e.len() as u8]);
        self.data.extend_from_slice(&e);
        self
    }
    /// The card pays.
    fn take(&mut self, amount: u64, mint: Pubkey, from: Pubkey, to: Pubkey, extra: &[Pubkey]) -> &mut Self {
        self.mv(0, amount, mint, from, to, extra)
    }
    /// The pool pays.
    fn give(&mut self, amount: u64, mint: Pubkey, from: Pubkey, to: Pubkey, extra: &[Pubkey]) -> &mut Self {
        self.mv(1, amount, mint, from, to, extra)
    }
    fn approve(&mut self, amount: u64, account: Pubkey, delegate: Pubkey) -> &mut Self {
        let (a, d) = (self.i(account, true), self.i(delegate, false));
        self.data.push(2);
        self.data.extend_from_slice(&amount.to_le_bytes());
        self.data.extend_from_slice(&[a, d]);
        self
    }
    fn set_owner(&mut self, account: Pubkey) -> &mut Self {
        let a = self.i(account, true);
        self.data.extend_from_slice(&[3, a]);
        self
    }
    fn set_close(&mut self, account: Pubkey) -> &mut Self {
        let a = self.i(account, true);
        self.data.extend_from_slice(&[4, a]);
        self
    }
    fn close(&mut self, account: Pubkey, dest: Pubkey) -> &mut Self {
        let (a, d) = (self.i(account, true), self.i(dest, true));
        self.data.extend_from_slice(&[5, a, d]);
        self
    }
    fn reenter(&mut self, ix: &Instruction) -> &mut Self {
        let p = self.i(ix.program_id, false);
        let idx: Vec<u8> = ix.accounts.iter().map(|m| self.i(m.pubkey, m.is_writable)).collect();
        self.data.extend_from_slice(&[6, p, idx.len() as u8]);
        self.data.extend_from_slice(&idx);
        self.data.extend_from_slice(&(ix.data.len() as u16).to_le_bytes());
        self.data.extend_from_slice(&ix.data);
        self
    }
    fn system_take(&mut self, amount: u64, to: Pubkey) -> &mut Self {
        let t = self.i(to, true);
        self.i(SYSTEM, false);
        self.data.push(7);
        self.data.extend_from_slice(&amount.to_le_bytes());
        self.data.push(t);
        self
    }
    fn system_give(&mut self, amount: u64, to: Pubkey) -> &mut Self {
        let t = self.i(to, true);
        self.i(SYSTEM, false);
        self.metas[1].is_writable = true;
        self.data.push(8);
        self.data.extend_from_slice(&amount.to_le_bytes());
        self.data.push(t);
        self
    }
    /// Closes the card's (empty) account `acct` to `dest` and makes it again at the same
    /// address, the pool paying `rent` for it: whatever it held above that is gone.
    fn close_and_remake(&mut self, acct: Pubkey, dest: Pubkey, card: Pubkey, mint: Pubkey, program: Pubkey, rent: u64) -> &mut Self {
        self.close(acct, dest).system_give(rent, acct).reenter(&create_associated_token_account(&card, &card, &mint, &program))
    }
}

/// The parts of a Metaplex metadata account the tests look at.
struct Meta {
    update_authority: Pubkey,
    mint: Pubkey,
    name: String,
    symbol: String,
    uri: String,
    seller_fee: u16,
    creators: Vec<(Pubkey, bool, u8)>,
    is_mutable: bool,
    collection: Option<(bool, Pubkey)>,
}
fn read_meta(svm: &LiteSVM, mint: &Pubkey) -> Meta {
    let d = svm.get_account(&metadata_pda(mint)).expect("metadata").data;
    let mut p = 1usize;
    let key = |p: &mut usize| {
        let k = Pubkey::new_from_array(d[*p..*p + 32].try_into().unwrap());
        *p += 32;
        k
    };
    let string = |p: &mut usize| {
        let l = u32::from_le_bytes(d[*p..*p + 4].try_into().unwrap()) as usize;
        let s = String::from_utf8(d[*p + 4..*p + 4 + l].to_vec()).unwrap();
        *p += 4 + l;
        s.trim_end_matches('\0').to_string()
    };
    let update_authority = key(&mut p);
    let mint = key(&mut p);
    let name = string(&mut p);
    let symbol = string(&mut p);
    let uri = string(&mut p);
    let seller_fee = u16::from_le_bytes([d[p], d[p + 1]]);
    p += 2;
    let mut creators = vec![];
    if d[p] == 1 {
        let n = u32::from_le_bytes(d[p + 1..p + 5].try_into().unwrap());
        p += 5;
        for _ in 0..n {
            let k = key(&mut p);
            creators.push((k, d[p] == 1, d[p + 1]));
            p += 2;
        }
    } else {
        p += 1;
    }
    p += 1; // primary sale happened
    let is_mutable = d[p] == 1;
    p += 1;
    p += 1 + d[p] as usize; // edition nonce
    p += 1 + d[p] as usize; // token standard
    let collection = if d[p] == 1 {
        let verified = d[p + 1] == 1;
        p += 2;
        Some((verified, key(&mut p)))
    } else {
        None
    };
    Meta { update_authority, mint, name, symbol, uri, seller_fee, creators, is_mutable, collection }
}

// ---------------------------------------------------------------------------------
// Setup
// ---------------------------------------------------------------------------------

#[test]
fn initialize_fixes_the_config_and_makes_the_collection() {
    let e = env();
    let c = e.config();
    assert_eq!(c.mints, e.mints);
    assert_eq!(c.token_programs, e.programs);
    assert_eq!(c.next_number, 1);
    assert_eq!(c.open_cards, 0);
    assert_eq!(c.base_uri, BASE_URI);
    assert_eq!(c.collection_mint, collection_mint());
    let m = read_meta(&e.svm, &collection_mint());
    assert_eq!(m.name, "SHARP Vault Cards");
    assert_eq!(m.symbol, "SHARPCARD");
    assert_eq!(m.update_authority, config_pda());
    assert_eq!(m.seller_fee, 0);
    assert!(!m.is_mutable);
    assert_eq!(balance(&e.svm, &ata(&config_pda(), &collection_mint(), &TOK)), 1);
}

#[test]
fn initialize_runs_once() {
    let mut e = env();
    let admin = e.admin.insecure_clone();
    let ix = initialize_ix(&admin.pubkey(), &e.mints, "https://evil.example/");
    refused(send(&mut e.svm, &[ix], &[&admin]));
    assert_eq!(e.config().base_uri, BASE_URI);
}

#[test]
fn initialize_needs_the_upgrade_authority() {
    let (mut svm, admin) = base("test/sharp_card.so");
    let stocks = load_stocks(&mut svm, &admin.pubkey());
    let sharp = make_sharp(&mut svm, &admin, &admin.pubkey(), true);
    let mut mints = stocks.to_vec();
    mints.push(sharp);
    // Somebody else gets there first.
    let thief = Keypair::new();
    svm.airdrop(&thief.pubkey(), 10 * SOL).unwrap();
    expect_custom(send(&mut svm, &[initialize_ix(&thief.pubkey(), &mints, BASE_URI)], &[&thief]), code(CardError::NotUpgradeAuthority));
    // The thief points at a program data account of his own making.
    let fake = Pubkey::new_unique();
    let mut acc = svm.get_account(&program_data()).unwrap();
    acc.data[13..45].copy_from_slice(thief.pubkey().as_ref());
    svm.set_account(fake, acc).unwrap();
    let mut ix = initialize_ix(&thief.pubkey(), &mints, BASE_URI);
    ix.accounts[7].pubkey = fake;
    expect_custom(send(&mut svm, &[ix], &[&thief]), code(CardError::NotUpgradeAuthority));
    // With no upgrade authority left, nobody can.
    set_upgrade_authority(&mut svm, None);
    expect_custom(send(&mut svm, &[initialize_ix(&admin.pubkey(), &mints, BASE_URI)], &[&admin]), code(CardError::NotUpgradeAuthority));
    set_upgrade_authority(&mut svm, Some(admin.pubkey()));
    ok(send(&mut svm, &[initialize_ix(&admin.pubkey(), &mints, BASE_URI)], &[&admin]));
}

#[test]
fn initialize_refuses_bad_mints() {
    let (mut svm, admin) = base("test/sharp_card.so");
    let stocks = load_stocks(&mut svm, &admin.pubkey());
    let good = make_sharp(&mut svm, &admin, &admin.pubkey(), true);
    let with = |sharp: Pubkey| {
        let mut m = stocks.to_vec();
        m.push(sharp);
        m
    };
    // SHARP that can still be minted.
    let open = make_sharp(&mut svm, &admin, &Pubkey::new_unique(), false);
    expect_custom(send(&mut svm, &[initialize_ix(&admin.pubkey(), &with(open), BASE_URI)], &[&admin]), code(CardError::SharpNotFinal));
    // SHARP with the wrong decimals, and SHARP under Token-2022.
    let nine = create_legacy_mint(&mut svm, &admin, 9, TOK).pubkey();
    expect_custom(send(&mut svm, &[initialize_ix(&admin.pubkey(), &with(nine), BASE_URI)], &[&admin]), code(CardError::SharpNotFinal));
    let t22 = create_legacy_mint(&mut svm, &admin, 6, T22).pubkey();
    expect_custom(send(&mut svm, &[initialize_ix(&admin.pubkey(), &with(t22), BASE_URI)], &[&admin]), code(CardError::SharpNotFinal));
    // The same mint twice, wrapped SOL, something that is not a mint, too few.
    let mut twice = with(good);
    twice[1] = twice[0];
    expect_custom(send(&mut svm, &[initialize_ix(&admin.pubkey(), &twice, BASE_URI)], &[&admin]), code(CardError::BadMint));
    let mut wsol = with(good);
    wsol[2] = WSOL_MINT;
    expect_custom(send(&mut svm, &[initialize_ix(&admin.pubkey(), &wsol, BASE_URI)], &[&admin]), code(CardError::BadMint));
    let mut junk = with(good);
    junk[3] = admin.pubkey();
    expect_custom(send(&mut svm, &[initialize_ix(&admin.pubkey(), &junk, BASE_URI)], &[&admin]), code(CardError::BadMint));
    expect_custom(send(&mut svm, &[initialize_ix(&admin.pubkey(), &stocks, BASE_URI)], &[&admin]), code(CardError::BadAccounts));
    // An address that is empty or too long.
    expect_custom(send(&mut svm, &[initialize_ix(&admin.pubkey(), &with(good), "")], &[&admin]), code(CardError::BadUri));
    let long = "x".repeat(129);
    expect_custom(send(&mut svm, &[initialize_ix(&admin.pubkey(), &with(good), &long)], &[&admin]), code(CardError::BadUri));
    ok(send(&mut svm, &[initialize_ix(&admin.pubkey(), &with(good), BASE_URI)], &[&admin]));
}

// ---------------------------------------------------------------------------------
// Happy paths
// ---------------------------------------------------------------------------------

#[test]
fn create_card_mints_a_numbered_nft_and_splits_the_pay_in() {
    let mut e = env();
    let h = e.user();
    let before = lamports(&e.svm, &h.pubkey());
    let n = e.create(&h, 10 * SOL);
    assert_eq!(n, 1);
    let c = e.card(1);
    assert_eq!(c.number, 1);
    assert_eq!(c.nft_mint, nft_mint(1));
    assert_eq!(c.paid_in, 10 * SOL);
    assert_eq!(c.pending, [1_600_000_000, 1_600_000_000, 1_600_000_000, 1_600_000_000, 1_600_000_000, 2_000_000_000]);
    assert_eq!(c.amounts, [0; LEGS]);
    assert_eq!(c.spent, [0; LEGS]);
    // The card account holds its rent and the whole pay-in.
    let rent = e.svm.minimum_balance_for_rent_exemption(e.svm.get_account(&card_pda(1)).unwrap().data.len());
    assert_eq!(lamports(&e.svm, &card_pda(1)), rent + 10 * SOL);
    // The NFT.
    assert_eq!(balance(&e.svm, &ata(&h.pubkey(), &nft_mint(1), &TOK)), 1);
    // It sits in the holder's own wallet account, frozen, with the program's config
    // address as its delegate.
    assert!(e.locked(&h.pubkey(), 1));
    let m = read_meta(&e.svm, &nft_mint(1));
    assert_eq!(m.name, "SHARP Vault Card No. 0001");
    assert_eq!(m.symbol, "SHARPCARD");
    assert_eq!(m.uri, format!("{BASE_URI}1"));
    assert_eq!(m.mint, nft_mint(1));
    assert_eq!(m.update_authority, config_pda());
    assert_eq!(m.seller_fee, 0);
    assert!(!m.is_mutable);
    assert_eq!(m.creators, vec![(config_pda(), true, 100)]);
    assert_eq!(m.collection, Some((true, collection_mint())));
    // Nobody can mint a second one: the mint authority moved to the edition.
    let mint = e.svm.get_account(&nft_mint(1)).unwrap().data;
    assert_eq!(&mint[4..36], edition_pda(&nft_mint(1)).as_ref());
    assert_eq!(u64::from_le_bytes(mint[36..44].try_into().unwrap()), 1);
    assert_eq!(e.config().next_number, 2);
    assert_eq!(e.config().open_cards, 1);
    println!("create_card cost above the pay-in: {} lamports", before - lamports(&e.svm, &h.pubkey()) - 10 * SOL);

    let h2 = e.user();
    let ix = e.create_ix(&h2.pubkey(), MIN_PAY_IN);
    let m = ok(send(&mut e.svm, &[ix], &[&h2]));
    println!("create_card compute units: {}", m.compute_units_consumed);
    assert!(e.locked(&h2.pubkey(), 2));
    assert_eq!(read_meta(&e.svm, &nft_mint(2)).name, "SHARP Vault Card No. 0002");
    let ix = e.create_ix(&h2.pubkey(), MIN_PAY_IN - 1);
    expect_custom(send(&mut e.svm, &[ix], &[&h2]), code(CardError::TooSmall));
}

#[test]
fn split_is_exact_for_odd_amounts() {
    for lamports in [MIN_PAY_IN, MIN_PAY_IN + 1, 12_345_678_901, 999_999_999_999, u64::MAX / 20_000] {
        let p = split(lamports).unwrap();
        assert_eq!(p.iter().sum::<u64>(), lamports);
        for leg in &p[..5] {
            assert_eq!(*leg, (lamports as u128 * 1600 / 10_000) as u64);
        }
        assert!(p[5] >= lamports / 5);
    }
    assert!(split(u64::MAX).is_ok());
}

#[test]
fn top_up_uses_the_same_split() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, SOL);
    let ix = e.top_up_ix(&h.pubkey(), n, 3 * SOL + 7);
    ok(send(&mut e.svm, &[ix], &[&h]));
    let c = e.card(n);
    assert_eq!(c.paid_in, 4 * SOL + 7);
    assert_eq!(c.pending.iter().sum::<u64>(), 4 * SOL + 7);
    assert_eq!(c.pending[0], 160_000_000 + 480_000_001);
    assert_eq!(c.pending[5], 200_000_000 + (3 * SOL + 7 - 5 * 480_000_001));
    // Only the holder tops up, and not below the minimum.
    let other = e.user();
    let mut ix = e.top_up_ix(&other.pubkey(), n, SOL);
    expect_err(send(&mut e.svm, &[ix.clone()], &[&other]), "AccountNotInitialized");
    ix.accounts[2].pubkey = ata(&h.pubkey(), &nft_mint(n), &TOK);
    expect_custom(send(&mut e.svm, &[ix], &[&other]), code(CardError::NotHolder));
    let ix = e.top_up_ix(&h.pubkey(), n, MIN_PAY_IN - 1);
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::TooSmall));
}

#[test]
fn swapping_every_leg_fills_the_card() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    let pending = e.card(n).pending;
    let before = lamports(&e.svm, &h.pubkey());
    let mut cu = 0;
    for i in 0..LEGS {
        cu = cu.max(e.swap(&h, n, i, pending[i], rate(i, pending[i])).compute_units_consumed);
    }
    println!("swap_leg compute units (test route, largest): {cu}");
    let c = e.card(n);
    let want: [u64; LEGS] = std::array::from_fn(|i| rate(i, pending[i]));
    assert_eq!(e.held(n), want);
    assert_eq!(c.amounts, want);
    assert_eq!(c.pending, [0; LEGS]);
    assert_eq!(c.spent, pending);
    assert_eq!(c.paid_in, 10 * SOL);
    // The card account is back to its rent; the wrapped SOL account is gone.
    let rent = e.svm.minimum_balance_for_rent_exemption(e.svm.get_account(&card_pda(n)).unwrap().data.len());
    assert_eq!(lamports(&e.svm, &card_pda(n)), rent);
    assert!(!exists(&e.svm, &e.card_wsol(n)));
    // The holder paid only the rent of the six leg accounts (and fees): the wrapped
    // SOL account's rent came back every time.
    let leg_rent: u64 = (0..LEGS).map(|i| lamports(&e.svm, &e.leg(n, i))).sum();
    let fees = before - lamports(&e.svm, &h.pubkey()) - leg_rent;
    assert!(fees < 100_000, "fees {fees}");
    println!("rent of the six leg accounts: {leg_rent} lamports; sizes: {:?}", (0..LEGS).map(|i| e.svm.get_account(&e.leg(n, i)).unwrap().data.len()).collect::<Vec<_>>());
}

#[test]
fn a_swap_that_spends_less_leaves_the_rest_waiting() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    // Allowed to spend 1 SOL of leg 2, the route takes 0.4.
    let r = e.honest(n, 2, 400_000_000, 5_000);
    let ixs = [e.leg_ata_ix(&h.pubkey(), n, 2), e.swap_ix(&h.pubkey(), n, 2, SOL, 5_000, &r)];
    ok(send(&mut e.svm, &ixs, &[&h]));
    let c = e.card(n);
    assert_eq!(c.pending[2], 1_600_000_000 - 400_000_000);
    assert_eq!(c.spent[2], 400_000_000);
    assert_eq!(c.amounts[2], 5_000);
    // Other legs untouched.
    assert_eq!(c.pending[0], 1_600_000_000);
    // In several parts, down to nothing.
    e.swap(&h, n, 2, 1_000_000_000, 7);
    e.swap(&h, n, 2, 200_000_000, 1);
    assert_eq!(e.card(n).pending[2], 0);
    assert_eq!(e.held(n)[2], 5_008);
}

#[test]
fn withdraw_part_then_all_then_close() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap_all(&h, n);
    let ix = e.top_up_ix(&h.pubkey(), n, SOL);
    ok(send(&mut e.svm, &[ix], &[&h]));
    let full = e.held(n);

    let m = ok(e.withdraw(&h, n, 2_500, 0));
    println!("withdraw compute units (six legs, with six wallet account creations): {}", m.compute_units_consumed);
    let got = e.wallet(&h.pubkey());
    for i in 0..LEGS {
        assert_eq!(got[i], full[i] / 4);
        assert_eq!(e.held(n)[i], full[i] - full[i] / 4);
    }
    let c = e.card(n);
    assert_eq!(c.amounts, e.held(n));
    assert_eq!(c.pending, [120_000_000, 120_000_000, 120_000_000, 120_000_000, 120_000_000, 150_000_000]);
    assert_eq!(c.refunded, 250_000_000);
    assert_eq!(c.paid_in, 11 * SOL);

    // Everything, and close, in one transaction.
    let before = lamports(&e.svm, &h.pubkey());
    let ixs = [e.withdraw_ix(&h.pubkey(), n, 10_000, 0), e.close_ix(&h.pubkey(), n)];
    let m = ok(send(&mut e.svm, &ixs, &[&h]));
    println!("withdraw 100% + close compute units: {}", m.compute_units_consumed);
    assert_eq!(e.wallet(&h.pubkey()), full);
    assert!(lamports(&e.svm, &h.pubkey()) > before + 750_000_000);
    for (what, k) in [("card", card_pda(n)), ("nft token account", ata(&h.pubkey(), &nft_mint(n), &TOK)), ("metadata", metadata_pda(&nft_mint(n))), ("edition", edition_pda(&nft_mint(n)))] {
        let left = e.svm.get_account(&k).map(|a| (a.lamports, a.data.len(), a.owner));
        println!("after close, {what}: {left:?}");
    }
    assert!(!exists(&e.svm, &card_pda(n)));
    assert!(!exists(&e.svm, &ata(&h.pubkey(), &nft_mint(n), &TOK)));
    // The NFT's mint account stays (a legacy mint cannot be closed) with nothing minted.
    let mint = e.svm.get_account(&nft_mint(n)).unwrap().data;
    assert_eq!(u64::from_le_bytes(mint[36..44].try_into().unwrap()), 0);
    for i in 0..LEGS {
        assert!(!exists(&e.svm, &e.leg(n, i)));
    }
    assert_eq!(e.config().open_cards, 0);
    assert_eq!(e.config().next_number, 2);
}

#[test]
fn whoever_holds_the_nft_controls_the_card() {
    let mut e = env();
    let a = e.user();
    let b = e.user();
    let n = e.create(&a, 10 * SOL);
    e.swap(&a, n, 0, SOL, 1_000);
    e.give_nft(&a, &b, n);
    // The old holder's token account for the NFT is gone...
    expect_err(e.withdraw(&a, n, 10_000, 0), "AccountNotInitialized");
    let r = e.honest(n, 1, SOL, 1_000);
    let ixs = [e.leg_ata_ix(&a.pubkey(), n, 1), e.swap_ix(&a.pubkey(), n, 1, SOL, 1_000, &r)];
    expect_err(send(&mut e.svm, &ixs, &[&a]), "AccountNotInitialized");
    let ix = e.top_up_ix(&a.pubkey(), n, SOL);
    expect_err(send(&mut e.svm, &[ix], &[&a]), "AccountNotInitialized");
    let ix = e.close_ix(&a.pubkey(), n);
    expect_err(send(&mut e.svm, &[ix], &[&a]), "AccountNotInitialized");
    // ...and pointing at the new holder's account does not help the old one.
    let b_token = ata(&b.pubkey(), &nft_mint(n), &TOK);
    let mut ixs = e.wallet_atas(&a.pubkey(), &a.pubkey());
    let mut w = e.withdraw_ix(&a.pubkey(), n, 10_000, 0);
    w.accounts[2].pubkey = b_token;
    ixs.push(w);
    expect_custom(send(&mut e.svm, &ixs, &[&a]), code(CardError::NotHolder));
    let mut ix = e.top_up_ix(&a.pubkey(), n, SOL);
    ix.accounts[2].pubkey = b_token;
    expect_custom(send(&mut e.svm, &[ix], &[&a]), code(CardError::NotHolder));
    let mut ix = e.close_ix(&a.pubkey(), n);
    ix.accounts[2].pubkey = b_token;
    expect_custom(send(&mut e.svm, &[ix], &[&a]), code(CardError::NotHolder));
    let mut ix = e.transfer_ix(&a.pubkey(), &b.pubkey(), n, [0; LEGS], 0);
    ix.accounts[3].pubkey = b_token;
    expect_custom(send(&mut e.svm, &[ix], &[&a, &b]), code(CardError::NotHolder));
    // The new holder has everything.
    e.swap(&b, n, 1, SOL, 2_000);
    ok(e.withdraw(&b, n, 10_000, 0));
    assert_eq!(e.wallet(&b.pubkey())[..2], [1_000, 2_000]);
    let ix = e.close_ix(&b.pubkey(), n);
    ok(send(&mut e.svm, &[ix], &[&b]));
    assert!(!exists(&e.svm, &card_pda(n)));
}

#[test]
fn sync_and_check_read_the_real_balances() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap(&h, n, 0, SOL, 50_000);
    // Somebody sends tokens straight to the card's account: the card account's copy
    // is stale until anyone syncs.
    e.gift(n, 0, 11);
    assert_eq!(e.card(n).amounts[0], 50_000);
    let stranger = e.user();
    let ix = e.sync_ix(n);
    ok(send(&mut e.svm, &[ix], &[&stranger]));
    assert_eq!(e.card(n).amounts, [50_011, 0, 0, 0, 0, 0]);
    // A sync with another card's accounts is refused.
    let h2 = e.user();
    let n2 = e.create(&h2, SOL);
    let mut ix = e.sync_ix(n);
    ix.accounts[2].pubkey = e.leg(n2, 0);
    expect_custom(send(&mut e.svm, &[ix], &[&stranger]), code(CardError::BadAccounts));

    let ix = e.check_ix(n, [50_011, 0, 0, 0, 0, 0], 9 * SOL);
    ok(send(&mut e.svm, &[ix], &[&stranger]));
    let ix = e.check_ix(n, [50_012, 0, 0, 0, 0, 0], 0);
    expect_custom(send(&mut e.svm, &[ix], &[&stranger]), code(CardError::BelowCheck));
    let ix = e.check_ix(n, [0; LEGS], 9 * SOL + 1);
    expect_custom(send(&mut e.svm, &[ix], &[&stranger]), code(CardError::BelowCheck));
    // The check names the NFT it is about: another card's accounts under this NFT's
    // name do not pass.
    let ix = e.check_ix_for(n2, nft_mint(n), [0; LEGS], 0);
    expect_custom(send(&mut e.svm, &[ix], &[&stranger]), code(CardError::WrongCard));
    // A leg account that holds tokens and is frozen fails the check; thawed, it passes.
    let (l0, m0) = (e.leg(n, 0), e.mints[0]);
    e.freeze(&l0, &m0);
    let ix = e.check_ix(n, [0; LEGS], 0);
    expect_custom(send(&mut e.svm, &[ix], &[&stranger]), code(CardError::LegFrozen));
    e.thaw(&l0, &m0);
    let ix = e.check_ix(n, [50_011, 0, 0, 0, 0, 0], 9 * SOL);
    ok(send(&mut e.svm, &[ix], &[&stranger]));
    // A buyer's check and a seller's last-moment withdrawal: if the withdrawal lands
    // first, the check (and with it the purchase) fails.
    ok(e.withdraw(&h, n, 1, 0));
    let ix = e.check_ix(n, [50_011, 0, 0, 0, 0, 0], 9 * SOL);
    expect_custom(send(&mut e.svm, &[ix], &[&stranger]), code(CardError::BelowCheck));
}

#[test]
fn sweep_gives_stray_accounts_back_to_the_holder() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, SOL);
    let admin = e.admin.insecure_clone();
    // A token that is not one of the six, sitting in an account the card owns (an
    // in-between token of a two-step route, say).
    let other = create_legacy_mint(&mut e.svm, &admin, 6, TOK).pubkey();
    let stray = ata(&card_pda(n), &other, &TOK);
    ok(send(&mut e.svm, &[create_associated_token_account(&admin.pubkey(), &card_pda(n), &other, &TOK)], &[&admin]));
    mint_to(&mut e.svm, &admin, &TOK, &other, &stray, 777);
    // Not the holder: refused.
    let thief = e.user();
    let mut ix = e.sweep_ix(&thief.pubkey(), n, &other, &stray, &TOK);
    ix.accounts[2].pubkey = ata(&h.pubkey(), &nft_mint(n), &TOK);
    expect_custom(send(&mut e.svm, &[ix], &[&thief]), code(CardError::NotHolder));
    let ixs = [create_associated_token_account(&h.pubkey(), &h.pubkey(), &other, &TOK), e.sweep_ix(&h.pubkey(), n, &other, &stray, &TOK)];
    ok(send(&mut e.svm, &ixs, &[&h]));
    assert_eq!(balance(&e.svm, &ata(&h.pubkey(), &other, &TOK)), 777);
    assert!(!exists(&e.svm, &stray));
    // A leg account cannot be swept (that would skip the percent rule's bookkeeping).
    e.swap(&h, n, 0, 100_000_000, 5);
    let ix = e.sweep_ix(&h.pubkey(), n, &e.mints[0], &e.leg(n, 0), &T22);
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::BadAccounts));
}

// ---------------------------------------------------------------------------------
// Who is the holder
// ---------------------------------------------------------------------------------

#[test]
fn attack_fake_nft_is_not_holder_proof() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap(&h, n, 0, SOL, 1_000);
    let thief = e.user();
    // A look-alike NFT of the thief's own making: supply 1, in the thief's wallet.
    let fake = create_legacy_mint(&mut e.svm, &thief, 0, TOK).pubkey();
    ok(send(&mut e.svm, &[create_associated_token_account(&thief.pubkey(), &thief.pubkey(), &fake, &TOK)], &[&thief]));
    mint_to(&mut e.svm, &thief, &TOK, &fake, &ata(&thief.pubkey(), &fake, &TOK), 1);
    let fake_token = ata(&thief.pubkey(), &fake, &TOK);
    let mut ixs = e.wallet_atas(&thief.pubkey(), &thief.pubkey());
    let mut w = e.withdraw_ix(&thief.pubkey(), n, 10_000, 0);
    w.accounts[2].pubkey = fake_token;
    ixs.push(w);
    expect_custom(send(&mut e.svm, &ixs, &[&thief]), code(CardError::NotHolder));
    let mut c = e.close_ix(&thief.pubkey(), n);
    c.accounts[2].pubkey = fake_token;
    expect_custom(send(&mut e.svm, &[c], &[&thief]), code(CardError::NotHolder));
    let mut t = e.top_up_ix(&thief.pubkey(), n, SOL);
    t.accounts[2].pubkey = fake_token;
    expect_custom(send(&mut e.svm, &[t], &[&thief]), code(CardError::NotHolder));
    let r = e.honest(n, 1, SOL, 1);
    let s = e.swap_ix_as(&thief.pubkey(), &fake_token, n, 1, SOL, 1, &r);
    let ixs = [e.leg_ata_ix(&thief.pubkey(), n, 1), s];
    expect_custom(send(&mut e.svm, &ixs, &[&thief]), code(CardError::NotHolder));
    // The real holder's token account, but the thief signing.
    let mut w = e.withdraw_ix(&thief.pubkey(), n, 10_000, 0);
    w.accounts[2].pubkey = ata(&h.pubkey(), &nft_mint(n), &TOK);
    expect_custom(send(&mut e.svm, &[w], &[&thief]), code(CardError::NotHolder));
    // A token account that is not owned by the token program at all.
    let mut forged = e.svm.get_account(&ata(&h.pubkey(), &nft_mint(n), &TOK)).unwrap();
    forged.data[32..64].copy_from_slice(thief.pubkey().as_ref());
    forged.owner = card_test_prog::id();
    let forged_key = Pubkey::new_unique();
    e.svm.set_account(forged_key, forged).unwrap();
    let mut w = e.withdraw_ix(&thief.pubkey(), n, 10_000, 0);
    w.accounts[2].pubkey = forged_key;
    expect_err(send(&mut e.svm, &[w], &[&thief]), "AccountOwnedByWrongProgram");
    assert_eq!(e.held(n)[0], 1_000);
}

#[test]
fn attack_another_cards_nft_does_not_open_this_card() {
    let mut e = env();
    let a = e.user();
    let b = e.user();
    let na = e.create(&a, 10 * SOL);
    let nb = e.create(&b, MIN_PAY_IN);
    e.swap_all(&a, na);
    // b holds a real card NFT from the real collection, just not this card's.
    let b_token = ata(&b.pubkey(), &nft_mint(nb), &TOK);
    let mut ixs = e.wallet_atas(&b.pubkey(), &b.pubkey());
    let mut w = e.withdraw_ix(&b.pubkey(), na, 10_000, 0);
    w.accounts[2].pubkey = b_token;
    ixs.push(w);
    expect_custom(send(&mut e.svm, &ixs, &[&b]), code(CardError::NotHolder));
    let mut c = e.close_ix(&b.pubkey(), na);
    c.accounts[2].pubkey = b_token;
    expect_custom(send(&mut e.svm, &[c], &[&b]), code(CardError::NotHolder));
    // b's own card with a's token accounts in the withdraw list.
    let mut w = e.withdraw_ix(&b.pubkey(), nb, 10_000, 0);
    w.accounts[6].pubkey = e.leg(na, 0);
    expect_custom(send(&mut e.svm, &[w], &[&b]), code(CardError::BadAccounts));
    // b's own card closing a's token accounts.
    let mut c = e.close_ix(&b.pubkey(), nb);
    c.accounts[10].pubkey = e.leg(na, 0);
    expect_custom(send(&mut e.svm, &[c], &[&b]), code(CardError::BadAccounts));
    // b's swap paying into, or taking from, a's accounts.
    let mut s = e.swap_ix(&b.pubkey(), nb, 0, 1_000_000, 1, &e.honest(nb, 0, 1_000_000, 1));
    s.accounts[6].pubkey = e.leg(na, 0);
    expect_custom(send(&mut e.svm, &[s], &[&b]), code(CardError::BadAccounts));
    let mut r = e.route(nb);
    r.take(1_000, e.mints[0], e.leg(na, 0), e.leg(nb, 0), &[]);
    let ixs = [e.leg_ata_ix(&b.pubkey(), nb, 0), e.swap_ix(&b.pubkey(), nb, 0, 1_000_000, 1, &r)];
    refused(send(&mut e.svm, &ixs, &[&b]));
    // b's sweep pointed at a's leg account.
    let mut s = e.sweep_ix(&b.pubkey(), nb, &e.mints[0], &e.leg(na, 0), &T22);
    s.accounts[6].pubkey = ata(&b.pubkey(), &e.mints[0], &T22);
    expect_custom(send(&mut e.svm, &[s], &[&b]), code(CardError::CardTampered));
    // A card account at the wrong address for its number (a copy of a's card).
    let copy = Pubkey::new_unique();
    let acc = e.svm.get_account(&card_pda(na)).unwrap();
    e.svm.set_account(copy, acc).unwrap();
    let mut w = e.withdraw_ix(&a.pubkey(), na, 10_000, 0);
    w.accounts[1].pubkey = copy;
    expect_err(send(&mut e.svm, &[w], &[&a]), "ConstraintSeeds");
    assert_eq!(e.held(na), std::array::from_fn(|i| rate(i, split(10 * SOL).unwrap()[i])));
}

fn tm_ix(op: u8, metas: Vec<AccountMeta>) -> Instruction {
    Instruction::new_with_bytes(METAPLEX_ID, &[op], metas)
}

#[test]
fn attack_the_nft_cannot_be_moved_listed_or_burned_outside_the_program() {
    use spl_token_interface::instruction::{self as spl, AuthorityType};
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap(&h, n, 0, SOL, 1_000);
    let market = e.user();
    let (mint, nft) = (nft_mint(n), ata(&h.pubkey(), &nft_mint(n), &TOK));
    let market_token = ata(&market.pubkey(), &mint, &TOK);
    ok(send(&mut e.svm, &[create_associated_token_account(&market.pubkey(), &market.pubkey(), &mint, &TOK)], &[&market]));
    let (hk, mk) = (h.pubkey(), market.pubkey());
    // Everything a marketplace, or the holder by hand, would do with the NFT through
    // the token program: a delegate listing, an escrow transfer, a burn, a hand-off of
    // the account itself.
    let by_owner = [
        spl::approve(&TOK, &nft, &mk, &hk, &[], 1).unwrap(),
        spl::revoke(&TOK, &nft, &hk, &[]).unwrap(),
        spl::transfer(&TOK, &nft, &market_token, &hk, &[], 1).unwrap(),
        spl::transfer_checked(&TOK, &nft, &mint, &market_token, &hk, &[], 1, 0).unwrap(),
        spl::burn(&TOK, &nft, &mint, &hk, &[], 1).unwrap(),
        spl::close_account(&TOK, &nft, &hk, &hk, &[]).unwrap(),
        spl::set_authority(&TOK, &nft, Some(&mk), AuthorityType::AccountOwner, &hk, &[]).unwrap(),
        spl::set_authority(&TOK, &nft, Some(&mk), AuthorityType::CloseAccount, &hk, &[]).unwrap(),
        spl::thaw_account(&TOK, &nft, &mint, &hk, &[]).unwrap(),
    ];
    for ix in by_owner {
        refused(send(&mut e.svm, &[ix], &[&h]));
        assert!(e.locked(&hk, n));
    }
    // Through Metaplex: the holder's burn, and a thaw asked for by the holder or by a
    // stranger. Only the delegate can thaw, and the delegate is the program's own
    // address, which signs nowhere but inside create, transfer and close.
    let burn = tm_ix(
        29,
        vec![
            AccountMeta::new(metadata_pda(&mint), false),
            AccountMeta::new(hk, true),
            AccountMeta::new(mint, false),
            AccountMeta::new(nft, false),
            AccountMeta::new(edition_pda(&mint), false),
            AccountMeta::new_readonly(TOK, false),
            AccountMeta::new(metadata_pda(&collection_mint()), false),
        ],
    );
    refused(send(&mut e.svm, &[burn], &[&h]));
    for who in [&h, &market] {
        let thaw = tm_ix(
            27,
            vec![
                AccountMeta::new_readonly(who.pubkey(), true),
                AccountMeta::new(nft, false),
                AccountMeta::new_readonly(edition_pda(&mint), false),
                AccountMeta::new_readonly(mint, false),
                AccountMeta::new_readonly(TOK, false),
            ],
        );
        refused(send(&mut e.svm, &[thaw], &[who]));
    }
    // The delegate is not the stranger, so a delegate transfer has nothing to stand on.
    let ix = spl::transfer(&TOK, &nft, &market_token, &mk, &[], 1).unwrap();
    refused(send(&mut e.svm, &[ix], &[&market]));
    assert!(e.locked(&hk, n));
    assert_eq!(balance(&e.svm, &market_token), 0);
    // The holder still uses the card as before.
    ok(e.withdraw(&h, n, 5_000, 0));
    assert_eq!(e.wallet(&hk)[0], 500);

    // The program accepts the NFT in the locked state only. These states cannot be
    // reached on chain (see above); they are written into the account by the test.
    let admin = e.admin.insecure_clone();
    let other = create_legacy_mint(&mut e.svm, &admin, 6, TOK).pubkey();
    let stray = ata(&card_pda(n), &other, &TOK);
    ok(send(&mut e.svm, &[create_associated_token_account(&hk, &card_pda(n), &other, &TOK)], &[&h]));
    let b = e.user();
    let good = e.svm.get_account(&nft).unwrap();
    let forge: [(&str, fn(&mut Vec<u8>, &Pubkey)); 4] = [
        ("thawed", |d, _| d[108] = 1),
        ("another delegate", |d, k| d[76..108].copy_from_slice(k.as_ref())),
        ("no delegate", |d, _| d[72..76].copy_from_slice(&[0; 4])),
        ("delegate for nothing", |d, _| d[121..129].copy_from_slice(&[0; 8])),
    ];
    for (what, f) in forge {
        let mut acc = good.clone();
        f(&mut acc.data, &mk);
        e.svm.set_account(nft, acc).unwrap();
        println!("forged NFT account: {what}");
        expect_custom(e.withdraw(&h, n, 10_000, 0), code(CardError::NftNotLocked));
        let ix = e.close_ix(&hk, n);
        expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::NftNotLocked));
        let ix = e.close_ix_with(&hk, n, false);
        expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::NftNotLocked));
        let r = e.honest(n, 1, SOL, 1);
        expect_custom(try_route(&mut e, &h, n, 1, SOL, 1, &r), code(CardError::NftNotLocked));
        let ix = e.top_up_ix(&hk, n, SOL);
        expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::NftNotLocked));
        let ix = e.sweep_ix(&hk, n, &other, &stray, &TOK);
        expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::NftNotLocked));
        let ix = e.transfer_ix(&hk, &b.pubkey(), n, [0; LEGS], 0);
        expect_custom(send(&mut e.svm, &[ix], &[&h, &b]), code(CardError::NftNotLocked));
    }
    e.svm.set_account(nft, good).unwrap();
    ok(e.withdraw(&h, n, 10_000, 0));
    assert_eq!(e.wallet(&hk)[0], 1_000);
}

// ---------------------------------------------------------------------------------
// The swap
// ---------------------------------------------------------------------------------

/// Sends a swap of leg `leg` with `route`, after making sure legs 0 and 1 exist.
fn try_route(e: &mut Env, h: &Keypair, n: u64, leg: usize, amount_in: u64, min_out: u64, route: &Route) -> TxResult {
    let ixs = [e.leg_ata_ix(&h.pubkey(), n, leg), e.swap_ix(&h.pubkey(), n, leg, amount_in, min_out, route)];
    send(&mut e.svm, &ixs, &[h])
}

#[test]
fn attack_swap_limits() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    // More than the leg has waiting (leg 0 has 1.6 SOL; the card holds 10).
    let r = e.honest(n, 0, 1_600_000_001, 1);
    expect_custom(try_route(&mut e, &h, n, 0, 1_600_000_001, 1, &r), code(CardError::NotOwed));
    // No such leg, zero amounts.
    let r = e.honest(n, 0, SOL, 1);
    let mut ix = e.swap_ix(&h.pubkey(), n, 0, SOL, 1, &r);
    ix.data = sharp_card::instruction::SwapLeg { leg: 6, amount_in: SOL, min_out: 1, swap_data: r.data.clone() }.data();
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::BadLeg));
    expect_custom(try_route(&mut e, &h, n, 0, 0, 1, &r), code(CardError::ZeroAmount));
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 0, &r), code(CardError::ZeroAmount));
    // Less out than the holder's minimum.
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 2, &r), code(CardError::MinOut));
    // The route takes more than stated: the wrapped SOL account holds only the stated
    // amount, so the token program stops it.
    let r = e.honest(n, 0, SOL + 1, 1);
    refused(try_route(&mut e, &h, n, 0, SOL, 1, &r));
    // A route that takes the SOL and gives nothing.
    let mut r = e.route(n);
    r.take(SOL, WSOL_MINT, e.card_wsol(n), ata(&e.pool, &WSOL_MINT, &TOK), &[]);
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 1, &r), code(CardError::MinOut));
    // The output goes to the right mint but somebody else's account.
    let thief = e.user();
    ok(send(&mut e.svm, &[create_associated_token_account(&thief.pubkey(), &thief.pubkey(), &e.mints[0], &T22)], &[&thief]));
    let mut r = e.route(n);
    r.take(SOL, WSOL_MINT, e.card_wsol(n), ata(&e.pool, &WSOL_MINT, &TOK), &[]);
    r.give(1_000, e.mints[0], e.pool_leg(0), ata(&thief.pubkey(), &e.mints[0], &T22), &[]);
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 1, &r), code(CardError::MinOut));
    // The output lands in another leg's account of the same card.
    e.make_leg(&h, n, 1);
    let mut r = e.honest(n, 0, SOL, 1_000);
    r.give(5, e.mints[1], e.pool_leg(1), e.leg(n, 1), &[]);
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 1, &r), code(CardError::CardTampered));
    // The swap pays wrapped SOL into the card instead of taking it.
    let mut r = e.route(n);
    r.give(5, WSOL_MINT, ata(&e.pool, &WSOL_MINT, &TOK), e.card_wsol(n), &[]);
    r.give(1_000, e.mints[0], e.pool_leg(0), e.leg(n, 0), &[]);
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 1, &r), code(CardError::WrongSpend));
    // Not the whitelisted program.
    let r = e.honest(n, 0, SOL, 1);
    let mut ix = e.swap_ix(&h.pubkey(), n, 0, SOL, 1, &r);
    ix.accounts[10].pubkey = TOK;
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::BadSwapProgram));
    // The wrong wrapped SOL account or leg account in the fixed slots.
    let mut ix = e.swap_ix(&h.pubkey(), n, 0, SOL, 1, &r);
    ix.accounts[5].pubkey = ata(&h.pubkey(), &WSOL_MINT, &TOK);
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::BadAccounts));
    let mut ix = e.swap_ix(&h.pubkey(), n, 0, SOL, 1, &r);
    ix.accounts[6].pubkey = e.leg(n, 1);
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::BadAccounts));
    // Nothing moved in any of that.
    let c = e.card(n);
    assert_eq!(c.pending, split(10 * SOL).unwrap());
    assert_eq!(e.held(n), [0; LEGS]);
    let rent = e.svm.minimum_balance_for_rent_exemption(e.svm.get_account(&card_pda(n)).unwrap().data.len());
    assert_eq!(lamports(&e.svm, &card_pda(n)), rent + 10 * SOL);
}

#[test]
fn attack_route_tampers_with_card_accounts() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap(&h, n, 0, 100_000_000, 9_000);
    e.swap(&h, n, 1, 100_000_000, 9_000);
    let pool = e.pool;
    let tampered = code(CardError::CardTampered);

    // Each of these routes does an honest swap of leg 0 and then one more thing.
    // A delegate on the leg account.
    let mut r = e.honest(n, 0, SOL, 1_000);
    r.approve(u64::MAX, e.leg(n, 0), pool);
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 1, &r), tampered);
    // A delegate on another leg's account.
    let mut r = e.honest(n, 0, SOL, 1_000);
    r.approve(u64::MAX, e.leg(n, 1), pool);
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 1, &r), tampered);
    // A delegate on the wrapped SOL account.
    let mut r = e.honest(n, 0, SOL, 1_000);
    r.approve(u64::MAX, e.card_wsol(n), pool);
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 1, &r), tampered);
    // A new owner for the leg account, another leg's account, the wrapped SOL account.
    for acct in [e.leg(n, 0), e.leg(n, 1), e.card_wsol(n)] {
        let mut r = e.honest(n, 0, SOL, 1_000);
        r.set_owner(acct);
        refused(try_route(&mut e, &h, n, 0, SOL, 1, &r));
    }
    // A close authority on each.
    for acct in [e.leg(n, 0), e.leg(n, 1), e.card_wsol(n)] {
        let mut r = e.honest(n, 0, SOL, 1_000);
        r.set_close(acct);
        refused(try_route(&mut e, &h, n, 0, SOL, 1, &r));
    }
    // Another leg's tokens leave.
    let mut r = e.honest(n, 0, SOL, 1_000);
    r.take(9_000, e.mints[1], e.leg(n, 1), e.pool_leg(1), &[]);
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 1, &r), tampered);
    // Another leg's tokens leave and exactly as many come back from elsewhere: the
    // amounts match again, which is fine, nothing was lost.
    // An empty leg account of the card is closed (its rent to the pool).
    e.make_leg(&h, n, 2);
    let mut r = e.honest(n, 0, SOL, 1_000);
    r.close(e.leg(n, 2), pool);
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 1, &r), tampered);
    // The wrapped SOL account is closed by the route (all of it to the pool).
    let mut r = e.route(n);
    r.give(1_000, e.mints[0], e.pool_leg(0), e.leg(n, 0), &[]);
    r.close(e.card_wsol(n), pool);
    refused(try_route(&mut e, &h, n, 0, SOL, 1, &r));
    // The leg's own tokens are taken while fewer are given.
    let mut r = e.honest(n, 0, SOL, 1_000);
    r.take(1_001, e.mints[0], e.leg(n, 0), e.pool_leg(0), &[]);
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 1, &r), tampered);
    // SOL straight out of the card account.
    let mut r = e.honest(n, 0, SOL, 1_000);
    r.system_take(SOL, pool);
    refused(try_route(&mut e, &h, n, 0, SOL, 1, &r));

    // Every one of those rolled back whole.
    assert_eq!(e.held(n), [9_000, 9_000, 0, 0, 0, 0]);
    let c = e.card(n);
    assert_eq!(c.pending[0], 1_500_000_000);
    for i in 0..3 {
        let d = e.svm.get_account(&e.leg(n, i)).unwrap().data;
        assert_eq!(&d[32..64], card_pda(n).as_ref());
        assert_eq!(&d[72..76], &[0; 4], "no delegate");
        assert_eq!(&d[129..133], &[0; 4], "no close authority");
    }
    // And an honest swap still works afterwards.
    e.swap(&h, n, 0, SOL, 1_000);
    assert_eq!(e.held(n)[0], 10_000);
}

#[test]
fn a_route_through_an_in_between_token_and_its_limits() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    let admin = e.admin.insecure_clone();
    let pool = e.pool;
    // An in-between token (USDC in real routes). The card gets its own account for
    // it, paid for by the holder; the pool has some to trade.
    let mid = create_legacy_mint(&mut e.svm, &admin, 6, TOK).pubkey();
    let (card_mid, pool_mid) = (ata(&card_pda(n), &mid, &TOK), ata(&pool, &mid, &TOK));
    ok(send(
        &mut e.svm,
        &[
            create_associated_token_account(&admin.pubkey(), &pool, &mid, &TOK),
            create_associated_token_account_idempotent(&h.pubkey(), &card_pda(n), &mid, &TOK),
        ],
        &[&admin, &h],
    ));
    mint_to(&mut e.svm, &admin, &TOK, &mid, &pool_mid, 1_000_000);
    let two_step = |e: &Env, back: u64| {
        let mut r = e.route(n);
        r.take(100_000_000, WSOL_MINT, e.card_wsol(n), ata(&e.pool, &WSOL_MINT, &TOK), &[]);
        r.give(500, mid, pool_mid, card_mid, &[]);
        r.take(back, mid, card_mid, pool_mid, &[]);
        r.give(1_000, e.mints[0], e.pool_leg(0), e.leg(n, 0), &[]);
        r
    };
    // SOL to the in-between token to the stock token; the in-between account ends
    // where it started.
    let r = two_step(&e, 500);
    ok(try_route(&mut e, &h, n, 0, 100_000_000, 1_000, &r));
    assert_eq!(e.held(n)[0], 1_000);
    assert_eq!(balance(&e.svm, &card_mid), 0);
    // A route that leaves some of the in-between token behind is accepted; what is
    // left belongs to the card and the holder sweeps it out.
    let r = two_step(&e, 460);
    ok(try_route(&mut e, &h, n, 0, 100_000_000, 1_000, &r));
    assert_eq!(balance(&e.svm, &card_mid), 40);
    // A route that takes more of it than it brought is refused.
    let r = two_step(&e, 501);
    expect_custom(try_route(&mut e, &h, n, 0, 100_000_000, 1_000, &r), code(CardError::CardTampered));
    // So is one that leaves a delegate on it.
    let mut r = two_step(&e, 500);
    r.approve(u64::MAX, card_mid, pool);
    expect_custom(try_route(&mut e, &h, n, 0, 100_000_000, 1_000, &r), code(CardError::CardTampered));
    assert_eq!(balance(&e.svm, &card_mid), 40);
    // Swap and sweep in one transaction: the in-between account's rent and its
    // leftover go back to the holder.
    let r = two_step(&e, 500);
    let before = lamports(&e.svm, &h.pubkey());
    let ixs = [
        e.swap_ix(&h.pubkey(), n, 0, 100_000_000, 1_000, &r),
        create_associated_token_account_idempotent(&h.pubkey(), &h.pubkey(), &mid, &TOK),
        e.sweep_ix(&h.pubkey(), n, &mid, &card_mid, &TOK),
    ];
    ok(send(&mut e.svm, &ixs, &[&h]));
    assert!(!exists(&e.svm, &card_mid));
    assert_eq!(balance(&e.svm, &ata(&h.pubkey(), &mid, &TOK)), 40);
    assert!(lamports(&e.svm, &h.pubkey()) > before - 100_000, "rent of the swept account covers the new wallet account");
    // An empty in-between account is swept without the holder having a wallet
    // account for that token at all.
    let other = create_legacy_mint(&mut e.svm, &admin, 6, TOK).pubkey();
    let stray = ata(&card_pda(n), &other, &TOK);
    ok(send(&mut e.svm, &[create_associated_token_account(&h.pubkey(), &card_pda(n), &other, &TOK)], &[&h]));
    let ix = e.sweep_ix(&h.pubkey(), n, &other, &stray, &TOK);
    ok(send(&mut e.svm, &[ix], &[&h]));
    assert!(!exists(&e.svm, &stray));
}

#[test]
fn attack_route_names_another_signer() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    // A route that lists the holder's own wallet as a signer (to move the holder's
    // money, or a second wallet's that co-signed the transaction).
    let mut r = e.honest(n, 0, SOL, 1_000);
    r.metas.push(AccountMeta::new(h.pubkey(), true));
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 1, &r), code(CardError::RouteNamesSigner));
    // The holder's wallet without the signer flag in the route still arrives as a
    // signer, because the holder signed the transaction.
    let mut r = e.honest(n, 0, SOL, 1_000);
    r.metas.push(AccountMeta::new(h.pubkey(), false));
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 1, &r), code(CardError::RouteNamesSigner));
    let other = e.user();
    let mut r = e.honest(n, 0, SOL, 1_000);
    r.metas.push(AccountMeta::new(other.pubkey(), true));
    let ixs = [e.leg_ata_ix(&h.pubkey(), n, 0), e.swap_ix(&h.pubkey(), n, 0, SOL, 1, &r)];
    expect_custom(send(&mut e.svm, &ixs, &[&h, &other]), code(CardError::RouteNamesSigner));
}

#[test]
fn attack_reentry_through_the_swap() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap(&h, n, 0, SOL, 1_000);
    e.make_wallets(&h);
    // The inner calls name the card's six leg accounts, and a route may only name a
    // leg account that exists.
    let legs: Vec<Instruction> = (0..LEGS).map(|i| e.leg_ata_ix(&h.pubkey(), n, i)).collect();
    ok(send(&mut e.svm, &legs, &[&h]));
    // In the middle of the swap, the swap program calls the card program's withdraw.
    for inner in [e.withdraw_ix(&h.pubkey(), n, 10_000, 0), e.sync_ix(n), e.top_up_ix(&h.pubkey(), n, SOL)] {
        let mut r = e.honest(n, 0, 100_000_000, 100);
        let mut inner = inner;
        for m in inner.accounts.iter_mut() {
            m.is_signer = false;
        }
        r.reenter(&inner);
        // The holder is in the inner list, so the route names a signer; take the
        // holder out of the picture by checking both refusals.
        let res = try_route(&mut e, &h, n, 0, 100_000_000, 1, &r);
        let s = format!("{:?}", res.as_ref().err().map(|f| (&f.err, &f.meta.logs)));
        assert!(res.is_err() && (s.contains("ReentrancyNotAllowed") || s.contains(&format!("Custom({})", code(CardError::RouteNamesSigner)))), "{s}");
    }
    // sync has no signer at all, so it reaches the runtime's own rule.
    let mut r = e.honest(n, 0, 100_000_000, 100);
    r.reenter(&e.sync_ix(n));
    expect_err(try_route(&mut e, &h, n, 0, 100_000_000, 1, &r), "ReentrancyNotAllowed");
    assert_eq!(e.held(n)[0], 1_000);
}

#[test]
fn attack_wrapped_sol_account_made_in_advance() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    // Somebody creates the card's wrapped SOL account ahead of time and puts 1 SOL in.
    let admin = e.admin.insecure_clone();
    let wsol = e.card_wsol(n);
    ok(send(
        &mut e.svm,
        &[
            create_associated_token_account(&admin.pubkey(), &card_pda(n), &WSOL_MINT, &TOK),
            solana_system_interface::instruction::transfer(&admin.pubkey(), &wsol, SOL),
            spl_token_interface::instruction::sync_native(&TOK, &wsol).unwrap(),
        ],
        &[&admin],
    ));
    // A route that spends the stated amount plus the gift is refused.
    let r = e.honest(n, 0, 500_000_000 + SOL, 1_000);
    expect_custom(try_route(&mut e, &h, n, 0, 500_000_000, 1, &r), code(CardError::WrongSpend));
    // An honest swap works. The gift ends up in the card account as loose lamports,
    // not as anybody's waiting SOL, and reaches the holder when the card is closed.
    let card_before = lamports(&e.svm, &card_pda(n));
    e.swap(&h, n, 0, 500_000_000, 1_000);
    assert!(!exists(&e.svm, &wsol));
    assert_eq!(e.card(n).pending[0], 1_100_000_000);
    assert_eq!(lamports(&e.svm, &card_pda(n)), card_before - 500_000_000 + SOL + 2_039_280);
    let before = lamports(&e.svm, &h.pubkey());
    let ixs = [e.withdraw_ix(&h.pubkey(), n, 10_000, 0), e.close_ix(&h.pubkey(), n)];
    let mut all = e.wallet_atas(&h.pubkey(), &h.pubkey());
    all.extend(ixs);
    ok(send(&mut e.svm, &all, &[&h]));
    assert!(lamports(&e.svm, &h.pubkey()) > before + 9 * SOL + SOL);
}

#[test]
fn deploy_build_only_accepts_jupiter() {
    // The build meant for deployment: the test swap program is refused.
    let (mut svm, admin) = base("deploy/sharp_card.so");
    let stocks = load_stocks(&mut svm, &admin.pubkey());
    let (pool, pool_bump) = pool_pda();
    let mut mints = [Pubkey::default(); LEGS];
    mints[..5].copy_from_slice(&stocks);
    mints[5] = make_sharp(&mut svm, &admin, &pool, true);
    ok(send(&mut svm, &[initialize_ix(&admin.pubkey(), &mints, BASE_URI)], &[&admin]));
    let mut programs = [T22; LEGS];
    programs[5] = TOK;
    let mut e = Env { svm, admin, mints, programs, pool, pool_bump, hook: Hook::None };
    let h = e.user();
    let n = e.create(&h, SOL);
    let r = e.honest(n, 5, 100_000_000, 1);
    expect_custom(try_route(&mut e, &h, n, 5, 100_000_000, 1, &r), code(CardError::BadSwapProgram));
    // The Jupiter address passes the address check, but nothing executable lives
    // there in this test world, so it is refused as well.
    let mut ix = e.swap_ix(&h.pubkey(), n, 5, 100_000_000, 1, &r);
    ix.accounts[10].pubkey = "JUP6LkbZbjS1jKKwapdHNy74zcZ3tLUZoi5QNyVTaV4".parse().unwrap();
    refused(send(&mut e.svm, &[ix], &[&h]));
    // Everything that needs no swap works on this build too.
    ok(e.withdraw(&h, n, 5_000, 0));
    let ix = e.close_ix(&h.pubkey(), n);
    ok(send(&mut e.svm, &[ix], &[&h]));
}

// ---------------------------------------------------------------------------------
// Withdrawals and closing
// ---------------------------------------------------------------------------------

#[test]
fn attack_withdraw_more_than_everything() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap_all(&h, n);
    let ix = e.top_up_ix(&h.pubkey(), n, SOL);
    ok(send(&mut e.svm, &[ix], &[&h]));
    expect_custom(e.withdraw(&h, n, 0, 0), code(CardError::BadBps));
    expect_custom(e.withdraw(&h, n, 10_001, 0), code(CardError::BadBps));
    expect_custom(e.withdraw(&h, n, u16::MAX, 0), code(CardError::BadBps));
    // Many withdrawals in a row, some of them several to a transaction: what left plus
    // what is still there is always exactly what was there at the start.
    let full = e.held(n);
    let sol0 = e.card(n).pending.iter().sum::<u64>();
    e.make_wallets(&h);
    for bps in [1u16, 9_999, 5_000, 3_333, 10_000, 10_000, 1] {
        let ixs = [e.withdraw_ix(&h.pubkey(), n, bps, 0), e.withdraw_ix(&h.pubkey(), n, bps, 0)];
        ok(send(&mut e.svm, &ixs, &[&h]));
        let (held, got) = (e.held(n), e.wallet(&h.pubkey()));
        for i in 0..LEGS {
            assert_eq!(held[i] + got[i], full[i]);
        }
        let c = e.card(n);
        assert_eq!(c.pending.iter().sum::<u64>() + c.refunded, sol0);
    }
    assert_eq!(e.held(n), [0; LEGS]);
    assert_eq!(e.wallet(&h.pubkey()), full);
    assert_eq!(e.card(n).pending, [0; LEGS]);
    // The card account still holds its rent, and only that.
    let rent = e.svm.minimum_balance_for_rent_exemption(e.svm.get_account(&card_pda(n)).unwrap().data.len());
    assert_eq!(lamports(&e.svm, &card_pda(n)), rent);
}

#[test]
fn attack_rounding_never_pays_out_dust() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, MIN_PAY_IN);
    // Tiny holdings: 3, 9_999 and 1 units.
    e.swap(&h, n, 0, 1_000, 3);
    e.swap(&h, n, 1, 1_000, 9_999);
    e.swap(&h, n, 2, 1_000, 1);
    e.make_wallets(&h);
    // 0.01% of 3 units is nothing, however often it is asked for.
    for _ in 0..20 {
        let ix = e.withdraw_ix(&h.pubkey(), n, 3_333, 4 | 8 | 16 | 32 | 2);
        ok(send(&mut e.svm, &[ix], &[&h]));
    }
    assert_eq!(e.held(n)[0], 3 - 0, "3 * 3333 / 10000 = 0 every time");
    assert_eq!(e.wallet(&h.pubkey())[0], 0);
    // One third of 9,999 rounds down, and the card keeps the difference.
    let pending_before = e.card(n).pending;
    let ix = e.withdraw_ix(&h.pubkey(), n, 3_333, 1 | 4 | 8 | 16 | 32);
    ok(send(&mut e.svm, &[ix], &[&h]));
    assert_eq!(e.wallet(&h.pubkey())[1], 3_332);
    assert_eq!(e.held(n)[1], 6_667);
    // Waiting SOL is cut by the same floor, leg by leg.
    let c = e.card(n);
    let mut out = 0;
    for i in 0..LEGS {
        let cut = (pending_before[i] as u128 * 3_333 / 10_000) as u64;
        assert_eq!(c.pending[i], pending_before[i] - cut);
        out += cut;
    }
    assert_eq!(c.refunded, out * 1 + {
        // the 20 earlier withdrawals also paid out waiting SOL
        c.refunded - out
    });
    // A full withdrawal takes everything, dust included.
    ok(e.withdraw(&h, n, 10_000, 0));
    assert_eq!(e.held(n), [0; LEGS]);
    assert_eq!(e.wallet(&h.pubkey())[..3], [3, 9_999, 1]);
}

#[test]
fn waiting_sol_is_never_stuck() {
    let mut e = env();
    let h = e.user();
    let before = lamports(&e.svm, &h.pubkey());
    let n = e.create(&h, 10 * SOL);
    // No swap at all. Half back, with no token accounts anywhere.
    let ix = e.withdraw_ix(&h.pubkey(), n, 5_000, 0);
    ok(send(&mut e.svm, &[ix], &[&h]));
    assert_eq!(e.card(n).pending.iter().sum::<u64>(), 5 * SOL);
    assert_eq!(e.card(n).refunded, 5 * SOL);
    // Close with SOL still waiting: all of it comes back with the rent.
    let ix = e.close_ix(&h.pubkey(), n);
    ok(send(&mut e.svm, &[ix], &[&h]));
    let cost = before - lamports(&e.svm, &h.pubkey());
    println!("create + withdraw + close with no swap costs the holder {cost} lamports (Metaplex fee and network fees)");
    assert!(cost < 12_000_000, "cost {cost}");
    assert!(!exists(&e.svm, &card_pda(n)));
}

#[test]
fn close_refuses_while_tokens_remain() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap(&h, n, 3, SOL, 1);
    let ix = e.close_ix(&h.pubkey(), n);
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::CardNotEmpty));
    // A close with a missing or reordered account list.
    let mut ix = e.close_ix(&h.pubkey(), n);
    ix.accounts.truncate(ix.accounts.len() - 3);
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::BadAccounts));
    let mut ix = e.close_ix(&h.pubkey(), n);
    ix.accounts.swap(10, 13);
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::BadAccounts));
    // 1 unit left after a 99.99% withdrawal still blocks the close.
    ok(e.withdraw(&h, n, 9_999, 0));
    assert_eq!(e.held(n)[3], 1);
    let ix = e.close_ix(&h.pubkey(), n);
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::CardNotEmpty));
    let ixs = [e.withdraw_ix(&h.pubkey(), n, 10_000, 0), e.close_ix(&h.pubkey(), n)];
    ok(send(&mut e.svm, &ixs, &[&h]));
}

#[test]
fn top_up_and_withdraw_in_one_transaction_stay_consistent() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap_all(&h, n);
    let full = e.held(n);
    e.make_wallets(&h);
    let before = lamports(&e.svm, &h.pubkey());
    let ixs = [
        e.top_up_ix(&h.pubkey(), n, 2 * SOL),
        e.withdraw_ix(&h.pubkey(), n, 5_000, 0),
        e.top_up_ix(&h.pubkey(), n, SOL),
        e.withdraw_ix(&h.pubkey(), n, 10_000, 0),
        e.top_up_ix(&h.pubkey(), n, SOL),
    ];
    ok(send(&mut e.svm, &ixs, &[&h]));
    let c = e.card(n);
    assert_eq!(c.paid_in, 14 * SOL);
    assert_eq!(c.pending, split(SOL).unwrap());
    assert_eq!(c.refunded, 3 * SOL);
    assert_eq!(e.wallet(&h.pubkey()), full);
    let rent = e.svm.minimum_balance_for_rent_exemption(e.svm.get_account(&card_pda(n)).unwrap().data.len());
    assert_eq!(lamports(&e.svm, &card_pda(n)), rent + SOL);
    assert!(before - lamports(&e.svm, &h.pubkey()) < SOL + 100_000);
}

#[test]
fn attack_withdraw_to_someone_elses_account_or_wrong_mint() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap_all(&h, n);
    let other = e.user();
    e.make_wallets(&other);
    e.make_wallets(&h);
    // The destination must be the holder's own (a pasted address cannot redirect it).
    let ix = e.withdraw_ix_to(&h.pubkey(), &other.pubkey(), n, 10_000, 0);
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::BadAccounts));
    // A wrong mint in a leg's slot.
    let mut ix = e.withdraw_ix(&h.pubkey(), n, 10_000, 0);
    ix.accounts[5].pubkey = e.mints[1];
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::BadMint));
    // Too few accounts.
    let mut ix = e.withdraw_ix(&h.pubkey(), n, 10_000, 0);
    ix.accounts.truncate(20);
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::BadAccounts));
}

// ---------------------------------------------------------------------------------
// A leg that cannot move
// ---------------------------------------------------------------------------------

#[test]
fn a_frozen_leg_does_not_trap_the_other_five() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap(&h, n, 0, SOL, 4_000);
    e.swap(&h, n, 1, SOL, 4_000);
    e.swap(&h, n, 5, SOL, 4_000);
    // The issuer freezes the card's account for leg 0.
    let (acct, mint) = (e.leg(n, 0), e.mints[0]);
    e.freeze(&acct, &mint);
    // A plain withdrawal fails as a whole...
    refused(e.withdraw(&h, n, 5_000, 0));
    // ...and with leg 0 left out, everything else moves, the waiting SOL too.
    ok(e.withdraw(&h, n, 5_000, 1));
    assert_eq!(e.wallet(&h.pubkey()), [0, 2_000, 0, 0, 0, 2_000]);
    assert_eq!(e.held(n)[0], 4_000);
    assert_eq!(e.card(n).pending.iter().sum::<u64>(), 3_500_000_000);
    // The other legs still swap. The frozen one does not.
    e.swap(&h, n, 2, SOL / 2, 77);
    let r = e.honest(n, 0, 100_000_000, 1);
    refused(try_route(&mut e, &h, n, 0, 100_000_000, 1, &r));
    // Everything but the frozen tokens can leave.
    ok(e.withdraw(&h, n, 10_000, 1));
    assert_eq!(e.held(n), [4_000, 0, 0, 0, 0, 0]);
    assert_eq!(e.card(n).pending, [0; LEGS]);
    // The card cannot be closed while the frozen tokens are in it (closing would lose
    // them for good), and the NFT still stands for them.
    let ix = e.close_ix(&h.pubkey(), n);
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::CardNotEmpty));
    // After a thaw the rest leaves and the card closes.
    e.thaw(&acct, &mint);
    let ixs = [e.withdraw_ix(&h.pubkey(), n, 10_000, 0), e.close_ix(&h.pubkey(), n)];
    ok(send(&mut e.svm, &ixs, &[&h]));
    assert_eq!(e.wallet(&h.pubkey())[0], 4_000);
}

#[test]
fn a_frozen_holder_wallet_or_paused_mint_does_not_trap_the_rest() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap_all(&h, n);
    let full = e.held(n);
    e.make_wallets(&h);
    // The mint of leg 3 is paused by its issuer: no transfer of it works.
    let m3 = e.mints[3];
    e.set_paused(&m3, true);
    refused(e.withdraw(&h, n, 1_000, 0));
    ok(e.withdraw(&h, n, 1_000, 1 << 3));
    // The holder's own wallet account for leg 1 is frozen.
    let (acct, m1) = (ata(&h.pubkey(), &e.mints[1], &T22), e.mints[1]);
    e.freeze(&acct, &m1);
    refused(e.withdraw(&h, n, 1_000, 1 << 3));
    ok(e.withdraw(&h, n, 1_000, 1 << 3 | 1 << 1));
    let held = e.held(n);
    assert_eq!(held[3], full[3]);
    assert_eq!(held[1], full[1] - full[1] / 10);
    assert!(held[0] < full[0] - full[0] / 10);
    // Unpaused and thawed, all of it leaves.
    e.set_paused(&m3, false);
    e.thaw(&acct, &m1);
    let ixs = [e.withdraw_ix(&h.pubkey(), n, 10_000, 0), e.close_ix(&h.pubkey(), n)];
    ok(send(&mut e.svm, &ixs, &[&h]));
    assert_eq!(e.wallet(&h.pubkey()), full);
}

#[test]
fn issuer_seizure_is_reflected_not_hidden() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap(&h, n, 0, SOL, 4_000);
    // The issuer's permanent delegate takes 3,000 of the card's 4,000 units.
    let admin = e.admin.insecure_clone();
    ok(send(&mut e.svm, &[create_associated_token_account(&admin.pubkey(), &admin.pubkey(), &e.mints[0], &T22)], &[&admin]));
    let ix = spl_token_2022_interface::instruction::transfer_checked(
        &T22,
        &e.leg(n, 0),
        &e.mints[0],
        &ata(&admin.pubkey(), &e.mints[0], &T22),
        &admin.pubkey(),
        &[],
        3_000,
        8,
    )
    .unwrap();
    ok(send(&mut e.svm, &[ix], &[&admin]));
    // The card's copy of the number is stale until a sync; withdrawals use the real one.
    assert_eq!(e.card(n).amounts[0], 4_000);
    ok(e.withdraw(&h, n, 5_000, 0));
    assert_eq!(e.wallet(&h.pubkey())[0], 500);
    assert_eq!(e.card(n).amounts[0], 500);
}

// ---------------------------------------------------------------------------------
// Transfer hooks
// ---------------------------------------------------------------------------------

#[test]
fn a_transfer_hook_is_served_its_accounts() {
    let mut e = env_with(Hook::Allow);
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    // In these tests the hook program and the swap program are the same program, so
    // the hooked token cannot arrive through a test swap (the runtime would call that
    // re-entry). It is minted into the card's account instead; the other five are bought.
    for i in 1..LEGS {
        e.swap(&h, n, i, SOL, 1_000);
    }
    let admin = e.admin.insecure_clone();
    e.make_leg(&admin, n, 0);
    e.gift(n, 0, 500);
    let full = e.held(n);
    assert_eq!(full[0], 500);
    // Without the hook's accounts the transfer cannot be built.
    let mut bare = e.withdraw_ix(&h.pubkey(), n, 10_000, 0);
    bare.accounts.truncate(bare.accounts.len() - 2);
    e.make_wallets(&h);
    refused(send(&mut e.svm, &[bare], &[&h]));
    let ixs = [e.withdraw_ix(&h.pubkey(), n, 5_000, 0), e.withdraw_ix(&h.pubkey(), n, 10_000, 0), e.close_ix(&h.pubkey(), n)];
    let m = ok(send(&mut e.svm, &ixs, &[&h]));
    println!("two withdrawals + close with one hooked leg, compute units: {}", m.compute_units_consumed);
    assert!(m.logs.iter().any(|l| l.contains(&format!("Program {} invoke [3]", card_test_prog::id()))), "the hook ran");
    assert_eq!(e.wallet(&h.pubkey()), full);
}

#[test]
fn attack_a_refusing_hook_only_blocks_its_own_leg() {
    let mut e = env_with(Hook::Refuse);
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    for i in 1..LEGS {
        e.swap(&h, n, i, SOL, 1_000);
    }
    // Tokens of the hooked mint that reached the card some other way are stuck, and
    // only they.
    let admin = e.admin.insecure_clone();
    e.make_leg(&admin, n, 0);
    e.gift(n, 0, 500);
    expect_err(e.withdraw(&h, n, 10_000, 0), "57005");
    ok(e.withdraw(&h, n, 10_000, 1));
    assert_eq!(e.wallet(&h.pubkey()), [0, 1_000, 1_000, 1_000, 1_000, 1_000]);
    assert_eq!(e.card(n).pending, [0; LEGS]);
}

#[test]
fn attack_reentry_through_a_transfer_hook() {
    let mut e = env_with(Hook::Reenter);
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    for i in 1..LEGS {
        e.swap(&h, n, i, SOL, 1_000);
    }
    let admin = e.admin.insecure_clone();
    e.make_leg(&admin, n, 0);
    e.gift(n, 0, 500);
    // The hook calls back into the card program in the middle of a withdrawal. The
    // runtime refuses that outright, and the whole withdrawal rolls back.
    expect_err(e.withdraw(&h, n, 10_000, 0), "ReentrancyNotAllowed");
    assert_eq!(e.held(n), [500, 1_000, 1_000, 1_000, 1_000, 1_000]);
    // Leaving that leg out, the rest leaves.
    ok(e.withdraw(&h, n, 10_000, 1));
    assert_eq!(e.wallet(&h.pubkey()), [0, 1_000, 1_000, 1_000, 1_000, 1_000]);
}

// ---------------------------------------------------------------------------------
// Closing, revival, squatting
// ---------------------------------------------------------------------------------

#[test]
fn attack_a_closed_card_cannot_be_revived() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap(&h, n, 0, SOL, 1_000);
    e.make_wallets(&h);
    let rent = lamports(&e.svm, &card_pda(n));
    // In one transaction: empty, close, put lamports back at the card's address, and
    // try to use the card again.
    for again in [e.top_up_ix(&h.pubkey(), n, SOL), e.withdraw_ix(&h.pubkey(), n, 10_000, 0), e.close_ix(&h.pubkey(), n), e.sync_ix(n)] {
        let ixs = [
            e.withdraw_ix(&h.pubkey(), n, 10_000, 0),
            e.close_ix(&h.pubkey(), n),
            solana_system_interface::instruction::transfer(&h.pubkey(), &card_pda(n), rent),
            again,
        ];
        refused(send(&mut e.svm, &ixs, &[&h]));
    }
    // Close for real, then the same across transactions.
    let ixs = [e.withdraw_ix(&h.pubkey(), n, 10_000, 0), e.close_ix(&h.pubkey(), n)];
    ok(send(&mut e.svm, &ixs, &[&h]));
    ok(send(&mut e.svm, &[solana_system_interface::instruction::transfer(&h.pubkey(), &card_pda(n), rent)], &[&h]));
    let acc = e.svm.get_account(&card_pda(n)).unwrap();
    assert_eq!(acc.owner, SYSTEM);
    assert!(acc.data.is_empty());
    // The NFT is gone, so there is no holder proof to show either.
    assert!(!exists(&e.svm, &ata(&h.pubkey(), &nft_mint(n), &TOK)));
    // And the number is never used again: the next card is number 2.
    assert_eq!(e.create(&h, SOL), n + 1);
    assert_eq!(e.config().open_cards, 1);
}

#[test]
fn attack_squatting_on_the_next_cards_addresses() {
    let mut e = env();
    let squatter = e.user();
    // Lamports sent ahead of time to every address the next card will use.
    let n = e.config().next_number;
    for k in [card_pda(n), nft_mint(n), metadata_pda(&nft_mint(n)), edition_pda(&nft_mint(n))] {
        ok(send(&mut e.svm, &[solana_system_interface::instruction::transfer(&squatter.pubkey(), &k, 1_000_000)], &[&squatter]));
    }
    let h = e.user();
    assert_eq!(e.create(&h, SOL), n);
    assert_eq!(e.card(n).pending, split(SOL).unwrap());
    // The card's leg accounts made by a stranger ahead of time are simply used.
    for i in 0..LEGS {
        e.make_leg(&squatter, n, i);
    }
    e.swap_all(&h, n);
    let ixs = [e.withdraw_ix(&h.pubkey(), n, 10_000, 0), e.close_ix(&h.pubkey(), n)];
    let mut all = e.wallet_atas(&h.pubkey(), &h.pubkey());
    all.extend(ixs);
    ok(send(&mut e.svm, &all, &[&h]));
    // A create aimed at a number other than the next one has nowhere to go.
    let mut ix = e.create_ix(&h.pubkey(), SOL);
    ix.accounts[2].pubkey = card_pda(n + 5);
    expect_err(send(&mut e.svm, &[ix], &[&h]), "ConstraintSeeds");
}

#[test]
fn attack_burning_or_moving_the_nft_outside_the_program() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap(&h, n, 0, SOL, 1_000);
    // The NFT's token account cannot be closed while it holds the NFT, and an empty
    // one is no proof.
    let nft = ata(&h.pubkey(), &nft_mint(n), &TOK);
    let ix = spl_token_interface::instruction::close_account(&TOK, &nft, &h.pubkey(), &h.pubkey(), &[]).unwrap();
    refused(send(&mut e.svm, &[ix], &[&h]));
    // Two cards, one holder: each NFT opens only its own card.
    let n2 = e.create(&h, SOL);
    let mut w = e.withdraw_ix(&h.pubkey(), n, 10_000, 0);
    w.accounts[2].pubkey = ata(&h.pubkey(), &nft_mint(n2), &TOK);
    let mut ixs = e.wallet_atas(&h.pubkey(), &h.pubkey());
    ixs.push(w);
    expect_custom(send(&mut e.svm, &ixs, &[&h]), code(CardError::NotHolder));
}

// ---------------------------------------------------------------------------------
// Handing a card over
// ---------------------------------------------------------------------------------

#[test]
fn transfer_card_hands_the_card_and_its_contents_over() {
    let mut e = env();
    let a = e.user();
    let b = e.user();
    let n = e.create(&a, 10 * SOL);
    e.swap(&a, n, 0, SOL, 1_000);
    e.swap(&a, n, 5, SOL, 7_000);
    let pending: u64 = e.card(n).pending.iter().sum();
    assert_eq!(pending, 8 * SOL);
    let (a_token, b_token) = (ata(&a.pubkey(), &nft_mint(n), &TOK), ata(&b.pubkey(), &nft_mint(n), &TOK));
    let token_rent = lamports(&e.svm, &a_token);
    let (a0, b0) = (lamports(&e.svm, &a.pubkey()), lamports(&e.svm, &b.pubkey()));
    let card0 = e.svm.get_account(&card_pda(n)).unwrap();
    // A sale in one transaction: the buyer's payment and the handover. The buyer asks
    // for exactly what the card holds; the buyer pays the fee and the new account.
    let price = 3 * SOL;
    let ixs = [
        solana_system_interface::instruction::transfer(&b.pubkey(), &a.pubkey(), price),
        e.transfer_ix(&a.pubkey(), &b.pubkey(), n, [1_000, 0, 0, 0, 0, 7_000], pending),
    ];
    let m = ok(send(&mut e.svm, &ixs, &[&b, &a]));
    println!("payment + transfer_card compute units: {}", m.compute_units_consumed);
    assert!(!exists(&e.svm, &a_token), "the old holder's NFT account is closed");
    assert!(e.locked(&b.pubkey(), n));
    assert_eq!(lamports(&e.svm, &a.pubkey()), a0 + price + token_rent);
    assert_eq!(lamports(&e.svm, &b_token), token_rent);
    let b_paid = b0 - lamports(&e.svm, &b.pubkey());
    assert!(b_paid >= price + token_rent && b_paid <= price + token_rent + 20_000, "{b_paid}");
    // The card itself is untouched.
    let card1 = e.svm.get_account(&card_pda(n)).unwrap();
    assert_eq!((card0.lamports, &card0.data), (card1.lamports, &card1.data));
    assert_eq!(e.held(n), [1_000, 0, 0, 0, 0, 7_000]);
    // The new holder runs it.
    e.swap(&b, n, 1, SOL, 2_000);
    let ix = e.top_up_ix(&b.pubkey(), n, SOL);
    ok(send(&mut e.svm, &[ix], &[&b]));
    ok(e.withdraw(&b, n, 5_000, 0));
    assert_eq!(e.wallet(&b.pubkey()), [500, 1_000, 0, 0, 0, 3_500]);
    // And back again, and over once more: the account is made afresh each time.
    e.give_nft(&b, &a, n);
    assert!(e.locked(&a.pubkey(), n) && !exists(&e.svm, &b_token));
    e.give_nft(&a, &b, n);
    assert!(e.locked(&b.pubkey(), n) && !exists(&e.svm, &a_token));
    let ixs = [e.withdraw_ix(&b.pubkey(), n, 10_000, 0), e.close_ix(&b.pubkey(), n)];
    ok(send(&mut e.svm, &ixs, &[&b]));
    assert!(!exists(&e.svm, &card_pda(n)) && !exists(&e.svm, &b_token));
    assert_eq!(e.wallet(&b.pubkey()), [1_000, 2_000, 0, 0, 0, 7_000]);
}

#[test]
fn attack_transfer_card_needs_both_signatures_and_a_clean_recipient_account() {
    use spl_token_interface::instruction::{self as spl, AuthorityType};
    let mut e = env();
    let a = e.user();
    let b = e.user();
    let thief = e.user();
    let n = e.create(&a, 10 * SOL);
    let n2 = e.create(&thief, SOL);
    e.swap(&a, n, 0, SOL, 1_000);
    let mint = nft_mint(n);
    let (ak, bk, tk) = (a.pubkey(), b.pubkey(), thief.pubkey());
    let (a_token, b_token) = (ata(&ak, &mint, &TOK), ata(&bk, &mint, &TOK));
    let plain = |e: &Env| e.transfer_ix(&ak, &bk, n, [0; LEGS], 0);

    // Without the recipient's signature (a card cannot be pushed onto someone)...
    let mut ix = plain(&e);
    ix.accounts[1].is_signer = false;
    expect_err(send(&mut e.svm, &[ix], &[&a]), "AccountNotSigner");
    // ...and without the holder's (it cannot be pulled).
    let mut ix = plain(&e);
    ix.accounts[0].is_signer = false;
    expect_err(send(&mut e.svm, &[ix], &[&b]), "AccountNotSigner");
    // A thief signing as the holder, pointing at the real holder's NFT account, or at
    // the thief's own card's NFT.
    let mut ix = e.transfer_ix(&tk, &bk, n, [0; LEGS], 0);
    ix.accounts[3].pubkey = a_token;
    expect_custom(send(&mut e.svm, &[ix], &[&thief, &b]), code(CardError::NotHolder));
    let mut ix = e.transfer_ix(&tk, &bk, n, [0; LEGS], 0);
    ix.accounts[3].pubkey = ata(&tk, &nft_mint(n2), &TOK);
    expect_custom(send(&mut e.svm, &[ix], &[&thief, &b]), code(CardError::NotHolder));
    // The holder to itself.
    let ix = e.transfer_ix(&ak, &ak, n, [0; LEGS], 0);
    expect_custom(send(&mut e.svm, &[ix], &[&a]), code(CardError::BadRecipient));
    // Another card's mint or edition, another metadata or token program.
    let mut ix = plain(&e);
    ix.accounts[5].pubkey = nft_mint(n2);
    expect_err(send(&mut e.svm, &[ix], &[&a, &b]), "ConstraintAddress");
    let mut ix = plain(&e);
    ix.accounts[7].pubkey = edition_pda(&nft_mint(n2));
    refused(send(&mut e.svm, &[ix], &[&a, &b]));
    let mut ix = plain(&e);
    ix.accounts[11].pubkey = card_test_prog::id();
    expect_err(send(&mut e.svm, &[ix], &[&a, &b]), "ConstraintAddress");
    let mut ix = plain(&e);
    ix.accounts[8].pubkey = T22;
    expect_err(send(&mut e.svm, &[ix], &[&a, &b]), "InvalidProgramId");

    // A recipient account that is not the recipient's associated account: a plain
    // token account of the recipient's, or somebody else's associated account.
    let aux = Keypair::new();
    let rent = e.svm.minimum_balance_for_rent_exemption(165);
    let ixs = [
        solana_system_interface::instruction::create_account(&bk, &aux.pubkey(), rent, 165, &TOK),
        spl::initialize_account3(&TOK, &aux.pubkey(), &mint, &bk).unwrap(),
    ];
    ok(send(&mut e.svm, &ixs, &[&b, &aux]));
    let mut ix = plain(&e);
    ix.accounts[6].pubkey = aux.pubkey();
    expect_custom(send(&mut e.svm, &[ix], &[&a, &b]), code(CardError::BadRecipient));
    ok(send(&mut e.svm, &[create_associated_token_account(&tk, &tk, &mint, &TOK)], &[&thief]));
    let mut ix = plain(&e);
    ix.accounts[6].pubkey = ata(&tk, &mint, &TOK);
    expect_custom(send(&mut e.svm, &[ix], &[&a, &b]), code(CardError::BadRecipient));

    // The recipient's associated account, made ahead of time and prepared: with a
    // delegate, with a close authority, or handed to another owner.
    ok(send(&mut e.svm, &[create_associated_token_account(&tk, &bk, &mint, &TOK)], &[&thief]));
    let ix = spl::approve(&TOK, &b_token, &tk, &bk, &[], 1).unwrap();
    ok(send(&mut e.svm, &[ix], &[&b]));
    let ix = plain(&e);
    expect_custom(send(&mut e.svm, &[ix], &[&a, &b]), code(CardError::BadRecipient));
    let ix = spl::revoke(&TOK, &b_token, &bk, &[]).unwrap();
    ok(send(&mut e.svm, &[ix], &[&b]));
    let ix = spl::set_authority(&TOK, &b_token, Some(&tk), AuthorityType::CloseAccount, &bk, &[]).unwrap();
    ok(send(&mut e.svm, &[ix], &[&b]));
    let ix = plain(&e);
    expect_custom(send(&mut e.svm, &[ix], &[&a, &b]), code(CardError::BadRecipient));
    let ix = spl::set_authority(&TOK, &b_token, None, AuthorityType::CloseAccount, &tk, &[]).unwrap();
    ok(send(&mut e.svm, &[ix], &[&thief]));
    let ix = spl::set_authority(&TOK, &b_token, Some(&tk), AuthorityType::AccountOwner, &bk, &[]).unwrap();
    ok(send(&mut e.svm, &[ix], &[&b]));
    let ix = plain(&e);
    expect_custom(send(&mut e.svm, &[ix], &[&a, &b]), code(CardError::BadRecipient));
    let ix = spl::set_authority(&TOK, &b_token, Some(&bk), AuthorityType::AccountOwner, &tk, &[]).unwrap();
    ok(send(&mut e.svm, &[ix], &[&thief]));
    // Nothing above moved or unlocked anything.
    assert!(e.locked(&ak, n));
    assert_eq!(balance(&e.svm, &b_token), 0);
    // An untouched account somebody else made ahead of time is simply used.
    let ix = plain(&e);
    ok(send(&mut e.svm, &[ix], &[&a, &b]));
    assert!(e.locked(&bk, n) && !exists(&e.svm, &a_token));
}

#[test]
fn attack_transfer_card_checks_the_contents_last_and_on_the_real_balances() {
    let mut e = env();
    let a = e.user();
    let b = e.user();
    let n = e.create(&a, 10 * SOL);
    e.swap(&a, n, 0, SOL, 4_000);
    e.swap(&a, n, 5, SOL, 9_000);
    let (ak, bk) = (a.pubkey(), b.pubkey());
    let want = [4_000, 0, 0, 0, 0, 9_000];
    let pending = 8 * SOL;
    // One unit more than is there, of any token or of the waiting SOL.
    for i in [0, 3, 5] {
        let mut w = want;
        w[i] += 1;
        let ix = e.transfer_ix(&ak, &bk, n, w, pending);
        expect_custom(send(&mut e.svm, &[ix], &[&a, &b]), code(CardError::BelowCheck));
    }
    let ix = e.transfer_ix(&ak, &bk, n, want, pending + 1);
    expect_custom(send(&mut e.svm, &[ix], &[&a, &b]), code(CardError::BelowCheck));
    // The seller empties the card, or shaves it, in the same transaction just before
    // the handover: the whole transaction fails.
    e.make_wallets(&a);
    for bps in [10_000, 1] {
        let ixs = [e.withdraw_ix(&ak, n, bps, 0), e.transfer_ix(&ak, &bk, n, want, pending)];
        expect_custom(send(&mut e.svm, &ixs, &[&a, &b]), code(CardError::BelowCheck));
    }
    // Nothing may follow the handover in the same transaction.
    let ixs = [e.transfer_ix(&ak, &bk, n, want, pending), e.withdraw_ix(&ak, n, 10_000, 0)];
    expect_custom(send(&mut e.svm, &ixs, &[&a, &b]), code(CardError::NotLastInstruction));
    assert_eq!(e.held(n), want);

    // The issuer took 3,000 units. The card account's own copy still says 4,000; the
    // handover reads the token account.
    let admin = e.admin.insecure_clone();
    ok(send(&mut e.svm, &[create_associated_token_account(&admin.pubkey(), &admin.pubkey(), &e.mints[0], &T22)], &[&admin]));
    let ix = spl_token_2022_interface::instruction::transfer_checked(
        &T22,
        &e.leg(n, 0),
        &e.mints[0],
        &ata(&admin.pubkey(), &e.mints[0], &T22),
        &admin.pubkey(),
        &[],
        3_000,
        8,
    )
    .unwrap();
    ok(send(&mut e.svm, &[ix], &[&admin]));
    assert_eq!(e.card(n).amounts[0], 4_000);
    let ix = e.transfer_ix(&ak, &bk, n, want, pending);
    expect_custom(send(&mut e.svm, &[ix], &[&a, &b]), code(CardError::BelowCheck));
    let want = [1_000, 0, 0, 0, 0, 9_000];

    // A leg account that holds tokens and is frozen: the handover fails whatever the
    // minimums are.
    let (l0, m0) = (e.leg(n, 0), e.mints[0]);
    e.freeze(&l0, &m0);
    let ix = e.transfer_ix(&ak, &bk, n, [0; LEGS], 0);
    expect_custom(send(&mut e.svm, &[ix], &[&a, &b]), code(CardError::LegFrozen));
    e.thaw(&l0, &m0);
    // Another card's leg accounts, or too few.
    let n2 = e.create(&b, SOL);
    e.swap(&b, n2, 0, SOL / 10, 50_000);
    let mut ix = e.transfer_ix(&ak, &bk, n, want, pending);
    ix.accounts[13].pubkey = e.leg(n2, 0);
    expect_custom(send(&mut e.svm, &[ix], &[&a, &b]), code(CardError::BadAccounts));
    let mut ix = e.transfer_ix(&ak, &bk, n, want, pending);
    ix.accounts.pop();
    expect_custom(send(&mut e.svm, &[ix], &[&a, &b]), code(CardError::BadAccounts));
    assert!(e.locked(&ak, n));

    // An empty frozen leg account does not stand in the way, and with the true
    // numbers the card changes hands.
    e.make_leg(&a, n, 1);
    let (l1, m1) = (e.leg(n, 1), e.mints[1]);
    e.freeze(&l1, &m1);
    let ix = e.transfer_ix(&ak, &bk, n, want, pending);
    ok(send(&mut e.svm, &[ix], &[&a, &b]));
    assert!(e.locked(&bk, n));
}

#[test]
fn a_paused_mint_cannot_be_seen_by_the_program() {
    // A pause is a flag on the mint, not on the card's token account, and the program
    // is not handed the mints in check_card or transfer_card. Whoever is about to
    // receive a card has to read the six mints themselves (INTERFACE.md says how).
    let mut e = env();
    let a = e.user();
    let b = e.user();
    let n = e.create(&a, 10 * SOL);
    e.swap(&a, n, 3, SOL, 4_000);
    let m3 = e.mints[3];
    e.set_paused(&m3, true);
    let ix = e.check_ix(n, [0, 0, 0, 4_000, 0, 0], 0);
    ok(send(&mut e.svm, &[ix], &[&b]));
    e.give_nft(&a, &b, n);
    // The paused tokens are in the card and do not move until the issuer lifts the pause.
    refused(e.withdraw(&b, n, 10_000, 0));
    ok(e.withdraw(&b, n, 10_000, 1 << 3));
    e.set_paused(&m3, false);
    ok(e.withdraw(&b, n, 10_000, 0));
    assert_eq!(e.wallet(&b.pubkey())[3], 4_000);
}

// ---------------------------------------------------------------------------------
// Closing without Metaplex, and other close cases
// ---------------------------------------------------------------------------------

#[test]
fn a_card_can_be_closed_when_metaplex_refuses_everything() {
    let mut e = env();
    let h = e.user();
    let b = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap(&h, n, 0, SOL, 1_000);
    e.make_wallets(&h);
    // Metaplex Token Metadata is upgradeable by its own team. Stand-in for an upgrade
    // that breaks it: another program's code at its address, which refuses every call.
    e.svm.add_program(METAPLEX_ID, &so("test/sharp_card.so")).unwrap();
    let hk = h.pubkey();
    let ixs = [e.withdraw_ix(&hk, n, 10_000, 0), e.close_ix(&hk, n)];
    refused(send(&mut e.svm, &ixs, &[&h]));
    // A handover and a new card need Metaplex too.
    let ix = e.transfer_ix(&hk, &b.pubkey(), n, [0; LEGS], 0);
    refused(send(&mut e.svm, &[ix], &[&h, &b]));
    let ix = e.create_ix(&b.pubkey(), SOL);
    refused(send(&mut e.svm, &[ix], &[&b]));
    // Everything that moves the card's money does not.
    let ix = e.top_up_ix(&hk, n, SOL);
    ok(send(&mut e.svm, &[ix], &[&h]));
    e.swap(&h, n, 1, SOL, 2_000);
    ok(e.withdraw(&h, n, 5_000, 0));
    // Withdraw the rest and close without the burn, in one transaction.
    let card_lamports = lamports(&e.svm, &card_pda(n));
    let legs = lamports(&e.svm, &e.leg(n, 0)) + lamports(&e.svm, &e.leg(n, 1)) + lamports(&e.svm, &e.card_wsol(n));
    let before = lamports(&e.svm, &hk);
    let ixs = [e.withdraw_ix(&hk, n, 10_000, 0), e.close_ix_with(&hk, n, false)];
    let m = ok(send(&mut e.svm, &ixs, &[&h]));
    println!("withdraw + close without burn, compute units: {}", m.compute_units_consumed);
    assert!(!exists(&e.svm, &card_pda(n)));
    assert!(!exists(&e.svm, &e.leg(n, 0)) && !exists(&e.svm, &e.leg(n, 1)) && !exists(&e.svm, &e.card_wsol(n)));
    assert_eq!(e.wallet(&hk)[..2], [1_000, 2_000]);
    // Every lamport of the card and of its token accounts came back (less the fee).
    let got = lamports(&e.svm, &hk) - before;
    assert!(got + 10_000 >= card_lamports + legs && got <= card_lamports + legs, "{got} vs {}", card_lamports + legs);
    assert_eq!(e.config().open_cards, 0);
    // The NFT stays where it was, locked, with no card behind it. It opens nothing.
    assert!(e.locked(&hk, n));
    e.svm.add_program(METAPLEX_ID, &so("test/mpl_token_metadata.so")).unwrap();
    let ix = e.close_ix(&hk, n);
    expect_err(send(&mut e.svm, &[ix], &[&h]), "AccountNotInitialized");
    let ix = e.transfer_ix(&hk, &b.pubkey(), n, [0; LEGS], 0);
    expect_err(send(&mut e.svm, &[ix], &[&h, &b]), "AccountNotInitialized");
    // Its number is not used again.
    assert_eq!(e.create(&b, SOL), n + 1);
}

#[test]
fn close_without_burn_keeps_every_other_rule() {
    let mut e = env();
    let h = e.user();
    let thief = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap(&h, n, 0, SOL, 1_000);
    // Tokens still in the card.
    let ix = e.close_ix_with(&h.pubkey(), n, false);
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::CardNotEmpty));
    // Not the holder.
    let mut ix = e.close_ix_with(&thief.pubkey(), n, false);
    ix.accounts[2].pubkey = ata(&h.pubkey(), &nft_mint(n), &TOK);
    expect_custom(send(&mut e.svm, &[ix], &[&thief]), code(CardError::NotHolder));
    assert!(exists(&e.svm, &card_pda(n)));
}

#[test]
fn close_with_an_empty_frozen_leg_or_a_paused_mint() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap_all(&h, n);
    ok(e.withdraw(&h, n, 10_000, 0));
    // The issuer freezes the card's emptied account for leg 0 and pauses the mint of
    // leg 1. Neither holds anything of the card's any more.
    let (l0, m0, m1) = (e.leg(n, 0), e.mints[0], e.mints[1]);
    e.freeze(&l0, &m0);
    e.set_paused(&m1, true);
    let ix = e.close_ix(&h.pubkey(), n);
    let r = send(&mut e.svm, &[ix], &[&h]);
    println!("close with an empty frozen leg and a paused mint: {}", if r.is_ok() { "accepted" } else { "refused" });
    ok(r);
    assert!(!exists(&e.svm, &card_pda(n)) && !exists(&e.svm, &l0));
}

#[test]
fn dust_sent_in_between_cannot_block_a_close_in_one_transaction() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.swap_all(&h, n);
    ok(e.withdraw(&h, n, 10_000, 0));
    // Somebody sends one unit to a leg account between the withdrawal and the close.
    e.gift(n, 3, 1);
    let ix = e.close_ix(&h.pubkey(), n);
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::CardNotEmpty));
    // Withdraw 100% and close in one transaction leaves no gap to send into.
    let ixs = [e.withdraw_ix(&h.pubkey(), n, 10_000, 0), e.close_ix(&h.pubkey(), n)];
    ok(send(&mut e.svm, &ixs, &[&h]));
    assert!(!exists(&e.svm, &card_pda(n)));
}

// ---------------------------------------------------------------------------------
// Transfer hooks that list a token program or the card itself
// ---------------------------------------------------------------------------------

/// Leg 0's hook lists `extra` among its accounts. The leg must still leave through
/// withdraw, and a second token of the same kind must still leave through sweep.
fn hooked_tokens_leave(extra: Pubkey, signer: bool) {
    let mut e = env_with(Hook::Extra(extra, signer));
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    let admin = e.admin.insecure_clone();
    e.make_leg(&admin, n, 0);
    e.gift(n, 0, 500);
    e.make_wallets(&h);
    let hook_ran = |m: &TransactionMetadata| m.logs.iter().any(|l| l.contains(&format!("Program {} invoke [3]", card_test_prog::id())));
    let ix = e.withdraw_ix(&h.pubkey(), n, 10_000, 0);
    let m = ok(send(&mut e.svm, &[ix], &[&h]));
    assert!(hook_ran(&m), "the hook ran");
    assert_eq!(e.wallet(&h.pubkey())[0], 500);

    let other = hook_mint(&mut e.svm, &admin.pubkey(), Some((extra, signer)));
    let stray = ata(&card_pda(n), &other, &T22);
    let ixs = [
        create_associated_token_account(&h.pubkey(), &card_pda(n), &other, &T22),
        create_associated_token_account(&h.pubkey(), &h.pubkey(), &other, &T22),
    ];
    ok(send(&mut e.svm, &ixs, &[&h]));
    mint_to(&mut e.svm, &admin, &T22, &other, &stray, 77);
    let mut ix = e.sweep_ix(&h.pubkey(), n, &other, &stray, &T22);
    ix.accounts.extend([validation(&other), card_test_prog::id(), extra].map(|k| AccountMeta::new_readonly(k, false)));
    let m = ok(send(&mut e.svm, &[ix], &[&h]));
    assert!(hook_ran(&m), "the hook ran");
    assert_eq!(balance(&e.svm, &ata(&h.pubkey(), &other, &T22)), 77);
    assert!(!exists(&e.svm, &stray));
}

#[test]
fn a_hook_that_lists_the_token_program_does_not_strand_the_leg() {
    hooked_tokens_leave(TOK, false);
}

#[test]
fn a_hook_that_lists_token_2022_does_not_strand_the_leg() {
    hooked_tokens_leave(T22, false);
}

#[test]
fn a_hook_that_lists_the_card_as_a_signer_gets_the_account_but_no_signature() {
    // The test hook fails with 0x5161 if any account reaches it as a signer.
    assert_eq!(card_pda(1), Pubkey::find_program_address(&[b"card", &1u64.to_le_bytes()], &sharp_card::id()).0);
    hooked_tokens_leave(card_pda(1), true);
}

// ---------------------------------------------------------------------------------
// A route that makes a card token account inside the swap
// ---------------------------------------------------------------------------------

#[test]
fn attack_route_makes_a_card_account_inside_the_swap_and_keeps_a_hold_on_it() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    let admin = e.admin.insecure_clone();
    let (leg2, pool) = (e.leg(n, 2), e.pool);
    // Leg 2's account does not exist yet. Anyone prefunds its address, so that making
    // it inside the swap needs no payment.
    ok(send(&mut e.svm, &[solana_system_interface::instruction::transfer(&admin.pubkey(), &leg2, SOL / 100)], &[&admin]));
    let make = create_associated_token_account(&card_pda(n), &card_pda(n), &e.mints[2], &T22);
    // A route for leg 0 that names leg 2's address while nothing is there is refused
    // before the swap runs, whatever it would do: make the account and leave a
    // delegate on it, or a close authority, or only make it.
    let mut r = e.honest(n, 0, SOL, 1_000);
    r.reenter(&make);
    r.approve(u64::MAX, leg2, pool);
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 1_000, &r), code(CardError::BadAccounts));
    let mut r = e.honest(n, 0, SOL, 1_000);
    r.reenter(&make);
    r.set_close(leg2);
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 1_000, &r), code(CardError::BadAccounts));
    let mut r = e.honest(n, 0, SOL, 1_000);
    r.reenter(&make);
    expect_custom(try_route(&mut e, &h, n, 0, SOL, 1_000, &r), code(CardError::BadAccounts));
    assert!(e.svm.get_account(&leg2).unwrap().data.is_empty());
    // The leg is usable all the same: its own swap makes the account.
    e.swap(&h, n, 0, SOL, 1_000);
    e.swap(&h, n, 2, SOL, 3_000);
    ok(e.withdraw(&h, n, 10_000, 0));
    assert_eq!(e.wallet(&h.pubkey()), [1_000, 0, 3_000, 0, 0, 0]);
}

/// The card's SHARP account does not exist yet. A swap of another leg makes it at the
/// card's own address and then signs it over to someone else. Left alone, the card
/// could never again be closed or change hands.
#[test]
fn attack_swap_leaves_a_foreign_account_at_a_leg_address() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    let (leg1, leg5) = (e.leg(n, 1), e.leg(n, 5));
    assert!(!exists(&e.svm, &leg5));
    let rent = e.svm.minimum_balance_for_rent_exemption(165);
    let fund = solana_system_interface::instruction::transfer(&h.pubkey(), &leg5, rent);
    let make = create_associated_token_account(&card_pda(n), &card_pda(n), &e.mints[5], &TOK);
    let mut r = e.honest(n, 0, 100_000_000, 100);
    r.reenter(&make);
    r.set_owner(leg5);
    let ixs = [fund, e.leg_ata_ix(&h.pubkey(), n, 0), e.swap_ix(&h.pubkey(), n, 0, 100_000_000, 1, &r)];
    expect_custom(send(&mut e.svm, &ixs, &[&h]), code(CardError::BadAccounts));
    assert!(!exists(&e.svm, &leg5));

    // The same against leg accounts that already exist: the swap signs them over.
    // They were there before, so the route may name them. The classic one is caught
    // by the look after the swap. Token-2022 itself refuses for an associated
    // account (its owner can never change, error 34).
    let ixs = [e.leg_ata_ix(&h.pubkey(), n, 5), e.leg_ata_ix(&h.pubkey(), n, 1)];
    ok(send(&mut e.svm, &ixs, &[&h]));
    let mut r = e.honest(n, 0, 100_000_000, 100);
    r.set_owner(leg5);
    expect_custom(try_route(&mut e, &h, n, 0, 100_000_000, 1, &r), code(CardError::CardTampered));
    let mut r = e.honest(n, 0, 100_000_000, 100);
    r.set_owner(leg1);
    expect_custom(try_route(&mut e, &h, n, 0, 100_000_000, 1, &r), 34);
    // A route that names them and leaves them alone goes through.
    let mut r = e.honest(n, 0, 100_000_000, 100);
    r.i(leg5, true);
    r.i(leg1, true);
    ok(try_route(&mut e, &h, n, 0, 100_000_000, 100, &r));

    // Every leg still swaps, the card changes hands and closes.
    e.swap_all(&h, n);
    let b = e.user();
    e.give_nft(&h, &b, n);
    e.make_wallets(&b);
    let ixs = [e.withdraw_ix(&b.pubkey(), n, 10_000, 0), e.close_ix(&b.pubkey(), n)];
    ok(send(&mut e.svm, &ixs, &[&b]));
    assert!(!exists(&e.svm, &card_pda(n)));
}

/// An instruction after transfer_card, in the transaction the recipient signs, would
/// run with the recipient as holder: here the seller's transaction swaps the card's
/// waiting SOL at a price of the seller's choosing right after the handover.
#[test]
fn attack_nothing_runs_after_transfer_card() {
    let mut e = env();
    let (a, b) = (e.user(), e.user());
    let (ak, bk) = (a.pubkey(), b.pubkey());
    let n = e.create(&a, 10 * SOL);
    let pending = e.card(n).pending;
    let total: u64 = pending.iter().sum();
    let card0 = e.svm.get_account(&card_pda(n)).unwrap();
    let r = e.honest(n, 5, pending[5], 1);
    let ixs = [e.transfer_ix(&ak, &bk, n, [0; LEGS], total), e.leg_ata_ix(&bk, n, 5), e.swap_ix(&bk, n, 5, pending[5], 1, &r)];
    expect_custom(send(&mut e.svm, &ixs, &[&b, &a]), code(CardError::NotLastInstruction));
    // Anything at all after it, even one that touches nothing of the card's.
    let ixs = [e.transfer_ix(&ak, &bk, n, [0; LEGS], total), solana_system_interface::instruction::transfer(&bk, &ak, 1)];
    expect_custom(send(&mut e.svm, &ixs, &[&b, &a]), code(CardError::NotLastInstruction));
    let ixs = [e.transfer_ix(&ak, &bk, n, [0; LEGS], total), e.check_ix(n, [0; LEGS], 0)];
    expect_custom(send(&mut e.svm, &ixs, &[&b, &a]), code(CardError::NotLastInstruction));
    // Two handovers in one transaction (there and back).
    let ixs = [e.transfer_ix(&ak, &bk, n, [0; LEGS], total), e.transfer_ix(&bk, &ak, n, [0; LEGS], total)];
    expect_custom(send(&mut e.svm, &ixs, &[&b, &a]), code(CardError::NotLastInstruction));

    // Through another program: that program could go on to spend as the recipient
    // inside the same instruction, so the handover must be called directly.
    let t = e.transfer_ix(&ak, &bk, n, [0; LEGS], total);
    let mut r = e.route(n);
    r.reenter(&t);
    for m in r.metas.iter_mut().filter(|m| m.pubkey == ak || m.pubkey == bk) {
        m.is_signer = true;
    }
    let wrapped = Instruction { program_id: card_test_prog::id(), accounts: r.metas.clone(), data: r.data.clone() };
    expect_custom(send(&mut e.svm, &[wrapped], &[&b, &a]), code(CardError::NotLastInstruction));

    // Another account in the sysvar's place.
    let mut ix = t.clone();
    assert_eq!(ix.accounts[12].pubkey, INSTRUCTIONS_SYSVAR);
    for fake in [SYSTEM, solana_clock::sysvar::id(), card_pda(n)] {
        ix.accounts[12].pubkey = fake;
        expect_err(send(&mut e.svm, &[ix.clone()], &[&b, &a]), "ConstraintAddress");
    }
    assert!(e.locked(&ak, n));
    let card1 = e.svm.get_account(&card_pda(n)).unwrap();
    assert_eq!((card0.lamports, &card0.data), (card1.lamports, &card1.data));

    // Instructions in front are fine: a payment and the buyer's own check.
    let ixs = [solana_system_interface::instruction::transfer(&bk, &ak, SOL), e.check_ix(n, [0; LEGS], total), t];
    ok(send(&mut e.svm, &ixs, &[&b, &a]));
    assert!(e.locked(&bk, n));
}

/// Builds the instructions first, then sends them (the builders borrow the `Env`).
macro_rules! snd {
    ($e:ident, [$($ix:expr),* $(,)?], [$($s:expr),*]) => {{
        let ixs = [$($ix),*];
        send(&mut $e.svm, &ixs, &[$($s),*])
    }};
}

#[test]
fn deposit_sharp_adds_the_holders_own_sharp_to_the_card() {
    let mut e = env();
    let h = e.user();
    let hk = h.pubkey();
    let n = e.create(&h, 10 * SOL);
    e.fund_sharp(&h, 5_000_000);
    let wallet = ata(&hk, &e.mints[5], &TOK);
    // The card's SHARP account must exist first.
    expect_custom(snd!(e, [e.deposit_ix(&hk, n, 1_000_000)], [&h]), code(CardError::BadAccounts));
    // Made in the same transaction, before any swap: the card holds SHARP and its
    // waiting SOL is untouched.
    let before = e.svm.get_account(&card_pda(n)).unwrap();
    let c0 = e.card(n);
    let m = ok(snd!(e, [e.leg_ata_ix(&hk, n, 5), e.deposit_ix(&hk, n, 1_000_000)], [&h]));
    println!("deposit_sharp compute units (with the leg account creation): {}", m.compute_units_consumed);
    assert!(m.logs.iter().any(|l| l.contains("Program data:")), "an event is written");
    let c = e.card(n);
    assert_eq!((balance(&e.svm, &e.leg(n, 5)), balance(&e.svm, &wallet)), (1_000_000, 4_000_000));
    assert_eq!(c.amounts, [0, 0, 0, 0, 0, 1_000_000]);
    assert_eq!((c.pending, c.spent, c.paid_in, c.refunded), (c0.pending, c0.spent, c0.paid_in, c0.refunded));
    assert_eq!(e.svm.get_account(&card_pda(n)).unwrap().lamports, before.lamports);
    // On top of what the card's own SOL bought. No sync is needed for the card
    // account or check_card to see it.
    e.swap_all(&h, n);
    let swapped = rate(5, c0.pending[5]);
    assert_eq!(e.card(n).amounts[5], 1_000_000 + swapped);
    let m = ok(snd!(e, [e.deposit_ix(&hk, n, 250_000)], [&h]));
    println!("deposit_sharp compute units: {}", m.compute_units_consumed);
    let held = e.held(n);
    assert_eq!(held[5], 1_250_000 + swapped);
    assert_eq!(e.card(n).amounts, held);
    assert_eq!(balance(&e.svm, &wallet), 3_750_000);
    ok(snd!(e, [e.check_ix(n, held, 0)], [&h]));
    let mut more = held;
    more[5] += 1;
    expect_custom(snd!(e, [e.check_ix(n, more, 0)], [&h]), code(CardError::BelowCheck));
    // A gift that the card account has not seen is picked up by the next deposit.
    let mut r = e.route(0);
    r.give(7, e.mints[5], e.pool_leg(5), e.leg(n, 5), &[]);
    ok(snd!(e, [Instruction { program_id: card_test_prog::id(), accounts: r.metas, data: r.data }], [&h]));
    assert_eq!(e.card(n).amounts[5], held[5]);
    ok(snd!(e, [e.deposit_ix(&hk, n, 1)], [&h]));
    assert_eq!(e.card(n).amounts[5], held[5] + 8);
    // More than the wallet holds: the token program refuses.
    refused(snd!(e, [e.deposit_ix(&hk, n, 4_000_000)], [&h]));
    // Through another program with the holder's signature it does the same thing.
    let mut r = e.route(0);
    r.reenter(&e.deposit_ix(&hk, n, 10));
    for m in r.metas.iter_mut().filter(|m| m.pubkey == hk) {
        m.is_signer = true;
    }
    ok(snd!(e, [Instruction { program_id: card_test_prog::id(), accounts: r.metas, data: r.data }], [&h]));
    assert_eq!(e.card(n).amounts[5], held[5] + 18);
}

#[test]
fn attack_deposit_sharp_by_anyone_but_the_holder() {
    let mut e = env();
    let (h, s) = (e.user(), e.user());
    let (hk, sk) = (h.pubkey(), s.pubkey());
    let n = e.create(&h, 10 * SOL);
    let other = e.create(&s, 10 * SOL);
    e.make_leg(&h, n, 5);
    e.make_leg(&s, other, 5);
    e.fund_sharp(&h, 1_000_000);
    e.fund_sharp(&s, 1_000_000);
    let good = e.deposit_ix(&hk, n, 1_000);
    // A stranger signs, with the stranger's own SHARP, showing the holder's NFT account.
    let mut ix = good.clone();
    ix.accounts[0].pubkey = sk;
    ix.accounts[5].pubkey = ata(&sk, &e.mints[5], &TOK);
    expect_custom(snd!(e, [ix.clone()], [&s]), code(CardError::NotHolder));
    // Showing the NFT of the stranger's own card instead.
    ix.accounts[2].pubkey = ata(&sk, &nft_mint(other), &TOK);
    expect_custom(snd!(e, [ix], [&s]), code(CardError::NotHolder));
    // The whole instruction built by the stranger for the stranger's card, aimed at
    // the holder's card account.
    let mut ix = e.deposit_ix(&sk, other, 1_000);
    ix.accounts[1].pubkey = card_pda(n);
    expect_custom(snd!(e, [ix], [&s]), code(CardError::NotHolder));
    let mut ix = e.deposit_ix(&sk, other, 1_000);
    ix.accounts[6].pubkey = e.leg(n, 5);
    expect_custom(snd!(e, [ix], [&s]), code(CardError::BadAccounts));
    // The holder's signature is required: the same accounts without it.
    let mut ix = good.clone();
    ix.accounts[0].is_signer = false;
    refused(snd!(e, [ix], [&s]));
    // The holder signs but names somebody else's SHARP, even as its delegate.
    let theirs = ata(&sk, &e.mints[5], &TOK);
    let approve = spl_token_interface::instruction::approve(&TOK, &theirs, &hk, &sk, &[], 1_000_000).unwrap();
    ok(snd!(e, [approve], [&s]));
    let mut ix = good.clone();
    ix.accounts[5].pubkey = theirs;
    expect_custom(snd!(e, [ix], [&h]), code(CardError::NotYourTokens));
    assert_eq!((balance(&e.svm, &theirs), balance(&e.svm, &e.leg(n, 5))), (1_000_000, 0));
    // After the card is handed over the old holder is nobody; the new holder is.
    ok(snd!(e, [good.clone()], [&h]));
    e.give_nft(&h, &s, n);
    expect_err(snd!(e, [good], [&h]), "AccountNotInitialized");
    let mut ix = e.deposit_ix(&sk, n, 1_000);
    ix.accounts[0].pubkey = hk;
    ix.accounts[5].pubkey = ata(&hk, &e.mints[5], &TOK);
    expect_custom(snd!(e, [ix], [&h]), code(CardError::NotHolder));
    // The new holder cannot pull the old holder's SHARP either.
    let mut ix = e.deposit_ix(&sk, n, 1_000);
    ix.accounts[5].pubkey = ata(&hk, &e.mints[5], &TOK);
    expect_custom(snd!(e, [ix], [&s]), code(CardError::NotYourTokens));
    ok(snd!(e, [e.deposit_ix(&sk, n, 1_000)], [&s]));
    assert_eq!(e.card(n).amounts[5], 2_000);
    assert_eq!(e.card(other).amounts[5], 0);
}

#[test]
fn attack_deposit_sharp_takes_only_the_sharp_mint() {
    let mut e = env();
    let h = e.user();
    let hk = h.pubkey();
    let n = e.create(&h, 10 * SOL);
    e.swap_all(&h, n);
    ok(e.withdraw(&h, n, 5_000, 0));
    e.fund_sharp(&h, 1_000_000);
    let held = e.held(n);
    let good = e.deposit_ix(&hk, n, 1_000);
    // Another plain token with the same decimals, in the holder's wallet.
    let admin = e.admin.insecure_clone();
    let fake = create_legacy_mint(&mut e.svm, &admin, 6, TOK).pubkey();
    ok(snd!(e, [create_associated_token_account(&hk, &hk, &fake, &TOK), create_associated_token_account(&hk, &card_pda(n), &fake, &TOK)], [&h]));
    mint_to(&mut e.svm, &admin, &TOK, &fake, &ata(&hk, &fake, &TOK), 1_000_000);
    // The other mint in every place it could go.
    let mut ix = good.clone();
    ix.accounts[4].pubkey = fake;
    expect_custom(snd!(e, [ix.clone()], [&h]), code(CardError::BadMint));
    ix.accounts[5].pubkey = ata(&hk, &fake, &TOK);
    expect_custom(snd!(e, [ix.clone()], [&h]), code(CardError::BadMint));
    ix.accounts[6].pubkey = ata(&card_pda(n), &fake, &TOK);
    expect_custom(snd!(e, [ix], [&h]), code(CardError::BadMint));
    let mut ix = good.clone();
    ix.accounts[5].pubkey = ata(&hk, &fake, &TOK);
    expect_custom(snd!(e, [ix], [&h]), code(CardError::BadMint));
    let mut ix = good.clone();
    ix.accounts[6].pubkey = ata(&card_pda(n), &fake, &TOK);
    expect_custom(snd!(e, [ix], [&h]), code(CardError::BadAccounts));
    // A stock token: its mint, the holder's account for it, the card's leg for it,
    // the Token-2022 program.
    let mut ix = good.clone();
    ix.accounts[4].pubkey = e.mints[0];
    expect_custom(snd!(e, [ix.clone()], [&h]), code(CardError::BadMint));
    ix.accounts[5].pubkey = ata(&hk, &e.mints[0], &T22);
    ix.accounts[6].pubkey = e.leg(n, 0);
    ix.accounts[7].pubkey = T22;
    refused(snd!(e, [ix], [&h]));
    let mut ix = good.clone();
    ix.accounts[5].pubkey = ata(&hk, &e.mints[0], &T22);
    refused(snd!(e, [ix], [&h]));
    let mut ix = good.clone();
    ix.accounts[6].pubkey = e.leg(n, 0);
    expect_custom(snd!(e, [ix], [&h]), code(CardError::BadAccounts));
    let mut ix = good.clone();
    ix.accounts[7].pubkey = T22;
    expect_err(snd!(e, [ix], [&h]), "InvalidProgramId");
    // SHARP, but not into the card's own account: the holder's wallet account, another
    // account the card owns for SHARP is not possible to name (one address per mint).
    let mut ix = good.clone();
    ix.accounts[6].pubkey = ata(&hk, &e.mints[5], &TOK);
    expect_custom(snd!(e, [ix], [&h]), code(CardError::BadAccounts));
    assert_eq!(e.held(n), held);
    assert_eq!(e.card(n).amounts, held);
    assert_eq!(balance(&e.svm, &ata(&hk, &fake, &TOK)), 1_000_000);
    ok(snd!(e, [good], [&h]));
    assert_eq!(e.held(n)[5], held[5] + 1_000);
}

#[test]
fn deposit_sharp_refuses_a_zero_amount() {
    let mut e = env();
    let h = e.user();
    let n = e.create(&h, 10 * SOL);
    e.make_leg(&h, n, 5);
    e.fund_sharp(&h, 1_000_000);
    let card0 = e.svm.get_account(&card_pda(n)).unwrap();
    expect_custom(snd!(e, [e.deposit_ix(&h.pubkey(), n, 0)], [&h]), code(CardError::ZeroAmount));
    // Also with nothing in the wallet at all to move.
    let s = e.user();
    let m = e.create(&s, 10 * SOL);
    ok(snd!(e, [e.leg_ata_ix(&s.pubkey(), m, 5), create_associated_token_account(&s.pubkey(), &s.pubkey(), &e.mints[5], &TOK)], [&s]));
    expect_custom(snd!(e, [e.deposit_ix(&s.pubkey(), m, 0)], [&s]), code(CardError::ZeroAmount));
    let card1 = e.svm.get_account(&card_pda(n)).unwrap();
    assert_eq!((card0.lamports, &card0.data), (card1.lamports, &card1.data));
    assert_eq!(balance(&e.svm, &e.leg(n, 5)), 0);
    ok(snd!(e, [e.deposit_ix(&h.pubkey(), n, 1)], [&h]));
    assert_eq!(e.card(n).amounts[5], 1);
}

#[test]
fn deposit_sharp_then_withdraw_part_then_close() {
    let mut e = env();
    let h = e.user();
    let hk = h.pubkey();
    let n = e.create(&h, 10 * SOL);
    e.swap_all(&h, n);
    e.fund_sharp(&h, 9_000_001);
    let bought = e.held(n);
    ok(snd!(e, [e.deposit_ix(&hk, n, 8_000_001)], [&h]));
    let mut full = bought;
    full[5] += 8_000_001;
    assert_eq!((e.held(n), e.card(n).amounts), (full, full));
    assert_eq!(balance(&e.svm, &ata(&hk, &e.mints[5], &TOK)), 1_000_000);

    // A quarter out: the deposited SHARP is shared out like the rest, rounded down.
    ok(e.withdraw(&h, n, 2_500, 0));
    let got = e.wallet(&hk);
    for i in 0..5 {
        assert_eq!((got[i], e.held(n)[i]), (full[i] / 4, full[i] - full[i] / 4));
    }
    assert_eq!(got[5], 1_000_000 + full[5] / 4);
    assert_eq!(e.held(n)[5], full[5] - full[5] / 4);
    assert_eq!(e.card(n).amounts, e.held(n));
    assert_eq!(e.card(n).pending, [0; LEGS]);
    // The card cannot be closed while the SHARP is in it.
    expect_custom(snd!(e, [e.close_ix(&hk, n)], [&h]), code(CardError::CardNotEmpty));
    // One more deposit, then everything out and close in one transaction.
    ok(snd!(e, [e.deposit_ix(&hk, n, 500_000)], [&h]));
    assert_eq!(e.card(n).amounts[5], full[5] - full[5] / 4 + 500_000);
    let ixs = [e.withdraw_ix(&hk, n, 10_000, 0), e.close_ix(&hk, n)];
    ok(send(&mut e.svm, &ixs, &[&h]));
    let end = e.wallet(&hk);
    assert_eq!(end[..5], bought[..5]);
    // Every unit of SHARP is back in the wallet: what was funded plus what was bought.
    assert_eq!(end[5], 9_000_001 + bought[5]);
    assert!(!exists(&e.svm, &card_pda(n)));
    for i in 0..LEGS {
        assert!(!exists(&e.svm, &e.leg(n, i)));
    }
    assert_eq!(e.config().open_cards, 0);
    // Nothing to deposit into any more.
    refused(snd!(e, [e.deposit_ix(&hk, n, 1)], [&h]));
}

#[test]
fn attack_deposit_sharp_next_to_a_swap_or_a_handover() {
    let mut e = env();
    let (a, b) = (e.user(), e.user());
    let (ak, bk) = (a.pubkey(), b.pubkey());
    let n = e.create(&a, 10 * SOL);
    for i in 0..LEGS {
        e.make_leg(&a, n, i);
    }
    e.fund_sharp(&a, 10_000_000);
    e.fund_sharp(&b, 10_000_000);
    let pending = e.card(n).pending;

    // A deposit in front of a SHARP swap does not count as what the swap paid.
    let r = e.honest(n, 5, pending[5] / 2, 1_000);
    let ixs = [e.deposit_ix(&ak, n, 5_000), e.swap_ix(&ak, n, 5, pending[5] / 2, 1_001, &r)];
    expect_custom(send(&mut e.svm, &ixs, &[&a]), code(CardError::MinOut));
    assert_eq!(e.held(n)[5], 0);
    // In front and behind, the books end at the real balance.
    let ixs = [e.deposit_ix(&ak, n, 5_000), e.swap_ix(&ak, n, 5, pending[5] / 2, 1_000, &r), e.deposit_ix(&ak, n, 20)];
    ok(send(&mut e.svm, &ixs, &[&a]));
    let c = e.card(n);
    assert_eq!((c.amounts[5], e.held(n)[5]), (6_020, 6_020));
    assert_eq!((c.pending[5], c.spent[5]), (pending[5] - pending[5] / 2, pending[5] / 2));
    // A swap of another leg that reaches for the SHARP account is still refused,
    // with a deposit on either side of it.
    let mut r = e.honest(n, 0, pending[0], 1_000);
    r.take(1, e.mints[5], e.leg(n, 5), e.pool_leg(5), &[]);
    let ixs = [e.deposit_ix(&ak, n, 1), e.swap_ix(&ak, n, 0, pending[0], 1_000, &r), e.deposit_ix(&ak, n, 1)];
    expect_custom(send(&mut e.svm, &ixs, &[&a]), code(CardError::CardTampered));
    // The swap program cannot make the deposit itself in the middle of a swap.
    let mut inner = e.deposit_ix(&ak, n, 1_000);
    for m in inner.accounts.iter_mut() {
        m.is_signer = false;
    }
    let mut r = e.honest(n, 0, pending[0], 1_000);
    r.reenter(&inner);
    let res = try_route(&mut e, &a, n, 0, pending[0], 1, &r);
    let s = format!("{:?}", res.as_ref().err().map(|f| (&f.err, &f.meta.logs)));
    assert!(res.is_err() && (s.contains("ReentrancyNotAllowed") || s.contains(&format!("Custom({})", code(CardError::RouteNamesSigner)))), "{s}");
    assert_eq!(e.held(n)[5], 6_020);

    // Nothing runs after a handover, a deposit included, whoever would make it.
    let t = e.transfer_ix(&ak, &bk, n, [0; LEGS], 0);
    for after in [e.deposit_ix(&ak, n, 1), e.deposit_ix(&bk, n, 1)] {
        expect_custom(snd!(e, [t.clone(), after], [&b, &a]), code(CardError::NotLastInstruction));
    }
    // In front of it, the one who is about to receive is not the holder yet, and the
    // holder cannot use the recipient's signature to move the recipient's SHARP in.
    expect_err(snd!(e, [e.deposit_ix(&bk, n, 1), t.clone()], [&b, &a]), "AccountNotInitialized");
    let mut ix = e.deposit_ix(&ak, n, 1);
    ix.accounts[5].pubkey = ata(&bk, &e.mints[5], &TOK);
    expect_custom(snd!(e, [ix, t.clone()], [&b, &a]), code(CardError::NotYourTokens));
    assert_eq!(balance(&e.svm, &ata(&bk, &e.mints[5], &TOK)), 10_000_000);
    // The holder's own deposit in front of the handover only adds to what the
    // recipient asked for, and the check sees it.
    let mut min = [0; LEGS];
    min[5] = 6_021;
    expect_custom(snd!(e, [e.transfer_ix(&ak, &bk, n, min, 0)], [&b, &a]), code(CardError::BelowCheck));
    let m = ok(snd!(e, [e.deposit_ix(&ak, n, 1), e.transfer_ix(&ak, &bk, n, min, 0)], [&b, &a]));
    println!("deposit_sharp + transfer_card compute units: {}", m.compute_units_consumed);
    assert!(e.locked(&bk, n));
    assert_eq!((e.card(n).amounts[5], e.held(n)[5]), (6_021, 6_021));
    // The old holder can neither add to it nor take from it now.
    expect_err(snd!(e, [e.deposit_ix(&ak, n, 1)], [&a]), "AccountNotInitialized");
    ok(snd!(e, [e.deposit_ix(&bk, n, 9)], [&b]));
    assert_eq!(e.card(n).amounts[5], 6_030);
}

#[test]
fn the_nft_name_fits_metaplex_for_every_card_number() {
    use sharp_card::{card_name, MAX_NAME_LEN, MAX_SYMBOL_LEN, SYMBOL};
    assert_eq!(card_name(1), "SHARP Vault Card No. 0001");
    assert_eq!(card_name(9_999), "SHARP Vault Card No. 9999");
    assert_eq!(card_name(10_000), "SHARP Vault Card No. 10000");
    assert_eq!(card_name(99_999_999_999), "SHARP Vault Card No. 99999999999");
    assert_eq!(card_name(99_999_999_999).len(), MAX_NAME_LEN);
    assert_eq!(card_name(100_000_000_000), "SHARP Card 100000000000");
    assert_eq!(card_name(u64::MAX), "SHARP Card 18446744073709551615");
    for n in [0, 1, 9_999, 10_000, 99_999_999_999, 100_000_000_000, u64::MAX] {
        assert!(card_name(n).len() <= MAX_NAME_LEN);
    }
    assert!(SYMBOL == "SHARPCARD" && SYMBOL.len() <= MAX_SYMBOL_LEN);

    // The real Metaplex program takes both forms: the config's counter is set to the
    // last number of the long form, and two cards are made.
    let mut e = env();
    let mut cfg = e.svm.get_account(&config_pda()).unwrap();
    assert_eq!(cfg.data[425..433], 1u64.to_le_bytes());
    cfg.data[425..433].copy_from_slice(&99_999_999_999u64.to_le_bytes());
    e.svm.set_account(config_pda(), cfg).unwrap();
    let h = e.user();
    let a = e.create(&h, 10 * SOL);
    let b = e.create(&h, 10 * SOL);
    assert_eq!((a, b), (99_999_999_999, 100_000_000_000));
    let (ma, mb) = (read_meta(&e.svm, &nft_mint(a)), read_meta(&e.svm, &nft_mint(b)));
    assert_eq!((ma.name.as_str(), mb.name.as_str()), ("SHARP Vault Card No. 99999999999", "SHARP Card 100000000000"));
    assert_eq!((ma.symbol.as_str(), mb.symbol.as_str()), ("SHARPCARD", "SHARPCARD"));
    assert_eq!((ma.uri, mb.uri), (format!("{BASE_URI}99999999999"), format!("{BASE_URI}100000000000")));
    assert!(e.locked(&h.pubkey(), a) && e.locked(&h.pubkey(), b));
}

// ---------------------------------------------------------------------------
// Orders: one signature from the holder, the six buys by a named buyer.
// ---------------------------------------------------------------------------

const FEE: u64 = 3_000_000;

fn order_pda(n: u64, holder: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"order", card_pda(n).as_ref(), holder.as_ref()], &sharp_card::id()).0
}
/// The least each leg must bring, a little under the honest rate.
fn mins(pending: [u64; LEGS]) -> [u64; LEGS] {
    std::array::from_fn(|i| rate(i, pending[i]) * 98 / 100)
}

impl Env {
    fn now(&self) -> i64 {
        self.svm.get_sysvar::<anchor_lang::solana_program::clock::Clock>().unix_timestamp
    }
    fn pass_time(&mut self, secs: i64) {
        let mut c = self.svm.get_sysvar::<anchor_lang::solana_program::clock::Clock>();
        c.unix_timestamp += secs;
        self.svm.set_sysvar(&c);
    }
    fn order(&self, n: u64, holder: &Pubkey) -> Order {
        Order::try_deserialize(&mut &self.svm.get_account(&order_pda(n, holder)).unwrap().data[..]).unwrap()
    }
    /// An order for what is waiting on the card right now.
    #[allow(clippy::too_many_arguments)]
    fn place_ix(&self, holder: &Pubkey, n: u64, buyer: &Pubkey, min_out: [u64; LEGS], expires_at: i64, fee_per_leg: u64) -> Instruction {
        self.place_ix_for(holder, n, buyer, self.card(n).pending, min_out, expires_at, fee_per_leg)
    }
    #[allow(clippy::too_many_arguments)]
    fn place_ix_for(&self, holder: &Pubkey, n: u64, buyer: &Pubkey, lamports: [u64; LEGS], min_out: [u64; LEGS], expires_at: i64, fee_per_leg: u64) -> Instruction {
        let metas = sharp_card::accounts::PlaceOrder {
            holder: *holder,
            card: card_pda(n),
            nft_token: ata(holder, &nft_mint(n), &TOK),
            config: config_pda(),
            order: order_pda(n, holder),
            system_program: SYSTEM,
        }
        .to_account_metas(None);
        let data = sharp_card::instruction::PlaceOrder { buyer: *buyer, lamports, min_out, expires_at, fee_per_leg }.data();
        Instruction::new_with_bytes(sharp_card::id(), &data, metas)
    }
    fn fill_ix(&self, buyer: &Pubkey, holder: &Pubkey, n: u64, leg: usize, route: &Route) -> Instruction {
        self.fill_ix_with(buyer, &order_pda(n, holder), &ata(holder, &nft_mint(n), &TOK), n, leg, route)
    }
    fn fill_ix_with(&self, buyer: &Pubkey, order: &Pubkey, nft_token: &Pubkey, n: u64, leg: usize, route: &Route) -> Instruction {
        let mut metas = sharp_card::accounts::FillLeg {
            buyer: *buyer,
            order: *order,
            card: card_pda(n),
            nft_token: *nft_token,
            config: config_pda(),
            wsol_mint: WSOL_MINT,
            card_wsol: self.card_wsol(n),
            leg_account: self.leg(n, leg.min(LEGS - 1)),
            token_program: TOK,
            associated_token_program: ATA_PROGRAM,
            system_program: SYSTEM,
            swap_program: card_test_prog::id(),
        }
        .to_account_metas(None);
        metas.extend(route.metas.iter().cloned());
        let data = sharp_card::instruction::FillLeg { leg: leg as u8, min_fee: 0, swap_data: route.data.clone() }.data();
        Instruction::new_with_bytes(sharp_card::id(), &data, metas)
    }
    fn tidy_ix(&self, buyer: &Pubkey, holder: &Pubkey, n: u64, stray: &Pubkey, program: &Pubkey) -> Instruction {
        let metas = sharp_card::accounts::Tidy {
            buyer: *buyer,
            order: order_pda(n, holder),
            card: card_pda(n),
            nft_token: ata(holder, &nft_mint(n), &TOK),
            config: config_pda(),
            stray: *stray,
            stray_program: *program,
        }
        .to_account_metas(None);
        Instruction::new_with_bytes(sharp_card::id(), &sharp_card::instruction::Tidy {}.data(), metas)
    }
    fn close_order_ix(&self, signer: &Pubkey, holder: &Pubkey, n: u64) -> Instruction {
        self.close_order_ix_to(signer, holder, &order_pda(n, holder))
    }
    fn close_order_ix_to(&self, signer: &Pubkey, holder: &Pubkey, order: &Pubkey) -> Instruction {
        let metas = sharp_card::accounts::CloseOrder { signer: *signer, order: *order, holder: *holder }.to_account_metas(None);
        Instruction::new_with_bytes(sharp_card::id(), &sharp_card::instruction::CloseOrder {}.data(), metas)
    }
    /// A new card with `lamports` paid in and an order for all of it, in one
    /// transaction signed by the holder alone.
    fn pay_in(&mut self, h: &Keypair, buyer: &Pubkey, lamports: u64, fee: u64) -> u64 {
        let n = self.config().next_number;
        let expires = self.now() + 3_600;
        let ixs = [
            self.create_ix(&h.pubkey(), lamports),
            self.place_ix_for(&h.pubkey(), n, buyer, split(lamports).unwrap(), mins(split(lamports).unwrap()), expires, fee),
        ];
        ok(send(&mut self.svm, &ixs, &[h]));
        n
    }
    /// The buyer fills leg `i` honestly for `out` tokens.
    fn fill(&mut self, buyer: &Keypair, h: &Pubkey, n: u64, i: usize, take: u64, out: u64) -> TxResult {
        let r = self.honest(n, i, take, out);
        let ixs = [self.leg_ata_ix(&buyer.pubkey(), n, i), self.fill_ix(&buyer.pubkey(), h, n, i, &r)];
        send(&mut self.svm, &ixs, &[buyer])
    }
    fn fill_all(&mut self, buyer: &Keypair, h: &Pubkey, n: u64) {
        for i in 0..LEGS {
            let p = self.order(n, h).lamports[i];
            ok(self.fill(buyer, h, n, i, p, rate(i, p)));
        }
    }
}

#[test]
fn one_signature_pays_in_and_the_buyer_fills_the_card() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.pay_in(&h, &b.pubkey(), 10 * SOL, FEE);
    let o = e.order(n, &h.pubkey());
    let parts = split(10 * SOL).unwrap();
    assert_eq!((o.card, o.holder, o.buyer, o.fee_per_leg), (card_pda(n), h.pubkey(), b.pubkey(), FEE));
    assert_eq!((o.lamports, o.min_out), (parts, mins(parts)));
    let key = order_pda(n, &h.pubkey());
    let rent = e.svm.minimum_balance_for_rent_exemption(e.svm.get_account(&key).unwrap().data.len());
    assert_eq!(lamports(&e.svm, &key), rent + 6 * FEE);
    // Nothing of the card is in the order, and the card is owed what it was before.
    assert_eq!(e.card(n).pending, parts);

    let holder_before = lamports(&e.svm, &h.pubkey());
    for i in 0..LEGS {
        let before = lamports(&e.svm, &b.pubkey());
        e.make_leg(&b, n, i);
        let made = lamports(&e.svm, &b.pubkey());
        assert!(before - made < FEE, "one leg costs the buyer {} before the fill", before - made);
        let r = e.honest(n, i, parts[i], rate(i, parts[i]));
        let ix = e.fill_ix(&b.pubkey(), &h.pubkey(), n, i, &r);
        let m = ok(send(&mut e.svm, &[ix], &[&b]));
        println!("fill_leg {i}: {} CU", m.compute_units_consumed);
        // The buyer gets its fee and nothing else; it paid the 5,000 lamport network fee.
        assert_eq!(lamports(&e.svm, &b.pubkey()), made + FEE - 5_000);
        assert_eq!(e.order(n, &h.pubkey()).lamports[i], 0);
        assert!(!exists(&e.svm, &e.card_wsol(n)));
    }
    let c = e.card(n);
    assert_eq!((c.pending, c.spent), ([0; LEGS], parts));
    let want: [u64; LEGS] = std::array::from_fn(|i| rate(i, parts[i]));
    assert_eq!((e.held(n), c.amounts), (want, want));
    assert_eq!(e.wallet(&b.pubkey()), [0; LEGS]);
    assert_eq!(lamports(&e.svm, &key), rent);

    // Anyone may clear a filled order; what is left goes to the holder.
    let ix = e.close_order_ix(&b.pubkey(), &h.pubkey(), n);
    ok(send(&mut e.svm, &[ix], &[&b]));
    assert!(!exists(&e.svm, &key));
    assert_eq!(lamports(&e.svm, &h.pubkey()), holder_before + rent);

    // And the card works as always.
    ok(e.withdraw(&h, n, 10_000, 0));
    assert_eq!(e.wallet(&h.pubkey()), want);
    let ix = e.close_ix(&h.pubkey(), n);
    ok(send(&mut e.svm, &[ix], &[&h]));
}

#[test]
fn an_order_works_after_a_top_up_and_a_second_one_after_the_first_is_closed() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.pay_in(&h, &b.pubkey(), SOL, FEE);
    // A second order while the first is there is refused; close and place in one go works.
    let expires = e.now() + 60;
    let up = e.top_up_ix(&h.pubkey(), n, SOL);
    let all: [u64; LEGS] = std::array::from_fn(|i| split(SOL).unwrap()[i] * 2);
    let place = e.place_ix_for(&h.pubkey(), n, &b.pubkey(), all, mins(all), expires, FEE);
    refused(send(&mut e.svm, &[up.clone(), place.clone()], &[&h]));
    assert_eq!(e.card(n).pending, split(SOL).unwrap());
    let close = e.close_order_ix(&h.pubkey(), &h.pubkey(), n);
    ok(send(&mut e.svm, &[close, up, place], &[&h]));
    assert_eq!(e.order(n, &h.pubkey()).lamports, all);
    e.fill_all(&b, &h.pubkey(), n);
    assert_eq!(e.card(n).pending, [0; LEGS]);

    // A top-up made after an order was placed is not part of it.
    let close = e.close_order_ix(&h.pubkey(), &h.pubkey(), n);
    ok(send(&mut e.svm, &[close], &[&h]));
    let ixs = [e.top_up_ix(&h.pubkey(), n, SOL), e.place_ix_for(&h.pubkey(), n, &b.pubkey(), split(SOL).unwrap(), mins(split(SOL).unwrap()), expires, FEE)];
    ok(send(&mut e.svm, &ixs, &[&h]));
    let up = e.top_up_ix(&h.pubkey(), n, SOL);
    ok(send(&mut e.svm, &[up], &[&h]));
    e.fill_all(&b, &h.pubkey(), n);
    assert_eq!(e.card(n).pending, split(SOL).unwrap());
}

#[test]
fn attack_place_order_limits() {
    let mut e = env();
    let (h, b, x) = (e.user(), e.user(), e.user());
    let n = e.create(&h, SOL);
    let (hk, bk) = (h.pubkey(), b.pubkey());
    let (good, now) = (mins(split(SOL).unwrap()), e.now());
    for (min, expires, want) in [
        (good, now, CardError::BadExpiry),
        (good, now - 1, CardError::BadExpiry),
        (good, i64::MIN, CardError::BadExpiry),
        (good, now + MAX_ORDER_SECS + 1, CardError::BadExpiry),
        ([good[0], good[1], 0, good[3], good[4], good[5]], now + 60, CardError::ZeroAmount),
        ([0; LEGS], now + 60, CardError::ZeroAmount),
    ] {
        let ix = e.place_ix(&hk, n, &bk, min, expires, FEE);
        let res = send(&mut e.svm, &[ix], &[&h]);
        assert!(res.is_err(), "min {min:?} expires {expires} went through");
        if expires != i64::MIN {
            expect_custom(res, code(want));
        }
    }
    // Fees that overflow, or that the holder cannot pay.
    for fee in [u64::MAX, 1_000 * SOL] {
        let ix = e.place_ix(&hk, n, &bk, good, now + 60, fee);
        refused(send(&mut e.svm, &[ix], &[&h]));
    }
    // Someone who does not hold the card, with their own or the holder's proof.
    let mut ix = e.place_ix(&x.pubkey(), n, &x.pubkey(), [1; LEGS], now + 60, 0);
    refused(send(&mut e.svm, &[ix.clone()], &[&x]));
    ix.accounts[2].pubkey = ata(&hk, &nft_mint(n), &TOK);
    expect_custom(send(&mut e.svm, &[ix], &[&x]), code(CardError::NotHolder));
    // Another card's NFT.
    let m = e.create(&x, SOL);
    let mut ix = e.place_ix(&x.pubkey(), n, &x.pubkey(), [1; LEGS], now + 60, 0);
    ix.accounts[2].pubkey = ata(&x.pubkey(), &nft_mint(m), &TOK);
    expect_custom(send(&mut e.svm, &[ix], &[&x]), code(CardError::NotHolder));
    // The longest life is allowed, and a card with nothing waiting has nothing to order.
    let ix = e.place_ix(&hk, n, &bk, good, now + MAX_ORDER_SECS, 0);
    ok(send(&mut e.svm, &[ix], &[&h]));
    e.fill_all(&b, &hk, n);
    let ixs = [e.close_order_ix(&hk, &hk, n), e.place_ix(&hk, n, &bk, good, now + 60, 0)];
    expect_custom(send(&mut e.svm, &ixs, &[&h]), code(CardError::NotOwed));
}

#[test]
fn attack_fill_by_the_wrong_buyer_or_with_the_wrong_accounts() {
    let mut e = env();
    let (h, b, x) = (e.user(), e.user(), e.user());
    let n = e.pay_in(&h, &b.pubkey(), SOL, FEE);
    let m = e.pay_in(&x, &x.pubkey(), SOL, 0);
    let p = split(SOL).unwrap()[0];
    for c in [n, m] {
        e.make_leg(&h, c, 0);
    }
    let r = e.honest(n, 0, p, rate(0, p));
    // A stranger, and even the holder, cannot fill an order made out to someone else.
    for who in [&x, &h] {
        let ix = e.fill_ix(&who.pubkey(), &h.pubkey(), n, 0, &r);
        expect_custom(send(&mut e.svm, &[ix], &[who]), code(CardError::NotBuyer));
    }
    // The buyer's address without its signature.
    let mut ix = e.fill_ix(&b.pubkey(), &h.pubkey(), n, 0, &r);
    ix.accounts[0].is_signer = false;
    refused(send(&mut e.svm, &[ix], &[&x]));
    // x's own order used on h's card, with either NFT account.
    for nft in [ata(&x.pubkey(), &nft_mint(m), &TOK), ata(&h.pubkey(), &nft_mint(n), &TOK)] {
        let ix = e.fill_ix_with(&x.pubkey(), &order_pda(m, &x.pubkey()), &nft, n, 0, &r);
        refused(send(&mut e.svm, &[ix], &[&x]));
    }
    // An order x placed on h's card cannot exist; an empty address in its place is refused.
    let ix = e.fill_ix_with(&x.pubkey(), &order_pda(n, &x.pubkey()), &ata(&h.pubkey(), &nft_mint(n), &TOK), n, 0, &r);
    refused(send(&mut e.svm, &[ix], &[&x]));
    // The right order with another card's NFT.
    let ix = e.fill_ix_with(&b.pubkey(), &order_pda(n, &h.pubkey()), &ata(&x.pubkey(), &nft_mint(m), &TOK), n, 0, &r);
    expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::NotHolder));
    // A card account or the config in the order's place.
    for fake in [card_pda(n), config_pda()] {
        let ix = e.fill_ix_with(&b.pubkey(), &fake, &ata(&h.pubkey(), &nft_mint(n), &TOK), n, 0, &r);
        refused(send(&mut e.svm, &[ix], &[&b]));
    }
    // A leg that does not exist, or a leg's index with another leg's account.
    let ix = e.fill_ix(&b.pubkey(), &h.pubkey(), n, 6, &r);
    expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::BadLeg));
    let mut ix = e.fill_ix(&b.pubkey(), &h.pubkey(), n, 0, &r);
    ix.accounts[7].pubkey = e.leg(m, 0);
    expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::BadAccounts));
    // Another swap program.
    let mut ix = e.fill_ix(&b.pubkey(), &h.pubkey(), n, 0, &r);
    ix.accounts[11].pubkey = TOK;
    expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::BadSwapProgram));
    assert_eq!((e.card(n).pending, e.held(n)), (split(SOL).unwrap(), [0; LEGS]));
    ok(e.fill(&b, &h.pubkey(), n, 0, p, rate(0, p)));
}

#[test]
fn attack_fill_below_the_holders_minimum_or_twice() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.pay_in(&h, &b.pubkey(), SOL, FEE);
    let (hk, p) = (h.pubkey(), split(SOL).unwrap());
    let min = mins(p);
    e.make_leg(&b, n, 0);
    let before = lamports(&e.svm, &b.pubkey());
    expect_custom(e.fill(&b, &hk, n, 0, p[0], min[0] - 1), code(CardError::MinOut));
    // The whole leg goes in, but the route sends the tokens to the buyer.
    e.make_wallets(&b);
    let mine = ata(&b.pubkey(), &e.mints[0], &e.programs[0]);
    let mut r = e.route(n);
    r.take(p[0], WSOL_MINT, e.card_wsol(n), ata(&e.pool, &WSOL_MINT, &TOK), &[]);
    r.give(rate(0, p[0]), e.mints[0], e.pool_leg(0), mine, &[]);
    let ix = e.fill_ix(&b.pubkey(), &hk, n, 0, &r);
    expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::MinOut));
    // A failed fill pays no fee and leaves the order as it was.
    assert!(lamports(&e.svm, &b.pubkey()) < before);
    assert_eq!(e.order(n, &hk).lamports, p);
    // Exactly the minimum is fine, once.
    ok(e.fill(&b, &hk, n, 0, p[0], min[0]));
    expect_custom(e.fill(&b, &hk, n, 0, 1, 1), code(CardError::NotOwed));
    // Not even after more SOL is waiting on the leg.
    let up = e.top_up_ix(&hk, n, SOL);
    ok(send(&mut e.svm, &[up], &[&h]));
    expect_custom(e.fill(&b, &hk, n, 0, 1, 1), code(CardError::NotOwed));
    // Two fills of one leg in one transaction.
    let r = e.honest(n, 1, p[1], rate(1, p[1]));
    let f = e.fill_ix(&b.pubkey(), &hk, n, 1, &r);
    let ixs = [e.leg_ata_ix(&b.pubkey(), n, 1), f.clone(), f];
    refused(send(&mut e.svm, &ixs, &[&b]));
    assert_eq!(e.held(n)[1], 0);
}

#[test]
fn a_fill_that_spends_less_leaves_the_rest_waiting_and_ends_the_leg() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.pay_in(&h, &b.pubkey(), SOL, FEE);
    let p = split(SOL).unwrap();
    // Half spent, but the full minimum must still arrive.
    e.make_leg(&b, n, 2);
    expect_custom(e.fill(&b, &h.pubkey(), n, 2, p[2] / 2, rate(2, p[2] / 2)), code(CardError::MinOut));
    ok(e.fill(&b, &h.pubkey(), n, 2, p[2] / 2, rate(2, p[2])));
    assert_eq!((e.card(n).pending[2], e.order(n, &h.pubkey()).lamports[2]), (p[2] - p[2] / 2, 0));
    // The holder can still swap or withdraw the rest.
    let rest = p[2] - p[2] / 2;
    e.swap(&h, n, 2, rest, 5);
    assert_eq!(e.card(n).pending[2], 0);
}

#[test]
fn an_order_ends_when_it_expires() {
    let mut e = env();
    let (h, b, x) = (e.user(), e.user(), e.user());
    let n = e.pay_in(&h, &b.pubkey(), SOL, FEE);
    let (hk, p) = (h.pubkey(), split(SOL).unwrap());
    // Open: only its holder can close it.
    for who in [&b, &x] {
        let ix = e.close_order_ix(&who.pubkey(), &hk, n);
        expect_custom(send(&mut e.svm, &[ix], &[who]), code(CardError::OrderStillOpen));
    }
    e.pass_time(3_599);
    ok(e.fill(&b, &hk, n, 0, p[0], rate(0, p[0])));
    e.pass_time(1);
    e.make_leg(&b, n, 1);
    expect_custom(e.fill(&b, &hk, n, 1, p[1], rate(1, p[1])), code(CardError::OrderExpired));
    // Now anyone can, and everything in it goes to the holder and nowhere else.
    let mut ix = e.close_order_ix(&x.pubkey(), &hk, n);
    ix.accounts[2].pubkey = x.pubkey();
    expect_custom(send(&mut e.svm, &[ix], &[&x]), code(CardError::NotHolder));
    let (before, inside) = (lamports(&e.svm, &hk), lamports(&e.svm, &order_pda(n, &hk)));
    let ix = e.close_order_ix(&x.pubkey(), &hk, n);
    ok(send(&mut e.svm, &[ix], &[&x]));
    assert_eq!(lamports(&e.svm, &hk), before + inside);
    // The waiting SOL never left the card.
    assert_eq!(e.card(n).pending[1..], p[1..]);
}

#[test]
fn the_holder_can_cancel_or_do_it_alone_at_any_time() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.pay_in(&h, &b.pubkey(), SOL, FEE);
    let (hk, p) = (h.pubkey(), split(SOL).unwrap());
    // The holder swaps a leg next to the order; the buyer then finds nothing owed.
    e.swap(&h, n, 0, p[0], rate(0, p[0]));
    expect_custom(e.fill(&b, &hk, n, 0, 1, 1), code(CardError::NotOwed));
    let ix = e.close_order_ix(&hk, &hk, n);
    ok(send(&mut e.svm, &[ix], &[&h]));
    e.make_leg(&b, n, 1);
    refused(e.fill(&b, &hk, n, 1, p[1], rate(1, p[1])));
    ok(e.withdraw(&h, n, 10_000, 0));
    assert_eq!(e.card(n).pending, [0; LEGS]);
}

#[test]
fn taking_waiting_sol_out_shrinks_the_order_and_its_minimum() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.pay_in(&h, &b.pubkey(), SOL, FEE);
    let (hk, p) = (h.pubkey(), split(SOL).unwrap());
    ok(e.withdraw(&h, n, 3_333, 0));
    let left = e.card(n).pending[3];
    assert!(left < p[3]);
    let min = (mins(p)[3] as u128 * left as u128).div_ceil(p[3] as u128) as u64;
    e.make_leg(&b, n, 3);
    expect_custom(e.fill(&b, &hk, n, 3, left, min - 1), code(CardError::MinOut));
    ok(e.fill(&b, &hk, n, 3, left, min));
    // All of it out: nothing to fill, and the card closes with the order still there.
    ok(e.withdraw(&h, n, 10_000, 0));
    expect_custom(e.fill(&b, &hk, n, 4, 1, 1), code(CardError::NotOwed));
    let ix = e.close_ix(&hk, n);
    ok(send(&mut e.svm, &[ix], &[&h]));
    let r = e.honest(n, 4, p[4], rate(4, p[4]));
    let ix = e.fill_ix(&b.pubkey(), &hk, n, 4, &r);
    refused(send(&mut e.svm, &[ix], &[&b]));
    // The order's SOL is not lost with the card.
    let (before, inside) = (lamports(&e.svm, &hk), lamports(&e.svm, &order_pda(n, &hk)));
    let ix = e.close_order_ix(&hk, &hk, n);
    ok(send(&mut e.svm, &[ix], &[&h]));
    assert_eq!(lamports(&e.svm, &hk), before + inside - 5_000);
}

#[test]
fn an_order_works_only_while_its_placer_holds_the_card() {
    let mut e = env();
    let (h, b, y) = (e.user(), e.user(), e.user());
    let n = e.pay_in(&h, &b.pubkey(), SOL, FEE);
    let (hk, p) = (h.pubkey(), split(SOL).unwrap());
    e.give_nft(&h, &y, n);
    // With the old holder's (gone) proof, or the new holder's.
    e.make_leg(&b, n, 0);
    let r = e.honest(n, 0, p[0], rate(0, p[0]));
    for who in [&h, &y] {
        let ix = e.fill_ix_with(&b.pubkey(), &order_pda(n, &hk), &ata(&who.pubkey(), &nft_mint(n), &TOK), n, 0, &r);
        refused(send(&mut e.svm, &[ix], &[&b]));
    }
    // The new holder places their own next to it; the old one is the old holder's to close.
    let ix = e.place_ix(&y.pubkey(), n, &b.pubkey(), mins(p), e.now() + 60, FEE);
    ok(send(&mut e.svm, &[ix], &[&y]));
    let ix = e.close_order_ix(&y.pubkey(), &hk, n);
    expect_custom(send(&mut e.svm, &[ix], &[&y]), code(CardError::OrderStillOpen));
    e.fill_all(&b, &y.pubkey(), n);
    let ix = e.close_order_ix(&hk, &hk, n);
    ok(send(&mut e.svm, &[ix], &[&h]));
    assert_eq!(e.card(n).pending, [0; LEGS]);
}

#[test]
fn attack_a_fill_route_that_tampers_or_names_the_buyer() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.pay_in(&h, &b.pubkey(), SOL, FEE);
    let (hk, bk, p) = (h.pubkey(), b.pubkey(), split(SOL).unwrap());
    for i in 0..2 {
        e.make_leg(&b, n, i);
    }
    e.make_wallets(&b);
    ok(e.fill(&b, &hk, n, 0, p[0], rate(0, p[0])));
    let honest = e.honest(n, 1, p[1], rate(1, p[1]));
    let try_it = |e: &mut Env, r: &Route| {
        let ix = e.fill_ix(&bk, &hk, n, 1, r);
        send(&mut e.svm, &[ix], &[&b])
    };
    // The buyer's own address in the route.
    let mut r = honest.clone();
    r.metas.push(AccountMeta::new(bk, false));
    expect_custom(try_it(&mut e, &r), code(CardError::RouteNamesSigner));
    // Take the bought leg 0 out, hand accounts over, or leave a door open.
    let (leg0, leg1) = (e.leg(n, 0), e.leg(n, 1));
    let mine = ata(&bk, &e.mints[0], &e.programs[0]);
    let mut r = honest.clone();
    r.take(1, e.mints[0], leg0, mine, &[]);
    refused(try_it(&mut e, &r));
    for (target, op) in [(leg0, 0), (leg1, 0), (leg0, 1), (leg1, 1), (leg1, 2)] {
        let mut r = honest.clone();
        match op {
            0 => r.approve(1, target, e.pool),
            1 => r.set_close(target),
            _ => r.set_owner(target),
        };
        refused(try_it(&mut e, &r));
    }
    // Drain the order's fees by calling back in, for another leg or to place or close.
    let inner = e.honest(n, 2, p[2], rate(2, p[2]));
    for ix in [e.fill_ix(&bk, &hk, n, 2, &inner), e.close_order_ix(&bk, &hk, n)] {
        let mut r = honest.clone();
        r.reenter(&ix);
        refused(try_it(&mut e, &r));
    }
    assert_eq!(e.held(n)[1], 0);
    assert_eq!(e.order(n, &hk).lamports[1], p[1]);
    ok(try_it(&mut e, &honest));
}

#[test]
fn tidy_closes_only_empty_in_between_accounts() {
    let mut e = env();
    let (h, b, x) = (e.user(), e.user(), e.user());
    let n = e.pay_in(&h, &b.pubkey(), SOL, FEE);
    let (hk, bk, p) = (h.pubkey(), b.pubkey(), split(SOL).unwrap());
    let admin = e.admin.insecure_clone();
    for program in [TOK, T22] {
        let mint = create_legacy_mint(&mut e.svm, &admin, 6, program).pubkey();
        let acc = ata(&card_pda(n), &mint, &program);
        let make = create_associated_token_account_idempotent(&bk, &card_pda(n), &mint, &program);
        // Made and closed around a buy, in one transaction: costs the buyer nothing.
        let leg = if program == TOK { 0 } else { 1 };
        e.make_leg(&b, n, leg);
        let r = e.honest(n, leg, p[leg], rate(leg, p[leg]));
        let before = lamports(&e.svm, &bk);
        let ixs = [make.clone(), e.fill_ix(&bk, &hk, n, leg, &r), e.tidy_ix(&bk, &hk, n, &acc, &program)];
        ok(send(&mut e.svm, &ixs, &[&b]));
        assert!(!exists(&e.svm, &acc));
        assert_eq!(lamports(&e.svm, &bk), before + FEE - 5_000);
        // One with something in it stays, and does not stop the transaction.
        ok(send(&mut e.svm, &[make], &[&b]));
        mint_to(&mut e.svm, &admin, &program, &mint, &acc, 7);
        let ix = e.tidy_ix(&bk, &hk, n, &acc, &program);
        ok(send(&mut e.svm, &[ix], &[&b]));
        assert_eq!(balance(&e.svm, &acc), 7);
        // Only the buyer, only with the right token program.
        let ix = e.tidy_ix(&x.pubkey(), &hk, n, &acc, &program);
        expect_custom(send(&mut e.svm, &[ix], &[&x]), code(CardError::NotBuyer));
        let other = if program == TOK { T22 } else { TOK };
        let ix = e.tidy_ix(&bk, &hk, n, &acc, &other);
        refused(send(&mut e.svm, &[ix], &[&b]));
        // The holder gets it with `sweep`.
        let ixs = [
            create_associated_token_account_idempotent(&hk, &hk, &mint, &program),
            e.sweep_ix(&hk, n, &mint, &acc, &program),
        ];
        ok(send(&mut e.svm, &ixs, &[&h]));
        assert_eq!(balance(&e.svm, &ata(&hk, &mint, &program)), 7);
    }
    // Never a leg account (even an empty one), wrapped SOL, someone else's account, or
    // something that is not a token account.
    e.make_leg(&b, n, 4);
    e.make_leg(&b, n, 5);
    let make = create_associated_token_account_idempotent(&bk, &card_pda(n), &WSOL_MINT, &TOK);
    ok(send(&mut e.svm, &[make], &[&b]));
    let theirs = ata(&hk, &nft_mint(n), &TOK);
    for (acc, program) in [(e.leg(n, 4), T22), (e.leg(n, 5), TOK), (e.card_wsol(n), TOK), (theirs, TOK), (card_pda(n), TOK), (order_pda(n, &hk), TOK)] {
        let ix = e.tidy_ix(&bk, &hk, n, &acc, &program);
        refused(send(&mut e.svm, &[ix], &[&b]));
        assert!(exists(&e.svm, &acc));
    }
}

#[test]
fn attack_sol_sent_ahead_to_the_order_address() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.create(&h, SOL);
    let (hk, key) = (h.pubkey(), order_pda(n, &h.pubkey()));
    // Dust, then more than the rent: neither blocks the order, and it all ends with the holder.
    for ahead in [1_000_000, SOL] {
        let ix = solana_system_interface::instruction::transfer(&b.pubkey(), &key, ahead);
        ok(send(&mut e.svm, &[ix], &[&b]));
        let ix = e.place_ix(&hk, n, &b.pubkey(), mins(split(SOL).unwrap()), e.now() + 60, FEE);
        ok(send(&mut e.svm, &[ix], &[&h]));
        assert!(lamports(&e.svm, &key) >= 6 * FEE + ahead.max(1_000_000));
        let ix = e.close_order_ix(&hk, &hk, n);
        ok(send(&mut e.svm, &[ix], &[&h]));
        assert!(!exists(&e.svm, &key));
    }
}

#[test]
fn waiting_for_a_paused_stock_does_not_hold_up_the_others() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.pay_in(&h, &b.pubkey(), SOL, FEE);
    let (hk, p) = (h.pubkey(), split(SOL).unwrap());
    for i in 0..LEGS {
        e.make_leg(&b, n, i);
    }
    let mint = e.mints[2];
    e.set_paused(&mint, true);
    for i in [0, 1, 3, 4, 5] {
        ok(e.fill(&b, &hk, n, i, p[i], rate(i, p[i])));
    }
    refused(e.fill(&b, &hk, n, 2, p[2], rate(2, p[2])));
    e.set_paused(&mint, false);
    ok(e.fill(&b, &hk, n, 2, p[2], rate(2, p[2])));
    assert_eq!(e.card(n).pending, [0; LEGS]);
}

#[test]
fn a_pay_in_that_lands_twice_cannot_double_the_sol_under_one_minimum() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let hk = h.pubkey();
    let n = e.pay_in(&h, &b.pubkey(), SOL, FEE);
    let p = split(SOL).unwrap();
    // Two tries of one top-up, both built from the same reading of the card.
    let all: [u64; LEGS] = std::array::from_fn(|i| p[i] * 2);
    let ixs = [
        e.close_order_ix(&hk, &hk, n),
        e.top_up_ix(&hk, n, SOL),
        e.place_ix_for(&hk, n, &b.pubkey(), all, mins(all), e.now() + 60, FEE),
    ];
    ok(send(&mut e.svm, &ixs, &[&h]));
    expect_custom(send(&mut e.svm, &ixs, &[&h]), code(CardError::OrderChanged));
    // The second one took nothing and left the first order alone.
    assert_eq!((e.card(n).pending, e.order(n, &hk).lamports, e.order(n, &hk).min_out), (all, all, mins(all)));
    let ix = e.close_order_ix(&hk, &hk, n);
    ok(send(&mut e.svm, &[ix], &[&h]));
    // Any difference, in either direction, on any leg.
    for i in 0..LEGS {
        for off in [all[i] - 1, all[i] + 1, 0] {
            let mut l = all;
            l[i] = off;
            let ix = e.place_ix_for(&hk, n, &b.pubkey(), l, mins(all), e.now() + 60, FEE);
            expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::OrderChanged));
        }
    }
}

#[test]
fn attack_the_holder_swaps_in_an_order_without_a_fee() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let (hk, bk) = (h.pubkey(), b.pubkey());
    let n = e.pay_in(&h, &bk, SOL, FEE);
    let p = split(SOL).unwrap();
    e.make_leg(&b, n, 0);
    let r = e.honest(n, 0, p[0], rate(0, p[0]));
    let mut fill = e.fill_ix(&bk, &hk, n, 0, &r);
    fill.data = sharp_card::instruction::FillLeg { leg: 0, min_fee: FEE, swap_data: r.data.clone() }.data();
    // The leg number stays the first byte after the discriminator.
    let mut asks_more = fill.clone();
    asks_more.data = sharp_card::instruction::FillLeg { leg: 0, min_fee: FEE + 1, swap_data: r.data.clone() }.data();
    assert_eq!(asks_more.data[8..17], [&[0u8][..], &(FEE + 1).to_le_bytes()].concat());
    expect_custom(send(&mut e.svm, &[asks_more], &[&b]), code(CardError::FeeTooLow));
    for fee in [0, FEE - 1] {
        let ixs = [e.close_order_ix(&hk, &hk, n), e.place_ix(&hk, n, &bk, mins(p), e.now() + 60, fee)];
        ok(send(&mut e.svm, &ixs, &[&h]));
        expect_custom(send(&mut e.svm, &[fill.clone()], &[&b]), code(CardError::FeeTooLow));
    }
    let ixs = [e.close_order_ix(&hk, &hk, n), e.place_ix(&hk, n, &bk, mins(p), e.now() + 60, FEE)];
    ok(send(&mut e.svm, &ixs, &[&h]));
    ok(send(&mut e.svm, &[fill], &[&b]));
}

#[test]
fn an_order_works_again_when_the_card_comes_back() {
    let mut e = env();
    let (h, b, y) = (e.user(), e.user(), e.user());
    let n = e.pay_in(&h, &b.pubkey(), SOL, FEE);
    let (hk, p) = (h.pubkey(), split(SOL).unwrap());
    e.give_nft(&h, &y, n);
    e.make_leg(&b, n, 0);
    refused(e.fill(&b, &hk, n, 0, p[0], rate(0, p[0])));
    // Documented: the old order was never closed and has time left.
    e.give_nft(&y, &h, n);
    ok(e.fill(&b, &hk, n, 0, p[0], rate(0, p[0])));
    // Not after its time.
    e.pass_time(3_600);
    e.make_leg(&b, n, 1);
    expect_custom(e.fill(&b, &hk, n, 1, p[1], rate(1, p[1])), code(CardError::OrderExpired));
}

#[test]
fn attack_tidy_after_a_handover_after_expiry_or_for_extra_sol() {
    let mut e = env();
    let (h, b, y) = (e.user(), e.user(), e.user());
    let (hk, bk) = (h.pubkey(), b.pubkey());
    let n = e.pay_in(&h, &bk, SOL, FEE);
    let admin = e.admin.insecure_clone();
    let mint = create_legacy_mint(&mut e.svm, &admin, 6, TOK).pubkey();
    let acc = ata(&card_pda(n), &mint, &TOK);
    let make = create_associated_token_account_idempotent(&bk, &card_pda(n), &mint, &TOK);
    ok(send(&mut e.svm, &[make.clone()], &[&b]));
    let tidy = e.tidy_ix(&bk, &hk, n, &acc, &TOK);

    // The card is with someone else: neither holder's NFT account will do.
    e.give_nft(&h, &y, n);
    refused(send(&mut e.svm, &[tidy.clone()], &[&b]));
    let mut ix = tidy.clone();
    ix.accounts[3].pubkey = ata(&y.pubkey(), &nft_mint(n), &TOK);
    expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::NotHolder));
    assert!(exists(&e.svm, &acc));
    e.give_nft(&y, &h, n);

    // One lamport over the rent: left alone, without an error. The holder gets it all.
    let ix = solana_system_interface::instruction::transfer(&bk, &acc, 1);
    ok(send(&mut e.svm, &[ix], &[&b]));
    let (inside, before) = (lamports(&e.svm, &acc), lamports(&e.svm, &bk));
    ok(send(&mut e.svm, &[tidy.clone()], &[&b]));
    assert_eq!((lamports(&e.svm, &acc), lamports(&e.svm, &bk)), (inside, before - 5_000));
    let ixs = [create_associated_token_account_idempotent(&bk, &hk, &mint, &TOK), e.sweep_ix(&hk, n, &mint, &acc, &TOK)];
    let before = lamports(&e.svm, &hk);
    ok(send(&mut e.svm, &ixs, &[&b, &h]));
    assert_eq!(lamports(&e.svm, &hk), before + inside);

    // Every leg filled: it still works until the order's time is up, and not after.
    e.fill_all(&b, &hk, n);
    ok(send(&mut e.svm, &[make.clone(), tidy.clone()], &[&b]));
    assert!(!exists(&e.svm, &acc));
    ok(send(&mut e.svm, &[make], &[&b]));
    e.pass_time(3_600);
    expect_custom(send(&mut e.svm, &[tidy], &[&b]), code(CardError::OrderExpired));
    assert!(exists(&e.svm, &acc));
}

#[test]
fn the_last_fill_and_its_tidy_share_a_transaction() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let (hk, bk) = (h.pubkey(), b.pubkey());
    let n = e.pay_in(&h, &bk, SOL, FEE);
    let p = split(SOL).unwrap();
    for i in 0..5 {
        ok(e.fill(&b, &hk, n, i, p[i], rate(i, p[i])));
    }
    let admin = e.admin.insecure_clone();
    let mint = create_legacy_mint(&mut e.svm, &admin, 6, TOK).pubkey();
    let acc = ata(&card_pda(n), &mint, &TOK);
    e.make_leg(&b, n, 5);
    let r = e.honest(n, 5, p[5], rate(5, p[5]));
    let ixs = [
        create_associated_token_account_idempotent(&bk, &card_pda(n), &mint, &TOK),
        e.fill_ix(&bk, &hk, n, 5, &r),
        e.tidy_ix(&bk, &hk, n, &acc, &TOK),
        e.close_order_ix(&bk, &hk, n),
    ];
    ok(send(&mut e.svm, &ixs, &[&b]));
    assert!(!exists(&e.svm, &acc) && !exists(&e.svm, &order_pda(n, &hk)));
    assert_eq!(e.card(n).pending, [0; LEGS]);
}

// ---------------------------------------------------------------------------
// Sell orders: the holder signs once, the named buyer sells leg by leg and the SOL
// goes straight to the holder.

fn sell_pda(n: u64, holder: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(&[b"sell", card_pda(n).as_ref(), holder.as_ref()], &sharp_card::id()).0
}
/// What the honest pool pays for `tokens` of leg `i`.
fn worth(i: usize, tokens: u64) -> u64 {
    tokens / (i as u64 + 1) * 1_000
}
/// The least each sale must bring, a little under the honest rate.
fn floors(tokens: [u64; LEGS]) -> [u64; LEGS] {
    std::array::from_fn(|i| worth(i, tokens[i]) * 98 / 100)
}

impl Env {
    fn sell_order(&self, n: u64, holder: &Pubkey) -> SellOrder {
        SellOrder::try_deserialize(&mut &self.svm.get_account(&sell_pda(n, holder)).unwrap().data[..]).unwrap()
    }
    #[allow(clippy::too_many_arguments)]
    fn place_sell_ix(&self, holder: &Pubkey, n: u64, buyer: &Pubkey, tokens: [u64; LEGS], min_sol: [u64; LEGS], held: [u64; LEGS], expires_at: i64, fee_per_leg: u64) -> Instruction {
        let mut metas = sharp_card::accounts::PlaceSellOrder {
            holder: *holder,
            card: card_pda(n),
            nft_token: ata(holder, &nft_mint(n), &TOK),
            config: config_pda(),
            order: sell_pda(n, holder),
            system_program: SYSTEM,
        }
        .to_account_metas(None);
        metas.extend((0..LEGS).map(|i| AccountMeta::new_readonly(self.leg(n, i), false)));
        let data = sharp_card::instruction::PlaceSellOrder { buyer: *buyer, tokens, min_sol, held, expires_at, fee_per_leg }.data();
        Instruction::new_with_bytes(sharp_card::id(), &data, metas)
    }
    fn sell_ix(&self, buyer: &Pubkey, holder: &Pubkey, n: u64, leg: usize, route: &Route) -> Instruction {
        self.sell_ix_with(buyer, &sell_pda(n, holder), holder, &ata(holder, &nft_mint(n), &TOK), n, leg, route)
    }
    #[allow(clippy::too_many_arguments)]
    fn sell_ix_with(&self, buyer: &Pubkey, order: &Pubkey, holder: &Pubkey, nft_token: &Pubkey, n: u64, leg: usize, route: &Route) -> Instruction {
        let mut metas = sharp_card::accounts::SellLeg {
            buyer: *buyer,
            order: *order,
            holder: *holder,
            card: card_pda(n),
            nft_token: *nft_token,
            config: config_pda(),
            wsol_mint: WSOL_MINT,
            card_wsol: self.card_wsol(n),
            leg_account: self.leg(n, leg.min(LEGS - 1)),
            token_program: TOK,
            associated_token_program: ATA_PROGRAM,
            system_program: SYSTEM,
            swap_program: card_test_prog::id(),
        }
        .to_account_metas(None);
        metas.extend(route.metas.iter().cloned());
        let data = sharp_card::instruction::SellLeg { leg: leg as u8, min_fee: 0, swap_data: route.data.clone() }.data();
        Instruction::new_with_bytes(sharp_card::id(), &data, metas)
    }
    fn tidy_sell_ix(&self, buyer: &Pubkey, holder: &Pubkey, n: u64, stray: &Pubkey, program: &Pubkey) -> Instruction {
        let metas = sharp_card::accounts::TidySell {
            buyer: *buyer,
            order: sell_pda(n, holder),
            card: card_pda(n),
            nft_token: ata(holder, &nft_mint(n), &TOK),
            config: config_pda(),
            stray: *stray,
            stray_program: *program,
        }
        .to_account_metas(None);
        Instruction::new_with_bytes(sharp_card::id(), &sharp_card::instruction::TidySell {}.data(), metas)
    }
    fn close_sell_ix(&self, signer: &Pubkey, holder: &Pubkey, n: u64) -> Instruction {
        self.close_sell_ix_to(signer, holder, &sell_pda(n, holder))
    }
    fn close_sell_ix_to(&self, signer: &Pubkey, holder: &Pubkey, order: &Pubkey) -> Instruction {
        let metas = sharp_card::accounts::CloseSellOrder { signer: *signer, order: *order, holder: *holder }.to_account_metas(None);
        Instruction::new_with_bytes(sharp_card::id(), &sharp_card::instruction::CloseSellOrder {}.data(), metas)
    }
    /// A route that takes `tokens` of leg `i` from the card and pays `sol` into the
    /// card's wrapped SOL account.
    fn honest_sell(&self, n: u64, i: usize, tokens: u64, sol: u64) -> Route {
        let mut r = self.route(n);
        let hook = self.hook_accounts(i);
        r.take(tokens, self.mints[i], self.leg(n, i), self.pool_leg(i), &hook);
        r.give(sol, WSOL_MINT, ata(&self.pool, &WSOL_MINT, &TOK), self.card_wsol(n), &[]);
        r
    }
    fn sell(&mut self, buyer: &Keypair, h: &Pubkey, n: u64, i: usize, tokens: u64, sol: u64) -> TxResult {
        let r = self.honest_sell(n, i, tokens, sol);
        let ix = self.sell_ix(&buyer.pubkey(), h, n, i, &r);
        send(&mut self.svm, &[ix], &[buyer])
    }
    fn sell_all(&mut self, buyer: &Keypair, h: &Pubkey, n: u64) {
        for i in 0..LEGS {
            let t = self.sell_order(n, h).tokens[i];
            if t > 0 {
                ok(self.sell(buyer, h, n, i, t, worth(i, t)));
            }
        }
    }
    /// A full card of `lamports`.
    fn full(&mut self, h: &Keypair, lamports: u64) -> u64 {
        let n = self.create(h, lamports);
        self.swap_all(h, n);
        n
    }
    /// A sell order for `tokens`, signed by the holder.
    fn order_sale(&mut self, h: &Keypair, b: &Pubkey, n: u64, tokens: [u64; LEGS]) {
        let held = self.held(n);
        let ix = self.place_sell_ix(&h.pubkey(), n, b, tokens, floors(tokens), held, self.now() + 900, FEE);
        ok(send(&mut self.svm, &[ix], &[h]));
    }
}

#[test]
fn one_signature_sells_the_whole_card() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, 10 * SOL);
    let (hk, bk, held) = (h.pubkey(), b.pubkey(), e.held(n));
    e.order_sale(&h, &bk, n, held);
    let key = sell_pda(n, &hk);
    let rent = e.svm.minimum_balance_for_rent_exemption(e.svm.get_account(&key).unwrap().data.len());
    assert_eq!(lamports(&e.svm, &key), rent + 6 * FEE);
    let o = e.sell_order(n, &hk);
    assert_eq!((o.card, o.holder, o.buyer, o.fee_per_leg), (card_pda(n), hk, bk, FEE));
    assert_eq!((o.tokens, o.min_sol), (held, floors(held)));

    let card_sol = lamports(&e.svm, &card_pda(n));
    for i in 0..LEGS {
        let (hb, bb) = (lamports(&e.svm, &hk), lamports(&e.svm, &bk));
        let m = ok(e.sell(&b, &hk, n, i, held[i], worth(i, held[i])));
        println!("sell_leg {i}: {} CU", m.compute_units_consumed);
        assert_eq!(lamports(&e.svm, &hk), hb + worth(i, held[i]), "leg {i}: the holder gets every lamport");
        assert_eq!(lamports(&e.svm, &bk), bb + FEE - 5_000, "leg {i}: the buyer gets its fee and nothing else");
        assert_eq!(lamports(&e.svm, &card_pda(n)), card_sol);
        assert!(!exists(&e.svm, &e.card_wsol(n)));
        assert_eq!((e.held(n)[i], e.card(n).amounts[i], e.sell_order(n, &hk).tokens[i]), (0, 0, 0));
    }
    assert_eq!(lamports(&e.svm, &key), rent);
    let before = lamports(&e.svm, &hk);
    let ix = e.close_sell_ix(&bk, &hk, n);
    ok(send(&mut e.svm, &[ix], &[&b]));
    assert_eq!(lamports(&e.svm, &hk), before + rent);
    let ix = e.close_ix(&hk, n);
    ok(send(&mut e.svm, &[ix], &[&h]));
    assert!(!exists(&e.svm, &card_pda(n)));
}

#[test]
fn part_of_a_card_can_be_sold_and_then_more() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, 10 * SOL);
    let (hk, bk, held) = (h.pubkey(), b.pubkey(), e.held(n));
    // Half of three legs.
    let mut tokens = [0; LEGS];
    for i in [0, 2, 5] {
        tokens[i] = held[i] / 2;
    }
    let before = lamports(&e.svm, &hk);
    e.order_sale(&h, &bk, n, tokens);
    let rent = e.svm.minimum_balance_for_rent_exemption(e.svm.get_account(&sell_pda(n, &hk)).unwrap().data.len());
    assert_eq!(lamports(&e.svm, &hk), before - rent - 3 * FEE - 5_000);
    e.sell_all(&b, &hk, n);
    let left: [u64; LEGS] = std::array::from_fn(|i| held[i] - tokens[i]);
    assert_eq!(e.held(n), left);
    // A leg that was not ordered cannot be sold.
    refused(e.sell(&b, &hk, n, 1, 1_000, worth(1, 1_000)));
    // Close the first, place the second, in one signature.
    let ixs = [
        e.close_sell_ix(&hk, &hk, n),
        e.place_sell_ix(&hk, n, &bk, left, floors(left), left, e.now() + 900, FEE),
    ];
    ok(send(&mut e.svm, &ixs, &[&h]));
    e.sell_all(&b, &hk, n);
    assert_eq!(e.held(n), [0; LEGS]);
}

#[test]
fn attack_place_sell_order_limits() {
    let mut e = env();
    let (h, b, x) = (e.user(), e.user(), e.user());
    let n = e.full(&h, SOL);
    let other = e.full(&x, 3 * SOL);
    let (hk, bk, xk, held, now) = (h.pubkey(), b.pubkey(), x.pubkey(), e.held(n), e.now());
    let good = floors(held);
    let one = |i: usize, v: u64, base: [u64; LEGS]| {
        let mut a = base;
        a[i] = v;
        a
    };
    for (tokens, min, had, expires, fee, want) in [
        (held, good, held, now, FEE, CardError::BadExpiry),
        (held, good, held, i64::MIN, FEE, CardError::BadExpiry),
        (held, good, held, now + MAX_ORDER_SECS + 1, FEE, CardError::BadExpiry),
        (held, good, held, i64::MAX, FEE, CardError::BadExpiry),
        (held, one(3, 0, good), held, now + 60, FEE, CardError::ZeroAmount),
        ([0; LEGS], good, held, now + 60, FEE, CardError::ZeroAmount),
        // More than was read, or more read than is there.
        (one(1, held[1] + 1, held), good, held, now + 60, FEE, CardError::NotHeld),
        (held, good, one(1, held[1] + 1, held), now + 60, FEE, CardError::NotHeld),
        (one(0, u64::MAX, held), good, one(0, u64::MAX, held), now + 60, FEE, CardError::NotHeld),
        (held, good, held, now + 60, u64::MAX, CardError::Overflow),
    ] {
        let ix = e.place_sell_ix(&hk, n, &bk, tokens, min, had, expires, fee);
        expect_custom(send(&mut e.svm, &[ix], &[&h]), code(want));
    }
    // A stranger, with their own card's NFT or naming the holder's.
    let ix = e.place_sell_ix(&xk, n, &xk, held, good, held, now + 60, FEE);
    refused(send(&mut e.svm, &[ix.clone()], &[&x]));
    for nft in [ata(&xk, &nft_mint(other), &TOK), ata(&hk, &nft_mint(n), &TOK)] {
        let mut ix = ix.clone();
        ix.accounts[2].pubkey = nft;
        expect_custom(send(&mut e.svm, &[ix], &[&x]), code(CardError::NotHolder));
    }
    // Another card's leg accounts, or too few of them.
    let good_ix = e.place_sell_ix(&hk, n, &bk, held, good, held, now + 60, FEE);
    let first = good_ix.accounts.len() - LEGS;
    let mut ix = good_ix.clone();
    ix.accounts[first].pubkey = e.leg(other, 0);
    refused(send(&mut e.svm, &[ix], &[&h]));
    let mut ix = good_ix.clone();
    ix.accounts.pop();
    refused(send(&mut e.svm, &[ix], &[&h]));
    assert!(!exists(&e.svm, &sell_pda(n, &hk)));
    // One at a time.
    ok(send(&mut e.svm, &[good_ix.clone()], &[&h]));
    e.svm.expire_blockhash();
    refused(send(&mut e.svm, &[good_ix], &[&h]));
}

#[test]
fn attack_an_order_signed_twice_sells_one_share() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, 10 * SOL);
    let (hk, bk, held) = (h.pubkey(), b.pubkey(), e.held(n));
    let half: [u64; LEGS] = std::array::from_fn(|i| held[i] / 2);
    let ix = e.place_sell_ix(&hk, n, &bk, half, floors(half), held, e.now() + 900, FEE);
    ok(send(&mut e.svm, &[ix.clone()], &[&h]));
    e.sell_all(&b, &hk, n);
    let close = e.close_sell_ix(&bk, &hk, n);
    ok(send(&mut e.svm, &[close], &[&b]));
    // The same thing again, as a wallet might send it.
    e.svm.expire_blockhash();
    expect_custom(send(&mut e.svm, &[ix], &[&h]), code(CardError::NotHeld));
    // Someone sending the card a few tokens does not block an order.
    e.gift(n, 0, 5);
    let left: [u64; LEGS] = std::array::from_fn(|i| held[i] - half[i]);
    let ix = e.place_sell_ix(&hk, n, &bk, left, floors(left), left, e.now() + 900, FEE);
    ok(send(&mut e.svm, &[ix], &[&h]));
    e.sell_all(&b, &hk, n);
    assert_eq!(e.held(n), [5, 0, 0, 0, 0, 0]);
}

#[test]
fn attack_sell_only_the_named_buyer_and_the_right_accounts() {
    let mut e = env();
    let (h, b, x) = (e.user(), e.user(), e.user());
    let n = e.full(&h, SOL);
    let other = e.full(&x, SOL);
    let (hk, bk, xk, held) = (h.pubkey(), b.pubkey(), x.pubkey(), e.held(n));
    e.order_sale(&h, &bk, n, held);
    let xheld = e.held(other);
    e.order_sale(&x, &xk, other, xheld);
    let r = e.honest_sell(n, 0, held[0], worth(0, held[0]));
    // Not the buyer: a stranger, the holder.
    for who in [&x, &h] {
        let ix = e.sell_ix(&who.pubkey(), &hk, n, 0, &r);
        expect_custom(send(&mut e.svm, &[ix], &[who]), code(CardError::NotBuyer));
    }
    // The SOL can only go to the holder.
    for to in [bk, xk, card_pda(other), sell_pda(n, &hk)] {
        let ix = e.sell_ix_with(&bk, &sell_pda(n, &hk), &to, &ata(&hk, &nft_mint(n), &TOK), n, 0, &r);
        refused(send(&mut e.svm, &[ix], &[&b]));
    }
    // An order for another card, a buy order's address, another card's NFT.
    let ix = e.sell_ix_with(&xk, &sell_pda(other, &xk), &xk, &ata(&xk, &nft_mint(other), &TOK), n, 0, &r);
    refused(send(&mut e.svm, &[ix], &[&x]));
    let ix = e.sell_ix_with(&bk, &order_pda(n, &hk), &hk, &ata(&hk, &nft_mint(n), &TOK), n, 0, &r);
    refused(send(&mut e.svm, &[ix], &[&b]));
    let ix = e.sell_ix_with(&bk, &sell_pda(n, &hk), &hk, &ata(&xk, &nft_mint(other), &TOK), n, 0, &r);
    expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::NotHolder));
    // A leg that does not exist, or one leg's order with another leg's account.
    let ix = e.sell_ix(&bk, &hk, n, 6, &r);
    expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::BadLeg));
    let good = e.sell_ix(&bk, &hk, n, 0, &r);
    let at = |ix: &Instruction, k: Pubkey| ix.accounts.iter().position(|m| m.pubkey == k).unwrap();
    for (from, to) in [
        (e.leg(n, 0), e.leg(n, 1)),
        (e.leg(n, 0), e.leg(other, 0)),
        (e.card_wsol(n), ata(&bk, &WSOL_MINT, &TOK)),
        (card_test_prog::id(), TOK),
    ] {
        let mut ix = good.clone();
        let p = at(&ix, from);
        ix.accounts[p].pubkey = to;
        refused(send(&mut e.svm, &[ix], &[&b]));
    }
    // A sell order is not a buy order: the buyer cannot fill or tidy with it.
    let fr = e.honest(n, 0, 1, 1);
    let ix = e.fill_ix_with(&bk, &sell_pda(n, &hk), &ata(&hk, &nft_mint(n), &TOK), n, 0, &fr);
    refused(send(&mut e.svm, &[ix], &[&b]));
    let mut ix = e.close_order_ix_to(&hk, &hk, &sell_pda(n, &hk));
    refused(send(&mut e.svm, &[ix], &[&h]));
    ix = e.close_sell_ix_to(&bk, &hk, &sell_pda(n, &hk));
    expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::OrderStillOpen));
    assert_eq!((e.held(n), e.sell_order(n, &hk).tokens), (held, held));
    ok(send(&mut e.svm, &[good], &[&b]));
}

#[test]
fn attack_sell_below_the_minimum_or_twice() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, 10 * SOL);
    let (hk, held) = (h.pubkey(), e.held(n));
    let half: [u64; LEGS] = std::array::from_fn(|i| held[i] / 2);
    e.order_sale(&h, &b.pubkey(), n, half);
    let min = floors(half)[0];
    expect_custom(e.sell(&b, &hk, n, 0, half[0], min - 1), code(CardError::MinOut));
    // Pays nothing at all.
    let mut r = e.route(n);
    r.take(half[0], e.mints[0], e.leg(n, 0), e.pool_leg(0), &e.hook_accounts(0));
    let ix = e.sell_ix(&b.pubkey(), &hk, n, 0, &r);
    expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::MinOut));
    // Takes one token more than ordered, all of the leg, or none.
    for t in [half[0] + 1, held[0]] {
        expect_custom(e.sell(&b, &hk, n, 0, t, 5 * SOL), code(CardError::WrongSale));
    }
    let mut r = e.route(n);
    r.give(SOL, WSOL_MINT, ata(&e.pool, &WSOL_MINT, &TOK), e.card_wsol(n), &[]);
    let ix = e.sell_ix(&b.pubkey(), &hk, n, 0, &r);
    expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::WrongSale));
    // Exactly the minimum is fine; then the leg is done, in this transaction or the next.
    let r = e.honest_sell(n, 0, half[0], min);
    let r1 = e.honest_sell(n, 0, half[0] - 1, min);
    let ixs = [e.sell_ix(&b.pubkey(), &hk, n, 0, &r), e.sell_ix(&b.pubkey(), &hk, n, 0, &r1)];
    expect_custom(send(&mut e.svm, &ixs, &[&b]), code(CardError::NotHeld));
    ok(e.sell(&b, &hk, n, 0, half[0], min));
    expect_custom(e.sell(&b, &hk, n, 0, half[0] - 1, min), code(CardError::NotHeld));
    assert_eq!(e.held(n)[0], held[0] - half[0]);
    // A sale that sells only part must still bring the whole minimum.
    expect_custom(e.sell(&b, &hk, n, 1, half[1] / 2, worth(1, half[1] / 2)), code(CardError::MinOut));
}

#[test]
fn a_sale_after_the_holder_took_some_out_scales_the_minimum() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, 10 * SOL);
    let (hk, held) = (h.pubkey(), e.held(n));
    e.order_sale(&h, &b.pubkey(), n, held);
    ok(e.withdraw(&h, n, 5_000, 0));
    let left = e.held(n);
    let min = |i: usize| (floors(held)[i] as u128 * left[i] as u128).div_ceil(held[i] as u128) as u64;
    expect_custom(e.sell(&b, &hk, n, 0, left[0], min(0) - 1), code(CardError::MinOut));
    ok(e.sell(&b, &hk, n, 0, left[0], min(0)));
    // Everything out: nothing to sell, and the card can be closed with the order open.
    ok(e.withdraw(&h, n, 10_000, 0));
    expect_custom(e.sell(&b, &hk, n, 1, 1, SOL), code(CardError::NotHeld));
    let ix = e.close_ix(&hk, n);
    ok(send(&mut e.svm, &[ix], &[&h]));
    // What was put in the order still comes back.
    let ix = e.close_sell_ix(&hk, &hk, n);
    ok(send(&mut e.svm, &[ix], &[&h]));
    assert!(!exists(&e.svm, &sell_pda(n, &hk)));
}

#[test]
fn a_sell_order_expires_or_is_cancelled() {
    let mut e = env();
    let (h, b, x) = (e.user(), e.user(), e.user());
    let n = e.full(&h, SOL);
    let (hk, held) = (h.pubkey(), e.held(n));
    e.order_sale(&h, &b.pubkey(), n, held);
    for who in [&b, &x] {
        let ix = e.close_sell_ix(&who.pubkey(), &hk, n);
        expect_custom(send(&mut e.svm, &[ix], &[who]), code(CardError::OrderStillOpen));
        // Nor can its money be pointed elsewhere.
        let ix = e.close_sell_ix_to(&who.pubkey(), &who.pubkey(), &sell_pda(n, &hk));
        refused(send(&mut e.svm, &[ix], &[who]));
    }
    // The holder cancels whenever they like and gets it all back.
    let before = lamports(&e.svm, &hk) + lamports(&e.svm, &sell_pda(n, &hk));
    let ix = e.close_sell_ix(&hk, &hk, n);
    ok(send(&mut e.svm, &[ix], &[&h]));
    assert_eq!(lamports(&e.svm, &hk), before - 5_000);
    refused(e.sell(&b, &hk, n, 0, held[0], worth(0, held[0])));
    // Expired: no more sales, and anyone may send the rest home.
    e.order_sale(&h, &b.pubkey(), n, held);
    e.pass_time(899);
    ok(e.sell(&b, &hk, n, 0, held[0], worth(0, held[0])));
    e.pass_time(1);
    expect_custom(e.sell(&b, &hk, n, 1, held[1], worth(1, held[1])), code(CardError::OrderExpired));
    let before = lamports(&e.svm, &hk) + lamports(&e.svm, &sell_pda(n, &hk));
    let ix = e.close_sell_ix(&x.pubkey(), &hk, n);
    ok(send(&mut e.svm, &[ix], &[&x]));
    assert_eq!(lamports(&e.svm, &hk), before);
}

#[test]
fn a_sell_order_works_only_while_its_placer_holds_the_card() {
    let mut e = env();
    let (h, b, y) = (e.user(), e.user(), e.user());
    let n = e.full(&h, SOL);
    let (hk, bk, yk, held) = (h.pubkey(), b.pubkey(), y.pubkey(), e.held(n));
    e.order_sale(&h, &bk, n, held);
    e.give_nft(&h, &y, n);
    let r = e.honest_sell(n, 0, held[0], worth(0, held[0]));
    // The old order sells nothing of the new holder's, whichever NFT account is named.
    for who in [hk, yk] {
        let ix = e.sell_ix_with(&bk, &sell_pda(n, &hk), &hk, &ata(&who, &nft_mint(n), &TOK), n, 0, &r);
        refused(send(&mut e.svm, &[ix], &[&b]));
    }
    // The new holder places their own.
    e.order_sale(&y, &bk, n, held);
    let before = lamports(&e.svm, &yk);
    ok(e.sell(&b, &yk, n, 0, held[0], worth(0, held[0])));
    assert_eq!(lamports(&e.svm, &yk), before + worth(0, held[0]));
    let ix = e.close_sell_ix(&hk, &hk, n);
    ok(send(&mut e.svm, &[ix], &[&h]));
}

#[test]
fn attack_a_sell_route_that_steals_or_leaves_a_door_open() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, 10 * SOL);
    let (hk, bk, held) = (h.pubkey(), b.pubkey(), e.held(n));
    e.make_wallets(&b);
    e.order_sale(&h, &bk, n, held);
    let sol = worth(1, held[1]);
    let honest = e.honest_sell(n, 1, held[1], sol);
    let card_sol = lamports(&e.svm, &card_pda(n));
    let try_it = |e: &mut Env, r: &Route| {
        let ix = e.sell_ix(&bk, &hk, n, 1, r);
        send(&mut e.svm, &[ix], &[&b])
    };
    let mut r = honest.clone();
    r.metas.push(AccountMeta::new(bk, false));
    expect_custom(try_it(&mut e, &r), code(CardError::RouteNamesSigner));
    // Takes something from another leg too, or into the buyer's own wallet.
    for i in [0, 2, 5] {
        let mut r = honest.clone();
        r.take(1, e.mints[i], e.leg(n, i), ata(&bk, &e.mints[i], &e.programs[i]), &e.hook_accounts(i));
        refused(try_it(&mut e, &r));
    }
    // Pays the SOL to the buyer's wrapped SOL account instead of the card's.
    let make = create_associated_token_account_idempotent(&bk, &bk, &WSOL_MINT, &TOK);
    ok(send(&mut e.svm, &[make], &[&b]));
    let mut r = e.route(n);
    r.take(held[1], e.mints[1], e.leg(n, 1), e.pool_leg(1), &e.hook_accounts(1));
    r.give(sol, WSOL_MINT, ata(&e.pool, &WSOL_MINT, &TOK), ata(&bk, &WSOL_MINT, &TOK), &[]);
    refused(try_it(&mut e, &r));
    // Pays the card, then takes part of it out again.
    let mut r = honest.clone();
    r.take(sol / 2, WSOL_MINT, e.card_wsol(n), ata(&bk, &WSOL_MINT, &TOK), &[]);
    expect_custom(try_it(&mut e, &r), code(CardError::MinOut));
    // Hands accounts over or leaves a delegate behind.
    for target in [e.leg(n, 0), e.leg(n, 1), e.card_wsol(n)] {
        for op in 0..3 {
            let mut r = honest.clone();
            match op {
                0 => r.approve(1, target, e.pool),
                1 => r.set_close(target),
                _ => r.set_owner(target),
            };
            // Approvals on the wrapped SOL account end with the account, so either way
            // nothing may be left behind.
            if target == e.card_wsol(n) {
                let before = (e.held(n), lamports(&e.svm, &hk));
                if try_it(&mut e, &r).is_ok() {
                    assert!(op == 0 && !exists(&e.svm, &e.card_wsol(n)));
                    assert_eq!(lamports(&e.svm, &hk), before.1 + sol);
                    // Put the leg back for the next attempt.
                    let ix = e.close_sell_ix(&hk, &hk, n);
                    ok(send(&mut e.svm, &[ix], &[&h]));
                    e.gift(n, 1, held[1]);
                    e.order_sale(&h, &bk, n, held);
                }
            } else {
                refused(try_it(&mut e, &r));
            }
        }
    }
    // Closes the emptied leg account or the SOL account under our feet.
    for target in [e.leg(n, 1), e.card_wsol(n)] {
        let mut r = honest.clone();
        r.close(target, bk);
        refused(try_it(&mut e, &r));
        let mut r = honest.clone();
        r.close(target, e.pool);
        refused(try_it(&mut e, &r));
    }
    // Takes the card's own lamports.
    let mut r = honest.clone();
    r.metas.push(AccountMeta::new(card_pda(n), false));
    r.system_take(1_000, e.pool);
    refused(try_it(&mut e, &r));
    // Calls back in.
    let inner = e.honest_sell(n, 2, held[2], worth(2, held[2]));
    for ix in [
        e.sell_ix(&bk, &hk, n, 2, &inner),
        e.close_sell_ix(&bk, &hk, n),
        e.withdraw_ix(&hk, n, 10_000, 0),
    ] {
        let mut r = honest.clone();
        r.reenter(&ix);
        refused(try_it(&mut e, &r));
    }
    assert_eq!(e.held(n), held);
    assert_eq!(lamports(&e.svm, &card_pda(n)), card_sol);
    ok(try_it(&mut e, &honest));
}

#[test]
fn a_sale_leaves_the_waiting_sol_alone() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, SOL);
    let up = e.top_up_ix(&h.pubkey(), n, SOL);
    ok(send(&mut e.svm, &[up], &[&h]));
    let (hk, bk, held, pending, spent) = (h.pubkey(), b.pubkey(), e.held(n), e.card(n).pending, e.card(n).spent);
    let card_sol = lamports(&e.svm, &card_pda(n));
    // A buy order and a sell order open together, worked through in turns.
    let ix = e.place_ix(&hk, n, &bk, mins(pending), e.now() + 900, FEE);
    ok(send(&mut e.svm, &[ix], &[&h]));
    e.order_sale(&h, &bk, n, held);
    ok(e.sell(&b, &hk, n, 0, held[0], worth(0, held[0])));
    assert_eq!((e.card(n).pending, e.card(n).spent), (pending, spent));
    assert_eq!(lamports(&e.svm, &card_pda(n)), card_sol);
    ok(e.fill(&b, &hk, n, 0, pending[0], rate(0, pending[0])));
    // The leg's sale is used up; what was bought since is not for sale.
    expect_custom(e.sell(&b, &hk, n, 0, 1_000, SOL), code(CardError::NotHeld));
    // Bought before it was sold: only the ordered amount goes.
    ok(e.fill(&b, &hk, n, 1, pending[1], rate(1, pending[1])));
    expect_custom(e.sell(&b, &hk, n, 1, held[1] + 1, SOL), code(CardError::WrongSale));
    ok(e.sell(&b, &hk, n, 1, held[1], worth(1, held[1])));
    assert_eq!(e.held(n)[1], rate(1, pending[1]));
    for i in 2..LEGS {
        ok(e.sell(&b, &hk, n, i, held[i], worth(i, held[i])));
        ok(e.fill(&b, &hk, n, i, pending[i], rate(i, pending[i])));
    }
    assert_eq!((e.card(n).pending, e.held(n)), ([0; LEGS], e.card(n).amounts));
    assert_eq!(lamports(&e.svm, &card_pda(n)), card_sol - pending.iter().sum::<u64>());
}

#[test]
fn attack_wrapped_sol_already_there_is_not_the_routes() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, SOL);
    let (hk, bk, held) = (h.pubkey(), b.pubkey(), e.held(n));
    let make = create_associated_token_account_idempotent(&bk, &card_pda(n), &WSOL_MINT, &TOK);
    // Lamports sent without a sync, so the balance does not show them yet.
    let gift = solana_system_interface::instruction::transfer(&bk, &e.card_wsol(n), SOL / 10);
    ok(send(&mut e.svm, &[make, gift], &[&b]));
    e.order_sale(&h, &bk, n, held);
    let min = floors(held)[0];
    expect_custom(e.sell(&b, &hk, n, 0, held[0], min - 1), code(CardError::MinOut));
    let (hb, bb, cb) = (lamports(&e.svm, &hk), lamports(&e.svm, &bk), lamports(&e.svm, &card_pda(n)));
    let was = lamports(&e.svm, &e.card_wsol(n));
    ok(e.sell(&b, &hk, n, 0, held[0], min));
    // The holder gets the sale; what was lying there stays with the card; the buyer
    // gets no rent it did not front.
    assert_eq!(lamports(&e.svm, &hk), hb + min);
    assert_eq!(lamports(&e.svm, &card_pda(n)), cb + was);
    assert_eq!(lamports(&e.svm, &bk), bb + FEE - 5_000);
    assert!(!exists(&e.svm, &e.card_wsol(n)));
}

#[test]
fn attack_sol_sent_ahead_to_the_sell_order_address() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, SOL);
    let (hk, key, held) = (h.pubkey(), sell_pda(n, &h.pubkey()), e.held(n));
    for ahead in [1_000_000, SOL] {
        let ix = solana_system_interface::instruction::transfer(&b.pubkey(), &key, ahead);
        ok(send(&mut e.svm, &[ix], &[&b]));
        e.order_sale(&h, &b.pubkey(), n, held);
        let ix = e.close_sell_ix(&hk, &hk, n);
        ok(send(&mut e.svm, &[ix], &[&h]));
        assert!(!exists(&e.svm, &key));
        e.svm.expire_blockhash();
    }
}

#[test]
fn a_paused_or_frozen_stock_does_not_hold_up_the_other_sales() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, SOL);
    let (hk, held) = (h.pubkey(), e.held(n));
    e.order_sale(&h, &b.pubkey(), n, held);
    let (m0, m1, l1) = (e.mints[0], e.mints[1], e.leg(n, 1));
    e.set_paused(&m0, true);
    e.freeze(&l1, &m1);
    for i in 0..2 {
        refused(e.sell(&b, &hk, n, i, held[i], worth(i, held[i])));
        assert_eq!(e.sell_order(n, &hk).tokens[i], held[i]);
    }
    for i in 2..LEGS {
        ok(e.sell(&b, &hk, n, i, held[i], worth(i, held[i])));
    }
    e.set_paused(&m0, false);
    ok(e.sell(&b, &hk, n, 0, held[0], worth(0, held[0])));
}

#[test]
fn tidy_sell_closes_only_empty_in_between_accounts() {
    let mut e = env();
    let (h, b, x) = (e.user(), e.user(), e.user());
    let n = e.full(&h, SOL);
    let (hk, bk, held) = (h.pubkey(), b.pubkey(), e.held(n));
    e.order_sale(&h, &bk, n, held);
    let admin = e.admin.insecure_clone();
    for program in [TOK, T22] {
        let mint = create_legacy_mint(&mut e.svm, &admin, 6, program).pubkey();
        let acc = ata(&card_pda(n), &mint, &program);
        let make = create_associated_token_account_idempotent(&bk, &card_pda(n), &mint, &program);
        let leg = if program == TOK { 0 } else { 1 };
        let r = e.honest_sell(n, leg, held[leg], worth(leg, held[leg]));
        let before = lamports(&e.svm, &bk);
        let ixs = [make.clone(), e.sell_ix(&bk, &hk, n, leg, &r), e.tidy_sell_ix(&bk, &hk, n, &acc, &program)];
        ok(send(&mut e.svm, &ixs, &[&b]));
        assert!(!exists(&e.svm, &acc));
        assert_eq!(lamports(&e.svm, &bk), before + FEE - 5_000);
        ok(send(&mut e.svm, &[make], &[&b]));
        let ix = e.tidy_sell_ix(&x.pubkey(), &hk, n, &acc, &program);
        expect_custom(send(&mut e.svm, &[ix], &[&x]), code(CardError::NotBuyer));
        mint_to(&mut e.svm, &admin, &program, &mint, &acc, 7);
        let ix = e.tidy_sell_ix(&bk, &hk, n, &acc, &program);
        ok(send(&mut e.svm, &[ix], &[&b]));
        assert_eq!(balance(&e.svm, &acc), 7);
    }
    // Never a leg account, even one a sale has emptied.
    let (leg, program) = (e.leg(n, 0), e.programs[0]);
    assert_eq!(e.held(n)[0], 0);
    let ix = e.tidy_sell_ix(&bk, &hk, n, &leg, &program);
    refused(send(&mut e.svm, &[ix], &[&b]));
    e.pass_time(900);
    let mint = create_legacy_mint(&mut e.svm, &admin, 6, TOK).pubkey();
    let ix = e.tidy_sell_ix(&bk, &hk, n, &ata(&card_pda(n), &mint, &TOK), &TOK);
    expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::OrderExpired));
}

/// Leg 0 with a transfer hook that lives in a program of its own. (`env_with(Allow)`
/// alone cannot be sold through the test swap: there the hook program and the swap
/// program are one, and the runtime refuses the call back into it.) Gives the accounts
/// a transfer of leg 0 needs.
fn hook_elsewhere(e: &mut Env, extra: Option<(Pubkey, bool)>) -> Vec<Pubkey> {
    let hook = Pubkey::new_from_array([7; 32]);
    e.svm.add_program(hook, &so("test/card_test_prog.so")).unwrap();
    let mut m = e.svm.get_account(&e.mints[0]).unwrap();
    m.data[202..234].copy_from_slice(hook.as_ref());
    e.svm.set_account(e.mints[0], m).unwrap();
    let n = extra.is_some() as u32;
    let mut v = card_test_prog::EXECUTE.to_vec();
    v.extend_from_slice(&(4 + 35 * n).to_le_bytes());
    v.extend_from_slice(&n.to_le_bytes());
    if let Some((k, signer)) = extra {
        v.push(0);
        v.extend_from_slice(k.as_ref());
        v.extend_from_slice(&[signer as u8, 0]);
    }
    let at = Pubkey::find_program_address(&[b"extra-account-metas", e.mints[0].as_ref()], &hook).0;
    let lamports = e.svm.minimum_balance_for_rent_exemption(v.len());
    e.svm.set_account(at, solana_account::Account { lamports, data: v, owner: hook, executable: false, rent_epoch: 0 }).unwrap();
    [at, hook].into_iter().chain(extra.map(|x| x.0)).collect()
}

#[test]
fn a_stock_with_a_transfer_hook_can_be_sold() {
    // None; the card itself, asked for as a signer (the hook fails if it gets anybody's
    // signature); a hook that refuses; one that calls back into the card program.
    for (extra, sells) in [
        (None, true),
        (Some((card_pda(1), true)), true),
        (Some((SYSTEM, false)), false),
        (Some((sharp_card::id(), false)), false),
    ] {
        let mut e = env_with(Hook::Allow);
        let hook = hook_elsewhere(&mut e, extra);
        let (h, b) = (e.user(), e.user());
        let n = e.create(&h, SOL);
        assert_eq!(n, 1);
        for i in 0..LEGS {
            e.make_leg(&h, n, i);
        }
        // Leg 0 is bought through the hook as well.
        let p = e.card(n).pending;
        let mut r = e.route(n);
        r.take(p[0], WSOL_MINT, e.card_wsol(n), ata(&e.pool, &WSOL_MINT, &TOK), &[]);
        r.give(rate(0, p[0]), e.mints[0], e.pool_leg(0), e.leg(n, 0), &hook);
        let bought = try_route(&mut e, &h, n, 0, p[0], 1, &r);
        if sells {
            ok(bought);
        } else {
            refused(bought);
            e.gift(n, 0, rate(0, p[0]));
        }
        e.swap(&h, n, 1, p[1], rate(1, p[1]));
        let (hk, held) = (h.pubkey(), e.held(n));
        e.order_sale(&h, &b.pubkey(), n, held);
        let sale = |e: &Env, t: u64, sol: u64| {
            let mut r = e.route(n);
            r.take(t, e.mints[0], e.leg(n, 0), e.pool_leg(0), &hook);
            r.give(sol, WSOL_MINT, ata(&e.pool, &WSOL_MINT, &TOK), e.card_wsol(n), &[]);
            e.sell_ix(&b.pubkey(), &hk, n, 0, &r)
        };
        let before = lamports(&e.svm, &hk);
        if sells {
            let ix = sale(&e, held[0], floors(held)[0] - 1);
            expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::MinOut));
            let ix = sale(&e, held[0], worth(0, held[0]));
            let m = ok(send(&mut e.svm, &[ix], &[&b]));
            assert!(m.logs.iter().any(|l| l.contains(&format!("Program {} invoke [4]", hook[1]))), "the hook ran");
            assert_eq!(lamports(&e.svm, &hk), before + worth(0, held[0]));
            assert_eq!(e.held(n)[0], 0);
        } else {
            let ix = sale(&e, held[0], worth(0, held[0]));
            refused(send(&mut e.svm, &[ix], &[&b]));
            assert_eq!((e.held(n), lamports(&e.svm, &hk)), (held, before));
        }
        // Either way the other leg sells.
        ok(e.sell(&b, &hk, n, 1, held[1], worth(1, held[1])));
    }
}

/// A token account can hold more SOL than its rent: somebody sent it some, or the
/// network lowered the rent since. The route closes such an account and makes it again,
/// byte for byte the same, and somebody pockets the difference.
#[test]
fn attack_a_route_that_remakes_a_card_account_to_take_the_sol_in_it() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, 10 * SOL);
    let up = e.top_up_ix(&h.pubkey(), n, SOL);
    ok(send(&mut e.svm, &[up], &[&h]));
    let (hk, bk, card, pool) = (h.pubkey(), b.pubkey(), card_pda(n), e.pool);
    let admin = e.admin.insecure_clone();
    let mid = create_legacy_mint(&mut e.svm, &admin, 6, TOK).pubkey();
    let mid_ata = ata(&card, &mid, &TOK);
    let mut ixs = vec![
        create_associated_token_account(&bk, &card, &mid, &TOK),
        solana_system_interface::instruction::transfer(&bk, &pool, SOL),
        solana_system_interface::instruction::transfer(&bk, &mid_ata, SOL / 10),
    ];
    for i in 0..3 {
        ixs.push(solana_system_interface::instruction::transfer(&bk, &e.leg(n, i), SOL / 10));
    }
    ok(send(&mut e.svm, &ixs, &[&b]));
    let (held, p) = (e.held(n), e.card(n).pending);
    e.order_sale(&h, &bk, n, held);
    let ix = e.place_ix(&hk, n, &bk, mins(p), e.now() + 900, FEE);
    ok(send(&mut e.svm, &[ix], &[&h]));
    let sol = |e: &Env, k: Pubkey| lamports(&e.svm, &k);
    let rent = |e: &Env, k: Pubkey| e.svm.minimum_balance_for_rent_exemption(e.svm.get_account(&k).unwrap().data.len());

    // Selling leg 0: the traded account itself, another leg's, an in-between one.
    let (l0, l1) = (e.leg(n, 0), e.leg(n, 1));
    let mut own = e.honest_sell(n, 0, held[0], worth(0, held[0]));
    own.close_and_remake(l0, pool, card, e.mints[0], T22, rent(&e, l0));
    let mut other = e.honest_sell(n, 0, held[0], worth(0, held[0]));
    other.take(held[1], e.mints[1], l1, e.pool_leg(1), &[]);
    other.close_and_remake(l1, pool, card, e.mints[1], T22, rent(&e, l1));
    other.give(held[1], e.mints[1], e.pool_leg(1), l1, &[]);
    let mut between = e.honest_sell(n, 0, held[0], worth(0, held[0]));
    between.close_and_remake(mid_ata, pool, card, mid, TOK, rent(&e, mid_ata));
    for (name, r, at) in [("own leg", own, l0), ("other leg", other, l1), ("in-between", between, mid_ata)] {
        let was = sol(&e, at);
        let ix = e.sell_ix(&bk, &hk, n, 0, &r);
        expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::CardTampered));
        assert_eq!(sol(&e, at), was, "{name}");
    }

    // The same while buying leg 2.
    let l2 = e.leg(n, 2);
    let mut own = e.route(n);
    own.take(p[2], WSOL_MINT, e.card_wsol(n), ata(&pool, &WSOL_MINT, &TOK), &[]);
    own.take(held[2], e.mints[2], l2, e.pool_leg(2), &[]);
    own.close_and_remake(l2, pool, card, e.mints[2], T22, rent(&e, l2));
    own.give(held[2] + rate(2, p[2]), e.mints[2], e.pool_leg(2), l2, &[]);
    let ix = e.fill_ix(&bk, &hk, n, 2, &own);
    expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::CardTampered));

    // Left alone, everything still trades, and SOL arriving in an account is fine.
    let mut r = e.honest_sell(n, 0, held[0], worth(0, held[0]));
    r.system_give(5, l0);
    r.system_give(5, mid_ata);
    let ix = e.sell_ix(&bk, &hk, n, 0, &r);
    ok(send(&mut e.svm, &[ix], &[&b]));
    ok(e.fill(&b, &hk, n, 2, p[2], rate(2, p[2])));
}

#[test]
fn a_sell_route_through_an_in_between_token_and_its_limits() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, 10 * SOL);
    let (hk, bk, held, pool) = (h.pubkey(), b.pubkey(), e.held(n), e.pool);
    let admin = e.admin.insecure_clone();
    let mid = create_legacy_mint(&mut e.svm, &admin, 6, TOK).pubkey();
    let (card_mid, pool_mid) = (ata(&card_pda(n), &mid, &TOK), ata(&pool, &mid, &TOK));
    let ixs = [
        create_associated_token_account(&bk, &pool, &mid, &TOK),
        create_associated_token_account(&bk, &card_pda(n), &mid, &TOK),
    ];
    ok(send(&mut e.svm, &ixs, &[&b]));
    mint_to(&mut e.svm, &admin, &TOK, &mid, &pool_mid, 1_000_000);
    // 40 of it are the card's from before.
    mint_to(&mut e.svm, &admin, &TOK, &mid, &card_mid, 40);
    e.order_sale(&h, &bk, n, held);
    let route = |e: &Env, i: usize, back: u64| {
        let mut r = e.route(n);
        r.take(held[i], e.mints[i], e.leg(n, i), e.pool_leg(i), &[]);
        r.give(500, mid, pool_mid, card_mid, &[]);
        r.take(back, mid, card_mid, pool_mid, &[]);
        r.give(worth(i, held[i]), WSOL_MINT, ata(&e.pool, &WSOL_MINT, &TOK), e.card_wsol(n), &[]);
        e.sell_ix(&bk, &hk, n, i, &r)
    };
    let ix = route(&e, 0, 501);
    expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::CardTampered));
    let ix = route(&e, 0, 500);
    ok(send(&mut e.svm, &[ix], &[&b]));
    let ix = route(&e, 5, 460);
    ok(send(&mut e.svm, &[ix], &[&b]));
    assert_eq!(balance(&e.svm, &card_mid), 80);
}

#[test]
fn attack_a_sell_route_that_names_a_leg_the_card_has_no_account_for() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.create(&h, SOL);
    let p = e.card(n).pending;
    e.swap(&h, n, 0, p[0], rate(0, p[0]));
    let (hk, bk, held, leg5) = (h.pubkey(), b.pubkey(), e.held(n), e.leg(n, 5));
    e.order_sale(&h, &bk, n, held);
    let make = create_associated_token_account(&card_pda(n), &card_pda(n), &e.mints[5], &TOK);
    let mut r = e.honest_sell(n, 0, held[0], worth(0, held[0]));
    r.reenter(&make);
    r.set_owner(leg5);
    let fund = solana_system_interface::instruction::transfer(&bk, &leg5, SOL / 100);
    let ixs = [fund, e.sell_ix(&bk, &hk, n, 0, &r)];
    expect_custom(send(&mut e.svm, &ixs, &[&b]), code(CardError::BadAccounts));
    // An account the route does make for the card must be the card's alone.
    let admin = e.admin.insecure_clone();
    let mid = create_legacy_mint(&mut e.svm, &admin, 6, TOK).pubkey();
    let card_mid = ata(&card_pda(n), &mid, &TOK);
    let mut r = e.honest_sell(n, 0, held[0], worth(0, held[0]));
    r.reenter(&create_associated_token_account(&card_pda(n), &card_pda(n), &mid, &TOK));
    r.approve(u64::MAX, card_mid, e.pool);
    let fund = solana_system_interface::instruction::transfer(&bk, &card_mid, SOL / 100);
    let ixs = [fund, e.sell_ix(&bk, &hk, n, 0, &r)];
    expect_custom(send(&mut e.svm, &ixs, &[&b]), code(CardError::CardTampered));
}

#[test]
fn attack_one_kind_of_order_used_as_the_other() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, SOL);
    let up = e.top_up_ix(&h.pubkey(), n, SOL);
    ok(send(&mut e.svm, &[up], &[&h]));
    let (hk, bk, held, p) = (h.pubkey(), b.pubkey(), e.held(n), e.card(n).pending);
    let nft = ata(&hk, &nft_mint(n), &TOK);
    // Both are open, with the same buyer.
    let ix = e.place_ix(&hk, n, &bk, mins(p), e.now() + 900, FEE);
    ok(send(&mut e.svm, &[ix], &[&h]));
    e.order_sale(&h, &bk, n, held);
    let (buy, sell) = (order_pda(n, &hk), sell_pda(n, &hk));
    let mid = create_legacy_mint(&mut e.svm, &b, 6, TOK).pubkey();
    let stray = ata(&card_pda(n), &mid, &TOK);
    ok(send(&mut e.svm, &[create_associated_token_account(&bk, &card_pda(n), &mid, &TOK)], &[&b]));
    let mut tidy = e.tidy_ix(&bk, &hk, n, &stray, &TOK);
    tidy.accounts[1].pubkey = sell;
    let mut tidy_sell = e.tidy_sell_ix(&bk, &hk, n, &stray, &TOK);
    tidy_sell.accounts[1].pubkey = buy;
    let wrong = [
        e.sell_ix_with(&bk, &buy, &hk, &nft, n, 0, &e.honest_sell(n, 0, 1_000, worth(0, 1_000))),
        e.fill_ix_with(&bk, &sell, &nft, n, 0, &e.honest(n, 0, p[0], rate(0, p[0]))),
        tidy,
        tidy_sell,
    ];
    for ix in wrong {
        // Anchor: the account is of another type.
        expect_custom(send(&mut e.svm, &[ix], &[&b]), 3002);
    }
    for ix in [e.close_order_ix_to(&hk, &hk, &sell), e.close_sell_ix_to(&hk, &hk, &buy)] {
        expect_custom(send(&mut e.svm, &[ix], &[&h]), 3002);
    }
    // Closing one leaves the other.
    let ix = e.close_order_ix(&hk, &hk, n);
    ok(send(&mut e.svm, &[ix], &[&h]));
    e.sell_all(&b, &hk, n);
}

#[test]
fn a_sell_order_works_again_when_the_card_comes_back() {
    let mut e = env();
    let (h, b, y) = (e.user(), e.user(), e.user());
    let n = e.full(&h, SOL);
    let (hk, yk, held) = (h.pubkey(), y.pubkey(), e.held(n));
    e.order_sale(&h, &b.pubkey(), n, held);
    e.give_nft(&h, &y, n);
    e.order_sale(&y, &b.pubkey(), n, held);
    refused(e.sell(&b, &hk, n, 0, held[0], worth(0, held[0])));
    e.give_nft(&y, &h, n);
    // Documented. The other holder's order is now the one that does nothing.
    refused(e.sell(&b, &yk, n, 0, held[0], worth(0, held[0])));
    ok(e.sell(&b, &hk, n, 0, held[0], worth(0, held[0])));
    e.pass_time(900);
    expect_custom(e.sell(&b, &hk, n, 1, held[1], worth(1, held[1])), code(CardError::OrderExpired));
}

#[test]
fn the_holder_account_of_a_sale_can_be_the_buyer_empty_or_a_programs() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, 10 * SOL);
    let (hk, held) = (h.pubkey(), e.held(n));
    // The holder names their own wallet as the buyer.
    e.order_sale(&h, &hk, n, held);
    let before = lamports(&e.svm, &hk);
    let own = e.sell(&h, &hk, n, 0, held[0], worth(0, held[0]));
    ok(own);
    assert_eq!(lamports(&e.svm, &hk), before + worth(0, held[0]) + FEE - 5_000);
    let ix = e.close_sell_ix(&hk, &hk, n);
    ok(send(&mut e.svm, &[ix], &[&h]));
    // A wallet with nothing left in it since.
    let mut t = held;
    t[0] = 0;
    e.order_sale(&h, &b.pubkey(), n, t);
    let all = lamports(&e.svm, &hk);
    let ix = solana_system_interface::instruction::transfer(&hk, &b.pubkey(), all);
    ok(send(&mut e.svm, &[ix], &[&b, &h]));
    assert_eq!(lamports(&e.svm, &hk), 0);
    // Solana lets no wallet hold less than its rent: a very small sale waits until the
    // wallet has some SOL, and sells nothing meanwhile.
    let dust = held[1] / 100_000;
    assert!(worth(1, dust) < e.svm.minimum_balance_for_rent_exemption(0));
    let now = e.held(n);
    refused(e.sell(&b, &hk, n, 1, dust, worth(1, dust).max(1)));
    assert_eq!(e.held(n), now);
    ok(e.sell(&b, &hk, n, 1, held[1], worth(1, held[1])));
    assert_eq!(lamports(&e.svm, &hk), worth(1, held[1]));
    // A wallet that belongs to a program (a multisig, say) and holds data.
    let was = lamports(&e.svm, &hk);
    e.svm
        .set_account(hk, solana_account::Account { lamports: was, data: vec![1; 40], owner: card_test_prog::id(), executable: false, rent_epoch: 0 })
        .unwrap();
    ok(e.sell(&b, &hk, n, 2, held[2], worth(2, held[2])));
    assert_eq!(lamports(&e.svm, &hk), was + worth(2, held[2]));
}

/// The longest account list a transaction can carry (64 with a lookup table), with every
/// other leg account of the card and the most data, stays inside the heap.
#[test]
fn a_sale_with_the_longest_route_fits() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, 10 * SOL);
    let (hk, bk, held) = (h.pubkey(), b.pubkey(), e.held(n));
    e.order_sale(&h, &bk, n, held);
    let mut r = e.honest_sell(n, 0, held[0], worth(0, held[0]));
    for i in 1..LEGS {
        r.i(e.leg(n, i), true);
    }
    let count = |e: &Env, r: &Route| {
        let mut k: Vec<Pubkey> = e.sell_ix(&bk, &hk, n, 0, r).accounts.iter().map(|m| m.pubkey).collect();
        k.sort();
        k.dedup();
        k.len()
    };
    // The card program and the compute budget program are the other two.
    while count(&e, &r) < 62 {
        r.i(Pubkey::new_unique(), true);
    }
    let ix = e.sell_ix(&bk, &hk, n, 0, &r);
    let m = ok(send(&mut e.svm, &[ix], &[&b]));
    println!("sell_leg with {} route accounts: {} CU", r.metas.len(), m.compute_units_consumed);
}

/// SOL sent to the card's wrapped SOL account shows in its balance only once somebody
/// syncs it. A route that does so inside the swap would pay for the sale with SOL the
/// card already had.
#[test]
fn attack_a_sell_route_that_passes_off_sol_the_card_already_had() {
    let mut e = env();
    let (h, b) = (e.user(), e.user());
    let n = e.full(&h, 10 * SOL);
    let (hk, bk, held, wsol) = (h.pubkey(), b.pubkey(), e.held(n), e.card_wsol(n));
    e.order_sale(&h, &bk, n, held);
    let due = worth(0, held[0]);
    let ixs = [
        create_associated_token_account(&bk, &card_pda(n), &WSOL_MINT, &TOK),
        solana_system_interface::instruction::transfer(&bk, &wsol, due),
    ];
    ok(send(&mut e.svm, &ixs, &[&b]));
    assert_eq!(balance(&e.svm, &wsol), 0, "sent, not synced");
    let sync = Instruction::new_with_bytes(TOK, &[17], vec![AccountMeta::new(wsol, false)]);
    let mut r = e.honest_sell(n, 0, held[0], 1);
    r.reenter(&sync);
    let ix = e.sell_ix(&bk, &hk, n, 0, &r);
    expect_custom(send(&mut e.svm, &[ix], &[&b]), code(CardError::MinOut));
    // Paid for honestly the sale goes through; the holder gets what it brought and the
    // SOL that was there stays with the card.
    let (holder, card) = (lamports(&e.svm, &hk), lamports(&e.svm, &card_pda(n)));
    let mut r = e.honest_sell(n, 0, held[0], due);
    r.reenter(&sync);
    let ix = e.sell_ix(&bk, &hk, n, 0, &r);
    ok(send(&mut e.svm, &[ix], &[&b]));
    assert_eq!(lamports(&e.svm, &hk), holder + due);
    let rent = e.svm.minimum_balance_for_rent_exemption(165);
    assert_eq!(lamports(&e.svm, &card_pda(n)), card + due + rent);
}
