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
keep anything above the minimum the holder signed. A way for a buyer to give a card less
than that minimum, to move SOL or tokens the order does not cover, or to act after the
order has expired or while its placer does not hold the card, is a report.

While the program has an upgrade authority a problem in it can be fixed. Once that
authority has been removed the program cannot be changed, so a report can then lead to a
public notice and changes to the client, not to a fix of the deployed program. There is
no bounty programme.
