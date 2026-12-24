# invoicing

`split_amount(cents, weights)` divides a whole number of cents by weight and returns whole
cents in the order of the weights. Leftover cents go to the parts with the largest lost
fraction; when those are equal, to the earlier part. A credit note is split exactly like
the invoice it reverses, with the sign flipped. A zero weight always gets zero.
`split_invoice` applies this to every line and to the tax.
