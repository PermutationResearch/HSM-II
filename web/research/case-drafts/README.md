# Proposed coverage cases

This directory may hold versioned, unadopted case proposals. A draft records its snapshot, evaluation time,
units, expected values, tolerances and limits. A draft is not part of the critic and does not qualify a product.

The existing owner-controlled cases remain in `web/research/eval/product-cases.mjs`. Agents do not write
that file, run critic acknowledgment or label golden judgments. The owner reviews and adopts a case;
the adopted case then qualifies under the existing repeated-run protocol.

Review-folder drafts may also be retained by a typed write-back receipt with `review_state: proposed`.
