// Synthetic messages shaped like a condo-management company's mailbox.
// Names and addresses are invented; subject patterns mirror real ones.

export const OWN = "info@manager.test";

let counter = 0;
export function message(overrides) {
  counter += 1;
  return {
    id: `msg-${counter}`,
    internetMessageId: `<msg-${counter}@mail.test>`,
    conversationId: overrides.conversationId ?? `conv-${counter}`,
    receivedAt: "2026-09-01T12:00:00+00:00",
    direction: "inbound",
    fromAddress: "someone@example.test",
    fromName: "",
    toAddresses: [OWN],
    subject: "",
    preview: "",
    hasAttachments: false,
    webLink: `https://mail.test/${counter}`,
    ...overrides,
  };
}

export function inbound(from, subject, preview, at, extra = {}) {
  return message({ direction: "inbound", fromAddress: from, toAddresses: [OWN], subject, preview, receivedAt: at, ...extra });
}

export function outbound(to, subject, preview, at, extra = {}) {
  return message({ direction: "outbound", fromAddress: OWN, toAddresses: [to], subject, preview, receivedAt: at, ...extra });
}
