// Only install these routes on pages whose Company API is already a fixture.
// Live admission must establish its own real session and membership.
export async function installBrowserCompanySession(page, baseUrl, companyId) {
  const origin = new URL(baseUrl).origin;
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
        active: true,
        company_id: companyId,
        principal: "fixture human",
        role: "owner",
      },
    ],
  ]);
  await page.route(
    (url) => url.origin === origin && responses.has(url.pathname),
    async (route) => {
      const request = route.request();
      if (request.method() !== "GET") return route.continue();
      await route.fulfill({ json: responses.get(new URL(request.url()).pathname) });
    },
  );
}
