// Render a branded company document PDF from a Company OS document profile.
// The source record's `schema` picks the document:
//   company_os.invoice_document.v1         → invoice
//   company_os.board_minutes_document.v1   → board minutes (procès-verbal)
//
//   node --experimental-strip-types --import ./scripts/register-tsx.mjs \
//     scripts/render-company-document-pdf.tsx \
//     --profile ../../config/company-os-document-brand-profile.v1.json \
//     --source scripts/fixtures/company-board-minutes.sample.json \
//     --out /tmp/minutes.pdf [--logo logo.png]
//
// `--profile` also accepts `company-os company profile show` output. Fonts
// come from the profile's typography; `--body-font` / `--display-font` try
// other families (see `npm run fonts -- list`), `--style editorial|terminal`
// picks the layout (invoices), `--offline` skips downloads.
// A JSON summary (totals or ledger counts, warnings, fonts used, digests) goes
// to stdout.
import { readFile, writeFile } from "node:fs/promises";
import { extname, resolve } from "node:path";
import { parseArgs } from "node:util";

import { BOARD_MINUTES_DOCUMENT_SCHEMA } from "@/lib/company-documents/board-minutes-model";
import { CompanyDocumentError } from "@/lib/company-documents/document-fields";
import { INVOICE_DOCUMENT_SCHEMA } from "@/lib/company-documents/invoice-model";
import { loadDocumentFonts } from "@/lib/company-documents/font-library";
import {
  renderCompanyBoardMinutesPdf,
  renderCompanyInvoicePdf,
} from "@/lib/company-documents/render-company-document";

const consoleRoot = new URL("../", import.meta.url).pathname;
const logoMimeType = (path: string): string | null => {
  switch (extname(path).toLowerCase()) {
    case ".png":
      return "image/png";
    case ".jpg":
    case ".jpeg":
      return "image/jpeg";
    default:
      return null;
  }
};

const { values } = parseArgs({
  options: {
    "body-font": { type: "string" },
    "display-font": { type: "string" },
    logo: { type: "string" },
    offline: { type: "boolean" },
    out: { type: "string" },
    profile: { type: "string" },
    source: { type: "string" },
    style: { type: "string" },
  },
});

if (!values.profile || !values.source || !values.out) {
  console.error("usage: render-company-document-pdf --profile PROFILE.json --source RECORD.json --out OUT.pdf [--logo LOGO.png]");
  process.exit(2);
}

// `npm --prefix web/company-console run …` executes from the console
// directory; npm records the caller's directory in INIT_CWD, so relative
// paths resolve where the operator typed them.
const callerPath = (path: string) => resolve(process.env.INIT_CWD ?? process.cwd(), path);

const readInput = async (flag: string, path: string) => {
  const absolute = callerPath(path);
  try {
    return await readFile(absolute);
  } catch (error) {
    if (error instanceof Error && "code" in error && error.code === "ENOENT") {
      throw new CompanyDocumentError(`${flag} ${path}: file not found (looked in ${absolute}).`);
    }
    throw error;
  }
};

const readJson = async (flag: string, path: string) => {
  const raw = (await readInput(flag, path)).toString("utf8");
  try {
    return JSON.parse(raw);
  } catch {
    throw new CompanyDocumentError(`${flag} ${path}: not valid JSON.`);
  }
};

const parseStyle = (style: string | undefined): "editorial" | "terminal" | undefined => {
  if (style === undefined) return undefined;
  if (style === "editorial" || style === "terminal") return style;
  throw new CompanyDocumentError("--style must be editorial or terminal.");
};

const loadLogo = async (path: string | undefined): Promise<string | undefined> => {
  if (!path) return undefined;
  const type = logoMimeType(path);
  if (!type) throw new CompanyDocumentError("--logo must be a .png or .jpg file.");
  return `data:${type};base64,${(await readInput("--logo", path)).toString("base64")}`;
};

const summarize = async () => {
  const input = {
    loadFonts: (families: { body: string; display: string }) =>
      loadDocumentFonts(families, { consoleRoot, network: values.offline !== true }),
    logoSrc: await loadLogo(values.logo),
    profile: await readJson("--profile", values.profile ?? ""),
    source: await readJson("--source", values.source ?? ""),
    style: parseStyle(values.style),
    typography: { body: values["body-font"], display: values["display-font"] },
  };
  switch (input.source?.schema) {
    case INVOICE_DOCUMENT_SCHEMA: {
      const { pdf, document: invoice, fonts, provenance } = await renderCompanyInvoicePdf(input);
      return {
        pdf,
        summary: {
          currency: invoice.profile.currency,
          document: "invoice",
          due_date: invoice.dueDate,
          fonts,
          invoice_number: invoice.invoiceNumber,
          provenance,
          status: invoice.status,
          subtotal_cents: invoice.subtotalCents,
          taxes: invoice.taxes.map(({ code, amountCents }) => ({ amount_cents: amountCents, code })),
          total_cents: invoice.totalCents,
          warnings: invoice.warnings.map((warning) => warning.en),
        },
      };
    }
    case BOARD_MINUTES_DOCUMENT_SCHEMA: {
      const { pdf, document: minutes, fonts, provenance } = await renderCompanyBoardMinutesPdf(input);
      return {
        pdf,
        summary: {
          commitments: minutes.commitments.length,
          decisions: minutes.decisions.map(({ number, status }) => ({ number, status })),
          document: "board_minutes",
          fonts,
          meeting_date: minutes.meeting.date,
          provenance,
          quorum: minutes.quorum,
          status: minutes.status,
          unresolved: minutes.unresolved.length,
          warnings: minutes.warnings.map((warning) => warning.en),
        },
      };
    }
    default:
      throw new CompanyDocumentError(
        `--source schema must be ${INVOICE_DOCUMENT_SCHEMA} or ${BOARD_MINUTES_DOCUMENT_SCHEMA}.`,
      );
  }
};

try {
  const { pdf, summary } = await summarize();
  const out = callerPath(values.out ?? "");
  await writeFile(out, pdf);
  console.log(JSON.stringify({ bytes: pdf.length, out, ...summary }, null, 2));
} catch (error) {
  if (error instanceof CompanyDocumentError) {
    console.error(`document rejected: ${error.message}`);
    process.exit(1);
  }
  throw error;
}
