/**
 * GET /api/operator-dictation/vocabulary?companyId=…
 *
 * Export Company OS terms for macOS FreeFlow custom vocabulary import.
 */
import { NextRequest, NextResponse } from "next/server";

import { verifyOperatorToken, unauthorizedResponse } from "@/app/lib/auth";
import { fetchCompanyDictationVocabulary } from "@/app/lib/operator-dictation-server";
import { rateLimitFromRequest } from "@/app/lib/strict-security";

export async function GET(req: NextRequest) {
  if (!verifyOperatorToken(req)) return unauthorizedResponse();

  const rl = await rateLimitFromRequest(req, "operator-dictation-vocab");
  if (!rl.ok) {
    return NextResponse.json({ error: "Rate limit exceeded" }, { status: 429 });
  }

  const companyId = req.nextUrl.searchParams.get("companyId")?.trim() ?? "";
  if (!companyId) {
    return NextResponse.json({ error: "companyId query param required" }, { status: 400 });
  }

  try {
    const terms = await fetchCompanyDictationVocabulary(companyId);
    const format = req.nextUrl.searchParams.get("format")?.trim().toLowerCase();

    if (format === "text") {
      return new NextResponse(terms.join("\n"), {
        headers: {
          "Content-Type": "text/plain; charset=utf-8",
          "Cache-Control": "no-store",
        },
      });
    }

    return NextResponse.json(
      {
        companyId,
        terms,
        freeflowImportHint:
          "Paste one term per line into FreeFlow Settings → Custom vocabulary, or use scripts/company-os-freeflow-vocab.sh",
      },
      { headers: { "Cache-Control": "no-store" } },
    );
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return NextResponse.json({ error: message }, { status: 502 });
  }
}
