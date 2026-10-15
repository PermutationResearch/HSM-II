import assert from "node:assert/strict";
import test from "node:test";

import { RULESET_REVISION, captureDeals, partyFor } from "../src/capture.mjs";
import { OWN, inbound, outbound } from "./fixtures.mjs";

const MAILBOX = [
    inbound("board@lerodier.test", "Demande de soumission — Gestion du Syndicat des copropriétaires Le Rodier 9 — 4 unités", "Nous souhaitons obtenir une soumission", "2026-09-13T19:44:55+00:00"),
    outbound("board@lerodier.test", "RE: Demande de soumission — Gestion du Syndicat des copropriétaires Le Rodier 9", "Voici notre proposition de gestion, 33 $ par porte, soit 132 $ par mois", "2026-09-14T20:45:19+00:00", { hasAttachments: true }),
    outbound("board@lerodier.test", "Suivi de votre proposition de gestion, Le Rodier 9", "Nous faisons un suivi de la proposition", "2026-09-28T03:53:52+00:00"),
    inbound("board@lerodier.test", "Re: Suivi de votre proposition de gestion", "Merci, nous revenons vers vous", "2026-09-29T10:00:00+00:00"),
    // Noise that must not become deals.
    inbound("noreply@reports.test", "Daily report submitted", "New rapport quotidien", "2026-09-20T04:00:00+00:00"),
    inbound("sales@vendor.test", "Services d’entretien pour vos immeubles", "notre équipe offre l'entretien ménager", "2026-09-21T13:58:30+00:00"),
    outbound("plumber@vendor.test", "Fenêtre à remplacer", "Le dessin correspond aux instructions", "2026-09-22T19:55:21+00:00", { hasAttachments: true }),
];
const mailbox = () => [...MAILBOX];

test("a lead thread becomes one suggested deal with stage, reason, next action, and evidence", () => {
  const records = captureDeals(mailbox(), { ownAddresses: [OWN] });
  assert.equal(records.length, 1, JSON.stringify(records.map((r) => r.externalRef)));
  const [deal] = records;
  assert.equal(deal.kind, "deal");
  assert.equal(deal.sourceSystem, "email-capture");
  assert.equal(deal.externalRef, "party:board@lerodier.test");
  assert.equal(deal.payload.status, "captured");
  assert.equal(deal.payload.stage, "proposal_sent");
  assert.equal(deal.payload.title, "Syndicat des copropriétaires Le Rodier 9");
  assert.equal(deal.payload.units, 4);
  assert.equal(deal.payload.monthly_fee_cents, 13_200);
  assert.equal(deal.payload.amount_cents, 158_400);
  assert.equal(deal.payload.next_action, "Reply to Syndicat des copropriétaires Le Rodier 9");
  assert.equal(deal.payload.stage_reason, "Management proposal sent");
  assert.equal(deal.payload.capture.message_count, 4);
  assert.deepEqual(deal.payload.capture.events.map((e) => e.event), ["quote_request", "proposal_sent", "follow_up", "prospect_reply"]);
  assert.equal(deal.payload.evidence.length, 4);
  assert.ok(deal.payload.evidence.every((e) => e.message_id && e.web_link), "every event links back to its email");
  assert.equal(deal.sourceVersion, Date.parse("2026-09-29T10:00:00+00:00") * 100 + RULESET_REVISION);
});

test("capture is a pure function of the mailbox, so re-running yields identical records", () => {
  const first = captureDeals(mailbox(), { ownAddresses: [OWN] });
  const second = captureDeals([...mailbox()].reverse(), { ownAddresses: [OWN] });
  assert.deepEqual(second, first);
});

test("a later message raises source_version so Company OS accepts the update", () => {
  const base = captureDeals(mailbox(), { ownAddresses: [OWN] })[0];
  const more = captureDeals(
    [...mailbox(), outbound("board@lerodier.test", "Contrat de gestion", "Vous trouverez ci-joint le contrat de gestion", "2026-10-02T19:29:48+00:00", { hasAttachments: true })],
    { ownAddresses: [OWN] },
  )[0];
  assert.ok(more.sourceVersion > base.sourceVersion);
  assert.equal(more.payload.stage, "contract_sent");
});

test("the stage never moves backwards when an earlier-stage signal arrives later", () => {
  const records = captureDeals(
    [
      outbound("chair@maple.test", "Management proposal - 8-unit", "Please find attached our proposal for managing", "2026-09-01T00:00:00+00:00", { hasAttachments: true }),
      inbound("chair@maple.test", "Demande de soumission - gestion de condos", "second building", "2026-09-05T00:00:00+00:00"),
    ],
    { ownAddresses: [OWN] },
  );
  assert.equal(records[0].payload.stage, "proposal_sent");
});

test("the outside party is the prospect: never our own mailbox or an automated sender", () => {
  const base = { id: "x", internetMessageId: "x", conversationId: "c", receivedAt: "2026-09-01T00:00:00Z", fromName: "", subject: "", preview: "", hasAttachments: false, webLink: "" };
  assert.equal(partyFor({ ...base, direction: "outbound", fromAddress: OWN, toAddresses: ["INFO@manager.test", "Board@Client.test"] }, [OWN]), "board@client.test");
  assert.equal(partyFor({ ...base, direction: "inbound", fromAddress: "no-reply@service.test", toAddresses: [OWN] }, [OWN]), null);
  assert.equal(partyFor({ ...base, direction: "inbound", fromAddress: OWN, toAddresses: [OWN] }, [OWN]), null);
});

test("a syndicate name found later in the thread replaces the contact's personal name", () => {
  const [deal] = captureDeals(
    [
      inbound("pres@rosemont.test", "Gestion Velora - Contact site web", "Vous êtes: Syndic de copropriété  Nous sommes 16 unités", "2026-09-24T17:20:57+00:00", { fromName: "Pat Example" }),
      inbound("pres@rosemont.test", "Re: Gestion Velora - Contact site web", "Bonjour, Nous sommes le Syndicat de la copropriété 6400 rue Test. Merci", "2026-10-02T18:24:25+00:00", { fromName: "Pat Example" }),
    ],
    { ownAddresses: [OWN] },
  );
  assert.equal(deal.payload.title, "Syndicat de la copropriété 6400 rue Test");
  assert.equal(deal.payload.capture.contact_name, "Pat Example");
});
