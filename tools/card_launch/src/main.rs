//! Used by the scripts in `launch/`. It makes no network calls and sends nothing: the
//! scripts pass chain data in and send what `init` prints.
//!
//!   card_launch addresses MINTS                         K=V lines, the lookup table's list among them
//!   card_launch card NUMBER                             the address of card NUMBER
//!   card_launch init KEYFILE MINTS BASE_URI BLOCKHASH MICRO_LAMPORTS   signed `initialize`, base64
//!   card_launch table KEYFILE SLOT BLOCKHASH MICRO_LAMPORTS   the address of a new lookup table and the signed
//!                                                       transaction that makes it, base64
//!   card_launch check-config CONFIG_BASE64 MINTS BASE_URI   stops unless the config says exactly this
//!
//! `MINTS` is the six mint addresses in leg order, separated by commas.

use {
    anchor_lang::solana_program::{
        instruction::{AccountMeta, Instruction},
        pubkey::Pubkey,
    },
    base64::{engine::general_purpose::STANDARD, Engine},
    card_client::*,
    solana_keypair::{read_keypair_file, Keypair},
    solana_message::VersionedMessage,
    solana_signer::Signer,
    solana_transaction::versioned::VersionedTransaction,
};

/// `initialize` used 161,475 units on copied mainnet accounts.
const INIT_UNITS: u32 = 300_000;

fn die(msg: impl AsRef<str>) -> ! {
    eprintln!("card_launch: {}", msg.as_ref());
    std::process::exit(1)
}
fn key(s: &str) -> Pubkey {
    s.parse().unwrap_or_else(|_| die(format!("not an address: {s}")))
}
/// The five stock legs are Token-2022 mints, SHARP is a plain token.
fn legs(s: &str) -> Legs {
    let v: Vec<Pubkey> = s.split(',').map(key).collect();
    let mints = v.try_into().unwrap_or_else(|_| die("need exactly six mints"));
    Legs { mints, programs: [TOKEN_2022, TOKEN_2022, TOKEN_2022, TOKEN_2022, TOKEN_2022, TOKEN] }
}

const TABLES: Pubkey = anchor_lang::pubkey!("AddressLookupTab1e1111111111111111111111111");
const TABLE_UNITS: u32 = 50_000;

/// Signs `ix` as the only signer, with a compute limit and price in front.
fn signed(k: &Keypair, units: u32, price: &str, ix: Instruction, blockhash: &str) -> String {
    let mut ixs = budget_ixs(units, price.parse().unwrap_or_else(|_| die("not a number")));
    ixs.push(ix);
    // A blockhash is 32 bytes in base58, the same form as an address.
    let tx = unsigned_tx(&k.pubkey(), &ixs, key(blockhash).to_bytes(), &[]).unwrap_or_else(|e| die(e));
    if !tx.fits() {
        die("the transaction is too large");
    }
    let message: VersionedMessage = bincode::deserialize(&tx.bytes[1 + 64 * tx.bytes[0] as usize..]).unwrap();
    let signed = VersionedTransaction::try_new(message, &[k]).unwrap_or_else(|e| die(e.to_string()));
    STANDARD.encode(bincode::serialize(&signed).unwrap())
}
fn wallet(file: &str) -> Keypair {
    read_keypair_file(file).unwrap_or_else(|_| die(format!("cannot read keypair file {file}")))
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = a.iter().map(String::as_str).collect();
    match a[..] {
        ["addresses", mints] => {
            let table = common_addresses(&legs(mints)).iter().map(|k| k.to_string()).collect::<Vec<_>>().join(",");
            println!("PROGRAM={PROGRAM_ID}\nCONFIG={}\nCOLLECTION_MINT={}\nLOOKUP_ADDRESSES={table}", config(), collection_mint());
        }
        ["card", n] => println!("{}", card(n.parse().unwrap_or_else(|_| die("not a card number")))),
        ["init", keyfile, mints, base_uri, blockhash, price] => {
            let k = wallet(keyfile);
            println!("{}", signed(&k, INIT_UNITS, price, initialize_ix(&k.pubkey(), &legs(mints), base_uri), blockhash));
        }
        ["table", keyfile, slot, blockhash, price] => {
            let k = wallet(keyfile);
            let slot: u64 = slot.parse().unwrap_or_else(|_| die("not a slot"));
            let (table, bump) = Pubkey::find_program_address(&[k.pubkey().as_ref(), &slot.to_le_bytes()], &TABLES);
            // CreateLookupTable { recent_slot, bump_seed }
            let data = [&0u32.to_le_bytes()[..], &slot.to_le_bytes(), &[bump]].concat();
            let accounts = vec![
                AccountMeta::new(table, false),
                AccountMeta::new_readonly(k.pubkey(), true),
                AccountMeta::new(k.pubkey(), true),
                AccountMeta::new_readonly(SYSTEM, false),
            ];
            println!("{table} {}", signed(&k, TABLE_UNITS, price, Instruction { program_id: TABLES, accounts, data }, blockhash));
        }
        ["check-config", data, mints, base_uri] => {
            let c = decode_config(&STANDARD.decode(data).unwrap_or_else(|_| die("bad base64"))).unwrap_or_else(|e| die(e));
            let want = legs(mints);
            if c.legs.mints != want.mints || c.legs.programs != want.programs {
                die(format!("the config holds other mints: {:?}", c.legs.mints));
            }
            if c.base_uri != base_uri {
                die(format!("the config holds another metadata base address: {}", c.base_uri));
            }
            if c.collection_mint != collection_mint() {
                die("the config holds another collection mint");
            }
            println!("NEXT_NUMBER={}\nOPEN_CARDS={}", c.next_number, c.open_cards);
        }
        _ => die("addresses MINTS | card NUMBER | init KEYFILE MINTS BASE_URI BLOCKHASH MICRO_LAMPORTS | table KEYFILE SLOT BLOCKHASH MICRO_LAMPORTS | check-config CONFIG_BASE64 MINTS BASE_URI"),
    }
}
