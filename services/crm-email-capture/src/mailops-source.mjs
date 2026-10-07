// Read-only message source over a MailOps SQLite database.
//
// MailOps already syncs Outlook (inbox + sent items) with Graph ids and
// conversation ids. This adapter only reads; it never writes to MailOps.

import { DatabaseSync } from "node:sqlite";

function parseRecipients(raw) {
  try {
    const value = JSON.parse(raw);
    if (!Array.isArray(value)) return [];
    return value
      .map((entry) => (typeof entry === "string" ? entry : (entry?.address ?? entry?.email ?? entry?.emailAddress?.address ?? "")))
      .filter((address) => typeof address === "string" && address.includes("@"));
  } catch {
    return [];
  }
}

/** Map one MailOps `messages` row to a capture message. */
export function messageFromMailOpsRow(row, ownAddresses) {
  const own = new Set(ownAddresses.map((address) => address.toLowerCase()));
  const sender = String(row.sender ?? "").trim();
  const outbound = /sent/i.test(String(row.source_folder ?? "")) || own.has(sender.toLowerCase());
  return {
    id: String(row.id),
    internetMessageId: String(row.stable_identity ?? row.id),
    conversationId: String(row.conversation_id ?? ""),
    receivedAt: String(row.received_at),
    direction: outbound ? "outbound" : "inbound",
    fromAddress: sender,
    fromName: String(row.sender_name ?? ""),
    toAddresses: parseRecipients(row.recipients_json ?? "[]"),
    subject: String(row.subject ?? ""),
    preview: String(row.body_preview ?? ""),
    hasAttachments: Number(row.has_attachments ?? 0) === 1,
    webLink: String(row.web_link ?? ""),
  };
}

/**
 * @param {{ dbPath: string, ownAddresses: string[], since: string }} options
 */
export function readMailOpsMessages({ dbPath, ownAddresses, since }) {
  const db = new DatabaseSync(dbPath, { readOnly: true });
  try {
    const rows = db
      .prepare(
        `SELECT id, stable_identity, conversation_id, received_at, sender, sender_name, subject,
                body_preview, recipients_json, has_attachments, source_folder, web_link
           FROM messages
          WHERE received_at >= ?
          ORDER BY received_at ASC`,
      )
      .all(since);
    return rows.map((row) => messageFromMailOpsRow(row, ownAddresses));
  } finally {
    db.close();
  }
}
