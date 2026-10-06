import assert from "node:assert/strict";
import test from "node:test";

import { classifyMessage, extractAccountName, extractMonthlyFeeCents, extractUnits } from "../src/rules.mjs";
import { inbound, outbound } from "./fixtures.mjs";

const AT = "2026-09-01T12:00:00+00:00";
const fresh = { stage: null };

test("a request for a management quote opens a lead; a contractor quote does not", () => {
  const lead = classifyMessage(inbound("board@a.test", "Demande de soumission - gestion de condos", "Nous désirons changer de gestionnaire", AT), fresh);
  assert.equal(lead?.stage, "lead");
  assert.equal(lead?.event, "quote_request");

  const contractor = classifyMessage(inbound("estimator@b.test", "Re: Demande de soumission - Expertise verre qui fissure", "nous préparons l'offre de service", AT), fresh);
  assert.equal(contractor, null, "a contractor answering our own quote request is not a sales lead");
});

test("website forms count only when a syndicate is asking", () => {
  const syndic = classifyMessage(
    inbound("pres@c.test", "Gestion Velora - Contact site web", "Objet du message: Gestion immobilière / question générale Vous êtes: Syndic de copropriété  Nous sommes 16 unités", AT),
    fresh,
  );
  assert.equal(syndic?.event, "website_lead");

  const tenant = classifyMessage(
    inbound("renter@d.test", "Gestion Velora - Contact site web", "Vous êtes: Autre  Do you advertise and show a Pierrefonds apartment for a lease assignment?", AT),
    fresh,
  );
  assert.equal(tenant, null);
});

test("vendor pitches to the company are ignored", () => {
  const pitch = classifyMessage(
    inbound("sales@vendor.test", "Entretien extérieur de vos immeubles", "OFFRE DE SERVICES · GESTION D'IMMEUBLES, nous offrons nos services", AT),
    fresh,
  );
  assert.equal(pitch, null);
});

test("our proposals and contracts advance the stage; a returned contract never decides won", () => {
  const proposal = classifyMessage(
    outbound("board@a.test", "Management proposal - 12-unit", "Please find attached our proposal for managing your syndicate", AT, { hasAttachments: true }),
    fresh,
  );
  assert.equal(proposal?.stage, "proposal_sent");

  const contract = classifyMessage(
    outbound("board@a.test", "Contrat de gestion et documents requis", "Vous trouverez ci-joint le contrat de gestion", AT, { hasAttachments: true }),
    { stage: "proposal_sent" },
  );
  assert.equal(contract?.stage, "contract_sent");

  const returned = classifyMessage(
    inbound("board@a.test", "Fwd: Contrat de gestion et documents requis", "Bien vouloir confirmer la réception du contrat", AT),
    { stage: "contract_sent" },
  );
  assert.equal(returned?.stage, "contract_returned");
  assert.notEqual(returned?.stage, "won");
});

test("an attachment answering a known lead is treated as the proposal", () => {
  const reply = classifyMessage(
    outbound("board@a.test", "Re: Demande de soumission - gestion de condos", "Bonjour, voici notre offre.", AT, { hasAttachments: true }),
    { stage: "lead" },
  );
  assert.equal(reply?.stage, "proposal_sent");
  assert.match(reply?.reason ?? "", /Attachment/);
});

test("a board-meeting follow-up we start puts an unknown prospect in discussion", () => {
  const followUp = classifyMessage(outbound("chair@e.test", "Follow-up on Maple Court board meeting", "Following up on our discussion", AT), fresh);
  assert.equal(followUp?.stage, "in_discussion");
  assert.equal(classifyMessage(outbound("x@f.test", "Annual General Meeting - SDC Birch", "The AGM could not proceed", AT), fresh), null);
});

test("a prospect asking for the contract to sign is in discussion", () => {
  const asked = classifyMessage(inbound("dg@g.test", "TR: suivi", "Je n’ai toujours pas votre contrat à signer?", AT), fresh);
  assert.equal(asked?.stage, "in_discussion");
});

test("account names, unit counts, and quoted fees are read from the text", () => {
  assert.equal(extractAccountName("Demande de soumission — Gestion du Syndicat des copropriétaires Le Rodier 9 — 4 unités"), "Syndicat des copropriétaires Le Rodier 9");
  assert.equal(extractAccountName("Re: Follow-up on Maple Court board meeting "), "Maple Court");
  assert.equal(extractAccountName("Re: Gestion Velora - Contact site web", "Bonjour, Nous sommes le Syndicat de la copropriété 6400 rue Test. Nous cherchons"), "Syndicat de la copropriété 6400 rue Test");
  assert.equal(extractAccountName("Hello"), null);
  assert.equal(extractUnits("Management proposal - 12-unit - Velora"), 12);
  assert.equal(extractUnits("composé de quatre maisons de ville"), null);
  assert.equal(extractUnits("Le Rodier 9 — 4 unités"), 4);
  assert.equal(extractMonthlyFeeCents("Gestion complète 33 $ par porte, soit 396 $ par mois"), 39_600);
  assert.equal(extractMonthlyFeeCents("Full management: $1,250.50 per month"), 125_050);
  assert.equal(extractMonthlyFeeCents("No price here"), null);
});

test("our attached reply to a management-services request counts even when the request is outside the synced window", () => {
  const reply = classifyMessage(
    outbound("syndic@h.test", "Re: Services de gestion de copropriété - Velora", "Voici notre offre", AT, { hasAttachments: true }),
    fresh,
  );
  assert.equal(reply?.stage, "proposal_sent");
  const noAttachment = classifyMessage(outbound("syndic@h.test", "Re: Services de gestion de copropriété - Velora", "Merci", AT), fresh);
  assert.equal(noAttachment, null);
  const clientThread = classifyMessage(outbound("tenant@h.test", "Re: Vibrations au 3e étage", "Voir ci-joint", AT, { hasAttachments: true }), fresh);
  assert.equal(clientThread, null);
});
