// WorkspaceProvider selects a company only when the signed-in device's
// memberships and the active session agree. Keep these reads page-local.
export async function installWorkspaceSession(page, companyId) {
  const responses = new Map([
    [
      "/api/human-access/memberships",
      {
        companies: [
          { id: companyId, slug: "browser-proof", display_name: "Browser proof company" },
        ],
      },
    ],
    [
      "/api/company-session",
      {
        ok: true,
        active: true,
        company_id: companyId,
        principal: "fixture human",
        role: "owner",
      },
    ],
  ]);
  await page.route(
    (url) => responses.has(url.pathname),
    (route) => {
      const request = route.request();
      if (request.method() !== "GET") return route.fallback();
      return route.fulfill({ json: responses.get(new URL(request.url()).pathname) });
    },
  );
}
