# Security

To report a problem with the SHARP card program, open an issue at
https://github.com/jlgas2023-maker/sharp-card/issues.

If the problem could put what a card holds at risk, do not post the details in public.
Open an issue that only says you have a report, and a private channel will be arranged.

Scope: the program in `programs/sharp_card` and the client and scripts in this
repository. The program id is `GArX3Y4sU1g5iyBiNXsAC9hUYCDaMn7ZPUTRYSqzAWLG`. It is live
on Solana mainnet and on 2026-12-29 it still had an upgrade authority. Please test on a
local validator or on a card of your own, never on someone else's card.

Known and by design, so not a report: the buyer named in an order picks the route and can
keep anything above the minimum the holder signed. That holds for both kinds of order:

- A buy order spends SOL that waits on the card. The minimum is in tokens, and the tokens
  go to the card.
- A sell order sells tokens the card holds. The minimum is in SOL, and the SOL goes to the
  wallet that signed the order, never to the card or to an address the buyer picks. If the
  card holds less of a token than was ordered, what is left can be sold, for a minimum
  scaled down in proportion.

An order is tied to the wallet that signed it. It does nothing while another wallet holds
the card, and works again if the card comes back before the order expires. Until then its
holder can close it at any time.

A way for a buyer to do one of these is a report:

- give a card fewer tokens, or a holder less SOL, than that minimum;
- sell more than was ordered, or the same order twice;
- move SOL or tokens the order does not cover, such as the SOL that waits on the card
  during a sale, another leg, or SOL held in one of the card's token accounts;
- use one kind of order as the other;
- act after the order has expired or while its placer does not hold the card;
- keep the holder from closing an order or withdrawing.

While the program has an upgrade authority a problem in it can be fixed. Once that
authority has been removed the program cannot be changed, so a report can then lead to a
public notice and changes to the client, not to a fix of the deployed program. There is
no bounty programme.
